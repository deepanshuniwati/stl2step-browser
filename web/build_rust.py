"""Build the Rust/WASM engine into web/rust-engine/.

Requires Rust with the wasm32-unknown-unknown target and wasm-bindgen-cli
matching the wasm-bindgen version in rust/mesh-mix-engine/Cargo.lock.
"""

import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATE = ROOT / "rust" / "mesh-mix-engine"
OUT = ROOT / "web" / "rust-engine"
WASM = CRATE / "target" / "wasm32-unknown-unknown" / "release" / "mesh_mix_engine.wasm"
EXPECTED_BINDGEN = "0.2.130"


def run(command):
    print("+ " + " ".join(str(part) for part in command), flush=True)
    subprocess.run(command, cwd=ROOT, check=True)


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
    run(["cargo", "build", "--release", "--target", "wasm32-unknown-unknown",
         "--manifest-path", str(CRATE / "Cargo.toml")])
    OUT.mkdir(parents=True, exist_ok=True)
    run(["wasm-bindgen", "--target", "web", "--out-dir", str(OUT),
         "--out-name", "mesh_mix_engine", str(WASM)])
    size = (OUT / "mesh_mix_engine_bg.wasm").stat().st_size
    print(f"Built {OUT / 'mesh_mix_engine_bg.wasm'} ({size:,} bytes).")


if __name__ == "__main__":
    main()
