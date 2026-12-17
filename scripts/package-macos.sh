#!/usr/bin/env bash
# Build the NotepadRS.app bundle plus the macOS installer packages (.dmg, .pkg).
#
# Usage: scripts/package-macos.sh <version> <binary> <out-dir> [arch-suffix]
# Example: scripts/package-macos.sh 0.1.0 target/notepadrs-universal dist universal
#
# Produces, in <out-dir>:
#   notepadrs-<version>-macos15-<arch>.dmg  (NotepadRS.app + Applications link)
#   notepadrs-<version>-macos15-<arch>.pkg  (installs NotepadRS.app to /Applications)
#
# In CI the binaries are built on a macOS 15 runner for x86_64 and arm64
# (plus a universal executable created with lipo); pass "x86_64", "arm64" or
# "universal" as the arch suffix.
set -euo pipefail

if [ "$#" -lt 3 ] || [ "$#" -gt 4 ]; then
  echo "usage: $0 <version> <binary> <out-dir> [arch-suffix]" >&2
  exit 2
fi

VERSION="$1"
BINARY="$2"
OUT_DIR="$3"
ARCH="${4:-universal}"

if [ "$(uname -s)" != "Darwin" ]; then
  echo "error: package-macos.sh must be run on macOS" >&2
  exit 1
fi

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

APP_NAME="NotepadRS"
BUNDLE_ID="io.github.luckzylp.notepadrs"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

NUM_VERSION="$(printf '%s' "$VERSION" | grep -oE '^[0-9]+(\.[0-9]+)*' || true)"
if [ -z "$NUM_VERSION" ]; then
  NUM_VERSION="0.0.0"
fi

APP="$WORK/${APP_NAME}.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/samples"
install -m 0755 "$BINARY" "$APP/Contents/MacOS/notepadrs"
sed -e "s/__VERSION__/${VERSION}/g" -e "s/__BUILD__/${NUM_VERSION}/g" \
  "$REPO_ROOT/packaging/macos/Info.plist" > "$APP/Contents/Info.plist"
install -m 0644 "$REPO_ROOT/packaging/icons/notepadrs.icns" "$APP/Contents/Resources/notepadrs.icns"
install -m 0644 "$REPO_ROOT/README.md" "$APP/Contents/Resources/README.md"
cp -R "$REPO_ROOT/samples/." "$APP/Contents/Resources/samples/"

if command -v plutil >/dev/null 2>&1; then
  plutil -lint "$APP/Contents/Info.plist" >/dev/null
fi
if command -v lipo >/dev/null 2>&1; then
  echo "binary architectures: $(lipo -archs "$BINARY")"
fi

# Ad-hoc signature so the bundle launches without a Developer ID.
if command -v codesign >/dev/null 2>&1; then
  codesign --force --deep --sign - "$APP"
fi

# .pkg component installer (installs the app into /Applications).
if command -v pkgbuild >/dev/null 2>&1; then
  PKG_FILE="$OUT_DIR/notepadrs-${VERSION}-macos15-${ARCH}.pkg"
  rm -f "$PKG_FILE"
  pkgbuild \
    --component "$APP" \
    --install-location /Applications \
    --identifier "$BUNDLE_ID" \
    --version "$NUM_VERSION" \
    "$PKG_FILE"
  echo "created $PKG_FILE"
fi

# .dmg disk image with the app and an /Applications drop target.
DMG_STAGE="$WORK/dmg"
mkdir -p "$DMG_STAGE"
cp -R "$APP" "$DMG_STAGE/"
ln -s /Applications "$DMG_STAGE/Applications"
cp "$REPO_ROOT/packaging/macos/INSTALL.txt" "$DMG_STAGE/Read Me.txt"

DMG_FILE="$OUT_DIR/notepadrs-${VERSION}-macos15-${ARCH}.dmg"
rm -f "$DMG_FILE"
hdiutil create -volname "$APP_NAME" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_FILE" >/dev/null
echo "created $DMG_FILE"
