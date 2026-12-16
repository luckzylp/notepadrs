# NotepadRS

A modern, cross-platform, **native** text editor written in Rust, with a rich set of
power-editor features for large files, multi-caret editing, hex editing, folder-wide
search and replace, and live Markdown preview. The UI is immediate-mode **egui** (no
Electron, no WebView, no HTML/CSS/JS) with a strict **UI / engine split**: the UI thread only paints
and sends actions, while a dedicated engine worker thread owns all state and executes
every piece of logic (file I/O, search, encoding, folding, printing, …). It ships with
**two renderers sharing the exact same UI**:

- **GPU renderer** — hardware accelerated through `wgpu` (Vulkan / Metal / DirectX 12)
- **CPU renderer** — a pure software rasterizer built into this crate, presented with
  `softbuffer`; it needs no GPU or graphics driver

The default rendering mode is **Auto**: it tries the GPU backend first and falls back to
the CPU rasterizer (with a toast) when no usable adapter is available. Set Auto / GPU /
CPU in *Settings → Rendering* (restart applies the change) or `--renderer auto|gpu|cpu`.

![NotepadRS: self-drawn title bar, find/replace, folding gutter markers and explorer sidebar](docs/screenshots/editor-find-sidebar.png)

## Highlights

| Area | What you get |
|---|---|
| **Editing** | Multi-tab documents, rope-backed buffers (`ropey`), undo/redo with typing coalescing, auto-indent, tab/outdent, duplicate/delete/move lines, comment toggle, trim whitespace, go-to-line, command palette |
| **Text tools** | Sort lines (ascending/descending, ignore case, unique), convert case (UPPER/lower/Title/iNVERT), tabs ↔ spaces, Convert to Encoding, Reload with Encoding, LF/CRLF/CR conversion |
| **Column & multi-caret** | `Alt+drag` rectangular column/block selection (typing replaces the rectangle on every covered line, Backspace/Delete removes it, copy/cut work on the block); `Ctrl+click` adds carets, typing/Backspace/Delete apply at every caret, `←/→` move all carets, `Esc` clears |
| **Code folding** | Indentation-based folds with bracket-aware closing lines, gutter triangle markers (click to toggle), Fold All / Unfold All, fold-aware row mapping, caret clamping and scrolling |
| **Print** | Paginated print preview window (line numbers, header, wrapped long lines, multi-page) and OS printing (`notepad /p` on Windows, `lp`/`lpr` on Linux/macOS) |
| **Hex mode** | Byte-level hex editor with offset/hex/ASCII panes, nibble editing, keyboard navigation; `Ctrl+S` writes raw bytes and re-syncs the text model; binary files open directly in hex mode (16 MiB cap) |
| **Bookmarks** | `Ctrl+F2` toggle, `F2`/`Shift+F2` next/previous (wrap-around), clear all, accent ribbon markers in the gutter |
| **Search** | Find/replace bar with `Aa`, `W`, `.*` toggles, capture-group replacement (`$1`, `${name}`), live counter, wrap-around navigation (`Enter`/`F3`/`Shift+F3`); Replace All is one undo step. **Search Results window** (`Ctrl+Shift+L` or the list icon in the Find bar / Search menu) lists every matching line with line number and highlighted match; clicking a row jumps to and selects that match |
| **Markdown preview** | Side-by-side live preview for `.md` / `.markdown` files (`Ctrl+Shift+V`, eye icon in the toolbar, or View → Markdown Preview): headings, paragraphs, emphasis/strong/strikethrough, inline code, fenced code blocks, block quotes, nested ordered/unordered/task lists, tables, horizontal rules and links, rendered with the active theme and re-parsed only when the document changes |
| **Find in Files** | `Ctrl+Shift+F` dialog: folder + extension filter, background worker scan, `file:line:col` + preview results, click to open with the match selected. **Replace in Files**: replacement field + Replace All rewrites every matching file on a background thread (regex captures `$1` / `${name}` supported), preserving each file's encoding, BOM and line endings, and reloads clean open tabs afterwards |
| **Syntax highlighting** | tree-sitter (incremental re-parse on edits) for Rust, Python, JavaScript, TypeScript, JSON, C, C++, Go, Java, Bash, CSS, HTML, Ruby, PHP, C#, YAML, TOML, Lua, Zig; syntect fallback for other languages |
| **Encodings** | Auto-detection: BOM → UTF-16 NUL sniffing → strict streaming UTF-8 → `chardetng` legacy detection; convert/reload with a comprehensive encoding set: ANSI, UTF-8 / UTF-8-BOM / UTF-16 LE/BE (with or without BOM) / UCS-2, GBK, GB18030, Big5, Shift-JIS, EUC-JP, ISO-2022-JP, EUC-KR, Windows-1250…1258 & 874, ISO-8859-2…16, KOI8-R/U, IBM866, Macintosh, X-Mac-Cyrillic (Encoding menu or status-bar picker) |
| **Fonts** | `fontdb` enumerates installed families; Settings → Fonts picks any UI font and any editor monospace font (applied live, persisted) with a CJK fallback |
| **UI** | Self-drawn frameless title bar on every platform, conventional menu bar (File / Edit / Search / View / Encoding / Tools / Help; Settings lives under Tools), Find in Files dialog, print preview, font-aware Settings, welcome screen, command palette, shortcuts reference, explorer sidebar, minimap, status bar, toasts, procedural vector icons |
| **Window chrome** | Title bar drag (`StartDrag`), double-click maximise, minimise / maximise-restore / close, 8-way border resize grips (`BeginResize`) via egui viewport commands; GNOME `button-layout` aware window buttons (Wayland & X11) drawn as **traffic-light circles** on GNOME sessions (standard rectangles elsewhere, `NOTEPADRS_BUTTON_STYLE=traffic` or `standard` overrides); rounded corners (Windows 11 DWM, transparent composited GPU surfaces elsewhere); **no console window** in Windows release builds |
| **Themes** | Midnight, Eighties, Solarized Dark, Daylight, Solarized Light — each pairing a syntect colour scheme with matching chrome |
| **Large files** | 64 KiB chunked streaming read/write, chunked literal and regex search over the rope, large-file mode (no syntax highlight or wrap) above 2,000,000 characters |
| **Rendering** | Auto (GPU first, CPU fallback) / GPU (`wgpu`) / CPU (optimized software rasterizer) selectable in Settings → Rendering or `--renderer auto|gpu|cpu` |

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
UI thread — src/ui/mod.rs (egui only)
  • paints from `&EditorApp` behind the engine mutex (read-only)
  • keeps ephemeral drafts/scroll/layout caches in `UiLocal`
  • turns input into `Action` / `EditorOp` values; never opens files, searches,
    sorts, prints or mutates a document itself
        │  Action (UI → engine)                 ▲  &EditorApp (read lock while painting)
        ▼                                        │
