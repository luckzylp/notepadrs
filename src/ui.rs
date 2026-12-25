//! egui presentation layer: pure rendering and input translation.
//!
//! Nothing in this module mutates documents, touches the file system, runs searches or
//! performs other application logic on the UI thread. Every interaction is turned into
//! an [`Action`] and sent to the engine thread (`crate::engine`); the UI paints from the
//! engine state it receives read-only.

use crate::app::*;
use crate::core::document::{CaseMode, Encoding, Eol};
use crate::core::ops::EditorOp;
use crate::core::search::SearchOptions;
use crate::core::settings::{RendererKind, Settings};
use crate::core::theme::Palette;
use crate::core::window_chrome::{ButtonLayout, WindowButton, WindowButtonStyle};
use crate::editor::hex;
use crate::editor::{self, EditorEnv, EditorView, FindPaint};
use crate::icons::{self, Icon};
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Key, Layout, Margin,
    Modifiers, PointerButton, Rect, RichText, Sense, Shadow, Stroke, StrokeKind, Ui, Vec2, pos2,
    vec2,
};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::path::PathBuf;

pub mod markdown;

/// Per-tab view cache owned by the UI thread.
pub struct ViewSlot {
    pub view: EditorView,
    pub seen_reveal: u64,
    pub seen_invalidate: u64,
}

impl ViewSlot {
    pub fn new() -> Self {
        Self {
            view: EditorView::new(),
            seen_reveal: 0,
            seen_invalidate: 0,
        }
    }
}

impl Default for ViewSlot {
    fn default() -> Self {
        Self::new()
    }
}

/// Find in Files dialog inputs (UI drafts) and visibility.
pub struct FindFilesUi {
    pub open: bool,
    pub query: String,
    pub replacement: String,
    pub folder: String,
    pub include: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub focus_query: bool,
}

impl Default for FindFilesUi {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            replacement: String::new(),
            folder: String::new(),
            include: String::new(),
            regex: false,
            case_sensitive: false,
            whole_word: false,
            focus_query: true,
        }
    }
}

/// Converts queued helper commands into engine actions.
pub trait IntoAction {
    fn into_action(self) -> Action;
}
impl IntoAction for Action {
    fn into_action(self) -> Action {
        self
    }
}
impl IntoAction for Cmd {
    fn into_action(self) -> Action {
        Action::Cmd(self)
    }
}

/// Queue of actions produced during one frame.
#[derive(Default)]
pub struct ActionQueue(pub Vec<Action>);
impl ActionQueue {
    pub fn push<A: IntoAction>(&mut self, a: A) {
        self.0.push(a.into_action());
    }
    pub fn extend<I: IntoIterator>(&mut self, it: I)
    where
        I::Item: IntoAction,
    {
        for a in it {
            self.0.push(a.into_action());
        }
    }
    pub fn take(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.0)
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// UI-thread-only state that survives between frames (drafts, overlays, view caches).
pub struct UiLocal {
    pub goto: Option<GotoState>,
    pub palette_ui: Option<PaletteState>,
    pub modal: Modal,
    pub now: f64,
    /// Render the Markdown preview pane next to the editor.
    pub markdown_preview: bool,
    /// Parse cache for the Markdown preview (UI-thread only).
    pub md_cache: markdown::MarkdownCache,
    /// Independent window listing every match of the current search.
    pub find_results_open: bool,
    pub views: HashMap<u64, ViewSlot>,
    pub hex_scroll: HashMap<u64, usize>,
    pub applied_style: Option<(String, f32)>,
    pub chrome: ButtonLayout,
    pub chrome_key: String,
    /// Window button visual style (traffic lights on GNOME, classic rectangles elsewhere).
    pub button_style: WindowButtonStyle,
    pub text_focus_at_frame_start: bool,
    pub overlay_at_frame_start: bool,
    pub find_query: String,
    pub find_replacement: String,
    pub find_opts: SearchOptions,
    pub find_focus: Option<FocusTarget>,
    pub find_was_open: bool,
    pub find_synced: (String, String, SearchOptions),
    pub sidebar_filter: String,
    pub fif: FindFilesUi,
    pub settings_draft: Option<Settings>,
    pub last_dialog_id: u64,
    /// True in the headless harness: native file dialogs are never opened.
    pub headless: bool,
    /// Pending native window-menu request (position in logical window coordinates),
    /// e.g. right-clicking the title bar on GNOME Wayland. Consumed by the render loop.
    pub pending_window_menu: Option<(f32, f32)>,
    pub pending: ActionQueue,
}

impl Default for UiLocal {
    fn default() -> Self {
        Self {
            goto: None,
            palette_ui: None,
            modal: Modal::None,
            now: 0.0,
            markdown_preview: false,
            md_cache: markdown::MarkdownCache::default(),
            find_results_open: false,
            views: HashMap::new(),
            hex_scroll: HashMap::new(),
            applied_style: None,
            chrome: ButtonLayout::default_for_platform(),
            chrome_key: String::new(),
            button_style: WindowButtonStyle::current(),
            text_focus_at_frame_start: false,
            overlay_at_frame_start: false,
            find_query: String::new(),
            find_replacement: String::new(),
            find_opts: SearchOptions::default(),
            find_focus: None,
            find_was_open: false,
            find_synced: (String::new(), String::new(), SearchOptions::default()),
            sidebar_filter: String::new(),
            fif: FindFilesUi::default(),
            settings_draft: None,
            last_dialog_id: 0,
            headless: false,
            pending_window_menu: None,
            pending: ActionQueue::default(),
        }
    }
}

/// Whether any visible document, filename or editable UI string currently needs the
/// lazy CJK fallback font. Called only until that font has been loaded.
pub fn needs_cjk(state: &EditorApp, local: &UiLocal) -> bool {
    fn wide(text: &str) -> bool {
        crate::core::document::text_contains_cjk(text)
    }
    fn path_wide(path: &std::path::Path) -> bool {
        path.to_string_lossy()
            .chars()
            .any(crate::core::document::is_cjk_char)
    }
    fn opt_wide(text: Option<&str>) -> bool {
        text.is_some_and(wide)
    }
    if state.tabs.iter().any(|tab| {
        tab.doc.has_cjk
            || wide(&tab.doc.display_name)
            || tab.doc.path.as_ref().is_some_and(|p| path_wide(p))
    }) {
        return true;
    }
    if state.settings.sidebar_visible
        && (state.sidebar_root.as_ref().is_some_and(|p| path_wide(p))
            || state
                .sidebar_cache
                .values()
                .flatten()
                .any(|e| wide(&e.name) || path_wide(&e.path)))
    {
        return true;
    }
    if let Some(draft) = local.settings_draft.as_ref() {
        if state.fonts.ui_families.iter().any(|f| wide(f))
            || state.fonts.mono_families.iter().any(|f| wide(f))
            || opt_wide(state.fonts.ui.as_deref())
            || opt_wide(state.fonts.mono.as_deref())
            || opt_wide(draft.ui_font.as_deref())
            || opt_wide(draft.editor_font.as_deref())
            || opt_wide(state.settings.ui_font.as_deref())
            || opt_wide(state.settings.editor_font.as_deref())
        {
            return true;
        }
    }
    if state.find_files.scanning
        || state.find_files.status.as_deref().is_some_and(wide)
        || state
            .find_files
            .results
            .iter()
            .any(|m| path_wide(&m.path) || wide(&m.preview))
    {
        return true;
    }
    wide(&local.find_query)
        || wide(&local.find_replacement)
        || wide(&local.sidebar_filter)
        || wide(&local.fif.query)
        || wide(&local.fif.replacement)
        || wide(&local.fif.folder)
        || wide(&local.fif.include)
        || local.goto.as_ref().is_some_and(|g| wide(&g.input))
        || local.palette_ui.as_ref().is_some_and(|p| wide(&p.query))
        || wide(&state.find.query)
        || wide(&state.find.replacement)
        || state.find.error.as_deref().is_some_and(wide)
        || state.toasts.iter().any(|t| wide(&t.text))
}

/// A per-frame UI handle borrowing the read-only engine state and the mutable UI-local
/// state. All methods render widgets and queue [`Action`]s into `local.pending`.
pub struct UiFrame<'a> {
    pub state: &'a EditorApp,
    pub local: &'a mut UiLocal,
}

fn stop_text_input(ctx: &egui::Context) {
    ctx.memory_mut(|m| m.stop_text_input());
}

/// Entry point used by the window loop and the headless harness: builds the whole UI
/// for one frame from `state` (read-only) and queues actions into `local.pending`.
pub fn ui(root: &mut Ui, state: &EditorApp, local: &mut UiLocal) {
    let mut h = UiFrame { state, local };
    h.prepare_dialogs_and_drafts();
    h.frame(root);
    h.flush_drafts();
}

impl UiFrame<'_> {
    fn prepare_dialogs_and_drafts(&mut self) {
        let st = self.state;
        // Native file dialogs requested by the engine are shown on the UI thread.
        if !self.local.headless {
            if let Some(req) = &st.dialog_request {
                if self.local.last_dialog_id != req.id {
                    self.local.last_dialog_id = req.id;
                    let res = show_native_dialog(req);
                    self.local.pending.push(Action::DialogResult(res));
                }
            }
        }
        // Sync find-bar drafts when the bar opens or the engine query changes.
        if st.find.open && !self.local.find_was_open {
            self.local.find_query = st.find.query.clone();
            self.local.find_replacement = st.find.replacement.clone();
            self.local.find_opts = st.find.opts;
            self.local.find_synced = (
                self.local.find_query.clone(),
                self.local.find_replacement.clone(),
                self.local.find_opts,
            );
            self.local.find_focus = Some(if st.find.replace_open {
                FocusTarget::Replace
            } else {
                FocusTarget::Query
            });
        }
        self.local.find_was_open = st.find.open;
        if st.find.open {
            if st.find.query != self.local.find_synced.0 {
                self.local.find_query = st.find.query.clone();
                self.local.find_synced.0 = st.find.query.clone();
            }
            if st.find.replacement != self.local.find_synced.1 {
                self.local.find_replacement = st.find.replacement.clone();
                self.local.find_synced.1 = st.find.replacement.clone();
            }
            if st.find.opts != self.local.find_synced.2 {
                self.local.find_opts = st.find.opts;
                self.local.find_synced.2 = st.find.opts;
            }
        }
    }

    fn flush_drafts(&mut self) {
        let _st = self.state;
        let cur = (
            self.local.find_query.clone(),
            self.local.find_replacement.clone(),
            self.local.find_opts,
        );
        if cur != self.local.find_synced {
            self.local.find_synced = cur.clone();
            self.local.pending.push(Action::SetFind {
                query: cur.0,
                replacement: cur.1,
                opts: cur.2,
            });
        }
    }
}

fn show_native_dialog(req: &DialogRequest) -> DialogResult {
    let mut res = DialogResult {
        id: req.id,
        ..Default::default()
    };
    match &req.kind {
        DialogKind::OpenFiles => {
            let files = rfd::FileDialog::new()
                .set_title("Open File")
                .add_filter(
                    "Text files",
                    &[
                        "txt", "md", "rs", "py", "json", "toml", "yaml", "yml", "c", "h", "cpp",
                        "hpp", "cs", "java", "go", "js", "ts", "tsx", "html", "css", "xml", "sh",
                        "bat", "ps1", "sql", "log", "csv", "ini", "conf",
                    ],
                )
                .add_filter("All files", &["*"])
                .pick_files();
            match files {
                Some(paths) => res.paths = paths,
                None => res.cancelled = true,
            }
        }
        DialogKind::OpenFolder => {
            if let Some(dir) = rfd::FileDialog::new()
                .set_title("Open Folder")
                .pick_folder()
            {
                res.folder = Some(dir);
            } else {
                res.cancelled = true;
            }
        }
        DialogKind::SaveAs { tab, .. } => {
            // The engine passed no name; the UI mirrors the active tab name when possible.
            let name = format!("Untitled-{}.txt", tab + 1);
            match rfd::FileDialog::new()
                .set_title("Save As")
                .set_file_name(&name)
                .add_filter("All files", &["*"])
                .save_file()
            {
                Some(p) => res.paths.push(p),
                None => res.cancelled = true,
            }
        }
    }
    res
}

pub const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+N", "New file"),
    ("Ctrl+O", "Open file"),
    ("Ctrl+S", "Save"),
    ("Ctrl+Shift+S", "Save as"),
    ("Ctrl+W", "Close tab"),
    ("Ctrl+Tab / Ctrl+Shift+Tab", "Next / previous tab"),
    ("Ctrl+Z / Ctrl+Y", "Undo / redo"),
    ("Ctrl+X / C / V", "Cut / copy / paste"),
    ("Ctrl+A", "Select all"),
    ("Ctrl+F", "Find"),
    ("Ctrl+H", "Find and replace"),
    ("Alt+R", "Toggle regular expression in the Find bar"),
    ("F3 / Shift+F3", "Find next / previous"),
    ("Ctrl+G", "Go to line"),
    ("Ctrl+D", "Duplicate line"),
    ("Ctrl+Shift+K", "Delete line"),
    ("Alt+↑ / Alt+↓", "Move line or selection up / down"),
    ("Ctrl+Click", "Add / remove a caret (multi-caret editing)"),
    ("Ctrl+Alt+↑ / Ctrl+Alt+↓", "Add caret above / below"),
    ("Shift+Alt+Drag", "Rectangular (column) selection"),
    ("Ctrl+/", "Toggle line comment"),
    ("Ctrl+J", "Join lines"),
    ("Tab / Shift+Tab", "Indent / outdent selection"),
    ("Ctrl+Shift+P", "Command palette"),
    ("Ctrl+Shift+V", "Toggle Markdown preview"),
    ("Ctrl+Shift+L", "Show all search matches"),
    ("Ctrl+B", "Toggle sidebar"),
    ("Ctrl++ / Ctrl+- / Ctrl+0", "Zoom in / out / reset"),
    ("Ctrl+,", "Settings"),
    ("F1", "Keyboard shortcuts"),
    ("Esc", "Close overlay / clear selection"),
];

