//! End-to-end tests for advanced editing features on the engine/UI architecture:
//! text tools, bookmarks, hex mode, Find in Files, encodings, fonts, block selection,
//! multi-caret, code folding, printing and the self-drawn title bar.

use egui::{Key, Modifiers};
use notepadrs::app::{Action, Cmd};
use notepadrs::core::document::{CaseMode, Encoding};
use notepadrs::core::ops::EditorOp;
use notepadrs::core::print::{self, PrintOptions};
use notepadrs::core::theme::Palette;
use notepadrs::core::window_chrome::ButtonLayout;
use notepadrs::headless::Headless;
use std::path::PathBuf;
use std::sync::Once;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn init_env() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("notepadrs_cfg_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // SAFETY: init runs once in a Once before tests use the config directory.
        unsafe { std::env::set_var("NOTEPADRS_CONFIG_DIR", &dir) };
    });
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "notepadrs_test_{tag}_{}_{}",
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
    h.add_text_document(name, text, None);
    h.frames(3);
    h
}

fn text_of(h: &Headless) -> String {
    h.active_text()
}

fn run(h: &Headless, cmd: Cmd) {
    h.act(Action::Cmd(cmd));
}

fn ops(h: &Headless, ops: Vec<EditorOp>) {
    h.act(Action::Ops(ops));
}

#[test]
fn sort_and_case_commands() {
    let mut h = app_with("sort.txt", "pear\napple\nbanana\n");
    run(
        &h,
        Cmd::SortLines {
            ascending: true,
            ignore_case: false,
            unique: false,
        },
    );
    assert_eq!(text_of(&h), "apple\nbanana\npear\n");
    h.frames(1);
    h.press_key(Key::A, Modifiers::COMMAND, None);
    run(&h, Cmd::ChangeCase(CaseMode::Upper));
    assert_eq!(text_of(&h), "APPLE\nBANANA\nPEAR\n");
    run(&h, Cmd::Undo);
    assert_eq!(text_of(&h), "apple\nbanana\npear\n");
}

#[test]
fn tabs_spaces_and_encoding_commands() {
    let h = app_with("tabs.txt", "\tx\n  \ty\n");
    h.with_state(|s| s.settings.tab_width = 4);
    run(&h, Cmd::ConvertTabsToSpaces);
    assert_eq!(text_of(&h), "    x\n    y\n");
    run(&h, Cmd::ConvertSpacesToTabs);
    assert_eq!(text_of(&h), "\tx\n\ty\n");
    run(&h, Cmd::SetEncoding(Encoding::Utf16Le));
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.doc.encoding, Encoding::Utf16Le);
        assert!(tab.doc.dirty);
    }
}

#[test]
fn gbk_auto_detection_and_manual_encoding_reload() {
    init_env();
    let dir = temp_dir("enc");
    let path = dir.join("chinese_gbk.txt");
    let text = "中文编码测试：GBK 自动识别\r\n第二行内容\r\n";
    let (bytes, _, had_errors) = encoding_rs::GBK.encode(text);
    assert!(!had_errors);
    std::fs::write(&path, &bytes).unwrap();

    let mut h = Headless::new(Palette::midnight(), 1280, 820);
    h.frames(2);
    assert!(h.open_path(&path));
    h.frames(2);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert!(
            matches!(tab.doc.encoding, Encoding::Gbk | Encoding::Gb18030),
            "detected {:?}",
            tab.doc.encoding
        );
        assert_eq!(tab.doc.text(), "中文编码测试：GBK 自动识别\n第二行内容\n");
    }
    // Manual re-decode with a different encoding: "Reload as Windows-1252".
    run(&h, Cmd::ReloadEncoding(Encoding::Windows1252));
    h.frames(1);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.doc.encoding, Encoding::Windows1252);
        assert!(!tab.doc.text().contains("中文编码测试"));
    }
    // Back to GBK → original text again.
    run(&h, Cmd::ReloadEncoding(Encoding::Gbk));
    h.frames(1);
    assert_eq!(h.active_text(), "中文编码测试：GBK 自动识别\n第二行内容\n");
    // Menus expose the full encoding list.
    assert!(Encoding::all().contains(&Encoding::Utf16Be));
    assert!(Encoding::all().contains(&Encoding::Gb18030));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn font_switching_reinstalls_families() {
    init_env();
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 820);
    h.frames(2);
    let (ui_fams, mono_fams) = notepadrs::core::fonts::list_families();
    if !mono_fams.is_empty() {
        let pick = mono_fams[0].clone();
        h.act(Action::ApplySettings(Box::new({
            let mut s = h.state().settings.clone();
            s.editor_font = Some(pick.clone());
            s
        })));
        h.frames(1);
        assert_eq!(
            h.state().settings.editor_font.as_deref(),
            Some(pick.as_str())
        );
        assert_eq!(h.state().fonts.mono.as_deref(), Some(pick.as_str()));
    }
    if !ui_fams.is_empty() {
        let pick = ui_fams[0].clone();
        h.act(Action::ApplySettings(Box::new({
            let mut s = h.state().settings.clone();
            s.ui_font = Some(pick.clone());
            s
        })));
        h.frames(1);
        assert_eq!(h.state().fonts.ui.as_deref(), Some(pick.as_str()));
    }
    // Invalid family falls back gracefully.
    h.act(Action::ApplySettings(Box::new({
        let mut s = h.state().settings.clone();
        s.editor_font = Some("No Such Font".into());
        s.ui_font = Some("No Such UI Font".into());
        s
    })));
    h.frames(1);
    assert!(h.state().fonts.mono.is_some());
}

