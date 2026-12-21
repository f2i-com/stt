"""Train STT's text-independent speaker verifier and overlap detector.

    python tools/prepare_separator.py --commands data/speech_commands_full --libri data/train-clean-5.tar.gz --out target/nextdata
    python tools/train_voice.py --data target/nextdata --out target/verifier --steps 32000

The verifier uses a 64-dimensional embedding and centers each log-magnitude
frequency bin over time. Its two heads predict speaker similarity and whether
speech overlaps. Checkpoints contain the model state dict (net.pt every 2,000
steps and final.pt at completion). The original run used six warmup updates
followed by 32,000 CUDA graph replays.

Requires NumPy, soundfile and CUDA PyTorch with BF16, CUDA graphs and fused
AdamW. The two verified 16 kHz corpora occupy about 3.25 GB on the GPU.
See prepare_separator.py for the split rules and checksums.

Training sources (CC BY 4.0, https://creativecommons.org/licenses/by/4.0/):
- Pete Warden, Google Speech Commands v0.02, training speakers only.
  https://storage.googleapis.com/download.tensorflow.org/data/speech_commands_v0.02.tar.gz
- Vassil Panayotov et al., Mini LibriSpeech train-clean-5, https://www.openslr.org/31/
"""
import argparse
import math
from pathlib import Path
import sys
import time

import torch
from torch import nn
from torch.nn import functional as F

from train_separator import DEVICE, SAMPLES, dataset


WIDTH = 64
BATCH = 96
BOOKS_PER_BATCH = 24


class TemporalBlock(nn.Module):
    """Residual projection of the current frame and two dilated neighbors."""

    def __init__(self, dilation, width=WIDTH):
        super().__init__()
        self.dilation = dilation
        self.norm = nn.LayerNorm(width)
        self.linear = nn.Linear(3 * width, width)

    def forward(self, x):
        d = self.dilation
        t = F.silu(self.norm(x))
        padded = F.pad(t, (0, 0, d, d))
        context = torch.cat((padded[:, :-2 * d], t, padded[:, 2 * d:]), -1)
        return x + self.linear(context)


class Voice(nn.Module):
    def __init__(self):
        super().__init__()
        self.enc = nn.Sequential(
            nn.Linear(256, WIDTH),
            *(TemporalBlock(d) for d in (1, 2, 4, 8)),
            nn.LayerNorm(WIDTH),
        )
        self.proj = nn.Linear(2 * WIDTH, WIDTH)
        self.voices = nn.Linear(2 * WIDTH, 1)

    def forward(self, magnitude):
        x = magnitude / (magnitude.square().mean((1, 2), keepdim=True) + 1e-8).sqrt()
        x = (30 * x).log1p()
        x = x - x.mean(1, keepdim=True)
        h = self.enc(x)
        mean = h.mean(1)
        std = (h.square().mean(1) - mean.square() + 1e-4).clamp_min(1e-4).sqrt()
        pooled = torch.cat([mean, std], -1)
        return self.proj(pooled), self.voices(pooled).flatten()


