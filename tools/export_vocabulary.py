"""Build the compact English spelling index used by the optional Rust decoder.

Source: david47k/top-english-wordlists (Google Books Ngrams, CC BY 3.0).
See models/README.md for attribution. Only needed to regenerate the checked-in file.
"""
import hashlib
from itertools import accumulate
from pathlib import Path
import struct
import urllib.request

SOURCE = (
    "https://raw.githubusercontent.com/david47k/top-english-wordlists/"
    "b7585f32cee8e140001054ad5b0bbf373245c360/top_english_words_lower_100000.txt"
)
SHA256 = "92a1379beb9399073a2b19b1d7b22bf90384f63baa9e4dde921fc540e70106c7"


OUTPUT = Path(__file__).resolve().parents[1] / "models" / "english_words.bin"
WORDS = 97592


def fingerprint(word):
    """FNV-1a, big endian for bytewise binary search in the WASM data segment."""
    value = 2166136261
    for byte in word:
        value = ((value ^ byte) * 16777619) & 0xFFFFFFFF
    return value.to_bytes(4, "big")


def pack_index(heads, rows):
    """Index sorted (prefix, suffix) keys. The bitstream has one set bit per
    prefix boundary and one zero per row. Sample every 64th boundary for
    direct access. Scores, if present, follow the 16-bit suffix column.
    """
    counts = [0] * heads
    for head, _ in rows:
        counts[head] += 1
    bits = bytearray((heads + len(rows) + 8) // 8 + 8)  # pad the last u64 read
    samples = bytearray()
    for i, start in enumerate(accumulate(counts, initial=0)):
        pos = start + i
        bits[pos // 8] |= 1 << (pos % 8)
        if i < heads and i % 64 == 0:
            samples.extend(struct.pack("<I", pos))
    return samples + bits + b"".join(suffix for _, suffix in rows)


def pack_words(index):
    assert len(index) == WORDS
    rows = [(int.from_bytes(key[:2], "big"), key[2:]) for key in index]
    return pack_index(65536, rows)


def unpack_words(data):
    """Recover the sorted fingerprints for the optional context exporter."""
    tails = memoryview(data)[-2 * WORDS:]
    prefix = -1
    keys = []
    for byte in data[4 * (65536 // 64):]:
        for bit in range(8):
            if byte & (1 << bit):
                prefix += 1
                if prefix == 65536:
                    assert len(keys) == WORDS
                    return keys
            else:
                i = 2 * len(keys)
                keys.append(struct.pack(">H", prefix) + tails[i:i + 2])
    raise ValueError("Invalid spelling index")


def main():
    with urllib.request.urlopen(SOURCE, timeout=30) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != SHA256:
        raise ValueError("Unexpected vocabulary source checksum")
    words = {w for w in data.splitlines() if w.isalpha() and w.islower()}
    index = sorted({fingerprint(w) for w in words})
    result = pack_words(index)
    assert unpack_words(result) == index
    OUTPUT.write_bytes(result)
    print(f"Wrote {len(index)} fingerprints for {len(words)} words to {OUTPUT}")


if __name__ == "__main__":
    main()