impl UiFrame<'_> {
    /// Build the complete application UI for one frame.
    fn frame(&mut self, ui: &mut egui::Ui) {
        let st = self.state;
        let ctx = ui.ctx().clone();
        self.local.now = ctx.input(|i| i.time);

        // Re-apply styling when the theme or font size changes.
        let style_key = (st.palette.name.to_string(), st.settings.font_size);
        if self.local.applied_style.as_ref() != Some(&style_key) {
            st.palette.apply(&ctx, st.settings.font_size);
            self.local.applied_style = Some(style_key);
        }

        // Snapshot keyboard ownership before any widget runs this frame.
        let overlay_open = st.close_confirm.is_some()
            || self.local.modal != Modal::None
            || self.local.palette_ui.is_some()
            || self.local.goto.is_some()
            || self.local.fif.open
            || st.print_preview.is_some();
        self.local.text_focus_at_frame_start = ctx
            .memory(|m| m.focused())
            .is_some_and(|id| id != crate::editor::editor_canvas_id());
        self.local.overlay_at_frame_start = overlay_open;

        // If a document is open and nothing owns the keyboard, hand focus to the editor
        // canvas (e.g. on startup, after closing the find bar, dialogs or the palette).
        if !overlay_open && !st.find.open && st.has_tab() && ctx.memory(|m| m.focused().is_none()) {
            ctx.memory_mut(|m| m.request_focus(crate::editor::editor_canvas_id()));
        }

        // Files / folders dragged from the OS file manager → engine opens them.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.local.pending.push(Action::DropPaths(dropped));
        }

        self.handle_shortcuts(&ctx);

        self.show_title_bar(ui);
        self.show_toolbar(ui);
        self.show_tabs_bar(ui);
        self.show_find_bar(ui);
        self.show_status_bar(ui);
        self.show_sidebar(ui);
        self.show_central(ui);

        if let Some(cmd) = self.show_overlays(&ctx) {
            self.local.pending.push(Action::Cmd(cmd));
        }
        self.show_print_preview(&ctx);
        // Resize grips along the frameless window borders (drawn last, on top).
        self.show_window_resize_edges(&ctx);
        self.resolve_local_commands(&ctx);
    }

    // ------------------------------------------------------------------
    // Keyboard shortcuts
    // ------------------------------------------------------------------

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let st = self.state;
        let consume =
            |mods: Modifiers, key: Key| -> bool { ctx.input_mut(|i| i.consume_key(mods, key)) };
        // True when a real text field (find bar, overlays, dialogs) owns the keyboard.
        let text_focus = ctx
            .memory(|m| m.focused())
            .is_some_and(|id| id != crate::editor::editor_canvas_id());
        let blocking = st.close_confirm.is_some()
            || self.local.modal != Modal::None
            || self.local.palette_ui.is_some()
            || self.local.goto.is_some()
            || self.local.fif.open
            || st.print_preview.is_some();

        if consume(Modifiers::NONE, Key::Escape) {
            if self.local.palette_ui.is_some() {
                self.local.palette_ui = None;
                stop_text_input(ctx);
            } else if self.local.goto.is_some() {
                self.local.goto = None;
                stop_text_input(ctx);
            } else if self.local.fif.open {
                self.local.fif.open = false;
                stop_text_input(ctx);
            } else if st.print_preview.is_some() {
                self.local.pending.push(Action::Cmd(Cmd::ClosePrintPreview));
            } else if st.close_confirm.is_some() {
                self.local.pending.push(Action::CancelClose);
            } else if self.local.modal != Modal::None {
                self.local.modal = Modal::None;
                stop_text_input(ctx);
            } else if st.find.open {
                self.local.pending.push(Action::Cmd(Cmd::CloseFind));
            } else if !text_focus {
                self.local.pending.push(Action::Ops(vec![EditorOp::Escape]));
            }
        }
        if blocking {
            return;
        }

        let c = Modifiers::COMMAND;
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let alt = Modifiers::ALT;
        let none = Modifiers::NONE;
        let shift = Modifiers::SHIFT;
        let has_doc = st.has_tab();
        let mut cmds: Vec<Cmd> = Vec::new();

        // NOTE: `consume_key` uses logical modifier matching, which ignores extra
        // Shift / Alt modifiers. Therefore more specific shortcuts (Cmd+Shift+…,
        // Shift+F3, Alt+Arrow) MUST be tested before their plain counterparts.

        // ---- Global shortcuts (also work while a text field has focus) ----
        if consume(cs, Key::S) {
            cmds.push(Cmd::SaveAs);
        } else if consume(c, Key::S) {
            cmds.push(Cmd::Save);
        }
        if consume(c, Key::N) {
            cmds.push(Cmd::NewFile);
        }
        if consume(c, Key::O) {
            cmds.push(Cmd::OpenDialog);
        }
        if consume(c, Key::W) {
            cmds.push(Cmd::CloseActive);
        }
        if consume(c, Key::Q) {
            cmds.push(Cmd::Quit);
        }
        if consume(cs, Key::F) {
            cmds.push(Cmd::FindInFiles);
        }
        if consume(c, Key::F) {
            cmds.push(Cmd::Find);
        }
        if consume(cs, Key::H) {
            cmds.push(Cmd::ToggleHex);
        }
        if consume(c, Key::H) {
            cmds.push(Cmd::Replace);
        }
        if consume(shift, Key::F3) {
            cmds.push(Cmd::FindPrev);
        } else if consume(none, Key::F3) {
            cmds.push(Cmd::FindNext);
        }
        if consume(c, Key::G) {
            cmds.push(Cmd::GoToLine);
        }
        if consume(cs, Key::P) {
            cmds.push(Cmd::CommandPalette);
        } else if consume(c, Key::P) {
            cmds.push(Cmd::PrintPreview);
        }
        if consume(cs, Key::V) {
            cmds.push(Cmd::ToggleMarkdownPreview);
        }
        if consume(cs, Key::L) {
            cmds.push(Cmd::ShowFindResults);
        }
        if consume(c, Key::B) {
            cmds.push(Cmd::ToggleSidebar);
        }
        if consume(c, Key::Comma) {
            cmds.push(Cmd::OpenSettings);
        }
        if consume(none, Key::F1) {
            cmds.push(Cmd::OpenShortcuts);
        }
        if consume(c, Key::Plus) || consume(c, Key::Equals) {
            cmds.push(Cmd::ZoomIn);
        }
        if consume(c, Key::Minus) {
            cmds.push(Cmd::ZoomOut);
        }
        if consume(c, Key::Num0) {
            cmds.push(Cmd::ZoomReset);
        }
        if consume(cs, Key::Tab) {
            cmds.push(Cmd::PrevTab);
        } else if consume(c, Key::Tab) {
            cmds.push(Cmd::NextTab);
        }

        // ---- Editor shortcuts: only when no text field owns the keyboard ----
        let hex_mode = st.active_tab().is_some_and(|t| t.in_hex_mode());
        if !text_focus && has_doc && !hex_mode {
            if consume(cs, Key::Z) {
                cmds.push(Cmd::Redo);
            } else if consume(c, Key::Z) {
                cmds.push(Cmd::Undo);
            }
            if consume(c, Key::Y) {
                cmds.push(Cmd::Redo);
            }
            if consume(c, Key::A) {
                cmds.push(Cmd::SelectAll);
            }
            if consume(c, Key::D) {
                cmds.push(Cmd::DuplicateLine);
            }
            if consume(cs, Key::K) {
                cmds.push(Cmd::DeleteLine);
            }
            if consume(c, Key::Slash) {
                cmds.push(Cmd::ToggleComment);
            }
            if consume(c, Key::J) {
                cmds.push(Cmd::JoinLines);
            }
            let cmd_alt = Modifiers::COMMAND | Modifiers::ALT;
            if consume(cmd_alt, Key::ArrowUp) {
                cmds.push(Cmd::AddCaretAbove);
            } else if consume(cmd_alt, Key::ArrowDown) {
                cmds.push(Cmd::AddCaretBelow);
            } else if consume(alt, Key::ArrowUp) {
                cmds.push(Cmd::MoveLineUp);
            } else if consume(alt, Key::ArrowDown) {
                cmds.push(Cmd::MoveLineDown);
            }
            // Bookmarks: Ctrl+F2 toggles, F2 / Shift+F2 jump (specific modifiers first).
            if consume(c, Key::F2) {
                cmds.push(Cmd::ToggleBookmark);
            } else if consume(shift, Key::F2) {
                cmds.push(Cmd::PrevBookmark);
            } else if consume(none, Key::F2) {
                cmds.push(Cmd::NextBookmark);
            }
        }

        // UI-local overlay commands are handled right here; everything else goes to the
        // engine thread.
        for cmd in cmds {
            self.dispatch_command(cmd, st, ctx);
        }
    }

    /// Route a command either to UI-local overlay state or to the engine thread.
    fn dispatch_command(&mut self, cmd: Cmd, st: &EditorApp, ctx: &egui::Context) {
        match cmd {
            Cmd::OpenSettings => self.local.modal = Modal::Settings,
            Cmd::OpenShortcuts => self.local.modal = Modal::Shortcuts,
            Cmd::OpenAbout => self.local.modal = Modal::About,
            Cmd::CommandPalette => {
                // Toggle: clicking the toolbar palette icon (or choosing the command
                // again) while the palette is open closes it.
                if self.local.palette_ui.is_some() {
                    self.local.palette_ui = None;
                    stop_text_input(ctx);
                } else {
                    self.local.palette_ui = Some(PaletteState {
                        query: String::new(),
                        selected: 0,
                        focus: true,
                    });
                }
            }
            Cmd::GoToLine => {
                if st.has_tab() {
                    self.local.goto = Some(GotoState {
                        input: String::new(),
                        focus: true,
                    });
                }
            }
            Cmd::FindInFiles => {
                let fif = &mut self.local.fif;
                fif.open = true;
                fif.focus_query = true;
                if fif.folder.trim().is_empty() {
                    fif.folder = st
                        .sidebar_root
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string())
                        .or_else(|| {
                            st.active_tab()
                                .and_then(|t| t.doc.path.as_ref())
                                .and_then(|p| p.parent())
                                .map(|p| p.to_string_lossy().to_string())
                        })
                        .unwrap_or_else(|| ".".to_string());
                }
                if fif.query.trim().is_empty() && !self.local.find_query.trim().is_empty() {
                    fif.query = self.local.find_query.clone();
                }
            }
            Cmd::ToggleMarkdownPreview => {
                self.local.markdown_preview = !self.local.markdown_preview;
            }
            Cmd::ShowFindResults => {
                self.local.find_results_open = true;
            }
            Cmd::CloseOverlay => stop_text_input(ctx),
            other => self.local.pending.push(Action::Cmd(other)),
        }
    }

    /// True for commands handled entirely on the UI thread (overlays, dialogs, palette).
    fn is_local_command(cmd: &Cmd) -> bool {
        matches!(
            cmd,
            Cmd::OpenSettings
                | Cmd::OpenShortcuts
                | Cmd::OpenAbout
                | Cmd::CommandPalette
                | Cmd::GoToLine
                | Cmd::FindInFiles
                | Cmd::ShowFindResults
                | Cmd::ToggleMarkdownPreview
                | Cmd::CloseOverlay
        )
    }

    /// Menus, toolbar and title-bar icons queue `Action::Cmd` directly; intercept the
    /// UI-local ones here so they drive `UiLocal` state instead of being ignored by
    /// the engine (this is what makes the palette / settings icons and menu items work).
    fn resolve_local_commands(&mut self, ctx: &egui::Context) {
        let queued = self.local.pending.take();
        if queued.is_empty() {
            return;
        }
        let mut keep = Vec::with_capacity(queued.len());
        for action in queued {
            match action {
                Action::Cmd(cmd) if Self::is_local_command(&cmd) => {
                    self.dispatch_command(cmd, self.state, ctx);
                    // A local command never queues engine actions, but flush anything
                    // dispatch may have produced ahead of later actions.
                    keep.extend(self.local.pending.take());
                }
                other => keep.push(other),
            }
        }
        self.local.pending.0 = keep;
    }

    // ------------------------------------------------------------------
    // Menu bar
    // ------------------------------------------------------------------

    // ------------------------------------------------------------------
    // Self-drawn title bar (frameless window chrome)
    // ------------------------------------------------------------------

    /// Draws the unified title bar: window buttons (placed according to the desktop /
    /// GNOME `button-layout`), app logo, menus, a draggable region with the document
    /// title, theme/settings shortcuts and the standard window controls.
    fn show_title_bar(&mut self, ui: &mut Ui) {
        let st = self.state;
        if self.local.chrome_key != st.settings.button_layout {
            self.local.chrome_key = st.settings.button_layout.clone();
            self.local.chrome = ButtonLayout::resolve(&st.settings.button_layout);
        }
        let palette = st.palette.clone();
        let chrome = self.local.chrome.clone();
        let button_style = self.local.button_style;
        let slot_w = button_style.slot_width();
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        let focused = ui.input(|i| i.viewport().focused.unwrap_or(true));
        // GNOME Wayland uses 12 px corners like Chrome/GNOME; square when maximized.
        let rounded = crate::core::window_chrome::current_corner_radius(
            st.settings.rounded_corners,
            maximized,
        ) as u8;
        let title = st.window_title();

        egui::Panel::top("title_bar")
            .exact_size(TITLEBAR_H)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .corner_radius(CornerRadius {
                        nw: rounded,
                        ne: rounded,
                        sw: 0,
                        se: 0,
                    })
                    .inner_margin(Margin::same(0)),
            )
            .show(ui, |ui| {
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 0.5,
                    Stroke::new(1.0, palette.border),
                );

                // Left-side window buttons (macOS order, or GNOME layouts like
                // "close,minimize,maximize:"). Traffic-light circles get a small inset
                // so the first circle is not glued to the rounded window corner.
                let mut x = rect.left()
                    + if button_style == WindowButtonStyle::TrafficLights && !chrome.left.is_empty()
                    {
                        6.0
                    } else {
                        0.0
                    };
                for (i, b) in chrome.left.iter().enumerate() {
                    let r = Rect::from_min_size(pos2(x, rect.top()), vec2(slot_w, rect.height()));
                    let outer_left = i == 0 && rounded > 0;
                    if paint_window_button(
                        ui,
                        r,
                        *b,
                        maximized,
                        focused,
                        &palette,
                        outer_left,
                        false,
                        rounded,
                        button_style,
                    ) {
                        self.activate_window_button(ui.ctx(), *b, maximized);
                    }
                    x += slot_w;
                }

                let right_btns_w = chrome.right.len() as f32 * slot_w;
                let icons_w = 74.0;
                let right_reserved = right_btns_w + icons_w;
                let menu_rect = Rect::from_min_max(
                    pos2(x, rect.top()),
                    pos2((rect.right() - right_reserved).max(x), rect.bottom()),
                );
                let mut menus_end = menu_rect.left();
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(menu_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        // Keep the logo clear of the rounded top-left corner (or the
                        // left-hand window buttons when the layout puts them there).
                        ui.add_space(if chrome.left.is_empty() { 10.0 } else { 4.0 });
                        let (logo_rect, _) =
                            ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                        draw_logo(ui.painter_at(logo_rect), logo_rect, &palette);
                        ui.add_space(8.0);
                        ui.spacing_mut().item_spacing.x = 1.0;
                        self.menu_buttons(ui, &palette);
                        menus_end = ui.min_rect().right();
                    },
                );

                // Right shortcut icons (theme, settings), right aligned in their slot.
                let icons_rect = Rect::from_min_max(
                    pos2(rect.right() - right_reserved, rect.top()),
                    pos2(rect.right() - right_btns_w, rect.bottom()),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(icons_rect)
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if icons::icon_button(
                            ui,
                            Icon::Settings,
                            "Settings (Ctrl+,)",
                            true,
                            false,
                            &palette,
                        )
                        .clicked()
                        {
                            self.local.pending.push(Cmd::OpenSettings);
                        }
                        if icons::icon_button(
                            ui,
                            Icon::Theme,
                            "Cycle color theme",
                            true,
                            false,
                            &palette,
                        )
                        .on_hover_text(format!("Theme: {} (click to cycle)", palette.name))
                        .clicked()
                        {
                            self.local.pending.push(Cmd::CycleTheme);
                        }
                    },
                );

                // Right-side window buttons.
                let mut bx = rect.right()
                    - right_btns_w
                    - if button_style == WindowButtonStyle::TrafficLights
                        && !chrome.right.is_empty()
                    {
                        6.0
                    } else {
                        0.0
                    };
                for (i, b) in chrome.right.iter().enumerate() {
                    let r = Rect::from_min_size(pos2(bx, rect.top()), vec2(slot_w, rect.height()));
                    let outer_right = i == chrome.right.len() - 1 && rounded > 0;
                    if paint_window_button(
                        ui,
                        r,
                        *b,
                        maximized,
                        focused,
                        &palette,
                        false,
                        outer_right,
                        rounded,
                        button_style,
                    ) {
                        self.activate_window_button(ui.ctx(), *b, maximized);
                    }
                    bx += slot_w;
                }

                // Draggable title region between the menus and the right-hand controls.
                let drag_rect = Rect::from_min_max(
                    pos2(
                        (menus_end + 6.0).min(rect.right() - right_reserved),
                        rect.top(),
                    ),
                    pos2(rect.right() - right_reserved, rect.bottom()),
                );
                if drag_rect.width() > 8.0 {
                    let resp = ui.interact(
                        drag_rect,
                        egui::Id::new("title_bar_drag"),
                        Sense::click_and_drag(),
                    );
                    if resp.secondary_clicked() {
                        // Right-clicking the title bar opens the desktop's native
                        // window menu on Linux/GNOME (xdg_toplevel.show_window_menu).
                        if let Some(p) = ui.ctx().pointer_interact_pos() {
                            self.local.pending_window_menu = Some((p.x, p.y));
                        }
                    } else if resp.double_clicked() {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    } else if resp.drag_started_by(PointerButton::Primary) {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    let clip = ui
                        .painter()
                        .with_clip_rect(drag_rect.shrink2(vec2(4.0, 0.0)));
                    let color = if focused {
                        palette.text_dim
                    } else {
                        palette.text_faint
                    };
                    clip.text(
                        drag_rect.center(),
                        Align2::CENTER_CENTER,
                        &title,
                        FontId::proportional(12.5),
                        color,
                    );
                }
            });
    }

    fn activate_window_button(
        &mut self,
        ctx: &egui::Context,
        button: WindowButton,
        maximized: bool,
    ) {
        match button {
            WindowButton::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            WindowButton::Maximize => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized))
            }
            // Route through the normal quit command so unsaved documents prompt first.
            WindowButton::Close => self.local.pending.push(Cmd::Quit),
        }
    }

    /// Thin invisible resize grips on the borders of the frameless window.
    fn show_window_resize_edges(&mut self, ctx: &egui::Context) {
        let _st = self.state;
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let screen = ctx.content_rect();
        if screen.width() < 160.0 || screen.height() < 100.0 {
            return;
        }
        let t = 4.0f32;
        let c = 10.0f32;
        let zones: [(&str, Rect, egui::ResizeDirection, egui::CursorIcon); 8] = [
            (
                "nw",
                Rect::from_min_size(screen.min, vec2(c, c)),
                egui::ResizeDirection::NorthWest,
                egui::CursorIcon::ResizeNwSe,
            ),
            (
                "ne",
                Rect::from_min_size(pos2(screen.right() - c, screen.top()), vec2(c, c)),
                egui::ResizeDirection::NorthEast,
                egui::CursorIcon::ResizeNeSw,
            ),
            (
                "sw",
                Rect::from_min_size(pos2(screen.left(), screen.bottom() - c), vec2(c, c)),
                egui::ResizeDirection::SouthWest,
                egui::CursorIcon::ResizeNeSw,
            ),
            (
                "se",
                Rect::from_min_size(pos2(screen.right() - c, screen.bottom() - c), vec2(c, c)),
                egui::ResizeDirection::SouthEast,
                egui::CursorIcon::ResizeNwSe,
            ),
            (
                "n",
                Rect::from_min_max(
                    pos2(screen.left() + c, screen.top()),
                    pos2(screen.right() - c, screen.top() + t),
                ),
                egui::ResizeDirection::North,
                egui::CursorIcon::ResizeVertical,
            ),
            (
                "s",
                Rect::from_min_max(
                    pos2(screen.left() + c, screen.bottom() - t),
                    pos2(screen.right() - c, screen.bottom()),
                ),
                egui::ResizeDirection::South,
                egui::CursorIcon::ResizeVertical,
            ),
            (
                "w",
                Rect::from_min_max(
                    pos2(screen.left(), screen.top() + c),
                    pos2(screen.left() + t, screen.bottom() - c),
                ),
                egui::ResizeDirection::West,
                egui::CursorIcon::ResizeHorizontal,
            ),
            (
                "e",
                Rect::from_min_max(
                    pos2(screen.right() - t, screen.top() + c),
                    pos2(screen.right(), screen.bottom() - c),
                ),
                egui::ResizeDirection::East,
                egui::CursorIcon::ResizeHorizontal,
            ),
        ];
        // Only install the foreground hit layer while the pointer is actually near a
        // border, so it never shadows clicks in the interior of the window.
        let near = ctx
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| zones.iter().any(|(_, r, _, _)| r.contains(p)));
        if !near {
            return;
        }
        egui::Area::new(egui::Id::new("window_resize_edges"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .interactable(true)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                let pressed = ui.input(|i| i.pointer.primary_pressed());
                for (name, rect, dir, cursor) in zones {
                    let resp = ui.interact(
                        rect,
                        egui::Id::new(("window_resize_edge", name)),
                        Sense::click_and_drag(),
                    );
                    if resp.hovered() || resp.dragged() {
                        ui.ctx().set_cursor_icon(cursor);
                    }
                    if resp.hovered() && pressed {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
                    }
                }
            });
    }

    /// Menu buttons shown inside the title bar.
    ///
    /// Layout follows long-standing desktop editor conventions:
    /// File · Edit · Search · View · Encoding · Tools · Help. Settings live under
    /// Tools (such as Preferences), never under Help.
    fn menu_buttons(&mut self, ui: &mut Ui, palette: &Palette) {
        let st = self.state;
        let recent = st.settings.recent_files.clone();
        let has_doc = st.has_tab();
        let has_path = st
            .active_tab()
            .map(|t| t.doc.path.is_some())
            .unwrap_or(false);
        let has_sel = st
            .active_tab()
            .map(|t| t.doc.has_selection())
            .unwrap_or(false);
        let can_undo = st.active_tab().map(|t| t.doc.can_undo()).unwrap_or(false);
        let can_redo = st.active_tab().map(|t| t.doc.can_redo()).unwrap_or(false);
        let in_hex = st.active_tab().is_some_and(|t| t.in_hex_mode());
        let text_ops = has_doc && !in_hex;
        let enc = st.active_tab().map(|t| t.doc.encoding);
        let lang_cur = st
            .active_tab()
            .map(|t| t.language.clone())
            .unwrap_or_default();
        let syntax_langs: Vec<String> = st.syntax.languages().to_vec();
        let eol_cur = st.active_tab().map(|t| t.doc.eol);
        let has_bookmarks = st
            .active_tab()
            .map(|t| !t.bookmarks.is_empty())
            .unwrap_or(false);
        let modal = self.local.modal;
        let pending = &mut self.local.pending;

        ui.menu_button("File", |ui| {
            ui.set_min_width(250.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            if menu_btn(ui, "New File", "Ctrl+N", true) {
                pending.push(Cmd::NewFile);
                ui.close();
            }
            if menu_btn(ui, "Open File…", "Ctrl+O", true) {
                pending.push(Cmd::OpenDialog);
                ui.close();
            }
            if menu_btn(ui, "Open Folder…", "", true) {
                pending.push(Cmd::OpenFolderDialog);
                ui.close();
            }
            ui.menu_button("Open Recent", |ui| {
                ui.set_min_width(300.0);
                if recent.is_empty() {
                    ui.add_enabled(false, egui::Button::new("No recent files"));
                } else {
                    for p in &recent {
                        let path = PathBuf::from(p);
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| p.clone());
                        if ui.button(name).on_hover_text(p).clicked() {
                            pending.push(Cmd::OpenPath(path));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if menu_btn(ui, "Clear Recent", "", true) {
                        pending.push(Cmd::ClearRecent);
                        ui.close();
                    }
                }
            });
            ui.separator();
            if menu_btn(ui, "Save", "Ctrl+S", has_doc) {
                pending.push(Cmd::Save);
                ui.close();
            }
            if menu_btn(ui, "Save As…", "Ctrl+Shift+S", has_doc) {
                pending.push(Cmd::SaveAs);
                ui.close();
            }
            if menu_btn(ui, "Save All", "", has_doc) {
                pending.push(Cmd::SaveAll);
                ui.close();
            }
            if menu_btn(ui, "Reload from Disk", "", has_path) {
                pending.push(Cmd::ReloadFromDisk);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Print Preview…", "", has_doc && !in_hex) {
                pending.push(Cmd::PrintPreview);
                ui.close();
            }
            if menu_btn(ui, "Print…", "Ctrl+P", has_doc && !in_hex) {
                pending.push(Cmd::PrintNow);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Close Tab", "Ctrl+W", has_doc) {
                pending.push(Cmd::CloseActive);
                ui.close();
            }
            if menu_btn(ui, "Close All Tabs", "", has_doc) {
                pending.push(Cmd::CloseAll);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Exit", "Ctrl+Q", true) {
                pending.push(Cmd::Quit);
                ui.close();
            }
        });

        ui.menu_button("Edit", |ui| {
            ui.set_min_width(260.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            if menu_btn(ui, "Undo", "Ctrl+Z", can_undo && text_ops) {
                pending.push(Cmd::Undo);
                ui.close();
            }
            if menu_btn(ui, "Redo", "Ctrl+Y", can_redo && text_ops) {
                pending.push(Cmd::Redo);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Cut", "Ctrl+X", has_sel && text_ops) {
                pending.push(Cmd::Cut);
                ui.close();
            }
            if menu_btn(ui, "Copy", "Ctrl+C", has_sel && text_ops) {
                pending.push(Cmd::Copy);
                ui.close();
            }
            if menu_btn(ui, "Paste", "Ctrl+V", text_ops) {
                pending.push(Cmd::Paste);
                ui.close();
            }
            if menu_btn(ui, "Select All", "Ctrl+A", text_ops) {
                pending.push(Cmd::SelectAll);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Duplicate Line", "Ctrl+D", text_ops) {
                pending.push(Cmd::DuplicateLine);
                ui.close();
            }
            if menu_btn(ui, "Delete Line", "Ctrl+Shift+K", text_ops) {
                pending.push(Cmd::DeleteLine);
                ui.close();
            }
            if menu_btn(ui, "Move Line Up", "Alt+↑", text_ops) {
                pending.push(Cmd::MoveLineUp);
                ui.close();
            }
            if menu_btn(ui, "Move Line Down", "Alt+↓", text_ops) {
                pending.push(Cmd::MoveLineDown);
                ui.close();
            }
            if menu_btn(ui, "Toggle Comment", "Ctrl+/", text_ops) {
                pending.push(Cmd::ToggleComment);
                ui.close();
            }
            ui.separator();
            ui.menu_button("Convert Case", |ui| {
                ui.set_min_width(210.0);
                ui.spacing_mut().button_padding = vec2(10.0, 5.0);
                for (label, mode) in [
                    ("UPPERCASE", CaseMode::Upper),
                    ("lowercase", CaseMode::Lower),
                    ("Title Case", CaseMode::Title),
                    ("iNVERT cASE", CaseMode::Invert),
                ] {
                    if menu_btn(ui, label, "", text_ops) {
                        pending.push(Cmd::ChangeCase(mode));
                        ui.close();
                    }
                }
            });
            ui.menu_button("Style Tokens", |ui| {
                // Notepad++ style: "Style 1 … Style 5" wrap the selection in a
                // colour marker pair; "Clear 1 … Clear 5" remove that pair again.
                ui.set_min_width(240.0);
                ui.spacing_mut().button_padding = vec2(10.0, 5.0);
                for m in crate::core::fmt::BUILTIN_MARKERS {
                    let n = crate::core::fmt::slot_of(&m).unwrap_or(0);
                    if menu_btn(
                        ui,
                        &format!("Style {n}: {}", m.label),
                        "",
                        text_ops && has_sel,
                    ) {
                        pending.push(Cmd::StyleSelection {
                            open: m.open.to_string(),
                            close: m.close.to_string(),
                        });
                        ui.close();
                    }
                }
                ui.separator();
                for m in crate::core::fmt::BUILTIN_MARKERS {
                    let n = crate::core::fmt::slot_of(&m).unwrap_or(0);
                    if menu_btn(ui, &format!("Clear {n}: {}", m.label), "", text_ops) {
                        pending.push(Cmd::ClearSelectionStyle {
                            open: m.open.to_string(),
                            close: m.close.to_string(),
                        });
                        ui.close();
                    }
                }
            });
            ui.menu_button("Sort Lines", |ui| {
                ui.set_min_width(270.0);
                ui.spacing_mut().button_padding = vec2(10.0, 5.0);
                let options = [
                    ("Ascending", true, false, false),
                    ("Descending", false, false, false),
                    ("Ascending (ignore case)", true, true, false),
                    ("Descending (ignore case)", false, true, false),
                    ("Ascending, remove duplicates", true, true, true),
                ];
                for (label, ascending, ignore_case, unique) in options {
                    if menu_btn(ui, label, "", text_ops) {
                        pending.push(Cmd::SortLines {
                            ascending,
                            ignore_case,
                            unique,
                        });
                        ui.close();
                    }
                }
            });
            if menu_btn(ui, "Tabs → Spaces", "", text_ops) {
                pending.push(Cmd::ConvertTabsToSpaces);
                ui.close();
            }
            if menu_btn(ui, "Spaces → Tabs", "", text_ops) {
                pending.push(Cmd::ConvertSpacesToTabs);
                ui.close();
            }
            if menu_btn(ui, "Trim Trailing Whitespace", "", text_ops) {
                pending.push(Cmd::TrimTrailing);
                ui.close();
            }
            ui.separator();
            ui.menu_button("Line Endings", |ui| {
                ui.set_min_width(180.0);
                ui.spacing_mut().button_padding = vec2(10.0, 5.0);
                for e in Eol::all() {
                    let mark = if eol_cur == Some(e) { "✓ " } else { "   " };
                    if ui.button(format!("{mark}{}", e.label())).clicked() {
                        pending.push(Cmd::SetEol(e));
                        ui.close();
                    }
                }
            });
        });

        ui.menu_button("Search", |ui| {
            ui.set_min_width(250.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            if menu_btn(ui, "Find…", "Ctrl+F", text_ops) {
                pending.push(Cmd::Find);
                ui.close();
            }
            if menu_btn(ui, "Replace…", "Ctrl+H", text_ops) {
                pending.push(Cmd::Replace);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Show All Matches", "Ctrl+Shift+L", text_ops) {
                pending.push(Cmd::ShowFindResults);
                ui.close();
            }
            if menu_btn(ui, "Find Next", "F3", text_ops) {
                pending.push(Cmd::FindNext);
                ui.close();
            }
            if menu_btn(ui, "Find Previous", "Shift+F3", text_ops) {
                pending.push(Cmd::FindPrev);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Find in Files…", "Ctrl+Shift+F", true) {
                pending.push(Cmd::FindInFiles);
                ui.close();
            }
            if menu_btn(ui, "Go to Line…", "Ctrl+G", has_doc) {
                pending.push(Cmd::GoToLine);
                ui.close();
            }
            ui.separator();
            ui.menu_button("Bookmarks", |ui| {
                ui.set_min_width(210.0);
                ui.spacing_mut().button_padding = vec2(10.0, 5.0);
                if menu_btn(ui, "Toggle Bookmark", "Ctrl+F2", text_ops) {
                    pending.push(Cmd::ToggleBookmark);
                    ui.close();
                }
                if menu_btn(ui, "Next Bookmark", "F2", has_bookmarks && text_ops) {
                    pending.push(Cmd::NextBookmark);
                    ui.close();
                }
                if menu_btn(
                    ui,
                    "Previous Bookmark",
                    "Shift+F2",
                    has_bookmarks && text_ops,
                ) {
                    pending.push(Cmd::PrevBookmark);
                    ui.close();
                }
                if menu_btn(ui, "Clear Bookmarks", "", has_bookmarks && text_ops) {
                    pending.push(Cmd::ClearBookmarks);
                    ui.close();
                }
            });
        });

        ui.menu_button("View", |ui| {
            ui.set_min_width(260.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            let toggle =
                |label: &str, on: bool, cmd: Cmd, pending: &mut ActionQueue, ui: &mut Ui| {
                    if ui
                        .button(format!("{}  {}", if on { "✓" } else { "  " }, label))
                        .clicked()
                    {
                        pending.push(cmd);
                        ui.close();
                    }
                };
            let s = st.settings.clone();
            toggle(
                "Sidebar",
                s.sidebar_visible,
                Cmd::ToggleSidebar,
                pending,
                ui,
            );
            toggle("Word Wrap", s.word_wrap, Cmd::ToggleWordWrap, pending, ui);
            toggle(
                "Show Whitespace",
                s.show_whitespace,
                Cmd::ToggleWhitespace,
                pending,
                ui,
            );
            toggle("Minimap", s.show_minimap, Cmd::ToggleMinimap, pending, ui);
            let md_tab = st.active_tab().is_some_and(is_markdown_tab);
            ui.add_enabled_ui(md_tab, |ui| {
                toggle(
                    "Markdown Preview",
                    self.local.markdown_preview,
                    Cmd::ToggleMarkdownPreview,
                    pending,
                    ui,
                );
            });
            toggle(
                "Highlight Current Line",
                s.highlight_current_line,
                Cmd::ToggleCurrentLine,
                pending,
                ui,
            );
            ui.separator();
            toggle("Hex Mode", in_hex, Cmd::ToggleHex, pending, ui);
            ui.separator();
            ui.menu_button("Language", |ui| {
                ui.set_min_width(220.0);
                ui.spacing_mut().button_padding = vec2(10.0, 4.0);
                egui::ScrollArea::vertical()
                    .max_height(340.0)
                    .show(ui, |ui| {
                        for l in &syntax_langs {
                            let mark = if *l == lang_cur { "✓ " } else { "   " };
                            if ui.button(format!("{mark}{l}")).clicked() {
                                pending.push(Cmd::SetLanguage(l.clone()));
                                ui.close();
                            }
                        }
                    });
            });
            ui.menu_button("Theme", |ui| {
                ui.set_min_width(190.0);
                for p in Palette::ALL.iter() {
                    let selected = p.name == palette.name;
                    if ui.selectable_label(selected, p.name).clicked() {
                        pending.push(Cmd::SetTheme(p.name.to_string()));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Next Theme").clicked() {
                    pending.push(Cmd::CycleTheme);
                    ui.close();
                }
            });
            ui.separator();
            if menu_btn(ui, "Zoom In", "Ctrl++", true) {
                pending.push(Cmd::ZoomIn);
                ui.close();
            }
            if menu_btn(ui, "Zoom Out", "Ctrl+-", true) {
                pending.push(Cmd::ZoomOut);
                ui.close();
            }
            if menu_btn(ui, "Reset Zoom", "Ctrl+0", true) {
                pending.push(Cmd::ZoomReset);
                ui.close();
            }
        });

        ui.menu_button("Encoding", |ui| {
            ui.set_min_width(250.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            ui.label(
                RichText::new("Convert to (save using)")
                    .size(11.0)
                    .color(palette.text_faint),
            );
            encoding_group_menus(ui, enc, pending, false);
            ui.separator();
            ui.menu_button("Reopen with Encoding", |ui| {
                ui.set_min_width(240.0);
                ui.spacing_mut().button_padding = vec2(10.0, 4.0);
                encoding_group_menus(ui, None, pending, true);
            });
            ui.separator();
            ui.label(
                RichText::new("Converting re-encodes the text on save; reopening decodes the file bytes again.")
                    .size(11.0)
                    .color(palette.text_faint),
            );
        });

        ui.menu_button("Tools", |ui| {
            ui.set_min_width(250.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            if menu_btn(ui, "Command Palette…", "Ctrl+Shift+P", true) {
                pending.push(Cmd::CommandPalette);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Settings…", "Ctrl+,", true) {
                pending.push(Cmd::OpenSettings);
                ui.close();
            }
        });

        ui.menu_button("Help", |ui| {
            ui.set_min_width(220.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            if menu_btn(ui, "Keyboard Shortcuts", "F1", true) {
                pending.push(Cmd::OpenShortcuts);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "About NotepadRS", "", true) {
                pending.push(Cmd::OpenAbout);
                ui.close();
            }
        });
        let _ = modal;
    }

    // ------------------------------------------------------------------
    // Toolbar
    // ------------------------------------------------------------------

    fn show_toolbar(&mut self, ui: &mut Ui) {
        let st = self.state;
        let palette = st.palette.clone();
        let has_doc = st.has_tab();
        let can_undo = st.active_tab().map(|t| t.doc.can_undo()).unwrap_or(false);
        let can_redo = st.active_tab().map(|t| t.doc.can_redo()).unwrap_or(false);
        let s = st.settings.clone();
        let active_path = st
            .active_tab()
            .and_then(|t| t.doc.path.as_ref().map(|p| p.display().to_string()));
        let pending = &mut self.local.pending;

        egui::Panel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(palette.toolbar_bg)
                    .inner_margin(Margin::symmetric(10, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if icons::icon_button(
                        ui,
                        Icon::NewFile,
                        "New File (Ctrl+N)",
                        true,
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::NewFile);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Open,
                        "Open File (Ctrl+O)",
                        true,
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::OpenDialog);
                    }
                    if icons::icon_button(ui, Icon::Save, "Save (Ctrl+S)", has_doc, false, &palette)
                        .clicked()
                    {
                        pending.push(Cmd::Save);
                    }
                    toolbar_sep(ui, &palette);
                    if icons::icon_button(
                        ui,
                        Icon::Undo,
                        "Undo (Ctrl+Z)",
                        can_undo,
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::Undo);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Redo,
                        "Redo (Ctrl+Y)",
                        can_redo,
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::Redo);
                    }
                    toolbar_sep(ui, &palette);
                    if icons::icon_button(
                        ui,
                        Icon::Find,
                        "Find (Ctrl+F)",
                        has_doc,
                        st.find.open,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::Find);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Replace,
                        "Replace (Ctrl+H)",
                        has_doc,
                        st.find.open && st.find.replace_open,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::Replace);
                    }
                    toolbar_sep(ui, &palette);
                    if icons::icon_button(
                        ui,
                        Icon::Sidebar,
                        "Toggle Sidebar (Ctrl+B)",
                        true,
                        s.sidebar_visible,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::ToggleSidebar);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Wrap,
                        "Toggle Word Wrap",
                        true,
                        s.word_wrap,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::ToggleWordWrap);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Whitespace,
                        "Show Whitespace Characters",
                        true,
                        s.show_whitespace,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::ToggleWhitespace);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Minimap,
                        "Toggle Minimap",
                        true,
                        s.show_minimap,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::ToggleMinimap);
                    }
                    let md_tab = st.active_tab().is_some_and(is_markdown_tab);
                    if icons::icon_button(
                        ui,
                        Icon::Preview,
                        "Markdown Preview (Ctrl+Shift+V)",
                        md_tab,
                        md_tab && self.local.markdown_preview,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::ToggleMarkdownPreview);
                    }
                    toolbar_sep(ui, &palette);
                    if icons::icon_button(
                        ui,
                        Icon::Palette,
                        "Command Palette (Ctrl+Shift+P)",
                        true,
                        self.local.palette_ui.is_some(),
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::CommandPalette);
                    }

                    if let Some(path) = &active_path {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(4.0);
                            let short = shorten_path(path, 64);
                            ui.label(RichText::new(short).size(11.5).color(palette.text_faint))
                                .on_hover_text(path);
                        });
                    }
                });
            });
    }

    // ------------------------------------------------------------------
    // Tabs
    // ------------------------------------------------------------------

    fn show_tabs_bar(&mut self, ui: &mut Ui) {
        let st = self.state;
        if st.tabs.is_empty() {
            return;
        }
        let palette = st.palette.clone();
        let active = st.active;
        let tabs_info: Vec<(String, bool, Option<PathBuf>)> = st
            .tabs
            .iter()
            .map(|t| (t.doc.display_name.clone(), t.is_dirty(), t.doc.path.clone()))
            .collect();
        let pending = &mut self.local.pending;

        egui::Panel::top("tabs_bar")
            .frame(
                egui::Frame::new()
                    .fill(palette.tab_inactive_bg)
                    .inner_margin(Margin {
                        left: 8,
                        right: 8,
                        top: 6,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("tabs_scroll")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                            for (i, (title, dirty, path)) in tabs_info.iter().enumerate() {
                                let click = draw_tab(
                                    ui,
                                    &palette,
                                    title,
                                    *dirty,
                                    i == active,
                                    path.as_deref(),
                                );
                                if click.close || click.middle {
                                    pending.push(Cmd::CloseTab(i));
                                } else if click.clicked {
                                    pending.push(Cmd::SelectTab(i));
                                }
                            }
                            ui.add_space(2.0);
                            if icons::icon_button(
                                ui,
                                Icon::NewFile,
                                "New File (Ctrl+N)",
                                true,
                                false,
                                &palette,
                            )
                            .clicked()
                            {
                                pending.push(Cmd::NewFile);
                            }
                        });
                    });
            });
    }

    // ------------------------------------------------------------------
    // Find / replace bar
    // ------------------------------------------------------------------

    fn show_find_bar(&mut self, ui: &mut Ui) {
        let st = self.state;
        if !st.find.open || !st.has_tab() || st.active_tab().is_some_and(|t| t.in_hex_mode()) {
            return;
        }
        let palette = st.palette.clone();
        let local = &mut *self.local;
        let query = &mut local.find_query;
        let replacement = &mut local.find_replacement;
        let opts = &mut local.find_opts;
        let focus = &mut local.find_focus;
        let pending = &mut local.pending;
        let find = &st.find;
        let mono = FontId::new(13.0, FontFamily::Monospace);
        let input_margin = Margin::symmetric(8, 5);

        egui::Panel::top("find_bar")
            .frame(
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .inner_margin(Margin::symmetric(12, 7))
                    .stroke(Stroke::new(1.0, palette.border)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
                let mut changed_opts = false;
                if ui.input_mut(|i| i.consume_key(Modifiers::ALT, Key::R)) {
                    opts.regex = !opts.regex;
                    changed_opts = true;
                }
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 26.0), Sense::hover());
                    icons::draw_icon(
                        &ui.painter_at(r),
                        r.center(),
                        16.0,
                        Icon::Find,
                        palette.text_dim,
                    );
                    let resp = ui.add(
                        egui::TextEdit::singleline(query)
                            .id_salt("find_query")
                            .hint_text("Find")
                            .desired_width(260.0)
                            .font(mono.clone())
                            .margin(input_margin),
                    );
                    text_edit_context_menu(ui, &resp, query);
                    if *focus == Some(FocusTarget::Query) {
                        resp.request_focus();
                        *focus = None;
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        let shift = ui.input(|i| i.modifiers.shift);
                        pending.push(if shift { Cmd::FindPrev } else { Cmd::FindNext });
                        *focus = Some(FocusTarget::Query);
                    }

                    // Match counter / error from the engine's last search.
                    let (label, color) = if let Some(err) = &find.error {
                        (format!("Invalid: {err}"), palette.danger)
                    } else if query.is_empty() {
                        (String::new(), palette.text_faint)
                    } else if find.matches.is_empty() {
                        ("No results".to_string(), palette.text_faint)
                    } else {
                        let cur = find.current.map(|c| c + 1).unwrap_or(0);
                        (
                            format!("{} of {}", cur, find.matches.len()),
                            if cur == 0 {
                                palette.text_dim
                            } else {
                                palette.text
                            },
                        )
                    };
                    ui.add_sized(
                        vec2(110.0, 24.0),
                        egui::Label::new(RichText::new(label).size(12.0).color(color)).truncate(),
                    );

                    let results_open = local.find_results_open;
                    if icons::icon_button(
                        ui,
                        Icon::List,
                        "Show all matching lines (Ctrl+Shift+L)",
                        !find.matches.is_empty(),
                        results_open,
                        &palette,
                    )
                    .clicked()
                    {
                        local.find_results_open = !results_open;
                    }
                    if icons::icon_button(
                        ui,
                        Icon::ChevronUp,
                        "Previous match (Shift+Enter)",
                        !find.matches.is_empty(),
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::FindPrev);
                        *focus = Some(FocusTarget::Query);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::ChevronDown,
                        "Next match (Enter)",
                        !find.matches.is_empty(),
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::FindNext);
                        *focus = Some(FocusTarget::Query);
                    }

                    ui.add_space(4.0);
                    if toggle_chip(ui, "Aa", opts.case_sensitive, "Match case", &palette) {
                        opts.case_sensitive = !opts.case_sensitive;
                        changed_opts = true;
                    }
                    if toggle_chip(ui, "W", opts.whole_word, "Match whole word", &palette) {
                        opts.whole_word = !opts.whole_word;
                        changed_opts = true;
                    }
                    if toggle_chip(ui, ".*", opts.regex, "Regular expression (Alt+R)", &palette) {
                        opts.regex = !opts.regex;
                        changed_opts = true;
                    }
                    if changed_opts {
                        *focus = Some(FocusTarget::Query);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icons::icon_button(ui, Icon::Close, "Close (Esc)", true, false, &palette)
                            .clicked()
                        {
                            pending.push(Cmd::CloseFind);
                        }
                    });
                });

                if find.replace_open {
                    ui.horizontal(|ui| {
                        ui.add_space(26.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(replacement)
                                .id_salt("replace_field")
                                .hint_text("Replace with")
                                .desired_width(260.0)
                                .font(mono.clone())
                                .margin(input_margin),
                        );
                        text_edit_context_menu(ui, &resp, replacement);
                        if *focus == Some(FocusTarget::Replace) {
                            resp.request_focus();
                            *focus = None;
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            pending.push(Cmd::ReplaceOne);
                            *focus = Some(FocusTarget::Replace);
                        }
                        if icons::secondary_button(ui, "Replace", &palette)
                            .on_hover_text("Replace the current match (Enter)")
                            .clicked()
                        {
                            pending.push(Cmd::ReplaceOne);
                        }
                        if icons::secondary_button(ui, "Replace All", &palette)
                            .on_hover_text("Replace every match")
                            .clicked()
                        {
                            pending.push(Cmd::ReplaceAll);
                        }
                        ui.label(
                            RichText::new("Regex: $1 / ${name} groups, \\n \\t \\xHH escapes")
                                .size(11.0)
                                .color(palette.text_faint),
                        );
                    });
                }
            });
    }

    // ------------------------------------------------------------------
    // Status bar
    // ------------------------------------------------------------------

    fn show_status_bar(&mut self, ui: &mut Ui) {
        let st = self.state;
        let palette = st.palette.clone();
        let renderer = st.renderer;
        let renderer_info = st.renderer_info.clone();
        let enc_cur = st.active_tab().map(|t| t.doc.encoding);
        let info = st.active_tab().map(|tab| {
            let (line, col) = tab.doc.line_col(tab.doc.cursor);
            (
                line + 1,
                col + 1,
                tab.doc.selection().map(|(s, e)| e - s),
                tab.doc.len_lines(),
                tab.doc.eol,
                tab.doc.encoding.label(),
                tab.language.clone(),
                tab.doc.is_large(),
                tab.doc.size_label(),
                tab.in_hex_mode(),
            )
        });
        let tab_count = st.tabs.len();
        let syntax_langs: Vec<String> = st.syntax.languages().to_vec();
        let pending = &mut self.local.pending;

        // The status bar is the bottom-most chrome surface, so its frame carries the
        // rounded bottom window corners (square while maximized).
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        let corner = crate::core::window_chrome::current_corner_radius(
            st.settings.rounded_corners,
            maximized,
        ) as u8;
        egui::Panel::bottom("status_bar")
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .corner_radius(CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: corner,
                        se: corner,
                    })
                    .inner_margin(Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (dot, label) = match renderer {
                        RendererKind::Auto => (
                            palette.success,
                            format!("Auto · {}", short_backend(&renderer_info)),
                        ),
                        RendererKind::Gpu => (
                            palette.success,
                            format!("GPU · {}", short_backend(&renderer_info)),
                        ),
                        RendererKind::Cpu => {
                            (palette.warning, "CPU · software rasterizer".to_string())
                        }
                    };
                    icons::status_dot(ui, dot, &label, palette.text_dim)
                        .on_hover_text(format!("Active renderer: {renderer_info}"));

                    if let Some((line, col, sel, lines, eol, enc, lang, is_large, size, in_hex)) = info {
                        if in_hex {
                            status_text(ui, "HEX", palette.accent)
                                .on_hover_text("Hex edit mode — Ctrl+Shift+H to return to the text view");
                        }
                        if is_large {
                            icons::status_dot(ui, palette.warning, &format!("Large file · {size}"), palette.warning)
                                .on_hover_text(
                                    "Large-file mode: syntax highlighting and word wrap are disabled to keep scrolling and editing responsive on huge files.",
                                );
                        }
                        status_text(ui, &format!("Ln {line}, Col {col}"), palette.text_dim);
                        match sel {
                            Some(n) => {
                                status_text(ui, &format!("Sel {n}"), palette.accent);
                            }
                            None => {
                                status_text(ui, &format!("{lines} lines"), palette.text_dim);
                            }
                        }
                        status_text(ui, &size, palette.text_faint)
                            .on_hover_text("Document size in memory / on disk");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            ui.menu_button(
                                RichText::new(lang.clone()).color(palette.text).size(12.0),
                                |ui| {
                                    ui.spacing_mut().button_padding = vec2(8.0, 3.0);
                                    egui::ScrollArea::vertical()
                                        .max_height(340.0)
                                        .show(ui, |ui| {
                                            for l in &syntax_langs {
                                                if ui.selectable_label(*l == lang, l).clicked() {
                                                    pending.push(Cmd::SetLanguage(l.clone()));
                                                    ui.close();
                                                }
                                            }
                                        });
                                },
                            )
                            .response
                            .on_hover_text("Syntax highlighting language");

                            ui.menu_button(
                                RichText::new(eol.label()).color(palette.text_dim).size(12.0),
                                |ui| {
                                    for e in Eol::all() {
                                        let desc = match e {
                                            Eol::Lf => "LF  (\\n)",
                                            Eol::Crlf => "CRLF  (\\r\\n)",
                                            Eol::Cr => "CR  (\\r)",
                                        };
                                        if ui.selectable_label(e == eol, desc).clicked() {
                                            pending.push(Cmd::SetEol(e));
                                            ui.close();
                                        }
                                    }
                                },
                            )
                            .response
                            .on_hover_text("Line ending style");

                            ui.menu_button(
                                RichText::new(enc).color(palette.text_dim).size(12.0),
                                |ui| {
                                    ui.set_min_width(230.0);
                                    ui.spacing_mut().button_padding = vec2(10.0, 5.0);
                                    encoding_group_menus(ui, enc_cur, pending, false);
                                    ui.separator();
                                    ui.menu_button("Reopen with Encoding", |ui| {
                                        ui.set_min_width(220.0);
                                        ui.spacing_mut().button_padding = vec2(10.0, 4.0);
                                        encoding_group_menus(ui, None, pending, true);
                                    });
                                },
                            )
                            .response
                            .on_hover_text("File encoding — click to convert or reopen with another encoding");
                        });
                    } else {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let text = if tab_count == 0 {
                                "Ready".to_string()
                            } else {
                                format!("{tab_count} tabs")
                            };
                            status_text(ui, &text, palette.text_dim);
                        });
                    }
                });
            });
    }

    // ------------------------------------------------------------------
    // Sidebar
    // ------------------------------------------------------------------

    fn show_sidebar(&mut self, ui: &mut Ui) {
        let st = self.state;
        if !st.settings.sidebar_visible {
            return;
        }
        let palette = st.palette.clone();
        let root = st.sidebar_root.clone();
        let active_path = st.active_tab().and_then(|t| t.doc.path.clone());
        let tabs_list: Vec<(usize, String, bool)> = st
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| (i, t.doc.display_name.clone(), t.is_dirty()))
            .collect();
        let active = st.active;
        let pending = &mut self.local.pending;
        let filter = &mut self.local.sidebar_filter;
        let cache = &st.sidebar_cache;
        let expanded = &st.sidebar_expanded;

        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(238.0)
            .size_range(170.0..=440.0)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .inner_margin(Margin::symmetric(8, 10)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("EXPLORER")
                            .size(11.0)
                            .strong()
                            .color(palette.text_dim),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icons::icon_button(
                            ui,
                            Icon::Folder,
                            "Open Folder…",
                            true,
                            false,
                            &palette,
                        )
                        .clicked()
                        {
                            pending.push(Cmd::OpenFolderDialog);
                        }
                    });
                });
                ui.add_space(4.0);

                match &root {
                    None => {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("No folder is open.")
                                .size(12.5)
                                .color(palette.text_dim),
                        );
                        ui.add_space(8.0);
                        if icons::secondary_button(ui, "Open Folder…", &palette).clicked() {
                            pending.push(Cmd::OpenFolderDialog);
                        }
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Open a folder to browse its files and open them in tabs.",
                            )
                            .size(11.5)
                            .color(palette.text_faint),
                        );
                    }
                    Some(root_dir) => {
                        let root_name = root_dir
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| root_dir.display().to_string());
                        ui.label(
                            RichText::new(root_name)
                                .size(12.5)
                                .strong()
                                .color(palette.text),
                        );
                        ui.add_space(4.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(filter)
                                .id_salt("sidebar_filter")
                                .hint_text("Filter files…")
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(8, 4)),
                        );
                        text_edit_context_menu(ui, &resp, filter);
                        ui.add_space(4.0);
                        let tree_h = (ui.available_height() * 0.52).max(140.0);
                        egui::ScrollArea::vertical()
                            .id_salt("tree_scroll")
                            .max_height(tree_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                tree_dir(
                                    ui,
                                    root_dir,
                                    0,
                                    cache,
                                    expanded,
                                    filter.as_str(),
                                    active_path.as_deref(),
                                    pending,
                                    &palette,
                                );
                            });
                    }
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(2.0);
                ui.label(
                    RichText::new("OPEN EDITORS")
                        .size(11.0)
                        .strong()
                        .color(palette.text_dim),
                );
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("open_editors_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        if tabs_list.is_empty() {
                            ui.label(
                                RichText::new("No open documents")
                                    .size(12.0)
                                    .color(palette.text_faint),
                            );
                        }
                        for (idx, title, dirty) in &tabs_list {
                            if editor_row(ui, &palette, title, *dirty, *idx == active).clicked() {
                                pending.push(Cmd::SelectTab(*idx));
                            }
                        }
                    });
            });
    }

    // ------------------------------------------------------------------
    // Central editor area / welcome screen
    // ------------------------------------------------------------------

    fn show_central(&mut self, ui: &mut Ui) {
        let st = self.state;
        let palette = st.palette.clone();
        let settings = &st.settings;
        let syntax = &st.syntax;
        let find = &st.find;
        let renderer = st.renderer;
        let keyboard_blocked =
            self.local.text_focus_at_frame_start || self.local.overlay_at_frame_start;
        let tabs = &st.tabs;
        let active = st.active;
        let recent: Vec<PathBuf> = st
            .settings
            .recent_files
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .take(8)
            .collect();

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette.editor_bg)
                    .inner_margin(Margin::same(0)),
            )
            .show(ui, |ui| {
                let local = &mut *self.local;
                if tabs.is_empty() {
                    draw_welcome(ui, &palette, &recent, &mut local.pending);
                    return;
                }
                let active = active.min(tabs.len() - 1);
                let tab = &tabs[active];
                let UiLocal {
                    views,
                    hex_scroll,
                    pending,
                    md_cache,
                    markdown_preview,
                    ..
                } = local;
                // Drop view caches of closed tabs.
                views.retain(|id, _| tabs.iter().any(|t| t.id == *id));
                let slot = views.entry(tab.id).or_insert_with(ViewSlot::new);
                if slot.seen_invalidate != tab.invalidate_seq {
                    slot.view.invalidate();
                    slot.seen_invalidate = tab.invalidate_seq;
                }
                if slot.seen_reveal != tab.reveal_seq {
                    slot.view.reveal_cursor();
                    slot.seen_reveal = tab.reveal_seq;
                }
                let mut ops: Vec<EditorOp> = Vec::new();
                // Colour-marker spans for the Style Token format markers (skipped for
                // very large documents where scanning every frame would be costly).
                let marker_spans = if tab.doc.is_large() {
                    Vec::new()
                } else {
                    crate::core::fmt::colored_spans(&tab.doc)
                };
                if let Some(hex) = tab.hex.as_ref() {
                    let scroll = hex_scroll.entry(tab.id).or_insert(0);
                    let env = EditorEnv {
                        palette: &palette,
                        font_size: settings.font_size,
                        word_wrap: false,
                        show_whitespace: false,
                        show_minimap: false,
                        highlight_current_line: false,
                        tab_width: settings.tab_width,
                        insert_spaces: settings.insert_spaces,
                        auto_indent: false,
                        language: &tab.language,
                        syntect_theme: palette.syntect_theme,
                        disable_syntax: true,
                        find: None,
                        renderer,
                        keyboard_enabled: !keyboard_blocked,
                        bookmarks: &[],
                        folds: &tab.folds,
                        markers: &[],
                    };
                    hex::show(ui, hex, scroll, &env, &mut ops);
                } else {
                    let env = EditorEnv {
                        palette: &palette,
                        font_size: settings.font_size,
                        word_wrap: settings.word_wrap,
                        show_whitespace: settings.show_whitespace,
                        show_minimap: settings.show_minimap,
                        highlight_current_line: settings.highlight_current_line,
                        tab_width: settings.tab_width,
                        insert_spaces: settings.insert_spaces,
                        auto_indent: settings.auto_indent,
                        language: &tab.language,
                        syntect_theme: palette.syntect_theme,
                        disable_syntax: tab.doc.is_large(),
                        find: if find.open && !find.query.is_empty() && find.error.is_none() {
                            Some(FindPaint {
                                matches: &find.matches,
                                current: find.current,
                            })
                        } else {
                            None
                        },
                        renderer,
                        keyboard_enabled: !keyboard_blocked,
                        bookmarks: &tab.bookmarks,
                        folds: &tab.folds,
                        markers: &marker_spans,
                    };
                    let show_preview = *markdown_preview && is_markdown_tab(tab);
                    if show_preview {
                        // Side-by-side: editor on the left, rendered Markdown on the right.
                        let full = ui.available_rect_before_wrap();
                        let divider = 1.0f32;
                        let preview_w = (full.width() * 0.46)
                            .clamp(260.0, 820.0)
                            .min((full.width() - 260.0).max(0.0));
                        let editor_rect = Rect::from_min_max(
                            full.min,
                            pos2(full.right() - preview_w - divider, full.bottom()),
                        );
                        let preview_rect = Rect::from_min_max(
                            pos2(full.right() - preview_w, full.top()),
                            full.max,
                        );
                        md_cache.ensure(tab.id, tab.doc.version, tab.doc.len_chars(), || {
                            tab.doc.rope.to_string()
                        });
                        let blocks = &md_cache.blocks;
                        ui.scope_builder(egui::UiBuilder::new().max_rect(editor_rect), |ui| {
                            editor::show(ui, &tab.doc, &mut slot.view, syntax, &env, &mut ops);
                        });
                        let painter = ui.painter_at(full);
                        painter.rect_filled(
                            Rect::from_min_max(
                                pos2(editor_rect.right(), full.top()),
                                pos2(editor_rect.right() + divider, full.bottom()),
                            ),
                            0.0,
                            palette.border,
                        );
                        ui.scope_builder(egui::UiBuilder::new().max_rect(preview_rect), |ui| {
                            egui::Frame::new()
                                .fill(palette.editor_bg)
                                .inner_margin(Margin::same(0))
                                .show(ui, |ui| {
                                    ui.set_min_size(preview_rect.size());
                                    ui.horizontal(|ui| {
                                        ui.add_space(14.0);
                                        let (r, _) = ui
                                            .allocate_exact_size(vec2(16.0, 24.0), Sense::hover());
                                        icons::draw_icon(
                                            &ui.painter_at(r),
                                            r.center(),
                                            14.0,
                                            Icon::Preview,
                                            palette.text_faint,
                                        );
                                        ui.label(
                                            RichText::new("MARKDOWN PREVIEW")
                                                .size(10.5)
                                                .color(palette.text_faint),
                                        );
                                    });
                                    ui.add_space(2.0);
                                    let (line, _) = ui.allocate_exact_size(
                                        vec2(preview_rect.width().max(1.0), 1.0),
                                        Sense::hover(),
                                    );
                                    ui.painter().rect_filled(line, 0.0, palette.border);
                                    egui::ScrollArea::vertical()
                                        .id_salt("md_preview_scroll")
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            ui.add_space(12.0);
                                            ui.horizontal(|ui| {
                                                ui.add_space(16.0);
                                                ui.vertical(|ui| {
                                                    ui.set_max_width(
                                                        (preview_rect.width() - 32.0).max(80.0),
                                                    );
                                                    markdown::show_blocks(
                                                        ui,
                                                        blocks,
                                                        &palette,
                                                        settings.font_size,
                                                    );
                                                    ui.add_space(28.0);
                                                });
                                            });
                                        });
                                });
                        });
                    } else {
                        editor::show(ui, &tab.doc, &mut slot.view, syntax, &env, &mut ops);
                    }
                }
                if !ops.is_empty() {
                    pending.push(Action::Ops(ops));
                }
            });
    }

    // ------------------------------------------------------------------
    // Overlays: goto, palette, toasts, dialogs
    // ------------------------------------------------------------------

    /// Chrome configuration for self-drawn dialogs (close side follows the window
    /// button layout, button look follows the GNOME / standard window button style).
    fn dialog_chrome(&self) -> DialogChrome {
        let close_on_left = self
            .local
            .chrome
            .left
            .contains(&crate::core::window_chrome::WindowButton::Close);
        DialogChrome {
            style: self.local.button_style,
            close_on_left,
        }
    }

    /// Independent window listing every match of the current search. Clicking a row
    /// selects that match in the editor (and scrolls it into view).
    fn show_find_results(&mut self, ctx: &egui::Context) {
        if !self.local.find_results_open {
            return;
        }
        let st = self.state;
        let palette = st.palette.clone();
        let find = &st.find;
        let tab = st.active_tab();
        let chrome = self.dialog_chrome();
        let row_h = 22.0f32;
        let (open, _) = show_dialog(
            ctx,
            &palette,
            chrome,
            egui::Id::new("find_results_window"),
            "Search Results",
            vec2(600.0, 420.0),
            vec2(360.0, 200.0),
            |ui| {
                let total = find.matches.len();
                ui.horizontal(|ui| {
                    if let Some(err) = &find.error {
                        ui.label(
                            RichText::new(format!("Invalid pattern: {err}"))
                                .size(12.5)
                                .color(palette.danger),
                        );
                    } else if find.query.is_empty() {
                        ui.label(
                            RichText::new("No search query")
                                .size(12.5)
                                .color(palette.text_dim),
                        );
                    } else {
                        ui.label(
                            RichText::new(format!("{} matches", format_count(total)))
                                .size(12.5)
                                .strong()
                                .color(palette.text),
                        );
                        ui.label(
                            RichText::new(format!("for “{}”", find.query))
                                .size(12.5)
                                .color(palette.text_dim),
                        );
                    }
                    if find.current.is_some() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{}/{}", find.current.unwrap() + 1, total))
                                    .size(12.0)
                                    .color(palette.text_faint),
                            );
                        });
                    }
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(2.0);
                let Some(tab) = tab else {
                    ui.label(
                        RichText::new("No active document")
                            .size(12.5)
                            .color(palette.text_dim),
                    );
                    return;
                };
                if total == 0 || find.error.is_some() {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(if find.error.is_some() {
                            "Fix the pattern to see matches."
                        } else if find.query.is_empty() {
                            "Type a query in the Find bar (Ctrl+F) to list matches here."
                        } else {
                            "No matches found."
                        })
                        .size(12.5)
                        .color(palette.text_dim),
                    );
                    return;
                }
                let doc = &tab.doc;
                let mono = FontId::new(12.5, FontFamily::Monospace);
                let current = find.current;
                let pending = &mut self.local.pending;
                let mut clicked: Option<usize> = None;
                let avail_h = (ui.available_height() - 8.0).max(80.0);
                egui::ScrollArea::vertical()
                    .id_salt("find_results_scroll")
                    .auto_shrink([false, false])
                    .max_height(avail_h)
                    .show_rows(ui, row_h, total, |ui, range| {
                        for idx in range {
                            let Some(m) = find.matches.get(idx) else {
                                continue;
                            };
                            let (line, col) = doc.line_col(m.start);
                            let line_start = doc.rope.line_to_char(line);
                            let text =
                                line_preview(doc, line, m.start - line_start, m.end - line_start);
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width().max(1.0), row_h),
                                Sense::click(),
                            );
                            let painter = ui.painter_at(rect);
                            let is_cur = current == Some(idx);
                            if is_cur {
                                painter.rect_filled(rect, 3.0, palette.accent_soft);
                            } else if resp.hovered() {
                                painter.rect_filled(rect, 3.0, palette.hover);
                            }
                            let num_color = if is_cur {
                                palette.text
                            } else {
                                palette.text_faint
                            };
                            let num = format!("{}", line + 1);
                            let ng = painter.layout_no_wrap(num, mono.clone(), num_color);
                            painter.galley(
                                pos2(
                                    rect.left() + 44.0 - ng.size().x,
                                    rect.center().y - ng.size().y * 0.5,
                                ),
                                ng,
                                num_color,
                            );
                            let sep_x = rect.left() + 52.0;
                            painter.line_segment(
                                [
                                    pos2(sep_x, rect.top() + 3.0),
                                    pos2(sep_x, rect.bottom() - 3.0),
                                ],
                                Stroke::new(1.0, palette.border),
                            );
                            // Line text with the matched span highlighted.
                            let text_x = sep_x + 8.0;
                            let clip = painter.with_clip_rect(Rect::from_min_max(
                                pos2(text_x, rect.top()),
                                pos2(rect.right() - 6.0, rect.bottom()),
                            ));
                            let base_color = if is_cur {
                                palette.text
                            } else {
                                palette.text_dim
                            };
                            let mut x = text_x;
                            let mut draw_seg = |seg: &str, color: Color32, highlight: bool| {
                                if seg.is_empty() {
                                    return;
                                }
                                let g = clip.layout_no_wrap(seg.to_string(), mono.clone(), color);
                                let w = g.size().x;
                                if highlight {
                                    clip.rect_filled(
                                        Rect::from_min_size(
                                            pos2(x - 1.0, rect.center().y - row_h * 0.5 + 2.0),
                                            vec2(w + 2.0, row_h - 4.0),
                                        ),
                                        2.0,
                                        palette.find_match,
                                    );
                                }
                                let y = rect.center().y - g.size().y * 0.5;
                                clip.galley(pos2(x, y), g, color);
                                x += w;
                            };
                            draw_seg(&text.before, base_color, false);
                            draw_seg(&text.matched, palette.text, true);
                            draw_seg(&text.after, base_color, false);
                            let resp = resp.on_hover_text(format!(
                                "Line {}, column {} — click to jump",
                                line + 1,
                                col + 1
                            ));
                            if resp.clicked() {
                                clicked = Some(idx);
                            }
                        }
                    });
                if let Some(idx) = clicked {
                    pending.push(Action::Cmd(Cmd::SelectFindMatch(idx)));
                }
            },
        );
        if !open {
            self.local.find_results_open = false;
        }
    }

    fn show_overlays(&mut self, ctx: &egui::Context) -> Option<Cmd> {
        let _st = self.state;
        self.show_find_results(ctx);
        self.show_toasts(ctx);
        let goto_cmd = self.show_goto(ctx);
        if let Some(cmd) = goto_cmd {
            return Some(cmd);
        }
        let palette_cmd = self.show_palette(ctx);
        if palette_cmd.is_some() {
            return palette_cmd;
        }
        self.show_close_confirm(ctx);
        self.show_modals(ctx);
        self.show_find_files_window(ctx);
        self.show_drop_overlay(ctx);
        None
    }

    /// Full-window highlight shown while files are dragged over the editor.
    fn show_drop_overlay(&mut self, ctx: &egui::Context) {
        let st = self.state;
        let paths: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .hovered_files
                .iter()
                .filter_map(|h| h.path.clone())
                .collect()
        });
        if paths.is_empty() {
            return;
        }
        let palette = st.palette.clone();
        let screen = ctx.content_rect();
        if screen.width() < 10.0 || screen.height() < 10.0 {
            return;
        }
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("drop_overlay"),
        ));
        painter.rect_filled(
            screen,
            0.0,
            Color32::from_black_alpha(if palette.dark { 150 } else { 110 }),
        );
        let card_w = screen.width().min(580.0);
        let card_h = 250.0;
        let card = Rect::from_center_size(screen.center(), vec2(card_w, card_h));
        painter.rect_filled(card, 18.0, palette.panel_alt);
        painter.rect_stroke(
            card,
            18.0,
            Stroke::new(2.5, palette.accent),
            StrokeKind::Inside,
        );
        painter.rect_stroke(
            card.shrink(7.0),
            13.0,
            Stroke::new(1.0, palette.accent.gamma_multiply(0.35)),
            StrokeKind::Inside,
        );
        let icon_center = pos2(card.center().x, card.top() + 76.0);
        painter.circle_filled(icon_center, 32.0, palette.accent.gamma_multiply(0.18));
        icons::draw_icon(&painter, icon_center, 30.0, Icon::Folder, palette.accent);
        painter.text(
            pos2(card.center().x, card.top() + 134.0),
            Align2::CENTER_CENTER,
            "Drop to open in NotepadRS",
            FontId::proportional(19.0),
            palette.text,
        );
        let names = if paths.len() == 1 {
            paths[0]
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| paths[0].display().to_string())
        } else {
            format!("{} items", paths.len())
        };
        painter.text(
            pos2(card.center().x, card.top() + 162.0),
            Align2::CENTER_CENTER,
            names,
            FontId::proportional(13.5),
            palette.accent,
        );
        painter.text(
            pos2(card.center().x, card.top() + 194.0),
            Align2::CENTER_CENTER,
            "Files open in new tabs  ·  folders open in the explorer sidebar",
            FontId::proportional(11.5),
            palette.text_dim,
        );
        if paths.len() > 1 {
            let list: Vec<String> = paths
                .iter()
                .take(3)
                .map(|p| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                })
                .collect();
            painter.text(
                pos2(card.center().x, card.top() + 216.0),
                Align2::CENTER_CENTER,
                format!("{}, …", list.join(", ")),
                FontId::proportional(11.0),
                palette.text_faint,
            );
        }
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        let st = self.state;
        if st.toasts.is_empty() {
            return;
        }
        let palette = st.palette.clone();
        let now = self.local.now;
        let toasts = &st.toasts;
        egui::Area::new(egui::Id::new("toasts"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-18.0, -44.0))
            .interactable(false)
            .show(ctx, |ui| {
                ui.vertical(|ui| {
                    for t in toasts {
                        let age = (now - t.born) as f32;
                        let alpha = if age > 2.9 {
                            ((3.5 - age) / 0.6).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        let dot = match t.kind {
                            ToastKind::Info => palette.accent,
                            ToastKind::Success => palette.success,
                            ToastKind::Warning => palette.warning,
                            ToastKind::Error => palette.danger,
                        };
                        egui::Frame::new()
                            .fill(palette.panel_alt.gamma_multiply(alpha))
                            .stroke(Stroke::new(
                                1.0,
                                palette.border_strong.gamma_multiply(alpha),
                            ))
                            .corner_radius(8.0)
                            .inner_margin(Margin::symmetric(12, 8))
                            .shadow(Shadow {
                                offset: [0, 4],
                                blur: 16,
                                spread: 0,
                                color: Color32::from_black_alpha((70.0 * alpha) as u8),
                            })
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                                    ui.painter().circle_filled(
                                        r.center(),
                                        3.5,
                                        dot.gamma_multiply(alpha),
                                    );
                                    ui.label(
                                        RichText::new(&t.text)
                                            .size(12.5)
                                            .color(palette.text.gamma_multiply(alpha)),
                                    );
                                });
                            });
                    }
                });
            });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// Find in Files dialog: query, folder, filters, background scan status/results.
    fn show_find_files_window(&mut self, ctx: &egui::Context) {
        let st = self.state;
        if !self.local.fif.open {
            return;
        }
        let palette = st.palette.clone();
        let chrome = self.dialog_chrome();
        let mut run = false;
        let mut replace = false;
        let mut browse = false;
        let mut open_match: Option<usize> = None;
        let (open, _) = {
            let local = &mut *self.local;
            let fif = &mut local.fif;
            let store = &st.find_files;
            show_dialog(
                ctx,
                &palette,
                chrome,
                egui::Id::new("find_files_window"),
                "Find in Files",
                vec2(780.0, 540.0),
                vec2(540.0, 360.0),
                |ui| {
                    let body_w = ui.available_width();
                    ui.spacing_mut().item_spacing = vec2(8.0, 7.0);
                    if ui.input_mut(|i| i.consume_key(Modifiers::ALT, Key::R)) {
                        fif.regex = !fif.regex;
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Find").size(12.0).color(palette.text_dim));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut fif.query)
                                .id_salt("fif_query")
                                .hint_text("Text or regular expression")
                                .desired_width((body_w - 250.0).max(160.0))
                                .margin(Margin::symmetric(8, 6)),
                        );
                        text_edit_context_menu(ui, &resp, &mut fif.query);
                        if fif.focus_query {
                            resp.request_focus();
                            fif.focus_query = false;
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            run = true;
                        }
                        if toggle_chip(ui, "Aa", fif.case_sensitive, "Case sensitive", &palette) {
                            fif.case_sensitive = !fif.case_sensitive;
                        }
                        if toggle_chip(ui, "W", fif.whole_word, "Whole word", &palette) {
                            fif.whole_word = !fif.whole_word;
                        }
                        if toggle_chip(ui, ".*", fif.regex, "Regular expression (Alt+R)", &palette)
                        {
                            fif.regex = !fif.regex;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Replace").size(12.0).color(palette.text_dim));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut fif.replacement)
                                .id_salt("fif_replacement")
                                .hint_text(
                                    "Replacement text ($1 / ${name} groups, \\n \\t escapes)",
                                )
                                .desired_width((body_w - 66.0).max(160.0))
                                .margin(Margin::symmetric(8, 6)),
                        );
                        text_edit_context_menu(ui, &resp, &mut fif.replacement);
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Folder").size(12.0).color(palette.text_dim));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut fif.folder)
                                .id_salt("fif_folder")
                                .hint_text("Folder to search")
                                .desired_width((body_w - 180.0).max(160.0))
                                .margin(Margin::symmetric(8, 6)),
                        );
                        text_edit_context_menu(ui, &resp, &mut fif.folder);
                        if icons::secondary_button(ui, "Browse…", &palette).clicked() {
                            browse = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Files").size(12.0).color(palette.text_dim));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut fif.include)
                                .id_salt("fif_include")
                                .hint_text(
                                    "Extensions, e.g. rs,txt,md — empty searches all text files",
                                )
                                .desired_width((body_w - 50.0).max(160.0))
                                .margin(Margin::symmetric(8, 6)),
                        );
                        text_edit_context_menu(ui, &resp, &mut fif.include);
                    });
                    ui.horizontal(|ui| {
                        let label = if store.scanning {
                            "Searching…"
                        } else {
                            "Find All"
                        };
                        if icons::primary_button(ui, label, &palette).clicked() && !store.scanning {
                            run = true;
                        }
                        if store.scanning {
                            ui.add_enabled(
                                false,
                                egui::Button::new(
                                    RichText::new("Replace All")
                                        .size(12.5)
                                        .color(palette.text_faint),
                                )
                                .frame(false),
                            );
                        } else if icons::secondary_button(ui, "Replace All", &palette).clicked() {
                            replace = true;
                        }
                        if let Some(status) = &store.status {
                            ui.add_space(6.0);
                            ui.label(RichText::new(status).size(12.0).color(palette.text_dim));
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .max_height((ui.available_height() - 4.0).max(80.0))
                        .show(ui, |ui| {
                            if store.results.is_empty() && !store.scanning {
                                ui.add_space(18.0);
                                ui.label(
                                    RichText::new(
                                        "No results yet — enter a search term and press Find All.",
                                    )
                                    .size(12.0)
                                    .color(palette.text_faint),
                                );
                            }
                            for (i, m) in store.results.iter().enumerate() {
                                let file = m
                                    .path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_else(|| m.path.display().to_string());
                                let text = RichText::new(format!(
                                    "{file}:{}:{}   {}",
                                    m.line, m.col, m.preview
                                ))
                                .size(12.0)
                                .color(palette.text);
                                let resp = ui.selectable_label(false, text).on_hover_text(format!(
                                    "{}:{}:{}",
                                    m.path.display(),
                                    m.line,
                                    m.col
                                ));
                                if resp.clicked() {
                                    open_match = Some(i);
                                }
                            }
                        });
                },
            )
        };
        if browse {
            if let Some(dir) = rfd::FileDialog::new()
                .set_title("Choose Folder to Search")
                .pick_folder()
            {
                self.local.fif.folder = dir.to_string_lossy().to_string();
            }
        }
        if run && !self.state.find_files.scanning {
            self.local.pending.push(Action::FindFilesRun {
                query: self.local.fif.query.clone(),
                folder: self.local.fif.folder.clone(),
                include: self.local.fif.include.clone(),
                regex: self.local.fif.regex,
                case_sensitive: self.local.fif.case_sensitive,
                whole_word: self.local.fif.whole_word,
            });
        }
        if replace && !self.state.find_files.scanning {
            self.local.pending.push(Action::ReplaceFilesRun {
                query: self.local.fif.query.clone(),
                replacement: self.local.fif.replacement.clone(),
                folder: self.local.fif.folder.clone(),
                include: self.local.fif.include.clone(),
                regex: self.local.fif.regex,
                case_sensitive: self.local.fif.case_sensitive,
                whole_word: self.local.fif.whole_word,
            });
        }
        if let Some(i) = open_match {
            self.local
                .pending
                .push(Action::Cmd(Cmd::OpenFindFileMatch(i)));
        }
        if !open {
            self.local.fif.open = false;
            stop_text_input(ctx);
        }
    }

    /// Print preview overlay: paginated pages (as produced by the engine) with Print
    /// and Close buttons. Printing itself is spooled on the engine thread.
    fn show_print_preview(&mut self, ctx: &egui::Context) {
        let st = self.state;
        let Some(doc) = &st.print_preview else {
            return;
        };
        let palette = st.palette.clone();
        let chrome = self.dialog_chrome();
        let mut print_now = false;
        let page_w = 560.0f32;
        let page_h = 760.0f32;
        let code_font = FontId::new(9.5, FontFamily::Monospace);
        let ui_font = FontId::proportional(11.5);
        let (open, _) = show_dialog(
            ctx,
            &palette,
            chrome,
            egui::Id::new("print_preview_window"),
            "Print Preview",
            vec2(700.0, 780.0),
            vec2(420.0, 360.0),
            |ui| {
                ui.horizontal(|ui| {
                    if icons::primary_button(ui, "Print", &palette).clicked() {
                        print_now = true;
                    }
                    ui.label(
                        RichText::new(format!(
                            "{} page(s) · {} lines · {}",
                            doc.pages.len(),
                            doc.total_lines,
                            doc.title
                        ))
                        .size(12.0)
                        .color(palette.text_dim),
                    );
                });
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(ui.available_height())
                    .show(ui, |ui| {
                        for page in &doc.pages {
                            ui.add_space(6.0);
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(page_w, page_h), Sense::hover());
                            let painter = ui.painter_at(rect);
                            let shadow =
                                Rect::from_min_size(rect.min + vec2(3.0, 4.0), rect.size());
                            painter.rect_filled(shadow, 4.0, Color32::from_black_alpha(50));
                            painter.rect_filled(rect, 4.0, Color32::from_rgb(0xFA, 0xFA, 0xF7));
                            let ink = Color32::from_rgb(0x20, 0x22, 0x26);
                            let mut y = rect.top() + 26.0;
                            if doc.options.header {
                                painter.text(
                                    pos2(rect.center().x, y),
                                    Align2::CENTER_CENTER,
                                    format!(
                                        "{}    Page {} of {}",
                                        doc.title,
                                        page.number,
                                        doc.pages.len()
                                    ),
                                    ui_font.clone(),
                                    Color32::from_rgb(0x60, 0x64, 0x6C),
                                );
                                y += 18.0;
                            }
                            let left = rect.left() + 30.0;
                            for line in &page.lines {
                                if y > rect.bottom() - 24.0 {
                                    break;
                                }
                                if doc.options.line_numbers && line.line_no > 0 {
                                    painter.text(
                                        pos2(rect.left() + 54.0, y),
                                        Align2::RIGHT_CENTER,
                                        line.line_no.to_string(),
                                        code_font.clone(),
                                        Color32::from_rgb(0x90, 0x94, 0x9C),
                                    );
                                }
                                painter.text(
                                    pos2(left + 16.0, y),
                                    Align2::LEFT_CENTER,
                                    &line.text,
                                    code_font.clone(),
                                    ink,
                                );
                                y += 11.6;
                            }
                            let _ = &mut y;
                        }
                    });
            },
        );
        if print_now {
            self.local.pending.push(Action::Cmd(Cmd::PrintNow));
        }
        if !open {
            self.local.pending.push(Action::Cmd(Cmd::ClosePrintPreview));
            stop_text_input(ctx);
        }
    }

    fn show_goto(&mut self, ctx: &egui::Context) -> Option<Cmd> {
        let st = self.state;
        let max_line = st.active_tab().map(|t| t.doc.len_lines()).unwrap_or(1);
        let palette = st.palette.clone();
        let state = self.local.goto.as_mut()?;
        let mut submit = false;
        let mut cancel = false;
        egui::Area::new(egui::Id::new("goto_overlay"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 96.0))
            .show(ctx, |ui| {
                popup_frame(&palette).show(ui, |ui| {
                    ui.set_width(320.0);
                    ui.label(
                        RichText::new("Go to Line")
                            .size(12.0)
                            .color(palette.text_dim),
                    );
                    ui.add_space(4.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut state.input)
                            .id_salt("goto_input")
                            .hint_text(format!("Line number (1 – {max_line})"))
                            .desired_width(300.0)
                            .margin(Margin::symmetric(8, 6)),
                    );
                    text_edit_context_menu(ui, &resp, &mut state.input);
                    if state.focus {
                        resp.request_focus();
                        state.focus = false;
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit = true;
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if icons::primary_button(ui, "Go", &palette).clicked() {
                            submit = true;
                        }
                        if icons::secondary_button(ui, "Cancel", &palette).clicked() {
                            cancel = true;
                        }
                    });
                });
            });
        if submit {
            if let Some(goto) = self.local.goto.take() {
                match goto.input.trim().parse::<usize>() {
                    Ok(line) => {
                        self.local.pending.push(Action::GotoLine(line));
                        stop_text_input(ctx);
                    }
                    Err(_) => {
                        self.local.goto = Some(GotoState {
                            input: String::new(),
                            focus: true,
                        });
                    }
                }
            }
        } else if cancel {
            self.local.goto = None;
            stop_text_input(ctx);
        }
        None
    }

    fn show_palette(&mut self, ctx: &egui::Context) -> Option<Cmd> {
        let st = self.state;
        self.local.palette_ui.as_mut()?;
        let palette = st.palette.clone();
        let items = st.palette_items();
        let mut exec: Option<Cmd> = None;

        {
            let state = self.local.palette_ui.as_mut().unwrap();
            let filtered = EditorApp::filtered_palette(&items, &state.query);
            if state.selected >= filtered.len() {
                state.selected = filtered.len().saturating_sub(1);
            }
            egui::Area::new(egui::Id::new("command_palette"))
                .order(egui::Order::Foreground)
                .anchor(Align2::CENTER_TOP, vec2(0.0, 84.0))
                .show(ctx, |ui| {
                    popup_frame(&palette).show(ui, |ui| {
                        ui.set_width(600.0);
                        // Consume navigation keys before the text field sees them.
                        let down = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
                        let up = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
                        let enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                        let moved = (down || up) && !filtered.is_empty();
                        if down && !filtered.is_empty() {
                            state.selected = (state.selected + 1) % filtered.len();
                        }
                        if up && !filtered.is_empty() {
                            state.selected = (state.selected + filtered.len() - 1) % filtered.len();
                        }
                        if enter && !filtered.is_empty() {
                            exec = Some(items[filtered[state.selected]].cmd.clone());
                        }
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(24.0, 30.0), Sense::hover());
                            icons::draw_icon(
                                &ui.painter_at(r),
                                r.center(),
                                17.0,
                                Icon::Palette,
                                palette.accent,
                            );
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut state.query)
                                    .id_salt("palette_input")
                                    .hint_text("Type a command…")
                                    .desired_width(548.0)
                                    .font(FontId::proportional(15.0))
                                    .frame(egui::Frame::NONE),
                            );
                            text_edit_context_menu(ui, &resp, &mut state.query);
                            if state.focus {
                                resp.request_focus();
                                state.focus = false;
                            }
                            if resp.changed() {
                                state.selected = 0;
                            }
                        });
                        ui.add_space(2.0);
                        ui.separator();
                        ui.add_space(2.0);
                        if filtered.is_empty() {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("No matching commands")
                                    .size(13.0)
                                    .color(palette.text_dim),
                            );
                            ui.add_space(12.0);
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("palette_list")
                                .max_height(360.0)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    for (vis_idx, &item_idx) in filtered.iter().enumerate() {
                                        let it = &items[item_idx];
                                        let selected = vis_idx == state.selected;
                                        let (rect, resp) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), 30.0),
                                            Sense::click(),
                                        );
                                        let hovered = resp.hovered();
                                        let painter = ui.painter_at(rect);
                                        if selected {
                                            painter.rect_filled(rect, 6.0, palette.accent_soft);
                                            painter.rect_filled(
                                                Rect::from_min_size(
                                                    rect.min,
                                                    vec2(2.5, rect.height()),
                                                ),
                                                1.5,
                                                palette.accent,
                                            );
                                            if moved {
                                                ui.scroll_to_rect(rect, None);
                                            }
                                        } else if hovered {
                                            painter.rect_filled(rect, 6.0, palette.hover);
                                        }
                                        let title_color = if selected {
                                            palette.text
                                        } else {
                                            palette.text_dim
                                        };
                                        painter.text(
                                            pos2(rect.left() + 12.0, rect.center().y),
                                            Align2::LEFT_CENTER,
                                            format!("{}: {}", it.category, it.title),
                                            FontId::proportional(13.0),
                                            title_color,
                                        );
                                        if !it.hint.is_empty() {
                                            painter.text(
                                                pos2(rect.right() - 12.0, rect.center().y),
                                                Align2::RIGHT_CENTER,
                                                &it.hint,
                                                FontId::new(11.5, FontFamily::Proportional),
                                                palette.text_faint,
                                            );
                                        }
                                        if resp.clicked() {
                                            exec = Some(it.cmd.clone());
                                        }
                                    }
                                });
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 14.0;
                            palette_hint(ui, "↑↓", "Navigate", &palette);
                            palette_hint(ui, "Enter", "Run command", &palette);
                            palette_hint(ui, "Esc", "Close", &palette);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!("{} commands", items.len()))
                                        .size(11.0)
                                        .color(palette.text_faint),
                                );
                            });
                        });
                    });
                });
        }

        if let Some(cmd) = exec {
            self.local.palette_ui = None;
            stop_text_input(ctx);
            self.dispatch_command(cmd, st, ctx);
        }
        None
    }

    fn show_close_confirm(&mut self, ctx: &egui::Context) {
        let st = self.state;
        let Some(target) = st.close_confirm.clone() else {
            return;
        };
        let palette = st.palette.clone();
        let names: Vec<String> = match &target {
            CloseTarget::Tab(i) => st
                .tabs
                .get(*i)
                .map(|t| vec![t.doc.display_name.clone()])
                .unwrap_or_default(),
            _ => st
                .tabs
                .iter()
                .filter(|t| t.is_dirty())
                .map(|t| t.doc.display_name.clone())
                .collect(),
        };
        let title = match target {
            CloseTarget::Quit => "Quit NotepadRS",
            CloseTarget::Tab(_) => "Close Document",
            CloseTarget::All => "Close All Documents",
        };
        let mut action: Option<u8> = None;
        let chrome = self.dialog_chrome();
        let (open, _) = show_dialog(
            ctx,
            &palette,
            chrome,
            egui::Id::new("close_confirm_window"),
            title,
            vec2(470.0, 300.0),
            vec2(380.0, 220.0),
            |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 7.0);
                ui.label(
                    RichText::new("The following documents have unsaved changes:")
                        .size(13.0)
                        .color(palette.text_dim),
                );
                for n in names.iter().take(8) {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                        icons::draw_icon(
                            &ui.painter_at(r),
                            r.center(),
                            15.0,
                            Icon::File,
                            palette.warning,
                        );
                        ui.label(RichText::new(n).size(13.0).color(palette.text));
                    });
                }
                if names.len() > 8 {
                    ui.label(
                        RichText::new(format!("… and {} more", names.len() - 8))
                            .size(12.0)
                            .color(palette.text_faint),
                    );
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Do you want to save your changes before closing?")
                        .size(13.0)
                        .color(palette.text_dim),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if icons::primary_button(ui, "Save", &palette).clicked() {
                        action = Some(1);
                    }
                    if icons::secondary_button(ui, "Don't Save", &palette).clicked() {
                        action = Some(2);
                    }
                    if icons::secondary_button(ui, "Cancel", &palette).clicked() {
                        action = Some(3);
                    }
                });
            },
        );
        if !open && action.is_none() {
            action = Some(3);
        }
        match action {
            Some(1) => self.local.pending.push(Action::ConfirmSaveAndClose),
            Some(2) => self.local.pending.push(Action::ConfirmDiscardAndClose),
            Some(3) => {
                self.local.pending.push(Action::CancelClose);
                stop_text_input(ctx);
            }
            _ => {}
        }
    }

    fn show_modals(&mut self, ctx: &egui::Context) {
        let _st = self.state;
        match self.local.modal {
            Modal::None => {}
            Modal::Settings => self.show_settings_window(ctx),
            Modal::Shortcuts => self.show_shortcuts_window(ctx),
            Modal::About => self.show_about_window(ctx),
        }
    }

    fn show_settings_window(&mut self, ctx: &egui::Context) {
        let st = self.state;
        let palette = st.palette.clone();
        let running_renderer = st.renderer;
        let renderer_info = st.renderer_info.clone();
        let fonts = st.fonts.clone();
        let mut changed = false;
        let mut restart = false;
        if self.local.settings_draft.is_none() {
            self.local.settings_draft = Some(st.settings.clone());
            if st.fonts.ui_families.is_empty() && st.fonts.mono_families.is_empty() {
                self.local.pending.push(Action::RefreshFontFamilies);
            }
        }
        let mut draft = self.local.settings_draft.clone().unwrap_or_default();
        let chrome = self.dialog_chrome();
        let (open, _) = {
            let settings = &mut draft;
            show_dialog(
                ctx,
                &palette,
                chrome,
                egui::Id::new("settings_window"),
                "Settings",
                vec2(620.0, 700.0),
                vec2(480.0, 380.0),
                |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            section_title(ui, "Appearance", &palette);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                for p in Palette::ALL.iter() {
                                    if palette_chip(ui, p, settings.theme == p.name) {
                                        settings.theme = p.name.to_string();
                                        changed = true;
                                    }
                                }
                            });
                            ui.add_space(12.0);

                            section_title(ui, "Fonts", &palette);
                            egui::Grid::new("settings_font_grid")
                                .num_columns(2)
                                .spacing([16.0, 8.0])
                                .show(ui, |ui| {
                                    ui.label("UI font");
                                    ui.horizontal(|ui| {
                                        let cur = settings
                                            .ui_font
                                            .clone()
                                            .unwrap_or_else(|| "Automatic".to_string());
                                        egui::ComboBox::from_id_salt("settings_ui_font")
                                            .selected_text(cur)
                                            .width(260.0)
                                            .show_ui(ui, |ui| {
                                                if ui
                                                    .selectable_label(
                                                        settings.ui_font.is_none(),
                                                        "Automatic",
                                                    )
                                                    .clicked()
                                                {
                                                    settings.ui_font = None;
                                                    changed = true;
                                                }
                                                for f in &fonts.ui_families {
                                                    let sel = settings.ui_font.as_deref()
                                                        == Some(f.as_str());
                                                    if ui.selectable_label(sel, f).clicked() {
                                                        settings.ui_font = Some(f.clone());
                                                        changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.end_row();
                                    ui.label("Editor font");
                                    ui.horizontal(|ui| {
                                        let cur = settings
                                            .editor_font
                                            .clone()
                                            .unwrap_or_else(|| "Automatic".to_string());
                                        egui::ComboBox::from_id_salt("settings_editor_font")
                                            .selected_text(cur)
                                            .width(260.0)
                                            .show_ui(ui, |ui| {
                                                if ui
                                                    .selectable_label(
                                                        settings.editor_font.is_none(),
                                                        "Automatic",
                                                    )
                                                    .clicked()
                                                {
                                                    settings.editor_font = None;
                                                    changed = true;
                                                }
                                                for f in &fonts.mono_families {
                                                    let sel = settings.editor_font.as_deref()
                                                        == Some(f.as_str());
                                                    if ui.selectable_label(sel, f).clicked() {
                                                        settings.editor_font = Some(f.clone());
                                                        changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.end_row();
                                });
                            ui.label(
                                RichText::new(format!(
                                    "Installed now — UI: {}   ·   Editor: {}   ·   CJK fallback: {}",
                                    fonts.ui.as_deref().unwrap_or("built-in"),
                                    fonts.mono.as_deref().unwrap_or("built-in"),
                                    fonts.cjk.as_deref().unwrap_or("built-in"),
                                ))
                                .size(11.5)
                                .color(palette.text_dim),
                            );
                            if fonts.ui_families.is_empty() {
                                ui.label(
                                    RichText::new("Scanning system font families…")
                                        .size(11.0)
                                        .color(palette.text_faint),
                                );
                            }
                            ui.add_space(12.0);

                            section_title(ui, "Editor", &palette);
                            egui::Grid::new("settings_editor_grid")
                                .num_columns(2)
                                .spacing([20.0, 10.0])
                                .show(ui, |ui| {
                                    ui.label("Font size");
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut settings.font_size, 9.0..=36.0)
                                                .step_by(0.5)
                                                .show_value(true),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    ui.end_row();
                                    ui.label("Tab width");
                                    if ui
                                        .add(egui::Slider::new(&mut settings.tab_width, 2..=8))
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    ui.end_row();
                                });
                            ui.add_space(6.0);
                            changed |= ui
                                .checkbox(&mut settings.word_wrap, "Word wrap long lines")
                                .changed();
                            changed |= ui
                                .checkbox(
                                    &mut settings.highlight_current_line,
                                    "Highlight the current line",
                                )
                                .changed();
                            changed |= ui
                                .checkbox(
                                    &mut settings.show_whitespace,
                                    "Show whitespace characters  (·  →  ¶)",
                                )
                                .changed();
                            changed |= ui
                                .checkbox(&mut settings.show_minimap, "Show minimap")
                                .changed();
                            changed |= ui
                                .checkbox(&mut settings.auto_indent, "Auto-indent on new line")
                                .changed();
                            changed |= ui
                                .checkbox(
                                    &mut settings.insert_spaces,
                                    "Insert spaces instead of tabs",
                                )
                                .changed();
                            changed |= ui
                                .checkbox(
                                    &mut settings.trim_on_save,
                                    "Trim trailing whitespace on save",
                                )
                                .changed();
                            ui.add_space(12.0);

                            section_title(ui, "Window", &palette);
                            changed |= ui
                                .checkbox(&mut settings.rounded_corners, "Rounded window corners")
                                .on_hover_text(
                                    "DWM rounding on Windows 11; transparent composited corners with the GPU backend on Wayland, X11 and macOS and with the CPU backend on Linux Wayland (12 px on Linux Wayland GNOME, matching Chrome/GNOME; 10 px elsewhere)",
                                )
                                .changed();
                            ui.horizontal(|ui| {
                                ui.label("Title bar buttons");
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut settings.button_layout)
                                        .id_salt("settings_button_layout")
                                        .hint_text("auto")
                                        .desired_width(230.0)
                                        .margin(Margin::symmetric(8, 5)),
                                );
                                text_edit_context_menu(
                                    ui,
                                    &resp,
                                    &mut settings.button_layout,
                                );
                                changed |= resp
                                    .on_hover_text(
                                        "auto follows the desktop (GNOME button-layout on Linux); or an explicit layout such as :minimize,maximize,close or close,minimize,maximize:",
                                    )
                                    .changed();
                            });
                            ui.label(
                                RichText::new(
                                    "The title bar is drawn by the app on every platform. 'auto' reads GNOME's button-layout on Wayland/X11; restart after changing desktop settings.",
                                )
                                .size(11.5)
                                .color(palette.text_dim),
                            );
                            ui.add_space(12.0);

                            section_title(ui, "Rendering", &palette);
                            changed |= ui
                                .radio_value(
                                    &mut settings.renderer,
                                    RendererKind::Auto,
                                    "Automatic — GPU when available, CPU software fallback (default)",
                                )
                                .on_hover_text(
                                    "Preferred for most users: uses wgpu when a usable graphics adapter exists and silently falls back to the built-in CPU rasterizer.",
                                )
                                .changed();
                            changed |= ui
                                .radio_value(
                                    &mut settings.renderer,
                                    RendererKind::Gpu,
                                    "GPU only — wgpu (Vulkan / Metal / DirectX 12), CPU fallback on failure",
                                )
                                .changed();
                            changed |= ui
                                .radio_value(
                                    &mut settings.renderer,
                                    RendererKind::Cpu,
                                    "CPU only — software rasterizer (softbuffer), no GPU required",
                                )
                                .changed();
                            ui.add_space(3.0);
                            ui.label(
                                RichText::new(format!(
                                    "Running now: {} · {}",
                                    running_renderer.label(),
                                    renderer_info
                                ))
                                .size(11.5)
                                .color(palette.text_dim),
                            );
                            let needs_restart = match settings.renderer {
                                RendererKind::Auto => false,
                                RendererKind::Gpu => running_renderer != RendererKind::Gpu,
                                RendererKind::Cpu => running_renderer != RendererKind::Cpu,
                            };
                            if needs_restart {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Renderer changed — restart to apply.")
                                            .size(12.5)
                                            .color(palette.warning),
                                    );
                                    if icons::primary_button(ui, "Restart Now", &palette).clicked() {
                                        restart = true;
                                    }
                                });
                            }
                            ui.add_space(12.0);
                        });
                },
            )
        };
        if changed {
            self.local.settings_draft = Some(draft.clone());
            self.local
                .pending
                .push(Action::ApplySettings(Box::new(draft)));
        }
        if restart {
            self.local.pending.push(Action::Cmd(Cmd::RestartApp));
        }
        if !open {
            self.local.modal = Modal::None;
            self.local.settings_draft = None;
            stop_text_input(ctx);
        }
    }

    fn show_shortcuts_window(&mut self, ctx: &egui::Context) {
        let st = self.state;
        let palette = st.palette.clone();
        let chrome = self.dialog_chrome();
        let (open, _) = show_dialog(
            ctx,
            &palette,
            chrome,
            egui::Id::new("shortcuts_window"),
            "Keyboard Shortcuts",
            vec2(580.0, 660.0),
            vec2(380.0, 300.0),
            |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Grid::new("shortcuts_grid")
                            .num_columns(2)
                            .spacing([26.0, 9.0])
                            .striped(false)
                            .show(ui, |ui| {
                                for (keys, desc) in SHORTCUTS {
                                    let (rect, _) =
                                        ui.allocate_exact_size(vec2(190.0, 22.0), Sense::hover());
                                    let painter = ui.painter_at(rect);
                                    let galley = painter.layout_no_wrap(
                                        keys.to_string(),
                                        FontId::new(12.0, FontFamily::Monospace),
                                        palette.accent,
                                    );
                                    let w = galley.size().x + 14.0;
                                    painter.rect_filled(
                                        Rect::from_min_size(rect.min, vec2(w.min(190.0), 22.0)),
                                        5.0,
                                        palette.panel_bg,
                                    );
                                    painter.rect_stroke(
                                        Rect::from_min_size(rect.min, vec2(w.min(190.0), 22.0)),
                                        5.0,
                                        Stroke::new(1.0, palette.border),
                                        StrokeKind::Middle,
                                    );
                                    painter.galley(
                                        pos2(
                                            rect.left() + 7.0,
                                            rect.center().y - galley.size().y * 0.5,
                                        ),
                                        galley,
                                        palette.accent,
                                    );
                                    ui.label(RichText::new(*desc).size(13.0).color(palette.text));
                                    ui.end_row();
                                }
                            });
                    });
            },
        );
        if !open {
            self.local.modal = Modal::None;
            stop_text_input(ctx);
        }
    }

    fn show_about_window(&mut self, ctx: &egui::Context) {
        let st = self.state;
        let palette = st.palette.clone();
        let renderer_info = st.renderer_info.clone();
        let fonts = st.fonts.clone();
        let chrome = self.dialog_chrome();
        let (open, _) = show_dialog(
            ctx,
            &palette,
            chrome,
            egui::Id::new("about_window"),
            "About NotepadRS",
            vec2(540.0, 480.0),
            vec2(420.0, 280.0),
            |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(46.0, 46.0), Sense::hover());
                    draw_logo(ui.painter_at(r), r, &palette);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(APP_NAME)
                                .size(20.0)
                                .strong()
                                .color(palette.text),
                        );
                        ui.label(
                            RichText::new(format!("Version {APP_VERSION}"))
                                .size(12.0)
                                .color(palette.text_dim),
                        );
                    });
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "A fast, modern, native text editor with powerful editing features. \
                         Written in Rust with a custom immediate-mode UI — no web technology, no Electron.",
                    )
                    .size(13.0)
                    .color(palette.text_dim),
                );
                ui.add_space(10.0);
                section_title(ui, "Highlights", &palette);
                for line in [
                    "• Multi-tab editing with a rope-backed buffer and unlimited undo / redo",
                    "• Syntax highlighting for 70+ languages (syntect), minimap and line numbers",
                    "• Find & replace with case, whole-word and full regular-expression modes",
                    "• Command palette, go-to-line, line operations, comment toggling, word wrap",
                    "• Dual rendering backends: GPU-accelerated wgpu and a pure CPU rasterizer",
                    "• Native windowing via winit; runs on Windows, macOS and Linux",
                ] {
                    ui.label(RichText::new(line).size(12.5).color(palette.text));
                }
                ui.add_space(10.0);
                section_title(ui, "Runtime", &palette);
                ui.label(
                    RichText::new(format!("Renderer: {}", renderer_info))
                        .size(12.0)
                        .color(palette.text_dim),
                );
                ui.label(
                    RichText::new(format!(
                        "Fonts — UI: {}, Mono: {}, CJK: {}",
                        fonts.ui.as_deref().unwrap_or("built-in"),
                        fonts.mono.as_deref().unwrap_or("built-in"),
                        fonts.cjk.as_deref().unwrap_or("built-in"),
                    ))
                    .size(12.0)
                    .color(palette.text_dim),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Built with egui · epaint · winit · wgpu · softbuffer · ropey · syntect · rfd",
                    )
                    .size(11.5)
                    .color(palette.text_faint),
                );
            },
        );
        if !open {
            self.local.modal = Modal::None;
            stop_text_input(ctx);
        }
    }
}

