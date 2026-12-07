"""Build the Rust/WASM engine and the WebGPU preview into web/.

Requires Rust with the wasm32-unknown-unknown target and wasm-bindgen-cli
matching the wasm-bindgen version in the crates' Cargo.lock files.
"""

import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATE = ROOT / "rust" / "mesh-mix-engine"
OUT = ROOT / "web" / "rust-engine"
WASM = CRATE / "target" / "wasm32-unknown-unknown" / "release" / "mesh_mix_engine.wasm"
GPU_CRATE = ROOT / "rust" / "mesh-mix-gpu"
GPU_OUT = ROOT / "web" / "gpu-engine"
GPU_WASM = GPU_CRATE / "target" / "wasm32-unknown-unknown" / "release" / "mesh_mix_gpu.wasm"
EXPECTED_BINDGEN = "0.2.130"


def run(command):
    print("+ " + " ".join(str(part) for part in command), flush=True)
    subprocess.run(command, cwd=ROOT, check=True)


def build(manifest, wasm, out, name):
    run(["cargo", "build", "--release", "--target", "wasm32-unknown-unknown",
         "--manifest-path", str(manifest)])
    out.mkdir(parents=True, exist_ok=True)
    run(["wasm-bindgen", "--target", "web", "--out-dir", str(out),
         "--out-name", name, str(wasm)])
    size = (out / f"{name}_bg.wasm").stat().st_size
    print(f"Built {out / (name + '_bg.wasm')} ({size:,} bytes).")


def main():
    for tool in ("cargo", "wasm-bindgen"):
        if shutil.which(tool) is None:
            sys.exit(f"{tool} is not on PATH. Install Rust, the wasm32 target and wasm-bindgen-cli.")
    try:
        version = subprocess.check_output(["wasm-bindgen", "--version"], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        version = ""
    if EXPECTED_BINDGEN not in version:
        print(f"warning: wasm-bindgen is {version!r}; Cargo.lock pins {EXPECTED_BINDGEN}.", flush=True)
    build(CRATE / "Cargo.toml", WASM, OUT, "mesh_mix_engine")
    build(GPU_CRATE / "Cargo.toml", GPU_WASM, GPU_OUT, "mesh_mix_gpu")


if __name__ == "__main__":
    main()
