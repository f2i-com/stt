"""Compare paired AppTek runs of tools/bench_wasm.mjs --by-call --fillers.

For example, run
    python tools/compare_au_calls.py target/au-modern/file.log target/au-local/file.log
The input is a pair of benchmark logs. No transcript text is used.
"""
import argparse
from pathlib import Path
import random
import re


def read_log(filename):
    log = Path(filename).read_text(encoding="utf8")
    rows = re.findall(r"^  (en_AU_\w+_\d+) [\d.]+% WER (\d+) errors in (\d+) words across (\d+) recordings$", log, re.M)
    data = {name: (int(e), int(n), int(k)) for name, e, n, k in rows}
    total = re.findall(r"^(\S+\.wasm .*?) [\d.]+% WER (\d+) errors in (\d+) words across (\d+) recordings$", log, re.M)
    if not rows or len(data) != len(rows) or len(total) != 1:
        raise ValueError(f"{filename} needs exactly one run with unique --by-call entries")
    header, *numbers = total[0]
    if tuple(map(int, numbers)) != tuple(map(sum, zip(*data.values()))):
        raise ValueError("Combined call counts differ from the overall result")
    return header, data


def compare(before, after):
    first, a = read_log(before)
    second, b = read_log(after)
    if first.split(maxsplit=1)[1] != second.split(maxsplit=1)[1]:
        raise ValueError("Use the same benchmark manifest, mode and options for both runs")
    if set(a) != set(b) or any(a[k][1:] != b[k][1:] for k in a):
        raise ValueError("Mismatched calls, reference lengths or recording counts")
    ordered = sorted(a)
    changes = [(b[k][0] - a[k][0], a[k][1]) for k in ordered]
    n = sum(count for _, count in changes)
    for name, data in ((first, a), (second, b)):
        errors = sum(e for e, _, _ in data.values())
        print(f"{name}   {errors}/{n} = {100*errors/n:.3f}%")
    wins = sum(d < 0 for d, _ in changes)
    ties = sum(d == 0 for d, _ in changes)
    print(f"{wins} improved, {ties} unchanged, {len(changes)-wins-ties} worse")
    for key in ordered:
        print(f"{key}  {a[key][1]} words  {a[key][0]/a[key][1]:.2%} -> {b[key][0]/a[key][1]:.2%}")
    # Preserve both channels of each call and pair the models within the call.
    rng = random.Random(42)
    def delta(sample):
        return 100 * sum(d for d, _ in sample) / sum(n for _, n in sample)
    draws = sorted(delta(rng.choices(changes, k=len(changes))) for _ in range(20_000))
    print(f"Change {delta(changes):+.3f} percentage points. "
          f"Paired call bootstrap 95% range [{draws[500]:+.3f}, {draws[19499]:+.3f}]")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    args = parser.parse_args()
    compare(args.before, args.after)
