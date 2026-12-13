#!/usr/bin/env bash
# Start STL2STEP Browser on Linux or WSL. Run with --help for options.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
install=0
no_setup=0
help=0
args=()
for arg in "$@"; do
  case "$arg" in
    --install-prerequisites) install=1 ;;
    --no-setup) no_setup=1; args+=("$arg") ;;
    --help|-h) help=1; args+=("$arg") ;;
    *) args+=("$arg") ;;
  esac
done

if (( help )); then
  echo "Usage: ./scripts/run-server.sh [--install-prerequisites] [--no-setup | --rebuild] [--port N]"
  echo "--install-prerequisites installs Python, a native compiler and Rustup as needed."
  exit 0
fi

if (( install && no_setup )); then
  echo "Use either --install-prerequisites or --no-setup." >&2
  exit 2
fi

find_python() {
  local exe
  for exe in python3 python; do
    if command -v "$exe" >/dev/null && "$exe" -c 'import sys; sys.exit(sys.version_info < (3, 10))'; then
      printf '%s\n' "$exe"
      return
    fi
  done
  return 1
}

install_prerequisites() {
  local -a sudo_cmd=()
  if (( EUID != 0 )); then
    sudo_cmd=(sudo)
  fi
  if ! find_python >/dev/null || ! command -v cc >/dev/null || ! command -v curl >/dev/null; then
    if command -v apt-get >/dev/null; then
      "${sudo_cmd[@]}" apt-get update
      "${sudo_cmd[@]}" apt-get install -y python3 build-essential curl ca-certificates
    elif command -v dnf >/dev/null; then
      "${sudo_cmd[@]}" dnf install -y python3 gcc gcc-c++ make curl ca-certificates
    else
      echo "Install Python 3.10+, a native C toolchain and curl using your distribution's package manager." >&2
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
if ! python="$(find_python)"; then
  echo "Install Python 3.10+, or rerun with --install-prerequisites on Debian/Ubuntu or a dnf-based distribution." >&2
  exit 1
fi
exec "$python" "$root/scripts/start_server.py" "${args[@]}"
