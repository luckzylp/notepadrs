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

## Bottlenecks found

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