Engine worker thread — src/engine.rs + src/app/mod.rs
  • owns `EditorApp` and applies every Action: commands, editor ops, find/replace,
    file open/save, streaming encode/decode, hex edits, folders, sorting/case,
    folding, printing, settings/fonts, background job results
  • calls `ctx.request_repaint()` when state changed
        │
        ├── background threads: Find in Files scans, font-family enumeration
        └── native file dialogs: engine raises DialogRequest → UI thread shows rfd
            dialog → DialogResult action (keeps native dialogs on the main thread)
```

- `Action` (`src/app/mod.rs`): `Cmd`, batched `EditorOp`s, `SetFind` drafts, `GotoLine`,
  `DialogResult`, `DropPaths`, `ToggleSidebarDir`, `ApplySettings`, `FindFilesRun`,
  `FindFilesDone`, `Sync` (test barrier), …
- `EditorOp` (`src/core/ops.rs`): clicks/drags, caret movement, insert/delete, cut, fold
  toggles, hex nibble edits — the editor canvas only emits these; the engine applies them.
- The headless harness and all tests run the **real** engine thread and synchronise per
  frame, so the production threading model is exercised by every test.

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
- **GNOME Wayland button layout & traffic lights**: on Linux the app runs
  `gsettings get org.gnome.desktop.wm.preferences button-layout` under GNOME/Ubuntu/
  Unity/Pantheon/Budgie and parses tokens (`appmenu`, `icon`, `menu`, `spacer` ignored):
  `appmenu:minimize,maximize,close` (right), `appmenu:close`, `close,minimize,maximize:`
  (left), etc. Fallbacks: GNOME default `appmenu:close`, right-side buttons otherwise;
  macOS left `close,minimize,maximize`. `NOTEPADRS_BUTTON_LAYOUT` or Settings → Window
  ("Title bar buttons") override detection. On GNOME sessions (`XDG_CURRENT_DESKTOP` /
  `XDG_SESSION_DESKTOP` / `DESKTOP_SESSION` contain gnome/ubuntu/unity/pantheon/budgie/
  pop) the three window buttons are drawn in the **system traffic-light style** — red
  close, yellow minimize, green maximize/restore circles that reveal their glyph on
  hover and mute when the window is unfocused; placement still follows the GNOME layout.
  `NOTEPADRS_BUTTON_STYLE=traffic|standard` forces either style.
- **Rounded corners** (`Settings::rounded_corners`): Windows 11 uses DWM
  (`DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`, border colour cleared) for both
  backends; Linux (Wayland/X11) and macOS with the GPU backend use a transparent window,
  `PreMultiplied` alpha surface and rounded title/status bar frames (CPU/softbuffer stays
  opaque). Linux is a first-class target for this.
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

## Rendering: GPU and CPU

```
src/render/
  software.rs   CPU rasterizer: triangles → RGBA8 framebuffer (top-left fill rule,
                bilinear sampling with clamp-to-edge, premultiplied alpha)
  cpu.rs        winit + softbuffer presentation
  gpu.rs        winit + wgpu presentation through egui-wgpu's Painter
  mod.rs        winit ApplicationHandler: frameless/transparent window, viewport
                command translation, repaint scheduling, GPU → CPU fallback
