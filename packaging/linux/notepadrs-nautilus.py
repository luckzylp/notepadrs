# NotepadRS Nautilus extension: adds "Open with NotepadRS" to the right-click menu
# for common text files. Compatible with the Nautilus 3.0 and 4.0 python APIs.
from __future__ import annotations

import os
import shutil
from typing import List
from urllib.parse import unquote

from gi.repository import Gio, GObject, Nautilus

# MIME types that are textual but not under the text/ tree on every system.
TEXT_MIME_TYPES = {
    "application/ecmascript",
    "application/javascript",
    "application/json",
    "application/ld+json",
    "application/toml",
    "application/x-toml",
    "application/sql",
    "application/x-httpd-php",
    "application/x-perl",
    "application/x-php",
    "application/x-ruby",
    "application/x-ndjson",
    "application/x-sh",
    "application/x-shellscript",
    "application/x-tex",
    "application/x-yaml",
    "application/xml",
    "application/yaml",
    "inode/x-empty",
}

GENERIC_MIME_TYPES = {
    "",
    "application/octet-stream",
    "application/x-zerosize",
    "inode/x-empty",
}

TEXT_EXTENSIONS = {
    "bash", "bat", "c", "cc", "cfg", "cjs", "cmd", "conf", "cpp", "cs", "css",
    "csv", "cxx", "diff", "dockerfile", "editorconfig", "env", "fish", "go",
    "gradle", "h", "hpp", "htm", "html", "ini", "java", "js", "json", "jsonl",
    "jsx", "kt", "kts", "less", "log", "lua", "m", "makefile", "md", "markdown",
    "mjs", "ndjson", "nix", "php", "pl", "pm", "properties", "ps1", "py", "pyw",
    "r", "rb", "rs", "rst", "sass", "scss", "sh", "sql", "svelte", "swift",
    "tex", "toml", "ts", "tsv", "tsx", "txt", "vue", "xml", "yaml", "yml", "zig",
    "zsh",
}

TEXT_FILENAMES = {
    ".bashrc", ".editorconfig", ".env", ".gitattributes", ".gitconfig",
    ".gitignore", ".profile", ".zshrc", "cmakelists.txt", "dockerfile",
    "gemfile", "makefile", "rakefile",
}


def _is_text_file(file: Nautilus.FileInfo) -> bool:
    try:
        if file.is_directory():
            return False
        if file.get_uri_scheme() != "file":
            return False
        mime = (file.get_mime_type() or "").lower()
        if mime.startswith("text/") or mime in TEXT_MIME_TYPES:
            return True
        name = (file.get_name() or "").lower()
        if name in TEXT_FILENAMES:
            return True
        _, ext = os.path.splitext(name)
        return ext.lstrip(".") in TEXT_EXTENSIONS and mime in GENERIC_MIME_TYPES
    except Exception:
        return False


def _file_path(file: Nautilus.FileInfo) -> str:
    location = file.get_location()
    path = location.get_path() if location is not None else None
    if path:
        return path
    uri = file.get_uri() or ""
    if uri.startswith("file://"):
        return unquote(uri[7:])
    return ""


class NotepadRSExtension(GObject.GObject, Nautilus.MenuProvider):
    def __init__(self):
        super().__init__()

    def _open(self, _menu: Nautilus.MenuItem, paths: List[str]) -> None:
        executable = shutil.which("notepadrs") or "notepadrs"
        try:
            Gio.Subprocess.new(
                [executable, "--", *paths], Gio.SubprocessFlags.NONE
            )
        except Exception:
            pass

    def get_file_items(self, *args):
        files = args[-1] if args else []
        if not files or not all(_is_text_file(f) for f in files):
            return []
        paths = [_file_path(f) for f in files]
        if not all(paths):
            return []
        item = Nautilus.MenuItem(
            name="NotepadRS::open_with_notepadrs",
            label="Open with NotepadRS",
            tip="Open the selected text files in NotepadRS",
        )
        item.connect("activate", self._open, paths)
        return [item]

    def get_background_items(self, *args):
        return []
