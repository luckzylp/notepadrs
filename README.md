# RS Editor

A modern, cross-platform, **native** text editor written in Rust with a rich feature
set for large files, multi-caret editing, hex editing, folder-wide search and replace,
and more. RS Editor uses an immediate-mode native UI  
(no Electron, no WebView, no HTML/CSS/JS) and ships with **two renderers sharing the  
exact same UI**:

- **GPU renderer** — hardware accelerated through `wgpu` (Vulkan / Metal / DirectX 12);  
  picked by default and used automatically whenever a GPU adapter is available
- **CPU renderer** — a pure software rasterizer built into this crate, presented with  
  `softbuffer`; it needs no GPU or graphics driver at all and is the automatic fallback  
  when GPU initialisation fails

![RS Editor with the self-drawn title bar, find bar and project sidebar](docs/screenshots/editor-find-sidebar.png)

## Highlights

| Area              | What you get                                                                                                                                                                                                                                                                   |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| **Editing**       | Multi-tab documents, rope-backed buffers (`ropey`), unlimited-style undo/redo with typing coalescing, multi-line selection, auto-indent, tab/outdent, duplicate/delete/move lines, toggle line comments, trim trailing whitespace                                              |
| **Text tools** | Sort lines (ascending / descending / ignore case / unique), convert case (UPPER / lower / Title / iNVERT), tabs → spaces and spaces → tabs, encoding conversion (UTF-8, UTF-8 BOM, UTF-16 LE/BE), LF / CRLF / CR conversion                                                    |
| **Hex mode**      | Byte-level hex editor: offset / 16-byte hex / decoded text panes, nibble-by-nibble editing, keyboard navigation, Ctrl+S writes the raw bytes and re-synchronises the text model; binary files open directly in hex mode (16 MiB working-set cap)                         |
| **Bookmarks**     | Ctrl+F2 toggle, F2 / Shift+F2 next / previous (wrap-around), clear all, accent ribbon markers in the gutter                                                                                                                                                                    |
| **Search**        | Find & replace bar with case-sensitive (`Aa`), whole-word (`W`) and regular-expression (`.*`) toggles, capture-group replacement (`$1`, `${name}`), live match counter, wrap-around navigation (Enter / Shift+Enter / F3 / Shift+F3), Replace and Replace All as one undo step |
| **Find in Files** | Ctrl+Shift+F dialog: folder + extension filter, background thread scan, line:column + preview result list, click to open the file with the match selected. Binary files, oversized files and build/VCS folders are skipped; chunked rope search is reused                      |
| **Syntax**        | 70+ languages via `syntect`, incremental per-line highlighting state cache, automatic language detection by extension / special filename / shebang, manual override from the status bar                                                                                        |
| **UI**            | Self-drawn frameless title bar on every platform (logo, menus, centred document title, drag region, window controls), command palette, Go-to-Line, shortcut reference, Settings window, explorer sidebar, minimap, status bar, toasts, procedural vector icons                 |
| **Window chrome** | GNOME `button-layout` aware window buttons (Wayland & X11), rounded window corners (Windows 11 DWM; transparent composited corners on GPU backends), border resize grips, double-click to maximise                                                                             |
| **Themes**        | Five tuned themes: Midnight, Eighties, Solarized Dark, Daylight, Solarized Light — each pairing a syntect colour scheme with matching chrome                                                                                                                                   |
| **Files**         | Streaming UTF-8 / UTF-8 BOM / UTF-16 LE / UTF-16 BE / lossy UTF-8 decoding, LF / CRLF / CR detection, binary-file detection (binary files open in hex mode), drag & drop of files and folders, recent files                                                                    |
| **Large files**   | 64 KiB chunked streaming read/write, chunked literal and regex search over the rope, large-file mode (no syntax highlight or wrap) above 2,000,000 characters                                                                                                                  |
| **Rendering**     | GPU (`wgpu`) and CPU (software rasterizer) backends, automatic fallback to CPU, live switch from Settings / menu / `--renderer`                                                                                                                                                |

