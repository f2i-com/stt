"""Converts NVIDIA's `stt_en_conformer_ctc_small` checkpoint into the flat weight file that
`stt` (`stt.computer`) loads.

    python tools/export_conformer.py <extracted .nemo folder> <out.bin> [--int8 | --mixed {6,6-7,7,compact,small,au}] [--rans]

The .nemo file is a tar archive; extract it first. The folder must hold
`model_weights.ckpt` and `model_config.yaml`.

Output layout (little endian):
    "STTW" (or legacy "VRCW") | version u32 | tensor count u32
    per tensor: name length u16 | name | dtype u8 | ndim u8 | dims u32[ndim] | payload
        dtype 0: float32 values
        dtype 1: float32 scale per row (dims[0] of them), then int8 values;
                 value = int8 * scale[row]
        dtype 2: same scales, then byte-oriented rANS as described by pack_rans
        dtype 3: sparse filterbank, u16 count followed by (u16 index, f32 value) pairs
        dtype 6 or 7: same scales, then signed 6- or 7-bit values encoded by pack_signed
        dtype flag 0x80: values (type 0) or row scales are IEEE binary16 instead of float32
    vocabulary: count u32 | per piece: length u16 | UTF-8 bytes

With --int8 every weight matrix is stored as int8 with one scale per output row (about a
quarter of the size). --mixed reduces encoder projections to 6 or 7 bits, leaving
the subsampler, depthwise convolutions and CTC head at 8 bits. --mixed 6-7 stores
feed-forward projections at 6 bits and attention and pointwise convolutions at 7.
--mixed compact limits encoder projections to 103 signed levels (-51 to 51).
This intermediate precision fits in 7 bits but costs less with entropy coding.
--rans losslessly compresses quantized matrices when it saves space.
--mixed small uses 6-bit encoder projections, a 103-level subsampling projection,
binary16 scales, norms and biases, and a lossless sparse mel filterbank.
--mixed au retains that layout but selects a step size for each encoder projection
row according to its sensitivity and coding cost. Use --rans for the size saving.
Batch normalisation is folded into the depthwise convolution, and
the two reshapes the Rust code would otherwise do per frame are baked into the layout.

The checkpoint is licensed CC-BY-4.0 by NVIDIA; keep the attribution with any file made
from it.
"""
import argparse
import os
import struct

import numpy as np
import torch
import yaml

BN_EPS = 1e-5