#[test]
fn bookmarks_shortcuts_and_navigation() {
    let mut h = app_with("marks.txt", "line0\nline1\nline2\nline3\nline4\n");
    let ctrl = Modifiers::COMMAND;
    // Bookmark line 2 (index 1).
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        let p = tab.doc.line_start(1);
        tab.doc.move_cursor_to(p, false);
    });
    h.frames(1);
    h.press_key(Key::F2, ctrl, None);
    h.frames(1);
    assert_eq!(h.state().active_tab().unwrap().bookmarks, vec![1]);

    // Bookmark line 4 (index 3).
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        let p = tab.doc.line_start(3);
        tab.doc.move_cursor_to(p, false);
    });
    h.frames(1);
    h.press_key(Key::F2, ctrl, None);
    h.frames(1);
    assert_eq!(h.state().active_tab().unwrap().bookmarks, vec![1, 3]);

    // Go to the start, then F2 jumps to bookmarks; Shift+F2 goes back and wraps.
    h.press_key(Key::Home, ctrl, None);
    h.press_key(Key::F2, Modifiers::NONE, None);
    h.frames(1);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.doc.cursor, tab.doc.line_start(1));
    }
    h.press_key(Key::F2, Modifiers::NONE, None);
    h.frames(1);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.doc.cursor, tab.doc.line_start(3));
    }
    h.press_key(Key::F2, Modifiers::SHIFT, None);
    h.frames(1);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.doc.cursor, tab.doc.line_start(1));
    }
    // Ctrl+F2 on line 1 removes its bookmark.
    h.press_key(Key::F2, ctrl, None);
    h.frames(1);
    assert_eq!(h.state().active_tab().unwrap().bookmarks, vec![3]);
    run(&h, Cmd::ClearBookmarks);
    h.frames(1);
    assert!(h.state().active_tab().unwrap().bookmarks.is_empty());
}

#[test]
fn column_block_mode_commits_to_multi_caret_editing() {
    let mut h = app_with("block.txt", "abcdef\n123456\nABCDEF\n");
    // Drag a block from (line 0, col 1) to (line 2, col 3): "bc", "23", "BC".
    ops(
        &h,
        vec![
            EditorOp::Click {
                pos: 1,
                line: 0,
                col: 1,
                extend: false,
                count: 1,
                add_caret: false,
                block: true,
            },
            EditorOp::DragTo {
                pos: 19,
                line: 2,
                col: 3,
            },
            EditorOp::CommitBlock,
        ],
    );
    h.frames(1);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert!(tab.doc.block.is_none());
        assert_eq!(tab.doc.caret_count(), 3);
        assert_eq!(tab.doc.extra_carets, vec![3, 10]);
        assert_eq!(tab.doc.line_col(tab.doc.cursor), (2, 3));
        assert_eq!(tab.doc.clipboard_text(), "bc\n23\nBC");
        // The selections are the exact per-line column ranges (paint joins them
        // into one continuous region, but the text operations keep the rectangle).
        assert_eq!(tab.doc.all_selections(), vec![(1, 3), (8, 10), (15, 17)]);
    }
    // Typing a column string replaces the selection on every line and keeps the
    // per-line carets, like Zed and Notepad++ multi-caret column editing.
    ops(
        &h,
        vec![
            EditorOp::InsertText("X".into()),
            EditorOp::InsertText("Y".into()),
        ],
    );
    h.frames(1);
    assert_eq!(text_of(&h), "aXYdef\n1XY456\nAXYDEF\n");
    assert_eq!(h.state().active_tab().unwrap().doc.caret_count(), 3);
    // Backspace deletes one character at every caret and keeps the column.
    ops(&h, vec![EditorOp::Backspace]);
    h.frames(1);
    assert_eq!(text_of(&h), "aXdef\n1X456\nAXDEF\n");
    // A new block selection deleted with Backspace removes the whole rectangle.
    ops(
        &h,
        vec![
            EditorOp::Click {
                pos: 0,
                line: 0,
                col: 0,
                extend: false,
                count: 1,
                add_caret: false,
                block: true,
            },
            EditorOp::DragTo {
                pos: 7,
                line: 1,
                col: 1,
            },
            EditorOp::CommitBlock,
            EditorOp::Backspace,
        ],
    );
    h.frames(1);
    assert_eq!(text_of(&h), "Xdef\nX456\nAXDEF\n");
}

#[test]
fn column_block_mode_arrows_and_home_end_move_all_carets() {
    let mut h = app_with("blockkeys.txt", "abcdef\n123456\nABCDEF\n");
    ops(
        &h,
        vec![
            EditorOp::Click {
                pos: 1,
                line: 0,
                col: 1,
                extend: false,
                count: 1,
                add_caret: false,
                block: true,
            },
            EditorOp::DragTo {
                pos: 19,
                line: 2,
                col: 3,
            },
            EditorOp::CommitBlock,
        ],
    );
    h.frames(1);
    // Left collapses every per-line selection to its start, leaving a caret
    // column on all three lines.
    h.press_key(Key::ArrowLeft, Modifiers::NONE, None);
    h.frames(1);
    {
        let st = h.state();
        let doc = &st.active_tab().unwrap().doc;
        assert!(doc.all_selections().is_empty());
        assert_eq!(doc.caret_count(), 3);
        assert_eq!(doc.line_col(doc.cursor), (2, 1));
        assert_eq!(doc.extra_carets, vec![1, 8]);
    }
    // The next Left moves the whole caret column left.
    h.press_key(Key::ArrowLeft, Modifiers::NONE, None);
    h.frames(1);
    {
        let st = h.state();
        let doc = &st.active_tab().unwrap().doc;
        assert_eq!(doc.line_col(doc.cursor), (2, 0));
        assert_eq!(doc.extra_carets, vec![0, 7]);
    }
    // Right moves the whole caret column right.
    h.press_key(Key::ArrowRight, Modifiers::NONE, None);
    h.frames(1);
    {
        let st = h.state();
        let doc = &st.active_tab().unwrap().doc;
        assert_eq!(doc.line_col(doc.cursor), (2, 1));
        assert_eq!(doc.extra_carets, vec![1, 8]);
    }
    // Home moves every caret to its line head.
    h.press_key(Key::Home, Modifiers::NONE, None);
    h.frames(1);
    {
        let st = h.state();
        let doc = &st.active_tab().unwrap().doc;
        assert_eq!(doc.line_col(doc.cursor), (2, 0));
        assert_eq!(doc.extra_carets, vec![0, 7]);
    }
    // End moves every caret to its own line tail.
    h.press_key(Key::End, Modifiers::NONE, None);
    h.frames(1);
    {
        let st = h.state();
        let doc = &st.active_tab().unwrap().doc;
        assert_eq!(doc.line_col(doc.cursor), (2, 6));
        assert_eq!(doc.extra_carets, vec![6, 13]);
    }

    // Home/End act per line when lines have different lengths.
    let mut h2 = app_with("blocktail.txt", "abc\nabcdef\nab\n");
    ops(
        &h2,
        vec![
            EditorOp::Click {
                pos: 0,
                line: 0,
                col: 0,
                extend: false,
                count: 1,
                add_caret: false,
                block: true,
            },
            EditorOp::DragTo {
                pos: 11,
                line: 2,
                col: 0,
            },
            EditorOp::CommitBlock,
        ],
    );
    h2.frames(1);
    h2.press_key(Key::End, Modifiers::NONE, None);
    h2.frames(1);
    {
        let st = h2.state();
        let doc = &st.active_tab().unwrap().doc;
        assert_eq!(doc.line_col(doc.cursor), (2, 2));
        assert_eq!(doc.extra_carets, vec![3, 10]);
    }
    h2.press_key(Key::Home, Modifiers::NONE, None);
    h2.frames(1);
    {
        let st = h2.state();
        let doc = &st.active_tab().unwrap().doc;
        assert_eq!(doc.line_col(doc.cursor), (2, 0));
        assert_eq!(doc.extra_carets, vec![0, 4]);
    }
}

