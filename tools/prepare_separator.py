"""Prepare the two 16 kHz training corpora for STT's target speaker separator.

    python tools/prepare_separator.py --commands data/speech_commands_full --libri data/train-clean-5.tar.gz --out target/sepdata

Requires NumPy and soundfile. The optional cache contains about 3.25 GB of
speaker-grouped PCM and indexes. Run train_separator.py directly on the sources
to keep the intermediate files only for the duration of training.

Sources (both CC BY 4.0, https://creativecommons.org/licenses/by/4.0/):
- Pete Warden, Google Speech Commands v0.02, training speakers only.
  https://storage.googleapis.com/download.tensorflow.org/data/speech_commands_v0.02.tar.gz
- Vassil Panayotov et al., LibriSpeech, Mini LibriSpeech train-clean-5.
  https://www.openslr.org/31/
"""
import argparse
from collections import defaultdict
import hashlib
import io
from pathlib import Path
import random
import tarfile
from tempfile import TemporaryDirectory

import numpy as np
import soundfile as sf


# Digests of the original split lists and the complete OpenSLR 31 archive.
LIBRI_SHA256 = "47805806c8b15f7549f3c51bd6b7da72ec0128a34d32830c8014a88658c0292d"
SPLITS = {
    "testing_list.txt": "2d17c6b3faf63be43eda93cfeb0c747cfd79b7b236282039dbac65a2cb5f1df5",
    "validation_list.txt": "5747407275538b4056e823982f0db1fc993776ab532048196a19be701bdc87d2",
}
# Hash the little-endian PCM and index values separately. NumPy's file header
# can change between releases without changing the training data.
DIGESTS = {
    "words": (
        "7d7ba1308aaaaf88cee6b4791646c9e5ffb49fe971cf4c464b600fad92858340",
        "c8864c2073ff788d489b9c08c2f024a5542b78b8bebdb778f7c2e444a41d63fa",
    ),
    "books": (
        "ab4a2d2570629a1b565f68e565db826e4c17d70b7d6c16c3616f480289460d51",
        "cb9c75d45673596dc24a497374378f4a865d4e0ed46ce4ca3a139ad01bf9fdf4",
    ),
}


def verify(path, expected):
    digest = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            digest.update(chunk)
    if digest.hexdigest() != expected:
        raise ValueError(f"SHA-256 mismatch for {path}. Check the dataset version and completeness.")


def checked_index(folder, name):
    pcm_hash, index_hash = DIGESTS[name]
    verify(folder / f"{name}.raw", pcm_hash)
    index = np.load(folder / f"{name}.npy", allow_pickle=False)
    if (index.ndim != 2 or index.shape[1] != 2 or index.dtype != np.dtype("<i8")
            or hashlib.sha256(index.tobytes()).hexdigest() != index_hash):
        raise ValueError(f"Invalid {name} speaker index. Rebuild the cache with prepare_separator.py.")
    return index


def read_audio(source):
    samples, rate = sf.read(source, dtype="int16")
    if rate != 16_000 or samples.ndim != 1:
        raise ValueError(f"Expected 16 kHz mono audio in {source}")
    return samples.astype("<i2", copy=False)


def commands(folder):
    # Exclude whole speakers, even if some of their clips are absent from a list.
    excluded = set()
    for name, checksum in SPLITS.items():
        path = folder / name
        verify(path, checksum)
        for line in path.read_text(encoding="utf-8").splitlines():
            excluded.add(Path(line).stem.split("_")[0])

    speakers = defaultdict(list)
    for path in sorted(folder.glob("*/*.wav")):
        if path.parent.name.startswith("_"):
            continue
        speaker = path.stem.split("_")[0]
        if speaker not in excluded:
            speakers[speaker].append(path)

    rng = random.Random(149)
    for files in speakers.values():
        if len(files) >= 10:
            rng.shuffle(files)
            yield (read_audio(path) for path in files)


def libri(archive):
    # Stream the archive in its original speaker order, never extracting to disk.
    with tarfile.open(archive, mode="r|gz") as data:
        speaker = None
        utterances = []
        for member in data:
            if not member.isfile() or not member.name.endswith(".flac"):
                continue
            current = Path(member.name).name.split("-")[0]
            if current != speaker:
                if utterances:
                    yield utterances
                speaker = current
                utterances = []
            with data.extractfile(member) as stream:
                utterances.append(read_audio(io.BytesIO(stream.read())))
        if utterances:
            yield utterances


def save(folder, name, groups):
    offsets = []
    pos = 0
    with (folder / f"{name}.raw").open("wb") as out:
        for group in groups:
            start = pos
            for samples in group:
                samples.tofile(out)
                pos += len(samples)
            if pos - start >= 120_000:
                offsets.append((start, pos - start))
    np.save(folder / f"{name}.npy", np.asarray(offsets, dtype="<i8"))
    print(f"{name}: {len(offsets)} speakers, {pos / 16_000 / 3600:.2f} hours", flush=True)


def prepare(commands_dir, libri_archive, folder):
    verify(libri_archive, LIBRI_SHA256)
    save(folder, "words", commands(commands_dir))
    save(folder, "books", libri(libri_archive))


def add_sources(parser):
    parser.add_argument("--commands", type=Path, help="extracted Speech Commands v0.02 directory")
    parser.add_argument("--libri", type=Path, help="OpenSLR 31 train-clean-5.tar.gz archive")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    add_sources(parser)
    parser.add_argument("--out", type=Path, required=True, help="directory for the reusable training cache")
    args = parser.parse_args()
    if not args.commands or not args.libri:
        parser.error("both --commands and --libri are required")
    try:
        args.out.mkdir(parents=True, exist_ok=True)
        with TemporaryDirectory(dir=args.out) as tmp:
            folder = Path(tmp)
            prepare(args.commands, args.libri, folder)
            for name in DIGESTS:
                checked_index(folder, name)
            for path in folder.iterdir():
                path.replace(args.out / path.name)
    except (OSError, ValueError, tarfile.TarError, sf.SoundFileError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