| Welcome                                         | Command palette                                          | Hex mode                                   |
| ----------------------------------------------- | -------------------------------------------------------- | ------------------------------------------ |
| ![Welcome screen](docs/screenshots/welcome.png) | ![Command palette](docs/screenshots/command-palette.png) | ![Hex mode](docs/screenshots/hex-mode.png) |

| Daylight theme + bookmarks                 | Find in Files                                        | Drag & drop                                     |
| ------------------------------------------ | ---------------------------------------------------- | ----------------------------------------------- |
| ![Daylight](docs/screenshots/daylight.png) | ![Find in Files](docs/screenshots/find-in-files.png) | ![Drop overlay](docs/screenshots/drag-drop.png) |

## Self-drawn title bar & window chrome

The window is created **frameless** (`with_decorations(false)`) on Windows, Linux and  
macOS; the title bar is painted by the application itself so it looks and behaves the  
same everywhere, while still following desktop conventions:

- **Contents**: app logo, `File / Edit / Search / View / Help` menus, theme and settings  
  shortcut icons, the document title (with a dirty dot) centred in the draggable region,  
  and the window buttons (minimize, maximize / restore, close). The close button routes  
  through the normal quit flow, so unsaved documents prompt first.
- **Behaviour**: drag the title region to move the window (`ViewportCommand::StartDrag`),  
  double-click it to toggle maximize, click the buttons to minimize / maximize-restore /  
  close. Border resize grips (`ViewportCommand::BeginResize`) along all eight edges let  
  the frameless window be resized.
- **Button placement follows the desktop**, especially GNOME on Wayland:
  - On Linux the app reads `gsettings get org.gnome.desktop.wm.preferences button-layout`  
    when running under GNOME / Ubuntu / Unity / Pantheon / Budgie (`XDG_CURRENT_DESKTOP`,  
    `XDG_SESSION_DESKTOP`, `DESKTOP_SESSION`). Layouts such as  
    `appmenu:minimize,maximize,close` (right), `appmenu:close` (close only) or  
    `close,minimize,maximize:` (left) are parsed token by token — unknown decoration  
    tokens (`appmenu`, `icon`, `menu`, `spacer`, …) are ignored. If `gsettings` is not  
    available on GNOME the app falls back to GNOME's default (`appmenu:close`).
  - Windows: `minimize,maximize,close` on the right. macOS: `close,minimize,maximize` on  
    the left.
  - `RSEDITOR_BUTTON_LAYOUT="close,minimize,maximize:"` overrides detection, and  
    Settings → Window exposes a "Title bar buttons" field (`auto` by default).
- **Rounded corners** (`Settings::rounded_corners`, default on):
  - **Windows 11**: `DwmSetWindowAttribute(DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND)` rounds the undecorated window and the DWM border colour is cleared —  
    works for both GPU and CPU backends.
  - **Linux (Wayland / X11) and macOS with the GPU backend**: the window is transparent  
    (`with_transparent(true)`), `egui-wgpu` negotiates a `PreMultiplied` alpha surface,  
    the frame is cleared to transparent and the title bar / status bar frames carry the  
    rounded corner radii — so corners are antialiased against the desktop, including on  
    GNOME Wayland (Linux is treated as a first-class target here).
  - The CPU (`softbuffer`) backend on non-Windows platforms presents an opaque surface,  
    so corners stay square there; colours still match the window background.
- No native chrome is used on any platform, so the UI is identical everywhere.

## Feature parity

The feature matrix summarizes the implemented capabilities:

| Capability                                                                     | RS Editor         |
| -------------------------------------------------------------------------------------------- | ----------------- |
| Multi-tab editing, undo/redo, line ops, comment toggle                                       | ✅                 |
| Sort lines, convert case, tabs ↔ spaces, trim whitespace                                     | ✅                 |
| Hex editing (byte/nibble, ASCII pane, binary open, raw save)                                 | ✅                 |
| Bookmarks (toggle / next / prev / clear, gutter marks)                                       | ✅                 |
| Find & Replace with regex + capture groups, F3 navigation                                    | ✅                 |
| Find in Files (background scan, results list, jump to match)                                 | ✅                 |
| Encoding + line-ending conversion                                                            | ✅                 |
| Large-file mode + streaming I/O                                                              | ✅                 |
| Drag & drop, recent files, explorer sidebar, minimap                                         | ✅                 |
| Syntax highlighting, themes, command palette                                                 | ✅                 |
| <u>Column </u>/ block mode, multi-caret, code folding, macros, FTP/SFTP, file compare, print | ❌ documented gaps |


## Large-file support

Large files are a first-class concern, not an afterthought. RS Editor never needs to hold  
two or three complete copies of a file in memory:

- **Streaming open** (`src/core/fileio.rs`): files are decoded incrementally in 64 KiB  
  chunks straight into the rope. UTF-8 (invalid-byte replacement with a carry buffer for  
  code points split across chunks), UTF-16 LE/BE (surrogate pairs split across chunks are  
  handled), LF / CRLF / CR normalization with CR-at-chunk-boundary carry, and NUL-byte  
  binary detection in the first 8 KiB.
- **Streaming save**: the rope is iterated chunk by chunk and encoded directly into a  
  buffered writer with the document's EOL style and encoding — no full-size temporary  
  `String` / `Vec<u8>`.
- **Chunked search** (`SearchEngine::find_all_rope`, `replacements_in_rope`):
  - case-sensitive literal queries use an exact sliding-window scan with a carry shorter  
    than the needle (matches spanning rope chunks are found, no full-text copy);
  - regex / case-insensitive / whole-word queries scan the rope in 256 KiB overlapping  
    blocks (keeping a 64 KiB safety margin and growing the window for long matches), so  
    matching is streamed too;
  - capture-group expansion for replacement is computed during the scan.
- **Find in Files** reads each candidate file with a 16 MB size cap, skips binaries  
  (NUL byte in the first 8 KiB), decodes in chunks and reuses the chunked rope search.
- **Large-file mode**: documents larger than 2,000,000 characters automatically disable  
  syntax highlighting and word wrap to keep scrolling and typing responsive. The status  
  bar shows a yellow **Large file · size** badge.
- **Status bar** always shows the document size, line-ending style and encoding; line  
  numbers come from the rope in O(log n) so files with millions of lines stay navigable.

Measured on a debug build on the development machine (release is faster):

| Operation                            | 19 MB CRLF file (240 000 lines) | 30 MB file (300 000 lines, incl. 4 UI frames) |
| ------------------------------------ | ------------------------------- | --------------------------------------------- |
| Open (streaming)                     | ~70 ms                          | whole headless session ~0.8 s                 |
| Literal search across the whole file | ~4 ms                           | —                                             |
| Save (streaming)                     | ~16 ms                          | —                                             |
| JSON/UTF-16 LE save (streaming)      | ~68 ms                          | —                                             |
| Full text comparison                 | ~25 ms                          | —                                             |

![Large file mode](docs/screenshots/large-file.png)

## Drag & drop

- Drag one or more **files** onto the window: they open in tabs (existing tabs are focused  
  instead of duplicated). Language detection runs on each dropped file.
- Drag a **folder** onto the window: it opens in the explorer sidebar and the sidebar is  
  revealed.
- While dragging over the window a full-window overlay shows what will happen and the  
  name(s) of the hovered items.
- Dropped files use the same streaming loader, so dropping a huge file works just like  
  opening it from the File menu.
- Dragging onto the welcome screen or onto an editor with the find bar focused works too.

## Rendering: GPU and CPU

Both backends run the same `EditorApp::ui(&mut egui::Ui)` code and consume the same  
tessellated triangles; only the final draw differs.