// ---------------------------------------------------------------------------
// Drawing helpers
// ---------------------------------------------------------------------------

fn draw_logo(painter: egui::Painter, rect: Rect, palette: &Palette) {
    let side = rect.width().min(rect.height());
    let r = Rect::from_center_size(rect.center(), vec2(side, side));
    painter.rect_filled(r, side * 0.24, palette.accent);
    let inner = Rect::from_center_size(rect.center(), vec2(side * 0.72, side * 0.72));
    icons::draw_icon(
        &painter,
        inner.center(),
        side * 0.66,
        Icon::NewFile,
        palette.accent_text,
    );
}

/// Height of the self-drawn title bar in logical points.
const TITLEBAR_H: f32 = 38.0;

/// Linear interpolation between two opaque colours.
fn mix_rgb(a: Color32, b: Color32, t: f32) -> Color32 {
    let ch = |x: u8, y: u8| -> u8 {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

/// Draw one window control (minimize / maximize-restore / close) in the title bar.
/// Returns true when it was clicked. `round_left` / `round_right` keep the hover
/// background inside the rounded top corners of the window.
#[allow(clippy::too_many_arguments)]
fn paint_window_button(
    ui: &Ui,
    rect: Rect,
    kind: crate::core::window_chrome::WindowButton,
    maximized: bool,
    focused: bool,
    palette: &Palette,
    round_left: bool,
    round_right: bool,
    radius: u8,
    style: WindowButtonStyle,
) -> bool {
    use crate::core::window_chrome::WindowButton;
    let id = egui::Id::new((
        "window_button",
        match kind {
            WindowButton::Minimize => 0u8,
            WindowButton::Maximize => 1,
            WindowButton::Close => 2,
        },
    ));
    let resp = ui.interact(rect, id, Sense::click());
    // Follow the real pointer position even while another widget (or a stale native
    // window-drag grab) has egui's pointer button state stuck down, and even when the
    // window is inactive: Chrome's traffic lights still reveal their glyph on hover.
    let hovered = resp.hovered()
        || ui
            .ctx()
            .input(|i| i.pointer.hover_pos().is_some_and(|p| rect.contains(p)));
    let pressed = resp.is_pointer_button_down_on();
    let paint = ui.painter_at(rect);
    let c = rect.center();

    if style == WindowButtonStyle::TrafficLights {
        // GNOME / macOS-style traffic-light circles, matching Chrome on Linux
        // Wayland GNOME when the GTK theme draws coloured titlebar buttons:
        // red close, yellow minimize, green maximize/restore. The glyph is
        // revealed on hover/press, and the circles turn neutral while the
        // window is unfocused.
        let base = match kind {
            WindowButton::Close => Color32::from_rgb(0xFF, 0x5F, 0x57),
            WindowButton::Minimize => Color32::from_rgb(0xFE, 0xBC, 0x2E),
            WindowButton::Maximize => Color32::from_rgb(0x28, 0xC8, 0x40),
        };
        let fill = if !focused {
            if hovered || pressed {
                palette.border_strong
            } else {
                palette.border
            }
        } else if pressed {
            mix_rgb(base, Color32::BLACK, 0.22)
        } else if hovered {
            mix_rgb(base, Color32::WHITE, 0.12)
        } else {
            base
        };
        let r = 6.5;
        paint.circle_filled(c, r, fill);
        paint.circle_stroke(c, r, Stroke::new(0.5, Color32::from_black_alpha(26)));
        if hovered || pressed {
            let fg = if focused {
                Color32::from_black_alpha(155)
            } else {
                Color32::from_black_alpha(90)
            };
            let stroke = Stroke::new(1.4, fg);
            match kind {
                WindowButton::Minimize => {
                    paint.line_segment([pos2(c.x - 3.2, c.y), pos2(c.x + 3.2, c.y)], stroke);
                }
                WindowButton::Maximize => {
                    if maximized {
                        let back = Rect::from_min_size(pos2(c.x - 3.0, c.y - 3.2), vec2(4.6, 4.4));
                        paint.rect_stroke(back, 0.8, stroke, StrokeKind::Middle);
                        let front = Rect::from_min_size(pos2(c.x - 1.2, c.y - 0.8), vec2(4.6, 4.4));
                        paint.rect_filled(front, 0.8, fill);
                        paint.rect_stroke(front, 0.8, stroke, StrokeKind::Middle);
                    } else {
                        paint.line_segment([pos2(c.x - 3.0, c.y), pos2(c.x + 3.0, c.y)], stroke);
                        paint.line_segment([pos2(c.x, c.y - 3.0), pos2(c.x, c.y + 3.0)], stroke);
                    }
                }
                WindowButton::Close => {
                    paint.line_segment(
                        [pos2(c.x - 2.9, c.y - 2.9), pos2(c.x + 2.9, c.y + 2.9)],
                        stroke,
                    );
                    paint.line_segment(
                        [pos2(c.x + 2.9, c.y - 2.9), pos2(c.x - 2.9, c.y + 2.9)],
                        stroke,
                    );
                }
            }
        }
    } else {
        if hovered || pressed {
            let bg = match kind {
                WindowButton::Close => {
                    if pressed {
                        Color32::from_rgb(0xC4, 0x1E, 0x2B)
                    } else {
                        Color32::from_rgb(0xE8, 0x11, 0x23)
                    }
                }
                _ => {
                    if pressed {
                        palette.pressed
                    } else {
                        palette.hover
                    }
                }
            };
            let cr = CornerRadius {
                nw: if round_left { radius } else { 0 },
                ne: if round_right { radius } else { 0 },
                sw: 0,
                se: 0,
            };
            paint.rect_filled(rect, cr, bg);
        }
        let is_close_hover = kind == WindowButton::Close && (hovered || pressed);
        let fg = if is_close_hover {
            Color32::WHITE
        } else {
            palette.text_dim
        };
        let stroke = Stroke::new(1.25, fg);
        match kind {
            WindowButton::Minimize => {
                paint.line_segment(
                    [pos2(c.x - 5.0, c.y + 0.5), pos2(c.x + 5.0, c.y + 0.5)],
                    stroke,
                );
            }
            WindowButton::Maximize => {
                if maximized {
                    // Restore glyph: two overlapping windows.
                    let back = Rect::from_min_size(pos2(c.x - 4.0, c.y - 5.0), vec2(7.5, 7.0));
                    paint.rect_stroke(back, 1.0, stroke, StrokeKind::Middle);
                    let front = Rect::from_min_size(pos2(c.x - 1.5, c.y - 2.0), vec2(7.5, 7.0));
                    paint.rect_filled(front, 1.0, palette.panel_bg);
                    paint.rect_stroke(front, 1.0, stroke, StrokeKind::Middle);
                } else {
                    let r = Rect::from_min_size(pos2(c.x - 5.0, c.y - 5.0), vec2(10.0, 10.0));
                    paint.rect_stroke(r, 1.0, stroke, StrokeKind::Middle);
                }
            }
            WindowButton::Close => {
                paint.line_segment(
                    [pos2(c.x - 4.5, c.y - 4.5), pos2(c.x + 4.5, c.y + 4.5)],
                    stroke,
                );
                paint.line_segment(
                    [pos2(c.x + 4.5, c.y - 4.5), pos2(c.x - 4.5, c.y + 4.5)],
                    stroke,
                );
            }
        }
    }
    let tip = match kind {
        WindowButton::Minimize => "Minimize".to_string(),
        WindowButton::Maximize => {
            if maximized {
                "Restore".to_string()
            } else {
                "Maximize".to_string()
            }
        }
        WindowButton::Close => "Close".to_string(),
    };
    let resp = resp.on_hover_text(tip);
    let _ = resp;
    resp.clicked()
}

/// True when the tab holds a Markdown document (by language name or file extension).
fn is_markdown_tab(tab: &Tab) -> bool {
    if tab.language.eq_ignore_ascii_case("markdown") || tab.language.eq_ignore_ascii_case("md") {
        return true;
    }
    tab.doc
        .path
        .as_ref()
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdown" | "mkd" | "mkdn" | "mdwn"
            )
        })
}

