# NotepadRS

A modern, cross-platform, **native** text editor written in Rust with a fast
immediate-mode **egui** UI (no Electron, no WebView, no HTML/CSS/JS). A strict
**UI / engine split** keeps painting and input on the UI thread while a dedicated
engine worker thread owns all state and executes every operation (file I/O,
search, replace, encoding, folding, printing and background jobs). Automatic
renderer selection uses hardware acceleration when available and falls back to
the built-in software renderer; override it with `--renderer auto|gpu|cpu` or
*Settings → Rendering*.

![NotepadRS: self-drawn title bar, find/replace, folding gutter markers and explorer sidebar](docs/screenshots/editor-find-sidebar.png)

> **Screenshot environment:** all screenshots in this README (and `docs/screenshots/`) were rendered on **Debian GNU/Linux 13 (trixie)** with **GNOME Shell 48.7 on Wayland**, using NotepadRS's CPU software renderer at 1440×900 (1280×800 for the word-wrap and drop-overlay captures). They are generated deterministically by `cargo test --test screenshots` (headless UI capture); the GNOME traffic-light window buttons and 12 px rounded-corner chrome are the Wayland GNOME defaults.

## Highlights

| Area | What you get |
|---|---|
| **Editing** | Multi-tab documents, rope-backed buffers (`ropey`), undo/redo with typing coalescing, auto-indent, tab/outdent, duplicate/delete/move lines, comment toggle, line tools (remove empty lines, remove duplicate lines, join lines), trim whitespace, go-to-line, command palette |
| **Text tools** | Sort lines (ascending/descending, ignore case, unique), convert case (UPPER/lower/Title/iNVERT), tabs ↔ spaces, Convert to Encoding, Reload with Encoding, LF/CRLF/CR conversion |
| **Column & multi-caret** | `Shift+Alt+drag` rectangular column/block selection painted as one continuous region (Zed / VS Code style) instead of per-line strips; as in Zed / Notepad++, releasing the mouse turns the column into per-line selections/carets, so `←/→` move the cursor column, `↑/↓` move vertically, `Home`/`End` jump each line's caret to its head/tail, typing inserts/replaces on every covered line and keeps the carets in the column, Backspace/Delete/Copy/Cut apply to every covered line, `Esc` clears; `Ctrl+click` adds/removes carets, `Ctrl+Alt+↑/↓` adds carets above/below, every caret has its own selection and preferred column, typing/Backspace/Delete/Cut/Copy apply at every caret, arrows/Home/End/word movement move all carets; line operations (duplicate, delete, move, indent, comment, case, duplicate/delete/move lines) apply to every caret/selection/block and undo as one step |
| **Style Tokens** | Notepad++-style colour markers: **Edit → Style Tokens → Style 1…5** wrap the selection in a colour marker pair — **Red** (`<red>…</red>`), **Blue** (`<blue>…</blue>`), **Green** (`<green>…</green>`), **Orange** (`<orange>…</orange>`), **Purple** (`<purple>…</purple>`) — and the editor paints the wrapped text in that colour (plain text markers, not italics/bold). **Clear 1…5** strips that marker pair from the selection (a single caret selection, a whole marker pair, or a column block). Styling twice is idempotent, and the whole operation is a single undo step. Also available from the editor's right-click menu |
| **Code folding** | Indentation-based folds with bracket-aware closing lines, gutter triangle markers (click to toggle), Fold All / Unfold All, fold-aware row mapping, caret clamping and scrolling |
| **Print** | Paginated print preview window (line numbers, header, wrapped long lines, multi-page) and OS printing (`notepad /p` on Windows, `lp`/`lpr` on Linux/macOS) |
| **Hex mode** | Byte-level hex editor with offset/hex/ASCII panes, nibble editing, keyboard navigation; `Ctrl+S` writes raw bytes and re-syncs the text model; binary files open directly in hex mode (16 MiB cap) |
| **Bookmarks** | `Ctrl+F2` toggle, `F2`/`Shift+F2` next/previous (wrap-around), clear all, accent ribbon markers in the gutter |
| **Search** | Find/replace bar with `Aa`, `W`, `.*` toggles (`Alt+R` toggles regex), full regular expressions including zero-length matches (`^`, `$`, `\b`), capture-group replacement (`$1`, `${name}`) and replacement escapes (`\n`, `\t`, `\r`, `\0`, `\\`, `\$`, `\xHH`, `\uHHHH`, `\u{...}`), live counter, wrap-around navigation (`Enter`/`F3`/`Shift+F3`); Replace All is one undo step. **Search Results window** (`Ctrl+Shift+L` or the list icon in the Find bar / Search menu) lists every matching line with line number and highlighted match; clicking a row jumps to and selects that match |
| **Markdown preview** | Side-by-side live preview for `.md` / `.markdown` files (`Ctrl+Shift+V`, eye icon in the toolbar, or View → Markdown Preview): headings, paragraphs, emphasis/strong/strikethrough, inline code, fenced code blocks, block quotes, nested ordered/unordered/task lists, tables, horizontal rules and links, rendered with the active theme and re-parsed only when the document changes |
| **Find in Files** | `Ctrl+Shift+F` dialog: folder + extension filter, background worker scan, `file:line:col` + preview results, click to open with the match selected. **Replace in Files**: replacement field + Replace All rewrites every matching file on a background thread (regex captures `$1` / `${name}` supported), preserving each file's encoding, BOM and line endings, and reloads clean open tabs afterwards |
| **Syntax highlighting** | tree-sitter (incremental re-parse on edits) for Rust, Python, JavaScript, TypeScript, JSON, C, C++, Go, Java, Bash, CSS, HTML, Ruby, PHP, C#, YAML, TOML, Lua, Zig; syntect fallback for other languages |
| **Encodings** | Auto-detection: BOM → UTF-16 NUL sniffing → strict streaming UTF-8 → `chardetng` legacy detection; convert/reload with a comprehensive encoding set: ANSI, UTF-8 / UTF-8-BOM / UTF-16 LE/BE (with or without BOM) / UCS-2, GBK, GB18030, Big5, Shift-JIS, EUC-JP, ISO-2022-JP, EUC-KR, Windows-1250…1258 & 874, ISO-8859-2…16, KOI8-R/U, IBM866, Macintosh, X-Mac-Cyrillic (Encoding menu or status-bar picker) |
| **Fonts** | `fontdb` enumerates installed families; Settings → Fonts picks any UI font and any editor monospace font (applied live, persisted) with a CJK fallback |
| **UI** | Self-drawn frameless title bar on every platform, conventional menu bar (File / Edit / Search / View / Encoding / Tools / Help; Settings lives under Tools), compact self-drawn dialog headers (draggable, resizable, GNOME-aware), Find in Files dialog, print preview, font-aware Settings, welcome screen, command palette, shortcuts reference, explorer sidebar, minimap, status bar, toasts, procedural vector icons |
| **Window chrome** | Title bar drag (`StartDrag`), double-click maximise, minimise / maximise-restore / close, 8-way border resize grips (`BeginResize`) via egui viewport commands; GNOME `button-layout` aware window buttons (Wayland & X11) drawn as **traffic-light circles** on GNOME sessions (standard rectangles elsewhere, `NOTEPADRS_BUTTON_STYLE=traffic` or `standard` overrides); rounded corners (native DWM on Windows 11, composited surfaces elsewhere); **no console window** in Windows release builds |
| **Themes** | Midnight, Eighties, Solarized Dark, Daylight, Solarized Light — each pairing a syntect colour scheme with matching chrome |
| **Large files** | 64 KiB chunked streaming read/write, chunked literal and regex search over the rope, large-file mode (no syntax highlight or wrap) above 2,000,000 characters |

