"""Compare the Rust judge with the native Python judge on the same files.

Each case is an STL and a STEP made from it. Both judges read the same pair,
so any difference is in the judge itself, not the converter.

    python web/tests/parity_judge.py model.stl model.step
    python web/tests/parity_judge.py --quality 0.7 a.stl a.step b.stl b.step

Exit status is non-zero when a verdict field disagrees beyond the bounds
below. The native judge is the reference.
"""

import argparse
import json
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PY = ROOT / "web" / "runtime" / "native" / "Scripts" / "python.exe"
if not PY.exists():
    PY = Path(sys.executable)
NATIVE = ROOT / "web" / "tests" / "native_judge.py"
RUST = ROOT / "rust" / "mesh-mix-engine" / "target" / "release" / "judge.exe"

FIELDS = ("ok", "within", "within2", "p99", "max", "wrong_way", "mesh_kind",
          "certainty", "local_max", "rechecked", "tolerance")


def run(command):
    start = time.perf_counter()
    completed = subprocess.run(command, capture_output=True, text=True)
    elapsed = time.perf_counter() - start
    if completed.returncode != 0:
        raise RuntimeError(
            f"{' '.join(map(str, command))}\n{completed.stderr.strip()}"
        )
    return json.loads(completed.stdout), elapsed


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("pairs", nargs="+", metavar="STL STEP")
    parser.add_argument("--quality", type=float, default=0.7)
    parser.add_argument("--repair", choices=["off", "auto", "aggressive"], default="auto")
    parser.add_argument("--no-recheck", action="store_true")
    args = parser.parse_args()
    if len(args.pairs) % 2:
        parser.error("give STL and STEP paths in pairs")

    failures = 0
    for index in range(0, len(args.pairs), 2):
        stl, step = (Path(value) for value in args.pairs[index:index + 2])
        native_command = [
            str(PY), str(NATIVE), str(stl), str(step),
            "--quality", str(args.quality), "--repair", args.repair,
        ]
        rust_command = [
            str(RUST), str(stl), str(step),
            "--quality", str(args.quality),
        ]
        if args.no_recheck:
            native_command.append("--no-recheck")
            rust_command.append("--no-recheck")
        native, native_time = run(native_command)
        rust, rust_time = run(rust_command)
        print(f"\n=== {stl.name} + {step.name}")
        print(f"native {native_time:.2f}s, rust {rust_time:.2f}s")
        print(f"{'field':14} {'native':>14} {'rust':>14} {'delta':>14}")
        for field in FIELDS:
            before = native.get(field)
            after = rust.get(field)
            if isinstance(before, (int, float)) and isinstance(after, (int, float)):
                delta = after - before
                print(f"{field:14} {before:14.6g} {after:14.6g} {delta:14.6g}")
            else:
                delta = "" if before == after else "DIFF"
                print(f"{field:14} {str(before):>14} {str(after):>14} {str(delta):>14}")
        problems = []
        if bool(native.get("ok")) != bool(rust.get("ok")):
            problems.append("ok")
        if native.get("mesh_kind") != rust.get("mesh_kind"):
            problems.append("mesh_kind")
        for field in ("within", "within2", "wrong_way"):
            if abs(float(native.get(field, 0)) - float(rust.get(field, 0))) > 0.01:
                problems.append(field)
        tolerance = max(float(native.get("tolerance", 1e-9)), 1e-9)
        for field in ("p99", "max"):
            before = float(native.get(field, 0))
            after = float(rust.get(field, 0))
            if abs(before - after) > max(0.2 * max(before, after), 2 * tolerance):
                problems.append(field)
        if abs(float(native.get("certainty", 1)) - float(rust.get("certainty", 1))) > 0.2:
            problems.append("certainty")
        if problems:
            failures += 1
            print(f"FAIL: {', '.join(problems)}")
        else:
            print("PASS")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
