#!/usr/bin/env bash
# Build the Debian 13 compatible .deb inside an Ubuntu 20.04 container, so the
# binary only needs glibc 2.31 (Debian 13 ships glibc 2.41).
#
# Usage: scripts/package-deb-docker.sh <version> [out-dir] [target-dir]
# Example: scripts/package-deb-docker.sh 0.1.0 dist target-linux
#
# Requires Docker on the host (Linux/macOS, or Windows with Git Bash + Docker Desktop).
# The cargo target directory is kept on the host, so repeated runs reuse compiled
# dependencies.
set -euo pipefail

if [ "$#" -lt 1 ]; then
  echo "usage: $0 <version> [out-dir] [target-dir]" >&2
  exit 2
fi

VERSION="$1"
OUT_DIR="${2:-dist}"
TARGET_DIR="${3:-target-linux}"
CARGO_REGISTRY="${CARGO_REGISTRY_DIR:-$HOME/.cargo/registry}"

if ! command -v docker >/dev/null 2>&1; then
  echo "error: docker not found; install Docker or run scripts/deb-container-build.sh inside Ubuntu 20.04 manually" >&2
  exit 1
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mkdir -p "$OUT_DIR" "$TARGET_DIR" "$CARGO_REGISTRY"
OUT_ABS="$(cd "$OUT_DIR" && pwd)"
TARGET_ABS="$(cd "$TARGET_DIR" && pwd)"

# Translate paths for Docker Desktop on Windows (Git Bash).
docker_path() {
  if command -v cygpath >/dev/null 2>&1; then
    cygpath -w "$1"
  else
    printf '%s' "$1"
  fi
}

# Keep container paths (/src, /out, /target) intact under Git Bash for Windows.
export MSYS_NO_PATHCONV=1

docker run --rm \
  -v "$(docker_path "$REPO_ROOT")":/src \
  -w /src \
  -v "$(docker_path "$OUT_ABS")":/out \
  -v "$(docker_path "$TARGET_ABS")":/target \
  -v "$(docker_path "$CARGO_REGISTRY")":/root/.cargo/registry \
  -e VERSION="$VERSION" \
  -e OUT_DIR=/out \
  -e CARGO_TARGET_DIR=/target \
  ubuntu:20.04 \
  bash scripts/deb-container-build.sh
