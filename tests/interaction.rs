//! End-to-end UI interaction tests driven through the real egui UI + engine worker
//! thread + headless CPU rasterizer: typing, undo/redo, find & replace, palette,
//! go-to-line, mouse selection and OS drag & drop.

use egui::{Event, Key, Modifiers, PointerButton, Rect, pos2};
use notepadrs::app::{Action, CloseTarget, Cmd};
use notepadrs::core::theme::Palette;
use notepadrs::headless::Headless;
use std::path::PathBuf;
use std::sync::Once;

fn init_env() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("notepadrs_test_cfg_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // SAFETY: init runs once in a Once before tests use the config directory.
        unsafe { std::env::set_var("NOTEPADRS_CONFIG_DIR", &dir) };
    });
}

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples")
}

fn work_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("notepadrs_it_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

fn boot_with_text(name: &str, text: &str) -> Headless {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    h.add_text_document(name, text, None);
    h.frames(3);
    h
}

fn active_text(h: &Headless) -> String {
    h.active_text()
}

fn selection(h: &Headless) -> Option<(usize, usize)> {
    h.state().active_tab().and_then(|t| t.doc.selection())
}

fn cursor(h: &Headless) -> usize {
    h.state().active_tab().map(|t| t.doc.cursor).unwrap_or(0)
}

fn cmd(h: &Headless, c: Cmd) {
    h.act(Action::Cmd(c));
}

fn set_find(
    h: &Headless,
    query: &str,
    replacement: &str,
    opts: notepadrs::core::search::SearchOptions,
) {
    h.act(Action::SetFind {
        query: query.to_string(),
        replacement: replacement.to_string(),
        opts,
    });
}

/// Metrics of the last painted editor canvas: (rect, text_x0, line_h, char_w).
fn editor_metrics(h: &Headless) -> (Rect, f32, f32, f32) {
    let st = h.state();
    let tab = st.active_tab().expect("active tab");
    let slot = h.local.views.get(&tab.id).expect("view slot");
    (
        slot.view.last_rect,
        slot.view.last_text_x0,
        slot.view.last_line_h,
        slot.view.last_char_w,
    )
}

/// Click a row of the open context menu (Cut=0, Copy=1, Paste=2, Delete=3, …).
fn click_context_item(h: &mut Headless, popup_id: egui::Id, row: usize) {
    let rect = h
        .ctx
        .read_response(popup_id)
        .map(|r| r.rect)
        .expect("open popup has a response rect");
    // 6px popup frame margin, 28px buttons, 4px item spacing.
    let y = rect.top() + 6.0 + row as f32 * (28.0 + 4.0) + 14.0;
    h.click(rect.center().x, y);
    h.frames(1);
}

#[test]
fn typing_autoindent_undo_redo() {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    cmd(&h, Cmd::NewFile);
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
    assert_eq!(active_text(&h), "hello world\n    nested\n    en");
    h.press_key(Key::Tab, Modifiers::NONE, None);
    assert_eq!(active_text(&h), "hello world\n    nested\n    en    ");
    h.press_key(Key::Tab, Modifiers::SHIFT, None);
    h.frames(1);
    assert_eq!(active_text(&h), "hello world\n    nested\nen    ");

    // Ctrl+Home jumps to the very start; Ctrl+End jumps to the very end.
    h.press_key(Key::Home, Modifiers::COMMAND, None);
    assert_eq!(cursor(&h), 0);
    h.press_key(Key::End, Modifiers::COMMAND, None);
    assert_eq!(cursor(&h), active_text(&h).chars().count());
}

#[test]
fn select_all_and_type_replaces_selection() {
    let mut h = boot_with_text("sel.txt", "hello");
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        tab.doc.cursor = tab.doc.len_chars();
    });
    h.frames(1);
    h.type_text(" world");
    assert_eq!(active_text(&h), "hello world");
    h.press_key(Key::A, Modifiers::COMMAND, None);
    assert_eq!(selection(&h), Some((0, 11)));
    h.type_text("bye");
    assert_eq!(active_text(&h), "bye");
    assert_eq!(selection(&h), None);
}

#[test]
fn find_navigation_and_replace_all() {
    let mut h = boot_with_text("find_test.txt", "foo bar\nfoo baz\nFOO qux\n");
    cmd(&h, Cmd::Find);
    h.frames(3);
    assert!(h.state().find.open);
    // Query field is focused: typing goes into it, not into the document.
    h.type_text("foo");
    h.frames(2);
    assert_eq!(h.state().find.query, "foo");
    assert_eq!(
        h.state().find.matches.len(),
        3,
        "case-insensitive by default"
    );
    assert_eq!(active_text(&h), "foo bar\nfoo baz\nFOO qux\n");

    // Enter in the search field jumps to (and selects) the first match.
    h.press_key(Key::Enter, Modifiers::NONE, None);
    h.frames(2);
    assert_eq!(selection(&h), Some((0, 3)));
    assert_eq!(h.state().find.current, Some(0));

    // F3 cycles forward through matches, wrapping around.
    h.press_key(Key::F3, Modifiers::NONE, None);
    assert_eq!(selection(&h), Some((8, 11)));
    h.press_key(Key::F3, Modifiers::NONE, None);
    assert_eq!(selection(&h), Some((16, 19)));
    h.press_key(Key::F3, Modifiers::NONE, None);
    assert_eq!(selection(&h), Some((0, 3)), "wrapped to first match");
    assert_eq!(h.state().find.current, Some(0));

    // Shift+F3 goes backwards (wraps to the last match).
    h.press_key(Key::F3, Modifiers::SHIFT, None);
    assert_eq!(selection(&h), Some((16, 19)));

    // Turn on case sensitivity → only 2 matches remain.
    let opts = notepadrs::core::search::SearchOptions {
        case_sensitive: true,
        ..Default::default()
    };
    set_find(&h, "foo", "", opts);
    h.frames(2);
    assert_eq!(h.state().find.matches.len(), 2);

    // Replace all (case-sensitive) → two replacements as a single undo step.
    set_find(&h, "foo", "bar", opts);
    cmd(&h, Cmd::ReplaceAll);
    h.frames(2);
    assert_eq!(active_text(&h), "bar bar\nbar baz\nFOO qux\n");
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.doc.selection(), None);
        assert!(tab.doc.can_undo());
    }

    // Esc closes the find bar and returns focus to the editor; Ctrl+Z undoes the replace.
    h.press_key(Key::Escape, Modifiers::NONE, None);
    h.frames(2);
    assert!(!h.state().find.open);
    h.press_key(Key::Z, Modifiers::COMMAND, None);
    h.frames(1);
    assert_eq!(active_text(&h), "foo bar\nfoo baz\nFOO qux\n");
}