/// A single matching line split around the matched span for highlighted rendering.
struct LinePreview {
    before: String,
    matched: String,
    after: String,
}

/// Extract the visible portion of `line` around the match at char offsets
/// `[rel_start, rel_end)` relative to the line start, trimming leading indentation
/// and capping very long lines around the match.
fn line_preview(
    doc: &crate::core::document::Document,
    line: usize,
    rel_start: usize,
    rel_end: usize,
) -> LinePreview {
    let raw = doc.line_text(line);
    let chars: Vec<char> = raw.chars().collect();
    let abs_s = rel_start.min(chars.len());
    let abs_e = rel_end.clamp(abs_s, chars.len());
    // Leading indentation is hidden unless the match itself starts inside it.
    let mut ws = chars
        .iter()
        .take_while(|c| c.is_whitespace())
        .count()
        .min(abs_s);
    let mut we = chars.len();
    const MAX_CHARS: usize = 320;
    if we - ws > MAX_CHARS {
        let lead = 60.min(abs_s - ws);
        ws = abs_s - lead;
        we = (ws + MAX_CHARS).min(chars.len());
    }
    let bs = abs_s.max(ws);
    let be = abs_e.min(we).max(bs);
    LinePreview {
        before: chars[ws..bs].iter().collect(),
        matched: chars[bs..be].iter().collect(),
        after: chars[be..we].iter().collect(),
    }
}