```
src/render/
  software.rs   CPU rasterizer: triangles → RGBA8 framebuffer (top-left fill rule,
                bilinear texture sampling with clamp-to-edge, premultiplied alpha)
  cpu.rs        winit + softbuffer presentation of the software framebuffer
  gpu.rs        winit + wgpu presentation through egui-wgpu's Painter
  mod.rs        shared winit 0.30 event loop, frameless/transparent window creation,
                repaint scheduling, window icon, GPU → CPU automatic fallback
```

- Choose with **Settings → Rendering**, the **View → Renderer** menu, or from the CLI:  
  |  |  |  
  | --- | --- |  
  `rseditor --renderer gpu|cpu` (this edits the saved preference).
- If the GPU backend cannot initialise, the app logs the error, shows a toast and falls  
  back to the CPU backend for that session (the window is re-used with an opaque clear).
- The status bar always shows the active backend; hover it for details (e.g. Vulkan on an  
  Intel Iris Xe, or `software rasterizer · CPU (16 threads)`). The Settings/About windows  
  show the same runtime information.
- The software rasterizer is also used by the headless harness for `--screenshot` and by  
  the integration tests, so the CPU rendering path is exercised on every `cargo test`.

## Build & run

Requirements: Rust **1.85+** (developed with 1.100), a C linker, and on Linux the usual  
X11/Wayland development packages needed by `winit` / `wgpu` / `rfd`:

```bash
# Debian / Ubuntu
sudo apt-get install -y libxkbcommon-dev libwayland-dev libx11-dev libxcb1-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-x11-dev
```

```bash
cargo run --release                                   # open the welcome screen
cargo run --release -- samples/rust_demo.rs           # open files
cargo run --release -- --renderer cpu samples/notes.md
cargo run --release -- --theme Daylight --font-size 16 samples/python_demo.py
```

### Command line

```
rseditor [OPTIONS] [FILES]...

  --renderer <gpu|cpu>     Rendering backend (default from settings: gpu)
  --theme <NAME>           Midnight, Eighties, Solarized Dark, Daylight, Solarized Light
  --font-size <PT>         Editor font size
  --smoke-test             Open a real window, render a few frames, print stats, exit
  --frames <N>             Frame count for --smoke-test / --screenshot / --headless
  --screenshot <FILE>      Render headlessly through the CPU rasterizer and save a PNG
  --headless               Run the UI headlessly without a window
  --width <PX> --height <PX>   Size for headless rendering (default 1440×900)
  -h, --help / -V, --version
```

Examples:

```bash
rseditor --screenshot shot.png --theme Midnight samples/rust_demo.rs
rseditor --renderer cpu --smoke-test --frames 10 samples/rust_demo.rs
rseditor --renderer gpu --smoke-test --frames 12 samples/rust_demo.rs
RSEDITOR_BUTTON_LAYOUT="close,minimize,maximize:" rseditor samples/notes.md
```

On a machine without a usable display, `--screenshot` / `--headless` still work: they  
drive the real application UI through an `egui::Context` and the CPU rasterizer.

### Configuration

Settings are stored as JSON at the platform config directory  
(`%APPDATA%\rseditor\config.json`, `~/Library/Application Support/rseditor/config.json`,  
`~/.config/rseditor/config.json`). Set `RSEDITOR_CONFIG_DIR=/some/dir` to redirect it  
(the test suite uses this to stay isolated). The file stores the theme, font size,  
renderer preference, toggles (word wrap, whitespace, minimap, sidebar, current-line  
highlight, auto-indent, insert-spaces, trim-on-save), tab width, recent files, the last  
window size, `button_layout` (`"auto"` or an explicit spec such as  
`":minimize,maximize,close"` / `"close,minimize,maximize:"`) and `rounded_corners`.  
Missing or unknown fields are tolerated.

