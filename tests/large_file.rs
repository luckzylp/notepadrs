//! Large-file integration tests: streaming open/save, memory-friendly chunked search,
//! editing near the end of a ~18 MB buffer, and UTF-16 round-tripping.

use notepadrs::core::document::{Document, EditKind, Encoding, Eol};
use notepadrs::core::search::{MATCH_LIMIT, SearchEngine, SearchOptions};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::time::Instant;

const TOTAL_LINES: usize = 240_000;

fn work_dir() -> PathBuf {
    let d = std::env::temp_dir().join("notepadrs_large_tests");
    let _ = std::fs::create_dir_all(&d);
    d
}

struct Fixture {
    path: PathBuf,
    needle_lines: Vec<(usize, usize)>, // (line index, char offset of "NEEDLE" within line)
    key_line: usize,
    size: u64,
}

fn build_large_crlf_file(name: &str) -> Fixture {
    let path = work_dir().join(name);
    let file = std::fs::File::create(&path).unwrap();
    let mut w = BufWriter::with_capacity(64 * 1024, file);
    let mut needle_lines = Vec::new();
    let mut key_line = 0usize;
    for i in 0..TOTAL_LINES {
        let body = if i == 3 {
            needle_lines.push((i, 0));
            format!("NEEDLE line {i:07} payload payload payload")
        } else if i == 100_000 {
            needle_lines.push((i, 13));
            format!("line {i:07} NEEDLE payload payload payload")
        } else if i == TOTAL_LINES - 3 {
            needle_lines.push((i, 16));
            format!("line {i:07} -- NEEDLE payload payload")
        } else if i == 150_000 {
            key_line = i;
            "KEY(777)".to_string()
        } else if i == 150_001 {
            format!("row {i:07} after key")
        } else {
            format!("line {i:07} ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789 lorem ipsum dolor sit amet")
        };
        w.write_all(body.as_bytes()).unwrap();
        w.write_all(b"\r\n").unwrap();
    }
    w.flush().unwrap();
    drop(w);
    let size = std::fs::metadata(&path).unwrap().len();
    Fixture {
        path,
        needle_lines,
        key_line,
        size,
    }
}

