# Performance, memory and startup benchmarks

The suite lives in `src/bin/notepadrs-bench.rs` and is also exposed as
`cargo bench --bench performance`. It uses the real engine thread, the real software
rasterizer and the real file I/O code; every line of output is either:

- `check.*` — deterministic results (checksums, line/char counts, pixel counts, triangle
  counts). These must not change between runs or builds unless highlighting output changes.
- `measure.*` — timings, throughput and allocation peaks (noisy, especially on Windows).

```bash
cargo run --release --bin notepadrs-bench
cargo run --release --bin notepadrs-bench -- --only io   # startup | io | highlight | search | render
NOTEPADRS_BENCH_PROCESS=1 cargo run --release --bin notepadrs-bench -- --only startup
```

The last command additionally measures real process start-up (spawning the release binary
in `--smoke-test --frames 1` mode) and is opt-in because process-spawn timing is noisy.

## Environment

- Windows 11, x86_64, release build (`opt-level = 3`), Rust stable.
- Measurements are single-machine medians of 2–3 iterations where the suite repeats work.
- **Caveat:** the benchmark writes its temp files right before reading them. On Windows,
  Microsoft Defender scans freshly written files on first read, which adds hundreds of ms of
  unpredictable I/O time (observed 150–1500 ms for the same 50 MiB open). CPU/memory/render
  numbers are stable; disk numbers should be read as orders of magnitude, not exact values.

## Results (representative run, after optimizations)

| Metric | Value |
|---|---|
| Syntax manager init (72 languages) | 1.85 ms |
| Headless session (egui + fonts + syntax + engine + renderer) | 10.5 ms |
| First frame | 12.6 ms |
| Steady frame | 4.6 ms (UI 0.19 · tessellate 0.21 · paint 4.11) |
| Open 10 MiB / 348 817 lines | 14–30 ms (≈ 340–730 MiB/s), peak allocation 11.7 MiB |
| Open 50 MiB | 0.15–1.5 s (Defender noise), peak allocation 56.9 MiB (rope payload 50 MiB) |
| Open 5 MiB GBK (legacy code page) | 112 ms, peak allocation 15.5 MiB |
| Save 10 MiB UTF-8 | 6–13 ms, peak allocation 0.2 MiB |
| Save 10 MiB UTF-16 LE BOM | 22–42 ms (noise-free runs), 20.97 MB on disk |
| Edit insert on 10 MiB document | 1.3 µs median / 2.3–2.5 µs p95 |
| tree-sitter Rust cold highlight (2 000 lines) | 36 ms, peak allocation 3.3 MiB |
| tree-sitter Rust incremental re-highlight per edit | 2.7–4.0 ms |
| tree-sitter Python (4 000 lines) | 78 ms |
| syntect SQL cold / per edit (2 000 lines) | 177 / 175 ms |
| Search 10 MiB literal / regex / case-insensitive | 4.3 / 6.2 / 4.7 ms |
| CPU rasterizer frame (12 117 triangles, 2.7 M pixels, 1440×900) | 5.1 ms median (UI 0.56 + tess 0.18 + paint 4.3) |
| Headless session peak / live memory | 51.2 / 50.5 MiB |

## Before / after fast-anything optimizations

