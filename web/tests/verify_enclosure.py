"""Check the shelled enclosure end to end: STEP faces, native validity and judge.

The enclosure is a hollow CAD part: an outer shell with a rounded cavity whose
inner wall must face into the cavity. It also arrives with an open inner
ceiling, so the engine repairs the mesh before recognising surfaces. This
checks the two places that failed before:

- the written STEP must read back in OpenCASCADE as one valid solid with the
  native part's 52 faces (12 planes, 24 cylinders, 16 spheres), not the 57
  faces a domed repair patch produced; and
- both fidelity judges (native Python and Rust `judge.exe`), which repair and
  orient the STL the way the engine does, must pass the written STEP (`ok`,
  100% within tolerance, no wrong-way faces, no poor face).

Run after building the engine and making the CAD models:

    cargo build --release --manifest-path rust/mesh-mix-engine/Cargo.toml
    python tests/make_models.py cad
    python web/tests/verify_enclosure.py
"""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PY = ROOT / "web" / "runtime" / "native" / "Scripts" / "python.exe"
if not PY.exists():
    PY = Path(sys.executable)
CONVERT = ROOT / "rust" / "mesh-mix-engine" / "target" / "release" / "mm-convert.exe"
RUST_JUDGE = ROOT / "rust" / "mesh-mix-engine" / "target" / "release" / "judge.exe"
NATIVE_JUDGE = ROOT / "web" / "tests" / "native_judge.py"
MODEL = ROOT / "tests" / "models" / "cad_enclosure_shell.stl"

# The native engine's own STEP for the same STL.
EXPECTED_FACES = 52
EXPECTED_KINDS = {"GeomAbs_Plane": 12, "GeomAbs_Cylinder": 24, "GeomAbs_Sphere": 16}
EXPECTED_VOLUME = 16410.182861


def fail(message):
    raise SystemExit(f"FAIL: {message}")


def check_step(step):
    from OCP.BRepAdaptor import BRepAdaptor_Surface
    from OCP.BRepCheck import BRepCheck_Analyzer
    from OCP.BRepGProp import BRepGProp
    from OCP.GProp import GProp_GProps
    from OCP.IFSelect import IFSelect_RetDone
    from OCP.STEPControl import STEPControl_Reader
    from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
    from OCP.TopExp import TopExp_Explorer
    from OCP.TopoDS import TopoDS

    reader = STEPControl_Reader()
    if reader.ReadFile(str(step)) != IFSelect_RetDone:
        fail(f"OpenCASCADE could not read {step}")
    if reader.TransferRoots() != 1:
        fail("the STEP does not transfer one root")
    shape = reader.OneShape()
    if not BRepCheck_Analyzer(shape).IsValid():
        fail("OpenCASCADE reports an invalid shape")

    solids = 0
    explorer = TopExp_Explorer(shape, TopAbs_SOLID)
    while explorer.More():
        solids += 1
        explorer.Next()
    if solids != 1:
        fail(f"expected one solid, got {solids}")

    kinds = {}
    faces = 0
    explorer = TopExp_Explorer(shape, TopAbs_FACE)
    while explorer.More():
        faces += 1
        kind = BRepAdaptor_Surface(TopoDS.Face(explorer.Current())).GetType().name
        kinds[kind] = kinds.get(kind, 0) + 1
        explorer.Next()
    if faces != EXPECTED_FACES:
        fail(f"expected {EXPECTED_FACES} faces, got {faces} {kinds}")
    if kinds != EXPECTED_KINDS:
        fail(f"expected {EXPECTED_KINDS}, got {kinds}")

    properties = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, properties)
    volume = properties.Mass()
    if abs(volume - EXPECTED_VOLUME) > 1.0:
        fail(f"volume {volume:.6f} is not the native part's {EXPECTED_VOLUME:.6f}")
    return faces, kinds, volume


def judge(command, name):
    completed = subprocess.run(command, capture_output=True, text=True)
    if completed.returncode != 0:
        fail(completed.stderr.strip() or f"the {name} judge failed")
    verdict = json.loads(completed.stdout)
    if not verdict.get("ok"):
        fail(f"the {name} judge fails the STEP: {json.dumps(verdict, sort_keys=True)}")
    if verdict.get("face_poor"):
        fail(f"the {name} judge names a poor face: {verdict.get('face_off')}")
    if verdict.get("within", 0.0) < 0.999:
        fail(
            f"the {name} judge has only {100 * verdict['within']:.1f}% of the "
            "mesh within tolerance"
        )
    if verdict.get("wrong_way", 0.0) != 0.0:
        fail(f"the {name} judge puts {100 * verdict['wrong_way']:.1f}% the wrong way")
    return verdict


def check_judges(step):
    native = judge([str(PY), str(NATIVE_JUDGE), str(MODEL), str(step)], "native")
    rust = judge([str(RUST_JUDGE), str(MODEL), str(step)], "Rust")
    return native, rust


def main():
    if not CONVERT.exists():
        fail(f"{CONVERT} is not built; run cargo build --release first")
    if not MODEL.exists():
        fail(f"{MODEL} is missing; run python tests/make_models.py cad first")

    with tempfile.TemporaryDirectory() as directory:
        step = Path(directory) / "enclosure.step"
        completed = subprocess.run(
            [str(CONVERT), str(MODEL), str(step)], capture_output=True, text=True
        )
        if completed.returncode != 0:
            fail(completed.stderr.strip() or "mm-convert failed")
        report = json.loads(completed.stdout)

        if report.get("faces") != EXPECTED_FACES:
            fail(f"the engine reports {report.get('faces')} faces, not {EXPECTED_FACES}")
        if report.get("planes") != EXPECTED_KINDS["GeomAbs_Plane"]:
            fail(f"the engine reports {report.get('planes')} planes")
        if not report.get("judge", {}).get("ok"):
            fail(f"the engine's judge fails: {report.get('judge')}")
        if report.get("judge", {}).get("wrong_way", 0.0) != 0.0:
            fail(f"the engine's judge reports wrong-way faces: {report.get('judge')}")
        if report.get("step_faces") != EXPECTED_FACES:
            fail(f"the STEP read-back has {report.get('step_faces')} faces")

        faces, kinds, volume = check_step(step)
        native, rust = check_judges(step)

    print(
        f"PASS: {faces} faces {kinds}, {volume:.6f} mm3; "
        f"native judge ok, {100 * native['within']:.1f}% within "
        f"{2 * native['tolerance']:.3f} mm, largest gap {native['max']:.3f} mm; "
        f"Rust judge ok, largest gap {rust['max']:.3f} mm"
    )


if __name__ == "__main__":
    main()
