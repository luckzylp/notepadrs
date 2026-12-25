//! Renders real application frames (UI thread + engine thread + CPU rasterizer)
//! headlessly and writes PNG screenshots into `target/screenshots/`.

use egui::{Key, Modifiers};
use notepadrs::app::{Action, Cmd};
use notepadrs::core::search::SearchOptions;
use notepadrs::core::theme::Palette;
use notepadrs::headless::Headless;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::Duration;

fn init_env() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("notepadrs_shot_cfg_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // SAFETY: init runs once in a Once before tests use the config directory.
        unsafe { std::env::set_var("NOTEPADRS_CONFIG_DIR", &dir) };
    });
}

fn new_headless(palette: Palette, w: u32, h: u32) -> Headless {
    init_env();
    Headless::new(palette, w, h)
}

fn run(h: &Headless, cmd: Cmd) {
    h.act(Action::Cmd(cmd));
}

fn set_find(h: &Headless, query: &str, replacement: &str, opts: SearchOptions) {
    h.act(Action::SetFind {
        query: query.to_string(),
        replacement: replacement.to_string(),
        opts,
    });
}

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn samples_dir() -> PathBuf {
    manifest_dir().join("samples")
}

fn out_dir() -> PathBuf {
    let d = manifest_dir().join("target").join("screenshots");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn char_index_of(text: &str, needle: &str) -> usize {
    let byte = text.find(needle).expect("needle not found");
    text[..byte].chars().count()
}

#[test]
fn screenshot_welcome_midnight() {
    let mut h = new_headless(Palette::midnight(), 1440, 900);
    h.frames(4);
    let path = out_dir().join("01_welcome_midnight.png");
    h.save_png(&path).unwrap();
    assert!(path.exists());
    println!("wrote {}", path.display());
}

#[test]
fn screenshot_editor_with_find_sidebar() {
    let mut h = new_headless(Palette::midnight(), 1440, 900);
    h.open_path(&samples_dir().join("rust_demo.rs"));
    run(&h, Cmd::OpenFolder(samples_dir()));
    run(&h, Cmd::Replace);
    set_find(&h, "config", "settings", SearchOptions::default());
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        let text = tab.doc.text();
        let start = char_index_of(&text, "pub struct Config");
        tab.doc.anchor = Some(start + 11);
        tab.doc.cursor = start + 17;
        tab.reveal();
    });
    h.frames(6);
    let path = out_dir().join("02_editor_find_sidebar.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
}

#[test]
fn screenshot_editor_daylight_python() {
    let mut h = new_headless(Palette::daylight(), 1440, 900);
    h.open_path(&samples_dir().join("python_demo.py"));
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        let text = tab.doc.text();
        let start = char_index_of(&text, "def run_tasks");
        let end = char_index_of(&text, "    done: list[str] = []")
            + "    done: list[str] = []".chars().count();
        tab.doc.cursor = end;
        tab.doc.anchor = Some(start);
        tab.reveal();
    });
    h.frames(4);
    let path = out_dir().join("03_editor_daylight_python.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
}