Fonts are loaded from the host at startup when available: a UI font (Segoe UI / SF /  
Noto / Ubuntu / DejaVu), a monospace font (Cascadia Mono / Consolas / SF Mono / Menlo /  
JetBrains Mono / DejaVu Sans Mono) and a CJK fallback font (Microsoft YaHei / PingFang /  
Noto Sans CJK / WenQuanYi …). If nothing is found egui's built-in fonts are used.

## CI/CD (GitHub Actions)

Two workflows live in `.github/workflows/`:

**`ci.yml`** — runs on pushes to `main`, every pull request, tags and manual dispatch:

| Job                                                        | Runner        | What it does                                                                                                                                                                                                                                        |
| ---------------------------------------------------------- | ------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `lint`                                                     | ubuntu-latest | installs Linux windowing headers, `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`                                                                                                                                         |
| `test` (`ubuntu-latest`, `windows-latest`, `macos-latest`) | matrix        | `cargo test --all-targets` (unit, interaction, large-file, screenshot and feature suites), `cargo build --release`, a real-window smoke test with the CPU rasterizer (under `xvfb-run` on Linux), and uploads the screenshot PNGs as an artifact |

**`release.yml`** — runs on `v*` tags (and manual dispatch): builds release binaries for  
`x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc` and `aarch64-apple-darwin`,  
packages `rseditor-<version>-<platform>.{tar.gz,zip}` with the README, samples and a  
`.desktop` file (`packaging/linux/rseditor.desktop`), uploads them as workflow artifacts,  
and publishes a GitHub Release with generated notes when the trigger is a tag.

The exact commands used by CI are reproducible locally:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
./target/release/rseditor --renderer cpu --smoke-test --frames 6 samples/rust_demo.rs
```


## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+N` / `Ctrl+O` / `Ctrl+S` / `Ctrl+Shift+S` | New / open / save / save as |
| `Ctrl+W` / `Ctrl+Tab` / `Ctrl+Shift+Tab` | Close tab / next tab / previous tab |
| `Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z` | Undo / redo |
| `Ctrl+X` `Ctrl+C` `Ctrl+V` / `Ctrl+A` | Cut / copy / paste / select all |
| `Ctrl+F` / `Ctrl+H` | Find / find & replace |
| `Ctrl+Shift+F` | Find in Files |
| `Enter` in find field / `F3` / `Shift+F3` | Find next / next / previous |
| `Ctrl+G` | Go to line |
| `Ctrl+D` / `Ctrl+Shift+K` | Duplicate line / delete line |
| `Alt+↑` / `Alt+↓` | Move line or selection up / down |
| `Ctrl+/` | Toggle line comment |
| `Tab` / `Shift+Tab` | Insert spaces (or indent selection) / outdent |
| `Ctrl+Shift+H` | Toggle hex edit mode |
| `Ctrl+F2` / `F2` / `Shift+F2` | Toggle bookmark / next bookmark / previous bookmark |
| `Ctrl+Shift+P` | Command palette |
| `Ctrl+B` | Toggle sidebar |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Zoom in / out / reset |
| `Ctrl+,` | Settings |
| `F1` | Keyboard shortcuts window |
| `Esc` | Close overlay / clear selection |
| `Ctrl+Q` | Quit (asks to save dirty documents) |

In hex mode: `0-9 A-F` edit the byte at the caret (high then low nibble, then advance),
arrow keys move one byte / one row, `Tab` / `Shift+Tab` move a row forward / back,
`Home` / `End` jump to the start / end of the row, `PageUp` / `PageDown` page, and
`Ctrl+S` writes the raw byte buffer.

Mouse: click to place the caret, drag to select, double-click selects a word, triple-click
selects the line including its newline, wheel scrolls (Shift+wheel scrolls horizontally),
scrollbar and minimap can be dragged; dragging the window border resizes the frameless
window.

## Architecture

