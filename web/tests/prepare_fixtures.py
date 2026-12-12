"""Place the tracked browser test fixtures where the tests expect them.

The complex CAD fixtures in `web/tests/fixtures/` are generated test models,
not product files. They are tracked so the browser acceptance tests run on a
fresh clone without the native Python/OCP engine. The 1M-triangle block is
generated here because it is 48 MB and is pure Python to make.
"""

from __future__ import annotations

import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = Path(__file__).resolve().parent / "fixtures"


def copy_fixtures() -> int:
    copied = 0
    for source in FIXTURES.rglob("*.stl"):
        relative = source.relative_to(FIXTURES)
        target = ROOT / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, target)
        copied += 1
    return copied


def build_dense_block(force: bool = False) -> Path:
    target = ROOT / "output" / "playwright" / "dense-block.stl"
    if force or not target.is_file():
        target.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            [sys.executable, str(ROOT / "web" / "tests" / "make_dense_block.py"), str(target)],
            check=True,
        )
    return target


def build_dense_meshes(force: bool = False) -> list[Path]:
    out_dir = ROOT / "output" / "playwright"
    targets = [out_dir / name for name in ("lumpy-torus.stl", "dense-cylinder.stl", "dense-thin-holes.stl")]
    if force or not all(target.is_file() for target in targets):
        out_dir.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            [sys.executable, str(ROOT / "web" / "tests" / "make_dense_meshes.py"), str(out_dir)],
            check=True,
        )
    return targets


def main() -> None:
    if not FIXTURES.is_dir():
        raise SystemExit(f"Missing fixture directory: {FIXTURES}")
    copied = copy_fixtures()
    dense = build_dense_block("--force" in sys.argv)
    dense_meshes = build_dense_meshes("--force" in sys.argv)
    names = ", ".join(str(path.relative_to(ROOT)) for path in [dense, *dense_meshes])
    print(f"Prepared {copied} tracked fixtures and {names}.")


if __name__ == "__main__":
    main()