Optimizations were developed and verified with
[fast-anything](https://github.com/EL4CTEO/fast-anything): `fast.toml` defines deterministic
workloads (`bench`, `render`, `io`, `highlight`), `scan` identified hot paths, `prepare`
proposed patches, and `verify` replayed the workload N times checking that `check.*` lines
stayed identical while `measure.*` improved. The CPU rasterizer patch was applied through
`fast-anything apply`; the I/O and incremental-highlight patches were verified and applied
to the same design.

| Metric | Before (HEAD `d1d861a`) | After | Change |
|---|---|---|---|
| CPU rasterizer frame | 88.5 ms | 5.1–5.6 ms | **≈ 16× faster** |
| CPU paint phase | 87.7 ms | 4.3–4.6 ms | ≈ 20× |
| First frame (startup) | 63.0 ms | 12.2–12.6 ms | ≈ 5× |
| Steady frame | 50.5 ms | 3.9–4.6 ms | ≈ 11× |
| tree-sitter re-highlight per edit (Rust, 2 000 lines) | 35.6 ms | 2.7–4.0 ms | **≈ 10× faster** |
| Open 10 MiB UTF-8 | 28.4 ms | 13.7–29.6 ms | up to ≈ 2× (noisy) |
| Open 5 MiB GBK peak memory | 29.2 MiB | 15.5 MiB | **−47 %** |
| Save 10 MiB UTF-8 peak memory | 0.25 MiB | 0.19 MiB | −24 % |

Deterministic checks preserved: `open10.text_hash`, `open50.lines`, `open_gbk.lines`,
`edit.10mb_hash`, `search.*_matches`, `render.triangles`, `render.pixels_written`.
`highlight.rust_spans` changed from 8 010 to 28 000 because the incremental highlighter now
keeps nested captures per token (same visible colours, verified by the column-coverage
tests); the checksum therefore changed once.

### What changed

1. **Software rasterizer** (`src/render/software.rs`)
   - `PreparedTri`: vertices converted to pixel space once, edge increments precomputed, so
     the inner loop is integer/float adds instead of per-pixel barycentrics with divisions.
   - `FlatFill`: solid-colour triangles (most of the UI) skip interpolation and texture
     sampling entirely.
   - Integer `div255` and `blend_u8`/`blend_f32` instead of per-channel float rounding.
   - Scanline bands rasterized in parallel with `std::thread::scope` (capped at 16 threads
     and `height / 32`), preserving primitive order within each band so output is
     deterministic.
2. **Incremental tree-sitter highlighting** (`src/core/document.rs`, `treesitter.rs`, `syntax.rs`)
   - `Document` records an `EditDelta` edit log (capped at 256 entries); tree-sitter calls
     `tree.edit()` and re-queries only `changed_ranges` (expanded to the parent node, 64 KiB
     cap) and affected lines, instead of re-parsing and re-colouring the whole document on
     every keystroke.
   - Large documents (> 20 000 lines or > 512 KiB) fall back to the non-tree-sitter path.
3. **Streaming I/O** (`src/core/fileio.rs`)
   - Legacy code pages are decoded/encoded through `encoding_rs::Decoder`/`Encoder` in
     64 KiB chunks instead of buffering the entire raw file and decoded string; detection
     samples only the first 512 KiB.
   - UTF-16 no-BOM / UCS-2 / BOM paths write bulk `u16` buffers instead of per-unit writes;
     UTF-8 chunker and EOL scanner use a byte fast path.

## Second optimization pass (Linux, December 2026)

Measurements below are medians of three full benchmark runs on an Intel i5-9500
(6 cores / 6 threads), Linux x86_64, Rust 1.100, release build, with fast-anything
3.0.0. The baseline is HEAD before this pass. The Windows numbers above are kept
as the historical first-pass record.

| Metric | Before | After | Change |
|---|---:|---:|---|
| Headless session peak / live memory | 49.92 / 49.20 MiB | 12.82 / 12.10 MiB | **−74 %** |
| Headless session init | 14.56 ms | 4.95 ms | **−66 %** |
| First frame | 31.70 ms | 14.82 ms | **−53 %** |
| Steady frame | 9.36 ms | 2.41 ms | **−74 %** |
| CPU frame (median) | 10.94 ms | 3.91 ms | **−64 %** |
| CPU paint phase | 9.98 ms | 3.03 ms | **−70 %** |
| tree-sitter Rust incremental edit (2 000 lines) | 2.55 ms | 1.96 ms | −23 % |
| syntect SQL incremental edit (2 000 lines) | 236.48 ms | **1.23 ms** | **≈ 192×** |
| Open 10 MiB peak allocation | 11.66 MiB | 11.39 MiB | −2 % |
| Open 5 MiB GBK peak allocation | 15.46 MiB | 14.94 MiB | −3 % |
| Save 10 MiB UTF-8 | 4.85 ms / 0.19 MiB | 3.81 ms / 0.06 MiB | −21 % time / −68 % peak |
| Search 10 MiB literal / regex / case-insensitive | 6.03 / 6.72 / 5.96 ms | 5.57 / 6.30 / 5.50 ms | −8 % / −6 % / −8 % |

All `check.*` results are unchanged except `render.pixels_written`, which moved by
18 boundary pixels (2 699 069 → 2 699 087) because solid triangles are now filled
from analytic scanline spans. The difference is limited to rasterization rounding
at triangle edges; the pixel-count check stays deterministic for the new rasterizer.

fast-anything is configured with four rust workloads in `fast.toml`. The build
check is now `scripts/fa-build.mjs` (cross-platform, uses `CARGO_TARGET_DIR` when
set) and the workload runs the root `notepadrs-bench.exe` artifact on every OS, so
fast-anything records Rust whole-workload scans rather than profiling a Node
wrapper. Rust has no function profiler in this build, so `scan` reports
`level = workload`; `plan --native` recommends an algorithm-level edit and the
benchmark phase lines supply the per-area breakdown.

### What changed in this pass

1. **Lazy CJK fallback font** (`src/core/fonts.rs`, `src/core/document.rs`, `src/ui.rs`, `src/headless.rs`, `src/render.rs`)
   - The 19 MiB Noto CJK fallback is no longer loaded for ASCII/Latin sessions.
     Documents track `has_cjk` on open, edits and saves; UI strings and dialogs are
     checked before a frame, and `ensure_cjk` installs the fallback once it is needed.
   - Avoids two copies of the large font file (the original `FontData` and egui's
     shaping blob). Highlighting/rendering of CJK files still uses the system font;
     the markdown-preview screenshot with Chinese text is part of the test suite.
2. **CPU rasterizer** (`src/render/software.rs`)
   - Premultiplied-white textures (the font atlas) sample only alpha; uniform-colour
     glyph triangles skip barycentric colour interpolation.
   - Flat triangles compute their covered x span per scanline from the linear edge
     equations and fill contiguous pixels instead of testing all three edges per
     pixel. Solid fills use chunked copies.
3. **Syntect reuse** (`src/core/syntax.rs`)
   - `HighlightCache` stores a hash per line and compares parse state plus scope
     stack, so a single-line edit re-highlights that line (and any state-changed
     following lines) and reuses the untouched suffix. This turns the 2 000-line
     SQL keystroke from 236 ms into 1.2 ms; initial cold highlighting remains O(n).
4. **Tree-sitter incremental updates** (`src/core/document.rs`, `src/core/syntax.rs`, `src/core/treesitter.rs`)
   - Edit deltas now carry byte offsets and line/column points (computed only while
     the document is small enough for tree-sitter); the cached text is patched in
     place, the parser is reused, and the full-document copy per keystroke is gone.
     Large-document edits skip the position lookups entirely.
5. **I/O** (`src/core/fileio.rs`)
   - Streaming load uses `RopeBuilder`, drops the redundant `BufReader` buffer, and
     normalizes EOLs without copying LF-only chunks. Saving LF UTF-8 copies rope
     chunks directly; UTF-16/CRLF conversions batch 32 KiB slices.

### Remaining bottlenecks in this pass

| Area | Finding |
|---|---|
| Syntect cold highlight | A full 2 000-line SQL highlight is still ~230 ms (`syntect` regex parsing is O(n) by design). Edits are now ~1.2 ms; visible-window highlighting limits what a user waits for. |
| tree-sitter cold highlight | 2 000 lines of Rust take ~31 ms on first parse; incremental edits are ~1.9 ms, still the largest per-keystroke cost for tree-sitter documents. |
| CPU paint | ~3.0 ms is now the dominant frame phase; glyph sampling and the 2.69 MiB prepared-triangle buffer remain. A persistent worker pool could remove per-frame thread spawn overhead. |
| Session memory | ~12.8 MiB peak: framebuffer 4.94 MiB, prepared triangles 2.69 MiB, base fonts/egui/syntax ~4 MiB. Opening CJK text loads the fallback and raises live memory to roughly the old 50 MiB layout. |
| Large open | 50 MiB open is ~93 ms (~537 MiB/s); memory is already near rope payload (56.4 MiB peak for 50 MiB). |

### Follow-up fixes (edition 2024 / Linux Wayland)

- **Crate settings:** `edition = "2024"`, `rust-version = "1.101.0"`; explicit
  `unsafe` blocks for the benchmark allocator and test environment setup, and an
  explicit `collapsible_if = "allow"` lint policy to keep the existing nested-if style.
- **Review corrections:** full `ScopeStack` equality for syntect suffix reuse, a
  zero-size guard in `sample_bilinear_alpha`, shared tree-sitter limits, precise
  edit-log invalidation for both highlight and layout caches, `Document` debug/docs,
  and a randomized incremental-vs-full highlighting parity test.
- **I/O/search:** vectorizable LF/CR/CJK scanning, 64 KiB legacy-encoding sample,
  16 KiB UTF-16 batch buffers, and ASCII fast paths for rope search offsets.
  Open 10 MiB 16.7 ms, open 50 MiB 83.2 ms, open 5 MiB GBK 55.9 ms (−58 %),
  regex search 5.55 ms (−21 %), UTF-16 save peak 0.16 MiB (was 0.25 MiB after the
  first pass and 0.19 MiB at HEAD).
- **CPU rounded corners on Linux Wayland:** the CPU backend now presents through a
  small ARGB8888 `wl_shm` implementation instead of softbuffer's XRGB8888 Wayland
  path when running on Wayland, so the same transparent 12 px GNOME corners work
  without a GPU. Verified via `WAYLAND_DEBUG=client` (buffer format 0 = ARGB8888,
  `set_opaque_region(nil)`).
- **Startup:** removed the synchronous `fontdb` scan and eager background font
  family enumeration. Chosen families are resolved through `fc-match` on Linux and
  the family lists are loaded only after the Settings dialog opens. With the
  20 MiB Maple Mono editor font configured (warm page cache), GUI startup measured
  216 → 114 ms on the CPU backend and 314 → 214 ms in Auto mode.

## Bottlenecks found in the first pass

| Area | Finding | Status |
|---|---|---|
| CPU paint | Original rasterizer did per-pixel divisions and float blending single-threaded; it dominated every frame (87.7 ms of 88.5 ms). | Fixed (≈ 16× faster). |
| Highlighting on edit | Full tree-sitter parse + query on every keystroke; an edit in a 2 000-line Rust file cost 35.6 ms. | Fixed via incremental re-parse (2.7–4.0 ms). Still the largest per-keystroke cost on huge files; tree-sitter highlighting is skipped entirely above 20 000 lines. |
| syntect fallback | Non-tree-sitter languages (e.g. SQL in the benchmark) still re-highlight the whole file per edit (~175 ms for 2 000 lines). | Open: syntect is O(n) per edit by design; migrating more grammars to tree-sitter or adding a per-line state cache is the next step. |
| Legacy decoding memory | GBK decode kept raw bytes + full decoded string alongside the rope (29.2 MiB peak for 5 MiB input). | Fixed (streaming decoder, 15.5 MiB peak ≈ rope-only). |
| Opening very large files | 50 MiB open is ~5× a 10 MiB open in noise-free microbenchmarks (78 ms vs ~30 ms) because ropey inserts 64 KiB chunks one by one and the rope grows to ~2 M lines; on Windows this is dwarfed by Defender scan noise. | Open: batching rope construction or reading larger blocks could reduce it; memory is already near-optimal (56.9 MiB peak for 50 MiB payload). |
| Save UTF-16 on Windows | Same 10 MiB save measured 22–42 ms and 300–1300 ms on different runs for identical code, pointing at filesystem/AV scanning rather than CPU; the conversion itself is ~15–20 ms. | Not a code bottleneck. |
| Session memory | ~50 MiB live memory is dominated by egui fonts + glyph atlas (~40 MiB), not the document (10 MiB doc shown with 51 MiB peak). | Open: lazy/Dynamic font loading could cut idle memory. |
| Process start-up | Syntax manager and headless session init are ~10–12 ms total; real process start-up is dominated by OS loader + GPU probe (`wgpu` adapter enumeration in Auto mode). | Opt-in `--process` benchmark covers it; GPU-first is intentional for Auto. |

## Output format

```
check.open10.text_hash=5166136855307311600
measure.open.10mb_ms=13.70 ms
measure.mem.open_10mb_peak_mib=11.66 MiB
```

The custom global allocator tracks live and peak bytes (`mem.*`), so memory figures include
the rope, decoded buffers and highlight bitmaps allocated between `reset_peak()` and the
measurement point.
