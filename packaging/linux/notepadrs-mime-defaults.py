#!/usr/bin/env python3
"""Merge or remove NotepadRS default handlers in a mimeapps.list file.

Used by the Debian maintainer scripts so installing the package makes
NotepadRS the default text editor in GNOME Files (the top "Open With
NotepadRS" action) for common text formats, while preserving unrelated
associations. Usage: notepadrs-mime-defaults.py install|remove PATH [USER]
"""
from __future__ import annotations

import os
import pwd
import sys
import tempfile

APP_ID = "notepadrs.desktop"

TEXT_MIME_TYPES = (
    "text/plain",
    "text/markdown",
    "text/x-markdown",
    "text/rust",
    "text/x-rust",
    "text/x-rustsrc",
    "text/x-python",
    "text/x-python3",
    "text/x-csrc",
    "text/x-chdr",
    "text/x-c++src",
    "text/x-c++hdr",
    "text/x-java",
    "text/x-go",
    "text/x-php",
    "application/x-php",
    "text/x-ruby",
    "application/x-ruby",
    "text/x-csharp",
    "text/x-kotlin",
    "text/x-swift",
    "text/x-zig",
    "text/x-shellscript",
    "text/x-script.python",
    "text/css",
    "text/csv",
    "text/xml",
    "text/javascript",
    "text/x-lua",
    "text/x-perl",
    "application/x-perl",
    "application/sql",
    "text/x-sql",
    "text/x-tex",
    "text/x-diff",
    "text/x-patch",
    "text/x-log",
    "text/x-rst",
    "text/x-makefile",
    "text/x-cmake",
    "application/javascript",
    "application/json",
    "application/xml",
    "application/x-yaml",
    "application/yaml",
    "application/toml",
    "application/x-toml",
    "application/x-sh",
    "application/x-shellscript",
    "application/x-httpd-php",
    "application/x-desktop",
    "application/x-ndjson",
)

TARGET_MIMES = set(TEXT_MIME_TYPES)


def _section_name(line: str) -> str:
    stripped = line.strip()
    if stripped.startswith("[") and stripped.endswith("]"):
        return stripped[1:-1].strip()
    return ""


def _merge(path: str, remove: bool, owner: str | None) -> None:
    try:
        with open(path, encoding="utf-8") as file:
            lines = file.read().splitlines()
    except FileNotFoundError:
        if remove:
            return
        lines = []

    out: list[str] = []
    in_default = False
    seen_default = False
    handled: set[str] = set()

    def flush_default() -> None:
        nonlocal in_default
        if in_default and not remove:
            for mime in TEXT_MIME_TYPES:
                if mime not in handled:
                    out.append(f"{mime}={APP_ID}")
                    handled.add(mime)
        in_default = False

    for line in lines:
        section = _section_name(line)
        if section:
            if in_default:
                flush_default()
            if section == "Default Applications":
                in_default = True
                seen_default = True
            out.append(line)
            continue

        if in_default:
            stripped = line.strip()
            if not stripped or stripped.startswith("#") or "=" not in stripped:
                out.append(line)
                continue
            key = stripped.split("=", 1)[0].strip()
            if key in TARGET_MIMES:
                if key in handled:
                    continue
                handled.add(key)
                if remove:
                    value = stripped.split("=", 1)[1].strip()
                    apps = [app.strip() for app in value.split(";") if app.strip()]
                    if apps == [APP_ID]:
                        continue
                    out.append(line)
                else:
                    out.append(f"{key}={APP_ID}")
                continue
        out.append(line)

    flush_default()
    if not seen_default and not remove:
        if out and out[-1] != "":
            out.append("")
        out.append("[Default Applications]")
        for mime in TEXT_MIME_TYPES:
            out.append(f"{mime}={APP_ID}")

    content = "\n".join(out)
    if content:
        content += "\n"

    parent = os.path.dirname(path) or "."
    created_dir = False
    if not os.path.isdir(parent):
        os.makedirs(parent, mode=0o755, exist_ok=True)
        created_dir = True

    mode = 0o644
    if os.path.exists(path):
        mode = os.stat(path).st_mode & 0o777

    fd, tmp = tempfile.mkstemp(prefix=".mimeapps.", dir=parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as file:
            file.write(content)
        os.chmod(tmp, mode)
        if owner:
            pw = pwd.getpwnam(owner)
            if created_dir:
                os.chown(parent, pw.pw_uid, pw.pw_gid)
            os.chown(tmp, pw.pw_uid, pw.pw_gid)
        os.replace(tmp, path)
    except Exception:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def main() -> int:
    if len(sys.argv) < 3 or sys.argv[1] not in ("install", "remove"):
        print(
            "usage: notepadrs-mime-defaults.py install|remove PATH [USER]",
            file=sys.stderr,
        )
        return 2
    owner = sys.argv[3] if len(sys.argv) > 3 and sys.argv[3] else None
    _merge(sys.argv[2], sys.argv[1] == "remove", owner)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