| Welcome | Command palette | Hex mode |
|---|---|---|
| ![Welcome](docs/screenshots/welcome.png) | ![Command palette](docs/screenshots/command-palette.png) | ![Hex mode](docs/screenshots/hex-mode.png) |

| Daylight | Find in Files | Print preview |
|---|---|---|
| ![Daylight](docs/screenshots/daylight.png) | ![Find in Files](docs/screenshots/find-in-files.png) | ![Print preview](docs/screenshots/print-preview.png) |

| Code folding | Bookmarks | Settings (fonts) |
|---|---|---|
| ![Code folding](docs/screenshots/code-folding.png) | ![Bookmarks](docs/screenshots/bookmarks-daylight.png) | ![Settings](docs/screenshots/settings.png) |

## Architecture: UI / logic separation

```
UI thread — src/ui.rs (egui only)
  • paints from `&EditorApp` behind the engine mutex (read-only)
  • keeps ephemeral drafts/scroll/layout caches in `UiLocal`
  • turns input into `Action` / `EditorOp` values; never opens files, searches,
    sorts, prints or mutates a document itself
        │  Action (UI → engine)                 ▲  &EditorApp (read lock while painting)
        ▼                                        │
Engine worker thread — src/engine.rs + src/app.rs
  • owns `EditorApp` and applies every Action: commands, editor ops, find/replace,
    Find/Replace in Files, file open/save, streaming encode/decode, hex edits,
    folders, sorting/case, folding, printing, settings/fonts, background results
  • calls `ctx.request_repaint()` when state changed
        │
        ├── background threads: Find/Replace in Files, on-demand font-family enumeration
        └── native file dialogs: engine raises DialogRequest → UI thread shows rfd
            dialog → DialogResult action (keeps native dialogs on the main thread)
```