#[test]
fn column_block_mode_shift_alt_mouse_drag() {
    use egui::{Event, PointerButton, Pos2};
    let drag = |h: &mut Headless, start: Pos2, end: Pos2, modifiers: Modifiers| {
        h.frame(vec![Event::ModifiersChanged(modifiers)]);
        h.frame(vec![Event::PointerMoved(start)]);
        h.frame(vec![Event::PointerButton {
            pos: start,
            button: PointerButton::Primary,
            pressed: true,
            modifiers,
        }]);
        h.frame(vec![Event::PointerMoved(end)]);
        h.frame(vec![Event::PointerButton {
            pos: end,
            button: PointerButton::Primary,
            pressed: false,
            modifiers,
        }]);
        h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
        h.frames(2);
    };

    // Shift+Alt held before pressing selects a column, which becomes multi-caret
    // state on release.
    let mut h = app_with("blockmouse.txt", "abcdef\n123456\nABCDEF\n");
    log_editor_rect(&mut h);
    let (rect, text_x0, line_h, char_w) = editor_metrics(&h);
    let start = Pos2::new(text_x0 + 1.2 * char_w, rect.top() + 0.5 * line_h);
    let end = Pos2::new(text_x0 + 3.2 * char_w, rect.top() + 2.5 * line_h);
    drag(&mut h, start, end, Modifiers::ALT | Modifiers::SHIFT);
    {
        let st = h.state();
        let doc = &st.active_tab().unwrap().doc;
        assert!(doc.block.is_none());
        assert_eq!(doc.caret_count(), 3);
        assert_eq!(doc.extra_carets, vec![3, 10]);
        assert_eq!(doc.clipboard_text(), "bc\n23\nBC");
    }
    // Arrow keys immediately move the resulting caret column.
    h.press_key(Key::ArrowLeft, Modifiers::NONE, None);
    h.frames(1);
    {
        let st = h.state();
        let doc = &st.active_tab().unwrap().doc;
        assert_eq!(doc.line_col(doc.cursor), (2, 1));
        assert_eq!(doc.extra_carets, vec![1, 8]);
        assert!(doc.all_selections().is_empty());
    }

    // Zed-style: pressing Shift+Alt while the mouse is already down switches
    // the in-progress drag to column selection, keeping the press corner.
    let mut h2 = app_with("blockmouse2.txt", "abcdef\n123456\nABCDEF\n");
    log_editor_rect(&mut h2);
    let (rect, text_x0, line_h, char_w) = editor_metrics(&h2);
    let start = Pos2::new(text_x0 + 1.2 * char_w, rect.top() + 0.5 * line_h);
    let mid = Pos2::new(text_x0 + 2.2 * char_w, rect.top() + 1.5 * line_h);
    let end = Pos2::new(text_x0 + 3.2 * char_w, rect.top() + 2.5 * line_h);
    h2.frame(vec![Event::PointerMoved(start)]);
    h2.frame(vec![Event::PointerButton {
        pos: start,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    h2.frame(vec![Event::PointerMoved(mid)]);
    h2.frame(vec![Event::ModifiersChanged(
        Modifiers::ALT | Modifiers::SHIFT,
    )]);
    h2.frame(vec![Event::PointerMoved(end)]);
    h2.frame(vec![Event::PointerButton {
        pos: end,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::ALT | Modifiers::SHIFT,
    }]);
    h2.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    h2.frames(2);
    {
        let st = h2.state();
        let doc = &st.active_tab().unwrap().doc;
        assert!(doc.block.is_none());
        assert_eq!(doc.caret_count(), 3);
        assert_eq!(doc.clipboard_text(), "bc\n23\nBC");
    }

    // Plain Alt+drag is no longer a column shortcut.
    let mut h3 = app_with("blockmouse3.txt", "abcdef\n123456\nABCDEF\n");
    log_editor_rect(&mut h3);
    let (rect, text_x0, line_h, char_w) = editor_metrics(&h3);
    let start = Pos2::new(text_x0 + 1.2 * char_w, rect.top() + 0.5 * line_h);
    let end = Pos2::new(text_x0 + 3.2 * char_w, rect.top() + 2.5 * line_h);
    drag(&mut h3, start, end, Modifiers::ALT);
    {
        let st = h3.state();
        let doc = &st.active_tab().unwrap().doc;
        assert!(doc.block.is_none());
        assert!(doc.extra_carets.is_empty());
        assert!(doc.selection().is_some());
    }
}

#[test]
fn multi_caret_typing_and_backspace() {
    let mut h = app_with("multi.txt", "alpha\nbeta\ngamma\n");
    // Primary caret at start of line 0, extra carets at start of lines 1 and 2.
    log_editor_rect(&mut h);
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        tab.doc.cursor = tab.doc.line_start(0);
        tab.doc.extra_carets = vec![tab.doc.line_start(1), tab.doc.line_start(2)];
    });
    ops(
        &h,
        vec![
            EditorOp::InsertText("> ".into()),
            EditorOp::InsertText("> ".into()),
        ],
    );
    h.frames(1);
    assert_eq!(text_of(&h), "> > alpha\n> > beta\n> > gamma\n");
    // Backspace at all three carets.
    ops(
        &h,
        vec![
            EditorOp::Backspace,
            EditorOp::Backspace,
            EditorOp::Backspace,
            EditorOp::Backspace,
        ],
    );
    h.frames(1);
    assert_eq!(text_of(&h), "alpha\nbeta\ngamma\n");
    ops(&h, vec![EditorOp::Escape]);
    h.frames(1);
    assert!(h.state().active_tab().unwrap().doc.extra_carets.is_empty());

    // Ctrl+click adds a caret through the real mouse path.
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        tab.doc.cursor = 0;
        tab.doc.extra_carets.clear();
    });
    let (rect, text_x0, line_h, char_w) = editor_metrics(&h);
    h.click_with(
        text_x0 + 0.2 * char_w,
        rect.top() + 1.5 * line_h,
        Modifiers::COMMAND,
    );
    h.frames(1);
    assert_eq!(h.state().active_tab().unwrap().doc.extra_carets.len(), 1);
}