def pack_signed(q, bits):
    """Zigzag signed values, then store low 4 bits, next 2, optional top bit.

    Keeping the mostly-zero high bits together helps Brotli. Each plane is
    packed low bits first over the flat tensor, zero-padded to a whole byte.
    """
    codes = ((q << 1) ^ (q >> 7)).astype(np.uint8).ravel()
    out = bytearray()
    for shift, width in [(0, 4), (4, 2), (6, 1)]:
        if shift >= bits:
            break
        values = (codes >> shift) & ((1 << width) - 1)
        per_byte = 8 // width
        plane = np.zeros((len(values) + per_byte - 1) // per_byte, dtype=np.uint8)
        for i in range(per_byte):
            part = values[i::per_byte]
            plane[:len(part)] |= part << (i * width)
        out += plane.tobytes()
    return out


def pack_rans(q):
    """Byte rANS with a static 12-bit frequency table per matrix.

    Store the maximum zigzag symbol (u8), frequencies (u16 per symbol),
    byte count (u32), decoder state (u32) and renormalization bytes.
    Encoding from the last weight allows forward decoding directly to f32.
    """
    codes = ((q << 1) ^ (q >> 7)).astype(np.uint8).ravel()
    hist = np.bincount(codes)
    # Give every used symbol one slot. Split the rest by frequency,
    # distributing leftover slots in descending order of remainder.
    slots = 4096 - np.count_nonzero(hist)
    counts, remainder = np.divmod(hist.astype(np.int64) * slots, len(codes))
    counts += hist != 0
    counts[np.argsort(-remainder, kind="stable")[:4096 - counts.sum()]] += 1
    starts = (counts.cumsum() - counts).tolist()
    frequencies = counts.tolist()
    state = 1 << 23
    stream = bytearray()
    for symbol in reversed(codes.tobytes()):
        f = frequencies[symbol]
        while state >= f << 19:
            stream.append(state & 255)
            state >>= 8
        state = ((state // f) << 12) + state % f + starts[symbol]
    stream.reverse()
    header = bytes([len(counts) - 1]) + counts.astype("<u2").tobytes()
    return header + struct.pack("<II", len(stream), state) + stream


def load_checkpoint(folder):
    """Prepare checkpoint tensors in the same order and layout as the Rust reader."""
    sd = torch.load(os.path.join(folder, "model_weights.ckpt"), map_location="cpu", weights_only=True)
    sd = {k: v.numpy().astype(np.float32) for k, v in sd.items() if v.dtype == torch.float32}
    # Word pieces in output order (SentencePiece notation: a leading U+2581 starts a word).
    with open(os.path.join(folder, "model_config.yaml"), encoding="utf-8") as f:
        vocab = [str(piece) for piece in yaml.safe_load(f)["decoder"]["vocabulary"]]
    assert len(vocab) + 1 == sd["decoder.decoder_layers.0.bias"].shape[0], len(vocab)

    tensors = []  # (name, array, quantise)

    def add(name, array, quantise=False):
        tensors.append((name, np.ascontiguousarray(array, dtype=np.float32), quantise))

    add("fb", sd["preprocessor.featurizer.fb"][0])
    add("window", sd["preprocessor.featurizer.window"])

    # Subsampling: two 3x3 stride-2 convolutions, then a linear layer.
    # Convolution weights go from [out][in][kh][kw] to [out][kh][kw][in], so a patch is read
    # as runs of channels from activations stored [time][freq][channel].
    add("sub.conv0.w", sd["encoder.pre_encode.conv.0.weight"].transpose(0, 2, 3, 1).reshape(176, -1), True)
    add("sub.conv0.b", sd["encoder.pre_encode.conv.0.bias"])
    add("sub.conv1.w", sd["encoder.pre_encode.conv.2.weight"].transpose(0, 2, 3, 1).reshape(176, -1), True)
    add("sub.conv1.b", sd["encoder.pre_encode.conv.2.bias"])
    # The linear layer reads channel * 20 + freq; reorder its columns to freq * 176 + channel.
    out_w = sd["encoder.pre_encode.out.weight"]
    channels = out_w.shape[1] // 20
    add("sub.out.w", out_w.reshape(-1, channels, 20).transpose(0, 2, 1).reshape(out_w.shape[0], -1), True)
    add("sub.out.b", sd["encoder.pre_encode.out.bias"])

    layers = len({k.split(".")[2] for k in sd if k.startswith("encoder.layers.")})
    for i in range(layers):
        p = f"encoder.layers.{i}."
        o = f"l{i}."
        for src, dst in [("norm_feed_forward1", "ff1.norm"), ("norm_self_att", "att.norm"), ("norm_conv", "conv.norm"),
                         ("norm_feed_forward2", "ff2.norm"), ("norm_out", "out.norm")]:
            add(o + dst + ".w", sd[p + src + ".weight"])
            add(o + dst + ".b", sd[p + src + ".bias"])
        for src, dst in [("feed_forward1", "ff1"), ("feed_forward2", "ff2")]:
            add(o + dst + ".l1.w", sd[p + src + ".linear1.weight"], True)
            add(o + dst + ".l1.b", sd[p + src + ".linear1.bias"])
            add(o + dst + ".l2.w", sd[p + src + ".linear2.weight"], True)
            add(o + dst + ".l2.b", sd[p + src + ".linear2.bias"])
        for name in ["q", "k", "v", "out"]:
            add(o + f"att.{name}.w", sd[p + f"self_attn.linear_{name}.weight"], True)
            add(o + f"att.{name}.b", sd[p + f"self_attn.linear_{name}.bias"])
        add(o + "att.pos.w", sd[p + "self_attn.linear_pos.weight"], True)
        add(o + "att.u", sd[p + "self_attn.pos_bias_u"])
        add(o + "att.v", sd[p + "self_attn.pos_bias_v"])
        add(o + "conv.pw1.w", sd[p + "conv.pointwise_conv1.weight"][:, :, 0], True)
        add(o + "conv.pw1.b", sd[p + "conv.pointwise_conv1.bias"])
        # Fold batch normalisation (inference form) into the depthwise convolution.
        gain = sd[p + "conv.batch_norm.weight"] / np.sqrt(sd[p + "conv.batch_norm.running_var"] + BN_EPS)
        dw = sd[p + "conv.depthwise_conv.weight"][:, 0, :] * gain[:, None]
        dw_b = (sd[p + "conv.depthwise_conv.bias"] - sd[p + "conv.batch_norm.running_mean"]) * gain + sd[p + "conv.batch_norm.bias"]
        add(o + "conv.dw.w", dw, True)
        add(o + "conv.dw.b", dw_b)
        add(o + "conv.pw2.w", sd[p + "conv.pointwise_conv2.weight"][:, :, 0], True)
        add(o + "conv.pw2.b", sd[p + "conv.pointwise_conv2.bias"])

    add("dec.w", sd["decoder.decoder_layers.0.weight"][:, :, 0], True)
    add("dec.b", sd["decoder.decoder_layers.0.bias"])

    return tensors, vocab, layers


def tensor_precision(name, quantise, mixed, int8=False):
    dtype = 1 if quantise and (int8 or mixed) else 0
    small = mixed in ("small", "au")
    if small and name == "sub.out.w":
        dtype = 7
    if quantise and mixed and name.startswith("l") and not name.endswith(".dw.w"):
        if mixed == "6-7":
            dtype = 6 if ".ff" in name else 7
        elif mixed in ("compact", "au"):
            dtype = 7
        elif small:
            dtype = 6
        else:
            dtype = int(mixed)
    half = small and name not in ("fb", "window")
    return dtype, half


def quantize_projection(rows, name):
    """Spend more bits on sensitive projections and the upper encoder layers.

    The step multipliers are based on relative squared CTC gradients on
    training speech. A smaller step puts more signed values in the rANS
    alphabet. Keep a 7-bit fallback for outliers, even for low-rate rows.
    """
    layer, projection = name.split(".", 1)
    index = int(layer[1:])
    factor = {
        "ff1.l1.w": 0.64, "ff1.l2.w": 1.6,
        "ff2.l1.w": 0.72, "ff2.l2.w": 1.6,
        "att.q.w": 1.4, "att.k.w": 1.4, "att.v.w": 0.9,
        "att.out.w": 1.0, "att.pos.w": 1.4,
        "conv.pw1.w": 0.95, "conv.pw2.w": 0.78,
    }[projection]
    if index == 15:
        factor = min(factor, 1.0)
    factor *= 1.14 if index < 6 else 0.88 if index >= 10 else 1.0
    step = 0.136 * factor
    rms = np.sqrt(np.mean(rows * rows, axis=1))
    rms = np.where(rms > 0, rms, 1.0)
    floor = np.abs(rows).max(axis=1) / 63

    # Fit each candidate scale to its rounded codes by least squares.
    # -log(scale / rms) approximates the distribution's coding cost.
    # For uniform rounding, MSE/variance is step^2/12, so the stationary
    # point of this rate-distortion objective is the target step.
    best = np.full(len(rows), np.inf, dtype=np.float32)
    scale = np.ones_like(rms)
    codes = np.zeros_like(rows, dtype=np.int8)
    for ratio in (1.0, *np.linspace(0.83, 1.22, 8)):
        trial = np.maximum(floor, rms * step * ratio)
        q = np.round(rows / trial[:, None])
        trial = (q * rows).sum(axis=1) / (q * q).sum(axis=1).clip(min=1)
        trial = np.where(trial > 0, trial, 1.0)
        q = np.clip(np.round(rows / trial[:, None]), -63, 63)
        mse = np.mean((q * trial[:, None] - rows) ** 2, axis=1)
        cost = mse / rms**2 - np.log(trial / rms) * (step**2 / 6)
        better = cost < best
        best[better] = cost[better]
        scale[better] = trial[better]
        codes[better] = q[better]
    return scale, codes


def quantize(array, dtype, mixed, name=None):
    rows = array.reshape(array.shape[0], -1)
    if mixed == "au" and dtype == 7:
        if not name:
            raise ValueError("The AU export requires the tensor name")
        if name != "sub.out.w":
            return quantize_projection(rows, name)
    peak = np.abs(rows).max(axis=1)
    limit = 127 if dtype == 1 else (1 << (dtype - 1)) - 1
    if dtype == 7 and mixed in ("compact", "small", "au"):
        limit = 51
    scale = np.where(peak > 0, peak / limit, 1.0).astype(np.float32)
    q = np.clip(np.round(rows / scale[:, None]), -limit, limit).astype(np.int8)
    return scale, q


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("folder")
    ap.add_argument("out")
    precision = ap.add_mutually_exclusive_group()
    precision.add_argument("--int8", action="store_true")
    precision.add_argument("--mixed", choices=["6", "6-7", "7", "compact", "small", "au"])
    ap.add_argument("--rans", action="store_true", help="entropy code quantized weights")
    ap.add_argument("--adaptation", help="NPZ of fine-tuned weights from finetune_conversation.py")
    ap.add_argument("--fixed-steps", action="store_true",
                    help="Use original AU encoder quantisation steps for quantisation-aware fine-tuning")
    ap.add_argument("--encoder-int8", action="store_true",
                    help="Larger AU comparison using 8-bit encoder projections")
    ap.add_argument("--ff-width", type=int, help="Width of both adapted FF layers in every block")
    ap.add_argument("--grid-reference", help="Initial widened NPZ defining the trained INT8 grid")
    args = ap.parse_args()
    if args.rans and not (args.int8 or args.mixed):
        ap.error("--rans requires --mixed or --int8")

    if args.fixed_steps and not args.adaptation:
        ap.error("--fixed-steps requires --adaptation")
    if args.encoder_int8 and (args.mixed != "au" or args.fixed_steps):
        ap.error("--encoder-int8 requires --mixed au without --fixed-steps")
    if args.ff_width is not None and (not args.adaptation or not args.encoder_int8
                                      or not 704 < args.ff_width <= 1408):
        ap.error("--ff-width requires a widened --adaptation and --encoder-int8")
    if args.grid_reference and not args.ff_width:
        ap.error("--grid-reference requires --ff-width")
    tensors, vocab, layers = load_checkpoint(args.folder)
    original = {k: a for k, a, _ in tensors}
    if args.adaptation:
        if args.mixed != "au" or not args.rans:
            ap.error("Conversation checkpoints require --mixed au --rans")
        shapes = {k: a.shape for k, a, _ in tensors}
        widened = {}
        if args.ff_width:
            for i in range(layers):
                for ff in (1, 2):
                    p = f"l{i}.ff{ff}."
                    widened[p+"l1.w"] = (args.ff_width, 176)
                    widened[p+"l1.b"] = (args.ff_width,)
                    widened[p+"l2.w"] = (176, args.ff_width)
            shapes.update(widened)
        with np.load(args.adaptation, allow_pickle=False) as checkpoint:
            updates = {}
            for key, a in checkpoint.items():
                if (shapes.get(key) != a.shape or a.dtype != np.float32
                        or not np.isfinite(a).all() or key in ("fb", "window")):
                    ap.error(f"Invalid adaptation tensor {key}")
                updates[key] = a
        if not updates:
            ap.error("Empty adaptation")
        if not widened.keys() <= updates.keys():
            ap.error("Incomplete widened checkpoint")
        tensors = [(k, updates.get(k, a), q) for k, a, q in tensors]
        if args.grid_reference:
            with np.load(args.grid_reference, allow_pickle=False) as ref:
                for k, a, q in tensors:
                    if q and k.startswith("l"):
                        if k not in ref or k not in updates:
                            ap.error(f"Missing quantised tensor {k}")
                        reference = ref[k]
                        if (reference.shape != a.shape or reference.dtype != np.float32
                                or not np.isfinite(reference).all()):
                            ap.error(f"Invalid grid tensor {k}")
                        original[k] = reference
    out = bytearray()
    out += b"STTW" + struct.pack("<II", 1, len(tensors))
    for name, array, quantise in tensors:
        raw = name.encode()
        dtype, half = tensor_precision(name, quantise, args.mixed, args.int8)
        if args.encoder_int8 and dtype == 7 and name.startswith("l"):
            dtype = 1
        fmt = "<f2" if half else "<f4"
        if args.mixed in ("small", "au") and name == "fb":
            dtype = 3
            indices = np.flatnonzero(array)
            payload = struct.pack("<H", len(indices))
            payload += b"".join(struct.pack("<Hf", i, array.flat[i]) for i in indices)
        elif dtype:
            if (args.fixed_steps or args.grid_reference) and name.startswith("l"):
                scale, _ = quantize(original[name], dtype, "au", name=name)
                scale = scale.astype(np.float16).astype(np.float32)
                limit = 127 if dtype == 1 else 63
                q = np.rint(array.reshape(len(scale), -1) / scale[:, None])
                q = q.clip(-limit, limit).astype(np.int8)
            else:
                scale, q = quantize(array, dtype, args.mixed, name=name)
            codes = q.tobytes() if dtype == 1 else pack_signed(q, dtype)
            if args.rans:
                packed = pack_rans(q)
                # Keep a bound on decoder expansion, even for constant tensors.
                if q.size <= 8 * len(packed) and len(packed) < len(codes):
                    dtype, codes = 2, packed
            payload = scale.astype(fmt).tobytes() + codes
        else:
            payload = array.astype(fmt).tobytes()
        if half:
            dtype |= 0x80
        out += struct.pack("<H", len(raw)) + raw + struct.pack("<BB", dtype, array.ndim)
        out += struct.pack(f"<{array.ndim}I", *array.shape) + payload
    out += struct.pack("<I", len(vocab))
    for piece in vocab:
        raw = piece.encode("utf-8")
        out += struct.pack("<H", len(raw)) + raw
    with open(args.out, "wb") as f:
        f.write(out)
    print(f"{args.out}: {len(tensors)} tensors, {len(vocab)} pieces, {len(out) / 1e6:.2f} MB, {layers} layers")


if __name__ == "__main__":
    main()