```
src/
  main.rs            CLI parsing, config overrides, headless/GUI dispatch
  lib.rs
  app/
    mod.rs           EditorApp state, commands, tabs, save/close flows, find logic,
                     bookmarks, hex-mode glue, Find in Files scan + dialog state,
                     palette items, drag & drop handling, setting persistence
    ui.rs            self-drawn title bar + menus, toolbar, tabs, find bar, status bar,
                     window resize grips, sidebar, welcome screen, palette, goto, toasts,
                     dialogs (settings, shortcuts, about, Find in Files), drop overlay
  core/
    document.rs      Rope document, cursor/selection, undo/redo, line ops, sort/case,
                     tabs/spaces, save/reload, lenient byte re-sync
    fileio.rs        streaming decoders/encoders (UTF-8/UTF-16, EOL normalization),
                     in-memory decode/encode helpers
    search.rs        literal/whole-word/case/regex search; chunked rope scanners
    findfiles.rs     Find in Files: folder walk, filters, binary/size guards, results
    window_chrome.rs button-layout parsing (GNOME button-layout, env override),
                     platform defaults, Windows DWM rounded-corner hooks
    syntax.rs        syntect wrapper, language detection, incremental highlight cache
    settings.rs      JSON settings, renderer preference, window chrome options, recents
    theme.rs         five palettes, egui style application, editor colours
    fonts.rs         host font probing (UI / monospace / CJK)
  editor/
    mod.rs           custom editor canvas: virtualised lines, wrapped-row layout cache,
                     selection/caret painting, gutter + bookmark markers, minimap,
                     scrollbar, keyboard and mouse interaction, focus-lock filter
    hex.rs           hex editing view: offset/hex/ASCII panes, nibble editing, navigation
  render/
    software.rs      CPU triangle rasterizer, PNG writer
    cpu.rs           softbuffer backend
    gpu.rs           wgpu backend
    mod.rs           winit ApplicationHandler event loop, frameless/transparent window,
                     repaint scheduling, icon
  headless.rs        headless session, event injection, PNG screenshots
  icons.rs           procedural vector icons, buttons, status dots
tests/
  interaction.rs     keyboard/mouse/drag-drop/undo/find/palette end-to-end tests
  features.rs        sort/case/tabs/encoding, bookmarks, hex mode save roundtrip,
                     Find in Files, title-bar close button per button layout
  large_file.rs      19 MB streaming open/search/edit/save + UTF-16 roundtrip
  screenshots.rs     renders every theme/dialog/feature through the CPU rasterizer
samples/             demo files used by examples and tests
docs/
  screenshots/       curated PNG screenshots
packaging/linux/     .desktop entry for release archives
.github/workflows/   CI (lint + 3-OS tests + smoke + screenshots) and release pipelines
```

Design notes:

- **Never web tech**: the UI is drawn directly by `egui`/`epaint` into triangles, which
  are either rasterized on the CPU by this crate or drawn by `wgpu`.
- **Custom editor widget**: the text canvas is not a generic text box. Visible lines only
  are laid out (virtual scrolling); wrapped lines use a cached height/prefix table that is
  invalidated incrementally from the first edited line; syntax highlight state is cached
  per line and only recomputed from the edited line onwards; find highlights are painted
  from sorted match ranges; the caret geometry and click mapping use the laid-out glyphs
  so tabs, CJK and wrapped rows all behave.
- **Focus correctness**: the canvas is a focusable widget with an
  `EventFilter { tab, horizontal_arrows, vertical_arrows, escape }` lock so `Tab`,
  arrows and `Esc` reach the editor instead of moving egui focus, while text fields in
  the find bar, palette and dialogs keep exclusive keyboard ownership. The hex canvas uses
  the same focus model. Text commands are refused while hex mode is active so edits can
  never apply invisibly to the hidden rope.
- **Undo granularity**: typing and backspaces coalesce into a single undo entry;
  cursor movement, commands and Replace All create explicit boundaries. Replace All is
  one undo step.
- **Repaint scheduling**: the winit loop only redraws on input, animation (caret blink,
  fade-outs) or egui's requested repaint delay.