#[test]
fn large_file_streaming_open_search_edit_save() {
    let fx = build_large_crlf_file("big_crlf.txt");
    assert!(fx.size > 15 * 1024 * 1024, "file is {} bytes", fx.size);

    // ---- open (streaming) ----
    let t0 = Instant::now();
    let mut doc = Document::open(&fx.path).unwrap();
    let open_ms = t0.elapsed().as_millis();
    println!(
        "large open: {} bytes -> {} chars / {} lines in {} ms",
        fx.size,
        doc.len_chars(),
        doc.len_lines(),
        open_ms
    );
    assert_eq!(doc.eol, Eol::Crlf);
    assert_eq!(doc.encoding, Encoding::Utf8);
    assert_eq!(doc.disk_bytes, fx.size);
    assert_eq!(doc.len_lines(), TOTAL_LINES + 1);
    assert!(doc.is_large());
    assert!(doc.size_label().ends_with("MB"), "{}", doc.size_label());
    assert!(
        doc.line_text(0)
            .starts_with("line 0000000 ABCDEFGHIJKLMNOPQRSTUVWXYZ")
    );
    assert!(doc.line_text(100_000).contains("NEEDLE"));
    assert!(doc.line_text(TOTAL_LINES - 1).starts_with("line 0239999"));
    // Newlines were normalized to LF: no CR anywhere.
    assert_eq!(doc.rope.len_lines(), TOTAL_LINES + 1);

    // ---- literal search (chunked, exact) ----
    let t0 = Instant::now();
    let lit_opts = SearchOptions {
        case_sensitive: true,
        ..Default::default()
    };
    let lit = SearchEngine::new("NEEDLE", lit_opts).unwrap();
    let matches = lit.find_all_rope(&doc.rope, MATCH_LIMIT);
    println!(
        "literal search over {} MB took {} ms",
        fx.size / 1024 / 1024,
        t0.elapsed().as_millis()
    );
    assert_eq!(matches.len(), fx.needle_lines.len());
    for (m, &(line, col)) in matches.iter().zip(fx.needle_lines.iter()) {
        let expected_char = doc.line_start(line) + col;
        assert_eq!(m.start, expected_char, "line {line}");
        assert_eq!(m.end, expected_char + 6);
        assert_eq!(doc.rope.slice(m.start..m.end).to_string(), "NEEDLE");
    }
    // Case-insensitive search finds the same occurrences.
    let ci = SearchEngine::new("needle", SearchOptions::default()).unwrap();
    assert_eq!(ci.find_all_rope(&doc.rope, MATCH_LIMIT).len(), 3);

    // ---- regex search + capture expansion (chunked path > 4 MiB) ----
    let regex_opts = SearchOptions {
        regex: true,
        case_sensitive: true,
        whole_word: false,
    };
    let re = SearchEngine::new(r"KEY\((\d+)\)\nrow", regex_opts).unwrap();
    let rms = re.find_all_rope(&doc.rope, MATCH_LIMIT);
    assert_eq!(rms.len(), 1);
    let expected_start = doc.line_start(fx.key_line);
    assert_eq!(rms[0].start, expected_start);
    assert_eq!(rms[0].end, expected_start + "KEY(777)\nrow".chars().count());
    assert_eq!(
        doc.rope.slice(rms[0].start..rms[0].end).to_string(),
        "KEY(777)\nrow"
    );
    let reps = re.replacements_in_rope(&doc.rope, "row:$1", MATCH_LIMIT);
    assert_eq!(reps.len(), 1);
    assert_eq!(reps[0].1, "row:777");
    assert_eq!(re.expand_for_match(&doc.rope, &rms[0], "row:$1"), "row:777");

    // ---- editing at the end of a large document ----
    let last_line = TOTAL_LINES - 1;
    let insert_at = doc.line_start(last_line);
    doc.cursor = insert_at;
    doc.apply_edit(insert_at, insert_at, "EDITED_", EditKind::Other);
    assert!(doc.dirty);
    assert!(doc.line_text(last_line).starts_with("EDITED_line 0239999"));
    assert_eq!(doc.line_col(doc.cursor), (last_line, 7));
    assert!(doc.undo());
    assert!(doc.line_text(last_line).starts_with("line 0239999"));
    assert!(doc.redo());
    assert!(doc.line_text(last_line).starts_with("EDITED_line 0239999"));

    // ---- streaming save ----
    let out_path = work_dir().join("big_crlf_saved.txt");
    let t0 = Instant::now();
    doc.save(Some(&out_path)).unwrap();
    println!("large save took {} ms", t0.elapsed().as_millis());
    assert!(!doc.dirty);
    let new_size = std::fs::metadata(&out_path).unwrap().len();
    assert_eq!(new_size, fx.size + "EDITED_".len() as u64);
    assert_eq!(doc.disk_bytes, new_size);

    // Verify the saved bytes are CRLF everywhere without loading the file into memory.
    verify_crlf_streaming(&out_path, TOTAL_LINES);

    // Reopen and compare against the in-memory text.
    let reopened = Document::open(&out_path).unwrap();
    assert_eq!(reopened.encoding, Encoding::Utf8);
    assert_eq!(reopened.eol, Eol::Crlf);
    assert_eq!(reopened.len_lines(), doc.len_lines());
    assert!(
        reopened
            .line_text(last_line)
            .starts_with("EDITED_line 0239999")
    );
    assert_eq!(reopened.line_text(150_000), "KEY(777)");
    assert_eq!(reopened.line_text(150_001), "row 0150001 after key");
    let t0 = Instant::now();
    assert!(reopened.rope == doc.rope);
    println!("full text compare took {} ms", t0.elapsed().as_millis());

    // ---- replace all (chunked replacements + single undo step) ----
    let reps = lit.replacements_in_rope(&doc.rope, "MARKER", MATCH_LIMIT);
    assert_eq!(reps.len(), 3);
    let edits: Vec<(usize, usize, String)> =
        reps.into_iter().map(|(m, t)| (m.start, m.end, t)).collect();
    doc.apply_multi_edits(&edits);
    assert_eq!(
        lit.find_all_rope(&doc.rope, MATCH_LIMIT).len(),
        0,
        "old needle should be gone"
    );
    let marker = SearchEngine::new("MARKER", lit_opts).unwrap();
    assert_eq!(marker.find_all_rope(&doc.rope, MATCH_LIMIT).len(), 3);
    assert!(doc.rope.to_string().contains("MARKER payload payload"));
    assert!(doc.undo());
    assert_eq!(lit.find_all_rope(&doc.rope, MATCH_LIMIT).len(), 3);
    assert!(doc.redo());
    assert_eq!(marker.find_all_rope(&doc.rope, MATCH_LIMIT).len(), 3);

    // ---- UTF-16 LE streaming roundtrip of the very same (large) buffer ----
    let utf16_path = work_dir().join("big_utf16.txt");
    doc.encoding = Encoding::Utf16LeBom;
    doc.eol = Eol::Crlf;
    let t0 = Instant::now();
    doc.save(Some(&utf16_path)).unwrap();
    println!("utf16 large save took {} ms", t0.elapsed().as_millis());
    let u16meta = std::fs::metadata(&utf16_path).unwrap().len();
    // Every stored char is ASCII (1 byte in UTF-8 -> 2 bytes in UTF-16) and each of the
    // 240000 LF line endings becomes CRLF (+2 bytes per line), plus the 2-byte BOM.
    let expected_u16 = (doc.rope.len_bytes() + TOTAL_LINES) as u64 * 2 + 2;
    assert_eq!(u16meta, expected_u16);
    let reloaded = Document::open(&utf16_path).unwrap();
    assert_eq!(reloaded.encoding, Encoding::Utf16LeBom);
    assert_eq!(reloaded.eol, Eol::Crlf);
    assert_eq!(reloaded.len_lines(), doc.len_lines());
    assert_eq!(reloaded.line_text(last_line), doc.line_text(last_line));
    assert_eq!(
        reloaded.line_text(3),
        "MARKER line 0000003 payload payload payload"
    );
    assert!(reloaded.rope.len_chars() == doc.rope.len_chars());

    let _ = std::fs::remove_file(&fx.path);
    let _ = std::fs::remove_file(&out_path);
    let _ = std::fs::remove_file(&utf16_path);
}

/// Stream through a file and verify every line ends with CRLF and there are no stray CR/LF.
fn verify_crlf_streaming(path: &std::path::Path, expected_lines: usize) {
    let file = std::fs::File::open(path).unwrap();
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = [0u8; 64 * 1024];
    let mut pending_cr = false;
    let mut crlf = 0usize;
    let mut lone_cr = 0usize;
    let mut lone_lf = 0usize;
    loop {
        let n = reader.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if pending_cr {
                pending_cr = false;
                if b == b'\n' {
                    crlf += 1;
                    continue;
                }
                lone_cr += 1;
            }
            if b == b'\r' {
                pending_cr = true;
            } else if b == b'\n' {
                lone_lf += 1;
            }
        }
    }
    if pending_cr {
        lone_cr += 1;
    }
    assert_eq!(
        crlf, expected_lines,
        "expected {expected_lines} CRLF line endings"
    );
    assert_eq!(lone_cr, 0, "found {lone_cr} lone CR bytes");
    assert_eq!(lone_lf, 0, "found {lone_lf} bare LF bytes");
}
