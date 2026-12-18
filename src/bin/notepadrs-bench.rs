// Performance, memory and startup benchmark suite for NotepadRS.
//
// Run with:
// ```sh
// cargo bench --bench performance
// ```
//
// Output is line oriented so it can be consumed by tools such as fast-anything:
// * `check.*` lines are deterministic workload checksums that must stay identical.
// * `measure.*` lines are timings / throughput / memory numbers (noisy by nature).

use notepadrs::core::document::{Document, EditKind, Encoding, Eol};
use notepadrs::core::search::{MATCH_LIMIT, SearchEngine, SearchOptions};
use notepadrs::core::syntax::{HighlightCache, SyntaxManager};
use notepadrs::core::theme::Palette;
use notepadrs::headless::Headless;
use std::alloc::{GlobalAlloc, Layout, System};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

// ---------------------------------------------------------------------------
// Heap tracking allocator (peak / live bytes for the whole process)
// ---------------------------------------------------------------------------

struct TrackingAlloc;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static ALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);

fn record_alloc(size: usize) {
    let live = LIVE.fetch_add(size, Ordering::Relaxed) + size;
    ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
    let mut peak = PEAK.load(Ordering::Relaxed);
    while live > peak {
        match PEAK.compare_exchange_weak(peak, live, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(p) => peak = p,
        }
    }
}

fn record_free(size: usize) {
    LIVE.fetch_sub(size.min(LIVE.load(Ordering::Relaxed)), Ordering::Relaxed);
}

unsafe impl GlobalAlloc for TrackingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the GlobalAlloc caller guarantees a valid layout.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            record_alloc(layout.size());
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller passes an allocation produced with the same layout.
        unsafe { System.dealloc(ptr, layout) };
        record_free(layout.size());
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the GlobalAlloc caller guarantees a valid layout.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            record_alloc(layout.size());
        }
        p
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller guarantees ptr/layout are valid and new_size is valid.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            let old = layout.size();
            if new_size >= old {
                record_alloc(new_size - old);
            } else {
                record_free(old - new_size);
            }
        }
        p
    }
}

#[global_allocator]
static GLOBAL: TrackingAlloc = TrackingAlloc;