#[test]
fn multi_caret_selection_move_and_commands() {
    let mut h = app_with("carets.txt", "one\ntwo\nthree\n");
    log_editor_rect(&mut h);
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        tab.doc.cursor = tab.doc.line_start(0) + 1;
        tab.doc.extra_carets.clear();
    });
    // Ctrl+Alt+Down adds carets below the outermost caret, keeping the column.
    h.press_key(Key::ArrowDown, Modifiers::COMMAND | Modifiers::ALT, None);
    h.press_key(Key::ArrowDown, Modifiers::COMMAND | Modifiers::ALT, None);
    h.frames(1);
    {
        let st = h.state();
        let doc = &st.active_tab().unwrap().doc;
        assert_eq!(doc.caret_count(), 3);
        assert_eq!(doc.cursor, 1);
        assert_eq!(doc.extra_carets, vec![5, 9]);
    }
    // Shift+Right extends a selection at every caret; typing replaces all of them.
    ops(
        &h,
        vec![EditorOp::MoveChar {
            dir: 1,
            extend: true,
        }],
    );
    h.frames(1);
    assert_eq!(
        h.state().active_tab().unwrap().doc.clipboard_text(),
        "n\nw\nh"
    );
    ops(&h, vec![EditorOp::InsertText("X".into())]);
    h.frames(1);
    assert_eq!(text_of(&h), "oXe\ntXo\ntXree\n");
    // All carets moved down/left together after typing.
    ops(
        &h,
        vec![
            EditorOp::Home {
                ctrl: false,
                extend: false,
            },
            EditorOp::MoveChar {
                dir: 1,
                extend: false,
            },
        ],
    );
    h.frames(1);
    {
        let st = h.state();
        let doc = &st.active_tab().unwrap().doc;
        assert_eq!(doc.cursor, 1);
        assert_eq!(doc.extra_carets, vec![5, 9]);
    }
    // Escape clears every extra caret, and Ctrl+Click toggles one off.
    let (rect, text_x0, line_h, char_w) = editor_metrics(&h);
    h.click_with(
        text_x0 + 1.2 * char_w,
        rect.top() + 1.5 * line_h,
        Modifiers::COMMAND,
    );
    h.frames(1);
    assert_eq!(h.state().active_tab().unwrap().doc.caret_count(), 2);
    h.click_with(
        text_x0 + 1.2 * char_w,
        rect.top() + 1.5 * line_h,
        Modifiers::COMMAND,
    );
    h.frames(1);
    assert_eq!(h.state().active_tab().unwrap().doc.caret_count(), 3);
    assert!(
        h.state()
            .active_tab()
            .unwrap()
            .doc
            .extra_carets
            .contains(&5)
    );
    ops(&h, vec![EditorOp::Escape]);
    h.frames(1);
    assert!(h.state().active_tab().unwrap().doc.extra_carets.is_empty());
}

#[test]
fn multi_caret_line_commands_and_new_line_tools() {
    let h = app_with("lines.rs", "one\ntwo\nthree\n");
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        tab.doc.cursor = tab.doc.line_start(0) + 1;
        tab.doc.extra_carets = vec![tab.doc.line_start(2) + 1];
    });
    run(&h, Cmd::DuplicateLine);
    assert_eq!(text_of(&h), "one\none\ntwo\nthree\nthree\n");
    run(&h, Cmd::Undo);
    assert_eq!(text_of(&h), "one\ntwo\nthree\n");

    run(&h, Cmd::ToggleComment);
    assert_eq!(text_of(&h), "// one\ntwo\n// three\n");
    run(&h, Cmd::Undo);
    assert_eq!(text_of(&h), "one\ntwo\nthree\n");

    run(&h, Cmd::ChangeCase(CaseMode::Upper));
    assert_eq!(text_of(&h), "ONE\ntwo\nTHREE\n");

    let h = app_with("empty.txt", "a\n\n\nb\n   \nc\n");
    run(&h, Cmd::RemoveEmptyLines { blank_chars: false });
    assert_eq!(text_of(&h), "a\nb\n   \nc\n");
    run(&h, Cmd::Undo);
    run(&h, Cmd::RemoveEmptyLines { blank_chars: true });
    assert_eq!(text_of(&h), "a\nb\nc\n");

    let h = app_with("dups.txt", "a\nb\na\nc\nb\n");
    run(&h, Cmd::RemoveDuplicateLines);
    assert_eq!(text_of(&h), "a\nb\nc\n");

    let mut h = app_with("join.txt", "foo\n    bar\nbaz\n");
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        tab.doc.cursor = 0;
    });
    h.press_key(Key::J, Modifiers::COMMAND, None);
    h.frames(1);
    assert_eq!(text_of(&h), "foo bar\nbaz\n");
}

fn log_editor_rect(h: &mut Headless) {
    h.frames(1);
}

