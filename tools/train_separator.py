"""Train STT's 329,056-parameter base target speaker mask on a CUDA GPU.

    python tools/train_separator.py --commands data/speech_commands_full --libri data/train-clean-5.tar.gz --out target/separator

Alternatively, use --data target/sepdata in place of --commands and --libri to
reuse a verified prepare_separator.py cache. Use the same cache and final.pt
with finetune_separator.py for the second training stage. Direct preparation uses about
3.25 GB of temporary disk space. Requires NumPy, soundfile, CUDA PyTorch with
BF16, fused AdamW and CUDA graphs. Both corpora are held in GPU memory.

Training sources (CC BY 4.0, https://creativecommons.org/licenses/by/4.0/):
- Pete Warden, Google Speech Commands v0.02, training speakers only.
  https://storage.googleapis.com/download.tensorflow.org/data/speech_commands_v0.02.tar.gz
- Vassil Panayotov et al., LibriSpeech, Mini LibriSpeech train-clean-5.
  https://www.openslr.org/31/
"""
import argparse
import math
from pathlib import Path
import sys
import tarfile
from tempfile import TemporaryDirectory
import time

import soundfile as sf
import torch
from torch import nn
from torch.nn import functional as F

from prepare_separator import add_sources, checked_index, prepare


HIDDEN = 96
BATCH = 96
SAMPLES = (128 + 1) * 256  # 128 frames, 512-sample window and 256-sample hop
DEVICE = "cuda"


class Block(nn.Module):
    def __init__(self, dilation):
        super().__init__()
        self.norm = nn.LayerNorm(HIDDEN)
        self.d = dilation
        self.linear = nn.Linear(3 * HIDDEN, HIDDEN)

    def forward(self, x):
        t = F.silu(self.norm(x))
        padded = F.pad(t, (0, 0, self.d, self.d))
        context = torch.cat((padded[:, :-2 * self.d], t, padded[:, 2 * self.d:]), -1)
        return x + self.linear(context)


class Separator(nn.Module):
    def __init__(self):
        super().__init__()
        self.encode = nn.Sequential(
            nn.Linear(256, HIDDEN), Block(1), Block(2), Block(4), nn.LayerNorm(HIDDEN)
        )
        self.merge = nn.Linear(HIDDEN * 3, HIDDEN)
        self.decode = nn.Sequential(
            *(Block(d) for d in (1, 2, 4, 8, 16, 1)),
            nn.LayerNorm(HIDDEN),
            nn.Linear(HIDDEN, 256),
        )

    @staticmethod
    def features(x):
        x = x / (x.square().mean((1, 2), keepdim=True) + 1e-8).sqrt()
        return (10 * x).log1p()

    def forward(self, mixture, reference):
        inputs = torch.cat([self.features(mixture), self.features(reference)], 0)
        x, enrollment = self.encode(inputs).chunk(2, 0)
        return self.mask_logits(x, enrollment)

    def mask_logits(self, x, enrollment):
        voice = enrollment.mean(1, keepdim=True).expand_as(x)
        return self.decode(self.merge(torch.cat([x, x * voice, voice], -1))).float()


