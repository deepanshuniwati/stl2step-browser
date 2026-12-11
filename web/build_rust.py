"""Build the Rust/WASM engine and the WebGPU preview into web/.

Requires Rust with the standard browser WebAssembly target (installed by
web/setup_wasm.py) and wasm-bindgen-cli matching the wasm-bindgen version in
the crates' Cargo.lock files.

The engine is built as a library only: its native bins (mm-convert, judge
and the research probes) cannot run on wasm and only add link time. A release
build is post-processed with wasm-opt when it is available (binaryen); the
name section is stripped even without it. The wasm is precompressed for the
local server, which serves the .br/.gz copy when the browser accepts it.

Every Wasm build is compiled with the fixed SIMD128 target feature
(`WASM_TARGET_FEATURES` below), merged into any caller-provided RUSTFLAGS.
"""

import argparse
import gzip
import shutil
import subprocess
import sys
from pathlib import Path

from wasm_target import WASM_TARGET

ROOT = Path(__file__).resolve().parent.parent
CRATE = ROOT / "rust" / "mesh-mix-engine"
OUT = ROOT / "web" / "rust-engine"
GPU_CRATE = ROOT / "rust" / "mesh-mix-gpu"
GPU_OUT = ROOT / "web" / "gpu-engine"
EXPECTED_BINDGEN = "0.2.130"
PROFILES = ("release", "fast")


def run(command, env=None):
    print("+ " + " ".join(str(part) for part in command), flush=True)
    subprocess.run(command, cwd=ROOT, check=True, env=env)


# Fixed SIMD128 target feature for every Wasm build. Rust's wasm32 default
# enables bulk-memory/multivalue/etc. but not SIMD; ogeom's numeric kernels
# (fitting, distances, matrix/spline math) autovectorize with it. SIMD is
# supported by all current Chrome/Firefox/Safari per caniuse. Relaxed-SIMD
# is deliberately not enabled yet: it narrows browser support for a smaller
# gain, and Phase 5 measures it separately.
WASM_TARGET_FEATURES = "+simd128"


def cargo_env():
    import os

    env = dict(os.environ)
    extra = f"-C target-feature={WASM_TARGET_FEATURES}"
    existing = env.get("RUSTFLAGS", "").strip()
    env["RUSTFLAGS"] = f"{existing} {extra}".strip()
    return env


def target_wasm(crate, profile):
    return crate / "target" / WASM_TARGET / profile / (
        "mesh_mix_engine.wasm" if crate == CRATE else "mesh_mix_gpu.wasm"
    )


def wasm_opt_command():
    """The wasm-opt command, or None when binaryen is not installed."""
    for name in ("wasm-opt.exe", "wasm-opt.cmd", "wasm-opt"):
        local = ROOT / "node_modules" / ".bin" / name
        if local.is_file():
            return [str(local)]
    direct = shutil.which("wasm-opt")
    if direct:
        return [direct]
    npx = shutil.which("npx") or shutil.which("npx.cmd")
    if npx:
        return [npx, "--yes", "--package", "binaryen@132.0.0", "wasm-opt"]
    return None


def strip_name_section(path):
    """Remove the wasm ``name`` custom section without touching any code."""
    data = path.read_bytes()
    if len(data) < 8 or data[:4] != b"\0asm":
        return
    out = bytearray(data[:8])
    pos = 8

    def read_leb(pos):
        value = 0
        shift = 0
        while True:
            byte = data[pos]
            pos += 1
            value |= (byte & 0x7F) << shift
            if not byte & 0x80:
                return value, pos
            shift += 7

    removed = 0
    while pos < len(data):
        start = pos
        section = data[pos]
        pos += 1
        size, pos = read_leb(pos)
        payload = pos
        end = payload + size
        keep = True
        if section == 0:
            name_len, name_start = read_leb(payload)
            name = data[name_start:name_start + name_len]
            if name == b"name":
                keep = False
                removed += size + (payload - start)
        if keep:
            out.extend(data[start:end])
        pos = end
    if removed:
        path.write_bytes(out)
        print(f"  stripped {removed:,} bytes of wasm names")


def optimize(path, enabled):
    """Run wasm-opt -O3, falling back to a name-only strip."""
    if not enabled:
        return
    command = wasm_opt_command()
    if command is None:
        print("  wasm-opt not found; stripping names only", flush=True)
        strip_name_section(path)
        return
    temporary = path.with_name(path.name + ".opt")
    try:
        run(command + ["-O3", "--enable-simd", str(path), "-o", str(temporary)])
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"  wasm-opt failed ({error}); stripping names only", flush=True)
        temporary.unlink(missing_ok=True)
        strip_name_section(path)
        return
    temporary.replace(path)


def compress(path, enabled):
    """Write .gz and, when the brotli module is installed, .br copies."""
    gz = path.with_name(path.name + ".gz")
    br = path.with_name(path.name + ".br")
    if not enabled or not path.is_file():
        gz.unlink(missing_ok=True)
        br.unlink(missing_ok=True)
        return
    data = path.read_bytes()
    gz.write_bytes(gzip.compress(data, compresslevel=9, mtime=0))
    print(f"  gzip {gz.name}: {gz.stat().st_size:,} bytes")
    try:
        import brotli
    except ImportError:
        br.unlink(missing_ok=True)
        return
    br.write_bytes(brotli.compress(data, quality=11))
    print(f"  brotli {br.name}: {br.stat().st_size:,} bytes")


def build(crate, out, name, profile, optimize_wasm, compress_wasm):
    wasm = target_wasm(crate, profile)
    run(["cargo", "build", "--lib", "--profile", profile,
         "--target", WASM_TARGET,
         "--manifest-path", str(crate / "Cargo.toml")], env=cargo_env())
    out.mkdir(parents=True, exist_ok=True)
    run(["wasm-bindgen", "--target", "web", "--out-dir", str(out),
         "--out-name", name, str(wasm)])
    built = out / f"{name}_bg.wasm"
    optimize(built, optimize_wasm)
    compress(built, compress_wasm)
    print(f"Built {built} ({built.stat().st_size:,} bytes).")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=PROFILES, default="release",
                        help="release for shipping; fast for local iteration")
    parser.add_argument("--no-opt", action="store_true",
                        help="skip wasm-opt and the name strip")
    parser.add_argument("--no-compress", action="store_true",
                        help="skip the .br/.gz copies")
    args = parser.parse_args()
    for tool in ("cargo", "wasm-bindgen"):
        if shutil.which(tool) is None:
            sys.exit(f"{tool} is not on PATH. Install Rust, the wasm32 target and wasm-bindgen-cli.")
    try:
        version = subprocess.check_output(["wasm-bindgen", "--version"], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        version = ""
    if EXPECTED_BINDGEN not in version:
        print(f"warning: wasm-bindgen is {version!r}; Cargo.lock pins {EXPECTED_BINDGEN}.", flush=True)
    release = args.profile == "release"
    optimize_wasm = release and not args.no_opt
    compress_wasm = release and not args.no_compress
    build(CRATE, OUT, "mesh_mix_engine", args.profile, optimize_wasm, compress_wasm)
    build(GPU_CRATE, GPU_OUT, "mesh_mix_gpu", args.profile, optimize_wasm, compress_wasm)


if __name__ == "__main__":
    main()