/// Group thousands with commas ("1,234").
fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    let bytes = s.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*b as char);
    }
    out
}

fn popup_frame(palette: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.panel_alt)
        .stroke(Stroke::new(1.0, palette.border_strong))
        .corner_radius(12.0)
        .inner_margin(Margin::same(10))
        .shadow(Shadow {
            offset: [0, 10],
            blur: 34,
            spread: 0,
            color: Color32::from_black_alpha(if palette.dark { 130 } else { 40 }),
        })
}

/// Height of the self-drawn dialog header in logical points (matches the toolbar).
const DIALOG_HEADER_H: f32 = 34.0;

/// Visual configuration of a dialog header's close button.
#[derive(Clone, Copy)]
struct DialogChrome {
    style: WindowButtonStyle,
    close_on_left: bool,
}

/// Self-drawn dialog window shared by every in-app dialog (Settings, Find in Files,
/// Search Results, Print Preview, About, …).
///
/// egui's built-in window title bar is not used: it renders a large heading and the
/// `anchor` that centres dialogs makes them immovable. This helper paints a compact
/// header with the same close control as the main window (traffic-light circles on
/// GNOME, standard buttons elsewhere, placed on the side the button layout requests)
/// and keeps the dialog draggable anywhere on its surface and resizable on its edges.
#[allow(clippy::too_many_arguments)]
fn show_dialog<R>(
    ctx: &egui::Context,
    palette: &Palette,
    chrome: DialogChrome,
    id: egui::Id,
    title: &str,
    default_size: Vec2,
    min_size: Vec2,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> (bool, Option<R>) {
    let screen = ctx.content_rect();
    let default_pos = pos2(
        screen.left() + ((screen.width() - default_size.x) * 0.5).max(0.0),
        screen.top() + ((screen.height() - default_size.y) * 0.42).max(0.0),
    );
    let mut open = true;
    let frame = egui::Frame::new()
        .fill(palette.panel_alt)
        .stroke(Stroke::new(1.0, palette.border_strong))
        .corner_radius(12.0)
        .inner_margin(Margin::same(0))
        .shadow(Shadow {
            offset: [0, 12],
            blur: 40,
            spread: 0,
            color: Color32::from_black_alpha(if palette.dark { 150 } else { 50 }),
        });
    let shown = egui::Window::new(title)
        .id(id)
        .title_bar(false)
        .collapsible(false)
        .resizable(true)
        .movable(true)
        .default_pos(default_pos)
        .default_size(default_size)
        .min_size(min_size)
        .frame(frame)
        .show(ctx, |ui| {
            let head_w = ui.available_width();
            // Hover-only sense: drags fall through to the window area so the dialog can be
            // moved by dragging its header (and resized from every edge).
            let (head_rect, _) =
                ui.allocate_exact_size(vec2(head_w, DIALOG_HEADER_H), Sense::hover());
            if let Some(p) = ui.ctx().input(|i| i.pointer.hover_pos()) {
                if head_rect.contains(p) {
                    ui.ctx().set_cursor_icon(CursorIcon::Grab);
                }
            }
            let painter = ui.painter_at(head_rect);
            painter.rect_filled(
                head_rect,
                CornerRadius {
                    nw: 12,
                    ne: 12,
                    sw: 0,
                    se: 0,
                },
                palette.panel_bg,
            );
            painter.hline(
                head_rect.x_range(),
                head_rect.bottom() - 0.5,
                Stroke::new(1.0, palette.border),
            );
            let btn_w = chrome.style.slot_width();
            let btn_rect = if chrome.close_on_left {
                Rect::from_min_size(head_rect.min, vec2(btn_w, head_rect.height()))
            } else {
                Rect::from_min_size(
                    pos2(head_rect.right() - btn_w, head_rect.top()),
                    vec2(btn_w, head_rect.height()),
                )
            };
            let close_resp = ui.interact(btn_rect, id.with("dialog_close"), Sense::click());
            let pressed = close_resp.is_pointer_button_down_on();
            paint_dialog_close(
                &painter,
                btn_rect,
                chrome.style,
                close_resp.hovered(),
                pressed,
                palette,
            );
            if close_resp.clicked() {
                open = false;
            }
            let title_rect = if chrome.close_on_left {
                Rect::from_min_max(
                    pos2(btn_rect.right() + 4.0, head_rect.top()),
                    pos2(head_rect.right() - 12.0, head_rect.bottom()),
                )
            } else {
                Rect::from_min_max(
                    pos2(head_rect.left() + 14.0, head_rect.top()),
                    pos2(btn_rect.left() - 8.0, head_rect.bottom()),
                )
            };
            painter.with_clip_rect(title_rect).text(
                pos2(title_rect.left(), title_rect.center().y),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(13.0),
                palette.text,
            );
            egui::Frame::new()
                .inner_margin(Margin::symmetric(16, 14))
                .show(ui, |ui| {
                    ui.set_min_width((head_w - 32.0).max(0.0));
                    add_contents(ui)
                })
                .inner
        });
    (open, shown.and_then(|r| r.inner))
}

/// Paint the compact dialog close control in the same style as the main window buttons.
fn paint_dialog_close(
    painter: &egui::Painter,
    rect: Rect,
    style: WindowButtonStyle,
    hovered: bool,
    pressed: bool,
    palette: &Palette,
) {
    match style {
        WindowButtonStyle::TrafficLights => {
            let c = rect.center();
            let base = Color32::from_rgb(0xFF, 0x5F, 0x57);
            let color = if pressed {
                mix_rgb(base, Color32::BLACK, 0.25)
            } else if hovered {
                mix_rgb(base, Color32::WHITE, 0.14)
            } else {
                base
            };
            painter.circle_filled(c, 6.5, color);
            painter.circle_stroke(c, 6.5, Stroke::new(0.5, Color32::from_black_alpha(26)));
            if hovered || pressed {
                let s = 2.6;
                let glyph = Stroke::new(1.3, Color32::from_rgb(0x6A, 0x0B, 0x08));
                painter.line_segment([c + vec2(-s, -s), c + vec2(s, s)], glyph);
                painter.line_segment([c + vec2(-s, s), c + vec2(s, -s)], glyph);
            }
        }
        WindowButtonStyle::Standard => {
            let (bg, fg) = if pressed {
                (Some(palette.danger), palette.accent_text)
            } else if hovered {
                (Some(palette.hover), palette.text)
            } else {
                (None, palette.text_dim)
            };
            if let Some(bg) = bg {
                painter.rect_filled(rect.shrink2(vec2(4.0, 5.0)), 6.0, bg);
            }
            let c = rect.center();
            let s = 4.0;
            let stroke = Stroke::new(1.4, fg);
            painter.line_segment([c + vec2(-s, -s), c + vec2(s, s)], stroke);
            painter.line_segment([c + vec2(-s, s), c + vec2(s, -s)], stroke);
        }
    }
}

fn section_title(ui: &mut Ui, text: &str, palette: &Palette) {
    ui.label(
        RichText::new(text.to_uppercase())
            .size(11.0)
            .strong()
            .color(palette.text_dim),
    );
    ui.add_space(2.0);
}

/// Grouped encoding submenus shared by the Encoding menu and the status-bar picker.
fn encoding_group_menus(
    ui: &mut Ui,
    current: Option<Encoding>,
    pending: &mut ActionQueue,
    reload: bool,
) {
    for group in Encoding::groups() {
        ui.menu_button(group.name, |ui| {
            ui.set_min_width(220.0);
            ui.spacing_mut().button_padding = vec2(10.0, 4.0);
            for &e in group.items {
                let mark = if !reload && current == Some(e) {
                    "✓ "
                } else {
                    "   "
                };
                let label = if e == Encoding::Ansi {
                    format!("{mark}{} (system)", e.label())
                } else {
                    format!("{mark}{}", e.label())
                };
                if ui.button(label).clicked() {
                    if reload {
                        pending.push(Cmd::ReloadEncoding(e));
                    } else {
                        pending.push(Cmd::SetEncoding(e));
                    }
                    ui.close();
                }
            }
        });
    }
}

fn menu_btn(ui: &mut Ui, label: &str, shortcut: &str, enabled: bool) -> bool {
    let mut button = egui::Button::new(label);
    if !shortcut.is_empty() {
        button = button.shortcut_text(shortcut);
    }
    ui.add_enabled(enabled, button).clicked()
}

/// Selection remembered across frames for a [`egui::TextEdit`].
///
/// egui clears the selection of an unfocused text field, so clicking a menu item (which
/// moves focus to the menu) would otherwise drop the selection before the action runs.
#[derive(Clone, Default)]
struct SavedTextSelection {
    text: String,
    range: egui::text::CCursorRange,
}

/// Editor-style context menu for an egui [`egui::TextEdit`] (find fields, dialogs, …).
///
/// egui's `TextEdit` has no built-in context menu. Its state is stored in egui memory so
/// the menu actions can edit the bound string and keep the cursor / undo history coherent.
fn text_edit_context_menu(ui: &mut Ui, response: &egui::Response, text: &mut String) {
    let ctx = ui.ctx().clone();
    let id = response.id;
    let snapshot_id = id.with("rs_context_selection");

    // egui treats any pointer press over a TextEdit as a text click. Remember the
    // selection so right-clicking inside it opens the menu for that selection instead
    // of collapsing it, and keep it alive while the context menu has focus.
    let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
    let over = response.contains_pointer();
    let (primary_pressed, secondary_pressed) =
        ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.secondary_pressed()));
    let current_range = state.cursor.char_range();
    let live_selection = current_range.filter(|r| !r.is_empty());
    let saved = ctx.data(|d| d.get_temp::<SavedTextSelection>(snapshot_id));
    let menu_open = egui::Popup::is_id_open(&ctx, id.with("popup"));
    let field_focused = ctx.memory(|m| m.has_focus(id));

    let mut changed_state = false;
    if primary_pressed && over {
        // A plain click in the field starts a fresh selection.
        ctx.data_mut(|d| {
            d.remove_temp::<SavedTextSelection>(snapshot_id);
        });
    } else if secondary_pressed && over {
        if let Some(saved) = saved.as_ref().filter(|s| s.text == *text) {
            let sorted = saved.range.as_sorted_char_range();
            let pos = current_range.map(|r| r.primary.index.0).unwrap_or(0);
            if pos >= sorted.start.0 && pos <= sorted.end.0 {
                state.cursor.set_char_range(Some(saved.range));
                changed_state = true;
            } else {
                // Right-click outside the selection moves the caret there.
                ctx.data_mut(|d| {
                    d.remove_temp::<SavedTextSelection>(snapshot_id);
                });
            }
        }
    } else if saved.is_some() && live_selection.is_none() && menu_open && !field_focused {
        // egui collapses the selection when the field loses focus; restore it while the
        // text is unchanged so a menu action still sees the selection.
        match saved.as_ref() {
            Some(saved) if saved.text == *text => {
                state.cursor.set_char_range(Some(saved.range));
                changed_state = true;
            }
            _ => {
                ctx.data_mut(|d| {
                    d.remove_temp::<SavedTextSelection>(snapshot_id);
                });
            }
        }
    } else if saved.is_some()
        && live_selection.is_none()
        && (field_focused || saved.as_ref().is_some_and(|s| s.text != *text))
    {
        // The focused field collapsed its selection (typing, arrows) or the text changed:
        // the remembered selection is stale.
        ctx.data_mut(|d| {
            d.remove_temp::<SavedTextSelection>(snapshot_id);
        });
    }
    if let Some(range) =
        live_selection.or_else(|| state.cursor.char_range().filter(|r| !r.is_empty()))
    {
        ctx.data_mut(|d| {
            d.insert_temp(
                snapshot_id,
                SavedTextSelection {
                    text: text.clone(),
                    range,
                },
            );
        });
    }
    if changed_state {
        state.clone().store(&ctx, id);
    }

    response.context_menu(|ui| {
        ui.set_min_width(230.0);
        ui.spacing_mut().button_padding = vec2(10.0, 5.0);
        let ctx = ui.ctx().clone();
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        let range = state.cursor.char_range().unwrap_or_default();
        let has_sel = !range.is_empty();
        let char_count = text.chars().count();
        let sorted = range.as_sorted_char_range();
        let start = sorted.start.0.min(char_count);
        let end = sorted.end.0.min(char_count);
        let (start_b, end_b) = (char_to_byte(text, start), char_to_byte(text, end));
        let current_state = (range, text.clone());
        let can_undo = state.undoer().has_undo(&current_state);
        let can_redo = state.undoer().has_redo(&current_state);
        let clipboard = arboard::Clipboard::new()
            .and_then(|mut c| c.get_text())
            .ok()
            .filter(|s| !s.is_empty());

        if context_menu_item(ui, "Cut", "Ctrl+X", has_sel) {
            ui.ctx().copy_text(text[start_b..end_b].to_string());
            let mut new_text = text.clone();
            new_text.replace_range(start_b..end_b, "");
            let new_range = egui::text::CCursorRange::one(egui::text::CCursor::new(start));
            commit_text_edit(&ctx, id, &mut state, text, new_text, new_range);
            ui.close();
        }
        if context_menu_item(ui, "Copy", "Ctrl+C", has_sel) {
            ui.ctx().copy_text(text[start_b..end_b].to_string());
            ui.close();
        }
        if context_menu_item(ui, "Paste", "Ctrl+V", clipboard.is_some()) {
            if let Some(raw) = clipboard.as_deref() {
                let pasted = raw.replace(['\r', '\n'], " ");
                let mut new_text = text.clone();
                new_text.replace_range(start_b..end_b, &pasted);
                let cursor = start + pasted.chars().count();
                let new_range = egui::text::CCursorRange::one(egui::text::CCursor::new(cursor));
                commit_text_edit(&ctx, id, &mut state, text, new_text, new_range);
            }
            ui.close();
        }
        if context_menu_item(ui, "Delete", "Del", has_sel) {
            let mut new_text = text.clone();
            new_text.replace_range(start_b..end_b, "");
            let new_range = egui::text::CCursorRange::one(egui::text::CCursor::new(start));
            commit_text_edit(&ctx, id, &mut state, text, new_text, new_range);
            ui.close();
        }
        ui.separator();
        if context_menu_item(ui, "Undo", "Ctrl+Z", can_undo) {
            let mut undoer = state.undoer();
            if let Some((new_range, new_text)) = undoer.undo(&(range, text.clone())).cloned() {
                *text = new_text;
                state.cursor.set_char_range(Some(new_range));
                state.set_undoer(undoer);
                state.clone().store(&ctx, id);
                ctx.memory_mut(|m| m.request_focus(id));
                ctx.request_repaint();
            }
            ui.close();
        }
        if context_menu_item(ui, "Redo", "Ctrl+Y", can_redo) {
            let mut undoer = state.undoer();
            if let Some((new_range, new_text)) = undoer.redo(&(range, text.clone())).cloned() {
                *text = new_text;
                state.cursor.set_char_range(Some(new_range));
                state.set_undoer(undoer);
                state.clone().store(&ctx, id);
                ctx.memory_mut(|m| m.request_focus(id));
                ctx.request_repaint();
            }
            ui.close();
        }
        ui.separator();
        if context_menu_item(ui, "Select All", "Ctrl+A", true) {
            let all = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(char_count),
            );
            state.cursor.set_char_range(Some(all));
            state.clone().store(&ctx, id);
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.request_repaint();
            ui.close();
        }
        ui.separator();
        ui.menu_button("Change Case", |ui| {
            ui.set_min_width(190.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            for (label, mode) in [
                ("UPPERCASE", CaseMode::Upper),
                ("lowercase", CaseMode::Lower),
                ("Title Case", CaseMode::Title),
                ("iNVERT cASE", CaseMode::Invert),
            ] {
                if context_menu_item(ui, label, "", !text.is_empty()) {
                    let (new_text, new_range) = case_edit_text(text, range, mode);
                    if new_text != *text {
                        commit_text_edit(&ctx, id, &mut state, text, new_text, new_range);
                    }
                    ui.close();
                }
            }
        });
    });
}

