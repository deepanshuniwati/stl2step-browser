#!/usr/bin/env bash
# Start STL2STEP Browser on Linux or WSL. Run with --help for options.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
install=0
no_setup=0
fast=0
help=0
args=()
for arg in "$@"; do
  case "$arg" in
    --install-prerequisites) install=1 ;;
    --no-setup) no_setup=1; args+=("$arg") ;;
    --fast) fast=1; args+=("$arg") ;;
    --help|-h) help=1; args+=("$arg") ;;
    *) args+=("$arg") ;;
  esac
done

if (( help )); then
  echo "Usage: ./scripts/run-server.sh [--install-prerequisites] [--no-setup | --rebuild] [--fast] [--port N]"
  echo "--install-prerequisites installs a native compiler and Rustup as needed."
  echo "--fast builds unoptimized bundles for local iteration only; never deploy them."
  exit 0
fi

if (( install && no_setup )); then
  echo "Use either --install-prerequisites or --no-setup." >&2
  exit 2
fi

if (( fast && no_setup )); then
  echo "Use either --fast or --no-setup." >&2
  exit 2
fi

install_prerequisites() {
  local -a sudo_cmd=()
  if (( EUID != 0 )); then
    sudo_cmd=(sudo)
  fi
  if ! command -v cc >/dev/null || ! command -v curl >/dev/null; then
    if command -v apt-get >/dev/null; then
      "${sudo_cmd[@]}" apt-get update
      "${sudo_cmd[@]}" apt-get install -y build-essential curl ca-certificates
    elif command -v dnf >/dev/null; then
      "${sudo_cmd[@]}" dnf install -y gcc gcc-c++ make curl ca-certificates
    else
      echo "Install a native C toolchain and curl using your distribution's package manager." >&2
      return 1
    fi
  fi
  if ! command -v rustup >/dev/null || ! command -v cargo >/dev/null; then
    local installer
    installer="$(mktemp)"
    (trap 'rm -f -- "$installer"' EXIT
      curl --fail --silent --show-error --location --output "$installer" https://sh.rustup.rs
      sh "$installer" -y --default-toolchain stable --profile minimal)
  fi
  if ! rustup show active-toolchain >/dev/null 2>&1; then
    rustup default stable
  fi
}

export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
if (( install )); then
  install_prerequisites
fi
if ! command -v cargo >/dev/null; then
  echo "Cargo is required. Install Rust through rustup, or rerun with --install-prerequisites." >&2
  exit 1
fi
cargo build --release --manifest-path "$root/rust/xtask/Cargo.toml" --target-dir "$root/rust/xtask/target"
exec "$root/rust/xtask/target/release/xtask" "${args[@]}"