def train(folder, out, steps):
    torch.manual_seed(412)
    words = dataset(folder, "words")
    books = dataset(folder, "books")
    net = Voice().to(DEVICE)
    window = torch.sin((torch.arange(512, device=DEVICE) + 0.5) * math.pi / 512)
    ticks = torch.arange(SAMPLES, device=DEVICE)
    lr = torch.tensor(0.001, device=DEVICE)
    optimizer = torch.optim.AdamW(net.parameters(), lr=lr, capturable=True, fused=True)
    labels = torch.arange(BATCH, device=DEVICE)

    def views(corpus, count):
        """Two clips per speaker, with shared speed and independent jitter."""
        pcm, index = corpus
        speakers = torch.randint(0, len(index), (count,), device=DEVICE)
        start, length = index[speakers.repeat(2)].split(1, -1)
        # Keep the full offset draw for reproducibility. The second clip
        # starts halfway around the speaker's concatenated recordings.
        base = torch.rand((count * 2, 1), device=DEVICE)
        extent = length - int(SAMPLES * 1.21) - 2
        base = (base * extent).long()
        base[count:] = (base[:count] + length[:count] // 2) % extent[:count]
        speed = torch.rand((count, 1), device=DEVICE) * 0.34 + 0.83
        speed = speed.repeat(2, 1) + (torch.rand((count * 2, 1), device=DEVICE) - 0.5) * 0.045

        t = ticks * speed
        j = t.long()
        ptr = start + base + j
        x = torch.lerp(pcm[ptr].float(), pcm[ptr + 1].float(), t - j)
        x = x - x.mean(1, keepdim=True)
        x = x / x.square().mean(1, keepdim=True).clamp_min(64).sqrt()
        spectra = torch.fft.rfft(x.unfold(1, 512, 256) * window)[..., 1:]
        return spectra.chunk(2, 0)

    def step():
        optimizer.zero_grad(set_to_none=True)
        batches = zip(views(words, BATCH - BOOKS_PER_BATCH), views(books, BOOKS_PER_BATCH))
        first, second = [torch.cat(parts) for parts in batches]
        interference = torch.roll(second, 3, 0)
        mixture = first + interference * torch.exp(1.6 * torch.rand((BATCH, 1, 1), device=DEVICE) - 0.8)
        x = torch.cat([first, second, mixture]).abs()

        # Simulate an independent microphone frequency response for each view.
        eq = F.interpolate(
            torch.randn((BATCH * 3, 1, 8), device=DEVICE),
            size=256,
            mode="linear",
            align_corners=True,
        )
        x = x * torch.exp(eq * 0.54)
        x = x + torch.rand_like(x) * (0.05 * torch.rand((BATCH * 3, 1, 1), device=DEVICE))
        with torch.autocast("cuda", dtype=torch.bfloat16):
            embeddings, overlap = net(x)

        # Contrast the clean pairs in both directions. Supervise overlap
        # on the first clean view and its synthetic mixture.
        p, q, _ = F.normalize(embeddings.float(), dim=1).chunk(3, 0)
        similarity = p @ q.T
        loss = (
            F.cross_entropy(15 * similarity, labels) + F.cross_entropy(15 * similarity.T, labels)
        ) * 0.5
        single, _, mixed = overlap.float().chunk(3, 0)
        detection = F.softplus(single).mean() + F.softplus(-mixed).mean()
        loss = loss + 0.25 * detection
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
        optimizer.step()
        return torch.stack([loss.detach(), detection.detach(), similarity.diag().mean().detach()])

    stream = torch.cuda.Stream()
    stream.wait_stream(torch.cuda.current_stream())
    with torch.cuda.stream(stream):
        for _ in range(6):
            print("warmup", step().tolist(), flush=True)
    torch.cuda.current_stream().wait_stream(stream)
    graph = torch.cuda.CUDAGraph()
    with torch.cuda.graph(graph):
        metrics = step()

    start = time.monotonic()
    for i in range(steps):
        if i % 50 == 0:
            lr.fill_(1e-4 + 0.0008 * (1 + math.cos(math.pi * i / steps)))
        graph.replay()
        if (i + 1) % 2000 == 0:
            print(i + 1, metrics.tolist(), time.monotonic() - start, flush=True)
            torch.save(net.state_dict(), out / "net.pt")
    torch.save(net.state_dict(), out / "final.pt")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--data", type=Path, required=True, help="cache produced by prepare_separator.py")
    parser.add_argument("--out", type=Path, required=True, help="checkpoint directory")
    parser.add_argument("--steps", type=int, default=32_000, help="graph replays after warmup (default 32000)")
    args = parser.parse_args()
    if args.steps <= 0:
        parser.error("--steps must be positive")
    if sys.byteorder != "little":
        parser.error("the memory-mapped training data requires a little-endian host")
    if not torch.cuda.is_available() or not torch.cuda.is_bf16_supported():
        parser.error("a CUDA GPU with BF16 support is required")
    try:
        args.out.mkdir(parents=True, exist_ok=True)
        train(args.data, args.out, args.steps)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