- `Action` (`src/app.rs`): `Cmd`, batched `EditorOp`s, `SetFind` drafts, `GotoLine`,
  `DialogResult`, `DropPaths`, `ToggleSidebarDir`, `ApplySettings`, `FindFilesRun`,
  `FindFilesDone`, `ReplaceFilesRun`, `ReplaceFilesDone`, `Sync` (test barrier), …
- `EditorOp` (`src/core/ops.rs`): clicks/drags, caret movement, insert/delete, cut, fold
  toggles, hex nibble edits — the editor canvas only emits these; the engine applies them.
- The headless harness and all tests run the **real** engine thread and synchronise per
  frame, so the production threading model is exercised by every test.
- **Rust 2024 module layout**: parent modules live in `src/foo.rs` with submodules in
  `src/foo/` (for example `src/ui.rs` + `src/ui/markdown.rs`); there are no `mod.rs` files.

## Self-drawn title bar & window chrome

- **Frameless** (`with_decorations(false)`) on Windows, Linux and macOS; the title bar is
  painted by the app: logo, menus, centred document title (with dirty dot), theme/settings
  icons and window buttons (minimise, maximise/restore, close). Close goes through the
  normal quit flow so unsaved documents prompt first.
- **Dialogs**: every in-app dialog (Settings, Find in Files, Search Results, Print Preview,
  Close confirmation, Keyboard Shortcuts, About) uses a compact self-drawn header instead of
  egui's tall default title bar; the close control matches the main window buttons
  (traffic-light circle on GNOME, standard button elsewhere, on the side the button layout
  requests). Dialogs are centred initially, can be dragged anywhere by their header or
  body and resized from every edge, and remember their position/size while the app runs.
- **Mouse drag works**: the draggable title region sends `ViewportCommand::StartDrag`,
  double-click sends `Maximized(!maximized)`; border grips send `BeginResize(dir)`; every
  egui viewport command is translated to the matching winit call in the render loop
  (`drag_window`, `drag_resize_window`, `set_minimized`, `set_maximized`, …).
