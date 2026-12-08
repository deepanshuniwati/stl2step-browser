"""Phase 4 parity harness for the complex CAD models.

Runs the native Python/OCP engine and the Rust ``mm-convert`` binary on the
same STL, reads both STEP files back with OpenCASCADE, and compares faces,
surface types, volume and both fidelity judges.  The native STEP is cached in
``tests/out/<name>.cad.step`` and reused while it is newer than the STL, so a
rerun only pays the native conversion cost for models that changed or that
were never converted.

Typical use from the repository root::

    python web/tests/parity_cad.py --native-timeout 300
    python web/tests/parity_cad.py --models cad_gear,cad_plate_holes
    python web/tests/parity_cad.py --force-native --max-face-factor 3
    python web/tests/parity_cad.py --no-native-judge --no-gate

The native judge is ``web/tests/native_judge.py`` with
``DESIGN_VERDICT_FACE=1`` so its per-face ``face_poor`` rule is comparable
with the Rust judge.  The Rust judge fields come from the conversion report
(the in-memory judge the browser uses).  The native judge reads the *Rust*
STEP, independently of the Rust kernel.

Exit status is non-zero when the gate is on and a model has an invalid OCP
solid, a Rust judge failure, a native judge failure, more than
``--max-face-factor`` times the native face count, or more than
``--max-volume-delta`` relative volume difference.  A native conversion
timeout is reported as a known limit and is not a gate failure unless
``--fail-on-native-timeout`` is given; a Rust timeout always is.

Generated STEP/JSON files go under ``output/playwright/phase4`` and the
native cache under ``tests/out``; both are ignored by git.
"""

import argparse
import json
import math
import os
import struct
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MODELS = ROOT / "tests" / "models"
OUT = ROOT / "tests" / "out"
ARTIFACTS = ROOT / "output" / "playwright" / "phase4"
ENGINE = ROOT / "engine" / "mmm_engine.py"
NATIVE_JUDGE = ROOT / "web" / "tests" / "native_judge.py"
RUST_DIR = ROOT / "rust" / "mesh-mix-engine" / "target" / "release"

SURFACE_KEYS = ("plane", "cylinder", "cone", "sphere", "torus", "bspline", "other")
SURFACE_LABELS = {
    "GeomAbs_Plane": "plane",
    "GeomAbs_Cylinder": "cylinder",
    "GeomAbs_Cone": "cone",
    "GeomAbs_Sphere": "sphere",
    "GeomAbs_Torus": "torus",
    "GeomAbs_BSplineSurface": "bspline",
    "GeomAbs_BezierSurface": "bspline",
}


# --------------------------------------------------------------------------
# small helpers


def default_python():
    """The interpreter that owns the native engine and OCP."""
    for name in ("MMM_PYTHON", "PYTHON"):
        value = os.environ.get(name)
        if value and Path(value).exists():
            return Path(value)
    for candidate in (
        ROOT / "web" / "runtime" / "native" / "Scripts" / "python.exe",
        ROOT / "web" / "runtime" / "native" / "bin" / "python",
        ROOT / ".venv" / "Scripts" / "python.exe",
        ROOT / ".venv" / "bin" / "python",
    ):
        if candidate.exists():
            return candidate
    return Path(sys.executable)


def rust_program(name, directory=None):
    directory = Path(directory) if directory else RUST_DIR
    for suffix in (".exe", ""):
        candidate = directory / (name + suffix)
        if candidate.exists():
            return candidate
    return directory / name


def tail(text, limit=1200):
    text = (text or "").strip()
    return text if len(text) <= limit else "..." + text[-limit:]


def _kill_tree(process):
    """Kill a process and its children, without waiting forever."""
    try:
        if os.name == "nt":
            subprocess.run(
                ["taskkill", "/F", "/T", "/PID", str(process.pid)],
                capture_output=True,
                timeout=10,
            )
        else:
            import signal

            os.killpg(os.getpgid(process.pid), signal.SIGKILL)
    except (OSError, subprocess.SubprocessError):
        pass
    try:
        process.kill()
    except OSError:
        pass


