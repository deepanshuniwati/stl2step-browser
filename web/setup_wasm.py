"""Install the browser WebAssembly target and the pinned wasm-bindgen CLI."""

import argparse
import shutil
import subprocess
import sys

from wasm_target import WASM_TARGET

EXPECTED_BINDGEN = "0.2.130"


def run(command):
    print("+ " + " ".join(str(part) for part in command), flush=True)
    subprocess.run(command, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--target-only",
        action="store_true",
        help="install the Rust target but not the wasm-bindgen CLI",
    )
    args = parser.parse_args()

    if shutil.which("rustup") is None:
        sys.exit("rustup is not on PATH. Install Rust with rustup first.")
    run(["rustup", "target", "add", WASM_TARGET])

    if not args.target_only:
        if shutil.which("cargo") is None:
            sys.exit("cargo is not on PATH. Install Rust with rustup first.")
        run([
            "cargo", "install", "wasm-bindgen-cli",
            "--version", EXPECTED_BINDGEN, "--locked",
        ])

    print("Browser WebAssembly target ready.", flush=True)


if __name__ == "__main__":
    main()