- **GNOME Wayland button layout & window controls**: on Linux the app runs
  `gsettings get org.gnome.desktop.wm.preferences button-layout` under GNOME/Ubuntu/
  Unity/Pantheon/Budgie and parses tokens (`appmenu`, `icon`, `menu`, `spacer` ignored):
  `appmenu:minimize,maximize,close` (right), `appmenu:close`, `close,minimize,maximize:`
  (left), etc. Fallbacks: GNOME default `appmenu:close`, right-side buttons otherwise;
  macOS left `close,minimize,maximize`. `NOTEPADRS_BUTTON_LAYOUT` or Settings → Window
  ("Title bar buttons") override detection. On GNOME sessions (`XDG_CURRENT_DESKTOP` /
  `XDG_SESSION_DESKTOP` / `DESKTOP_SESSION` contain gnome/ubuntu/unity/pantheon/budgie/
  pop) the window controls are drawn as **traffic-light circles matching Chrome on
  Linux Wayland GNOME**: red close, yellow minimize, green maximize/restore (no glyph at
  rest, glyph revealed on hover/press, brighter on hover, darker when pressed, neutral
  grey when the window is unfocused), with placement still following the GNOME layout.
  Right-clicking the empty title bar opens the desktop's native window menu (GNOME
  `xdg_toplevel.show_window_menu`). `NOTEPADRS_BUTTON_STYLE=traffic|standard` forces
  either style.
- **Rounded corners** (`Settings::rounded_corners`): Windows 11 uses DWM
  (`DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`, border colour cleared). Linux
  (Wayland/X11) and macOS use a transparent composited window when available: the wgpu
  backend requests a pre-multiplied alpha swapchain so corners are truly transparent,
  and the CPU backend uses its own ARGB8888 Wayland SHM presenter on Linux Wayland so
  the same composited corners work without a GPU. Corners become square while the window
  is maximized. Linux Wayland GNOME uses a **12 px** radius like Chrome/GNOME
  (`10 px` elsewhere).
- **GNOME Shell launcher icon**: on Linux the window sets its `app_id` / `WM_CLASS` to
  `notepadrs`, matching `notepadrs.desktop` and `StartupWMClass`, so GNOME Shell/Dock
  shows the application icon instead of the generic fallback gear. The desktop entry
  advertises `StartupNotify=true` and the window consumes the `XDG_ACTIVATION_TOKEN` /
  `DESKTOP_STARTUP_ID` from the environment and passes it to winit's
  `with_activation_token`, completing the startup-notification handshake so GNOME Shell
  shows the Dash icon as soon as the app launches instead of waiting for the first mapped
  frame or the startup timeout.
- **No console window**: Windows release binaries use the GUI subsystem
  (`#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`).

## Feature matrix

| Capability | NotepadRS |
|---|---|
| Multi-tab editing, undo/redo, line ops, comment toggle | ✅ |
| Sort lines, convert case, tabs ↔ spaces, trim whitespace | ✅ |
| Column / block mode, multi-caret editing | ✅ |
| Code folding (gutter markers, fold/unfold all) | ✅ |
| Print preview + printing | ✅ |
| Hex editing (byte/nibble, ASCII pane, binary open, raw save) | ✅ |
| Bookmarks (toggle / next / prev / clear, gutter marks) | ✅ |
| Find & Replace (regex + capture groups), Find in Files, Replace in Files | ✅ |
| Encoding & line-ending conversion, auto-detection, manual re-decode | ✅ |
| Font selection, themes, syntax highlighting, command palette | ✅ |
| Large-file mode, streaming I/O, drag & drop, explorer, minimap | ✅ |
| Macros/scripts, templates, column ruler, FTP/SFTP, file compare | ❌ documented gaps |

## Large-file support

- **Streaming open/save** (`src/core/fileio.rs`): 64 KiB chunks straight into/from the
  rope; UTF-8 with carry buffers for split code points, UTF-16 LE/BE surrogate pairs and
  CRLF boundary carries; binary detection in the first 8 KiB.