fn editor_metrics(h: &Headless) -> (egui::Rect, f32, f32, f32) {
    let st = h.state();
    let tab = st.active_tab().unwrap();
    let slot = h.local.views.get(&tab.id).unwrap();
    (
        slot.view.last_rect,
        slot.view.last_text_x0,
        slot.view.last_line_h,
        slot.view.last_char_w,
    )
}

#[test]
fn code_folding_hides_lines_and_moves_caret_rows() {
    let mut h = app_with(
        "fold.rs",
        "fn main() {\n    if a {\n        body();\n    }\n    after();\n}\n\ntail();\n",
    );
    h.frames(2);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.folds.end_of(0), Some(5), "fold ranges computed on open");
        assert_eq!(tab.folds.end_of(1), Some(3));
    }
    // Toggle the fold at line 1 (clicking the gutter marker goes through the same op).
    ops(&h, vec![EditorOp::ToggleFold { line: 1 }]);
    h.frames(2);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert!(tab.folds.is_collapsed(1));
        let n = tab.doc.len_lines();
        assert_eq!(tab.folds.visible_rows(n), n - 2);
        assert!(tab.folds.is_hidden(2) && tab.folds.is_hidden(3));
        // The editor painted fewer rows: line 4 now sits where line 2 used to be.
        let slot = h.local.views.get(&tab.id).unwrap();
        assert_eq!(
            slot.view.last_visible_lines,
            9 - 2,
            "visible rows minus hidden"
        );
    }
    // Cursor moved onto a hidden line is clamped to the fold header row for scrolling.
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.folds.row_of_line(3, tab.doc.len_lines()), 1);
    }
    // Unfold all / fold all commands.
    run(&h, Cmd::FoldAll);
    h.frames(1);
    assert!(!h.state().active_tab().unwrap().folds.collapsed.is_empty());
    run(&h, Cmd::UnfoldAll);
    h.frames(1);
    assert!(h.state().active_tab().unwrap().folds.collapsed.is_empty());
}

#[test]
#[allow(clippy::field_reassign_with_default)]
fn print_paginates_and_preview_command() {
    let mut h = app_with(
        "print.txt",
        &(1..=130).map(|i| format!("line {i}\n")).collect::<String>(),
    );
    let doc = h.state().active_tab().unwrap().doc.clone();
    let mut options = PrintOptions::default();
    options.title = "print.txt".into();
    options.rows_per_page = 40;
    let pages = print::paginate(&doc, &options);
    assert_eq!(pages.pages.len(), 4);
    let rendered = print::render_text(&pages);
    assert!(rendered.contains("Page 1 of 4"));
    assert!(rendered.contains('\u{0C}'));

    // Print preview is built and shown by the UI; the preview overlay is rendered.
    run(&h, Cmd::PrintPreview);
    h.frames(3);
    let preview = h.state().print_preview.clone().expect("preview built");
    assert!(preview.pages.len() >= 3);
    assert!(!h.state().exit_requested);
    run(&h, Cmd::ClosePrintPreview);
    h.frames(2);
    assert!(h.state().print_preview.is_none());
}

