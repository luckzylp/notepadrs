//! End-to-end tests for the core editor features added on top of RS Editor:
//! text tools (sort / case / tabs / encoding), bookmarks, hex mode, Find in Files and
//! the self-drawn title bar window controls.

use egui::{Key, Modifiers};
use rseditor::app::Cmd;
use rseditor::core::document::{CaseMode, Encoding};
use rseditor::core::theme::Palette;
use rseditor::core::window_chrome::ButtonLayout;
use rseditor::headless::Headless;
use std::path::PathBuf;
use std::sync::Once;
use std::time::{SystemTime, UNIX_EPOCH};

fn init_env() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("rseditor_cfg_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::env::set_var("RSEDITOR_CONFIG_DIR", &dir);
    });
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rseditor_test_{tag}_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn app_with(name: &str, text: &str) -> Headless {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 820);
    h.frames(2);
    h.app.add_text_document(name, text, None);
    h.frames(2);
    h
}

fn text_of(h: &Headless) -> String {
    h.app.active_tab().unwrap().doc.text()
}

#[test]
fn sort_and_case_commands() {
    let mut h = app_with("sort.txt", "pear\napple\nbanana\n");
    let ctx = h.ctx.clone();
    h.app.execute(
        Cmd::SortLines {
            ascending: true,
            ignore_case: false,
            unique: false,
        },
        &ctx,
    );
    assert_eq!(text_of(&h), "apple\nbanana\npear\n");
    h.frames(1);
    // Select everything, then uppercase it.
    h.press_key(Key::A, Modifiers::COMMAND, None);
    h.frames(1);
    h.app.execute(Cmd::ChangeCase(CaseMode::Upper), &ctx);
    assert_eq!(text_of(&h), "APPLE\nBANANA\nPEAR\n");
    // Undo restores the sorted-but-lowercase text in one step.
    h.app.execute(Cmd::Undo, &ctx);
    assert_eq!(text_of(&h), "apple\nbanana\npear\n");
}

#[test]
fn tabs_spaces_and_encoding_commands() {
    let mut h = app_with("tabs.txt", "\tx\n  \ty\n");
    let ctx = h.ctx.clone();
    h.app.settings.tab_width = 4;
    h.app.execute(Cmd::ConvertTabsToSpaces, &ctx);
    assert_eq!(text_of(&h), "    x\n    y\n");
    h.app.execute(Cmd::ConvertSpacesToTabs, &ctx);
    assert_eq!(text_of(&h), "\tx\n\ty\n");
    h.app.execute(Cmd::SetEncoding(Encoding::Utf16Le), &ctx);
    assert_eq!(h.app.active_tab().unwrap().doc.encoding, Encoding::Utf16Le);
    assert!(h.app.active_tab().unwrap().doc.dirty);
}