- **Chunked search** (`SearchEngine::find_all_rope`, `replacements_in_rope`): exact
  sliding window for case-sensitive literals; 256 KiB overlapping blocks (64 KiB margin)
  for regex / case-insensitive / whole-word queries; capture expansion computed during
  the scan.
- **Find in Files** caps each file at 16 MB, skips binaries and VCS/build folders, decodes
  in chunks and reuses the chunked rope search on a background thread.
- **Large-file mode**: > 2,000,000 characters disables syntax highlighting and word wrap
  (yellow `Large file · size` badge in the status bar).

| Operation (debug build) | 19 MB CRLF file (240 000 lines) |
|---|---|
| Open (streaming) | ~70 ms |
| Literal search across the file | ~4 ms |
| Save (streaming) | ~16 ms |

![Large file mode](docs/screenshots/large-file.png)

## Build & run

Requirements: Rust 1.100.1+ (see `rust-version` in `Cargo.toml`), a C linker, and on Linux
the windowing development packages:

```bash
sudo apt-get install -y libxkbcommon-dev libwayland-dev libx11-dev libxcb1-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-x11-dev
```

```bash
cargo run --release                                              # welcome screen
cargo run --release -- samples/rust_demo.rs                      # open files
cargo run --release -- --theme Daylight samples/notes.md
./target/release/notepadrs --screenshot shot.png samples/rust_demo.rs   # headless PNG
```

CLI options: `--renderer auto|gpu|cpu`, `--theme <NAME>`, `--font-size <PT>`, `--smoke-test`,
`--frames <N>`, `--screenshot <FILE>`, `--headless`, `--width`, `--height`, `-h`, `-V`.

### Packaging & installers

`packaging/` holds the platform templates and `scripts/` the packagers (used by
`release.yml` and runnable locally after building):

| Output | Built by | Notes |
|---|---|---|
| `notepadrs-<ver>-linux-x86_64.tar.gz` / `.zip` | `scripts/package-archives.sh` | Built in the Ubuntu 20.04 container alongside the `.deb`; binary, README, samples, desktop entry, copyright, SVG + PNG icons |
| `notepadrs-<ver>-linux-arm64.tar.gz` / `.zip` | `scripts/package-archives.sh` | Linux ARM64 build (Ubuntu 20.04 arm64 container on `ubuntu-24.04-arm`); same contents as the x86_64 archive |
| `notepadrs_<ver>_amd64.deb` | `scripts/package-deb.sh` / `scripts/package-deb-docker.sh` | Debian 13 (trixie) and Ubuntu 20.04+; built in an **Ubuntu 20.04 container** (glibc 2.31 baseline, verified with `objdump`), installs `/usr/bin/notepadrs`, `.desktop`, hicolor icons, docs and maintainer scripts |
| `notepadrs_<ver>_arm64.deb` | `scripts/package-deb.sh` | Same package for ARM64, built in an Ubuntu 20.04 arm64 container (glibc 2.31 baseline) |
| `notepadrs-<ver>-windows-x86_64-setup.exe` | `packaging/windows/notepadrs.iss` (Inno Setup 6/7) | Per-user or all-users install, Start Menu + optional desktop shortcut, uninstaller, app icon |
| `notepadrs-<ver>-windows-arm64-setup.exe` | `packaging/windows/notepadrs.iss` (Inno Setup 6/7) | Native Windows on ARM installer (`ArchitecturesAllowed=arm64`), built on the `windows-11-arm` runner |
| `notepadrs-<ver>-windows-{x86_64,arm64}.tar.gz` / `.zip` | `scripts/package-archives.sh` | Portable unpackaged builds |
| `notepadrs-<ver>-macos15-arm64.dmg` / `.pkg` | `scripts/package-macos.sh` | macOS 15 Apple Silicon (`arm64`) `NotepadRS.app`, ad-hoc signed, Applications drop target |
| `notepadrs-<ver>-macos15-x86_64.dmg` / `.pkg` | `scripts/package-macos.sh` | macOS 15 Intel (`x86_64`) `NotepadRS.app`, ad-hoc signed, Applications drop target |
| `notepadrs-<ver>-macos15-universal.dmg` / `.pkg` | `scripts/package-macos.sh` | macOS 15 universal (`arm64` + `x86_64`) `NotepadRS.app`, ad-hoc signed, Applications drop target |
| `notepadrs-<ver>-macos15-{arm64,x86_64,universal}.tar.gz` / `.zip` | `scripts/package-archives.sh` | Portable unpackaged builds (one archive per architecture) |

