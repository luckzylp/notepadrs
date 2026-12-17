#!/usr/bin/env bash
# Build the unpackaged archives for one platform.
#
# Usage: scripts/package-archives.sh <version> <platform> <binary> <out-dir>
# Example: scripts/package-archives.sh 0.1.0 linux-x86_64 target/release/notepadrs dist
#
# Produces, in <out-dir>:
#   notepadrs-<version>-<platform>.tar.gz
#   notepadrs-<version>-<platform>.zip
# Each archive contains the binary, README.md, samples/ and (for Linux) the
# desktop entry, copyright and application icons.
set -euo pipefail

if [ "$#" -ne 4 ]; then
  echo "usage: $0 <version> <platform> <binary> <out-dir>" >&2
  exit 2
fi

VERSION="$1"
PLATFORM="$2"
BINARY="$3"
OUT_DIR="$4"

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
STAGE_NAME="notepadrs-${VERSION}-${PLATFORM}"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

STAGE="$WORK/$STAGE_NAME"
mkdir -p "$STAGE/samples"
cp "$BINARY" "$STAGE/"
cp "$REPO_ROOT/README.md" "$STAGE/"
cp -R "$REPO_ROOT/samples/." "$STAGE/samples/"

case "$PLATFORM" in
  linux-*)
    cp "$REPO_ROOT/packaging/linux/notepadrs.desktop" "$STAGE/"
    cp "$REPO_ROOT/packaging/linux/notepadrs-nautilus.py" "$STAGE/"
    cp "$REPO_ROOT/packaging/linux/copyright" "$STAGE/"
    mkdir -p "$STAGE/icons"
    cp "$REPO_ROOT/packaging/icons/notepadrs.svg" "$STAGE/icons/"
    cp "$REPO_ROOT/packaging/icons/notepadrs-256.png" "$STAGE/icons/"
    ;;
esac

tar -C "$WORK" -czf "$OUT_DIR/$STAGE_NAME.tar.gz" "$STAGE_NAME"
echo "created $OUT_DIR/$STAGE_NAME.tar.gz"

if command -v zip >/dev/null 2>&1; then
  (cd "$WORK" && zip -qr "$OUT_DIR/$STAGE_NAME.zip" "$STAGE_NAME")
elif command -v python3 >/dev/null 2>&1 || command -v python >/dev/null 2>&1; then
  # Windows-friendly fallback: stdlib zipfile writes forward-slash entry names.
  PYTHON_BIN="$(command -v python3 || command -v python)"
  (cd "$WORK" && "$PYTHON_BIN" - "$OUT_DIR/$STAGE_NAME.zip" "$STAGE_NAME" <<'PY'
import os
import sys
import zipfile

out_path, stage = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out_path, "w", zipfile.ZIP_DEFLATED) as zf:
    for root, dirs, files in os.walk(stage):
        dirs.sort()
        files.sort()
        arc_root = root.replace(os.sep, "/")
        if not files:
            zf.write(root, arc_root)
        else:
            zf.writestr(arc_root + "/", b"")
        for name in files:
            path = os.path.join(root, name)
            zf.write(path, path.replace(os.sep, "/"))
PY
  )
elif command -v 7z >/dev/null 2>&1; then
  (cd "$WORK" && 7z a -tzip "$OUT_DIR/$STAGE_NAME.zip" "$STAGE_NAME" >/dev/null)
else
  echo "error: need zip, python or 7z to build the zip archive" >&2
  exit 1
fi
echo "created $OUT_DIR/$STAGE_NAME.zip"
