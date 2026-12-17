#!/usr/bin/env bash
# Build the Debian 13 compatible package (amd64 or arm64).
#
# Usage: scripts/package-deb.sh <version> <binary> <out-dir> [arch]
# Example: scripts/package-deb.sh 0.1.0 target/release/notepadrs dist amd64
#
# `arch` is a Debian architecture name (amd64 or arm64). When omitted it is
# detected from dpkg (the build host's architecture), which is correct when the
# binary was built natively or inside an Ubuntu 20.04 container of that arch.
#
# Produces <out-dir>/notepadrs_<version>_<arch>.deb containing:
#   /usr/bin/notepadrs
#   /usr/share/applications/notepadrs.desktop
#   /usr/share/nautilus-python/extensions/notepadrs.py
#   /usr/lib/notepadrs/mime-defaults.py
#   /usr/share/icons/hicolor/{scalable,256x256,512x512}/apps/notepadrs.*
#   /usr/share/doc/notepadrs/{README.md,copyright}
#
# The release binary is built inside Ubuntu 20.04 (glibc 2.31, see
# scripts/deb-container-build.sh), which is older than Debian 13's glibc 2.41,
# so the package installs and runs on Debian 13 (trixie) and newer.
set -euo pipefail

if [ "$#" -lt 3 ] || [ "$#" -gt 4 ]; then
  echo "usage: $0 <version> <binary> <out-dir> [amd64|arm64]" >&2
  exit 2
fi

VERSION="$1"
BINARY="$2"
OUT_DIR="$3"

if ! command -v dpkg-deb >/dev/null 2>&1; then
  echo "error: dpkg-deb not found; run this script on Debian/Ubuntu (or use scripts/package-deb-docker.sh)" >&2
  exit 1
fi

if [ "$#" -eq 4 ]; then
  ARCH="$4"
else
  ARCH="$(dpkg --print-architecture)"
fi
case "$ARCH" in
  amd64 | arm64) ;;
  *)
    echo "error: unsupported Debian architecture: $ARCH (expected amd64 or arm64)" >&2
    exit 1
    ;;
esac

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [ ! -f "$BINARY" ]; then
  echo "error: binary not found: $BINARY (build with: cargo build --release)" >&2
  exit 1
fi
case "$BINARY" in
  /*) ;;
  *) BINARY="$(pwd)/$BINARY" ;;
esac

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

PKG="notepadrs"
DEB_VERSION="${VERSION}-1"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

ROOT="$WORK/${PKG}_${DEB_VERSION}_${ARCH}"
install -d -m 0755 \
  "$ROOT/DEBIAN" \
  "$ROOT/usr/bin" \
  "$ROOT/usr/lib/notepadrs" \
  "$ROOT/usr/share/applications" \
  "$ROOT/usr/share/nautilus-python/extensions" \
  "$ROOT/usr/share/icons/hicolor/scalable/apps" \
  "$ROOT/usr/share/icons/hicolor/256x256/apps" \
  "$ROOT/usr/share/icons/hicolor/512x512/apps" \
  "$ROOT/usr/share/doc/$PKG"

install -m 0755 "$BINARY" "$ROOT/usr/bin/notepadrs"
install -m 0644 "$REPO_ROOT/packaging/linux/notepadrs.desktop" "$ROOT/usr/share/applications/notepadrs.desktop"
install -m 0644 "$REPO_ROOT/packaging/linux/notepadrs-nautilus.py" "$ROOT/usr/share/nautilus-python/extensions/notepadrs.py"
install -m 0755 "$REPO_ROOT/packaging/linux/notepadrs-mime-defaults.py" "$ROOT/usr/lib/notepadrs/mime-defaults.py"
install -m 0644 "$REPO_ROOT/packaging/icons/notepadrs.svg" "$ROOT/usr/share/icons/hicolor/scalable/apps/notepadrs.svg"
install -m 0644 "$REPO_ROOT/packaging/icons/notepadrs-256.png" "$ROOT/usr/share/icons/hicolor/256x256/apps/notepadrs.png"
install -m 0644 "$REPO_ROOT/packaging/icons/notepadrs-512.png" "$ROOT/usr/share/icons/hicolor/512x512/apps/notepadrs.png"
install -m 0644 "$REPO_ROOT/README.md" "$ROOT/usr/share/doc/$PKG/README.md"
install -m 0644 "$REPO_ROOT/packaging/linux/copyright" "$ROOT/usr/share/doc/$PKG/copyright"
install -m 0755 "$REPO_ROOT/packaging/linux/postinst" "$ROOT/DEBIAN/postinst"
install -m 0755 "$REPO_ROOT/packaging/linux/prerm" "$ROOT/DEBIAN/prerm"
install -m 0755 "$REPO_ROOT/packaging/linux/postrm" "$ROOT/DEBIAN/postrm"

INSTALLED_SIZE="$(du -sk "$ROOT/usr" | cut -f1)"

cat > "$ROOT/DEBIAN/control" <<EOF
Package: $PKG
Version: $DEB_VERSION
Section: editors
Priority: optional
Architecture: $ARCH
Maintainer: NotepadRS contributors <noreply@users.noreply.github.com>
Installed-Size: $INSTALLED_SIZE
Depends: libc6 (>= 2.31), libgcc-s1, libx11-6, libxcursor1, libxrandr2, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libwayland-egl1, python3, python3-nautilus
Recommends: libgl1, libegl1, libvulkan1, libfontconfig1, libfreetype6
Homepage: https://github.com/luckzylp/notepadrs
Description: modern native text editor with a fast native UI
 NotepadRS is a fast, cross-platform text editor written in Rust. It has a
 self-drawn frameless title bar, syntax highlighting, find and replace in
 files, hex editing, Markdown preview, code folding, an explorer sidebar, a
 minimap and a command palette, with automatic hardware or software rendering.
EOF
chmod 0644 "$ROOT/DEBIAN/control"

(
  cd "$ROOT"
  find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums
  chmod 0644 DEBIAN/md5sums
)

DEB_FILE="$OUT_DIR/${PKG}_${VERSION}_${ARCH}.deb"
rm -f "$DEB_FILE"
dpkg-deb --root-owner-group --build "$ROOT" "$DEB_FILE"
echo "created $DEB_FILE"