**File-manager "Open with" integration** is wired into each platform package:

- **Linux**: `notepadrs.desktop` registers NotepadRS for plain text, Markdown, common
  source/config formats and generic `application/octet-stream` files, so it appears in
  the file manager's right-click **Open With** menu. The `.deb` post-install hook
  refreshes the desktop/MIME database. GNOME Files (Nautilus 3.x/4.x) additionally gets a
  top-level **Open with NotepadRS** context-menu item for common text MIME types and text
  extensions through the bundled `nautilus-python` extension; restart Files after
  installing/upgrading to load it.
  The `.deb` also makes NotepadRS the default handler for common text types (`.txt`,
  `.c`, `.cpp`/`.c++`, `.h`, `.md`, `.rs`, `.py`, `.json`, `.yaml`, `.toml`, `.sh`, …)
  through `/etc/xdg/mimeapps.list` and the installing user's `~/.config/mimeapps.list`.
  Nautilus therefore shows **Open With NotepadRS** as its first item and double-click
  opens text files with NotepadRS; uninstalling removes those entries again.
- **Windows**: the Inno Setup installer has a default-checked **Add 'Open with NotepadRS'
  to the file context menu** task. It writes per-user `HKCU\Software\Classes\*\shell\NotepadRS`
  entries (uninstaller removes them) and launches `notepadrs.exe "%1"`.
- **macOS**: `Info.plist` declares text/source types plus `public.data` with
  `LSHandlerRank=Alternate`, so Finder's right-click **Open With** lists NotepadRS for any
  file. `src/render/macos_open.rs` handles the `application:openURLs:` Apple event and
  opens the chosen files in the running app (or at launch) via the engine's `DropPaths`
  action.

```bash
# Linux: Ubuntu 20.04 container builds the binary, the .deb and the tar.gz/zip archives
bash scripts/package-deb-docker.sh 0.1.0 dist target-linux
# (or, on a Debian/Ubuntu host: bash scripts/package-deb.sh 0.1.0 target/release/notepadrs dist amd64)
bash scripts/package-archives.sh 0.1.0 linux-x86_64 target/release/notepadrs dist
# Linux ARM64: run the same container build on an arm64 host (arm64 Ubuntu 20.04 image)
# Windows (Git Bash; Inno Setup 6/7 on PATH or installed per-user by the workflow)
bash scripts/package-archives.sh 0.1.0 windows-x86_64 target/release/notepadrs.exe dist
iscc packaging/windows/notepadrs.iss /DAppVersion=0.1.0
# Windows on ARM: same steps on an arm64 Windows host with
# /DArchSuffix=arm64 /DAllowedArch=arm64
# macOS 15: build x86_64, arm64 and universal binaries, then package each
MACOSX_DEPLOYMENT_TARGET=15.0 cargo build --release --locked --target x86_64-apple-darwin
MACOSX_DEPLOYMENT_TARGET=15.0 cargo build --release --locked --target aarch64-apple-darwin
cp target/x86_64-apple-darwin/release/notepadrs target/notepadrs-x86_64
cp target/aarch64-apple-darwin/release/notepadrs target/notepadrs-arm64
lipo -create target/notepadrs-x86_64 target/notepadrs-arm64 -output target/notepadrs-universal
for arch in x86_64 arm64 universal; do
  bash scripts/package-archives.sh 0.1.0 "macos15-$arch" "target/notepadrs-$arch" dist
  bash scripts/package-macos.sh 0.1.0 "target/notepadrs-$arch" dist "$arch"
done
```

