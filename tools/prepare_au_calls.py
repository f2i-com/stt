"""Prepare a *test-only* Australian English benchmark with hesitations.

    python -m pip install requests
    python tools/prepare_au_calls.py
    node tools/bench_wasm.mjs --large --manifest=data/au_natural/apptek/transcripts.tsv

AppTek Call-Center Dialogues, CC BY-SA 4.0. For evaluation and analysis only.
https://huggingface.co/datasets/apptek-com/apptek_callcenter_dialogues
https://creativecommons.org/licenses/by-sa/4.0/

The short-form benchmark's normalised text omits hesitations. Keep its
published speaker-channel cuts but join them to the verbatim diarization
transcripts. Remove fragments marked with ~, lowercase, and split punctuation.
Keep contractions, repetitions, and fillers. This differs from leaderboard WER.
"""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import re
import wave

import requests


REVISION = "8e1faa723f9b65fccc1ffb701323ec707ceb3b97"
BASE = f"https://huggingface.co/datasets/apptek-com/apptek_callcenter_dialogues/resolve/{REVISION}"
METADATA = {
    "diarization": "4917f4faf471c0bd0873429f3677a20ab50fff6fbb053dab47213364d074a61e",
    "shortform": "225cd575c5ddd821ff395e9c765802e6ba18c6a47538cba35f8bf8061597d502",
    "test": "ab99f475bdd7a3650d97dfa92e8689f74c81afd3c2481be8c9a1ea3bbde871fb",
}
CHANNELS = {
    "en_AU_Aviation_1592663_channel1": "22b79683ce0f8047e1d9decc558f08297589a5d26b2e3509b6bbf3038718ffa7",
    "en_AU_Aviation_1592663_channel2": "afb4eb3c9980d01d138688a4ee75887ab509163d81b8cc8820be57fb2a158628",
    "en_AU_Banking_1592666_channel1": "28b87ffddf0a66c213bc15c824be00115da7b528f828210ddfb8a38657018331",
    "en_AU_Banking_1592666_channel2": "50e92955f5834d925d9f3b28a8bac02c5d507cf744d16d0c2c278f4bf7162679",
    "en_AU_DeliveryService_1585416_channel1": "243b268568a75de2b3d1e5d06ab4e5997d5b7aec77308279cadfbc01dcbada93",
    "en_AU_DeliveryService_1585416_channel2": "1097124df9697da15c53fad35cca270065052cb402f5cb79d9fe486bd946c936",
    "en_AU_Energy_1593471_channel1": "f7fe4a009784c1b8a4f8955d091117a06f6a300dfe78ef9492a26be597cf83bc",
    "en_AU_Energy_1593471_channel2": "731b7ccb42b86c606599068518071b7acde7c1ce3b53bc1c35eaa4546bf3a32c",
    "en_AU_Entertainment_1585414_channel1": "ca4a1ff6cc3ea2175bed1d72146282ba5bddcb691b5c5f7d23eec6ca7360d7b1",
    "en_AU_Entertainment_1585414_channel2": "ced6d81d1865cdfaf3d599b151cb452cc903f3c8980fc352dd5b56be8bcd6354",
    "en_AU_Finance_1586372_channel1": "83e8656fc239bb4199ed6f63966f4c940bb6aec324d282273b8a085d85693d89",
    "en_AU_Finance_1586372_channel2": "a29a5ac328a0180b8d9c653bba50d57c35121e787685675b9d92c8a6ff2fdb24",
    "en_AU_Health_1591707_channel1": "ca9d0471d3d758348ee51617cddcc09787be40dfc418d876d8abbce649bf3eaf",
    "en_AU_Health_1591707_channel2": "b2a73537e48f40439bea0fa058a75c1286cd51bec49125c3d2d358ea52ff3608",
    "en_AU_Hospitality_1585411_channel1": "b9c544d08232942aab8e7b481345c02eafcd001cf1e888da8297aaa46e5605d4",
    "en_AU_Hospitality_1585411_channel2": "6b5560d9286cc4f56d8e85c6f23f8e0d5f8e898074c2c0640a0f0ba479d837f2",
    "en_AU_RealEstate_1584853_channel1": "f3cdad821078ea4cd6e857d0bbe5f2e814fd093fc4b32c42fb854a356a13b03c",
    "en_AU_RealEstate_1584853_channel2": "8e5e1c10470f43db5d7968c15c08f7b65adec7af55c1daf45438250cae7d09a0",
    "en_AU_Retail_1591546_channel1": "ec2a29dce28dffa02ceba0cc6823add23609ed35332b40e233f53980e43f2e84",
    "en_AU_Retail_1591546_channel2": "ad4bcdad66533c219dc8a933336ec4bb567c4f3a36a5ca754a7f58aaf5d4489d"
}


