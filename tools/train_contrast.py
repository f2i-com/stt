"""Train the 91,328-parameter two-speaker contrast head on a CUDA GPU.

    python tools/train_contrast.py --data target/sepdata --checkpoint target/fine/final.pt --out target/contrast

Use the verified prepare_separator.py cache and the full-precision checkpoint
from finetune_separator.py. Both stages use CUDA BF16, fused AdamW and graphs.
The output contains head weights only. The separator remains frozen throughout.

Training data are Google Speech Commands v0.02 (Pete Warden, training speakers
only) and Mini LibriSpeech train-clean-5 (Vassil Panayotov et al., OpenSLR 31).
The mel filters come from NVIDIA's stt_en_conformer_ctc_small. All are CC BY 4.0.
See prepare_separator.py and export_conformer.py for provenance.
"""
import argparse
import math
from pathlib import Path
import struct
import sys
import time

import torch
from torch import nn
from torch.nn import functional as F

from train_separator import DEVICE, HIDDEN, SAMPLES, Separator, capture_step, dataset, uniform
from train_voice import TemporalBlock, WIDTH


BATCH = 64
HARD_FRACTION = 0.4
CONFORMER = Path(__file__).resolve().parents[1] / "models" / "conformer_small_compact.bin"


def adapter():
    return nn.Sequential(
        nn.Linear(4 * HIDDEN, WIDTH),
        *(TemporalBlock(d) for d in (1, 2, 4, 8)),
        nn.LayerNorm(WIDTH),
        nn.Linear(WIDTH, 256),
    )


def scores(net, encoded, voice):
    voice = voice.expand_as(encoded)
    merged = net.merge(torch.cat((encoded, encoded * voice, voice), -1))
    code = net.decode[:-1](merged)
    return code, net.decode[-1](code).float()


def contrast(net, head, encoded, target, other):
    first, foreground = scores(net, encoded, target)
    second, background = scores(net, encoded, other)
    delta = (target - other).expand_as(encoded)
    features = torch.cat((first - second, encoded, encoded * delta, delta), -1)
    return 0.72 * (foreground - background) + head(features).float()


def spectra(x, window):
    x = x - x.mean(1, keepdim=True)
    x = x / x.square().mean(1, keepdim=True).clamp_min(64).sqrt()
    return torch.fft.rfft(x.unfold(1, 512, 256) * window)[..., 1:]