def run(command, timeout, env=None):
    """Run a command, never letting it or its children outlive the timeout."""
    command = [str(part) for part in command]
    started = time.perf_counter()
    options = {}
    if os.name != "nt":
        options["start_new_session"] = True
    try:
        process = subprocess.Popen(
            command,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            env=env,
            **options,
        )
    except OSError as error:
        return {
            "status": "error",
            "returncode": None,
            "seconds": round(time.perf_counter() - started, 3),
            "stdout": "",
            "stderr": str(error),
            "command": command,
        }
    try:
        stdout, stderr = process.communicate(timeout=timeout)
        status = "ok" if process.returncode == 0 else "error"
        return {
            "status": status,
            "returncode": process.returncode,
            "seconds": round(time.perf_counter() - started, 3),
            "stdout": stdout,
            "stderr": stderr,
            "command": command,
        }
    except subprocess.TimeoutExpired:
        _kill_tree(process)
        try:
            stdout, stderr = process.communicate(timeout=10)
        except subprocess.TimeoutExpired:
            try:
                process.kill()
            except OSError:
                pass
            try:
                stdout, stderr = process.communicate(timeout=2)
            except subprocess.TimeoutExpired:
                stdout, stderr = "", ""
        return {
            "status": "timeout",
            "returncode": None,
            "seconds": round(time.perf_counter() - started, 3),
            "stdout": stdout,
            "stderr": stderr,
            "command": command,
        }


def json_objects(text):
    """Every complete JSON object in a line-oriented stream, in order."""
    found = []
    for line in (text or "").splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            found.append(json.loads(line))
        except json.JSONDecodeError:
            pass
    return found


def last_json_object(text):
    """The last JSON object in a stream, accepting pretty-printed output."""
    objects = json_objects(text)
    if objects:
        return objects[-1]
    stripped = (text or "").strip()
    if not stripped:
        return None
    try:
        return json.loads(stripped)
    except json.JSONDecodeError:
        pass
    start, end = stripped.find("{"), stripped.rfind("}")
    if start >= 0 and end > start:
        try:
            return json.loads(stripped[start:end + 1])
        except json.JSONDecodeError:
            pass
    return None


# --------------------------------------------------------------------------
# OCP inspection


def _load_ocp():
    """Import the native modules once, after putting engine/ on the path."""
    engine_dir = str(ROOT / "engine")
    if engine_dir not in sys.path:
        sys.path.insert(0, engine_dir)
    try:
        from mmm import stepio  # noqa: F401
        from OCP.BRepAdaptor import BRepAdaptor_Surface
        from OCP.TopAbs import TopAbs_FACE
        from OCP.TopExp import TopExp
        from OCP.TopoDS import TopoDS
        from OCP.collections import (
            IndexedMap_TopoDS_Shape_TopTools_ShapeMapHasher as FaceMap,
        )
    except Exception as error:  # pragma: no cover - depends on the install
        raise SystemExit(
            "This Python cannot import the native engine and OCP "
            f"({error}). Pass --python pointing at web/runtime/native or the "
            "project .venv."
        )
    return {
        "stepio": stepio,
        "BRepAdaptor_Surface": BRepAdaptor_Surface,
        "TopAbs_FACE": TopAbs_FACE,
        "TopExp": TopExp,
        "TopoDS": TopoDS,
        "FaceMap": FaceMap,
    }


_OCP = None


def surface_counts(shape):
    ocp = _OCP
    mapping = ocp["FaceMap"]()
    ocp["TopExp"].MapShapes_s(shape, ocp["TopAbs_FACE"], mapping)
    counts = {key: 0 for key in SURFACE_KEYS}
    for index in range(1, mapping.Size() + 1):
        face = ocp["TopoDS"].Face(mapping.FindKey(index))
        kind = str(ocp["BRepAdaptor_Surface"](face, False).GetType()).split(".")[-1]
        counts[SURFACE_LABELS.get(kind, "other")] += 1
    return counts


def inspect_step(path):
    """Face count, surface types, volume and OCP validity from a STEP file."""
    global _OCP
    if _OCP is None:
        _OCP = _load_ocp()
    stepio = _OCP["stepio"]
    path = Path(path)
    try:
        shown = str(path.relative_to(ROOT))
    except ValueError:
        shown = str(path)
    try:
        shape = stepio.read_step(str(path))
        stats = stepio.shape_stats(shape)
        counts = surface_counts(shape)
        volume = stepio.volume(shape)
        return {
            "path": shown,
            "faces": stats["faces"],
            "solids": stats["solids"],
            "shells": stats["shells"],
            "edges": stats["edges"],
            "valid": bool(stepio.is_valid(shape)),
            "volume": volume,
            "surface_counts": counts,
            "surface_counts_total": sum(counts.values()),
        }
    except Exception as error:
        return {
            "path": shown,
            "error": f"{type(error).__name__}: {error}",
            "valid": False,
            "solids": 0,
            "faces": None,
            "volume": None,
            "surface_counts": {key: None for key in SURFACE_KEYS},
        }