def fetch(url, path, digest):
    if path.exists():
        data = path.read_bytes()
    else:
        print(f"Fetching {path.name}", flush=True)
        response = requests.get(f"{BASE}/{url}", timeout=120)
        response.raise_for_status()
        data = response.content
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Checksum mismatch for {path}")
    if not path.exists():
        path.write_bytes(data)
    return path


def prepare(root):
    dest, cache = root / "apptek", root / "cache"
    dest.mkdir(parents=True, exist_ok=True)
    cache.mkdir(exist_ok=True)

    def metadata(split):
        name = f"{split}/en-AU/metadata.jsonl"
        path = fetch(name, root / name.replace("/", "_"), METADATA[split])
        return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]

    channels = {Path(row["file_name"]).stem: row["speaker_id"] for row in metadata("test")}
    labels = {
        (Path(call["file_name"]).stem, s["speaker_id"], s["start"], s["end"]): s["text"]
        for call in metadata("diarization") for s in call["segments"]
    }
    segments = metadata("shortform")

    # Download the 20 source channels once, avoiding 1,127 individual audio requests.
    def channel(name):
        return fetch(f"test/en-AU/audio/{name}.wav", cache / f"{name}.wav", CHANNELS[name])

    with ThreadPoolExecutor(max_workers=4) as pool:
        files = dict(zip(CHANNELS, pool.map(channel, CHANNELS)))

    ids, speakers, lines, counts = set(), set(), [], Counter()
    frames = 0
    for row in segments:
        name = row["id"]
        key = (row["call_id"], row["speaker_id"], row["start"], row["end"])
        part = name.rsplit("_", 2)[0]
        if channels[part] != row["speaker_id"] or name in ids or not re.fullmatch(r"[A-Za-z0-9_]+", name):
            raise ValueError(f"Inconsistent segment ID or speaker in {name}")
        ids.add(name)
        speakers.add(row["speaker_id"])
        text = re.sub(r"\S*~\S*", " ", labels[key].lower())
        words = re.findall(r"[a-z]+(?:'[a-z]+)*", text)
        start, end = round(16000 * row["start"]), round(16000 * row["end"])
        with wave.open(str(files[part]), "rb") as source:
            if source.getparams()[:3] != (1, 2, 16000) or not words or not 0 <= start < end <= source.getnframes():
                raise ValueError(f"Invalid input for {name}")
            source.setpos(start)
            pcm = source.readframes(end - start)
        with wave.open(str(dest / f"{name}.wav"), "wb") as out:
            out.setparams((1, 2, 16000, 0, "NONE", "not compressed"))
            out.writeframes(pcm)
        frames += end - start
        lines.append(f"{name}\t{' '.join(words)}\n")
        counts.update(words)

    (dest / "transcripts.tsv").write_text("".join(lines), encoding="utf-8", newline="\n")
    print(f"{len(lines)} segments, {len(speakers)} speakers, {frames/16000:.2f} s, {sum(counts.values())} words")
    print({w: counts[w] for w in ("um", "uh", "ah", "er")})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--output", type=Path, default=Path("data/au_natural"))
    prepare(parser.parse_args().output)