#[test]
fn bookmarks_shortcuts_and_navigation() {
    let mut h = app_with("marks.txt", "line0\nline1\nline2\nline3\nline4\n");
    let ctrl = Modifiers::COMMAND;
    // Bookmark line 2 (index 1).
    {
        let tab = h.app.active_tab_mut().unwrap();
        let p = tab.doc.line_start(1);
        tab.doc.move_cursor_to(p, false);
    }
    h.frames(1);
    h.press_key(Key::F2, ctrl, None);
    h.frames(2);
    assert_eq!(h.app.active_tab().unwrap().bookmarks, vec![1]);

    // Bookmark line 4 (index 3).
    {
        let tab = h.app.active_tab_mut().unwrap();
        let p = tab.doc.line_start(3);
        tab.doc.move_cursor_to(p, false);
    }
    h.frames(1);
    h.press_key(Key::F2, ctrl, None);
    h.frames(2);
    assert_eq!(h.app.active_tab().unwrap().bookmarks, vec![1, 3]);

    // Go to the start, then F2 jumps to the first bookmark, F2 again to the second.
    h.press_key(Key::Home, ctrl, None);
    h.frames(1);
    h.press_key(Key::F2, Modifiers::NONE, None);
    h.frames(2);
    {
        let tab = h.app.active_tab().unwrap();
        assert_eq!(tab.doc.cursor, tab.doc.line_start(1));
    }
    h.press_key(Key::F2, Modifiers::NONE, None);
    h.frames(2);
    {
        let tab = h.app.active_tab().unwrap();
        assert_eq!(tab.doc.cursor, tab.doc.line_start(3));
    }
    // Shift+F2 goes back to the previous bookmark and wraps around.
    h.press_key(Key::F2, Modifiers::SHIFT, None);
    h.frames(2);
    {
        let tab = h.app.active_tab().unwrap();
        assert_eq!(tab.doc.cursor, tab.doc.line_start(1));
    }
    // Ctrl+F2 on line 1 removes its bookmark.
    h.press_key(Key::F2, ctrl, None);
    h.frames(2);
    assert_eq!(h.app.active_tab().unwrap().bookmarks, vec![3]);
    let ctx = h.ctx.clone();
    h.app.execute(Cmd::ClearBookmarks, &ctx);
    h.frames(1);
    assert!(h.app.active_tab().unwrap().bookmarks.is_empty());
}

