"""Build the browser bundles as needed, then run the loopback server."""

import argparse
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WEB = ROOT / "web"
CRATES = (ROOT / "rust" / "mesh-mix-engine", ROOT / "rust" / "mesh-mix-gpu")
BUNDLES = (
    WEB / "rust-engine" / "mesh_mix_engine.js",
    WEB / "rust-engine" / "mesh_mix_engine_bg.wasm",
    WEB / "gpu-engine" / "mesh_mix_gpu.js",
    WEB / "gpu-engine" / "mesh_mix_gpu_bg.wasm",
)

# Use the same pinned version as setup_wasm.py and build_rust.py.
sys.path.insert(0, str(WEB))
from setup_wasm import EXPECTED_BINDGEN


def tool_version(command):
    try:
        output = subprocess.check_output([command, "--version"], cwd=ROOT, text=True)
    except (OSError, subprocess.CalledProcessError):
        return None
    match = re.search(r"\b(\d+)\.(\d+)\.(\d+)\b", output)
    return tuple(map(int, match.groups())) if match else None


def run(*command):
    subprocess.run(command, cwd=ROOT, check=True)


def needs_build():
    if not all(path.is_file() and path.stat().st_size for path in BUNDLES):
        return True
    outputs = min(path.stat().st_mtime_ns for path in BUNDLES)
    inputs = [WEB / "build_rust.py", WEB / "setup_wasm.py", WEB / "wasm_target.py", ROOT / "package-lock.json"]
    for crate in CRATES:
        inputs.extend((crate / "Cargo.toml", crate / "Cargo.lock"))
        inputs.extend((crate / "src").rglob("*.rs"))
    return any(path.stat().st_mtime_ns > outputs for path in inputs)


def build():
    rust = tool_version("rustc")
    if not rust or rust < (1, 90, 0) or not all(shutil.which(x) for x in ("rustup", "cargo")):
        if os.name == "nt":
            hint = r".\scripts\run-server.ps1 -InstallPrerequisites"
        else:
            hint = "./scripts/run-server.sh --install-prerequisites"
        raise SystemExit(
            "A build requires Rust through rustup (1.90 or newer) and a native C toolchain.\n"
            f"On a fresh machine, run {hint}.\n"
            "If Rust is already installed, update the active toolchain and check PATH."
        )
    pinned_bindgen = tuple(map(int, EXPECTED_BINDGEN.split(".")))
    setup = ["--target-only"] if tool_version("wasm-bindgen") == pinned_bindgen else []
    run(sys.executable, WEB / "setup_wasm.py", *setup)

    npm = shutil.which("npm.cmd" if os.name == "nt" else "npm")
    node = tool_version("node") if npm else None
    if node and node >= (22, 0, 0):
        try:
            run(npm, "ci")
        except subprocess.CalledProcessError:
            print("npm ci failed. Building without post-link optimization.", flush=True)
        else:
            run(sys.executable, WEB / "build_rust.py")
            return
    else:
        print("Node.js 22+ and npm enable post-link optimization. Building without it.", flush=True)
    run(sys.executable, WEB / "build_rust.py", "--no-opt")


def main():
    if sys.version_info < (3, 10):
        raise SystemExit("Python 3.10 or newer is required.")
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--no-setup", action="store_true", help="serve the existing bundles")
    modes.add_argument("--rebuild", action="store_true", help="rebuild even if the bundles are current")
    parser.add_argument("--port", type=int, default=8765, help="loopback port (default: 8765)")
    args = parser.parse_args()
    if not 1 <= args.port <= 65535:
        parser.error("--port must be between 1 and 65535")
    if args.no_setup:
        if not all(path.is_file() and path.stat().st_size for path in BUNDLES):
            parser.error("browser bundles are missing or empty. Run the launcher without --no-setup.")
    elif args.rebuild or needs_build():
        build()
    run(sys.executable, WEB / "serve.py", "--port", str(args.port))


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        sys.exit(130)
    except subprocess.CalledProcessError as error:
        sys.exit(f"Command failed ({error.returncode}): {' '.join(map(str, error.cmd))}")
