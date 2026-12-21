"""Extend and fine-tune the contrast head to preserve speech features used by the recognizer.

    python tools/export_conformer.py extracted target/teacher.bin
    python tools/finetune_contrast.py --data target/sepdata --checkpoint target/fine/final.pt --head target/contrast/final.pt --teacher target/teacher.bin --out target/refined
    python tools/finetune_contrast.py --subbands --data target/sepdata --checkpoint target/fine/final.pt --head target/refined/final.pt --teacher target/teacher.bin --out target/bands

Use the verified prepare_separator.py cache, the full-precision separator from
finetune_separator.py and the unrounded head from train_contrast.py. Export the
teacher from NVIDIA's extracted stt_en_conformer_ctc_small without quantization.
Only the head is updated and saved. The teacher is used offline during training.
Requires CUDA PyTorch with BF16, TF32, fused AdamW and CUDA graphs.

Sources (CC BY 4.0): Google Speech Commands v0.02 (Pete Warden, training
speakers only), Mini LibriSpeech train-clean-5 (Vassil Panayotov et al.,
OpenSLR 31) and NVIDIA's Conformer. See prepare_separator.py and export_conformer.py.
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

import train_contrast as contrast
from train_separator import DEVICE, HIDDEN, Separator, capture_step, uniform
from train_voice import TemporalBlock, WIDTH


BATCH = 32
FRAMES = 160
BAND = 16
BAND_WIDTH = 24


def adapter():
    """120,192-parameter head with centered spectra and a wider temporal context."""
    return nn.Sequential(
        nn.Linear(4 * HIDDEN + 256, WIDTH),
        *(TemporalBlock(d) for d in (1, 2, 4, 8, 16)),
        nn.LayerNorm(WIDTH),
        nn.Linear(WIDTH, 256),
    )


@torch.no_grad()
def initialize_head(checkpoint):
    # Start with the previous head's function. The new input columns and
    # the extra residual branch initially contribute zero to the logits.
    original = contrast.adapter().cuda()
    original.load_state_dict(torch.load(checkpoint, map_location="cpu", weights_only=True))
    head = adapter().cuda()
    head[0].weight.zero_()
    head[0].weight[:, :4 * HIDDEN].copy_(original[0].weight)
    head[0].bias.copy_(original[0].bias)
    head[1:5].load_state_dict(original[1:5].state_dict())
    head[5].linear.weight.zero_()
    head[5].linear.bias.zero_()
    head[6].load_state_dict(original[5].state_dict())
    head[7].load_state_dict(original[6].state_dict())
    return head


class SubbandHead(nn.Module):
    """Share a temporal network across bands to correct the full-band prediction."""

    def __init__(self, checkpoint=None):
        super().__init__()
        self.globalnet = adapter()
        if checkpoint is not None:
            self.globalnet.load_state_dict(torch.load(checkpoint, map_location="cpu", weights_only=True))
        self.local = nn.Sequential(
            nn.Linear(4 * BAND, BAND_WIDTH),
            *(TemporalBlock(d, BAND_WIDTH) for d in (1, 2, 4, 1)),
            nn.LayerNorm(BAND_WIDTH),
            nn.Linear(BAND_WIDTH, BAND),
        )
        # Initially preserve the previous model exactly.
        nn.init.zeros_(self.local[-1].weight)
        nn.init.zeros_(self.local[-1].bias)

    def forward(self, features, prior, centered):
        logits = prior + self.globalnet(features).float()
        batch, frames, bins = centered.shape
        # Give each band half a band of context on each side. Fold the
        # band index into the batch so time never crosses band boundaries.
        def windows(x):
            return F.pad(x, (BAND // 2, BAND // 2)).unfold(-1, 2 * BAND, BAND)

        patches = torch.cat((windows(centered), windows(logits)), -1)
        x = patches.transpose(1, 2).reshape(-1, frames, 4 * BAND)
        correction = self.local(x).reshape(batch, -1, frames, BAND)
        return logits + correction.transpose(1, 2).reshape(batch, frames, bins).float()


def contrast_prediction(net, head, magnitude, target, other):
    spectrum = net.features(magnitude)
    encoded = net.encode(spectrum)
    centered = spectrum - spectrum.mean(1, True)
    first, foreground = contrast.scores(net, encoded, target)
    second, background = contrast.scores(net, encoded, other)
    delta = (target - other).expand_as(encoded)
    features = torch.cat((first - second, encoded, encoded * delta, delta, centered), -1)
    prior = 0.72 * (foreground - background)
    if isinstance(head, SubbandHead):
        logits = head(features, prior, centered)
    else:
        logits = prior + head(features).float()
    return logits, encoded, foreground


def reconstruction_loss(logits, mixture, magnitude, target, s, t, filters):
    """Match the ideal ratio, complex spectrum, compressed magnitudes and mel bands."""
    mask = logits.sigmoid().pow(1.3).clamp_min(0.01)
    ce = F.binary_cross_entropy_with_logits(logits, s / (s + t + 1e-4), reduction="none")
    error = (mixture * mask - target).abs().sum() / s.sum().clamp_min(1e-5)
    compression = ((mask * magnitude + 0.02) ** 0.35 - (s + 0.02) ** 0.35).abs().mean()
    loss = ((s + t).sqrt() * ce).mean() + 3 * error + 7 * compression
    loss = loss + contrast.mel_loss(s, magnitude * mask, filters)
    return loss, mixture * mask, error


def load_teacher(path):
    """Read the front end and first eight blocks in export_conformer.py order."""
    weights = {}
    with path.open("rb") as f:
        magic, version, count = struct.unpack("<4sII", f.read(12))
        if magic not in (b"STTW", b"VRCW") or version != 1:
            raise ValueError(f"Invalid Conformer header in {path}")
        for _ in range(count):
            size, = struct.unpack("<H", f.read(2))
            name = f.read(size).decode()
            if name.startswith("l8."):
                break
            dtype, ndim = struct.unpack("BB", f.read(2))
            if dtype != 0:
                raise ValueError("Export the Conformer without --int8 or --mixed")
            shape = struct.unpack(f"<{ndim}I", f.read(4 * ndim))
            data = bytearray(f.read(4 * math.prod(shape)))
            weights[name] = torch.frombuffer(data, dtype=torch.float32).view(shape).to(DEVICE)
    if "l7.conv.pw2.b" not in weights:
        raise ValueError("Expected at least eight Conformer blocks")
    return weights


def project(x, w, name):
    return F.linear(x, w[name + ".w"], w.get(name + ".b"))


def subsample(mel, w):
    # Undo the convolution layout change made by export_conformer.py.
    x = mel.unsqueeze(1)
    for i in range(2):
        name = f"sub.conv{i}"
        kernel = w[name + ".w"].view(176, 3, 3, -1).permute(0, 3, 1, 2)
        x = F.conv2d(x, kernel, w[name + ".b"], stride=2, padding=1).relu()
    return project(x.permute(0, 2, 3, 1).flatten(2), w, "sub.out") * math.sqrt(176)


def encoder_block(x, positions, w, index):
    """Frozen Conformer block for equal-length clips with no padding mask."""
    batch, steps, width = x.shape
    prefix = f"l{index}."

    def linear(x, name):
        return project(x, w, prefix + name)

    def norm(x, name):
        key = prefix + name + ".norm"
        return F.layer_norm(x, (width,), w[key + ".w"], w[key + ".b"])

    def feed_forward(x, name):
        hidden = F.silu(linear(norm(x, name), name + ".l1"))
        return x + 0.5 * linear(hidden, name + ".l2")

    x = feed_forward(x, "ff1")
    h = norm(x, "att")
    q, k, v = (linear(h, "att." + key).view(batch, steps, 4, 44).transpose(1, 2)
               for key in ("q", "k", "v"))
    pos = linear(positions, "att.pos").view(2 * steps - 1, 4, 44).permute(1, 2, 0)
    content = (q + w[prefix + "att.u"].view(4, 1, 44)) @ k.transpose(-1, -2)
    relative = (q + w[prefix + "att.v"].view(4, 1, 44)) @ pos
    # Shift relative offsets into absolute frame indices for each query.
    relative = F.pad(relative, (1, 0)).view(batch, 4, 2 * steps, steps)[:, :, 1:]
    relative = relative.reshape(batch, 4, steps, 2 * steps - 1)[..., :steps]
    scores = ((content + relative) / math.sqrt(44)).softmax(-1)
    x = x + linear((scores @ v).transpose(1, 2).reshape(batch, steps, width), "att.out")

    gate = F.glu(linear(norm(x, "conv"), "conv.pw1"), -1)
    y = F.conv1d(gate.transpose(1, 2), w[prefix + "conv.dw.w"].unsqueeze(1),
                 w[prefix + "conv.dw.b"], padding=15, groups=width)
    x = x + linear(F.silu(y.transpose(1, 2)), "conv.pw2")
    return norm(feed_forward(x, "ff2"), "out")


def recognition_loss(spectra, window, teacher):
    # Overlap-add the complete 256-sample hops, then reanalyze at the
    # recognizer's 160-sample hop with pre-emphasis and per-bin normalization.
    frames = torch.fft.irfft(F.pad(spectra, (1, 0))) * window
    x = (frames[:, 1:, :256] + frames[:, :-1, 256:]).flatten(1)
    x = x * (0.006 / x.square().mean(1, True).clamp_min(1e-7).sqrt())
    x = F.pad(x[:, 1:] - 0.97 * x[:, :-1], (1, 0))
    frames = F.pad(x, (256, 256), mode="reflect").unfold(1, 512, 160)
    power = torch.fft.rfft(frames * F.pad(teacher["window"], (56, 56))).abs().square()
    mel = (power @ teacher["fb"].T + 2**-24).log()
    mel = (mel - mel.mean(1, True)) / (mel.std(1, keepdim=True) + 1e-5)

    # Keep gradients through the frozen teacher back to the estimated mask.
    with torch.autocast("cuda", dtype=torch.bfloat16):
        x = subsample(mel, teacher)
        _, steps, width = x.shape
        channels = torch.arange(0, width, 2, device=DEVICE)
        offsets = torch.arange(steps - 1, -steps, -1, device=DEVICE)[:, None]
        angles = offsets * torch.exp(-math.log(10000.0) * channels / width)
        positions = torch.stack([angles.sin(), angles.cos()], -1).flatten(1).float()
        losses = []
        for i in range(8):
            x = encoder_block(x, positions, teacher, i)
            if i in (1, 4, 7):
                target, estimate = x.float().chunk(2)
                losses.append(1.0 - F.cosine_similarity(target, estimate, -1).mean())
        return sum(losses)


def train(args):
    torch.manual_seed(941 if args.subbands else 3412)
    window = torch.sin((torch.arange(512, device=DEVICE) + 0.5) * math.pi / 512)
    state = torch.load(args.checkpoint, map_location="cpu", weights_only=True)
    net = Separator()
    net.load_state_dict(state)
    net.requires_grad_(False).cuda()
    # Compute the nearest speakers in full precision before simulating the
    # six-bit linear weights used by the deployed separator.
    torch.backends.cuda.matmul.allow_tf32 = False
    words = contrast.corpus(net, args.data, "words", window)
    books = contrast.corpus(net, args.data, "books", window)
    for tensor in state.values():
        if tensor.ndim == 2:
            scale = tensor.abs().amax(1, keepdim=True).clamp_min(1e-10) / 31
            tensor.copy_((tensor / scale).round() * scale)
    net.load_state_dict(state)
    head = SubbandHead(args.head).cuda() if args.subbands else initialize_head(args.head)
    torch.backends.cuda.matmul.allow_tf32 = True
    torch.backends.cudnn.allow_tf32 = True
    teacher = load_teacher(args.teacher)
    filters = contrast.mel_filters()
    draw = contrast.make_sampler(window, (FRAMES + 1) * 256, hard_fraction=0.60 if args.subbands else 0.55)
    frames = torch.arange(FRAMES, device=DEVICE)[None, :, None]
    peak_lr = 0.00065 if args.subbands else 0.0005
    recognition_weight = 13 if args.subbands else 10
    lr = torch.tensor(peak_lr, device=DEVICE)
    optimizer = torch.optim.AdamW(head.parameters(), lr=lr, fused=True, capturable=True)

    def random_level():
        return uniform(BATCH)[:, :, None]

    def step():
        optimizer.zero_grad(set_to_none=True)
        pairs = zip(draw(words, BATCH // 4), draw(books, 3 * BATCH // 4))
        target, other, reference, second = [torch.cat(parts) for parts in pairs]
        # Most pairs have equal gain. Vary the length of the overlap and
        # sometimes substitute an unrelated second reference.
        other = other * torch.exp((1.6 * random_level() - 0.8) * (random_level() < 0.35))
        second = torch.where(random_level() < 0.15, second.roll(1, 0), second)
        center = FRAMES * (0.25 + 0.5 * random_level())
        full = random_level() > 0.3
        active = (frames - center).abs() < FRAMES * (0.15 + 0.35 * random_level())
        other = other * (full | active)
        mixture = target + other
        magnitude = mixture.abs()
        with torch.autocast("cuda", dtype=torch.bfloat16):
            inputs = torch.cat([reference.abs(), second.abs()])
            a, b = net.encode(net.features(inputs)).mean(1, True).chunk(2)
            logits, _, _ = contrast_prediction(net, head, magnitude, a, b)

        s, t = target.abs(), other.abs()
        loss, estimate, error = reconstruction_loss(logits, mixture, magnitude, target, s, t, filters)
        loss = loss + recognition_weight * recognition_loss(torch.cat([target, estimate]), window, teacher)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(head.parameters(), 1.0)
        optimizer.step()
        return torch.stack((loss.detach(), error.detach()))

    graph, metrics = capture_step(step)
    start = time.monotonic()
    for i in range(args.steps):
        if i % 50 == 0:
            lr.fill_(peak_lr * (0.55 + 0.45 * math.cos(math.pi * i / args.steps)))
        graph.replay()
        if (i + 1) % 1000 == 0 or i == 99 or i + 1 == args.steps:
            print(i + 1, metrics.tolist(), time.monotonic() - start, flush=True)
            torch.save(head.state_dict(), args.out / "final.pt")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--data", type=Path, required=True, help="verified prepare_separator.py cache")
    parser.add_argument("--checkpoint", type=Path, required=True, help="fine-tuned separator checkpoint")
    parser.add_argument("--head", type=Path, required=True, help="previous stage's full-precision final.pt")
    parser.add_argument("--subbands", action="store_true", help="extend the refined head with local frequency bands")
    parser.add_argument("--teacher", type=Path, required=True, help="full-precision Conformer weight file")
    parser.add_argument("--out", type=Path, required=True, help="directory for the updated head")
    parser.add_argument("--steps", type=int, help="graph replays after warmup, default 10000 or 10500 with --subbands")
    args = parser.parse_args()
    if args.steps is None:
        args.steps = 10_500 if args.subbands else 10_000
    if args.steps <= 0:
        parser.error("--steps must be positive")
    if (args.out / "final.pt").resolve() in {path.resolve() for path in (args.checkpoint, args.head, args.teacher)}:
        parser.error("use a separate output directory to preserve the input weights")
    if sys.byteorder != "little":
        parser.error("training requires a little-endian host")
    if not torch.cuda.is_available() or not torch.cuda.is_bf16_supported():
        parser.error("a CUDA GPU with BF16 support is required")
    torch.set_num_threads(2)
    try:
        args.out.mkdir(parents=True, exist_ok=True)
        train(args)
    except (OSError, ValueError, struct.error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
