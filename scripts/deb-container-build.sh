#!/usr/bin/env bash
# Runs INSIDE an Ubuntu 20.04 container (glibc 2.31) to build the Linux binary
# and package the Debian 13 compatible .deb plus the unpackaged tar.gz / zip
# archives. Invoked by scripts/package-deb-docker.sh, the CI and the release
# workflow.
#
# Environment:
#   VERSION            package version (required, e.g. 0.1.0)
#   OUT_DIR            output directory for the packages (default /out)
#   CARGO_TARGET_DIR   cargo target directory (default /target)
set -euo pipefail

: "${VERSION:?VERSION must be set}"
OUT_DIR="${OUT_DIR:-/out}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/target}"
# Faster release builds inside the container (overridable).
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-16}"
export DEBIAN_FRONTEND=noninteractive

# Ubuntu 20.04 reached standard EOL in 2025; its packages may live on
# old-releases.ubuntu.com (amd64) or old-releases.ubuntu.com/ubuntu-ports
# (arm64). Keep the existing sources if they still work.
if ! apt-get update -qq; then
  echo "apt-get update failed, switching to old-releases.ubuntu.com"
  for f in /etc/apt/sources.list /etc/apt/sources.list.d/*.list /etc/apt/sources.list.d/*.sources; do
    [ -f "$f" ] || continue
    sed -i -E \
      -e 's|https?://(archive|security)\.ubuntu\.com/ubuntu|http://old-releases.ubuntu.com/ubuntu|g' \
      -e 's|https?://ports\.ubuntu\.com/ubuntu-ports|http://old-releases.ubuntu.com/ubuntu-ports|g' \
      "$f"
  done
  apt-get update -qq
fi

apt-get install -y --no-install-recommends \
  ca-certificates curl build-essential pkg-config \
  libxkbcommon-dev libwayland-dev libx11-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-x11-dev \
  xz-utils file binutils dpkg-dev zip

if ! command -v cargo >/dev/null 2>&1; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o /tmp/rustup-init.sh
  sh /tmp/rustup-init.sh -y --profile minimal --default-toolchain stable --no-modify-path
  export PATH="$HOME/.cargo/bin:$PATH"
fi

echo "==> build environment"
gcc --version | head -1
rustc --version
cargo --version

cargo build --release --locked

BIN="$CARGO_TARGET_DIR/release/notepadrs"
echo "==> glibc symbol versions required by the binary"
MAX_GLIBC="$(objdump -T "$BIN" | grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' | sed 's/^GLIBC_//' | sort -Vu | tail -1)"
echo "highest required: GLIBC_${MAX_GLIBC:-none}"
if [ -n "$MAX_GLIBC" ] && ! dpkg --compare-versions "$MAX_GLIBC" le 2.31; then
  echo "error: binary requires GLIBC_$MAX_GLIBC which is newer than the Ubuntu 20.04 baseline (2.31)" >&2
  exit 1
fi

echo "==> dynamic dependencies"
ldd "$BIN" || true

ARCH="$(dpkg --print-architecture)"
case "$ARCH" in
  amd64) PLATFORM="linux-x86_64" ;;
  arm64) PLATFORM="linux-arm64" ;;
  *)
    echo "error: unsupported Debian architecture in container: $ARCH" >&2
    exit 1
    ;;
esac

mkdir -p "$OUT_DIR"
bash scripts/package-deb.sh "$VERSION" "$BIN" "$OUT_DIR" "$ARCH"
bash scripts/package-archives.sh "$VERSION" "$PLATFORM" "$BIN" "$OUT_DIR"

echo "==> package contents"
dpkg-deb --info "$OUT_DIR/notepadrs_${VERSION}_${ARCH}.deb"
dpkg-deb --contents "$OUT_DIR/notepadrs_${VERSION}_${ARCH}.deb"
ls -lh "$OUT_DIR"

# Output directories are host bind mounts; hand them back to the host user.
if [ -d /src ]; then
  HOST_OWNER="$(stat -c '%u:%g' /src)"
  chown -R "$HOST_OWNER" "$OUT_DIR" "$CARGO_TARGET_DIR" 2>/dev/null || true
fi