# --------------------------------------------------------------------------
# mesh volume (independent reference when the native conversion is missing)


def stl_mesh_volume(path):
    """Absolute signed volume of an STL, binary or ASCII."""
    data = Path(path).read_bytes()
    if len(data) >= 84:
        triangles = struct.unpack_from("<I", data, 80)[0]
        if triangles and 84 + 50 * triangles == len(data):
            try:
                import numpy as np
            except Exception:
                return None
            records = np.frombuffer(
                data, dtype=np.uint8, count=50 * triangles, offset=84
            ).reshape(triangles, 50)
            vertices = np.frombuffer(
                records[:, 12:48].tobytes(), dtype="<f4"
            ).reshape(triangles, 3, 3).astype(np.float64)
            return abs(
                float(
                    np.einsum(
                        "ij,ij->i", vertices[:, 0], np.cross(vertices[:, 1], vertices[:, 2])
                    ).sum()
                    / 6.0
                )
            )
    vertices = []
    total = 0.0
    for line in data.decode("utf-8", "replace").splitlines():
        words = line.strip().split()
        if len(words) == 4 and words[0].lower() == "vertex":
            try:
                vertices.append(tuple(float(value) for value in words[1:4]))
            except ValueError:
                vertices = []
                continue
            if len(vertices) == 3:
                ax, ay, az = vertices[0]
                bx, by, bz = vertices[1]
                cx, cy, cz = vertices[2]
                total += (
                    ax * (by * cz - bz * cy)
                    + ay * (bz * cx - bx * cz)
                    + az * (bx * cy - by * cx)
                ) / 6.0
                vertices = []
    return abs(total) if total else None


# --------------------------------------------------------------------------
# native and Rust conversions


def native_cache(name):
    return OUT / f"{name}.cad.step"


def cache_is_fresh(stl, step):
    if not step.exists() or step.stat().st_size == 0:
        return False
    return step.stat().st_mtime >= stl.stat().st_mtime


def convert_native(python, stl, step, timeout):
    step.parent.mkdir(parents=True, exist_ok=True)
    if step.exists():
        step.unlink()
    command = [
        python,
        ENGINE,
        "convert",
        stl,
        "-o",
        step,
        "--preset",
        "cad",
        "--json",
    ]
    result = run(command, timeout)
    report = None
    for event in json_objects(result["stdout"]):
        if event.get("event") == "result":
            report = event
    result["native_report"] = report
    if result["status"] == "ok" and (report is None or not step.exists()):
        result["status"] = "error"
        result["error"] = "the native engine did not report a result or write a STEP"
    return result


def convert_rust(mm_convert, stl, step, timeout):
    step.parent.mkdir(parents=True, exist_ok=True)
    if step.exists():
        step.unlink()
    result = run([mm_convert, stl, step], timeout)
    report = last_json_object(result["stdout"])
    result["report"] = report
    if result["status"] == "ok" and (report is None or not step.exists()):
        result["status"] = "error"
        result["error"] = "mm-convert did not print a report or write a STEP"
    return result


def native_judge(python, stl, step, timeout, quality, use_face_rule):
    environment = os.environ.copy()
    if use_face_rule:
        environment["DESIGN_VERDICT_FACE"] = "1"
    command = [
        python,
        NATIVE_JUDGE,
        stl,
        step,
        "--quality",
        str(quality),
    ]
    result = run(command, timeout, env=environment)
    verdict = last_json_object(result["stdout"])
    result["verdict"] = verdict
    if result["status"] == "ok" and verdict is None:
        result["status"] = "error"
        result["error"] = "native_judge printed no JSON"
    return result


# --------------------------------------------------------------------------
# model selection


def model_order(path):
    """The bevel gear is a known long timeout; run it last."""
    return (1 if "bevel" in path.stem else 0, path.stem)