fn commit_text_edit(
    ctx: &egui::Context,
    id: egui::Id,
    state: &mut egui::widgets::text_edit::TextEditState,
    text: &mut String,
    new_text: String,
    new_range: egui::text::CCursorRange,
) {
    let old_range = state.cursor.char_range().unwrap_or_default();
    let mut undoer = state.undoer();
    undoer.add_undo(&(old_range, text.clone()));
    *text = new_text;
    state.cursor.set_char_range(Some(new_range));
    state.set_undoer(undoer);
    state.clone().store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
    ctx.request_repaint();
}

fn context_menu_item(ui: &mut Ui, label: &str, shortcut: &str, enabled: bool) -> bool {
    let mut button = egui::Button::new(label);
    if !shortcut.is_empty() {
        button = button.shortcut_text(shortcut);
    }
    ui.add_enabled(enabled, button).clicked()
}

fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(byte, _)| byte)
        .unwrap_or(s.len())
}

fn word_bounds_chars(chars: &[char], pos: usize) -> (usize, usize) {
    let len = chars.len();
    if len == 0 {
        return (0, 0);
    }
    let is_word = crate::core::document::is_word_char;
    let mut p = pos.min(len);
    if p == len || !is_word(chars[p]) {
        if p == 0 || !is_word(chars[p - 1]) {
            return (0, 0);
        }
        p -= 1;
    }
    let mut start = p;
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = p + 1;
    while end < len && is_word(chars[end]) {
        end += 1;
    }
    (start, end)
}