#[test]
fn replace_one_steps_through_matches() {
    let mut h = boot_with_text("replace.txt", "aXbXcX");
    let opts = notepadrs::core::search::SearchOptions {
        case_sensitive: true,
        ..Default::default()
    };
    cmd(&h, Cmd::Find);
    h.frames(2);
    set_find(&h, "X", "YY", opts);
    h.frames(2);
    assert_eq!(h.state().find.matches.len(), 3);
    // ReplaceOne without a matching selection first finds the next match...
    cmd(&h, Cmd::ReplaceOne);
    h.frames(1);
    assert_eq!(active_text(&h), "aXbXcX");
    assert_eq!(selection(&h), Some((1, 2)));
    // ...then replaces it and moves to the next match.
    cmd(&h, Cmd::ReplaceOne);
    h.frames(1);
    assert_eq!(active_text(&h), "aYYbXcX");
    assert_eq!(selection(&h), Some((4, 5)));
    cmd(&h, Cmd::ReplaceOne);
    h.frames(1);
    assert_eq!(active_text(&h), "aYYbYYcX");
    assert_eq!(selection(&h), Some((7, 8)));
}

#[test]
fn text_field_context_menu_edits_and_preserves_selection() {
    let mut h = boot_with_text("field.txt", "alpha beta\n");
    cmd(&h, Cmd::Find);
    h.frames(3);
    h.type_text("beta");
    h.frames(2);
    assert_eq!(h.state().find.query, "beta");

    let field_id = h
        .ctx
        .memory(|m| m.focused())
        .expect("find query field is focused");
    let popup_id = field_id.with("popup");
    h.press_key(Key::A, Modifiers::COMMAND, None);
    h.frames(2);
    let sel = egui::TextEdit::load_state(&h.ctx, field_id)
        .and_then(|s| s.cursor.char_range())
        .expect("text field state");
    let range = sel.as_sorted_char_range();
    assert_eq!((range.start.0, range.end.0), (0, 4));

    let rect = h
        .ctx
        .read_response(field_id)
        .expect("text field response")
        .rect;
    right_click(&mut h, rect.center());
    h.frames(1);
    let restored = egui::TextEdit::load_state(&h.ctx, field_id)
        .and_then(|s| s.cursor.char_range())
        .expect("text field state");
    assert_eq!(
        restored.as_sorted_char_range(),
        sel.as_sorted_char_range(),
        "right-clicking inside the field selection must keep it"
    );
    assert!(
        egui::Popup::is_id_open(&h.ctx, popup_id),
        "text field context menu opens"
    );
    click_context_item(&mut h, popup_id, 1); // Copy
    assert!(
        h.copied_texts.iter().any(|t| t == "beta"),
        "Copy in a text field copies the selected text"
    );

    // Reopen the menu and delete the selection.
    right_click(&mut h, rect.center());
    h.frames(1);
    assert!(
        egui::Popup::is_id_open(&h.ctx, popup_id),
        "context menu reopens"
    );
    let restored2 = egui::TextEdit::load_state(&h.ctx, field_id)
        .and_then(|s| s.cursor.char_range())
        .expect("text field state");
    assert_eq!(
        restored2.as_sorted_char_range(),
        sel.as_sorted_char_range(),
        "selection is still intact before Delete"
    );
    click_context_item(&mut h, popup_id, 3); // Delete
    h.frames(1);
    assert_eq!(h.local.find_query, "");

    // The direct text edit is still undoable through the field's own undo history.
    h.press_key(Key::Z, Modifiers::COMMAND, None);
    h.frames(2);
    assert_eq!(h.local.find_query, "beta");

    // Collapsing the selection with a key must stay collapsed (the remembered menu
    // selection is dropped once the menu is closed).
    h.press_key(Key::ArrowLeft, Modifiers::NONE, None);
    h.frames(2);
    let collapsed = egui::TextEdit::load_state(&h.ctx, field_id)
        .and_then(|s| s.cursor.char_range())
        .expect("text field state");
    assert!(
        collapsed.is_empty(),
        "arrow key collapses the selection without it being restored"
    );
}