def select_models(args):
    if not MODELS.is_dir():
        raise SystemExit(
            f"{MODELS} does not exist. Generate the suite with "
            f"`{sys.executable} tests/make_models.py` first."
        )
    if args.suite == "cad":
        names = sorted(MODELS.glob("cad_*.stl"))
    elif args.suite == "sweeps":
        # make_models.py's "sweeps" preset writes cad_cam_fillet and
        # cad_tube_fillet under cad_*; also accept explicit sweep_* files if
        # a future suite adds them.
        sweeps = set()
        if (ROOT / "tests" / "make_models.py").exists():
            sweeps = {"cad_cam_fillet", "cad_tube_fillet"}
        names = sorted(
            path
            for path in MODELS.glob("*.stl")
            if path.stem in sweeps or path.stem.startswith("sweep_")
        )
    else:
        names = sorted(
            path
            for path in MODELS.glob("*.stl")
            if path.stem.startswith("cad_") or path.stem.startswith("sweep_")
        )
    if args.models:
        wanted = [word.strip() for word in args.models.split(",") if word.strip()]
        names = [path for path in names if any(word in path.stem for word in wanted)]
    names.sort(key=model_order)
    if not names:
        raise SystemExit("no models matched")
    return names


# --------------------------------------------------------------------------
# reporting


def compact_counts(counts):
    if not counts:
        return "-"
    return "/".join(str(counts.get(key) or 0) for key in SURFACE_KEYS)


def judge_word(status, verdict):
    if status == "timeout":
        return "TIMEOUT"
    if status == "skipped-multibody":
        return "MULTI"
    if status != "ok" or not verdict:
        return status.upper()
    mark = "ok" if verdict.get("ok") and not verdict.get("face_poor") else "FAIL"
    within2 = verdict.get("within2")
    p99 = verdict.get("p99")
    if isinstance(within2, (int, float)) and isinstance(p99, (int, float)):
        return f"{mark} {within2:.3f}/{p99:.3f}"
    return mark


def fmt_volume(value):
    if not isinstance(value, (int, float)) or not math.isfinite(value):
        return "-"
    return f"{value:,.1f}"


def fmt_seconds(value):
    if value is None:
        return "-"
    return f"{value:.1f}"


def volume_delta(rust_volume, reference):
    if (
        not isinstance(rust_volume, (int, float))
        or not isinstance(reference, (int, float))
        or not math.isfinite(rust_volume)
        or not math.isfinite(reference)
        or reference == 0
    ):
        return None
    return abs(rust_volume - reference) / abs(reference)


def evaluate(row, args):
    """Gate problems (failures) and notes (reported, not fatal)."""
    problems = []
    notes = []
    rust = row["rust"]
    native = row["native"]
    rust_inspect = rust.get("inspect") or {}
    rust_report = rust.get("report") or {}
    rust_judge = rust_report.get("judge") or {}

    if rust["status"] != "ok":
        problems.append(f"rust-{rust['status']}")
    else:
        if rust_inspect.get("error"):
            problems.append("ocp-read")
        if not rust_inspect.get("valid") or (rust_inspect.get("solids") or 0) < 1:
            problems.append("ocp-invalid")
        if not rust_judge.get("fit_ok"):
            problems.append("rust-fit")
        if not rust_judge.get("ok"):
            problems.append("rust-judge")
        if rust_judge.get("face_poor"):
            problems.append("rust-face-poor")

        judge = row["native_judge"]
        if judge["status"].startswith("skipped"):
            notes.append(judge.get("error") or "native judge skipped")
        elif judge["status"] != "ok":
            problems.append(f"native-judge-{judge['status']}")
        else:
            verdict = judge.get("verdict") or {}
            if not verdict.get("ok") or verdict.get("face_poor"):
                problems.append("native-judge")

        native_faces = native.get("faces")
        rust_faces = rust_inspect.get("faces")
        if native_faces and rust_faces:
            ratio = rust_faces / native_faces
            row["face_ratio"] = ratio
            if ratio > args.max_face_factor:
                problems.append("face-count")
        elif native["status"] == "timeout":
            notes.append("native timeout: face count not compared")
            if args.fail_on_native_timeout:
                problems.append("native-timeout")
        elif native["status"] != "ok" and native["status"] != "cached":
            notes.append(f"native unavailable ({native['status']}): face count not compared")

        reference = row.get("volume_reference")
        delta = volume_delta(rust_inspect.get("volume"), reference)
        row["volume_delta"] = delta
        if delta is not None and delta > args.max_volume_delta:
            problems.append("volume")
        elif delta is None:
            notes.append("volume not compared")

        report_faces = rust_report.get("faces")
        if report_faces is not None and rust_faces is not None and report_faces != rust_faces:
            notes.append(f"report faces {report_faces} != STEP faces {rust_faces}")
    return problems, notes