/// Case-convert the selected text, or the word at the cursor when nothing is selected.
/// Returns the new text and the range to select afterwards.
fn case_edit_text(
    text: &str,
    range: egui::text::CCursorRange,
    mode: CaseMode,
) -> (String, egui::text::CCursorRange) {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let sorted = range.as_sorted_char_range();
    let mut start = sorted.start.0.min(len);
    let mut end = sorted.end.0.min(len);
    if start == end {
        let pos = range.primary.index.0.min(len);
        let (s, e) = word_bounds_chars(&chars, pos);
        if s == e {
            return (text.to_string(), range);
        }
        start = s;
        end = e;
    }
    let src: String = chars[start..end].iter().collect();
    let converted = crate::core::document::apply_case_mode(&src, mode);
    let new_len = converted.chars().count();
    let mut out = String::with_capacity(text.len() + converted.len());
    out.extend(&chars[..start]);
    out.push_str(&converted);
    out.extend(&chars[end..]);
    let new_range = egui::text::CCursorRange::two(
        egui::text::CCursor::new(start),
        egui::text::CCursor::new(start + new_len),
    );
    (out, new_range)
}

fn toolbar_sep(ui: &mut Ui, palette: &Palette) {
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, 20.0), Sense::hover());
    ui.painter()
        .rect_filled(rect.shrink2(vec2(0.0, 2.0)), 0.0, palette.border);
    ui.add_space(4.0);
}