#[test]
fn regex_replace_all_with_capture_groups() {
    let mut h = boot_with_text("mail.txt", "mail a@b and c@d");
    let opts = notepadrs::core::search::SearchOptions {
        regex: true,
        case_sensitive: true,
        whole_word: false,
    };
    cmd(&h, Cmd::Replace);
    h.frames(2);
    set_find(&h, r"(\w+)@(\w+)", "$2:$1", opts);
    h.frames(2);
    assert!(h.state().find.replace_open);
    assert_eq!(h.state().find.error, None);
    assert_eq!(h.state().find.matches.len(), 2);
    cmd(&h, Cmd::ReplaceAll);
    h.frames(1);
    assert_eq!(active_text(&h), "mail b:a and d:c");

    // Invalid regex shows an error instead of panicking.
    set_find(&h, "(unclosed", "$2:$1", opts);
    h.frames(2);
    assert!(h.state().find.error.is_some());
    assert!(h.state().find.matches.is_empty());
}

#[test]
fn regex_zero_length_replace_escapes_and_alt_r() {
    let opts = notepadrs::core::search::SearchOptions {
        regex: true,
        case_sensitive: true,
        whole_word: false,
    };
    // `^` matches at every line start and Replace All prefixes every line.
    let mut h = boot_with_text("regex_zero.txt", "one\ntwo");
    cmd(&h, Cmd::Replace);
    h.frames(2);
    set_find(&h, "^", "> ", opts);
    h.frames(2);
    assert_eq!(h.state().find.error, None);
    assert_eq!(h.state().find.matches.len(), 2);
    assert!(h.state().find.matches.iter().all(|m| m.start == m.end));
    cmd(&h, Cmd::ReplaceAll);
    h.frames(1);
    assert_eq!(active_text(&h), "> one\n> two");

    // Replace One steps through zero-length matches instead of sticking.
    let mut h = boot_with_text("regex_step.txt", "a\nb");
    cmd(&h, Cmd::Replace);
    h.frames(2);
    set_find(&h, "^", "// ", opts);
    h.frames(2);
    cmd(&h, Cmd::ReplaceOne);
    h.frames(1);
    assert_eq!(
        active_text(&h),
        "a\nb",
        "first Replace One selects the match"
    );
    cmd(&h, Cmd::ReplaceOne);
    h.frames(1);
    assert_eq!(active_text(&h), "// a\nb");
    cmd(&h, Cmd::ReplaceOne);
    h.frames(1);
    assert_eq!(active_text(&h), "// a\n// b");

    // `\n` / `\t` escapes and capture groups expand in regex replacements.
    let mut h = boot_with_text("regex_esc.txt", "foo bar");
    cmd(&h, Cmd::Replace);
    h.frames(2);
    set_find(&h, r"(\w+)", r"<$1>\n", opts);
    h.frames(2);
    cmd(&h, Cmd::ReplaceAll);
    h.frames(1);
    assert_eq!(active_text(&h), "<foo>\n <bar>\n");

    // Alt+R toggles regex mode from the Find bar.
    let mut h = boot_with_text("regex_key.txt", "a1 b22");
    cmd(&h, Cmd::Find);
    h.frames(2);
    assert!(!h.state().find.opts.regex);
    h.press_key(Key::R, Modifiers::ALT, None);
    h.frames(2);
    assert!(h.state().find.opts.regex);
    h.press_key(Key::R, Modifiers::ALT, None);
    h.frames(2);
    assert!(!h.state().find.opts.regex);
}

#[test]
fn goto_line_overlay_jumps_to_line() {
    let mut h = boot_with_text("goto.txt", "one\ntwo\nthree\nfour\nfive");
    h.press_key(Key::G, Modifiers::COMMAND, None);
    h.frames(2);
    assert!(h.local.goto.is_some());
    h.type_text("4");
    h.press_key(Key::Enter, Modifiers::NONE, None);
    h.frames(2);
    assert!(h.local.goto.is_none());
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.doc.line_col(tab.doc.cursor), (3, 0));
    }

    // Escape cancels the overlay without moving the cursor.
    h.press_key(Key::G, Modifiers::COMMAND, None);
    h.frames(2);
    assert!(h.local.goto.is_some());
    h.press_key(Key::Escape, Modifiers::NONE, None);
    h.frames(2);
    assert!(h.local.goto.is_none());
    assert_eq!(cursor(&h), 14);
}