def print_table(rows):
    print()
    print(
        f"{'model':30} {'natF':>5} {'rstF':>6} {'x':>5} "
        f"{'native vol':>12} {'rust vol':>12} {'dV%':>6} {'OCP':>4} "
        f"{'rust judge':>14} {'native judge':>14} {'rT':>6} {'nT':>7}"
    )
    print("-" * 150)
    for row in rows:
        name = row["name"]
        native = row["native"]
        rust = row["rust"]
        inspect = rust.get("inspect") or {}
        judge = (rust.get("report") or {}).get("judge") or {}
        native_judge = row["native_judge"]
        native_judge_verdict = native_judge.get("verdict") or {}
        ocp = (
            "ok" if inspect.get("valid") and (inspect.get("solids") or 0)
            else ("BAD" if rust.get("status") == "ok" else "-")
        )
        delta = row.get("volume_delta")
        ratio = row.get("face_ratio")
        print(
            f"{name:30} {str(native.get('faces') or '-'):>5} "
            f"{str(inspect.get('faces') or '-'):>6} "
            f"{(f'{ratio:.1f}' if ratio is not None else '-'):>5} "
            f"{fmt_volume(native.get('volume')):>12} "
            f"{fmt_volume(inspect.get('volume')):>12} "
            f"{(f'{100 * delta:.2f}' if delta is not None else '-'):>6} "
            f"{ocp:>4} "
            f"{judge_word(rust.get('status'), judge):>14} "
            f"{judge_word(native_judge.get('status'), native_judge_verdict):>14} "
            f"{fmt_seconds(rust.get('seconds')):>6} "
            f"{fmt_seconds(native.get('seconds')):>7}"
        )
    print()
    print("face types (plane/cylinder/cone/sphere/torus/B-spline/other)")
    print(f"{'model':30} {'native':>24} {'rust':>24}")
    print("-" * 84)
    for row in rows:
        native = row["native"]
        rust = row["rust"]
        inspect = rust.get("inspect") or {}
        print(
            f"{row['name']:30} {compact_counts(native.get('surface_counts')):>24} "
            f"{compact_counts(inspect.get('surface_counts')):>24}"
        )


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Phase 4 native/Rust complex CAD parity harness."
    )
    parser.add_argument(
        "--suite", choices=("cad", "sweeps", "all"), default="cad",
        help="cad_*.stl (default), the sweep preset, or both",
    )
    parser.add_argument("--models", default="", help="comma-separated name substrings")
    parser.add_argument("--python", default=str(default_python()), help="Python with OCP")
    parser.add_argument("--rust-dir", default=str(RUST_DIR), help="directory with mm-convert")
    parser.add_argument("--native-timeout", type=float, default=600.0)
    parser.add_argument("--rust-timeout", type=float, default=600.0)
    parser.add_argument(
        "--bevel-timeout", type=float, default=180.0,
        help="Rust timeout for cad_bevel_gear, which is a known long case",
    )
    parser.add_argument("--native-judge-timeout", type=float, default=900.0)
    parser.add_argument("--quality", type=float, default=0.7)
    parser.add_argument(
        "--max-face-factor", type=float, default=4.0,
        help="fail when Rust faces exceed native faces times this (default 4)",
    )
    parser.add_argument(
        "--max-volume-delta", type=float, default=0.01,
        help="fail when relative volume difference exceeds this (default 0.01)",
    )
    parser.add_argument(
        "--fail-on-native-timeout", action="store_true",
        help="treat a native conversion timeout as a gate failure",
    )
    parser.add_argument("--force-native", action="store_true", help="ignore the STEP cache")
    parser.add_argument("--only-cached", action="store_true", help="never convert natively")
    parser.add_argument("--no-native-judge", action="store_true")
    parser.add_argument(
        "--native-judge-multibody", action="store_true",
        help="run the native judge on a multi-solid STEP (it reads only the first body)",
    )
    parser.add_argument(
        "--no-face-rule", action="store_true",
        help="run the native judge without DESIGN_VERDICT_FACE=1",
    )
    parser.add_argument("--no-gate", action="store_true", help="report but exit 0")
    parser.add_argument(
        "--check-step", nargs="+", metavar="STEP",
        help="only print OCP stats for these STEP files (for browser downloads)",
    )
    parser.add_argument(
        "--json-out", default=str(ROOT / "output" / "playwright" / "phase4-baseline.json")
    )
    parser.add_argument(
        "--artifacts", default=str(ARTIFACTS),
        help="where Rust STEP files and reports are written",
    )
    args = parser.parse_args(argv)

    python = Path(args.python)
    rust_dir = Path(args.rust_dir)
    if not python.exists():
        raise SystemExit(f"--python {python} does not exist")

    # Fail early, before any conversion, when OCP is unusable.
    _load_ocp()

    if args.check_step:
        print(json.dumps([inspect_step(Path(path)) for path in args.check_step], indent=2))
        return 0

    mm_convert = rust_program("mm-convert", rust_dir)
    if not mm_convert.exists():
        raise SystemExit(
            f"{mm_convert} is missing. Build it with "
            "`cargo build --release --bins --manifest-path rust/mesh-mix-engine/Cargo.toml`."
        )

    models = select_models(args)
    artifacts = Path(args.artifacts)
    if not artifacts.is_absolute():
        artifacts = ROOT / artifacts
    artifacts.mkdir(parents=True, exist_ok=True)
    OUT.mkdir(parents=True, exist_ok=True)

    # Native timings from the last run_suite.py, where they exist.
    suite_seconds = {}
    suite_path = OUT / "suite.json"
    if suite_path.exists():
        try:
            for entry in json.loads(suite_path.read_text()):
                if entry.get("preset") == "cad" and entry.get("status") in ("OK", "INVALID"):
                    suite_seconds[entry.get("name")] = entry.get("seconds")
        except (OSError, json.JSONDecodeError, TypeError):
            pass

    rows = []
    for index, stl in enumerate(models, 1):
        name = stl.stem
        print(f"[{index}/{len(models)}] {name}", flush=True)
        row = {"name": name, "model": str(stl.relative_to(ROOT))}

        # Native STEP: reuse a fresh cache, otherwise convert once.
        cached = native_cache(name)
        native = {
            "status": "missing",
            "seconds": None,
            "path": str(cached.relative_to(ROOT)),
        }
        if not args.force_native and cache_is_fresh(stl, cached):
            inspected = inspect_step(cached)
            if not inspected.get("error"):
                native.update(inspected)
                native["status"] = "cached"
                native["seconds"] = suite_seconds.get(name)
                print(f"  native: cached {cached.relative_to(ROOT)}", flush=True)
        if native["status"] == "missing":
            if args.only_cached:
                native["status"] = "skipped"
                print("  native: skipped (--only-cached)", flush=True)
            else:
                print(f"  native: converting (timeout {args.native_timeout:g}s)", flush=True)
                result = convert_native(python, stl, cached, args.native_timeout)
                native["seconds"] = result["seconds"]
                native["status"] = result["status"]
                if result["status"] == "ok":
                    inspected = inspect_step(cached)
                    native.update(inspected)
                    if inspected.get("error"):
                        native["status"] = "error"
                        native["error"] = inspected["error"]
                else:
                    native["error"] = tail(result.get("stderr") or result.get("stdout"))
                report = result.get("native_report") or {}
                for key in ("valid", "solids", "faces", "volume", "tolerance"):
                    if key in report:
                        native.setdefault(key, report[key])
                native["seconds"] = result["seconds"]
                print(
                    f"  native: {native['status']} {fmt_seconds(native['seconds'])}s "
                    f"faces={native.get('faces')}",
                    flush=True,
                )
        row["native"] = native

        # Rust conversion.
        rust_step = artifacts / f"{name}.rust.step"
        rust = {"status": "missing", "seconds": None,
                "path": str(rust_step.relative_to(ROOT))}
        rust_timeout = args.bevel_timeout if "bevel" in name else args.rust_timeout
        print(f"  rust: converting (timeout {rust_timeout:g}s)", flush=True)
        result = convert_rust(mm_convert, stl, rust_step, rust_timeout)
        rust["status"] = result["status"]
        rust["seconds"] = result["seconds"]
        rust["report"] = result.get("report")
        if result["status"] == "ok":
            rust["inspect"] = inspect_step(rust_step)
            report = result.get("report") or {}
            print(
                f"  rust: ok {rust['seconds']}s faces={rust['inspect'].get('faces')} "
                f"fast_path={report.get('fast_path')} method={report.get('method')}",
                flush=True,
            )
        else:
            rust["error"] = tail(result.get("stderr") or result.get("stdout"))
            print(f"  rust: {rust['status']}", flush=True)
        row["rust"] = rust

        # Native judge on the Rust STEP. The reference judge reads the first
        # mesh body only, so a multi-solid part would be judged against the
        # wrong surface; record that limitation instead of calling it a
        # regression. --native-judge-multibody forces the old behaviour.
        rust_solids = (rust.get("inspect") or {}).get("solids") or 0
        native_solids = native.get("solids") or 0
        multi_body = rust_solids > 1 or native_solids > 1
        if args.no_native_judge:
            row["native_judge"] = {"status": "skipped", "verdict": None, "seconds": None}
        elif rust["status"] != "ok":
            row["native_judge"] = {
                "status": "skipped", "verdict": None, "seconds": None,
                "error": "the Rust conversion did not produce a STEP",
            }
        elif multi_body and not args.native_judge_multibody:
            row["native_judge"] = {
                "status": "skipped-multibody", "verdict": None, "seconds": None,
                "error": "multi-body STEP: the native reference judge reads only the first body",
            }
            print("  native judge: skipped (multi-body reference limitation)", flush=True)
        else:
            print(f"  native judge (timeout {args.native_judge_timeout:g}s)", flush=True)
            judged = native_judge(
                python, stl, rust_step, args.native_judge_timeout,
                args.quality, not args.no_face_rule,
            )
            row["native_judge"] = {
                "status": judged["status"],
                "seconds": judged["seconds"],
                "verdict": judged.get("verdict"),
            }
            if judged["status"] != "ok":
                row["native_judge"]["error"] = tail(
                    judged.get("stderr") or judged.get("stdout")
                )
            print(
                f"  native judge: {row['native_judge']['status']} "
                f"{fmt_seconds(row['native_judge']['seconds'])}s",
                flush=True,
            )

        # Volume reference: native STEP when it exists, else the STL mesh.
        native_volume = native.get("volume")
        mesh_volume = None
        if not isinstance(native_volume, (int, float)) or not math.isfinite(native_volume):
            mesh_volume = stl_mesh_volume(stl)
        row["mesh_volume"] = mesh_volume
        row["volume_reference"] = (
            native_volume if isinstance(native_volume, (int, float)) else mesh_volume
        )
        row["volume_reference_kind"] = (
            "native STEP" if native_volume is not None else "STL mesh"
        )
        if cached.exists():
            row["native_cache_mtime"] = datetime.fromtimestamp(
                cached.stat().st_mtime, timezone.utc
            ).isoformat()

        problems, notes = evaluate(row, args)
        row["problems"] = problems
        row["notes"] = notes
        row["verdict"] = "FAIL" if problems else "pass"
        rows.append(row)
        print(f"  verdict: {row['verdict']}" +
              (f" ({', '.join(problems)})" if problems else ""), flush=True)

    print_table(rows)

    failures = [row for row in rows if row["problems"]]
    if failures:
        print()
        print("gate failures:")
        for row in failures:
            print(f"  {row['name']}: {', '.join(row['problems'])}")
    notes = [(row["name"], note) for row in rows for note in row["notes"]]
    if notes:
        print()
        print("notes:")
        for name, note in notes:
            print(f"  {name}: {note}")

    payload = {
        "generated": datetime.now(timezone.utc).isoformat(),
        "worktree": str(ROOT),
        "settings": {
            "suite": args.suite,
            "native_timeout": args.native_timeout,
            "rust_timeout": args.rust_timeout,
            "bevel_timeout": args.bevel_timeout,
            "native_judge_timeout": args.native_judge_timeout,
            "quality": args.quality,
            "max_face_factor": args.max_face_factor,
            "max_volume_delta": args.max_volume_delta,
            "native_judge_face_rule": not args.no_face_rule,
            "native_judge_multibody": args.native_judge_multibody,
            "fail_on_native_timeout": args.fail_on_native_timeout,
        },
        "summary": {
            "models": len(rows),
            "passed": len(rows) - len(failures),
            "failed": len(failures),
            "gate": not args.no_gate,
        },
        "models": rows,
    }
    out = Path(args.json_out)
    if not out.is_absolute():
        out = ROOT / out
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(payload, indent=2, sort_keys=False) + "\n")
    print()
    print(f"JSON: {out}")
    if failures and not args.no_gate:
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
