"""Pack the STT target speaker network in the existing STTW weight format."""
import argparse
from pathlib import Path
import struct

import numpy as np
import torch

from export_conformer import pack_rans, pack_signed


def export(model, bits, rans=False, half=False, half_decoder=False):
    out = bytearray(b"STTW" + struct.pack("<II", 1, len(model)))
    for key, tensor in model.items():
        prefix, part = key.rsplit(".", 1)
        name = (prefix + (".w" if part == "weight" else ".b")).encode()
        x = tensor.numpy().astype("<f4")
        if not np.isfinite(x).all():
            raise ValueError(f"Non-finite parameters in {key}")
        dtype = bits if x.ndim == 2 else 0
        if dtype:
            top = (1 << (bits - 1)) - 1
            scale = np.abs(x).max(axis=1).clip(min=1e-10) / top
            q = np.rint(x / scale[:, None]).clip(-top, top).astype(np.int8)
            codes = pack_signed(q, bits)
            if rans:
                packed = pack_rans(q)
                # Respect the weight reader's expansion limit for constant matrices.
                if q.size <= 8 * len(packed) and len(packed) < len(codes):
                    dtype, codes = 2, packed
            values = scale
        else:
            values, codes = x, b""
        # Preserve the speaker encoder exactly for existing voice profiles.
        reduced = half or (half_decoder and key.startswith(("merge.", "decode.")))
        if reduced:
            if np.any(np.abs(values) > np.finfo(np.float16).max):
                raise ValueError(f"Values in {key} exceed the float16 range")
            dtype |= 0x80
        payload = values.astype("<f2" if reduced else "<f4").tobytes() + codes
        out += struct.pack("<H", len(name)) + name
        out += struct.pack(f"<BB{x.ndim}I", dtype, x.ndim, *x.shape)
        out += payload
    return out + struct.pack("<I", 0)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--bits", type=int, choices=[6, 7], default=6)
    parser.add_argument("--rans", action="store_true", help="entropy code the quantized matrices")
    precision = parser.add_mutually_exclusive_group()
    precision.add_argument("--half", action="store_true", help="store scales, biases and normalization parameters in float16")
    precision.add_argument("--half-decoder", action="store_true", help="use float16 only for the mask decoder and merge layer")
    args = parser.parse_args()
    state = torch.load(args.checkpoint, map_location="cpu", weights_only=True)
    args.out.write_bytes(export(state, args.bits, args.rans, args.half, args.half_decoder))