#[test]
fn hex_mode_edits_bytes_and_saves_raw() {
    let dir = temp_dir("hex");
    let path = dir.join("sample.bin");
    let original: Vec<u8> = vec![0x41, 0x42, 0x00, 0xFF, 0x43, 0x44, 0x0A];
    std::fs::write(&path, &original).unwrap();

    let mut h = app_with("other.txt", "irrelevant");
    // Opening a binary file enters hex mode directly.
    assert!(h.app.open_path(&path));
    {
        let tab = h.app.active_tab().unwrap();
        assert!(tab.in_hex_mode());
        assert_eq!(tab.hex.as_ref().unwrap().bytes, original);
        assert_eq!(tab.language, "Plain Text");
    }
    h.frames(2); // render hex view without panicking
                 // Edit byte 3 (0xFF) to 0x7E by typing hex digits.
    {
        let hex = h.app.active_tab_mut().unwrap().hex.as_mut().unwrap();
        hex.set_cursor(3);
        assert!(hex.hex_digit('7'));
        assert!(hex.hex_digit('e'));
        assert_eq!(hex.bytes[3], 0x7E);
        assert!(hex.dirty);
    }
    h.frames(2);
    assert!(h.app.active_tab().unwrap().is_dirty());
    // Ctrl+S saves the raw buffer (no dialog: the tab has a path).
    let hex_idx = h.app.active;
    assert_ne!(hex_idx, 0, "the hex tab is the newly opened one");
    assert!(h.app.save_tab(hex_idx, false));
    let on_disk = std::fs::read(&path).unwrap();
    assert_eq!(on_disk, vec![0x41, 0x42, 0x00, 0x7E, 0x43, 0x44, 0x0A]);
    assert!(!h.app.active_tab().unwrap().is_dirty());
    // The text model was re-synchronised from the saved bytes.
    assert_eq!(text_of(&h), "AB\0~CD\n");

    // Leave hex mode: the text view shows the updated content.
    let ctx = h.ctx.clone();
    h.app.execute(Cmd::ToggleHex, &ctx);
    assert!(!h.app.active_tab().unwrap().in_hex_mode());
    assert_eq!(text_of(&h), "AB\0~CD\n");

    // Hex edits that were not saved are applied to the document when leaving hex mode.
    h.app.execute(Cmd::ToggleHex, &ctx);
    {
        let hex = h.app.active_tab_mut().unwrap().hex.as_mut().unwrap();
        hex.set_cursor(0);
        hex.hex_digit('4');
        hex.hex_digit('8'); // 0x41 -> 0x48 ('H')
    }
    h.app.execute(Cmd::ToggleHex, &ctx);
    {
        let tab = h.app.active_tab().unwrap();
        assert!(!tab.in_hex_mode());
        assert!(tab.doc.dirty, "unsaved hex edits leave the document dirty");
    }
    assert!(text_of(&h).starts_with("HB"));
    // Nothing was written to disk yet.
    assert_eq!(std::fs::read(&path).unwrap(), on_disk);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn find_in_files_scans_in_background_and_jumps_to_matches() {
    let dir = temp_dir("fif");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("alpha.txt"), "hello needle\n").unwrap();
    std::fs::write(dir.join("beta.txt"), "nothing here\n").unwrap();
    std::fs::write(dir.join("sub/gamma.txt"), "needle twice needle\n").unwrap();

    let mut h = app_with("notes.md", "just a tab");
    let ctx = h.ctx.clone();
    h.app.execute(Cmd::FindInFiles, &ctx);
    h.frames(2);
    assert!(h.app.find_files.open);
    h.app.find_files.query = "needle".into();
    h.app.find_files.folder = dir.to_string_lossy().to_string();
    h.app.find_files.include = "txt".into();
    h.app.execute(Cmd::RunFindFiles, &ctx);
    for _ in 0..300 {
        h.frames(1);
        if !h.app.find_files.scanning {
            break;
        }
    }
    assert!(!h.app.find_files.scanning, "background scan should finish");
    assert_eq!(h.app.find_files.results.len(), 3, "1 in alpha + 2 in gamma");
    assert_eq!(h.app.find_files.files_scanned, 3);
    let gamma_idx = h
        .app
        .find_files
        .results
        .iter()
        .position(|m| m.path.ends_with("gamma.txt"))
        .expect("match in gamma.txt");
    let m = h.app.find_files.results[gamma_idx].clone();
    assert_eq!((m.line, m.col), (1, 1));

    // Render the dialog with results before jumping.
    h.frames(3);

    h.app.execute(Cmd::OpenFindFileMatch(gamma_idx), &ctx);
    h.frames(2);
    {
        let tab = h.app.active_tab().unwrap();
        assert!(tab.doc.path.as_ref().unwrap().ends_with("gamma.txt"));
        assert_eq!(tab.doc.selected_text(), "needle");
        assert!(tab.doc.has_selection());
    }

    // Escape closes the dialog.
    h.press_key(Key::Escape, Modifiers::NONE, None);
    h.frames(2);
    assert!(!h.app.find_files.open);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn title_bar_close_button_follows_button_layout() {
    init_env();
    // Default layout on Windows/Linux: buttons on the right, close is right-most.
    let mut h = Headless::new(Palette::midnight(), 1280, 820);
    h.frames(3);
    assert_eq!(h.app.chrome.count(), 3);
    let w = 1280.0f32;
    let y = 19.0f32;
    if h.app.chrome.right.last() == Some(&rseditor::core::window_chrome::WindowButton::Close) {
        h.click(w - 23.0, y);
    } else {
        h.click(23.0, y);
    }
    h.frames(2);
    assert!(
        h.app.exit_requested,
        "clicking the close button should request quit"
    );

    // GNOME-style left layout ("close,minimize,maximize:"): close is now on the left.
    let mut h2 = Headless::new(Palette::midnight(), 1280, 820);
    h2.frames(2);
    h2.app.chrome = ButtonLayout::parse("close,minimize,maximize:");
    h2.app.chrome_key = h2.app.settings.button_layout.clone();
    h2.frames(2);
    h2.click(23.0, y);
    h2.frames(2);
    assert!(
        h2.app.exit_requested,
        "GNOME left layout: clicking the left-most button closes the window"
    );

    // Clicking inside the title bar (not on a button) must not close the window.
    let mut h3 = Headless::new(Palette::midnight(), 1280, 820);
    h3.frames(2);
    h3.click(640.0, 19.0);
    h3.frames(2);
    assert!(!h3.app.exit_requested);
}