```

The default mode is **Auto**: the app tries the GPU backend, and if initialisation fails
it logs, toasts and falls back to the CPU rasterizer for that session. Settings → Rendering
(Auto / GPU / CPU) persists the choice and asks for a restart; `--renderer auto|gpu|cpu`
overrides it for one run. The status bar shows `Auto · <backend>` or the forced backend.
The software rasterizer is also used by `--screenshot` and every test; it parallelizes
scanline bands across cores and fast-paths solid-colour triangles.

## Build & run

Requirements: Rust 1.85+, a C linker, and on Linux the windowing development packages:

```bash
sudo apt-get install -y libxkbcommon-dev libwayland-dev libx11-dev libxcb1-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-x11-dev
```

```bash
cargo run --release                                              # welcome screen
cargo run --release -- samples/rust_demo.rs                      # open files
cargo run --release -- --renderer cpu --theme Daylight samples/notes.md
./target/release/notepadrs --screenshot shot.png samples/rust_demo.rs   # headless PNG
```

CLI options: `--renderer auto|gpu|cpu`, `--theme <NAME>`, `--font-size <PT>`, `--smoke-test`,
`--frames <N>`, `--screenshot <FILE>`, `--headless`, `--width`, `--height`, `-h`, `-V`.

### Configuration

JSON settings in the platform config directory (`%APPDATA%\notepadrs\config.json`,
`~/Library/Application Support/notepadrs/config.json`, `~/.config/notepadrs/config.json`);
`NOTEPADRS_CONFIG_DIR` redirects it. Stored: theme, font size, renderer, editor toggles,
tab width, recent files, window size, `button_layout`, `rounded_corners`, `ui_font`,
`editor_font`. Unknown/missing fields are tolerated.

## CI/CD (GitHub Actions)

- **`ci.yml`** — on push to `main`, PRs, tags, manual dispatch: `lint` job (fmt check +
  `cargo clippy --all-targets -- -D warnings` on ubuntu) and a 3-OS `test` matrix
  (ubuntu/windows/macos): `cargo test --all-targets`, `cargo build --release`, real-window
  smoke test with the CPU rasterizer (`xvfb-run` on Linux), screenshot artifacts.
- **`release.yml`** — on `v*` tags: builds Linux x86_64, Windows x86_64 and macOS arm64
  release binaries, packages `notepadrs-<version>-<platform>.{tar.gz,zip}` with README,
  samples and `packaging/linux/notepadrs.desktop`, uploads artifacts and publishes a
  GitHub Release with generated notes.

Reproduce locally:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
./target/release/notepadrs --renderer cpu --smoke-test --frames 6 samples/rust_demo.rs
```

