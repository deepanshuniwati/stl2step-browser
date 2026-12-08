"""Run the native fidelity judge on an STL and a STEP.

This is the reference for the Rust judge. Both are given the same two
files, so their verdict fields can be compared directly.

    python web/tests/native_judge.py model.stl model.step
    python web/tests/native_judge.py model.stl model.step --repair off
"""

import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "engine"))

from mmm import fidelity, meshio, stepio  # noqa: E402
from mmm.pipeline import auto_tolerance  # noqa: E402
from mmm.report import NULL  # noqa: E402


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("stl")
    parser.add_argument("step")
    parser.add_argument("--quality", type=float, default=0.7)
    parser.add_argument("--tolerance", type=float, default=None)
    parser.add_argument("--repair", choices=["off", "auto", "aggressive"], default="auto")
    parser.add_argument("--no-recheck", action="store_true")
    parser.add_argument("--indent", type=int, default=2)
    args = parser.parse_args()

    bodies, info = meshio.load_and_prepare(
        str(args.stl), repair=args.repair, report=NULL
    )
    if not bodies:
        raise SystemExit("the mesh has no bodies")
    shells = bodies[0]
    shape = stepio.read_step(str(args.step))
    tolerance = args.tolerance or auto_tolerance(info.diag, "cad", args.quality)
    verdict = fidelity.judge(
        shape, shells, tolerance, recheck=not args.no_recheck
    )
    out = verdict.as_dict()
    out["diagonal"] = info.diag
    out["tolerance"] = tolerance
    out["bodies"] = len(bodies)
    out["shells"] = len(shells)
    out["triangles"] = int(sum(len(shell.F) for shell in shells))
    print(json.dumps(out, indent=args.indent, sort_keys=True))


if __name__ == "__main__":
    main()