#[test]
fn hex_mode_edits_bytes_and_saves_raw() {
    let dir = temp_dir("hex");
    let path = dir.join("sample.bin");
    let original: Vec<u8> = vec![0x41, 0x42, 0x00, 0xFF, 0x43, 0x44, 0x0A];
    std::fs::write(&path, &original).unwrap();

    let mut h = app_with("other.txt", "irrelevant");
    // Opening a binary file enters hex mode directly.
    assert!(h.open_path(&path));
    h.frames(2);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert!(tab.in_hex_mode());
        assert_eq!(tab.hex.as_ref().unwrap().bytes, original);
        assert_eq!(tab.language, "Plain Text");
    }
    // Edit byte 3 (0xFF) to 0x7E through editor ops.
    ops(
        &h,
        vec![
            EditorOp::HexSetCursor {
                idx: 3,
                low_nibble: false,
            },
            EditorOp::HexDigit('7'),
            EditorOp::HexDigit('e'),
        ],
    );
    h.frames(2);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert_eq!(tab.hex.as_ref().unwrap().bytes[3], 0x7E);
        assert!(tab.is_dirty());
    }
    // Ctrl+S saves the raw buffer (no dialog: the tab has a path).
    let hex_idx = h.state().active;
    assert_ne!(hex_idx, 0, "the hex tab is the newly opened one");
    assert!(h.with_state(|s| s.save_tab(hex_idx, false)));
    let on_disk = std::fs::read(&path).unwrap();
    assert_eq!(on_disk, vec![0x41, 0x42, 0x00, 0x7E, 0x43, 0x44, 0x0A]);
    assert!(!h.state().active_tab().unwrap().is_dirty());
    // The text model was re-synchronised from the saved bytes.
    assert_eq!(text_of(&h), "AB\0~CD\n");

    // Leave hex mode: the text view shows the updated content.
    run(&h, Cmd::ToggleHex);
    h.frames(1);
    assert!(!h.state().active_tab().unwrap().in_hex_mode());
    assert_eq!(text_of(&h), "AB\0~CD\n");

    // Hex edits that were not saved are applied to the document when leaving hex mode.
    run(&h, Cmd::ToggleHex);
    ops(
        &h,
        vec![
            EditorOp::HexSetCursor {
                idx: 0,
                low_nibble: false,
            },
            EditorOp::HexDigit('4'),
            EditorOp::HexDigit('8'), // 0x41 -> 0x48 ('H')
        ],
    );
    run(&h, Cmd::ToggleHex);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert!(!tab.in_hex_mode());
        assert!(tab.doc.dirty, "unsaved hex edits leave the document dirty");
    }
    assert!(text_of(&h).starts_with("HB"));
    // Nothing was written to disk yet.
    assert_eq!(std::fs::read(&path).unwrap(), on_disk);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn find_in_files_scans_in_background_and_jumps_to_matches() {
    let dir = temp_dir("fif");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("alpha.txt"), "hello needle\n").unwrap();
    std::fs::write(dir.join("beta.txt"), "nothing here\n").unwrap();
    std::fs::write(dir.join("sub/gamma.txt"), "needle twice needle\n").unwrap();

    let mut h = app_with("notes.md", "just a tab");
    h.press_key(Key::F, Modifiers::COMMAND | Modifiers::SHIFT, None);
    h.frames(2);
    assert!(h.local.fif.open, "Ctrl+Shift+F opens the dialog");
    h.local.fif.query = "needle".into();
    h.local.fif.folder = dir.to_string_lossy().to_string();
    h.local.fif.include = "txt".into();
    h.act(Action::FindFilesRun {
        query: "needle".into(),
        folder: dir.to_string_lossy().to_string(),
        include: "txt".into(),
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
    h.frames(2);
    {
        let st = h.state();
        assert!(!st.find_files.scanning, "background scan should finish");
        assert_eq!(st.find_files.results.len(), 3, "1 in alpha + 2 in gamma");
        assert_eq!(st.find_files.files_scanned, 3);
    }
    let gamma_idx = h
        .state()
        .find_files
        .results
        .iter()
        .position(|m| m.path.ends_with("gamma.txt"))
        .expect("match in gamma.txt");
    let m = h.state().find_files.results[gamma_idx].clone();
    assert_eq!((m.line, m.col), (1, 1));

    run(&h, Cmd::OpenFindFileMatch(gamma_idx));
    h.frames(2);
    {
        let st = h.state();
        let tab = st.active_tab().unwrap();
        assert!(tab.doc.path.as_ref().unwrap().ends_with("gamma.txt"));
        assert_eq!(tab.doc.selected_text(), "needle");
        assert!(tab.doc.has_selection());
    }

    // Escape closes the dialog.
    h.press_key(Key::Escape, Modifiers::NONE, None);
    h.frames(2);
    assert!(!h.local.fif.open);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn title_bar_close_button_follows_button_layout() {
    init_env();
    // Default layout on Windows/Linux: buttons on the right, close is right-most.
    let mut h = Headless::new(Palette::midnight(), 1280, 820);
    h.frames(3);
    assert_eq!(h.local.chrome.count(), 3);
    let w = 1280.0f32;
    let y = 19.0f32;
    if h.local.chrome.right.last() == Some(&notepadrs::core::window_chrome::WindowButton::Close) {
        h.click(w - 23.0, y);
    } else {
        h.click(23.0, y);
    }
    h.frames(2);
    assert!(
        h.state().exit_requested,
        "clicking the close button should request quit"
    );

    // GNOME-style left layout ("close,minimize,maximize:"): close is now on the left.
    let mut h2 = Headless::new(Palette::midnight(), 1280, 820);
    h2.frames(2);
    h2.local.chrome = ButtonLayout::parse("close,minimize,maximize:");
    let key = h2.state().settings.button_layout.clone();
    h2.local.chrome_key = key;
    h2.frames(2);
    h2.click(23.0, y);
    h2.frames(2);
    assert!(
        h2.state().exit_requested,
        "GNOME left layout: clicking the left-most button closes the window"
    );

    // Clicking inside the title bar (not on a button) must not close the window.
    let mut h3 = Headless::new(Palette::midnight(), 1280, 820);
    h3.frames(2);
    h3.click(640.0, 19.0);
    h3.frames(2);
    assert!(!h3.state().exit_requested);
}

#[test]
fn gnome_traffic_light_window_buttons_are_compact_and_clickable() {
    use egui::ViewportCommand as V;
    use notepadrs::core::window_chrome::WindowButtonStyle;
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 820);
    h.frames(2);
    h.local.button_style = WindowButtonStyle::TrafficLights;
    h.frames(2);
    let slot = WindowButtonStyle::TrafficLights.slot_width();
    let y = 19.0f32;
    assert!(slot < WindowButtonStyle::Standard.slot_width());
    // Default right layout: [minimize, maximize, close] with a 6px corner inset.
    if let Some(pos) = h
        .local
        .chrome
        .right
        .iter()
        .position(|b| *b == notepadrs::core::window_chrome::WindowButton::Maximize)
    {
        let n = h.local.chrome.right.len() as f32;
        let x = 1280.0 - 6.0 - n * slot + slot * (pos as f32 + 0.5);
        h.click(x, y);
        h.frames(2);
        assert!(
            h.viewport_log
                .iter()
                .any(|c| matches!(c, V::Maximized(true))),
            "traffic-light maximize circle should emit Maximized(true), log={:?}",
            h.viewport_log
        );
    }
    let mut h2 = Headless::new(Palette::midnight(), 1280, 820);
    h2.frames(2);
    h2.local.button_style = WindowButtonStyle::TrafficLights;
    h2.frames(2);
    if let Some(pos) = h2
        .local
        .chrome
        .right
        .iter()
        .position(|b| *b == notepadrs::core::window_chrome::WindowButton::Close)
    {
        let n = h2.local.chrome.right.len() as f32;
        let x = 1280.0 - 6.0 - n * slot + slot * (pos as f32 + 0.5);
        h2.click(x, y);
        h2.frames(2);
        assert!(
            h2.state().exit_requested,
            "traffic-light close circle should request quit"
        );
    }
}

#[test]
fn traffic_lights_hover_in_inactive_window_and_after_lost_button_release() {
    use egui::{PointerButton, Pos2};
    use notepadrs::core::window_chrome::WindowButton;
    use notepadrs::core::window_chrome::WindowButtonStyle;
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 820);
    h.local.button_style = WindowButtonStyle::TrafficLights;
    h.local.chrome = ButtonLayout::parse(":minimize,maximize,close");
    let key = h.state().settings.button_layout.clone();
    h.local.chrome_key = key;
    // The window is not focused, and egui's viewport reports it as inactive.
    h.viewport_focused = false;
    h.frames(3);
    let slot = WindowButtonStyle::TrafficLights.slot_width();
    let pos = h
        .local
        .chrome
        .right
        .iter()
        .position(|b| *b == WindowButton::Maximize)
        .expect("maximize button");
    let n = h.local.chrome.right.len() as f32;
    let x = 1280.0 - 6.0 - n * slot + slot * (pos as f32 + 0.5);
    let y = 19.0f32;
    let pixel = |h: &Headless, x: f32, y: f32| -> [u8; 4] {
        let idx = ((y.round() as u32 * h.width + x.round() as u32) * 4) as usize;
        let p = &h.framebuffer()[idx..idx + 4];
        [p[0], p[1], p[2], p[3]]
    };
    let rest = pixel(&h, x, y);

    // Hovering an unfocused window must still reveal the traffic-light glyph.
    h.frame(vec![egui::Event::PointerMoved(Pos2::new(x, y))]);
    h.frames(1);
    let hovered = pixel(&h, x, y);
    assert_ne!(
        rest, hovered,
        "inactive traffic lights must react to pointer hover"
    );

    // A window-drag grab can swallow the primary release. Even if egui still thinks
    // the button is held, hovering the traffic lights must keep working.
    h.frame(vec![egui::Event::PointerMoved(Pos2::new(620.0, y))]);
    h.frame(vec![egui::Event::PointerButton {
        pos: Pos2::new(620.0, y),
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    h.frame(vec![egui::Event::PointerMoved(Pos2::new(x, y))]);
    h.frames(1);
    let stuck_hover = pixel(&h, x, y);
    assert_ne!(
        rest, stuck_hover,
        "traffic lights must not freeze after a native window drag"
    );
}

#[test]
fn packaging_registers_file_open_context_menus_for_all_platforms() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let desktop = std::fs::read_to_string(root.join("packaging/linux/notepadrs.desktop"))
        .expect("linux desktop entry");
    assert!(desktop.contains("Exec=notepadrs %F"));
    assert!(desktop.contains("MimeType=text/plain;"));
    assert!(desktop.contains("application/octet-stream;"));

    let nautilus = std::fs::read_to_string(root.join("packaging/linux/notepadrs-nautilus.py"))
        .expect("nautilus extension");
    assert!(nautilus.contains("Nautilus.MenuProvider"));
    assert!(nautilus.contains("\"Open with NotepadRS\""));
    assert!(nautilus.contains("Nautilus.MenuItem"));
    assert!(nautilus.contains("Gio.Subprocess.new"));
    assert!(nautilus.contains("application/sql"));
    assert!(nautilus.contains("application/x-php"));

    let helper = std::fs::read_to_string(root.join("packaging/linux/notepadrs-mime-defaults.py"))
        .expect("mime defaults helper");
    for mime in [
        "text/plain",
        "text/markdown",
        "text/x-c++src",
        "text/rust",
        "text/x-python",
        "application/sql",
        "notepadrs.desktop",
    ] {
        assert!(helper.contains(mime), "missing default MIME: {mime}");
    }
    let postinst =
        std::fs::read_to_string(root.join("packaging/linux/postinst")).expect("postinst");
    let prerm = std::fs::read_to_string(root.join("packaging/linux/prerm")).expect("prerm");
    assert!(postinst.contains("mimeapps.list"));
    assert!(postinst.contains("SUDO_USER"));
    assert!(prerm.contains("mime-defaults.py"));
    assert!(desktop.contains("text/rust"));
    assert!(desktop.contains("text/x-cmake"));

    let deb =
        std::fs::read_to_string(root.join("scripts/package-deb.sh")).expect("debian packager");
    assert!(deb.contains("nautilus-python/extensions/notepadrs.py"));
    assert!(deb.contains("python3-nautilus"));
    assert!(deb.contains("usr/lib/notepadrs/mime-defaults.py"));
    assert!(deb.contains("DEBIAN/prerm"));

    let iss = std::fs::read_to_string(root.join("packaging/windows/notepadrs.iss"))
        .expect("windows installer script");
    assert!(iss.contains(r"Software\Classes\*\shell\NotepadRS"));
    assert!(iss.contains(r#""""{app}\notepadrs.exe"" ""%1""""#));
    assert!(iss.contains("Tasks: filecontextmenu"));

    let plist =
        std::fs::read_to_string(root.join("packaging/macos/Info.plist")).expect("macOS Info.plist");
    assert!(plist.contains("public.plain-text"));
    assert!(plist.contains("public.data"));
}

#[test]
fn right_click_title_bar_requests_native_window_menu() {
    use egui::{Event, PointerButton, Pos2};
    init_env();
    let mut h = Headless::new(Palette::midnight(), 1280, 820);
    h.frames(3);
    let pos = Pos2::new(620.0, 19.0);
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
    assert!(
        h.local.pending_window_menu.is_some(),
        "right-clicking the title bar must request the native window menu"
    );
}

#[test]
fn title_bar_drag_and_maximize_emit_viewport_commands() {
    use egui::ViewportCommand as V;
    use egui::{Event, PointerButton, Pos2};
    init_env();
    // Drag inside the title bar's draggable region (between menus and icons).
    let mut h = Headless::new(Palette::midnight(), 1280, 820);
    h.frames(3);
    let start = Pos2::new(620.0, 19.0);
    h.frame(vec![Event::PointerMoved(start)]);
    h.frame(vec![Event::PointerButton {
        pos: start,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    // Move past egui's drag threshold while the button is held.
    h.frame(vec![Event::PointerMoved(Pos2::new(662.0, 21.0))]);
    h.frame(vec![Event::PointerMoved(Pos2::new(700.0, 24.0))]);
    h.frame(vec![Event::PointerButton {
        pos: Pos2::new(700.0, 24.0),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    assert!(
        h.viewport_log.iter().any(|c| matches!(c, V::StartDrag)),
        "dragging the title bar must request StartDrag, log={:?}",
        h.viewport_log
    );

    // Double-clicking the title bar toggles maximise.
    let mut h2 = Headless::new(Palette::midnight(), 1280, 820);
    h2.frames(3);
    for _ in 0..2 {
        h2.frame(vec![Event::PointerMoved(start)]);
        h2.frame(vec![Event::PointerButton {
            pos: start,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        h2.frame(vec![Event::PointerButton {
            pos: start,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
    }
    h2.frames(2);
    assert!(
        h2.viewport_log
            .iter()
            .any(|c| matches!(c, V::Maximized(true))),
        "double-clicking the title bar must request Maximized(true), log={:?}",
        h2.viewport_log
    );

    // Once the OS reports the window as maximized, a second double-click restores it
    // instead of requesting Maximized(true) again (the old "stuck maximized" bug).
    h2.viewport_maximized = Some(true);
    h2.frames(30);
    for _ in 0..2 {
        h2.frame(vec![Event::PointerMoved(start)]);
        h2.frame(vec![Event::PointerButton {
            pos: start,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        h2.frame(vec![Event::PointerButton {
            pos: start,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
    }
    h2.frames(2);
    assert!(
        h2.viewport_log
            .iter()
            .any(|c| matches!(c, V::Maximized(false))),
        "double-clicking a maximized title bar must request Maximized(false), log={:?}",
        h2.viewport_log
    );

    // Clicking the maximise button does the same. Its side follows the platform
    // button layout (right side on Windows/Linux, left side on macOS).
    use notepadrs::core::window_chrome::{WindowButton, WindowButtonStyle};
    let mut h3 = Headless::new(Palette::midnight(), 1280, 820);
    // Measure standard rectangular buttons regardless of the host desktop.
    h3.local.button_style = WindowButtonStyle::Standard;
    h3.frames(3);
    let slot_w = 46.0f32;
    let clicked_x = if let Some(pos) = h3
        .local
        .chrome
        .left
        .iter()
        .position(|b| *b == WindowButton::Maximize)
    {
        slot_w * (pos as f32 + 0.5)
    } else {
        let n = h3.local.chrome.right.len() as f32;
        let pos = h3
            .local
            .chrome
            .right
            .iter()
            .position(|b| *b == WindowButton::Maximize)
            .unwrap_or(1) as f32;
        1280.0 - slot_w * (n - pos - 0.5)
    };
    h3.click(clicked_x, 19.0);
    h3.frames(1);
    assert!(
        h3.viewport_log
            .iter()
            .any(|c| matches!(c, V::Maximized(true))),
        "maximise button click should emit Maximized(true), log={:?}",
        h3.viewport_log
    );
}

#[test]
fn style_token_commands_wrap_and_clear_the_selection() {
    let mut h = app_with("style.txt", "hello world\nsecond line\n");
    // Select "hello".
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        tab.doc.anchor = Some(0);
        tab.doc.cursor = 5;
    });
    h.frames(1);
    run(
        &h,
        Cmd::StyleSelection {
            open: "<red>".into(),
            close: "</red>".into(),
        },
    );
    h.frames(1);
    assert_eq!(text_of(&h), "<red>hello</red> world\nsecond line\n");
    // Styling again does not double the markers.
    run(
        &h,
        Cmd::StyleSelection {
            open: "<red>".into(),
            close: "</red>".into(),
        },
    );
    h.frames(1);
    assert_eq!(text_of(&h), "<red>hello</red> world\nsecond line\n");
    // The marker-wrapped text is still selected, so Clear removes the pair.
    run(
        &h,
        Cmd::ClearSelectionStyle {
            open: "<red>".into(),
            close: "</red>".into(),
        },
    );
    h.frames(1);
    assert_eq!(text_of(&h), "hello world\nsecond line\n");
    // Undo restores the marked text in one step.
    run(&h, Cmd::Undo);
    h.frames(1);
    assert_eq!(text_of(&h), "<red>hello</red> world\nsecond line\n");
    // A different marker pair wraps the same selection without disturbing the rest.
    run(
        &h,
        Cmd::StyleSelection {
            open: "<blue>".into(),
            close: "</blue>".into(),
        },
    );
    h.frames(1);
    assert_eq!(
        text_of(&h),
        "<blue><red>hello</red></blue> world\nsecond line\n"
    );
}

#[test]
fn style_token_commands_work_on_column_block_selection() {
    let mut h = app_with("styleblock.txt", "abcdef\n123456\n");
    ops(
        &h,
        vec![
            EditorOp::Click {
                pos: 1,
                line: 0,
                col: 1,
                extend: false,
                count: 1,
                add_caret: false,
                block: true,
            },
            EditorOp::DragTo {
                pos: 10,
                line: 1,
                col: 3,
            },
            EditorOp::CommitBlock,
        ],
    );
    h.frames(1);
    // The committed column selection gives each line its own range; styling must
    // wrap both ranges rather than only the primary one.
    {
        let st = h.state();
        assert!(st.active_tab().unwrap().doc.all_selections().len() >= 2);
    }
    run(
        &h,
        Cmd::StyleSelection {
            open: "<green>".into(),
            close: "</green>".into(),
        },
    );
    h.frames(1);
    assert_eq!(
        text_of(&h),
        "a<green>bc</green>def\n1<green>23</green>456\n"
    );
    run(
        &h,
        Cmd::ClearSelectionStyle {
            open: "<green>".into(),
            close: "</green>".into(),
        },
    );
    h.frames(1);
    assert_eq!(text_of(&h), "abcdef\n123456\n");
}

#[test]
fn style_token_markers_produce_colored_spans() {
    let mut h = app_with("stylecolor.txt", "hello world\n");
    h.with_state(|s| {
        let tab = s.active_tab_mut().unwrap();
        tab.doc.anchor = Some(0);
        tab.doc.cursor = 5;
    });
    h.frames(1);
    run(
        &h,
        Cmd::StyleSelection {
            open: "<red>".into(),
            close: "</red>".into(),
        },
    );
    h.frames(1);
    assert_eq!(text_of(&h), "<red>hello</red> world\n");
    let spans = h.with_state(|s| {
        let doc = &s.active_tab().unwrap().doc;
        notepadrs::core::fmt::colored_spans(doc)
    });
    assert_eq!(spans.len(), 1);
    assert_eq!((spans[0].start, spans[0].end), (5, 10));
    let red = notepadrs::core::fmt::marker_color(&notepadrs::core::fmt::BUILTIN_MARKERS[0]);
    assert_eq!(spans[0].color, red);
    // After clearing, no colored spans remain.
    run(
        &h,
        Cmd::ClearSelectionStyle {
            open: "<red>".into(),
            close: "</red>".into(),
        },
    );
    h.frames(1);
    let spans = h.with_state(|s| {
        let doc = &s.active_tab().unwrap().doc;
        notepadrs::core::fmt::colored_spans(doc)
    });
    assert!(spans.is_empty());
}
