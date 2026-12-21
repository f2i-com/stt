"""Train the separator decoder and subband contrast network together.

    python tools/finetune_joint.py --data target/sepdata --checkpoint target/fine/final.pt --head target/bands/final.pt --teacher target/teacher.bin --out target/joint

Uses the full-precision checkpoints and verified cache from models/README.md.
The speaker encoder stays frozen so existing enrolments keep their meaning.
Training sources (CC BY 4.0) are Speech Commands v0.02 training speakers
(Pete Warden), Mini LibriSpeech train-clean-5 (Vassil Panayotov et al.) and
NVIDIA's stt_en_conformer_ctc_small. See prepare_separator.py for the splits.
"""
import argparse
import math
from pathlib import Path
import sys
import time

import torch

from finetune_contrast import (
    BATCH, FRAMES, SubbandHead, contrast_prediction, load_teacher,
    recognition_loss, reconstruction_loss,
)
from train_contrast import corpus, make_sampler, mel_filters
from train_separator import DEVICE, Separator, capture_step, mask_loss, uniform


PEAK_LR = 0.00026


def train(args):
    torch.manual_seed(631)
    window = torch.sin((torch.arange(512, device=DEVICE) + 0.5) * math.pi / 512)
    net = Separator()
    net.load_state_dict(torch.load(args.checkpoint, map_location="cpu", weights_only=True))
    net.encode.requires_grad_(False)
    net.cuda()
    head = SubbandHead()
    head.load_state_dict(torch.load(args.head, map_location="cpu", weights_only=True))
    head.cuda()

    torch.backends.cuda.matmul.allow_tf32 = False
    words = corpus(net, args.data, "words", window)
    books = corpus(net, args.data, "books", window)
    filters = mel_filters()
    teacher = load_teacher(args.teacher)
    torch.backends.cuda.matmul.allow_tf32 = True
    torch.backends.cudnn.allow_tf32 = True
    draw = make_sampler(window, (FRAMES + 1) * 256, hard_fraction=0.58)
    frames = torch.arange(FRAMES, device=DEVICE)[None, :, None]
    lr = torch.tensor(PEAK_LR, device=DEVICE)
    params = [p for p in (*net.parameters(), *head.parameters()) if p.requires_grad]
    optimizer = torch.optim.AdamW(params, lr=lr, fused=True, capturable=True)

    def random_level():
        return uniform(BATCH)[:, :, None]

    def step():
        optimizer.zero_grad(set_to_none=True)
        pairs = zip(draw(words, BATCH // 4), draw(books, 3 * BATCH // 4))
        target, other, reference, second = [torch.cat(parts) for parts in pairs]
        # Usually mix the voices at equal gain. Sometimes the competing
        # voice changes or only part of the target utterance is obscured.
        other = other * torch.exp((1.8 * random_level() - 1.05) * (random_level() < 0.40))
        second = torch.where(random_level() < 0.12, second.roll(1, 0), second)
        center = FRAMES * (0.25 + 0.5 * random_level())
        full = random_level() > 0.24
        active = (frames - center).abs() < FRAMES * (0.15 + 0.35 * random_level())
        other = other * (full | active)
        mixture = target + other
        magnitude = mixture.abs()
        with torch.autocast("cuda", dtype=torch.bfloat16):
            inputs = torch.cat([reference.abs(), second.abs()])
            a, b = net.encode(net.features(inputs)).mean(1, True).chunk(2)
            joint, encoded, foreground = contrast_prediction(net, head, magnitude, a, b)
            # The single-reference task must infer its own competing voice.
            # Detach the first estimate so it cannot encode extra information
            # in the residual to make this auxiliary task easier.
            residual = magnitude * (-foreground.detach()).sigmoid()
            local = net.encode(net.features(residual)).mean(1, True)
            background = net.mask_logits(encoded, local)
            single = 0.75 * (foreground - background)

        s, t = target.abs(), other.abs()
        inputs = mixture, magnitude, target, s, t, filters
        loss, joint_audio, joint_error = reconstruction_loss(joint, *inputs)
        single_loss, single_audio, single_error = reconstruction_loss(single, *inputs)
        loss = loss + 0.7 * single_loss
        loss = loss + 2 * mask_loss(magnitude, s, t, foreground)[0]
        loss = loss + mask_loss(magnitude, t, s, background)[0]
        # Score one reconstruction per pair through the frozen recognizer.
        estimate = torch.where(random_level() < 0.67, joint_audio, single_audio)
        loss = loss + 16 * recognition_loss(torch.cat([target, estimate]), window, teacher)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(params, 1.0)
        optimizer.step()
        return torch.stack((loss.detach(), joint_error.detach(), single_error.detach()))

    graph, metrics = capture_step(step)
    start = time.monotonic()
    for i in range(args.steps):
        if i % 50 == 0:
            lr.fill_(PEAK_LR * (0.55 + 0.45 * math.cos(math.pi * i / args.steps)))
        graph.replay()
        if (i + 1) % 1000 == 0 or i == 99 or i + 1 == args.steps:
            print(i + 1, metrics.tolist(), time.monotonic() - start, flush=True)
    torch.save(net.state_dict(), args.out / "mask.pt")
    torch.save(head.state_dict(), args.out / "contrast.pt")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--data", type=Path, required=True, help="verified prepare_separator.py cache")
    parser.add_argument("--checkpoint", type=Path, required=True, help="finetune_separator.py checkpoint")
    parser.add_argument("--head", type=Path, required=True, help="finetune_contrast.py --subbands checkpoint")
    parser.add_argument("--teacher", type=Path, required=True, help="full-precision Conformer weights")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--steps", type=int, default=14_000)
    args = parser.parse_args()
    if args.steps <= 0:
        parser.error("--steps must be positive")
    inputs = {path.resolve() for path in (args.checkpoint, args.head, args.teacher)}
    if any((args.out / name).resolve() in inputs for name in ("mask.pt", "contrast.pt")):
        parser.error("use a separate output directory to preserve the input weights")
    if sys.byteorder != "little" or not torch.cuda.is_available() or not torch.cuda.is_bf16_supported():
        parser.error("requires a little-endian host and a CUDA GPU with BF16 support")
    torch.set_num_threads(2)
    try:
        args.out.mkdir(parents=True, exist_ok=True)
        train(args)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
