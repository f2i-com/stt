"""Make a small, read-only English backoff language model for Rust and WASM.

Input is the public-domain OpenSLR 11 pruned LibriSpeech trigram model.
Training and regeneration are independent of the evaluation recordings.
"""
import argparse
import gzip
import hashlib
import heapq
import io
from pathlib import Path
import struct
import urllib.request

from export_vocabulary import OUTPUT as VOCABULARY, fingerprint, pack_index, unpack_words


URL = "https://www.openslr.org/resources/11/3-gram.pruned.3e-7.arpa.gz"
SHA256 = "0e704566429c26e1557f5c4cff922c44655b4a39190bdfde08d71df363b856fe"
VOCABULARY_SHA256 = "68bda238635bfeddbb9dffde6b4c89d7ad6eecce1674f1af7027a201ae0dc278"
OUTPUT = Path(__file__).resolve().parents[1] / "models" / "english_context.bin"


def read_section(lines, order):
    for line in lines:
        if line.strip() == f"\\{order}-grams:".encode():
            break
    for line in lines:
        if not line.strip():
            break
        score, words, *rest = line.strip().lower().split(b"\t")
        if b"<" not in words:
            yield tuple(words.split()), (float(score), float(rest[0]) if rest else 0.0)


def prune(lines, counts=(32768, 100000, 24000)):
    # Keep common contexts by estimated joint probability. A retained triple
    # must have a retained history. Discard sentence markers because an audio
    # segment can start or end in the middle of a sentence.
    words = heapq.nlargest(counts[0], read_section(lines, 1), key=lambda p: p[1][0])
    unigram = {w: scores for (w,), scores in words}
    pairs = (
        ((x, y), scores)
        for (x, y), scores in read_section(lines, 2)
        if x in unigram and y in unigram
    )
    def pair_weight(item):
        (x, _), (score, _) = item
        return unigram[x][0] + score

    bigram = dict(heapq.nlargest(counts[1], pairs, key=pair_weight))
    triples = (
        ((x, y, z), scores)
        for (x, y, z), scores in read_section(lines, 3)
        if (x, y) in bigram and z in unigram
    )
    def triple_weight(item):
        (x, y, _), (score, _) = item
        return unigram[x][0] + bigram[x, y][0] + score

    trigram = dict(heapq.nlargest(counts[2], triples, key=triple_weight))
    assert tuple(map(len, (unigram, bigram, trigram))) == counts
    return unigram, bigram, trigram


def pack_scores(values):
    """Store four low bits per score, then two high bits. No rounding here."""
    if len(values) % 4 or not all(0 <= value < 64 for value in values):
        raise ValueError("English scores must fit the six-bit table layout")
    low = bytes((a & 15) | ((b & 15) << 4) for a, b in zip(*[iter(values)] * 2))
    high = bytes((a >> 4) | ((b >> 4) << 2) | ((c >> 4) << 4) | ((d >> 4) << 6)
                 for a, b, c, d in zip(*[iter(values)] * 4))
    return low + high


def serialize(unigram, bigram, trigram):
    # Use spelling-index positions for shared words. Reject a stale index
    # before assigning IDs, including for an offline --source export.
    data = VOCABULARY.read_bytes()
    if hashlib.sha256(data).hexdigest() != VOCABULARY_SHA256:
        raise ValueError("Run tools/export_vocabulary.py to refresh the spelling index")
    vocabulary = unpack_words(data)
    entries = {fingerprint(word): word for word in unigram}
    assert len(entries) == len(unigram)
    words = []
    out = bytearray()
    for start in range(0, len(vocabulary), 64):
        rank = len(words)
        mask = 0
        for bit, key in enumerate(vocabulary[start:start + 64]):
            if key in entries:
                words.append(entries.pop(key))
                mask |= 1 << bit
        out.extend(struct.pack("<HQ", rank, mask))
    # The remaining words (e.g. contractions) need their complete hash.
    assert len(entries) == 2180
    for key, word in sorted(entries.items()):
        out.extend(key)
        words.append(word)
    ids = {word: struct.pack(">H", i) for i, word in enumerate(words)}

    def append_scores(rows, backoff, base=0):
        # Scores are -log10(P) in sixteenths. The retained unigram costs
        # range from 38 to 87. All retained backoff costs are nonnegative.
        values = [round(-16 * cost) - base for cost, _ in rows]
        if backoff:
            values.extend(round(-16 * value) for _, value in rows)
        out.extend(pack_scores(values))

    append_scores([unigram[word] for word in words], True, base=32)
    # A pair starts with a word ID. A triple starts with a retained pair ID.
    history = {(word,): i for i, word in enumerate(words)}
    for table in (bigram, trigram):
        ordered = sorted(table, key=lambda seq: (history[seq[:-1]], ids[seq[-1]]))
        rows = [(history[seq[:-1]], ids[seq[-1]]) for seq in ordered]
        out.extend(pack_index(len(history), rows))
        append_scores([table[seq] for seq in ordered], table is bigram)
        history = {seq: i for i, seq in enumerate(ordered)}
    return bytes(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, help="existing .arpa.gz instead of downloading")
    args = parser.parse_args()
    if args.source:
        data = args.source.read_bytes()
    else:
        with urllib.request.urlopen(URL, timeout=60) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != SHA256:
        raise ValueError("Unexpected language model checksum")
    with gzip.GzipFile(fileobj=io.BytesIO(data)) as lines:
        result = serialize(*prune(lines))
    OUTPUT.write_bytes(result)
    print(f"Wrote {len(result):,} bytes to {OUTPUT}")


if __name__ == "__main__":
    main()
