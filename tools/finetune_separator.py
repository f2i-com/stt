"""Fine-tune the STT separator on simultaneous speech, including equal-level mixes.

    python tools/train_separator.py --data target/nextdata --out target/voice
    python tools/finetune_separator.py --data target/nextdata --checkpoint target/voice/final.pt --out target/fine --steps 19000
    python tools/export_separator.py target/fine/final.pt models/speaker_mask.bin --bits 6 --rans

Use the same verified prepare_separator.py cache and CUDA BF16 environment
as the base run. Keep the encoder fixed and train the existing mask decoder
on both the enrolled speaker and an inferred interfering speaker. The training
corpora are Google Speech Commands v0.02 (Pete Warden, training speakers only)
and Mini LibriSpeech train-clean-5 (Vassil Panayotov et al., OpenSLR 31), both
CC BY 4.0. See prepare_separator.py for sources, licenses and checksums.
"""
import argparse
import math
from pathlib import Path
import sys
import time

import torch

from train_separator import DEVICE, Separator, capture_step, dataset, make_sampler, mask_loss, uniform


BATCH = 64
WORDS_PER_BATCH = 24


def train(folder, checkpoint, out, steps):
    torch.manual_seed(9894)
    net = Separator()
    net.load_state_dict(torch.load(checkpoint, map_location="cpu", weights_only=True))
    net.cuda()
    net.encode.requires_grad_(False)
    words = dataset(folder, "words")
    books = dataset(folder, "books")
    audio = make_sampler(original_speed_probability=0.35)
    lr = torch.tensor(0.0001, device=DEVICE)
    trainable = [p for p in net.parameters() if p.requires_grad]
    optimizer = torch.optim.AdamW(trainable, lr=lr, capturable=True, fused=True)

    def step():
        optimizer.zero_grad(set_to_none=True)
        batches = zip(audio(words, WORDS_PER_BATCH), audio(books, BATCH - WORDS_PER_BATCH))
        target, reference, other = [torch.cat(parts) for parts in batches]

        # Leave 36% of normalized pairs at equal gain.
        level = uniform(BATCH)[:, :, None]
        other = other * torch.exp((1.8 * uniform(BATCH)[:, :, None] - 1.1) * (level > 0.36))
        mixture = (target + other).abs()
        s, t = target.abs(), other.abs()
        with torch.autocast("cuda", dtype=torch.bfloat16):
            inputs = torch.cat([net.features(mixture), net.features(reference.abs())])
            encoded, enrollment = net.encode(inputs).chunk(2, 0)
            foreground = net.mask_logits(encoded, enrollment)

            # Estimate the second voice from the residual of the first pass.
            residual = mixture * (-foreground.detach()).sigmoid()
            background = net.mask_logits(encoded, net.encode(net.features(residual)))

        first, _ = mask_loss(mixture, s, t, foreground)
        second, _ = mask_loss(mixture, t, s, background)
        loss = first + 0.5 * second

        # Match the combined mask to both complex and compressed magnitude spectra.
        gain = ((foreground - background) * 0.75).sigmoid() ** 1.5
        error = ((target + other) * gain - target).abs().sum() / s.sum().clamp_min(1e-5)
        compression = ((gain * mixture + 0.02) ** 0.35 - (s + 0.02) ** 0.35).abs().mean()
        loss = loss + 3.0 * error + 7.0 * compression
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
        optimizer.step()
        return loss.detach()

    graph, loss = capture_step(step)
    start = time.monotonic()
    for i in range(steps):
        if i % 50 == 0:
            lr.fill_(0.00004 + 0.00024 * (1 + math.cos(math.pi * i / steps)))
        graph.replay()
        if (i + 1) % 2000 == 0:
            print(i + 1, loss.item(), time.monotonic() - start, flush=True)
            torch.save(net.state_dict(), out / "net.pt")
    torch.save(net.state_dict(), out / "final.pt")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--data", type=Path, required=True, help="cache produced by prepare_separator.py")
    parser.add_argument("--checkpoint", type=Path, required=True, help="base separator state dict")
    parser.add_argument("--out", type=Path, required=True, help="directory for fine-tuned checkpoints")
    parser.add_argument("--steps", type=int, default=19_000, help="graph replays after warmup (default 19000)")
    args = parser.parse_args()
    if args.steps <= 0:
        parser.error("--steps must be positive")
    if args.checkpoint.resolve() in {(args.out / f).resolve() for f in ("net.pt", "final.pt")}:
        parser.error("use a separate output directory to preserve the base checkpoint")
    if sys.byteorder != "little":
        parser.error("the memory-mapped training data requires a little-endian host")
    if not torch.cuda.is_available() or not torch.cuda.is_bf16_supported():
        parser.error("a CUDA GPU with BF16 support is required")
    try:
        args.out.mkdir(parents=True, exist_ok=True)
        train(args.data, args.checkpoint, args.out, args.steps)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
