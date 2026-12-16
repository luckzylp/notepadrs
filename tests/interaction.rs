//! End-to-end UI interaction tests driven through the real egui app + headless CPU
//! rasterizer: typing, undo/redo, find & replace, palette, go-to-line, mouse selection
//! and OS drag & drop.

use egui::{pos2, Event, Key, Modifiers, PointerButton};
use rseditor::app::{CloseTarget, Cmd};
use rseditor::core::document::EditKind;
use rseditor::core::theme::Palette;
use rseditor::headless::Headless;
use std::path::PathBuf;
use std::sync::Once;

fn init_env() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("rseditor_test_cfg_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::env::set_var("RSEDITOR_CONFIG_DIR", &dir);
    });
}

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples")
}

fn work_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("rseditor_it_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

fn boot_with_text(name: &str, text: &str) -> Headless {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    h.app.add_text_document(name, text, None);
    h.frames(3);
    h
}

fn active_text(h: &Headless) -> String {
    h.app.active_tab().unwrap().doc.text()
}

fn selection(h: &Headless) -> Option<(usize, usize)> {
    h.app.active_tab().unwrap().doc.selection()
}

fn ctx_of(h: &Headless) -> egui::Context {
    h.ctx.clone()
}

#[test]
fn typing_autoindent_undo_redo() {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    h.app.new_file();
    h.frames(2);
    h.type_text("hello world");
    assert_eq!(active_text(&h), "hello world");
    h.type_text("\n    nested");
    assert_eq!(active_text(&h), "hello world\n    nested");
    // Auto-indent copies the leading whitespace of the current line.
    h.type_text("\nend");
    assert_eq!(active_text(&h), "hello world\n    nested\n    end");

    // Undo everything through the keyboard shortcut (Ctrl+Z).
    for _ in 0..8 {
        h.press_key(Key::Z, Modifiers::COMMAND, None);
        h.frames(1);
    }
    assert_eq!(active_text(&h), "");
    // Redo everything (Ctrl+Y).
    for _ in 0..8 {
        h.press_key(Key::Y, Modifiers::COMMAND, None);
        h.frames(1);
    }
    assert_eq!(active_text(&h), "hello world\n    nested\n    end");

    // Backspace removes one char; Tab inserts 4 spaces; Shift+Tab outdents the line.
    h.press_key(Key::Backspace, Modifiers::NONE, None);
    h.frames(1);
    assert_eq!(active_text(&h), "hello world\n    nested\n    en");
    h.press_key(Key::Tab, Modifiers::NONE, None);
    h.frames(1);
    assert_eq!(active_text(&h), "hello world\n    nested\n    en    ");
    h.press_key(Key::Tab, Modifiers::SHIFT, None);
    h.frames(2);
    assert_eq!(active_text(&h), "hello world\n    nested\nen    ");

    // Ctrl+Home jumps to the very start; Ctrl+End jumps to the very end.
    h.press_key(Key::Home, Modifiers::COMMAND, None);
    h.frames(1);
    assert_eq!(h.app.active_tab().unwrap().doc.cursor, 0);
    h.press_key(Key::End, Modifiers::COMMAND, None);
    h.frames(1);
    assert_eq!(
        h.app.active_tab().unwrap().doc.cursor,
        active_text(&h).chars().count()
    );
}

#[test]
fn select_all_and_type_replaces_selection() {
    let mut h = boot_with_text("sel.txt", "hello");
    {
        let tab = h.app.active_tab_mut().unwrap();
        tab.doc.cursor = tab.doc.len_chars();
    }
    h.frames(1);
    h.type_text(" world");
    assert_eq!(active_text(&h), "hello world");
    h.press_key(Key::A, Modifiers::COMMAND, None);
    h.frames(1);
    assert_eq!(selection(&h), Some((0, 11)));
    h.type_text("bye");
    assert_eq!(active_text(&h), "bye");
    assert_eq!(selection(&h), None);
}

#[test]
fn find_navigation_and_replace_all() {
    let mut h = boot_with_text("find_test.txt", "foo bar\nfoo baz\nFOO qux\n");
    h.app.open_find(false);
    h.frames(3);
    assert!(h.app.find.open);
    // Query field is focused: typing goes into it, not into the document.
    h.type_text("foo");
    h.frames(2);
    assert_eq!(h.app.find.query, "foo");
    assert_eq!(h.app.find.matches.len(), 3, "case-insensitive by default");
    assert_eq!(active_text(&h), "foo bar\nfoo baz\nFOO qux\n");

    // Enter in the search field jumps to (and selects) the first match.
    h.press_key(Key::Enter, Modifiers::NONE, None);
    h.frames(3);
    assert_eq!(selection(&h), Some((0, 3)));
    assert_eq!(h.app.find.current, Some(0));

    // F3 cycles forward through matches, wrapping around.
    h.press_key(Key::F3, Modifiers::NONE, None);
    h.frames(2);
    assert_eq!(selection(&h), Some((8, 11)));
    h.press_key(Key::F3, Modifiers::NONE, None);
    h.frames(2);
    assert_eq!(selection(&h), Some((16, 19)));
    h.press_key(Key::F3, Modifiers::NONE, None);
    h.frames(2);
    assert_eq!(selection(&h), Some((0, 3)), "wrapped to first match");
    assert_eq!(h.app.find.current, Some(0));

    // Shift+F3 goes backwards (wraps to the last match).
    h.press_key(Key::F3, Modifiers::SHIFT, None);
    h.frames(2);
    assert_eq!(selection(&h), Some((16, 19)));

    // Toggle case sensitivity off → miss "FOO" if we turn it ON.
    h.app.find.opts.case_sensitive = true;
    h.app.find.cache_key = None;
    h.frames(2);
    assert_eq!(h.app.find.matches.len(), 2);

    // Replace all (case-sensitive) → two replacements as a single undo step.
    h.app.find.replacement = "bar".to_string();
    h.app.execute(Cmd::ReplaceAll, &ctx_of(&h));
    h.frames(2);
    assert_eq!(active_text(&h), "bar bar\nbar baz\nFOO qux\n");
    let tab = h.app.active_tab().unwrap();
    assert_eq!(tab.doc.selection(), None);
    assert!(tab.doc.can_undo());

    // Esc closes the find bar and returns focus to the editor; Ctrl+Z undoes the replace.
    h.press_key(Key::Escape, Modifiers::NONE, None);
    h.frames(2);
    assert!(!h.app.find.open);
    h.press_key(Key::Z, Modifiers::COMMAND, None);
    h.frames(2);
    assert_eq!(active_text(&h), "foo bar\nfoo baz\nFOO qux\n");
}

#[test]
fn replace_one_steps_through_matches() {
    let mut h = boot_with_text("replace.txt", "aXbXcX");
    h.app.open_find(false);
    h.app.find.query = "X".to_string();
    h.app.find.replacement = "YY".to_string();
    h.app.find.opts.case_sensitive = true;
    h.frames(3);
    assert_eq!(h.app.find.matches.len(), 3);
    // ReplaceOne without a matching selection first finds the next match...
    h.app.execute(Cmd::ReplaceOne, &ctx_of(&h));
    h.frames(2);
    assert_eq!(active_text(&h), "aXbXcX");
    assert_eq!(selection(&h), Some((1, 2)));
    // ...then replaces it and moves to the next match.
    h.app.execute(Cmd::ReplaceOne, &ctx_of(&h));
    h.frames(2);
    assert_eq!(active_text(&h), "aYYbXcX");
    assert_eq!(selection(&h), Some((4, 5)));
    h.app.execute(Cmd::ReplaceOne, &ctx_of(&h));
    h.frames(2);
    assert_eq!(active_text(&h), "aYYbYYcX");
    assert_eq!(selection(&h), Some((7, 8)));
}

#[test]
fn regex_replace_all_with_capture_groups() {
    let mut h = boot_with_text("mail.txt", "mail a@b and c@d");
    h.app.open_find(true);
    h.app.find.query = r"(\w+)@(\w+)".to_string();
    h.app.find.opts.regex = true;
    h.app.find.replacement = "$2:$1".to_string();
    h.frames(3);
    assert!(h.app.find.replace_open);
    assert_eq!(h.app.find.error, None);
    assert_eq!(h.app.find.matches.len(), 2);
    h.app.execute(Cmd::ReplaceAll, &ctx_of(&h));
    h.frames(2);
    assert_eq!(active_text(&h), "mail b:a and d:c");

    // Invalid regex shows an error instead of panicking.
    h.app.find.query = "(unclosed".to_string();
    h.app.find.cache_key = None;
    h.frames(2);
    assert!(h.app.find.error.is_some());
    assert!(h.app.find.matches.is_empty());
}

#[test]
fn goto_line_overlay_jumps_to_line() {
    let mut h = boot_with_text("goto.txt", "one\ntwo\nthree\nfour\nfive");
    h.app.execute(Cmd::GoToLine, &ctx_of(&h));
    h.frames(3);
    assert!(h.app.goto.is_some());
    h.type_text("4");
    h.frames(1);
    h.press_key(Key::Enter, Modifiers::NONE, None);
    h.frames(3);
    assert!(h.app.goto.is_none());
    let tab = h.app.active_tab().unwrap();
    assert_eq!(tab.doc.line_col(tab.doc.cursor), (3, 0));

    // Escape cancels the overlay without moving the cursor.
    h.app.execute(Cmd::GoToLine, &ctx_of(&h));
    h.frames(2);
    assert!(h.app.goto.is_some());
    h.press_key(Key::Escape, Modifiers::NONE, None);
    h.frames(2);
    assert!(h.app.goto.is_none());
    assert_eq!(h.app.active_tab().unwrap().doc.cursor, 14);
}

#[test]
fn command_palette_filters_and_runs_commands() {
    let mut h = boot_with_text("palette.txt", "hello");
    h.press_key(Key::P, Modifiers::COMMAND | Modifiers::SHIFT, None);
    h.frames(3);
    assert!(h.app.palette_ui.is_some());
    h.type_text("toggle minimap");
    h.frames(2);
    assert_eq!(h.app.palette_ui.as_ref().unwrap().query, "toggle minimap");
    let before = h.app.settings.show_minimap;
    h.press_key(Key::Enter, Modifiers::NONE, None);
    h.frames(3);
    assert!(h.app.palette_ui.is_none());
    assert_eq!(
        h.app.settings.show_minimap, !before,
        "Toggle Minimap should run"
    );
    assert_eq!(
        active_text(&h),
        "hello",
        "palette input must not leak into the document"
    );

    // Escape closes the palette.
    h.press_key(Key::P, Modifiers::COMMAND | Modifiers::SHIFT, None);
    h.frames(2);
    assert!(h.app.palette_ui.is_some());
    h.press_key(Key::Escape, Modifiers::NONE, None);
    h.frames(2);
    assert!(h.app.palette_ui.is_none());
}

#[test]
fn mouse_click_double_and_triple_click_selection() {
    let mut h = boot_with_text("mouse.txt", "hello world\nsecond line\nthird");
    let text = "hello world\nsecond line\nthird";
    let (rect, text_x0, line_h, char_w) = {
        let view = &h.app.active_tab().unwrap().view;
        (
            view.last_rect,
            view.last_text_x0,
            view.last_line_h,
            view.last_char_w,
        )
    };
    assert!(line_h > 8.0 && char_w > 3.0);
    let x = text_x0 + 3.2 * char_w;
    let y = rect.top() + 1.5 * line_h;

    // Single click places the caret at line 1, around column 6.
    h.click(x, y);
    h.frames(1);
    let tab = h.app.active_tab().unwrap();
    assert_eq!(tab.doc.line_col(tab.doc.cursor).0, 1);
    let col = tab.doc.line_col(tab.doc.cursor).1;
    assert!((2..=4).contains(&col), "col {col}");

    // Double click selects the word "second".
    h.click(x, y);
    h.frames(1);
    let sel = selection(&h).expect("double click selects a word");
    assert_eq!(&text[sel.0..sel.1], "second");

    // Triple click selects the whole line including its newline.
    h.click(x, y);
    h.frames(1);
    let sel = selection(&h).expect("triple click selects a line");
    let selected: String = h
        .app
        .active_tab()
        .unwrap()
        .doc
        .rope
        .slice(sel.0..sel.1)
        .to_string();
    assert_eq!(selected, "second line\n");

    // Keyboard editing after a mouse selection replaces the selected line.
    h.type_text("SECOND");
    assert_eq!(active_text(&h), "hello world\nSECONDthird");
}

#[test]
fn mouse_drag_extends_selection() {
    let mut h = boot_with_text("drag.txt", "hello world\nsecond line\nthird");
    let (rect, text_x0, line_h, char_w) = {
        let view = &h.app.active_tab().unwrap().view;
        (
            view.last_rect,
            view.last_text_x0,
            view.last_line_h,
            view.last_char_w,
        )
    };
    let p0 = pos2(text_x0 + 0.2 * char_w, rect.top() + 0.5 * line_h);
    let p1 = pos2(text_x0 + 6.2 * char_w, rect.top() + 1.5 * line_h);
    h.frame(vec![Event::PointerMoved(p0)]);
    h.frame(vec![Event::PointerButton {
        pos: p0,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    h.frame(vec![Event::PointerMoved(p1)]);
    h.frame(vec![Event::PointerButton {
        pos: p1,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    h.frames(2);
    let sel = selection(&h).expect("drag should create a selection");
    let selected: String = h
        .app
        .active_tab()
        .unwrap()
        .doc
        .rope
        .slice(sel.0..sel.1)
        .to_string();
    assert_eq!(selected, "hello world\nsecond");
}

#[test]
fn drag_and_drop_opens_files_and_folders() {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    assert!(h.app.tabs.is_empty(), "starts on the welcome screen");

    // Simulate dragging a file over the window: overlay appears, nothing opens yet.
    let rust_file = samples().join("rust_demo.rs");
    h.hover_paths(std::slice::from_ref(&rust_file));
    h.frames(2);
    assert!(h.app.tabs.is_empty());
    assert_eq!(h.hovered_overlay.len(), 1);
    h.save_png(
        &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/screenshots/09_drop_overlay.png"),
    )
    .unwrap();

    // Drop the file → opens in a tab with auto-detected language and cursor-ready editor.
    h.clear_hover();
    h.drop_path(&rust_file);
    h.frames(3);
    assert_eq!(h.app.tabs.len(), 1);
    let tab = h.app.tabs.first().unwrap();
    assert_eq!(tab.doc.display_name, "rust_demo.rs");
    assert_eq!(tab.language, "Rust");
    assert!(tab.doc.len_lines() > 50);

    // Drag-and-drop a second file → opens in a second tab and becomes active.
    let notes = samples().join("notes.md");
    h.drop_path(&notes);
    h.frames(3);
    assert_eq!(h.app.tabs.len(), 2);
    assert_eq!(h.app.active, 1);
    assert_eq!(h.app.active_tab().unwrap().doc.display_name, "notes.md");
    assert_eq!(h.app.active_tab().unwrap().language, "Markdown");

    // Dropping a folder opens it in the explorer sidebar.
    h.drop_path(samples());
    h.frames(3);
    assert_eq!(h.app.sidebar_root.as_deref(), Some(samples().as_path()));
    assert!(h.app.settings.sidebar_visible);
    assert_eq!(
        h.app.tabs.len(),
        2,
        "dropping a folder must not open extra tabs"
    );

    // Dropping a file while the find bar has focus still opens it.
    h.app.open_find(false);
    h.frames(2);
    h.drop_path(samples().join("data.json"));
    h.frames(3);
    assert_eq!(h.app.tabs.len(), 3);
    assert_eq!(h.app.active_tab().unwrap().doc.display_name, "data.json");
}

#[test]
fn save_edit_reload_and_close_confirmation() {
    init_env();
    let dir = work_dir();
    let path = dir.join("edit_me.txt");
    std::fs::write(&path, "original text\n").unwrap();

    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    h.drop_path(&path);
    h.frames(3);
    assert_eq!(h.app.tabs.len(), 1);
    assert!(!h.app.active_tab().unwrap().doc.dirty);

    // Edit via typing, then save with Ctrl+S: the file on disk is updated and CRLF/LF kept.
    h.type_text(">> ");
    assert_eq!(active_text(&h), ">> original text\n");
    assert!(h.app.active_tab().unwrap().doc.dirty);
    assert!(h.app.window_title().starts_with('●'));
    h.press_key(Key::S, Modifiers::COMMAND, None);
    h.frames(2);
    assert!(!h.app.active_tab().unwrap().doc.dirty);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        ">> original text\n"
    );
    assert!(!h.app.window_title().starts_with('●'));

    // Edit again without saving, then reload from disk → unsaved change is discarded.
    h.type_text("draft ");
    assert_eq!(active_text(&h), ">> draft original text\n");
    h.app.execute(Cmd::ReloadFromDisk, &ctx_of(&h));
    h.frames(2);
    assert_eq!(active_text(&h), ">> original text\n");
    assert!(!h.app.active_tab().unwrap().doc.dirty);

    // Closing a dirty tab asks for confirmation instead of closing immediately.
    h.type_text("x");
    h.press_key(Key::W, Modifiers::COMMAND, None);
    h.frames(2);
    assert_eq!(h.app.close_confirm, Some(CloseTarget::Tab(0)));
    assert_eq!(h.app.tabs.len(), 1);
    // Discard → tab closes.
    h.app.confirm_discard_and_close();
    h.frames(2);
    assert!(h.app.tabs.is_empty());
    assert_eq!(h.app.close_confirm, None);

    // Quit with a dirty document opens the quit confirmation.
    h.app.new_file();
    h.frames(2);
    h.type_text("unsaved");
    h.press_key(Key::Q, Modifiers::COMMAND, None);
    h.frames(2);
    assert_eq!(h.app.close_confirm, Some(CloseTarget::Quit));
    assert!(!h.app.exit_requested);
    h.app.confirm_discard_and_close();
    assert!(h.app.exit_requested);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn arrow_keys_move_caret_and_extend_selection() {
    let mut h = boot_with_text("arrows.txt", "abc\ndef\nghi");
    // Ctrl+Home / Ctrl+End.
    h.press_key(Key::End, Modifiers::COMMAND, None);
    h.frames(1);
    assert_eq!(h.app.active_tab().unwrap().doc.cursor, 11);
    h.press_key(Key::Home, Modifiers::COMMAND, None);
    h.frames(1);
    assert_eq!(h.app.active_tab().unwrap().doc.cursor, 0);

    // Plain arrows move the caret without selecting.
    h.press_key(Key::ArrowRight, Modifiers::NONE, None);
    h.frames(1);
    assert_eq!(h.app.active_tab().unwrap().doc.cursor, 1);
    assert_eq!(selection(&h), None);
    h.press_key(Key::ArrowRight, Modifiers::NONE, None);
    h.frames(1);
    assert_eq!(h.app.active_tab().unwrap().doc.cursor, 2);

    // Shift+Arrow extends the selection.
    h.press_key(Key::ArrowLeft, Modifiers::SHIFT, None);
    h.frames(1);
    assert_eq!(selection(&h), Some((1, 2)));

    // Plain ArrowDown collapses selection and keeps the goal column.
    h.press_key(Key::ArrowDown, Modifiers::NONE, None);
    h.frames(1);
    let tab = h.app.active_tab().unwrap();
    assert_eq!(tab.doc.line_col(tab.doc.cursor), (1, 1));
    assert_eq!(selection(&h), None);

    // Ctrl+Right / Ctrl+Left jump word by word.
    h.press_key(Key::End, Modifiers::COMMAND, None);
    h.frames(1);
    h.type_text(" word two");
    assert_eq!(active_text(&h), "abc\ndef\nghi word two");
    h.press_key(Key::ArrowLeft, Modifiers::COMMAND, None);
    h.frames(1);
    let tab = h.app.active_tab().unwrap();
    assert_eq!(tab.doc.line_col(tab.doc.cursor), (2, 9));

    // Shift+ArrowDown extends across lines.
    h.press_key(Key::Home, Modifiers::COMMAND, None);
    h.frames(1);
    h.press_key(Key::ArrowDown, Modifiers::SHIFT, None);
    h.frames(1);
    assert_eq!(
        selection(&h),
        Some((0, 4)),
        "Shift+Down selects from (0,0) to (1,0)"
    );
    assert_eq!(h.app.active_tab().unwrap().doc.selected_text(), "abc\n");
}

#[test]
fn line_operations_and_comment_toggle() {
    let mut h = boot_with_text("ops.rs", "fn main() {\n    let a = 1;\n}\n");
    // Cursor on line 1 (0-based): insert a line below with Enter, then duplicate it.
    h.app.active_tab_mut().unwrap().doc.cursor = h.app.active_tab().unwrap().doc.line_start(1);
    h.app.active_tab_mut().unwrap().doc.break_coalescing();
    h.frames(1);
    h.press_key(Key::D, Modifiers::COMMAND, None);
    h.frames(2);
    assert_eq!(
        active_text(&h),
        "fn main() {\n    let a = 1;\n    let a = 1;\n}\n"
    );
    // Toggle comment on the two duplicated lines.
    let tab = h.app.active_tab_mut().unwrap();
    let start = tab.doc.line_start(1);
    let end = tab.doc.line_end(2);
    tab.doc.anchor = Some(start);
    tab.doc.cursor = end;
    h.frames(1);
    h.press_key(Key::Slash, Modifiers::COMMAND, None);
    h.frames(2);
    assert_eq!(
        active_text(&h),
        "fn main() {\n    // let a = 1;\n    // let a = 1;\n}\n"
    );
    // Alt+Up moves the commented block up one line (above `fn main() {`).
    h.press_key(Key::ArrowUp, Modifiers::ALT, None);
    h.frames(2);
    let text = active_text(&h);
    assert!(
        text.starts_with("    // let a = 1;\n    // let a = 1;\nfn main() {\n"),
        "{text:?}"
    );
    // Trim trailing whitespace reports nothing to remove on clean text.
    let tab = h.app.active_tab_mut().unwrap();
    let removed = tab.doc.trim_trailing_whitespace();
    assert_eq!(removed, 0);

    // Explicit edit sanity: force insert and check dirty flag.
    let tab = h.app.active_tab_mut().unwrap();
    tab.doc.apply_edit(0, 0, " ", EditKind::Other);
    assert!(tab.doc.dirty);
}