## Keyboard & mouse

| Shortcut | Action |
|---|---|
| `Ctrl+N` `Ctrl+O` `Ctrl+S` `Ctrl+Shift+S` | New / open / save / save as |
| `Ctrl+W` `Ctrl+Tab` `Ctrl+Shift+Tab` | Close tab / next / previous tab |
| `Ctrl+Z` `Ctrl+Y` `Ctrl+Shift+Z` | Undo / redo |
| `Ctrl+X` `Ctrl+C` `Ctrl+V` `Ctrl+A` | Cut / copy / paste / select all |
| `Ctrl+F` `Ctrl+H` `Ctrl+Shift+F` | Find / replace / Find in Files |
| `Ctrl+Shift+L` | Show all matching lines window |
| `Ctrl+Shift+V` | Toggle Markdown preview |
| `F3` `Shift+F3` | Find next / previous |
| `Ctrl+G` `Ctrl+P` | Go to line / print preview |
| `Ctrl+D` `Ctrl+Shift+K` `Alt+↑/↓` | Duplicate / delete / move line |
| `Ctrl+/` `Tab` `Shift+Tab` | Comment toggle / indent / outdent |
| `Ctrl+Shift+H` | Toggle hex mode |
| `Ctrl+F2` `F2` `Shift+F2` | Toggle / next / previous bookmark |
| `Ctrl+Shift+P` `Ctrl+B` `Ctrl+,` `F1` | Palette / sidebar / settings / shortcuts |
| `Ctrl++` `Ctrl+-` `Ctrl+0` | Zoom in / out / reset |
| `Esc` `Ctrl+Q` | Close overlay / quit (asks to save) |

Mouse: click/drag/word/line selection, `Alt+drag` block selection, `Ctrl+click` add caret,
gutter triangle click folds/unfolds, Shift+wheel horizontal scroll, minimap/scrollbar drag,
window border drag to resize.

## Benchmarks

`src/bin/notepadrs-bench.rs` (also `cargo bench --bench performance`) measures startup,
file open/save (UTF-8, UTF-16, GBK), allocation peaks, editing latency, tree-sitter vs
syntect highlighting, search and CPU-renderer frame cost. Output uses `check.*` lines
(deterministic checksums) and `measure.*` lines (timings). See
[`docs/benchmarks.md`](docs/benchmarks.md) for results, bottleneck analysis and the
fast-anything before/after comparison.

```bash
cargo run --release --bin notepadrs-bench
cargo run --release --bin notepadrs-bench -- --only render   # startup|io|highlight|search|render
```

## Testing

```bash
cargo test                                   # 107 unit + 19 interaction + 14 feature + large-file + 14 screenshot tests
cargo test --test screenshots                # writes PNGs to target/screenshots/
cargo test --test features                   # block/multi-caret/fold/print/encoding/fonts/hex/Find in Files/Replace in Files
```

Verified locally on Windows 11: `cargo fmt --check`, `cargo clippy --all-targets -D
warnings`, all 155 tests, debug/release GPU + CPU real-window smoke tests, release GUI
subsystem (no console, PE subsystem = 2), title-bar drag / double-click / maximise-button
viewport-command tests, Linux and macOS target `cargo check`.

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
- Rounded corners on non-Windows need the GPU backend; CPU/softbuffer draws square
  corners there. Windows uses DWM for both.
- IME pre-edit underline is not painted (committed text inserts correctly); regex engine
  lacks look-behind; multi-caret vertical movement/selection is basic.

## License

MIT