#[test]
fn command_palette_filters_and_runs_commands() {
    let mut h = boot_with_text("palette.txt", "hello");
    h.press_key(Key::P, Modifiers::COMMAND | Modifiers::SHIFT, None);
    h.frames(2);
    assert!(h.local.palette_ui.is_some());
    h.type_text("toggle minimap");
    h.frames(2);
    assert_eq!(h.local.palette_ui.as_ref().unwrap().query, "toggle minimap");
    let before = h.state().settings.show_minimap;
    h.press_key(Key::Enter, Modifiers::NONE, None);
    h.frames(2);
    assert!(h.local.palette_ui.is_none());
    assert_eq!(
        h.state().settings.show_minimap,
        !before,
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
    assert!(h.local.palette_ui.is_some());
    h.press_key(Key::Escape, Modifiers::NONE, None);
    h.frames(2);
    assert!(h.local.palette_ui.is_none());
}

#[test]
fn toolbar_and_menu_local_commands_open_overlays() {
    // Menus, the toolbar palette icon and the title-bar settings icon queue
    // `Action::Cmd(...)`; those UI-local commands must open the overlay instead of
    // being dropped by the engine.
    let mut h = boot_with_text("local_cmds.txt", "hello");
    assert!(h.local.palette_ui.is_none());
    // Real click on the toolbar palette icon (last icon in the toolbar row).
    h.click(468.0, 56.0);
    h.frames(2);
    assert!(
        h.local.palette_ui.is_some(),
        "clicking the toolbar palette icon must open the palette"
    );
    h.click(468.0, 56.0);
    h.frames(2);
    assert!(
        h.local.palette_ui.is_none(),
        "clicking the toolbar palette icon again must close it"
    );
    // This is exactly what the toolbar palette icon / Tools menu queues.
    h.local.pending.push(Action::Cmd(Cmd::CommandPalette));
    h.frames(2);
    assert!(
        h.local.palette_ui.is_some(),
        "CommandPalette from a menu/icon must open the palette"
    );
    // While open, the same command toggles it closed again.
    h.local.pending.push(Action::Cmd(Cmd::CommandPalette));
    h.frames(2);
    assert!(h.local.palette_ui.is_none());

    h.local.pending.push(Action::Cmd(Cmd::OpenSettings));
    h.frames(2);
    assert!(
        !matches!(h.local.modal, notepadrs::app::Modal::None),
        "OpenSettings from a menu/icon must open the settings modal"
    );
    h.press_key(Key::Escape, Modifiers::NONE, None);
    h.frames(2);
    assert!(matches!(h.local.modal, notepadrs::app::Modal::None));
}

#[test]
fn markdown_preview_toggles_and_parses_active_document() {
    init_env();
    let mut h = Headless::new(Palette::daylight(), 1280, 800);
    h.frames(2);
    let md = "# Title\n\nSome **bold** text\n\n- item one\n- item two\n";
    h.add_text_document("preview.md", md, None);
    h.frames(3);
    assert!(is_markdown_preview_available(&h));
    h.local
        .pending
        .push(Action::Cmd(Cmd::ToggleMarkdownPreview));
    h.frames(2);
    assert!(h.local.markdown_preview, "preview pane should be enabled");
    assert!(
        h.local.md_cache.is_loaded(),
        "preview should parse the document"
    );
    let blocks = &h.local.md_cache.blocks;
    assert!(matches!(
        blocks.first(),
        Some(notepadrs::ui::markdown::Block::Heading { level: 1, .. })
    ));
    assert!(blocks.iter().any(
        |b| matches!(b, notepadrs::ui::markdown::Block::List { items, .. } if items.len() == 2)
    ));
    // Toggling again turns the pane off and the editor goes back to full width.
    h.local
        .pending
        .push(Action::Cmd(Cmd::ToggleMarkdownPreview));
    h.frames(2);
    assert!(!h.local.markdown_preview);

    // Non-Markdown documents keep the preview pane closed even if the flag is on.
    h.add_text_document("code.rs", "fn main() {}\n", None);
    h.frames(3);
    h.local.markdown_preview = true;
    h.frames(2);
    assert!(h.local.md_cache.is_loaded());
    let before = h.local.md_cache.blocks.len();
    h.add_text_document("other.txt", "plain", None);
    h.frames(2);
    // Cache is not recomputed for non-markdown tabs.
    assert_eq!(h.local.md_cache.blocks.len(), before);
}

fn is_markdown_preview_available(h: &Headless) -> bool {
    h.state()
        .active_tab()
        .is_some_and(|t| t.language.eq_ignore_ascii_case("markdown"))
}

#[test]
fn search_results_window_lists_matches_and_click_jumps() {
    let mut h = boot_with_text("search.txt", "alpha\nbeta alpha\ngamma\nalpha end\n");
    set_find(
        &h,
        "alpha",
        "",
        notepadrs::core::search::SearchOptions::default(),
    );
    h.frames(2);
    assert_eq!(h.state().find.matches.len(), 3);
    h.local.find_results_open = true;
    h.frames(2);
    assert!(h.local.find_results_open, "results window stays open");
    // Selecting the third match (as a row click queues `SelectFindMatch`) jumps there.
    h.local.pending.push(Action::Cmd(Cmd::SelectFindMatch(2)));
    h.frames(2);
    let text = active_text(&h);
    let (s, e) = selection(&h).expect("match should be selected");
    assert_eq!(&text[s..e], "alpha");
    assert_eq!(cursor(&h), e);
    assert_eq!(h.state().find.current, Some(2));
    assert!(h.state().find.open);

    // Selecting the middle match on line 2 moves the caret to that line.
    h.local.pending.push(Action::Cmd(Cmd::SelectFindMatch(1)));
    h.frames(2);
    let (s, e) = selection(&h).unwrap();
    assert_eq!(&text[s..e], "alpha");
    assert_eq!(h.state().find.current, Some(1));
    assert!(s >= 6, "second match must be on the second line");
}

fn drag(h: &mut Headless, from: egui::Pos2, to: egui::Pos2) {
    h.frame(vec![Event::PointerMoved(from)]);
    h.frame(vec![Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    for step in 1..=6 {
        let t = step as f32 / 6.0;
        h.frame(vec![Event::PointerMoved(from + (to - from) * t)]);
    }
    h.frame(vec![Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    h.frames(2);
}

#[test]
fn scrollbar_hover_and_drag_show_default_pointer() {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    let text = (0..200)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    h.add_text_document("long.txt", &text, None);
    h.frames(4);
    let (rect, _, _, _) = editor_metrics(&h);
    // Default settings show the minimap, so the 9px scrollbar strip sits directly
    // left of the 84px minimap.
    let scrollbar_x = rect.right() - 84.0 - 4.5;
    let mid_y = rect.center().y;

    h.frame(vec![Event::PointerMoved(pos2(scrollbar_x, mid_y))]);
    h.frames(1);
    assert_eq!(h.last_cursor_icon, egui::CursorIcon::Default);

    // Over the text area the I-beam caret cursor is unchanged.
    h.frame(vec![Event::PointerMoved(pos2(rect.left() + 120.0, mid_y))]);
    h.frames(1);
    assert_eq!(h.last_cursor_icon, egui::CursorIcon::Text);

    // Dragging keeps the pointer even after the cursor leaves the scrollbar strip.
    h.frame(vec![Event::PointerMoved(pos2(scrollbar_x, mid_y))]);
    h.frame(vec![Event::PointerButton {
        pos: pos2(scrollbar_x, mid_y),
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    h.frame(vec![Event::PointerMoved(pos2(rect.left() + 120.0, mid_y))]);
    assert_eq!(h.last_cursor_icon, egui::CursorIcon::Default);
    assert_eq!(
        selection(&h),
        None,
        "dragging the vertical scrollbar must not select text"
    );
    h.frame(vec![Event::PointerButton {
        pos: pos2(rect.left() + 120.0, mid_y),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    h.frames(1);
    assert_eq!(h.last_cursor_icon, egui::CursorIcon::Text);
    assert_eq!(selection(&h), None);
    // Right-clicking the scrollbar strip does not open the editor context menu.
    let popup_id = notepadrs::editor::editor_canvas_id().with("popup");
    right_click(&mut h, pos2(scrollbar_x, mid_y));
    assert!(!egui::Popup::is_id_open(&h.ctx, popup_id));
}

#[test]
fn dragging_scrollbar_thumb_does_not_jump_or_select() {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    let text = (0..200)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    h.add_text_document("long.txt", &text, None);
    h.frames(4);
    let (rect, _, _, _) = editor_metrics(&h);
    let scrollbar_x = rect.right() - 84.0 - 4.5;
    let grab_y = rect.top() + 40.0;

    // Pressing the thumb must not jump the viewport to centre on the pointer.
    h.frame(vec![Event::PointerMoved(pos2(scrollbar_x, grab_y))]);
    h.frame(vec![Event::PointerButton {
        pos: pos2(scrollbar_x, grab_y),
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    h.frames(1);
    let scroll_after_press = {
        let st = h.state();
        let tab = st.active_tab().expect("active tab");
        h.local.views.get(&tab.id).expect("view slot").view.scroll_y
    };
    assert_eq!(scroll_after_press, 0.0, "grabbing the thumb must not jump");

    // Dragging down scrolls without placing the caret or selecting text.
    h.frame(vec![Event::PointerMoved(pos2(scrollbar_x, grab_y + 80.0))]);
    h.frame(vec![Event::PointerButton {
        pos: pos2(scrollbar_x, grab_y + 80.0),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    h.frames(2);
    {
        let st = h.state();
        let tab = st.active_tab().expect("active tab");
        let scroll_y = h.local.views.get(&tab.id).expect("view slot").view.scroll_y;
        assert!(scroll_y > 0.0, "dragging the thumb scrolls the view");
        assert_eq!(tab.doc.cursor, 0, "caret stays put");
        assert_eq!(tab.doc.selection(), None, "no text selection");
    }
}

#[test]
fn ime_is_enabled_and_commits_chinese_text() {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    h.add_text_document("ime.txt", "", None);
    h.frames(3);
    let ime = h
        .last_ime
        .expect("focused editor canvas must request IME activation");
    assert!(ime.rect.width() > 100.0, "IME rect should cover the editor");
    // Pre-edit updates must not insert anything until the IME commits.
    h.frame(vec![Event::Ime(egui::ImeEvent::Preedit {
        text: "ni".into(),
        active_range_chars: None,
    })]);
    h.frames(1);
    assert_eq!(active_text(&h), "");
    h.frame(vec![Event::Ime(egui::ImeEvent::Commit("你好".into()))]);
    h.frames(1);
    assert_eq!(active_text(&h), "你好");
}

#[test]
fn replace_in_files_rewrites_folder_and_reloads_clean_tabs() {
    init_env();
    let dir = work_dir().join("rif");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let a = dir.join("a.txt");
    std::fs::write(&a, "alpha beta\nbeta again\n").unwrap();
    std::fs::write(dir.join("sub/b.txt"), "no hit\nbeta\n").unwrap();
    std::fs::write(dir.join("skip.md"), "beta\n").unwrap();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    assert!(h.open_path(&a));
    h.frames(3);
    // Open the Find in Files dialog and drive Replace in Files through the engine.
    h.local.pending.push(Action::Cmd(Cmd::FindInFiles));
    h.frames(2);
    assert!(h.local.fif.open);
    h.act(Action::ReplaceFilesRun {
        query: "beta".into(),
        replacement: "gamma".into(),
        folder: dir.to_string_lossy().to_string(),
        include: "txt".into(),
        regex: false,
        case_sensitive: false,
        whole_word: false,
    });
    for _ in 0..300 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.engine.sync();
        if !h.state().find_files.scanning {
            break;
        }
    }
    assert!(!h.state().find_files.scanning, "replace should finish");
    assert_eq!(
        std::fs::read_to_string(&a).unwrap(),
        "alpha gamma\ngamma again\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("sub/b.txt")).unwrap(),
        "no hit\ngamma\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("skip.md")).unwrap(),
        "beta\n"
    );
    // A clean open tab is reloaded from disk after the folder replace.
    assert_eq!(active_text(&h), "alpha gamma\ngamma again\n");
    let status = h.state().find_files.status.clone().unwrap_or_default();
    assert!(
        status.contains("3 occurrence") && status.contains("2 file"),
        "unexpected status: {status}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dialogs_have_self_drawn_draggable_resizable_chrome() {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    h.add_text_document("dialog.txt", "hello\n", None);
    h.frames(2);
    h.local.pending.push(Action::Cmd(Cmd::OpenSettings));
    h.frames(4);
    let id = egui::Id::new("settings_window");
    let r0 = h
        .ctx
        .memory(|m| m.area_rect(id))
        .expect("settings dialog must be visible");
    // Dragging the self-drawn header moves the dialog (it is not anchored).
    let from = pos2(r0.left() + 80.0, r0.top() + 12.0);
    let to = pos2(from.x + 90.0, from.y + 50.0);
    drag(&mut h, from, to);
    let r1 = h
        .ctx
        .memory(|m| m.area_rect(id))
        .expect("settings dialog after drag");
    assert!(
        (r1.left() - (r0.left() + 90.0)).abs() < 4.0,
        "header drag should move the dialog horizontally: {r0:?} -> {r1:?}"
    );
    assert!(
        (r1.top() - (r0.top() + 50.0)).abs() < 4.0,
        "header drag should move the dialog vertically: {r0:?} -> {r1:?}"
    );
    // Dragging the bottom-right corner resizes the dialog.
    let corner = pos2(r1.right() - 2.0, r1.bottom() - 2.0);
    drag(&mut h, corner, pos2(corner.x - 70.0, corner.y - 60.0));
    let r2 = h
        .ctx
        .memory(|m| m.area_rect(id))
        .expect("settings dialog after resize");
    assert!(
        r2.width() < r1.width() - 20.0,
        "corner drag should shrink the dialog: {r1:?} -> {r2:?}"
    );
    assert!(
        r2.height() < r1.height() - 20.0,
        "corner drag should shrink the dialog: {r1:?} -> {r2:?}"
    );
    // The self-drawn header close button (standard style: 46 px slot). It follows the
    // platform button layout: right side on Windows/Linux, left side on macOS.
    let close_x = if h
        .local
        .chrome
        .left
        .contains(&notepadrs::core::window_chrome::WindowButton::Close)
        || h.local.chrome.right.is_empty()
    {
        r2.left() + 23.0
    } else {
        r2.right() - 23.0
    };
    h.click(close_x, r2.top() + 17.0);
    h.frames(2);
    assert!(
        matches!(h.local.modal, notepadrs::app::Modal::None),
        "header close button must close the dialog"
    );
}

#[test]
fn dialog_close_button_follows_gnome_traffic_lights() {
    use notepadrs::core::window_chrome::{ButtonLayout, WindowButtonStyle};
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.local.button_style = WindowButtonStyle::TrafficLights;
    h.local.chrome = ButtonLayout::parse("close,minimize,maximize:");
    let key = h.state().settings.button_layout.clone();
    h.local.chrome_key = key;
    h.frames(2);
    h.add_text_document("dialog.txt", "hello\n", None);
    h.frames(2);
    h.local.pending.push(Action::Cmd(Cmd::FindInFiles));
    h.frames(4);
    assert!(h.local.fif.open, "Find in Files dialog must open");
    let id = egui::Id::new("find_files_window");
    let r = h
        .ctx
        .memory(|m| m.area_rect(id))
        .expect("find in files dialog rect");
    // GNOME's left-side layout with Chrome-style round controls: close occupies the
    // compact slot on the left of the header, centred horizontally in that slot.
    let half = WindowButtonStyle::TrafficLights.slot_width() / 2.0;
    h.click(r.left() + half, r.top() + 17.0);
    h.frames(2);
    assert!(
        !h.local.fif.open,
        "traffic-light close circle must close the dialog"
    );
}

#[test]
fn mouse_click_double_and_triple_click_selection() {
    let mut h = boot_with_text("mouse.txt", "hello world\nsecond line\nthird");
    let text = "hello world\nsecond line\nthird";
    let (rect, text_x0, line_h, char_w) = editor_metrics(&h);
    assert!(line_h > 8.0 && char_w > 3.0);
    let x = text_x0 + 3.2 * char_w;
    let y = rect.top() + 1.5 * line_h;

    // Single click places the caret at line 1, around column 3.
    h.click(x, y);
    h.frames(1);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.doc.line_col(tab.doc.cursor).0, 1);
        let col = tab.doc.line_col(tab.doc.cursor).1;
        assert!((2..=4).contains(&col), "col {col}");
    }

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
        .state()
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
    let (rect, text_x0, line_h, char_w) = editor_metrics(&h);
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
        .state()
        .active_tab()
        .unwrap()
        .doc
        .rope
        .slice(sel.0..sel.1)
        .to_string();
    assert_eq!(selected, "hello world\nsecond");
}

#[test]
fn editor_right_click_context_menu_keeps_selection_and_copies() {
    let mut h = boot_with_text("ctx.txt", "hello world\nsecond line\nthird");
    let text = "hello world\nsecond line\nthird";
    let (rect, text_x0, line_h, char_w) = editor_metrics(&h);
    let x = text_x0 + 3.2 * char_w;
    let y = rect.top() + 1.5 * line_h;

    // Double-click selects the word "second".
    h.click(x, y);
    h.frames(1);
    h.click(x, y);
    h.frames(1);
    let sel = selection(&h).expect("double click selects a word");
    assert_eq!(&text[sel.0..sel.1], "second");

    let popup_id = notepadrs::editor::editor_canvas_id().with("popup");
    assert!(!egui::Popup::is_id_open(&h.ctx, popup_id));
    right_click(&mut h, pos2(x, y));
    h.frames(1);
    assert_eq!(
        selection(&h),
        Some(sel),
        "right-clicking inside the selection must keep it"
    );
    assert!(
        egui::Popup::is_id_open(&h.ctx, popup_id),
        "right click opens the editor context menu"
    );
    click_context_item(&mut h, popup_id, 1);
    assert!(
        h.copied_texts.iter().any(|t| t == "second"),
        "Copy must place the selected text on the clipboard"
    );

    // Reopen on the same selection and delete it.
    right_click(&mut h, pos2(x, y));
    h.frames(1);
    click_context_item(&mut h, popup_id, 3); // Delete
    h.frames(1);
    assert_eq!(active_text(&h), "hello world\n line\nthird");
}

#[test]
fn drag_and_drop_opens_files_and_folders() {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    assert!(h.state().tabs.is_empty(), "starts on the welcome screen");

    // Simulate dragging a file over the window: overlay appears, nothing opens yet.
    let rust_file = samples().join("rust_demo.rs");
    h.hover_paths(std::slice::from_ref(&rust_file));
    h.frames(2);
    assert!(h.state().tabs.is_empty());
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
    {
        let st = h.state();
        assert_eq!(st.tabs.len(), 1);
        let tab = st.tabs.first().unwrap();
        assert_eq!(tab.doc.display_name, "rust_demo.rs");
        assert_eq!(tab.language, "Rust");
        assert!(tab.doc.len_lines() > 50);
    }

    // Drag-and-drop a second file → opens in a second tab and becomes active.
    let notes = samples().join("notes.md");
    h.drop_path(&notes);
    h.frames(3);
    {
        let st = h.state();
        assert_eq!(st.tabs.len(), 2);
        assert_eq!(st.active, 1);
        assert_eq!(st.active_tab().unwrap().doc.display_name, "notes.md");
        assert_eq!(st.active_tab().unwrap().language, "Markdown");
    }

    // Dropping a folder opens it in the explorer sidebar.
    h.drop_path(samples());
    h.frames(3);
    {
        let st = h.state();
        assert_eq!(st.sidebar_root.as_deref(), Some(samples().as_path()));
        assert!(st.settings.sidebar_visible);
        assert_eq!(
            st.tabs.len(),
            2,
            "dropping a folder must not open extra tabs"
        );
    }

    // Dropping a file while the find bar has focus still opens it.
    cmd(&h, Cmd::Find);
    h.frames(2);
    h.drop_path(samples().join("data.json"));
    h.frames(3);
    {
        let st = h.state();
        assert_eq!(st.tabs.len(), 3);
        assert_eq!(st.active_tab().unwrap().doc.display_name, "data.json");
    }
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
    assert_eq!(h.state().tabs.len(), 1);
    assert!(!h.state().active_tab().unwrap().doc.dirty);

    // Edit via typing, then save with Ctrl+S: the file on disk is updated.
    h.type_text(">> ");
    assert_eq!(active_text(&h), ">> original text\n");
    assert!(h.state().active_tab().unwrap().doc.dirty);
    assert!(h.state().window_title().starts_with('●'));
    h.press_key(Key::S, Modifiers::COMMAND, None);
    h.frames(2);
    assert!(!h.state().active_tab().unwrap().doc.dirty);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        ">> original text\n"
    );
    assert!(!h.state().window_title().starts_with('●'));

    // Edit again without saving, then reload from disk → unsaved change is discarded.
    h.type_text("draft ");
    assert_eq!(active_text(&h), ">> draft original text\n");
    cmd(&h, Cmd::ReloadFromDisk);
    h.frames(2);
    assert_eq!(active_text(&h), ">> original text\n");
    assert!(!h.state().active_tab().unwrap().doc.dirty);

    // Closing a dirty tab asks for confirmation instead of closing immediately.
    h.type_text("x");
    h.press_key(Key::W, Modifiers::COMMAND, None);
    h.frames(2);
    assert_eq!(h.state().close_confirm, Some(CloseTarget::Tab(0)));
    assert_eq!(h.state().tabs.len(), 1);
    // Discard → tab closes.
    h.act(Action::ConfirmDiscardAndClose);
    h.frames(2);
    assert!(h.state().tabs.is_empty());
    assert_eq!(h.state().close_confirm, None);

    // Quit with a dirty document opens the quit confirmation.
    cmd(&h, Cmd::NewFile);
    h.frames(2);
    h.type_text("unsaved");
    h.press_key(Key::Q, Modifiers::COMMAND, None);
    h.frames(2);
    assert_eq!(h.state().close_confirm, Some(CloseTarget::Quit));
    assert!(!h.state().exit_requested);
    h.act(Action::ConfirmDiscardAndClose);
    assert!(h.state().exit_requested);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn arrow_keys_move_caret_and_extend_selection() {
    let mut h = boot_with_text("arrows.txt", "abc\ndef\nghi");
    // Ctrl+End / Ctrl+Home.
    h.press_key(Key::End, Modifiers::COMMAND, None);
    assert_eq!(cursor(&h), 11);
    h.press_key(Key::Home, Modifiers::COMMAND, None);
    assert_eq!(cursor(&h), 0);

    // Plain arrows move the caret without selecting.
    h.press_key(Key::ArrowRight, Modifiers::NONE, None);
    assert_eq!(cursor(&h), 1);
    assert_eq!(selection(&h), None);
    h.press_key(Key::ArrowRight, Modifiers::NONE, None);
    assert_eq!(cursor(&h), 2);

    // Shift+Arrow extends the selection.
    h.press_key(Key::ArrowLeft, Modifiers::SHIFT, None);
    assert_eq!(selection(&h), Some((1, 2)));

    // Plain ArrowDown collapses selection and keeps the goal column.
    h.press_key(Key::ArrowDown, Modifiers::NONE, None);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.doc.line_col(tab.doc.cursor), (1, 1));
    }
    assert_eq!(selection(&h), None);

    // Ctrl+Left jumps word by word.
    h.press_key(Key::End, Modifiers::COMMAND, None);
    h.type_text(" word two");
    assert_eq!(active_text(&h), "abc\ndef\nghi word two");
    h.press_key(Key::ArrowLeft, Modifiers::COMMAND, None);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.doc.line_col(tab.doc.cursor), (2, 9));
    }

    // Shift+ArrowDown extends across lines.
    h.press_key(Key::Home, Modifiers::COMMAND, None);
    h.press_key(Key::ArrowDown, Modifiers::SHIFT, None);
    assert_eq!(
        selection(&h),
        Some((0, 4)),
        "Shift+Down selects from (0,0) to (1,0)"
    );
    assert_eq!(h.state().active_tab().unwrap().doc.selected_text(), "abc\n");
}

#[test]
fn line_operations_and_comment_toggle() {
    let mut h = boot_with_text("ops.rs", "fn main() {\n    let a = 1;\n}\n");
    // Cursor on line 1 (0-based); duplicate it.
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        tab.doc.cursor = tab.doc.line_start(1);
        tab.doc.break_coalescing();
    });
    h.frames(1);
    h.press_key(Key::D, Modifiers::COMMAND, None);
    h.frames(1);
    assert_eq!(
        active_text(&h),
        "fn main() {\n    let a = 1;\n    let a = 1;\n}\n"
    );
    // Toggle comment on the two duplicated lines.
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        let start = tab.doc.line_start(1);
        let end = tab.doc.line_end(2);
        tab.doc.anchor = Some(start);
        tab.doc.cursor = end;
    });
    h.frames(1);
    h.press_key(Key::Slash, Modifiers::COMMAND, None);
    h.frames(1);
    assert_eq!(
        active_text(&h),
        "fn main() {\n    // let a = 1;\n    // let a = 1;\n}\n"
    );
    // Alt+Up moves the commented block up one line (above `fn main() {`).
    h.press_key(Key::ArrowUp, Modifiers::ALT, None);
    h.frames(1);
    let text = active_text(&h);
    assert!(
        text.starts_with("    // let a = 1;\n    // let a = 1;\nfn main() {\n"),
        "{text:?}"
    );
}

fn scroll_x(h: &Headless) -> f32 {
    let st = h.state();
    let tab = st.active_tab().expect("active tab");
    h.local.views.get(&tab.id).expect("view slot").view.scroll_x
}

fn right_click(h: &mut Headless, pos: egui::Pos2) {
    h.frame(vec![Event::PointerMoved(pos)]);
    h.frame(vec![Event::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    h.frame(vec![Event::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    h.frames(2);
}

#[test]
fn horizontal_scrollbar_scrolls_overflowing_lines() {
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    let long = "x".repeat(900);
    h.add_text_document("long.txt", &format!("{long}\nshort line"), None);
    h.frames(4);
    let (rect, _, _, _) = editor_metrics(&h);
    assert_eq!(scroll_x(&h), 0.0);

    // The horizontal scrollbar lives in the strip along the bottom of the editor
    // (left of the minimap and vertical scrollbar).
    let bar_y = rect.bottom() - 4.0;
    let bar_left = rect.left() + 90.0;
    let bar_right = rect.right() - 84.0 - 9.0 - 20.0;
    h.frame(vec![Event::PointerMoved(pos2(rect.left() + 400.0, bar_y))]);
    h.frames(1);
    assert_eq!(h.last_cursor_icon, egui::CursorIcon::Default);

    // Clicking near the right end jumps horizontally towards the end of the line
    // without moving the caret (it stays at the start of the document).
    h.click(bar_right, bar_y);
    h.frames(2);
    let sx = scroll_x(&h);
    assert!(
        sx > 200.0,
        "clicking the right side should scroll right, got {sx}"
    );
    assert_eq!(cursor(&h), 0);

    // Clicking near the left end scrolls back to the beginning.
    h.click(bar_left, bar_y);
    h.frames(2);
    assert_eq!(scroll_x(&h), 0.0);

    // Dragging across the track also scrolls horizontally.
    drag(&mut h, pos2(bar_left, bar_y), pos2(bar_right, bar_y));
    h.frames(2);
    assert!(
        scroll_x(&h) > 200.0,
        "dragging the horizontal scrollbar should scroll, got {}",
        scroll_x(&h)
    );

    // Enabling word wrap removes horizontal scrolling entirely.
    cmd(&h, Cmd::ToggleWordWrap);
    h.frames(3);
    assert_eq!(scroll_x(&h), 0.0);
    h.click(bar_right, bar_y);
    h.frames(2);
    assert_eq!(scroll_x(&h), 0.0);
}

#[test]
fn tab_context_menu_copies_path() {
    init_env();
    let dir = work_dir().join("copy_path");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("copy_target.txt");
    std::fs::write(&path, "hello\n").unwrap();

    let mut h = Headless::new(Palette::midnight(), 1280, 800);
    h.frames(2);
    assert!(h.open_path(&path));
    h.frames(4);

    // Right-click the first tab in the tab bar (below title bar 38 + toolbar ~36).
    let tab = pos2(60.0, 95.0);
    right_click(&mut h, tab);
    assert!(h.copied_texts.is_empty());
    // The context menu opens at the pointer; "Copy Path" is the first item.
    h.click(tab.x + 30.0, tab.y + 16.0);
    h.frames(2);
    assert_eq!(
        h.copied_texts.last().map(String::as_str),
        Some(path.display().to_string().as_str())
    );
    let _ = std::fs::remove_dir_all(&dir);
}