Icons come from `scripts/gen-icons.py` (pure Python, no dependencies) into
`packaging/icons/` (SVG, PNG 16–1024, `.ico`, `.icns`). Windows and macOS packages are
unsigned/ad-hoc signed; see `packaging/macos/INSTALL.txt` for the Gatekeeper first-launch
note.

### Configuration

JSON settings in the platform config directory (`%APPDATA%\notepadrs\config.json`,
`~/Library/Application Support/notepadrs/config.json`, `~/.config/notepadrs/config.json`);
`NOTEPADRS_CONFIG_DIR` redirects it. Stored: theme, font size, renderer, editor toggles,
tab width, recent files, window size, `button_layout`, `rounded_corners`, `ui_font`,
`editor_font`. Unknown/missing fields are tolerated.

## CI/CD (GitHub Actions)

- **`ci.yml`** — on push to `main`, PRs, tags and manual dispatch:
  - `lint`: `cargo fmt --all -- --check` + `cargo clippy --all-targets -- -D warnings`.
  - `test` matrix (`ubuntu-latest`, `ubuntu-24.04-arm`, `windows-latest`, `windows-11-arm`,
    `macos-15-intel`): `cargo test
    --all-targets`, `cargo build --release`, packaging smoke test for the `tar.gz` + `zip`
    archives on every OS, bounded best-effort window smoke tests, screenshot artifacts.
  - `deb`: builds the Linux binary, the `.deb` and the `tar.gz` + `zip` archives inside
    an **Ubuntu 20.04 container** with `scripts/deb-container-build.sh` (fail-fast glibc
    symbol check against 2.31) on both `linux-x86_64` and `linux-arm64`, and uploads
    them as artifacts.
- **`release.yml`** — on `v*` tags or manual dispatch:
  - Windows: release binaries for `x86_64` and `arm64`, `tar.gz` + `zip` archives, and
    Inno Setup installers `notepadrs-<version>-windows-{x86_64,arm64}-setup.exe`.
  - macOS 15 (`macos-15-intel` runner builds both targets): `arm64` (Apple Silicon) and
    `x86_64` (Intel) release binaries plus a `lipo` universal binary; each gets its own
    `tar.gz` + `zip` archives, `.dmg` and `.pkg` installer.
  - Linux: `tar.gz` + `zip` archives and Debian 13 compatible `.deb` packages for both
    `x86_64` and `arm64`, all built in the Ubuntu 20.04 container on the matching
    architecture runner.
  - A final job downloads all artifacts and publishes a GitHub Release using the
    categorized notes in `.github/release-notes/<tag>.md` (Features / Bug Fixes /
    Breaking Changes and Notices); the mandatory format is documented in
    [docs/RELEASE_POLICY.md](docs/RELEASE_POLICY.md) and validated by
    `scripts/validate-release-notes.sh`. Auto-generated release notes are not used.
- **`release-notes.yml`** — when a file under `.github/release-notes/` changes on
  `main`, updates the matching existing GitHub Release body from that file.

Reproduce locally:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

## Keyboard & mouse