- **Memory/perf posture**: release builds use `opt-level = 3`, thin LTO with a single
  codegen unit, `panic = "abort"` and symbol stripping; documents are ropes; streaming I/O
  and chunked search avoid full-size duplicates; Find in Files decodes one file at a time
  in a worker thread; hex mode caps its byte buffer at 16 MiB.

## Testing

```bash
cargo test                 # 87 unit + 13 interaction + 6 feature + large-file + 10 screenshot tests
cargo test --test large_file -- --nocapture   # prints large-file timings
cargo test --test screenshots                 # writes PNGs to target/screenshots/
cargo clippy --all-targets -- -D warnings
```

The test suite covers document editing/undo/redo, line operations, sort/case/tab
conversion, encodings and EOLs, streaming decoders at arbitrary byte boundaries, file I/O
roundtrips, chunked search, byte-buffer decoding/encoding, bookmark navigation, hex byte
editing and raw save roundtrips, Find in Files folder scans, GNOME/left/right button
layouts for the title-bar close button, the full UI interaction flows, drag & drop, and
18 MB real-file streaming. The screenshot tests render the actual UI through the CPU
rasterizer; `docs/screenshots/` contains a curated selection.

Real-window smoke tests were run on Windows 11 (development machine) with both backends,
now on the frameless window with DWM rounded corners:

```
smoke-test OK: rendered 8 frames with CPU (software) (software rasterizer · CPU (16 threads) · 1360×860 px)
smoke-test OK: rendered 12 frames with GPU (wgpu) (wgpu · Vulkan · Intel(R) Iris(R) Xe Graphics)
```

The code is platform-neutral (`winit` 0.30 + `egui-winit` + `wgpu` + `softbuffer`) with
`cfg`-selected font paths and window-chrome hooks for Windows, macOS and Linux. `syntect`
is built with its pure-Rust `fancy-regex` backend, so no C regex library is required.
Cross-target compilation is verified from the Windows development machine with
`cargo check --target x86_64-unknown-linux-gnu` and
`cargo check --target aarch64-apple-darwin` (both pass; only the Windows binaries were
executed here). The Linux-only branches (GNOME `gsettings` detection, transparent
Wayland/X11 surfaces) are exercised by the GitHub Actions Linux runner.


## Known limitations / ideas

- IME pre-edit text (composition underline) is not painted yet; committed IME text is
  inserted correctly.
- No column/block selection, no multi-caret, no code folding, no macros/scripts, no print
  preview, no FTP/SFTP, no file compare (see the feature matrix above).
- Hex mode is capped at 16 MiB per document and has no undo stack of its own; leaving hex
  mode with unsaved bytes applies them to the text document (which then needs a save),
  while Ctrl+S in hex mode writes the raw bytes directly and re-syncs the text model.
- Bookmarks track line numbers; edits that insert or delete lines above a bookmark shift
  which line it points at (they are not position-tracking markers).
- Text commands (undo, find, sort, bookmarks, …) are intentionally unavailable while hex
  mode is active.
- Find in Files skips files larger than 16 MB, binary files (NUL byte in the first 8 KiB)
  and VCS/build folders (`.git`, `node_modules`, `target`, `dist`, `build`, …); Replace in
  Files is not implemented.
- Rounded corners on non-Windows platforms require the GPU backend (transparent
  composited surface); the CPU/softbuffer fallback draws square corners there. Windows
  uses DWM rounding for both backends.
- Regex replacement in `replace_one` re-matches the matched slice to expand captures; it
  is exact for ordinary patterns (including groups), while look-behind is not supported
  by the `regex` crate at all.
- Regex scanning of very large files processes overlapping blocks; a single match longer
  than the block overlap (64 KiB) makes the scanner grow its window automatically, so it
  remains correct at the cost of a larger temporary window.
- Selected text replaced by typing merges lines if the selection includes a newline
  (standard editor behaviour).

## License

MIT