@torch.inference_mode()
def corpus(net, folder, name, window):
    """Find similar but distinct speakers using five full-precision embeddings each."""
    samples, speakers = dataset(folder, name)
    ticks = torch.arange(SAMPLES, device=DEVICE)[None, :]
    positions = torch.arange(5, device=DEVICE).reshape(1, 5, 1)
    vectors = []
    for group in speakers.split(48):
        start, size = group.split(1, -1)
        origin = start[:, None] + (size[:, None] - SAMPLES - 1) * positions // 4
        x = samples[origin + ticks].reshape(-1, SAMPLES).float()
        magnitude = spectra(x, window).abs()
        encoded = net.encode(net.features(magnitude)).mean(1)
        vectors.append(F.normalize(encoded.view(len(group), 5, -1).mean(1)))
    matrix = torch.cat(vectors)
    similarity = matrix @ matrix.T
    similarity.fill_diagonal_(-torch.inf)
    nearest = similarity.topk(min(len(speakers) // 5, 24), 1).indices
    return samples, speakers, nearest


def make_sampler(window, length, hard_fraction=HARD_FRACTION):
    ticks = torch.arange(length, device=DEVICE)[None, :]

    def draw(data, n):
        samples, speakers, nearest = data
        a = torch.randint(len(speakers), (n,), device=DEVICE)
        b = (a + torch.randint(1, len(speakers), (n,), device=DEVICE)) % len(speakers)
        neighbor = nearest[a, torch.randint(nearest.size(1), (n,), device=DEVICE)]
        similar = uniform(n) < hard_fraction
        b = torch.where(similar[:, 0], neighbor, b)
        start, size = speakers[torch.cat((a, b))].split(1, -1)

        # Keep each reference at its speaker's rate. Similar pairs share a rate
        # so the augmentation doesn't introduce an artificial pitch difference.
        rate = 0.82 + 0.36 * uniform(2 * n)
        rate = torch.cat((rate[:n], torch.where(similar, rate[:n], rate[n:])))
        rate = torch.where((uniform(n) < 0.35).repeat(2, 1), 1.0, rate)
        span = size - int(length * 1.25) - 1
        offset = (span * uniform(2 * n)).long()
        reference = (offset + size // 2) % span
        f = ticks * rate.repeat(2, 1)
        k = f.long()
        idx = k + torch.cat((start + offset, start + reference))
        x = torch.lerp(samples[idx].float(), samples[idx + 1].float(), f - k)
        return spectra(x, window).chunk(4)

    return draw


def mel_filters():
    # export_conformer.py writes the 80 x 257 float32 filterbank first in
    # the compact model. Drop DC and include the pre-emphasis power response.
    with CONFORMER.open("rb") as f:
        header = f.read(26)
        if (header[:8] != struct.pack("<4sI", b"STTW", 1)
                or header[12:] != struct.pack("<H2sBBII", 2, b"fb", 0, 2, 80, 257)):
            raise ValueError(f"Expected a dense Conformer mel filterbank in {CONFORMER}")
        values = bytearray(f.read(80 * 257 * 4))
    mel = torch.frombuffer(values, dtype=torch.float32).view(80, 257)[:, 1:].to(DEVICE)
    freq = torch.arange(1, 257, device=DEVICE) * math.pi / 256
    return mel * (1.0 + 0.97**2 - 1.94 * freq.cos())


def mel_loss(target, estimate, filters):
    power = torch.cat([target, estimate]).square() @ filters.T
    log_mel = (power + 5e-5).log()
    centered = log_mel - log_mel.mean(1, keepdim=True)
    scaled = centered * torch.rsqrt(centered.square().mean(1, keepdim=True) + 0.1)
    a, b = scaled.chunk(2)
    return (a - b).abs().mean()


def train_stage(state, words, books, window, out, steps, initial=None):
    torch.manual_seed(2431)
    net = Separator()
    net.load_state_dict(state)
    net.requires_grad_(False).cuda()
    head = adapter().cuda()
    refine = initial is not None
    books_per_batch = 40 if refine else 32
    if refine:
        head.load_state_dict(torch.load(initial, map_location="cpu", weights_only=True))
        filters = mel_filters()
        frames = torch.arange(224, device=DEVICE)[None, :, None]
    draw = make_sampler(window, 225 * 256 if refine else SAMPLES)
    lr = torch.tensor(0.0004, device=DEVICE)
    optimizer = torch.optim.AdamW(head.parameters(), lr=lr, fused=True, capturable=True)

    def step():
        optimizer.zero_grad(set_to_none=True)
        pairs = zip(draw(words, BATCH - books_per_batch), draw(books, books_per_batch))
        target, other, reference, second = [torch.cat(parts) for parts in pairs]
        gain = (1.8 * uniform(BATCH)[:, :, None] - 0.9) * (uniform(BATCH)[:, :, None] > 0.5)
        other = other * torch.exp(gain)
        if refine:
            # Teach tolerance to a wrong second reference and partial overlap.
            flip = uniform(BATCH)[:, :, None] < 0.25
            second = torch.where(flip, second.roll(1, 0), second)
            uniform(BATCH)  # Preserve an unused gain draw in the original training run.
            partial = uniform(BATCH)[:, :, None] < 0.25
            active = frames > uniform(BATCH)[:, :, None] * 128
            other = torch.where(partial, other * active, other)

        mixture = target + other
        magnitude = mixture.abs()
        with torch.autocast("cuda", dtype=torch.bfloat16):
            inputs = torch.cat([magnitude, reference.abs(), second.abs()])
            encoded, a, b = net.encode(net.features(inputs)).chunk(3)
            logits = contrast(net, head, encoded, a.mean(1, True), b.mean(1, True))
        s, t = target.abs(), other.abs()
        mask = logits.sigmoid().pow(1.3)
        ce = F.binary_cross_entropy_with_logits(logits, s / (s + t + 1e-4), reduction="none")
        error = (mixture * mask - target).abs().sum() / s.sum().clamp_min(1e-5)
        compression = ((mask * magnitude + 0.02) ** 0.35 - (s + 0.02) ** 0.35).abs().mean()
        loss = ((s + t).sqrt() * ce).mean() + 3 * error + 7 * compression
        if refine:
            loss = loss + mel_loss(s, magnitude * mask, filters)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(head.parameters(), 1.0)
        optimizer.step()
        return torch.stack((loss.detach(), error.detach()))

    graph, metrics = capture_step(step)
    start = time.monotonic()
    floor, scale = (0.00005, 0.00032) if refine else (0.00008, 0.00072)
    for i in range(steps):
        if i % 50 == 0:
            lr.fill_(floor + scale * (1 + math.cos(math.pi * i / steps)))
        graph.replay()
        if (i + 1) % 2000 == 0 or i == 99 or i + 1 == steps:
            print(out.name, i + 1, metrics.tolist(), time.monotonic() - start, flush=True)
            torch.save(head.state_dict(), out)


def train(folder, checkpoint, out, steps, refine_steps):
    state = torch.load(checkpoint, map_location="cpu", weights_only=True)
    net = Separator()
    net.load_state_dict(state)
    net.requires_grad_(False).cuda()
    window = torch.sin((torch.arange(512, device=DEVICE) + 0.5) * math.pi / 512)
    words = corpus(net, folder, "words", window)
    books = corpus(net, folder, "books", window)
    del net

    # Mine neighbors before rounding the frozen separator's linear weights
    # to the six-bit row scales used at inference.
    for tensor in state.values():
        if tensor.ndim == 2:
            scale = tensor.abs().amax(1, keepdim=True).clamp_min(1e-10) / 31
            tensor.copy_((tensor / scale).round() * scale)
    initial = out / "initial.pt"
    train_stage(state, words, books, window, initial, steps)
    train_stage(state, words, books, window, out / "final.pt", refine_steps, initial)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--data", type=Path, required=True, help="cache produced by prepare_separator.py")
    parser.add_argument("--checkpoint", type=Path, required=True, help="fine-tuned separator state dict")
    parser.add_argument("--out", type=Path, required=True, help="directory for head checkpoints")
    parser.add_argument("--steps", type=int, default=26_000, help="first-stage graph replays after warmup")
    parser.add_argument("--refine-steps", type=int, default=16_000, help="second-stage graph replays after warmup")
    args = parser.parse_args()
    if args.steps <= 0 or args.refine_steps <= 0:
        parser.error("both step counts must be positive")
    if args.checkpoint.resolve() in {(args.out / f).resolve() for f in ("initial.pt", "final.pt")}:
        parser.error("use a separate output directory to preserve the separator checkpoint")
    if sys.byteorder != "little":
        parser.error("the memory-mapped training data requires a little-endian host")
    if not torch.cuda.is_available() or not torch.cuda.is_bf16_supported():
        parser.error("a CUDA GPU with BF16 support is required")
    torch.set_num_threads(2)
    try:
        args.out.mkdir(parents=True, exist_ok=True)
        train(args.data, args.checkpoint, args.out, args.steps, args.refine_steps)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