fn status_text(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).selectable(false))
}

fn short_backend(info: &str) -> String {
    let last = info.rsplit(" · ").next().unwrap_or(info);
    let short: String = last.chars().take(26).collect();
    if short.chars().count() < last.chars().count() {
        format!("{short}…")
    } else {
        short
    }
}

/// Single-row layout job that elides with "…" once it exceeds `max_width`.
fn elided_job(
    text: String,
    font_id: FontId,
    color: Color32,
    max_width: f32,
) -> egui::text::LayoutJob {
    let mut job =
        egui::text::LayoutJob::single_section(text, egui::TextFormat::simple(font_id, color));
    job.wrap.max_width = max_width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.break_on_newline = false;
    job
}

fn shorten_path(path: &str, max_chars: usize) -> String {
    if path.chars().count() <= max_chars {
        return path.to_string();
    }
    let skip = path.chars().count() - max_chars + 1;
    format!("…{}", path.chars().skip(skip).collect::<String>())
}

fn toggle_chip(ui: &mut Ui, label: &str, active: bool, tooltip: &str, palette: &Palette) -> bool {
    let text_color = if active {
        palette.accent
    } else {
        palette.text_dim
    };
    let fill = if active {
        palette.accent.gamma_multiply(0.18)
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0, palette.accent.gamma_multiply(0.75))
    } else {
        Stroke::new(1.0, palette.border)
    };
    let button = egui::Button::new(
        RichText::new(label)
            .size(12.0)
            .font(FontId::new(12.0, FontFamily::Monospace))
            .color(text_color),
    )
    .fill(fill)
    .stroke(stroke)
    .corner_radius(6.0)
    .min_size(vec2(32.0, 26.0));
    ui.add(button).on_hover_text(tooltip).clicked()
}

fn palette_hint(ui: &mut Ui, key: &str, desc: &str, palette: &Palette) {
    ui.label(
        RichText::new(key)
            .size(11.0)
            .font(FontId::new(11.0, FontFamily::Monospace))
            .color(palette.text_dim)
            .background_color(palette.panel_bg),
    );
    ui.label(RichText::new(desc).size(11.0).color(palette.text_faint));
}

fn palette_chip(ui: &mut Ui, p: &Palette, selected: bool) -> bool {
    let text_color = if selected { p.accent_text } else { p.text };
    let fill = if selected { p.accent } else { p.panel_bg };
    let stroke = if selected {
        Stroke::new(1.0, p.accent)
    } else {
        Stroke::new(1.0, p.border)
    };
    let button = egui::Button::new(RichText::new(p.name).size(12.5).color(text_color))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(7.0)
        .min_size(vec2(92.0, 28.0));
    ui.add(button).clicked()
}

struct TabClick {
    clicked: bool,
    close: bool,
    middle: bool,
}

fn draw_tab(
    ui: &mut Ui,
    palette: &Palette,
    title: &str,
    dirty: bool,
    active: bool,
    path: Option<&Path>,
) -> TabClick {
    let font = FontId::new(12.8, FontFamily::Proportional);
    let text_color = if active {
        palette.text
    } else {
        palette.text_dim
    };
    let galley = ui
        .painter()
        .layout_no_wrap(title.to_string(), font, text_color);
    let text_w = galley.size().x.min(168.0);
    let w = (13.0 + text_w + 12.0 + 24.0).clamp(104.0, 224.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    resp.context_menu(|ui| {
        if ui
            .add_enabled(path.is_some(), egui::Button::new("Copy Path"))
            .clicked()
        {
            if let Some(path) = path {
                ui.ctx().copy_text(path.display().to_string());
            }
            ui.close();
        }
    });
    let hovered = resp.hovered();
    let painter = ui.painter_at(rect);
    let bg = if active {
        palette.tab_active_bg
    } else if hovered {
        palette.hover
    } else {
        Color32::TRANSPARENT
    };
    let cr = CornerRadius {
        nw: 8,
        ne: 8,
        sw: 0,
        se: 0,
    };
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(
            Rect::from_min_max(rect.min, pos2(rect.max.x, rect.bottom() + 10.0)),
            cr,
            bg,
        );
    }
    if active {
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + 7.0, rect.top()),
                pos2(rect.max.x - 7.0, rect.top() + 2.0),
            ),
            1.0,
            palette.accent,
        );
    }
    let text_clip = Rect::from_min_max(
        pos2(rect.left() + 13.0, rect.top()),
        pos2(rect.right() - 32.0, rect.bottom()),
    );
    let tp = ui.painter_at(text_clip);
    tp.galley(
        pos2(rect.left() + 13.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );

    let close_rect =
        Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), vec2(18.0, 18.0));
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let over_close = hovered && pointer.map(|p| close_rect.contains(p)).unwrap_or(false);
    if over_close {
        painter.rect_filled(close_rect, 4.0, palette.hover);
        icons::draw_icon(
            &painter,
            close_rect.center(),
            12.0,
            Icon::Close,
            palette.text,
        );
    } else if dirty {
        painter.circle_filled(
            pos2(rect.right() - 16.0, rect.center().y),
            3.6,
            if active {
                palette.accent
            } else {
                palette.text_dim
            },
        );
    } else if hovered {
        icons::draw_icon(
            &painter,
            close_rect.center(),
            12.0,
            Icon::Close,
            palette.text_dim,
        );
    }
    let clicked = resp.clicked();
    let close = clicked && over_close;
    let middle = hovered && ui.input(|i| i.pointer.button_clicked(PointerButton::Middle));
    TabClick {
        clicked: clicked && !close,
        close,
        middle,
    }
}

fn editor_row(
    ui: &mut Ui,
    palette: &Palette,
    title: &str,
    dirty: bool,
    active: bool,
) -> egui::Response {
    let w = (ui.available_width() - 2.0).max(60.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
    let painter = ui.painter_at(rect);
    if active {
        painter.rect_filled(rect, 5.0, palette.accent_soft);
    } else if resp.hovered() {
        painter.rect_filled(rect, 5.0, palette.hover);
    }
    icons::draw_icon(
        &painter,
        pos2(rect.left() + 12.0, rect.center().y),
        14.0,
        Icon::File,
        if active {
            palette.accent
        } else {
            palette.text_faint
        },
    );
    painter.text(
        pos2(rect.left() + 24.0, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.8),
        if active {
            palette.text
        } else {
            palette.text_dim
        },
    );
    if dirty {
        painter.circle_filled(
            pos2(rect.right() - 12.0, rect.center().y),
            3.4,
            palette.accent,
        );
    }
    resp
}

#[allow(clippy::too_many_arguments)]
fn tree_dir(
    ui: &mut Ui,
    dir: &Path,
    depth: usize,
    cache: &HashMap<PathBuf, Vec<FsEntry>>,
    expanded: &HashSet<PathBuf>,
    filter: &str,
    active_path: Option<&Path>,
    pending: &mut ActionQueue,
    palette: &Palette,
) {
    if depth > 8 {
        return;
    }
    // Entries are loaded by the engine thread; the UI only reads them.
    let Some(entries) = cache.get(dir) else {
        return;
    };
    let filter_lower = filter.trim().to_lowercase();
    for e in entries {
        if !filter_lower.is_empty() && !e.name.to_lowercase().contains(&filter_lower) {
            continue;
        }
        if e.is_dir {
            let is_open = expanded.contains(&e.path);
            let resp = dir_row(ui, depth, &e.name, true, is_open, false, palette);
            if resp.clicked() {
                pending.push(Cmd::ToggleSidebarDir(e.path.clone()));
            }
            if is_open {
                tree_dir(
                    ui,
                    &e.path,
                    depth + 1,
                    cache,
                    expanded,
                    filter,
                    active_path,
                    pending,
                    palette,
                );
            }
        } else {
            let selected = active_path.map(|p| p == e.path.as_path()).unwrap_or(false);
            let resp = dir_row(ui, depth, &e.name, false, false, selected, palette);
            if resp.clicked() {
                pending.push(Cmd::OpenPath(e.path.clone()));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dir_row(
    ui: &mut Ui,
    depth: usize,
    name: &str,
    is_dir: bool,
    is_open: bool,
    selected: bool,
    palette: &Palette,
) -> egui::Response {
    let w = (ui.available_width() - 2.0).max(60.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 22.0), Sense::click());
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, 5.0, palette.accent_soft);
    } else if resp.hovered() {
        painter.rect_filled(rect, 5.0, palette.hover);
    }
    let indent = 4.0 + depth as f32 * 12.0;
    let cy = rect.center().y;
    let text_color = if selected || resp.hovered() {
        palette.text
    } else {
        palette.text_dim
    };
    if is_dir {
        let c = pos2(rect.left() + indent + 4.0, cy);
        let pts = if is_open {
            vec![
                pos2(c.x - 3.4, c.y - 1.8),
                pos2(c.x, c.y + 1.8),
                pos2(c.x + 3.4, c.y - 1.8),
            ]
        } else {
            vec![
                pos2(c.x - 1.8, c.y - 3.4),
                pos2(c.x + 1.8, c.y),
                pos2(c.x - 1.8, c.y + 3.4),
            ]
        };
        painter.add(egui::Shape::line(pts, Stroke::new(1.3, palette.text_faint)));
        icons::draw_icon(
            &painter,
            pos2(rect.left() + indent + 16.0, cy),
            14.0,
            Icon::Folder,
            if is_open {
                palette.accent
            } else {
                palette.text_dim
            },
        );
    } else {
        icons::draw_icon(
            &painter,
            pos2(rect.left() + indent + 16.0, cy),
            14.0,
            Icon::File,
            palette.text_faint,
        );
    }
    painter.text(
        pos2(rect.left() + indent + 27.0, cy),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(12.8),
        text_color,
    );
    resp
}

fn draw_welcome(ui: &mut Ui, palette: &Palette, recent: &[PathBuf], pending: &mut ActionQueue) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(54.0);
            let (logo_rect, _) = ui.allocate_exact_size(vec2(76.0, 76.0), Sense::hover());
            draw_logo(ui.painter_at(logo_rect), logo_rect, palette);
            ui.add_space(12.0);
            ui.label(RichText::new(APP_NAME).size(34.0).strong().color(palette.text));
            ui.add_space(4.0);
            ui.label(
                RichText::new("Fast, modern, native text editing — GPU accelerated or pure CPU, zero web tech.")
                    .size(14.0)
                    .color(palette.text_dim),
            );
            ui.add_space(24.0);
        });

        // Action buttons, centred.
        let btn_total = 426.0;
        let pad = ((ui.available_width() - btn_total) * 0.5).max(0.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.spacing_mut().item_spacing.x = 10.0;
            if icons::primary_button(ui, "  New File  ", palette).clicked() {
                pending.push(Cmd::NewFile);
            }
            if icons::secondary_button(ui, "  Open File…  ", palette).clicked() {
                pending.push(Cmd::OpenDialog);
            }
            if icons::secondary_button(ui, "  Open Folder…  ", palette).clicked() {
                pending.push(Cmd::OpenFolderDialog);
            }
        });
        ui.add_space(34.0);

        // Feature cards.
        let cards: [(&str, Icon, &str, &str); 3] = [
            (
                "Dual Renderer",
                Icon::Minimap,
                "GPU or CPU",
                "Hardware-accelerated wgpu or pure software rasterizer — switch any time.",
            ),
            (
                "Power Editing",
                Icon::Find,
                "Find & Replace",
                "Literal, whole-word, case-sensitive and full regex modes with live counts.",
            ),
            (
                "For Developers",
                Icon::Palette,
                "70+ Languages",
                "Syntax highlighting, line numbers, minimap, command palette and more.",
            ),
        ];
        let card_w = 212.0;
        let card_gap = 12.0;
        let total = cards.len() as f32 * card_w + (cards.len() - 1) as f32 * card_gap;
        let pad = ((ui.available_width() - total) * 0.5).max(0.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.spacing_mut().item_spacing.x = card_gap;
            for (title, icon, sub, desc) in cards {
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(12.0)
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 28.0);
                        ui.set_min_height(112.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                                ui.painter().rect_filled(r, 8.0, palette.accent_soft);
                                icons::draw_icon(&ui.painter_at(r), r.center(), 18.0, icon, palette.accent);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    ui.label(RichText::new(title).size(13.0).strong().color(palette.text));
                                    ui.label(RichText::new(sub).size(11.5).color(palette.accent));
                                });
                            });
                            ui.add_space(8.0);
                            ui.label(RichText::new(desc).size(12.0).color(palette.text_dim));
                        });
                    });
            }
            ui.add_space(8.0);
        });

        // Recent files: each entry is a two-line card — file name on top, directory
        // underneath. Both lines are elided to their own column so a long path can
        // never run into the file name.
        if !recent.is_empty() {
            ui.add_space(34.0);
            let w = 620.0;
            let pad = ((ui.available_width() - w) * 0.5).max(0.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(w);
                    ui.label(RichText::new("RECENT FILES").size(11.0).strong().color(palette.text_dim));
                    ui.add_space(8.0);
                    let row_h = 46.0;
                    let row_gap = 6.0;
                    let text_x = 38.0;
                    let right_pad = 14.0;
                    for (idx, p) in recent.iter().enumerate() {
                        let full = p.display().to_string();
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| full.clone());
                        let dir = p
                            .parent()
                            .map(|d| d.display().to_string())
                            .unwrap_or_default();
                        let dir = if dir.is_empty() {
                            String::from("(no folder)")
                        } else {
                            dir
                        };
                        let (rect, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::click());
                        let painter = ui.painter_at(rect);
                        if resp.hovered() {
                            painter.rect_filled(rect, 9.0, palette.hover);
                            painter.rect_stroke(
                                rect,
                                9.0,
                                Stroke::new(1.0, palette.accent.gamma_multiply(0.35)),
                                StrokeKind::Inside,
                            );
                        }
                        icons::draw_icon(
                            &painter,
                            pos2(rect.left() + 20.0, rect.center().y),
                            17.0,
                            Icon::File,
                            palette.accent,
                        );
                        let max_w = (rect.width() - text_x - right_pad).max(24.0);
                        let name_galley = painter.layout_job(elided_job(
                            name,
                            FontId::proportional(13.5),
                            palette.text,
                            max_w,
                        ));
                        let dir_galley = painter.layout_job(elided_job(
                            dir,
                            FontId::proportional(11.5),
                            palette.text_faint,
                            max_w,
                        ));
                        // Fixed row pitch from the font metrics so cards stay evenly spaced
                        // even when a line is empty.
                        let line_h = name_galley.rows.first().map_or(0.0, |r| r.height());
                        let gap = 1.0;
                        let top = rect.top() + (rect.height() - (line_h * 2.0 + gap)) * 0.5;
                        painter.galley(pos2(rect.left() + text_x, top), name_galley, palette.text);
                        painter.galley(
                            pos2(rect.left() + text_x, top + line_h + gap),
                            dir_galley,
                            palette.text_faint,
                        );
                        let resp = resp.on_hover_text(full);
                        if resp.clicked() {
                            pending.push(Cmd::OpenPath(p.clone()));
                        }
                        if idx + 1 < recent.len() {
                            ui.add_space(row_gap);
                        }
                    }
                });
            });
        }

        ui.add_space(36.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Ctrl+Shift+P  Command Palette   ·   Ctrl+F  Find   ·   Ctrl+,  Settings   ·   F1  Shortcuts")
                    .size(11.5)
                    .color(palette.text_faint),
            );
            ui.add_space(16.0);
        });
    });
}
