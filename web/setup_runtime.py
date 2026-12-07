"""Fetch the pinned runtimes so the browser can run without external requests."""

import hashlib
import json
from pathlib import Path
from urllib.request import urlopen

PYODIDE = "https://cdn.jsdelivr.net/pyodide/v314.0.7/full/"
OCP_WHEEL = "cadquery_ocp_novtk_ocp_wasm-8.0.1.1.post202609241841-cp314-cp314-pyemscripten_2026_0_wasm32.whl"
OCP_URL = "https://files.pythonhosted.org/packages/0b/84/74f748a3232155a19f09c74cdf7f19cb07623542c48c01a8d06b4f98c836/"
OCP_SHA256 = "1bc957b6574c8a62a5fb33f03d054af41febbeb809a89bd08b045b17ec3e90d5"
DESTINATION = Path(__file__).with_name("runtime")


def fetch(base, name, sha256=None):
    path = DESTINATION / name
    if path.exists() and (sha256 is None or hashlib.sha256(path.read_bytes()).hexdigest() == sha256):
        return path
    print(f"Fetching {name}", flush=True)
    with urlopen(base + name, timeout=90) as response:
        data = response.read()
    if sha256 and hashlib.sha256(data).hexdigest() != sha256:
        raise ValueError(f"Checksum mismatch for {name}")
    temporary = path.with_suffix(".part")
    temporary.write_bytes(data)
    temporary.replace(path)
    return path


def main():
    DESTINATION.mkdir(exist_ok=True)
    for name in ("pyodide.mjs", "pyodide.asm.mjs", "pyodide.asm.wasm", "python_stdlib.zip"):
        fetch(PYODIDE, name)
    lock = json.loads(fetch(PYODIDE, "pyodide-lock.json").read_text(encoding="utf-8"))
    packages = lock["packages"]
    pending = ["numpy", "scipy"]
    seen = set()
    while pending:
        package = pending.pop()
        if package in seen:
            continue
        seen.add(package)
        entry = packages[package]
        fetch(PYODIDE, entry["file_name"], entry["sha256"])
        pending.extend(entry["depends"])
    fetch(OCP_URL, OCP_WHEEL, OCP_SHA256)


if __name__ == "__main__":
    main()