#[test]
fn screenshot_command_palette() {
    let mut h = new_headless(Palette::midnight(), 1440, 900);
    h.open_path(&samples_dir().join("notes.md"));
    h.frames(2);
    h.press_key(Key::P, Modifiers::COMMAND | Modifiers::SHIFT, None);
    h.frames(2);
    if let Some(p) = h.local.palette_ui.as_mut() {
        p.query = "theme".to_string();
    }
    h.frames(10);
    let path = out_dir().join("04_command_palette.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
}

#[test]
fn screenshot_settings_window() {
    let mut h = new_headless(Palette::eighties(), 1440, 900);
    h.open_path(&samples_dir().join("data.json"));
    h.frames(2);
    h.press_key(Key::Comma, Modifiers::COMMAND, None);
    h.frames(12);
    let path = out_dir().join("05_settings_eighties.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
}

#[test]
fn screenshot_word_wrap_whitespace() {
    let mut h = new_headless(Palette::solarized_dark(), 1280, 800);
    let doc_path = out_dir().join("wrap_demo.txt");
    std::fs::write(
        &doc_path,
        "Word wrap demo\n\
         ==============\n\
         This is a deliberately long line of text that should wrap across several rows inside the editor canvas when word wrap is enabled, so that the wrapped-row layout, selection painting and caret placement can all be verified in a single screenshot.\n\
         \n\
         \tIndented line with a tab character and trailing spaces   \n\
         const answer = 42; // a little syntax at the bottom\n",
    )
    .unwrap();
    h.open_path(&doc_path);
    run(&h, Cmd::ToggleWordWrap);
    run(&h, Cmd::ToggleWhitespace);
    run(&h, Cmd::ToggleSidebar);
    h.frames(4);
    let path = out_dir().join("06_wrap_whitespace_solarized.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
    let _ = std::fs::remove_file(&doc_path);
}

#[test]
fn screenshot_confirm_dialog_and_shortcuts() {
    let mut h = new_headless(Palette::midnight(), 1200, 800);
    h.open_path(&samples_dir().join("style.css"));
    h.with_state(|s| {
        if let Some(tab) = s.active_tab_mut() {
            tab.doc
                .insert_at_cursor("/* edited */\n", notepadrs::core::document::EditKind::Other);
        }
    });
    run(&h, Cmd::Quit);
    h.frames(10);
    let path = out_dir().join("07_quit_confirm.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
    assert!(h.state().close_confirm.is_some());
    h.act(Action::CancelClose);
    h.frames(1);
    h.press_key(Key::F1, Modifiers::NONE, None);
    h.frames(10);
    let path2 = out_dir().join("08_shortcuts.png");
    h.save_png(&path2).unwrap();
    println!("wrote {}", path2.display());
}

#[test]
fn headless_writes_non_trivial_pixels() {
    let mut h = new_headless(Palette::midnight(), 640, 400);
    h.frames(3);
    let fb = h.framebuffer();
    let mut distinct = std::collections::HashSet::new();
    for px in fb.as_chunks::<4>().0.iter().step_by(17) {
        distinct.insert([px[0], px[1], px[2]]);
    }
    assert!(
        distinct.len() > 20,
        "expected a rich UI, only {} colours",
        distinct.len()
    );
    assert!(h.renderer.last_triangles > 0);
}

#[test]
fn screenshot_hex_mode_and_find_in_files() {
    // Hex mode on a binary sample (opened directly in hex mode).
    let mut h = new_headless(Palette::midnight(), 1440, 900);
    let bin = out_dir().join("hex_demo.bin");
    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(b"NotepadRS hex view demo\n");
    for i in 0..48u8 {
        bytes.push(i.wrapping_mul(7));
    }
    bytes.extend_from_slice(&[0xFF, 0xFE, 0x00, 0x7F, 0x80, 0x1B, 0x5B, 0x30, 0x6D]);
    std::fs::write(&bin, &bytes).unwrap();
    h.open_path(&bin);
    h.with_state(|s| {
        if let Some(hex) = s.active_tab_mut().unwrap().hex.as_mut() {
            hex.set_cursor(0x22);
            hex.high_nibble = false;
        }
    });
    h.frames(6);
    let shot = out_dir().join("11_hex_mode.png");
    h.save_png(&shot).unwrap();
    println!("wrote {}", shot.display());
    let _ = std::fs::remove_file(&bin);

    // Find in Files dialog with results over the samples folder.
    let mut h = new_headless(Palette::daylight(), 1440, 900);
    h.open_path(&samples_dir().join("rust_demo.rs"));
    h.frames(2);
    h.press_key(Key::F, Modifiers::COMMAND | Modifiers::SHIFT, None);
    h.frames(2);
    h.local.fif.query = "config".into();
    h.local.fif.folder = samples_dir().to_string_lossy().to_string();
    h.act(Action::FindFilesRun {
        query: "config".into(),
        folder: samples_dir().to_string_lossy().to_string(),
        include: String::new(),
        regex: false,
        case_sensitive: false,
        whole_word: false,
    });
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(10));
        h.engine.sync();
        if !h.state().find_files.scanning {
            break;
        }
    }
    assert!(!h.state().find_files.results.is_empty());
    h.local.fif.focus_query = false;
    h.frames(8);
    let shot2 = out_dir().join("12_find_in_files.png");
    h.save_png(&shot2).unwrap();
    println!("wrote {}", shot2.display());
}

#[test]
fn screenshot_bookmarks_and_titlebar_daylight() {
    let mut h = new_headless(Palette::daylight(), 1440, 900);
    h.open_path(&samples_dir().join("python_demo.py"));
    h.frames(2);
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        tab.bookmarks = vec![8, 20, 28];
        let p = tab.doc.line_start(20);
        tab.doc.move_cursor_to(p, false);
        tab.reveal();
    });
    h.frames(4);
    let shot = out_dir().join("13_bookmarks_daylight.png");
    h.save_png(&shot).unwrap();
    println!("wrote {}", shot.display());
}

#[test]
fn screenshot_print_preview_and_folds() {
    let mut h = new_headless(Palette::midnight(), 1440, 900);
    h.open_path(&samples_dir().join("python_demo.py"));
    h.frames(2);
    // Fold two blocks and show the gutter markers in the print preview shot.
    h.act(Action::Ops(vec![
        notepadrs::core::ops::EditorOp::ToggleFold { line: 10 },
        notepadrs::core::ops::EditorOp::ToggleFold { line: 19 },
    ]));
    // Build and display the print preview.
    run(&h, Cmd::PrintPreview);
    h.frames(6);
    let shot = out_dir().join("14_print_preview.png");
    h.save_png(&shot).unwrap();
    println!("wrote {}", shot.display());
    // Close the preview and capture the folded editor with gutter triangles.
    run(&h, Cmd::ClosePrintPreview);
    h.frames(4);
    let shot2 = out_dir().join("15_code_folding.png");
    h.save_png(&shot2).unwrap();
    println!("wrote {}", shot2.display());
}