def dataset(folder, name):
    index = checked_index(folder, name)
    path = folder / f"{name}.raw"
    samples = torch.from_file(str(path), size=path.stat().st_size // 2, dtype=torch.int16)
    return samples.to(DEVICE), torch.tensor(index, device=DEVICE)


def uniform(n):
    return torch.rand((n, 1), device=DEVICE)


def make_sampler(original_speed_probability=0.0):
    """Sample target, reference and interfering speech as complex spectra."""
    window = torch.sin((torch.arange(512, device=DEVICE) + 0.5) * math.pi / 512)
    idx = torch.arange(SAMPLES, device=DEVICE)[None, :]

    def audio(corpus, n):
        samples, speakers = corpus
        p = torch.randint(0, len(speakers), (n,), device=DEVICE)
        q = (p + torch.randint(1, len(speakers), (n,), device=DEVICE)) % len(speakers)
        start, size = speakers[torch.cat([p, p, q])].split(1, -1)

        # The reference comes from halfway around the same recording and
        # shares the target's speed. The interfering speaker varies independently.
        speed = 0.82 + 0.36 * uniform(2 * n)
        speed = torch.cat((speed[:n], speed))
        if original_speed_probability:
            keep = (uniform(n) < original_speed_probability).repeat(3, 1)
            speed = torch.where(keep, 1.0, speed)
        offset = (uniform(3 * n) * (size - SAMPLES * 1.25 - 1)).long()
        offset[n:2 * n].copy_(
            (offset[:n] + size[:n] // 2) % (size[:n] - int(SAMPLES * 1.25) - 1)
        )
        f = idx * speed
        j = f.long()
        ptr = j + offset + start
        x = torch.lerp(samples[ptr].float(), samples[ptr + 1].float(), f - j)
        x = x - x.mean(1, keepdim=True)
        x = x / x.square().mean(1, keepdim=True).clamp_min(64).sqrt()
        spectra = torch.fft.rfft(x.unfold(1, 512, 256) * window)[..., 1:]
        return spectra.chunk(3, 0)

    return audio


def mask_loss(mixture, s, t, logits):
    """Weighted mask classification and relative magnitude reconstruction error."""
    mask = s / (s + t + 1e-4)
    weight = (s + t).sqrt()
    loss = (weight * F.binary_cross_entropy_with_logits(logits, mask, reduction="none")).mean()
    error = (s - mixture * logits.sigmoid()).abs().sum() / s.sum().clamp_min(1e-5)
    return loss + 0.6 * error, error


def capture_step(step):
    # These six optimizer updates precede graph capture in both training stages.
    stream = torch.cuda.Stream()
    stream.wait_stream(torch.cuda.current_stream())
    with torch.cuda.stream(stream):
        for _ in range(6):
            print("warmup", step().tolist(), flush=True)
    torch.cuda.current_stream().wait_stream(stream)
    graph = torch.cuda.CUDAGraph()
    with torch.cuda.graph(graph):
        metrics = step()
    return graph, metrics


def train(folder, out, steps):
    torch.manual_seed(2017)
    words = dataset(folder, "words")
    books = dataset(folder, "books")
    audio = make_sampler()
    net = Separator().to(DEVICE)
    print(sum(p.numel() for p in net.parameters()), "parameters", flush=True)
    lr = torch.tensor(0.001, device=DEVICE)
    optimizer = torch.optim.AdamW(net.parameters(), lr=lr, capturable=True, fused=True)

    def step():
        optimizer.zero_grad(set_to_none=True)
        batches = zip(audio(words, BATCH // 3), audio(books, 2 * BATCH // 3))
        target, reference, other = [torch.cat(parts) for parts in batches]

        # 10% target only, 10% interferer only, 80% simultaneous speech.
        z = uniform(BATCH)[:, :, None]
        other = other * (z > 0.10) * torch.exp(2.1 * uniform(BATCH)[:, :, None] - 1.15)
        target = target * (z < 0.90)
        mixture = (target + other).abs()
        s, t = target.abs(), other.abs()
        with torch.autocast("cuda", dtype=torch.bfloat16):
            logits = net(mixture, reference.abs())
        loss, error = mask_loss(mixture, s, t, logits)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
        optimizer.step()
        return torch.stack([loss.detach(), error.detach()])

    graph, metrics = capture_step(step)
    start = time.monotonic()
    for i in range(steps):
        if i % 50 == 0:
            lr.fill_(0.0001 + 0.0006 * (1 + math.cos(math.pi * i / steps)))
        graph.replay()
        if (i + 1) % 500 == 0 or i == 49:
            print(i + 1, metrics.tolist(), time.monotonic() - start, flush=True)
            torch.save(net.state_dict(), out / "net.pt")
    torch.save(net.state_dict(), out / "final.pt")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    add_sources(parser)
    parser.add_argument("--data", type=Path, help="reuse both prepared corpora from this directory")
    parser.add_argument("--out", type=Path, required=True, help="directory for net.pt and final.pt")
    parser.add_argument("--steps", type=int, default=40_000, help="graph replays after warmup (default 40000)")
    args = parser.parse_args()
    if args.data and (args.commands or args.libri):
        parser.error("use --data alone or supply --commands and --libri together")
    if not args.data and not (args.commands and args.libri):
        parser.error("supply both --commands and --libri, or a prepared --data directory")
    if args.steps <= 0:
        parser.error("--steps must be positive")
    if sys.byteorder != "little":
        parser.error("the memory-mapped training data requires a little-endian host")
    if not torch.cuda.is_available() or not torch.cuda.is_bf16_supported():
        parser.error("a CUDA GPU with BF16 support is required")
    try:
        args.out.mkdir(parents=True, exist_ok=True)
        if args.data:
            train(args.data, args.out, args.steps)
        else:
            with TemporaryDirectory(dir=args.out) as tmp:
                folder = Path(tmp)
                prepare(args.commands, args.libri, folder)
                train(folder, args.out, args.steps)
    except (OSError, ValueError, tarfile.TarError, sf.SoundFileError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