| Shortcut | Action |
|---|---|
| `Ctrl+N` `Ctrl+O` `Ctrl+S` `Ctrl+Shift+S` | New / open / save / save as |
| `Ctrl+W` `Ctrl+Tab` `Ctrl+Shift+Tab` | Close tab / next / previous tab |
| `Ctrl+Z` `Ctrl+Y` `Ctrl+Shift+Z` | Undo / redo |
| `Ctrl+X` `Ctrl+C` `Ctrl+V` `Ctrl+A` | Cut / copy / paste / select all |
| `Ctrl+F` `Ctrl+H` `Ctrl+Shift+F` | Find / replace / Find in Files |
| `Alt+R` | Toggle regular expression in the Find bar / Find in Files |
| `Ctrl+Shift+L` | Show all matching lines window |
| `Ctrl+Shift+V` | Toggle Markdown preview |
| `F3` `Shift+F3` | Find next / previous |
| `Ctrl+G` `Ctrl+P` | Go to line / print preview |
| `Ctrl+D` `Ctrl+Shift+K` `Alt+↑/↓` | Duplicate / delete / move line (one step for every caret/selection) |
| `Ctrl+Alt+↑/↓` | Add caret above / below (multi-caret) |
| `Ctrl+J` | Join lines (joins each caret line / selection) |
| `Ctrl+/` `Tab` `Shift+Tab` | Comment toggle / indent / outdent |
| `Ctrl+Shift+H` | Toggle hex mode |
| `Ctrl+F2` `F2` `Shift+F2` | Toggle / next / previous bookmark |
| `Ctrl+Shift+P` `Ctrl+B` `Ctrl+,` `F1` | Palette / sidebar / settings / shortcuts |
| `Ctrl++` `Ctrl+-` `Ctrl+0` | Zoom in / out / reset |
| `Esc` `Ctrl+Q` | Close overlay / quit (asks to save) |

Mouse: click/drag/word/line selection, `Shift+Alt+drag` block selection, `Ctrl+click` add caret,
gutter triangle click folds/unfolds, Shift+wheel horizontal scroll, minimap/scrollbar drag,
window border drag to resize.

## Benchmarks

`src/bin/notepadrs-bench.rs` (also `cargo bench --bench performance`) measures startup,
file open/save (UTF-8, UTF-16, GBK), allocation peaks, editing latency, tree-sitter vs
syntect highlighting, search and frame timing. Output uses `check.*` lines (deterministic
checksums) and `measure.*` lines (timings). See [`docs/benchmarks.md`](docs/benchmarks.md)
for results, bottleneck analysis and the fast-anything before/after comparison.

```bash
cargo run --release --bin notepadrs-bench
cargo run --release --bin notepadrs-bench -- --only render   # startup|io|highlight|search|render
```

## Testing

```bash
cargo test                                   # 117 unit + 20 interaction + 16 feature + large-file + 14 screenshot tests
cargo test --test screenshots                # writes PNGs to target/screenshots/
cargo test --test features                   # block/multi-caret/multi-line/fold/print/encoding/fonts/hex/Find in Files/Replace in Files
```

CI runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, all 155 tests on
Linux, Windows and macOS 15, release builds, archive packaging smoke tests, and the
Ubuntu 20.04 container `.deb` build. Verified locally on Windows 11: all 155 tests,
clippy, release build, GUI subsystem (no console, PE subsystem = 2), title-bar drag /
double-click / maximise-button viewport-command tests, and the Inno Setup installer.

## Known limitations

- No macros/scripts, file templates, column ruler, FTP/SFTP, file compare. Code folding is
  indentation-based and suspended while word wrap is active (analyses up to 250 000
  lines).
- Legacy code pages stream through `encoding_rs::Decoder`/`Encoder` in 64 KiB chunks, so
  memory stays proportional to the rope; the first 512 KiB are sampled for detection.
- Print spooling writes a temporary text file with form-feed page breaks and calls the OS
  print command; paper size/margins are fixed in the preview.
- Hex mode is capped at 16 MiB with no undo stack of its own (leaving hex mode applies
  unsaved bytes to the text document).
- Rounded corners outside Windows 11 need a composited window surface.
- IME pre-edit underline is not painted (committed text inserts correctly); regex engine
  lacks look-behind/back-references; multi-caret editing covers carets, selections and line
  operations, but has no per-caret clipboard history or column-edit nibble mode.

## License

This project is licensed under the MIT License — see the [LICENSE](LICENSE) file for details.

Copyright (c) 2026 notepadrs contributors