#[allow(dead_code)]
fn _unused(_: &Path) {}

#[test]
fn screenshot_markdown_preview() {
    let mut h = new_headless(Palette::daylight(), 1440, 900);
    h.open_path(&samples_dir().join("notes.md"));
    h.frames(2);
    h.press_key(Key::V, Modifiers::COMMAND | Modifiers::SHIFT, None);
    h.frames(10);
    let path = out_dir().join("16_markdown_preview.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
}

#[test]
fn screenshot_search_results_window() {
    let mut h = new_headless(Palette::midnight(), 1440, 900);
    h.open_path(&samples_dir().join("rust_demo.rs"));
    h.frames(2);
    set_find(&h, "fn ", "", SearchOptions::default());
    h.frames(2);
    h.local.find_results_open = true;
    h.frames(10);
    let path = out_dir().join("17_search_results.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
}

#[test]
fn screenshot_traffic_light_window_buttons() {
    use notepadrs::core::window_chrome::{ButtonLayout, WindowButtonStyle};
    for (palette, name) in [
        (Palette::midnight(), "18_traffic_lights_midnight.png"),
        (Palette::daylight(), "19_traffic_lights_daylight.png"),
    ] {
        let mut h = new_headless(palette, 1100, 600);
        h.local.button_style = WindowButtonStyle::TrafficLights;
        h.local.chrome = ButtonLayout::parse("close,minimize,maximize:");
        let key = h.state().settings.button_layout.clone();
        h.local.chrome_key = key;
        h.open_path(&samples_dir().join("notes.md"));
        h.frames(10);
        let path = out_dir().join(name);
        h.save_png(&path).unwrap();
        println!("wrote {}", path.display());
    }
}

#[test]
fn screenshot_large_file_mode() {
    use std::fmt::Write as _;
    let mut h = new_headless(Palette::midnight(), 1440, 900);
    let doc_path = out_dir().join("large_demo.txt");
    let mut text = String::with_capacity(2_300_000);
    for i in 0..36_000 {
        let _ = writeln!(
            text,
            "line {i:05} — the quick brown fox jumps over the lazy dog {}",
            i % 1009
        );
    }
    std::fs::write(&doc_path, text).unwrap();
    h.open_path(&doc_path);
    assert!(h.state().active_tab().unwrap().doc.is_large());
    h.frames(6);
    let path = out_dir().join("10_large_file.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
    let _ = std::fs::remove_file(&doc_path);
}

#[test]
fn screenshot_column_block_and_style_tokens() {
    let mut h = new_headless(Palette::midnight(), 1200, 800);
    let doc_path = out_dir().join("block_style_demo.txt");
    std::fs::write(
        &doc_path,
        "name    role      team\n\
         alice   engineer  core\n\
         bob     designer  web\n\
         carol   manager   ops\n\
         dave    engineer  core\n",
    )
    .unwrap();
    h.open_path(&doc_path);
    h.frames(2);
    // Commit a column selection over the "role" column (lines 0..4, cols 8..16).
    h.act(Action::Ops(vec![
        notepadrs::core::ops::EditorOp::Click {
            pos: 8,
            line: 0,
            col: 8,
            extend: false,
            count: 1,
            add_caret: false,
            block: true,
        },
        notepadrs::core::ops::EditorOp::DragTo {
            pos: 64,
            line: 4,
            col: 16,
        },
        notepadrs::core::ops::EditorOp::CommitBlock,
    ]));
    h.frames(4);
    let path = out_dir().join("09_column_block_selection.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());

    // Style the selection with the "Red" token; the markers stay visible.
    run(
        &h,
        Cmd::StyleSelection {
            open: "<red>".into(),
            close: "</red>".into(),
        },
    );
    h.frames(4);
    let path = out_dir().join("10_style_token_markers.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
    let _ = std::fs::remove_file(&doc_path);
}

#[test]
fn screenshot_multiline_drag_selection_continuous() {
    let mut h = new_headless(Palette::midnight(), 1200, 800);
    let doc_path = out_dir().join("multiline_sel_demo.txt");
    std::fs::write(
        &doc_path,
        "first line of the document\nsecond line here\nthird line longer than the rest\nfourth line\nfifth\n",
    )
    .unwrap();
    h.open_path(&doc_path);
    h.frames(2);
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        let text = tab.doc.text();
        let start = char_index_of(&text, "line of the document");
        let end = char_index_of(&text, "third line longer") + "third line longer".chars().count();
        tab.doc.anchor = Some(start);
        tab.doc.cursor = end;
        tab.reveal();
    });
    h.frames(4);
    let path = out_dir().join("11_multiline_drag_selection.png");
    h.save_png(&path).unwrap();
    println!("wrote {}", path.display());
    let _ = std::fs::remove_file(&doc_path);
}