fn live_bytes() -> usize {
    LIVE.load(Ordering::Relaxed)
}
fn peak_bytes() -> usize {
    PEAK.load(Ordering::Relaxed)
}
fn reset_peak() {
    PEAK.store(live_bytes(), Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// Output helpers
// ---------------------------------------------------------------------------

fn mib(bytes: usize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn measure(name: &str, value: f64, unit: &str) {
    println!("measure.{name}={value:.2} {unit}");
}

fn check(name: &str, value: impl std::fmt::Display) {
    println!("check.{name}={value}");
}

fn median_ms(mut times: Vec<f64>) -> f64 {
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    times[times.len() / 2]
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let t = Instant::now();
    let r = f();
    (r, t.elapsed().as_secs_f64() * 1000.0)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn work_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("notepadrs_bench");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

// ---------------------------------------------------------------------------
// Synthetic content
// ---------------------------------------------------------------------------

/// Rust-like source text of roughly `target_bytes` bytes.
fn rust_like(target_bytes: usize) -> String {
    let mut s = String::with_capacity(target_bytes + 512);
    let mut i = 0usize;
    while s.len() < target_bytes {
        s.push_str(&format!(
            "pub fn compute_{i:06}(input: &[u32]) -> u64 {{\n    let mut total: u64 = {i};\n    for (idx, value) in input.iter().enumerate() {{\n        total = total.wrapping_add((*value as u64) * ((idx % 97) as u64 + 1)); // line {i}\n    }}\n    total\n}}\n\n"
        ));
        i += 1;
    }
    s
}

/// `lines` lines of valid Rust (about 55 bytes each).
fn rust_lines(lines: usize) -> String {
    let mut s = String::with_capacity(lines * 64);
    for i in 0..lines {
        s.push_str(&format!(
            "pub fn f_{i:05}(x: u64) -> u64 {{ x.wrapping_add({i}) }}\n"
        ));
    }
    s
}

fn sql_lines(lines: usize) -> String {
    let mut s = String::with_capacity(lines * 48);
    for i in 0..lines {
        s.push_str(&format!(
            "SELECT col_{i:05}, name_{i} FROM table_{} WHERE id = {i};\n",
            i % 17
        ));
    }
    s
}

// ---------------------------------------------------------------------------
// Benchmarks
// ---------------------------------------------------------------------------

fn bench_startup() {
    // 1. Syntax manager (syntect packs + tree-sitter language list).
    let mut times = Vec::new();
    let mut lang_count = 0usize;
    for _ in 0..3 {
        let (mgr, ms) = timed(SyntaxManager::new);
        lang_count = mgr.languages().len();
        times.push(ms);
    }
    measure("startup.syntax_manager_ms", median_ms(times), "ms");
    check("startup.language_count", lang_count);
    let base = live_bytes();
    reset_peak();
    let (probe_mgr, _) = timed(SyntaxManager::new);
    measure(
        "mem.syntax_manager_live_mib",
        mib(live_bytes().saturating_sub(base)),
        "MiB",
    );
    drop(probe_mgr);

    // 2. Full headless session: egui context + fonts + syntax + engine thread + renderer.
    let mut session_times = Vec::new();
    let mut first_frame = Vec::new();
    let mut steady = Vec::new();
    let mut ui = Vec::new();
    let mut tess = Vec::new();
    let mut paint = Vec::new();
    for _ in 0..3 {
        let (mut h, ms) = timed(|| Headless::new(Palette::midnight(), 1440, 900));
        session_times.push(ms);
        let (_, first) = timed(|| h.frame(Vec::new()));
        first_frame.push(first);
        let mut fs = Vec::new();
        for _ in 0..12 {
            let (_, f) = timed(|| h.frame(Vec::new()));
            fs.push(f);
            ui.push(h.last_ui_ms);
            tess.push(h.last_tess_ms);
            paint.push(h.last_paint_ms);
        }
        steady.push(median_ms(fs));
        drop(h);
    }
    measure(
        "startup.headless_session_ms",
        median_ms(session_times),
        "ms",
    );
    measure("startup.first_frame_ms", median_ms(first_frame), "ms");
    measure("startup.steady_frame_ms", median_ms(steady), "ms");
    measure("startup.frame_ui_ms", median_ms(ui), "ms");
    measure("startup.frame_tess_ms", median_ms(tess), "ms");
    measure("startup.frame_paint_ms", median_ms(paint), "ms");

    // 3. Real process startup (release binary). Disabled by default because spawning GUI
    // processes adds seconds of variance to every run; pass `--process` (or set
    // NOTEPADRS_BENCH_PROCESS=1) to include it.
    let with_process = std::env::args().any(|a| a == "--process")
        || std::env::var_os("NOTEPADRS_BENCH_PROCESS").is_some();
    if !with_process {
        return;
    }
    let bin = std::env::var_os("NOTEPADRS_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let exe = if cfg!(windows) {
                "notepadrs.exe"
            } else {
                "notepadrs"
            };
            PathBuf::from("target").join("release").join(exe)
        });
    if !bin.exists() {
        measure(
            "startup.process_headless_ms",
            -1.0,
            "ms (release binary not built)",
        );
        return;
    }
    let mut proc_times = Vec::new();
    for _ in 0..3 {
        let (ok, ms) = timed(|| {
            std::process::Command::new(&bin)
                .args(["--headless", "--frames", "1"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        });
        if ok {
            proc_times.push(ms);
        }
    }
    if !proc_times.is_empty() {
        measure("startup.process_headless_ms", median_ms(proc_times), "ms");
    }
    // Real window smoke (GUI subsystem): CPU and automatic (GPU-preferred) renderer.
    for (key, renderer) in [
        ("process_gui_cpu_ms", "cpu"),
        ("process_gui_auto_ms", "auto"),
    ] {
        let mut ts = Vec::new();
        for _ in 0..2 {
            let (ok, ms) = timed(|| {
                std::process::Command::new(&bin)
                    .args([
                        "--smoke-test",
                        "--renderer",
                        renderer,
                        "--frames",
                        "3",
                        "--width",
                        "1100",
                        "--height",
                        "700",
                    ])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            });
            if ok {
                ts.push(ms);
            }
        }
        if !ts.is_empty() {
            measure(&format!("startup.{key}"), median_ms(ts), "ms");
        }
    }
}

fn bench_open_save(dir: &Path) {
    // ---- 10 MiB source-like file ----
    let text10 = rust_like(10 * 1024 * 1024);
    let path10 = dir.join("bench_10mb.rs");
    std::fs::write(&path10, &text10).unwrap();
    check("open10.bytes", text10.len());

    let mut open_times = Vec::new();
    let mut peak_open = 0usize;
    let mut doc_opt: Option<Document> = None;
    for _ in 0..3 {
        let base = live_bytes();
        reset_peak();
        let (doc, ms) = timed(|| Document::open(&path10).unwrap());
        peak_open = peak_bytes().saturating_sub(base).max(peak_open);
        open_times.push(ms);
        doc_opt = Some(doc);
    }
    let mut doc = doc_opt.unwrap();
    let open10_median = median_ms(open_times);
    measure("open.10mb_ms", open10_median, "ms");
    measure("open.10mb_mibs", 10.0 / (open10_median / 1000.0), "MiB/s");
    measure("mem.open_10mb_peak_mib", mib(peak_open), "MiB");
    check("open10.chars", doc.len_chars());
    check("open10.lines", doc.len_lines());
    check("open10.text_hash", fnv1a(doc.rope.to_string().as_bytes()));

    // ---- Save: UTF-8 and UTF-16 LE BOM ----
    let out8 = dir.join("bench_out_utf8.rs");
    let base = live_bytes();
    reset_peak();
    let mut save8 = Vec::new();
    for _ in 0..3 {
        let (r, ms) = timed(|| doc.save(Some(&out8)));
        r.unwrap();
        save8.push(ms);
    }
    measure("save.utf8_10mb_ms", median_ms(save8), "ms");
    measure(
        "mem.save_utf8_10mb_peak_mib",
        mib(peak_bytes().saturating_sub(base)),
        "MiB",
    );

    let out16 = dir.join("bench_out_utf16.rs");
    doc.encoding = Encoding::Utf16LeBom;
    doc.eol = Eol::Lf;
    let base = live_bytes();
    reset_peak();
    let mut save16 = Vec::new();
    for _ in 0..2 {
        let (r, ms) = timed(|| doc.save(Some(&out16)));
        r.unwrap();
        save16.push(ms);
    }
    measure("save.utf16le_bom_10mb_ms", median_ms(save16), "ms");
    measure(
        "mem.save_utf16_10mb_peak_mib",
        mib(peak_bytes().saturating_sub(base)),
        "MiB",
    );
    check("save.utf16_bytes", std::fs::metadata(&out16).unwrap().len());
    doc.encoding = Encoding::Utf8;

    // ---- 50 MiB file open + memory ----
    let text50 = rust_like(50 * 1024 * 1024);
    let path50 = dir.join("bench_50mb.rs");
    std::fs::write(&path50, &text50).unwrap();
    check("open50.bytes", text50.len());
    let base = live_bytes();
    reset_peak();
    let (doc50, open50_ms) = timed(|| Document::open(&path50).unwrap());
    let peak50 = peak_bytes().saturating_sub(base);
    measure("open.50mb_ms", open50_ms, "ms");
    measure("open.50mb_mibs", 50.0 / (open50_ms / 1000.0), "MiB/s");
    measure("mem.open_50mb_peak_mib", mib(peak50), "MiB");
    measure(
        "mem.doc_50mb_mib",
        mib(doc50.rope.len_bytes()),
        "MiB (rope payload)",
    );
    check("open50.lines", doc50.len_lines());
    drop(doc50);

    // ---- Legacy code page (GBK) decode ----
    let unit = "中文测试表格数据，包含标点符号和数字 123456。\n";
    let repeats = (5 * 1024 * 1024) / unit.len();
    let gbk_text = unit.repeat(repeats);
    let (gbk_bytes, _, _) = encoding_rs::GBK.encode(&gbk_text);
    let gbk_path = dir.join("bench_gbk.txt");
    std::fs::write(&gbk_path, &gbk_bytes).unwrap();
    let base = live_bytes();
    reset_peak();
    let (gbk_doc, gbk_ms) = timed(|| Document::open(&gbk_path).unwrap());
    let gbk_peak = peak_bytes().saturating_sub(base);
    measure("open.5mb_gbk_ms", gbk_ms, "ms");
    measure("mem.open_5mb_gbk_peak_mib", mib(gbk_peak), "MiB");
    check("open_gbk.encoding_is_legacy", gbk_doc.encoding.is_legacy());
    check("open_gbk.lines", gbk_doc.len_lines());
    drop(gbk_doc);

    // ---- Editing latency on the 10 MiB document ----
    let len_chars = doc.len_chars();
    let mut state: u64 = 0x9e3779b97f4a7c15;
    let mut edit_ns = Vec::with_capacity(500);
    for _ in 0..500 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let pos = (state >> 16) as usize % len_chars;
        let t = Instant::now();
        doc.apply_edit(pos, pos, "x", EditKind::Other);
        edit_ns.push(t.elapsed().as_nanos() as f64);
    }
    edit_ns.sort_by(|a, b| a.partial_cmp(b).unwrap());
    measure(
        "edit.10mb_insert_us",
        edit_ns[edit_ns.len() / 2] / 1000.0,
        "us (median)",
    );
    measure(
        "edit.10mb_insert_p95_us",
        edit_ns[edit_ns.len() * 95 / 100] / 1000.0,
        "us",
    );
    check("edit.10mb_chars_after", doc.len_chars());
    check("edit.10mb_hash", fnv1a(doc.rope.to_string().as_bytes()));

    let _ = std::fs::remove_file(&path10);
    let _ = std::fs::remove_file(&out8);
    let _ = std::fs::remove_file(&out16);
    let _ = std::fs::remove_file(&path50);
    let _ = std::fs::remove_file(&gbk_path);
}

fn bench_highlight() {
    let mgr = SyntaxManager::new();
    let theme = "base16-ocean.dark";

    // ---- Tree-sitter: Rust, 2000 lines ----
    let rust_src = rust_lines(2000);
    let mut cold = Vec::new();
    let mut peak = 0usize;
    let mut span_count = 0usize;
    let mut color_hash: u64 = 0;
    for _ in 0..5 {
        let doc = Document::from_text("bench.rs", &rust_src);
        let mut cache = HighlightCache::new();
        let base = live_bytes();
        reset_peak();
        let (_, ms) = timed(|| {
            mgr.ensure_highlighted(&doc, &mut cache, "Rust", theme, usize::MAX, true);
        });
        peak = peak_bytes().saturating_sub(base).max(peak);
        cold.push(ms);
        span_count = 0;
        color_hash = 0;
        for line in 0..doc.len_lines() {
            for sp in cache.spans(line).unwrap_or(&[]) {
                span_count += 1;
                color_hash = color_hash
                    .wrapping_mul(31)
                    .wrapping_add(sp.color.to_array().iter().map(|&b| b as u64).sum::<u64>())
                    .wrapping_add((sp.end - sp.start) as u64);
            }
        }
    }
    measure(
        "highlight.ts_rust_cold_ms",
        median_ms(cold),
        "ms (2000 lines)",
    );
    measure("mem.highlight_ts_rust_peak_mib", mib(peak), "MiB");
    check("highlight.rust_spans", span_count);
    check("highlight.rust_color_hash", color_hash);

    // Edit rebuild latency (full tree-sitter reparse + query per keystroke).
    let mut doc = Document::from_text("bench.rs", &rust_src);
    let mut cache = HighlightCache::new();
    mgr.ensure_highlighted(&doc, &mut cache, "Rust", theme, usize::MAX, true);
    let mut edits = Vec::new();
    let mut pos = 1000usize;
    for i in 0..15 {
        pos = pos + 211 + i;
        doc.apply_edit(pos, pos, " ", EditKind::Other);
        let (_, ms) = timed(|| {
            mgr.ensure_highlighted(&doc, &mut cache, "Rust", theme, usize::MAX, true);
        });
        edits.push(ms);
    }
    measure(
        "highlight.ts_rust_edit_ms",
        median_ms(edits),
        "ms (per edit)",
    );

    // ---- Larger TS file (Python 4000 lines) to see scaling ----
    let py_src: String = (0..4000)
        .map(|i| format!("def f_{i}(x):\n    return x + {i}  # comment\n"))
        .collect::<Vec<_>>()
        .join("\n");
    let py_doc = Document::from_text("bench.py", &py_src);
    let mut py_cache = HighlightCache::new();
    let (_, py_ms) = timed(|| {
        mgr.ensure_highlighted(&py_doc, &mut py_cache, "Python", theme, usize::MAX, true);
    });
    measure("highlight.ts_python_4k_lines_ms", py_ms, "ms");

    // ---- Syntect incremental path: SQL 2000 lines ----
    let sql_src = sql_lines(2000);
    let sql_doc = Document::from_text("bench.sql", &sql_src);
    let mut sql_cache = HighlightCache::new();
    let mut sql_cold = Vec::new();
    for _ in 0..3 {
        let mut c = HighlightCache::new();
        let (_, ms) = timed(|| {
            mgr.ensure_highlighted(&sql_doc, &mut c, "SQL", theme, usize::MAX, true);
        });
        sql_cold.push(ms);
        sql_cache = c;
    }
    measure(
        "highlight.syntect_sql_cold_ms",
        median_ms(sql_cold),
        "ms (2000 lines)",
    );
    let mut sql_doc2 = sql_doc.clone();
    let mut sql_edits = Vec::new();
    for i in 0..10 {
        let line = 500 + i * 50;
        let pos = sql_doc2.rope.line_to_char(line);
        sql_doc2.apply_edit(pos, pos, "x", EditKind::Other);
        let (_, ms) = timed(|| {
            mgr.ensure_highlighted(&sql_doc2, &mut sql_cache, "SQL", theme, 2000, true);
        });
        sql_edits.push(ms);
    }
    measure(
        "highlight.syntect_sql_edit_ms",
        median_ms(sql_edits),
        "ms (per edit)",
    );
}

fn bench_search(dir: &Path) {
    let text = rust_like(10 * 1024 * 1024);
    let path = dir.join("bench_search.rs");
    std::fs::write(&path, &text).unwrap();
    let doc = Document::open(&path).unwrap();

    let literal = SearchEngine::new("compute_012345", SearchOptions::default()).unwrap();
    let mut lit_times = Vec::new();
    let mut lit_matches = 0usize;
    for _ in 0..3 {
        let (m, ms) = timed(|| literal.find_all_rope(&doc.rope, MATCH_LIMIT));
        lit_matches = m.len();
        lit_times.push(ms);
    }
    measure("search.10mb_literal_ms", median_ms(lit_times), "ms");
    check("search.literal_matches", lit_matches);

    let opts = SearchOptions {
        case_sensitive: true,
        whole_word: false,
        regex: true,
    };
    let regex = SearchEngine::new(r"wrapping_add\(\(\*value", opts).unwrap();
    let mut re_times = Vec::new();
    let mut re_matches = 0usize;
    for _ in 0..3 {
        let (m, ms) = timed(|| regex.find_all_rope(&doc.rope, MATCH_LIMIT));
        re_matches = m.len();
        re_times.push(ms);
    }
    measure("search.10mb_regex_ms", median_ms(re_times), "ms");
    check("search.regex_matches", re_matches);

    let insensitive = SearchEngine::new(
        "compute_012345",
        SearchOptions {
            case_sensitive: false,
            whole_word: false,
            regex: false,
        },
    )
    .unwrap();
    let (m, ms) = timed(|| insensitive.find_all_rope(&doc.rope, MATCH_LIMIT));
    measure("search.10mb_case_insensitive_ms", ms, "ms");
    check("search.ci_matches", m.len());

    let _ = std::fs::remove_file(&path);
}

fn bench_render() {
    let rust_src = rust_lines(2000);
    let base = live_bytes();
    reset_peak();
    let (mut h, session_ms) = timed(|| Headless::new(Palette::midnight(), 1440, 900));
    measure("render.session_ms", session_ms, "ms");
    measure(
        "mem.render.setup_live_mib",
        mib(live_bytes().saturating_sub(base)),
        "MiB",
    );
    h.add_text_document("bench.rs", &rust_src, Some("Rust"));
    measure(
        "mem.render.doc_live_mib",
        mib(live_bytes().saturating_sub(base)),
        "MiB",
    );
    // Warm up (font atlas, layout caches, tree-sitter highlight).
    h.frames(8);
    measure(
        "mem.render.warmed_live_mib",
        mib(live_bytes().saturating_sub(base)),
        "MiB",
    );
    let mut totals = Vec::new();
    let mut ui = Vec::new();
    let mut tess = Vec::new();
    let mut paint = Vec::new();
    for _ in 0..30 {
        let (_, ms) = timed(|| h.frame(Vec::new()));
        totals.push(ms);
        ui.push(h.last_ui_ms);
        tess.push(h.last_tess_ms);
        paint.push(h.last_paint_ms);
    }
    measure(
        "render.cpu_frame_ms",
        median_ms(totals.clone()),
        "ms (median)",
    );
    measure(
        "render.cpu_frame_mean_ms",
        totals.iter().sum::<f64>() / totals.len() as f64,
        "ms (mean)",
    );
    measure("render.frame_ui_ms", median_ms(ui), "ms");
    measure("render.frame_tess_ms", median_ms(tess), "ms");
    measure("render.frame_paint_ms", median_ms(paint), "ms");
    check("render.triangles", h.renderer.last_triangles);
    check("render.pixels_written", h.renderer.last_pixels_written);
    measure(
        "mem.headless_session_peak_mib",
        mib(peak_bytes().saturating_sub(base)),
        "MiB",
    );
    measure(
        "mem.headless_session_live_mib",
        mib(live_bytes().saturating_sub(base)),
        "MiB",
    );
    measure(
        "mem.render.framebuffer_mib",
        mib(h.renderer.framebuffer().len()),
        "MiB",
    );
    measure(
        "mem.render.textures_mib",
        mib(h.renderer.texture_bytes()),
        "MiB",
    );
    measure(
        "mem.render.prepared_mib",
        mib(h.renderer.prepared_bytes()),
        "MiB",
    );
    drop(h);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // `--only <startup|io|highlight|search|render>` runs a single section (used by
    // fast-anything workloads so each trial measures one focused, low-noise workload).
    let only = args
        .iter()
        .position(|a| a == "--only")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let want = |name: &str| only.as_deref().is_none_or(|o| o == name);

    let dir = work_dir();
    println!("# NotepadRS benchmark suite");
    println!("# checksums are deterministic; timings vary between runs");

    if want("startup") {
        bench_startup();
    }
    if want("io") {
        bench_open_save(&dir);
    }
    if want("highlight") {
        bench_highlight();
    }
    if want("search") {
        bench_search(&dir);
    }
    if want("render") {
        bench_render();
    }

    // Leave the temporary work directory tidy (only files created by this benchmark).
    let _ = std::fs::remove_dir(&dir);
}
