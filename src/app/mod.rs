//! Application state, commands and the command implementations.
//! Rendering of the UI lives in `ui.rs`.

mod ui;

use crate::core::document::{CaseMode, Document, EditKind, Encoding, Eol};
use crate::core::findfiles::{self, FileMatch, FindFilesRequest, FindFilesResult};
use crate::core::fonts::FontReport;
use crate::core::search::{next_match, Match, SearchEngine, SearchOptions, MATCH_LIMIT};
use crate::core::settings::{RendererKind, Settings};
use crate::core::syntax::SyntaxManager;
use crate::core::theme::Palette;
use crate::core::window_chrome::{ButtonLayout, WindowButton};
use crate::editor::hex::HexState;
use crate::editor::EditorView;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "RS Editor";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// One open document tab.
pub struct Tab {
    pub doc: Document,
    pub view: EditorView,
    pub id: u64,
    /// Effective syntax language name.
    pub language: String,
    /// Language explicitly picked by the user.
    pub language_override: Option<String>,
    /// Bookmarked line numbers (0-based, ascending). Bookmark positions follow their
    /// line number; edits that add/remove lines may shift them (same as a text marker).
    pub bookmarks: Vec<usize>,
    /// Hex editing state when this tab is in hex mode (Ctrl+Shift+H / View menu).
    pub hex: Option<HexState>,
}

impl Tab {
    /// True when the text document or the hex buffer has unsaved changes.
    pub fn is_dirty(&self) -> bool {
        self.doc.dirty || self.hex.as_ref().is_some_and(|h| h.dirty)
    }

    pub fn in_hex_mode(&self) -> bool {
        self.hex.is_some()
    }

    /// Toggle a bookmark on `line`. Returns true when it was added.
    pub fn toggle_bookmark_line(&mut self, line: usize) -> bool {
        match self.bookmarks.binary_search(&line) {
            Ok(i) => {
                self.bookmarks.remove(i);
                false
            }
            Err(i) => {
                self.bookmarks.insert(i, line);
                true
            }
        }
    }
}

/// Commands produced by menus, toolbar, shortcuts, palette and buttons.
#[derive(Clone, Debug)]
pub enum Cmd {
    NewFile,
    OpenDialog,
    OpenPath(PathBuf),
    OpenFolderDialog,
    OpenFolder(PathBuf),
    Save,
    SaveAs,
    SaveAll,
    ReloadFromDisk,
    CloseTab(usize),
    CloseActive,
    CloseAll,
    Quit,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
    Replace,
    FindNext,
    FindPrev,
    ReplaceOne,
    ReplaceAll,
    CloseFind,
    GoToLine,
    SelectTab(usize),
    NextTab,
    PrevTab,
    ToggleComment,
    DuplicateLine,
    DeleteLine,
    MoveLineUp,
    MoveLineDown,
    TrimTrailing,
    ToggleSidebar,
    ToggleWordWrap,
    ToggleWhitespace,
    ToggleMinimap,
    ToggleCurrentLine,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    SetTheme(String),
    CycleTheme,
    SetRenderer(RendererKind),
    RestartApp,
    SetEol(Eol),
    SetLanguage(String),
    CommandPalette,
    OpenSettings,
    OpenShortcuts,
    OpenAbout,
    CloseOverlay,
    ClearRecent,
    // Built-in text tools
    SortLines {
        ascending: bool,
        ignore_case: bool,
        unique: bool,
    },
    ChangeCase(CaseMode),
    ConvertTabsToSpaces,
    ConvertSpacesToTabs,
    SetEncoding(Encoding),
    // Bookmarks
    ToggleBookmark,
    NextBookmark,
    PrevBookmark,
    ClearBookmarks,
    // Hex mode
    ToggleHex,
    // Find in Files
    FindInFiles,
    CloseFindFiles,
    RunFindFiles,
    OpenFindFileMatch(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modal {
    None,
    Settings,
    Shortcuts,
    About,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseTarget {
    Tab(usize),
    All,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    pub born: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusTarget {
    Query,
    Replace,
}

#[derive(Default)]
pub struct FindState {
    pub open: bool,
    pub replace_open: bool,
    pub query: String,
    pub replacement: String,
    pub opts: SearchOptions,
    pub focus: Option<FocusTarget>,
    pub matches: Vec<Match>,
    pub current: Option<usize>,
    pub error: Option<String>,
    pub cache_key: Option<(u64, String, SearchOptions)>,
}

pub struct GotoState {
    pub input: String,
    pub focus: bool,
}

pub struct PaletteState {
    pub query: String,
    pub selected: usize,
    pub focus: bool,
}

#[derive(Clone, Debug)]
pub struct FsEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

pub struct PaletteItem {
    pub title: String,
    pub category: &'static str,
    pub hint: String,
    pub cmd: Cmd,
}

/// Find in Files dialog state and background scan handle.
pub struct FindFilesState {
    pub open: bool,
    pub query: String,
    pub folder: String,
    pub include: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub results: Vec<FileMatch>,
    pub scanning: bool,
    pub status: Option<String>,
    pub files_scanned: usize,
    pub truncated: bool,
    pub focus_query: bool,
    rx: Option<std::sync::mpsc::Receiver<Result<FindFilesResult, String>>>,
}

impl Default for FindFilesState {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            folder: String::new(),
            include: String::new(),
            regex: false,
            case_sensitive: false,
            whole_word: false,
            results: Vec::new(),
            scanning: false,
            status: None,
            files_scanned: 0,
            truncated: false,
            focus_query: true,
            rx: None,
        }
    }
}

pub struct EditorApp {
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_doc_id: u64,
    untitled_counter: usize,

    pub settings: Settings,
    pub palette: Palette,
    pub syntax: SyntaxManager,
    /// The renderer actually in use for this process.
    pub renderer: RendererKind,
    /// Human readable backend description (adapter name etc.).
    pub renderer_info: String,
    pub fonts: FontReport,

    pub find: FindState,
    pub goto: Option<GotoState>,
    pub palette_ui: Option<PaletteState>,
    pub modal: Modal,
    pub close_confirm: Option<CloseTarget>,

    pub pending: Vec<Cmd>,
    pub sidebar_root: Option<PathBuf>,
    sidebar_cache: HashMap<PathBuf, Vec<FsEntry>>,
    sidebar_expanded: HashSet<PathBuf>,
    pub sidebar_filter: String,

    pub toasts: Vec<Toast>,
    /// Updated every frame (`egui` time, seconds since start).
    pub now: f64,
    pub exit_requested: bool,
    pub applied_style: Option<(String, f32)>,
    /// Keyboard focus captured at the start of the current frame.
    pub text_focus_at_frame_start: bool,
    /// Whether a modal / overlay was open at the start of the current frame.
    pub overlay_at_frame_start: bool,
    /// Where the window buttons sit in the self-drawn title bar (follows GNOME
    /// `button-layout` on Linux, native conventions on Windows/macOS).
    pub chrome: ButtonLayout,
    /// Setting value `chrome` was resolved from (re-resolved when it changes).
    pub chrome_key: String,
    /// True when the window surface is transparent and the UI draws rounded corners
    /// with real alpha (GPU backend on Wayland/X11/macOS).
    pub transparent_chrome: bool,
    /// Find in Files dialog and background scan state.
    pub find_files: FindFilesState,
}

impl EditorApp {
    pub fn new(
        settings: Settings,
        renderer: RendererKind,
        renderer_info: String,
        fonts: FontReport,
        syntax: SyntaxManager,
    ) -> Self {
        let palette = Palette::by_name(&settings.theme);
        let chrome = ButtonLayout::resolve(&settings.button_layout);
        let chrome_key = settings.button_layout.clone();
        Self {
            tabs: Vec::new(),
            active: 0,
            next_doc_id: 1,
            untitled_counter: 0,
            settings,
            palette,
            syntax,
            renderer,
            renderer_info,
            fonts,
            find: FindState::default(),
            goto: None,
            palette_ui: None,
            modal: Modal::None,
            close_confirm: None,
            pending: Vec::new(),
            sidebar_root: None,
            sidebar_cache: HashMap::new(),
            sidebar_expanded: HashSet::new(),
            sidebar_filter: String::new(),
            toasts: Vec::new(),
            now: 0.0,
            exit_requested: false,
            applied_style: None,
            text_focus_at_frame_start: false,
            overlay_at_frame_start: false,
            chrome,
            chrome_key,
            transparent_chrome: false,
            find_files: FindFilesState::default(),
        }
    }

    // ------------------------------------------------------------------
    // Small helpers
    // ------------------------------------------------------------------

    pub fn has_tab(&self) -> bool {
        !self.tabs.is_empty() && self.active < self.tabs.len()
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn persist(&self) {
        if let Err(e) = self.settings.save() {
            log::warn!("{e}");
        }
    }

    pub fn toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        self.toasts.push(Toast {
            text: text.into(),
            kind,
            born: self.now,
        });
        if self.toasts.len() > 6 {
            self.toasts.remove(0);
        }
    }

    pub fn window_title(&self) -> String {
        match self.active_tab() {
            Some(tab) => format!(
                "{}{} — {}",
                if tab.is_dirty() { "● " } else { "" },
                tab.doc.display_name,
                APP_NAME
            ),
            None => APP_NAME.to_string(),
        }
    }

    pub fn focus_stop(&self, ctx: &egui::Context) {
        ctx.memory_mut(|m| m.stop_text_input());
    }

    // ------------------------------------------------------------------
    // Documents
    // ------------------------------------------------------------------

    pub fn new_file(&mut self) {
        self.untitled_counter += 1;
        let doc = Document::new_untitled(self.untitled_counter);
        let language = self.syntax.plain_text_name();
        let id = self.next_doc_id;
        self.next_doc_id += 1;
        self.tabs.push(Tab {
            doc,
            view: EditorView::new(),
            id,
            language,
            language_override: None,
            bookmarks: Vec::new(),
            hex: None,
        });
        self.active = self.tabs.len() - 1;
        self.find.cache_key = None;
    }

    /// Add an in-memory document (used by tests and headless rendering).
    pub fn add_text_document(&mut self, name: &str, text: &str, language: Option<&str>) -> usize {
        let doc = Document::from_text(name, text);
        let first_line = doc.line_text(0);
        let lang = match language {
            Some(l) => l.to_string(),
            None => {
                let p = doc.path.clone().unwrap_or_else(|| PathBuf::from(name));
                self.syntax.detect_language(Some(&p), &first_line)
            }
        };
        let id = self.next_doc_id;
        self.next_doc_id += 1;
        self.tabs.push(Tab {
            doc,
            view: EditorView::new(),
            id,
            language: lang,
            language_override: language.map(|s| s.to_string()),
            bookmarks: Vec::new(),
            hex: None,
        });
        self.active = self.tabs.len() - 1;
        self.find.cache_key = None;
        self.active
    }

    fn same_path(a: &Path, b: &Path) -> bool {
        if a == b {
            return true;
        }
        match (a.canonicalize(), b.canonicalize()) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        }
    }

    /// Open a file in a new tab (or focus the existing tab for that file).
    pub fn open_path(&mut self, path: &Path) -> bool {
        if let Some(i) = self.tabs.iter().position(|t| match &t.doc.path {
            Some(p) => Self::same_path(p, path),
            None => false,
        }) {
            self.select_tab(i);
            return true;
        }
        match Document::open(path) {
            Ok(doc) => {
                let first_line = doc.line_text(0);
                let language = self
                    .syntax
                    .detect_language(doc.path.as_deref(), &first_line);
                let id = self.next_doc_id;
                self.next_doc_id += 1;
                self.tabs.push(Tab {
                    doc,
                    view: EditorView::new(),
                    id,
                    language,
                    language_override: None,
                    bookmarks: Vec::new(),
                    hex: None,
                });
                self.active = self.tabs.len() - 1;
                self.settings.add_recent(path);
                self.persist();
                self.find.cache_key = None;
                self.find.current = None;
                true
            }
            Err(e) => {
                // Binary files cannot be decoded as text: open them in hex mode instead.
                if e.contains("Binary file detected") {
                    return match HexState::from_file(path) {
                        Ok(hex) => {
                            let mut doc = Document::new_untitled(0);
                            doc.path = Some(path.to_path_buf());
                            doc.display_name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| path.display().to_string());
                            doc.disk_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                            let language = self.syntax.plain_text_name();
                            let id = self.next_doc_id;
                            self.next_doc_id += 1;
                            self.tabs.push(Tab {
                                doc,
                                view: EditorView::new(),
                                id,
                                language,
                                language_override: None,
                                bookmarks: Vec::new(),
                                hex: Some(hex),
                            });
                            self.active = self.tabs.len() - 1;
                            self.settings.add_recent(path);
                            self.persist();
                            self.find.cache_key = None;
                            self.find.current = None;
                            self.toast("Binary file opened in hex mode", ToastKind::Info);
                            true
                        }
                        Err(hex_err) => {
                            self.toast(hex_err, ToastKind::Error);
                            false
                        }
                    };
                }
                self.toast(e, ToastKind::Error);
                false
            }
        }
    }

    pub fn select_tab(&mut self, idx: usize) {
        if idx < self.tabs.len() {
            self.active = idx;
            self.find.cache_key = None;
            self.find.current = None;
        }
    }

    fn close_tab_force(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.active = 0;
            self.find.open = false;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if idx < self.active {
            self.active -= 1;
        }
        self.find.cache_key = None;
        self.find.current = None;
    }

    fn request_close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        if self.tabs[idx].is_dirty() {
            self.close_confirm = Some(CloseTarget::Tab(idx));
        } else {
            self.close_tab_force(idx);
        }
    }

    fn request_close_all(&mut self) {
        if self.tabs.iter().any(|t| t.is_dirty()) {
            self.close_confirm = Some(CloseTarget::All);
        } else {
            while !self.tabs.is_empty() {
                self.close_tab_force(self.tabs.len() - 1);
            }
        }
    }

    /// Save the tab at `idx`. Opens a "Save As" dialog when needed. Returns true on success.
    pub fn save_tab(&mut self, idx: usize, save_as: bool) -> bool {
        if idx >= self.tabs.len() {
            return false;
        }
        if self.tabs[idx].in_hex_mode() {
            return self.save_hex_tab(idx, save_as);
        }
        let needs_dialog = save_as || self.tabs[idx].doc.path.is_none();
        let mut target: Option<PathBuf> = None;
        if needs_dialog {
            let name = self.tabs[idx].doc.display_name.clone();
            let mut dialog = rfd::FileDialog::new()
                .set_title("Save As")
                .set_file_name(&name)
                .add_filter(
                    "Text files",
                    &[
                        "txt", "md", "rs", "py", "json", "toml", "yaml", "yml", "c", "h", "cpp",
                        "hpp", "cs", "java", "go", "js", "ts", "tsx", "html", "css", "xml", "sh",
                        "bat", "ps1", "sql", "log", "csv", "ini", "conf",
                    ],
                )
                .add_filter("All files", &["*"]);
            if let Some(dir) = self.tabs[idx].doc.path.as_ref().and_then(|p| p.parent()) {
                dialog = dialog.set_directory(dir);
            }
            match dialog.save_file() {
                Some(p) => target = Some(p),
                None => return false,
            }
        }
        let trim = self.settings.trim_on_save;
        let (result, new_language) = {
            let syntax = &self.syntax;
            let tab = &mut self.tabs[idx];
            if trim {
                tab.doc.trim_trailing_whitespace();
            }
            let result = tab.doc.save(target.as_deref());
            let mut new_language = None;
            if result.is_ok() && tab.language_override.is_none() {
                let first_line = tab.doc.line_text(0);
                let lang = syntax.detect_language(tab.doc.path.as_deref(), &first_line);
                if lang != tab.language {
                    new_language = Some(lang);
                }
            }
            (result, new_language)
        };
        match result {
            Ok(path) => {
                if let Some(lang) = new_language {
                    if let Some(tab) = self.tabs.get_mut(idx) {
                        tab.language = lang;
                        tab.view.invalidate();
                    }
                }
                self.settings.add_recent(&path);
                self.persist();
                let name = self.tabs[idx].doc.display_name.clone();
                self.toast(format!("Saved {name}"), ToastKind::Success);
                true
            }
            Err(e) => {
                self.toast(e, ToastKind::Error);
                false
            }
        }
    }

    fn save_active(&mut self, save_as: bool) -> bool {
        if let Some(idx) = self.has_tab().then_some(self.active) {
            self.save_tab(idx, save_as)
        } else {
            false
        }
    }

    /// Save every dirty tab. Returns false if the user cancelled any dialog or saving failed.
    fn save_all_dirty(&mut self) -> bool {
        let indices: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.is_dirty())
            .map(|(i, _)| i)
            .collect();
        for i in indices {
            if i >= self.tabs.len() {
                continue;
            }
            if !self.tabs[i].is_dirty() {
                continue;
            }
            if !self.save_tab(i, false) {
                return false;
            }
        }
        true
    }

    pub fn confirm_save_and_close(&mut self) {
        let Some(target) = self.close_confirm.clone() else {
            return;
        };
        match target {
            CloseTarget::Tab(idx) => {
                if idx >= self.tabs.len() {
                    self.close_confirm = None;
                    return;
                }
                if self.save_tab(idx, false) {
                    self.close_confirm = None;
                    self.close_tab_force(idx);
                }
                // Otherwise keep the dialog open (save was cancelled or failed).
            }
            CloseTarget::All => {
                if self.save_all_dirty() {
                    self.close_confirm = None;
                    while !self.tabs.is_empty() {
                        self.close_tab_force(self.tabs.len() - 1);
                    }
                }
            }
            CloseTarget::Quit => {
                if self.save_all_dirty() {
                    self.close_confirm = None;
                    self.exit_requested = true;
                }
            }
        }
    }

    pub fn confirm_discard_and_close(&mut self) {
        let Some(target) = self.close_confirm.clone() else {
            return;
        };
        self.close_confirm = None;
        match target {
            CloseTarget::Tab(idx) => self.close_tab_force(idx),
            CloseTarget::All => {
                while !self.tabs.is_empty() {
                    self.close_tab_force(self.tabs.len() - 1);
                }
            }
            CloseTarget::Quit => self.exit_requested = true,
        }
    }

    /// Called by the window backend when the OS asks to close the window.
    /// Returns true when the app may exit immediately.
    pub fn handle_close_request(&mut self) -> bool {
        if self.exit_requested {
            return true;
        }
        if self.tabs.iter().any(|t| t.is_dirty()) {
            self.close_confirm = Some(CloseTarget::Quit);
            false
        } else {
            self.exit_requested = true;
            true
        }
    }

    // ------------------------------------------------------------------
    // Find / replace
    // ------------------------------------------------------------------

    /// Open files (and folders) dropped onto the window from the OS file manager.
    /// Returns the number of dropped items handled.
    pub fn handle_dropped_files(&mut self, ctx: &egui::Context) -> usize {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        let mut files = 0usize;
        let mut folders = 0usize;
        for path in dropped {
            if path.is_dir() {
                self.open_folder(path);
                folders += 1;
            } else if self.open_path(&path) {
                files += 1;
            }
        }
        if files > 0 || folders > 0 {
            let msg = match (files, folders) {
                (n, 0) => format!("Opened {n} dropped file{}", if n == 1 { "" } else { "s" }),
                (0, 1) => "Opened dropped folder in the explorer".to_string(),
                (n, 1) => format!(
                    "Opened {n} dropped file{} and switched folder",
                    if n == 1 { "" } else { "s" }
                ),
                (n, _f) => format!("Opened {n} files and switched folder"),
            };
            self.toast(msg, ToastKind::Success);
        }
        files + folders
    }

    /// Paths currently being hovered over the window during a drag from the OS.
    pub fn hovered_drop_paths(ctx: &egui::Context) -> Vec<PathBuf> {
        ctx.input(|i| {
            i.raw
                .hovered_files
                .iter()
                .filter_map(|h| h.path.clone())
                .collect()
        })
    }

    pub fn close_find(&mut self, ctx: &egui::Context) {
        self.find.open = false;
        self.find.replace_open = false;
        self.find.focus = None;
        self.focus_stop(ctx);
    }

    pub fn open_find(&mut self, replace: bool) {
        if !self.has_tab() {
            return;
        }
        // Pre-fill the query from a single-line selection.
        if let Some(tab) = self.active_tab() {
            if let Some((s, e)) = tab.doc.selection() {
                if e - s <= 200 {
                    let text = tab.doc.rope.slice(s..e).to_string();
                    if !text.contains('\n') && !text.is_empty() {
                        self.find.query = text;
                        self.find.cache_key = None;
                    }
                }
            }
        }
        if !self.find.open {
            self.find.open = true;
        }
        self.find.replace_open = replace;
        self.find.focus = Some(FocusTarget::Query);
        self.refresh_find();
    }

    /// Recompute the match list for the active document when needed.
    pub fn refresh_find(&mut self) {
        let Some(tab) = self.tabs.get(self.active) else {
            self.find.matches.clear();
            self.find.current = None;
            self.find.error = None;
            self.find.cache_key = None;
            return;
        };
        let key = (tab.doc.version, self.find.query.clone(), self.find.opts);
        if self.find.cache_key.as_ref() == Some(&key) {
            return;
        }
        self.find.cache_key = Some(key);
        self.find.error = None;
        if self.find.query.is_empty() {
            self.find.matches.clear();
            self.find.current = None;
            return;
        }
        match SearchEngine::new(&self.find.query, self.find.opts) {
            Ok(engine) => {
                // Chunked search over the rope: works on huge documents without copying.
                self.find.matches = engine.find_all_rope(&tab.doc.rope, MATCH_LIMIT);
                if let Some(cur) = self.find.current {
                    if cur >= self.find.matches.len() {
                        self.find.current = None;
                    }
                }
            }
            Err(e) => {
                self.find.error = Some(e);
                self.find.matches.clear();
                self.find.current = None;
            }
        }
    }

    fn select_match(&mut self, idx: usize) {
        let Some(m) = self.find.matches.get(idx).cloned() else {
            return;
        };
        self.find.current = Some(idx);
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.doc.cursor = m.end.min(tab.doc.len_chars());
            tab.doc.anchor = Some(m.start.min(tab.doc.len_chars()));
            tab.doc.goal_col = None;
            tab.doc.break_coalescing();
            tab.view.reveal_cursor();
        }
    }

    pub fn find_step(&mut self, forward: bool) {
        if !self.has_tab() {
            return;
        }
        self.refresh_find();
        if let Some(err) = &self.find.error {
            let msg = format!("Invalid pattern: {err}");
            self.toast(msg, ToastKind::Error);
            return;
        }
        if self.find.query.is_empty() {
            return;
        }
        if self.find.matches.is_empty() {
            self.find.current = None;
            self.toast("No matches found", ToastKind::Warning);
            return;
        }
        let (cursor, sel) = {
            let tab = &self.tabs[self.active];
            (tab.doc.cursor, tab.doc.selection())
        };
        let mut from = match sel {
            Some((s, e)) => {
                if let Some(cur) = self.find.current {
                    if let Some(m) = self.find.matches.get(cur) {
                        if m.start == s && m.end == e {
                            if forward {
                                e
                            } else {
                                s
                            }
                        } else if forward {
                            s
                        } else {
                            e
                        }
                    } else if forward {
                        s
                    } else {
                        e
                    }
                } else if forward {
                    s
                } else {
                    e
                }
            }
            None => cursor,
        };
        if !forward && sel.is_none() {
            from = cursor;
        }
        let Some(idx) = next_match(&self.find.matches, from, forward, true) else {
            return;
        };
        let m = self.find.matches[idx].clone();
        let wrapped = if forward {
            m.start < from
        } else {
            m.end > from
        };
        self.select_match(idx);
        if wrapped {
            let msg = if forward {
                "Search wrapped to top"
            } else {
                "Search wrapped to bottom"
            };
            self.toast(msg, ToastKind::Info);
        }
    }

    pub fn replace_one(&mut self) {
        if !self.has_tab() {
            return;
        }
        self.refresh_find();
        if let Some(err) = &self.find.error {
            let msg = format!("Invalid pattern: {err}");
            self.toast(msg, ToastKind::Error);
            return;
        }
        if self.find.query.is_empty() {
            return;
        }
        let matched_now = {
            let tab = &self.tabs[self.active];
            match (self.find.current, tab.doc.selection()) {
                (Some(i), Some((s, e))) => self
                    .find
                    .matches
                    .get(i)
                    .map(|m| m.start == s && m.end == e)
                    .unwrap_or(false),
                _ => false,
            }
        };
        if !matched_now {
            self.find_step(true);
            return;
        }
        let i = self.find.current.unwrap();
        let m = self.find.matches[i].clone();
        let new_text = {
            let tab = &self.tabs[self.active];
            match SearchEngine::new(&self.find.query, self.find.opts) {
                Ok(engine) => engine.expand_for_match(&tab.doc.rope, &m, &self.find.replacement),
                Err(_) => self.find.replacement.clone(),
            }
        };
        let inserted_chars = new_text.chars().count();
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.doc
                .apply_edit(m.start, m.end, &new_text, EditKind::Other);
            tab.doc.break_coalescing();
            tab.view.reveal_cursor();
        }
        self.find.cache_key = None;
        self.refresh_find();
        let from = m.start + inserted_chars;
        if let Some(j) = next_match(&self.find.matches, from, true, true) {
            self.select_match(j);
        } else {
            self.find.current = None;
        }
    }

    pub fn replace_all(&mut self) {
        if !self.has_tab() || self.find.query.is_empty() {
            return;
        }
        self.refresh_find();
        if let Some(err) = &self.find.error {
            let msg = format!("Invalid pattern: {err}");
            self.toast(msg, ToastKind::Error);
            return;
        }
        let edits: Vec<(usize, usize, String)> = {
            let tab = &self.tabs[self.active];
            match SearchEngine::new(&self.find.query, self.find.opts) {
                Ok(engine) => engine
                    .replacements_in_rope(&tab.doc.rope, &self.find.replacement, MATCH_LIMIT)
                    .into_iter()
                    .map(|(m, t)| (m.start, m.end, t))
                    .collect(),
                Err(_) => Vec::new(),
            }
        };
        if edits.is_empty() {
            self.toast("No matches found", ToastKind::Warning);
            return;
        }
        let n = edits.len();
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.doc.apply_multi_edits(&edits);
            tab.doc.break_coalescing();
            tab.view.reveal_cursor();
        }
        self.find.cache_key = None;
        self.refresh_find();
        self.find.current = None;
        self.toast(
            format!("Replaced {n} occurrence{}", if n == 1 { "" } else { "s" }),
            ToastKind::Success,
        );
    }

    // ------------------------------------------------------------------
    // Go to line
    // ------------------------------------------------------------------

    pub fn open_goto(&mut self) {
        if !self.has_tab() {
            return;
        }
        self.goto = Some(GotoState {
            input: String::new(),
            focus: true,
        });
    }

    pub fn submit_goto(&mut self, ctx: &egui::Context) {
        let Some(goto) = self.goto.take() else {
            return;
        };
        let Some(line_no) = goto.input.trim().parse::<usize>().ok() else {
            self.toast("Enter a line number", ToastKind::Warning);
            self.goto = Some(GotoState {
                input: String::new(),
                focus: true,
            });
            return;
        };
        if let Some(tab) = self.tabs.get_mut(self.active) {
            let line = line_no.clamp(1, tab.doc.len_lines()) - 1;
            let pos = tab.doc.line_start(line);
            tab.doc.move_cursor_to(pos, false);
            tab.doc.break_coalescing();
            tab.view.reveal_cursor();
        }
        self.focus_stop(ctx);
    }

    // ------------------------------------------------------------------
    // Command palette items
    // ------------------------------------------------------------------

    pub fn palette_items(&self) -> Vec<PaletteItem> {
        let mut items: Vec<PaletteItem> = Vec::new();
        let mut push = |category: &'static str, title: &str, hint: &str, cmd: Cmd| {
            items.push(PaletteItem {
                title: title.to_string(),
                category,
                hint: hint.to_string(),
                cmd,
            });
        };
        let has_doc = self.has_tab();
        let has_path = self
            .active_tab()
            .map(|t| t.doc.path.is_some())
            .unwrap_or(false);
        push("File", "New File", "Ctrl+N", Cmd::NewFile);
        push("File", "Open File…", "Ctrl+O", Cmd::OpenDialog);
        push("File", "Open Folder…", "", Cmd::OpenFolderDialog);
        push("File", "Save", "Ctrl+S", Cmd::Save);
        push("File", "Save As…", "Ctrl+Shift+S", Cmd::SaveAs);
        push("File", "Save All", "", Cmd::SaveAll);
        if has_path {
            push("File", "Reload from Disk", "", Cmd::ReloadFromDisk);
        }
        push("File", "Close Tab", "Ctrl+W", Cmd::CloseActive);
        push("File", "Close All Tabs", "", Cmd::CloseAll);
        push("File", "Quit", "Ctrl+Q", Cmd::Quit);

        if has_doc {
            push("Edit", "Undo", "Ctrl+Z", Cmd::Undo);
            push("Edit", "Redo", "Ctrl+Y", Cmd::Redo);
            push("Edit", "Cut", "Ctrl+X", Cmd::Cut);
            push("Edit", "Copy", "Ctrl+C", Cmd::Copy);
            push("Edit", "Paste", "Ctrl+V", Cmd::Paste);
            push("Edit", "Select All", "Ctrl+A", Cmd::SelectAll);
            push("Edit", "Duplicate Line", "Ctrl+D", Cmd::DuplicateLine);
            push("Edit", "Delete Line", "Ctrl+Shift+K", Cmd::DeleteLine);
            push("Edit", "Move Line Up", "Alt+↑", Cmd::MoveLineUp);
            push("Edit", "Move Line Down", "Alt+↓", Cmd::MoveLineDown);
            push("Edit", "Toggle Comment", "Ctrl+/", Cmd::ToggleComment);
            push("Edit", "Trim Trailing Whitespace", "", Cmd::TrimTrailing);
            push(
                "Edit",
                "Sort Lines: Ascending",
                "",
                Cmd::SortLines {
                    ascending: true,
                    ignore_case: false,
                    unique: false,
                },
            );
            push(
                "Edit",
                "Sort Lines: Descending",
                "",
                Cmd::SortLines {
                    ascending: false,
                    ignore_case: false,
                    unique: false,
                },
            );
            push(
                "Edit",
                "Sort Lines: Ascending (Ignore Case)",
                "",
                Cmd::SortLines {
                    ascending: true,
                    ignore_case: true,
                    unique: false,
                },
            );
            push(
                "Edit",
                "Sort Lines: Descending (Ignore Case)",
                "",
                Cmd::SortLines {
                    ascending: false,
                    ignore_case: true,
                    unique: false,
                },
            );
            push(
                "Edit",
                "Sort Lines: Ascending + Unique",
                "",
                Cmd::SortLines {
                    ascending: true,
                    ignore_case: true,
                    unique: true,
                },
            );
            push(
                "Edit",
                "Convert Case: UPPERCASE",
                "",
                Cmd::ChangeCase(CaseMode::Upper),
            );
            push(
                "Edit",
                "Convert Case: lowercase",
                "",
                Cmd::ChangeCase(CaseMode::Lower),
            );
            push(
                "Edit",
                "Convert Case: Title Case",
                "",
                Cmd::ChangeCase(CaseMode::Title),
            );
            push(
                "Edit",
                "Convert Case: iNVERT cASE",
                "",
                Cmd::ChangeCase(CaseMode::Invert),
            );
            push(
                "Edit",
                "Convert Tabs to Spaces",
                "",
                Cmd::ConvertTabsToSpaces,
            );
            push(
                "Edit",
                "Convert Spaces to Tabs",
                "",
                Cmd::ConvertSpacesToTabs,
            );
            push("Edit", "Toggle Bookmark", "Ctrl+F2", Cmd::ToggleBookmark);
            push("Edit", "Next Bookmark", "F2", Cmd::NextBookmark);
            push("Edit", "Previous Bookmark", "Shift+F2", Cmd::PrevBookmark);
            push("Edit", "Clear Bookmarks", "", Cmd::ClearBookmarks);
            push("View", "Toggle Hex Mode", "Ctrl+Shift+H", Cmd::ToggleHex);
        }
        for e in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
        ] {
            push(
                "File",
                &format!("Encoding: {}", e.label()),
                if self.active_tab().map(|t| t.doc.encoding) == Some(e) {
                    "Active"
                } else {
                    ""
                },
                Cmd::SetEncoding(e),
            );
        }
        for e in Eol::all() {
            push(
                "File",
                &format!("Line Endings: {}", e.label()),
                if self.active_tab().map(|t| t.doc.eol) == Some(e) {
                    "Active"
                } else {
                    ""
                },
                Cmd::SetEol(e),
            );
        }
        push("Search", "Find…", "Ctrl+F", Cmd::Find);
        push("Search", "Replace…", "Ctrl+H", Cmd::Replace);
        push("Search", "Find Next", "F3", Cmd::FindNext);
        push("Search", "Find Previous", "Shift+F3", Cmd::FindPrev);
        push("Search", "Find in Files…", "Ctrl+Shift+F", Cmd::FindInFiles);
        push("Search", "Go to Line…", "Ctrl+G", Cmd::GoToLine);

        push(
            "View",
            "Toggle Sidebar",
            if self.settings.sidebar_visible {
                "On"
            } else {
                "Off"
            },
            Cmd::ToggleSidebar,
        );
        push(
            "View",
            "Toggle Word Wrap",
            if self.settings.word_wrap { "On" } else { "Off" },
            Cmd::ToggleWordWrap,
        );
        push(
            "View",
            "Toggle Whitespace Characters",
            if self.settings.show_whitespace {
                "On"
            } else {
                "Off"
            },
            Cmd::ToggleWhitespace,
        );
        push(
            "View",
            "Toggle Minimap",
            if self.settings.show_minimap {
                "On"
            } else {
                "Off"
            },
            Cmd::ToggleMinimap,
        );
        push(
            "View",
            "Toggle Current Line Highlight",
            if self.settings.highlight_current_line {
                "On"
            } else {
                "Off"
            },
            Cmd::ToggleCurrentLine,
        );
        push("View", "Zoom In", "Ctrl++", Cmd::ZoomIn);
        push("View", "Zoom Out", "Ctrl+-", Cmd::ZoomOut);
        push("View", "Reset Zoom", "Ctrl+0", Cmd::ZoomReset);
        push("View", "Next Theme", "", Cmd::CycleTheme);
        for p in Palette::ALL.iter() {
            push(
                "View",
                &format!("Use Theme: {}", p.name),
                if self.palette.name == p.name {
                    "Active"
                } else {
                    ""
                },
                Cmd::SetTheme(p.name.to_string()),
            );
        }
        push(
            "Render",
            "Use GPU Rendering (wgpu)",
            "",
            Cmd::SetRenderer(RendererKind::Gpu),
        );
        push(
            "Render",
            "Use CPU Rendering (software)",
            "",
            Cmd::SetRenderer(RendererKind::Cpu),
        );
        push("Help", "Keyboard Shortcuts", "F1", Cmd::OpenShortcuts);
        push("Help", "Settings", "Ctrl+,", Cmd::OpenSettings);
        push("Help", "About RS Editor", "", Cmd::OpenAbout);
        items
    }

    pub fn filtered_palette(items: &[PaletteItem], query: &str) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return (0..items.len()).collect();
        }
        let tokens: Vec<&str> = q.split_whitespace().collect();
        let mut out = Vec::new();
        for (i, it) in items.iter().enumerate() {
            let hay = format!("{} {}", it.category, it.title).to_lowercase();
            if tokens.iter().all(|t| hay.contains(t)) {
                out.push(i);
            }
        }
        out
    }

    // ------------------------------------------------------------------
    // Command execution
    // ------------------------------------------------------------------

    pub fn execute(&mut self, cmd: Cmd, ctx: &egui::Context) {
        // Text-editing commands operate on the rope, which is hidden while hex mode is
        // active; steer the user back to the text view instead of editing invisibly.
        let hex_blocked = self.active_tab().is_some_and(|t| t.in_hex_mode())
            && matches!(
                &cmd,
                Cmd::Undo
                    | Cmd::Redo
                    | Cmd::Cut
                    | Cmd::Copy
                    | Cmd::Paste
                    | Cmd::SelectAll
                    | Cmd::Find
                    | Cmd::Replace
                    | Cmd::FindNext
                    | Cmd::FindPrev
                    | Cmd::ReplaceOne
                    | Cmd::ReplaceAll
                    | Cmd::ToggleComment
                    | Cmd::DuplicateLine
                    | Cmd::DeleteLine
                    | Cmd::MoveLineUp
                    | Cmd::MoveLineDown
                    | Cmd::TrimTrailing
                    | Cmd::SortLines { .. }
                    | Cmd::ChangeCase(_)
                    | Cmd::ConvertTabsToSpaces
                    | Cmd::ConvertSpacesToTabs
                    | Cmd::ToggleBookmark
                    | Cmd::NextBookmark
                    | Cmd::PrevBookmark
                    | Cmd::ClearBookmarks
            );
        if hex_blocked {
            self.toast(
                "Not available in hex mode — toggle hex mode off first",
                ToastKind::Info,
            );
            return;
        }
        match cmd {
            Cmd::NewFile => self.new_file(),
            Cmd::OpenDialog => {
                let files = rfd::FileDialog::new()
                    .set_title("Open File")
                    .add_filter(
                        "Text files",
                        &[
                            "txt", "md", "rs", "py", "json", "toml", "yaml", "yml", "c", "h",
                            "cpp", "hpp", "cs", "java", "go", "js", "ts", "tsx", "html", "css",
                            "xml", "sh", "bat", "ps1", "sql", "log", "csv", "ini", "conf",
                        ],
                    )
                    .add_filter("All files", &["*"])
                    .pick_files();
                if let Some(paths) = files {
                    for p in paths {
                        self.open_path(&p);
                    }
                }
            }
            Cmd::OpenPath(p) => {
                self.open_path(&p);
            }
            Cmd::OpenFolderDialog => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Open Folder")
                    .pick_folder()
                {
                    self.open_folder(dir);
                }
            }
            Cmd::OpenFolder(dir) => self.open_folder(dir),
            Cmd::Save => {
                self.save_active(false);
            }
            Cmd::SaveAs => {
                self.save_active(true);
            }
            Cmd::SaveAll => {
                self.save_all_dirty();
            }
            Cmd::ReloadFromDisk => {
                let Some(tab) = self.active_tab_mut() else {
                    return;
                };
                if tab.doc.path.is_none() {
                    self.toast("This document has not been saved yet", ToastKind::Info);
                    return;
                }
                match tab.doc.reload() {
                    Ok(()) => {
                        tab.view.invalidate();
                        tab.view.reveal_cursor();
                        let name = tab.doc.display_name.clone();
                        self.find.cache_key = None;
                        self.toast(format!("Reloaded {name}"), ToastKind::Success);
                    }
                    Err(e) => self.toast(e, ToastKind::Error),
                }
            }
            Cmd::CloseTab(i) => self.request_close_tab(i),
            Cmd::CloseActive => {
                if self.has_tab() {
                    self.request_close_tab(self.active);
                }
            }
            Cmd::CloseAll => self.request_close_all(),
            Cmd::Quit => {
                if self.tabs.iter().any(|t| t.is_dirty()) {
                    self.close_confirm = Some(CloseTarget::Quit);
                } else {
                    self.exit_requested = true;
                }
            }
            Cmd::Undo => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.undo() {
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
            }
            Cmd::Redo => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.redo() {
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
            }
            Cmd::Cut => {
                if let Some(tab) = self.active_tab_mut() {
                    if let Some((s, e)) = tab.doc.selection() {
                        let text = tab.doc.rope.slice(s..e).to_string();
                        ctx.copy_text(text);
                        tab.doc.apply_edit(s, e, "", EditKind::Other);
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
            }
            Cmd::Copy => {
                if let Some(tab) = self.active_tab() {
                    let text = tab.doc.selected_text();
                    if !text.is_empty() {
                        ctx.copy_text(text);
                    }
                }
            }
            Cmd::Paste => {
                let text = arboard::Clipboard::new()
                    .and_then(|mut c| c.get_text())
                    .ok();
                if let Some(text) = text {
                    if let Some(tab) = self.active_tab_mut() {
                        let normalized = crate::core::document::normalize_newlines(&text);
                        tab.doc.insert_at_cursor(&normalized, EditKind::Other);
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
            }
            Cmd::SelectAll => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.doc.select_all();
                    tab.doc.break_coalescing();
                    tab.view.reveal_cursor();
                }
            }
            Cmd::Find => self.open_find(false),
            Cmd::Replace => self.open_find(true),
            Cmd::FindNext => {
                if !self.find.open && self.find.query.is_empty() {
                    self.open_find(false);
                } else {
                    self.find_step(true);
                }
            }
            Cmd::FindPrev => {
                if !self.find.open && self.find.query.is_empty() {
                    self.open_find(false);
                } else {
                    self.find_step(false);
                }
            }
            Cmd::ReplaceOne => self.replace_one(),
            Cmd::ReplaceAll => self.replace_all(),
            Cmd::CloseFind => self.close_find(ctx),
            Cmd::GoToLine => self.open_goto(),
            Cmd::SelectTab(i) => self.select_tab(i),
            Cmd::NextTab => {
                if !self.tabs.is_empty() {
                    self.select_tab((self.active + 1) % self.tabs.len());
                }
            }
            Cmd::PrevTab => {
                if !self.tabs.is_empty() {
                    let n = self.tabs.len();
                    self.select_tab((self.active + n - 1) % n);
                }
            }
            Cmd::ToggleComment => {
                let language = self
                    .active_tab()
                    .map(|t| t.language.clone())
                    .unwrap_or_default();
                match self.syntax.line_comment_prefix(&language) {
                    Some(prefix) => {
                        if let Some(tab) = self.active_tab_mut() {
                            if tab.doc.toggle_comment(prefix) {
                                tab.doc.break_coalescing();
                                tab.view.reveal_cursor();
                            }
                        }
                    }
                    None => self.toast(
                        format!("{language} has no line comment syntax"),
                        ToastKind::Info,
                    ),
                }
            }
            Cmd::DuplicateLine => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.duplicate_lines() {
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
            }
            Cmd::DeleteLine => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.delete_lines() {
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
            }
            Cmd::MoveLineUp => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.move_lines(true) {
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
            }
            Cmd::MoveLineDown => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.move_lines(false) {
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
            }
            Cmd::TrimTrailing => {
                if let Some(tab) = self.active_tab_mut() {
                    let removed = tab.doc.trim_trailing_whitespace();
                    if removed > 0 {
                        tab.doc.break_coalescing();
                    }
                    self.toast(
                        if removed == 0 {
                            "No trailing whitespace found".to_string()
                        } else {
                            format!(
                                "Removed {removed} trailing whitespace character{}",
                                if removed == 1 { "" } else { "s" }
                            )
                        },
                        if removed == 0 {
                            ToastKind::Info
                        } else {
                            ToastKind::Success
                        },
                    );
                }
            }
            Cmd::ToggleSidebar => {
                self.settings.sidebar_visible = !self.settings.sidebar_visible;
                self.persist();
            }
            Cmd::ToggleWordWrap => {
                self.settings.word_wrap = !self.settings.word_wrap;
                self.persist();
            }
            Cmd::ToggleWhitespace => {
                self.settings.show_whitespace = !self.settings.show_whitespace;
                self.persist();
            }
            Cmd::ToggleMinimap => {
                self.settings.show_minimap = !self.settings.show_minimap;
                self.persist();
            }
            Cmd::ToggleCurrentLine => {
                self.settings.highlight_current_line = !self.settings.highlight_current_line;
                self.persist();
            }
            Cmd::ZoomIn => {
                self.settings.font_size = (self.settings.font_size + 1.0).clamp(8.0, 42.0);
                self.persist();
            }
            Cmd::ZoomOut => {
                self.settings.font_size = (self.settings.font_size - 1.0).clamp(8.0, 42.0);
                self.persist();
            }
            Cmd::ZoomReset => {
                self.settings.font_size = 14.5;
                self.persist();
            }
            Cmd::SetTheme(name) => {
                self.palette = Palette::by_name(&name);
                self.settings.theme = self.palette.name.to_string();
                self.persist();
            }
            Cmd::CycleTheme => {
                let all = Palette::ALL;
                let idx = all
                    .iter()
                    .position(|p| p.name == self.palette.name)
                    .unwrap_or(0);
                let next = all[(idx + 1) % all.len()].name.to_string();
                self.execute(Cmd::SetTheme(next), ctx);
            }
            Cmd::SetRenderer(kind) => {
                if kind == self.renderer {
                    self.settings.renderer = kind;
                    self.toast(
                        format!("Already using {} rendering", kind.label()),
                        ToastKind::Info,
                    );
                } else {
                    self.settings.renderer = kind;
                    self.persist();
                    self.toast(
                        format!("{} selected — restart to apply", kind.label()),
                        ToastKind::Info,
                    );
                }
            }
            Cmd::RestartApp => {
                self.restart_process();
            }
            Cmd::SetEol(eol) => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.eol != eol {
                        tab.doc.set_eol(eol);
                        self.toast(format!("Line endings: {}", eol.label()), ToastKind::Info);
                    }
                }
            }
            Cmd::SetLanguage(lang) => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.language = lang.clone();
                    tab.language_override = Some(lang.clone());
                    tab.view.invalidate();
                    self.find.cache_key = None;
                }
                self.toast(format!("Language: {lang}"), ToastKind::Info);
            }
            Cmd::CommandPalette => {
                self.palette_ui = Some(PaletteState {
                    query: String::new(),
                    selected: 0,
                    focus: true,
                });
            }
            Cmd::OpenSettings => {
                self.modal = Modal::Settings;
            }
            Cmd::OpenShortcuts => {
                self.modal = Modal::Shortcuts;
            }
            Cmd::OpenAbout => {
                self.modal = Modal::About;
            }
            Cmd::CloseOverlay => {
                self.focus_stop(ctx);
            }
            Cmd::ClearRecent => {
                self.settings.recent_files.clear();
                self.persist();
            }
            Cmd::SortLines {
                ascending,
                ignore_case,
                unique,
            } => {
                let mut changed = false;
                let mut lines = 0usize;
                if let Some(tab) = self.active_tab_mut() {
                    let (l0, l1) = if tab.doc.has_selection() {
                        tab.doc.selected_line_range()
                    } else {
                        (0, tab.doc.len_lines().saturating_sub(1))
                    };
                    lines = l1.saturating_sub(l0) + 1;
                    changed = tab.doc.sort_lines(ascending, ignore_case, unique);
                    if changed {
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
                if changed {
                    self.toast(
                        format!(
                            "Sorted {lines} lines ({}{}{})",
                            if ascending { "ascending" } else { "descending" },
                            if ignore_case { ", ignore case" } else { "" },
                            if unique { ", unique" } else { "" }
                        ),
                        ToastKind::Info,
                    );
                } else {
                    self.toast("Lines are already sorted", ToastKind::Info);
                }
            }
            Cmd::ChangeCase(mode) => {
                let mut changed = false;
                if let Some(tab) = self.active_tab_mut() {
                    changed = tab.doc.change_case(mode);
                    if changed {
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
                if !changed {
                    self.toast("Nothing to convert at the caret", ToastKind::Info);
                }
            }
            Cmd::ConvertTabsToSpaces | Cmd::ConvertSpacesToTabs => {
                let to_spaces = matches!(cmd, Cmd::ConvertTabsToSpaces);
                let width = self.settings.tab_width;
                let mut changed = 0usize;
                if let Some(tab) = self.active_tab_mut() {
                    changed = tab.doc.convert_tabs(to_spaces, width);
                    if changed > 0 {
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                    }
                }
                self.toast(
                    if changed == 0 {
                        if to_spaces {
                            "No tabs found to convert".to_string()
                        } else {
                            "No leading spaces to convert".to_string()
                        }
                    } else if to_spaces {
                        format!(
                            "Converted {changed} tab{} to spaces",
                            if changed == 1 { "" } else { "s" }
                        )
                    } else {
                        "Converted leading spaces to tabs".to_string()
                    },
                    if changed == 0 {
                        ToastKind::Info
                    } else {
                        ToastKind::Success
                    },
                );
            }
            Cmd::SetEncoding(enc) => {
                let mut changed = false;
                if let Some(tab) = self.active_tab_mut() {
                    changed = tab.doc.set_encoding(enc);
                }
                self.toast(
                    if changed {
                        format!("Encoding set to {} — save to apply", enc.label())
                    } else {
                        format!("Encoding is already {}", enc.label())
                    },
                    ToastKind::Info,
                );
            }
            Cmd::ToggleBookmark => {
                let mut added = false;
                let mut line = 0usize;
                let mut has_tab = false;
                if let Some(tab) = self.active_tab_mut() {
                    has_tab = true;
                    line = tab.doc.line_col(tab.doc.cursor).0;
                    added = tab.toggle_bookmark_line(line);
                }
                if has_tab {
                    self.toast(
                        format!(
                            "{} bookmark on line {}",
                            if added { "Added" } else { "Removed" },
                            line + 1
                        ),
                        ToastKind::Info,
                    );
                }
            }
            Cmd::NextBookmark | Cmd::PrevBookmark => {
                let forward = matches!(cmd, Cmd::NextBookmark);
                let mut jumped = false;
                let mut target_line = 0usize;
                let mut empty = false;
                if let Some(tab) = self.active_tab_mut() {
                    let bookmarks = tab.bookmarks.clone();
                    if bookmarks.is_empty() {
                        empty = true;
                    } else {
                        let line = tab.doc.line_col(tab.doc.cursor).0;
                        let target = if forward {
                            bookmarks
                                .iter()
                                .copied()
                                .find(|&b| b > line)
                                .unwrap_or(bookmarks[0])
                        } else {
                            bookmarks
                                .iter()
                                .rev()
                                .copied()
                                .find(|&b| b < line)
                                .unwrap_or(*bookmarks.last().unwrap())
                        };
                        let target = target.min(tab.doc.len_lines().saturating_sub(1));
                        let pos = tab.doc.line_start(target);
                        tab.doc.move_cursor_to(pos, false);
                        tab.doc.break_coalescing();
                        tab.view.reveal_cursor();
                        target_line = target;
                        jumped = true;
                    }
                }
                if empty {
                    self.toast("No bookmarks — press Ctrl+F2 to add one", ToastKind::Info);
                } else if jumped {
                    self.toast(
                        format!("Bookmark: line {}", target_line + 1),
                        ToastKind::Info,
                    );
                }
            }
            Cmd::ClearBookmarks => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.bookmarks.clear();
                }
                self.toast("Cleared all bookmarks", ToastKind::Info);
            }
            Cmd::ToggleHex => self.toggle_hex_mode(),
            Cmd::FindInFiles => self.open_find_files(),
            Cmd::CloseFindFiles => {
                self.find_files.open = false;
                self.focus_stop(ctx);
            }
            Cmd::RunFindFiles => self.start_find_files(ctx),
            Cmd::OpenFindFileMatch(i) => self.open_find_file_match(i),
        }
    }

    // ------------------------------------------------------------------
    // Bookmarks / hex mode / find in files
    // ------------------------------------------------------------------

    /// Enter or leave hex edit mode on the active tab. Leaving hex mode with modified
    /// bytes applies them to the text document (still unsaved) so Ctrl+S writes them.
    pub fn toggle_hex_mode(&mut self) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        let msg: (String, ToastKind) = if let Some(hex) = tab.hex.take() {
            if hex.dirty {
                tab.doc.replace_from_bytes(&hex.bytes);
                tab.doc.break_coalescing();
                tab.view.invalidate();
                tab.view.reveal_cursor();
                (
                    "Hex changes applied to the document — save to write them".into(),
                    ToastKind::Info,
                )
            } else {
                ("Back to text view".into(), ToastKind::Info)
            }
        } else {
            match HexState::from_document(&tab.doc) {
                Ok(h) => {
                    let n = h.len();
                    tab.hex = Some(h);
                    (format!("Hex mode · {n} bytes"), ToastKind::Info)
                }
                Err(e) => (e, ToastKind::Error),
            }
        };
        self.find.cache_key = None;
        self.toast(msg.0, msg.1);
    }

    /// Save the raw hex buffer of tab `idx`, optionally asking for a path, then
    /// re-synchronise the text document with the written bytes.
    fn save_hex_tab(&mut self, idx: usize, save_as: bool) -> bool {
        if idx >= self.tabs.len() || self.tabs[idx].hex.is_none() {
            return false;
        }
        let needs_dialog = save_as || self.tabs[idx].doc.path.is_none();
        let mut target: Option<PathBuf> = None;
        if needs_dialog {
            let name = self.tabs[idx].doc.display_name.clone();
            let mut dialog = rfd::FileDialog::new()
                .set_title("Save As")
                .set_file_name(&name)
                .add_filter("All files", &["*"]);
            if let Some(dir) = self.tabs[idx].doc.path.as_ref().and_then(|p| p.parent()) {
                dialog = dialog.set_directory(dir);
            }
            match dialog.save_file() {
                Some(p) => target = Some(p),
                None => return false,
            }
        }
        let Some(path) = target.or_else(|| self.tabs[idx].doc.path.clone()) else {
            self.toast("No file path specified", ToastKind::Error);
            return false;
        };
        let outcome: Result<(String, PathBuf), (String, ToastKind)> = {
            let tab = &mut self.tabs[idx];
            let Some(hex) = tab.hex.as_mut() else {
                return false;
            };
            match std::fs::write(&path, &hex.bytes) {
                Ok(()) => {
                    hex.dirty = false;
                    let bytes = hex.bytes.clone();
                    match tab.doc.sync_from_saved_bytes(&bytes, &path) {
                        Ok(()) => {
                            tab.view.invalidate();
                            tab.view.reveal_cursor();
                            Ok((tab.doc.display_name.clone(), path.clone()))
                        }
                        Err(e) => Err((e, ToastKind::Error)),
                    }
                }
                Err(e) => Err((
                    format!("Cannot write {}: {e}", path.display()),
                    ToastKind::Error,
                )),
            }
        };
        match outcome {
            Ok((name, path)) => {
                self.settings.add_recent(&path);
                self.persist();
                self.toast(format!("Saved {name} (hex)"), ToastKind::Success);
                true
            }
            Err((e, kind)) => {
                self.toast(e, kind);
                false
            }
        }
    }

    /// Open the Find in Files dialog, pre-filling folder and query when possible.
    pub fn open_find_files(&mut self) {
        let folder_default = self
            .sidebar_root
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .or_else(|| {
                self.active_tab()
                    .and_then(|t| t.doc.path.as_ref())
                    .and_then(|p| p.parent())
                    .map(|p| p.to_string_lossy().to_string())
            })
            .unwrap_or_else(|| ".".to_string());
        let q = self.find.query.clone();
        let st = &mut self.find_files;
        st.open = true;
        st.focus_query = true;
        if st.folder.trim().is_empty() {
            st.folder = folder_default;
        }
        if st.query.trim().is_empty() && !q.is_empty() {
            st.query = q;
        }
    }

    /// Start scanning the configured folder in a background thread.
    pub fn start_find_files(&mut self, ctx: &egui::Context) {
        let st = &mut self.find_files;
        let query = st.query.trim().to_string();
        if query.is_empty() {
            st.status = Some("Enter a search term".into());
            st.focus_query = true;
            return;
        }
        let folder = PathBuf::from(if st.folder.trim().is_empty() {
            ".".to_string()
        } else {
            st.folder.trim().to_string()
        });
        let opts = SearchOptions {
            regex: st.regex,
            case_sensitive: st.case_sensitive,
            whole_word: st.whole_word,
        };
        let mut req = FindFilesRequest::new(folder, query, opts);
        req.include = st.include.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        st.rx = Some(rx);
        st.scanning = true;
        st.results.clear();
        st.files_scanned = 0;
        st.truncated = false;
        st.status = Some("Searching…".into());
        std::thread::spawn(move || {
            let _ = tx.send(findfiles::search_folder(&req));
        });
        ctx.request_repaint();
    }

    /// Poll the background Find in Files scan (called once per frame).
    pub fn poll_find_files(&mut self, ctx: &egui::Context) {
        let st = &mut self.find_files;
        let Some(rx) = &st.rx else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(res)) => {
                st.scanning = false;
                st.rx = None;
                st.files_scanned = res.files_scanned;
                st.truncated = res.truncated;
                st.status = Some(if res.matches.is_empty() {
                    format!("No matches in {} files scanned", res.files_scanned)
                } else {
                    format!(
                        "{} match{} in {} files{}",
                        res.matches.len(),
                        if res.matches.len() == 1 { "" } else { "es" },
                        res.files_scanned,
                        if res.truncated {
                            " (limit reached)"
                        } else {
                            ""
                        }
                    )
                });
                st.results = res.matches;
            }
            Ok(Err(e)) => {
                st.scanning = false;
                st.rx = None;
                st.status = Some(e);
                st.results.clear();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                st.scanning = false;
                st.rx = None;
            }
        }
    }

    /// Open the file of a Find in Files result and select the matched text.
    pub fn open_find_file_match(&mut self, idx: usize) {
        let Some(m) = self.find_files.results.get(idx).cloned() else {
            return;
        };
        if !self.open_path(&m.path) {
            self.toast(
                format!("Cannot open {}", m.path.display()),
                ToastKind::Error,
            );
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            if tab.in_hex_mode() {
                let _ = tab.hex.take();
            }
            let start = m.char_start.min(tab.doc.len_chars());
            let end = (start + m.match_len).min(tab.doc.len_chars());
            tab.doc.cursor = end;
            tab.doc.anchor = Some(start);
            tab.doc.goal_col = None;
            tab.doc.break_coalescing();
            tab.view.reveal_cursor();
        }
        self.find.cache_key = None;
    }

    fn open_folder(&mut self, dir: PathBuf) {
        self.sidebar_cache.clear();
        self.sidebar_expanded.clear();
        self.sidebar_filter.clear();
        self.sidebar_root = Some(dir);
        self.settings.sidebar_visible = true;
        self.persist();
    }

    /// Spawn a fresh instance of the editor (used to apply a renderer switch).
    fn restart_process(&mut self) {
        self.persist();
        let Ok(exe) = std::env::current_exe() else {
            self.toast("Cannot locate the executable to restart", ToastKind::Error);
            return;
        };
        let mut args: Vec<String> = Vec::new();
        let raw: Vec<String> = std::env::args().skip(1).collect();
        let mut i = 0;
        while i < raw.len() {
            match raw[i].as_str() {
                "--renderer" => {
                    i += 2;
                    continue;
                }
                "--screenshot" | "--frames" | "--width" | "--height" | "--theme"
                | "--font-size" => {
                    i += 2;
                    continue;
                }
                "--smoke-test" | "--headless" => {
                    i += 1;
                    continue;
                }
                other if other.starts_with("--renderer=") => {
                    i += 1;
                    continue;
                }
                _ => {
                    args.push(raw[i].clone());
                    i += 1;
                }
            }
        }
        args.push("--renderer".into());
        args.push(self.settings.renderer.as_str().to_string());
        match std::process::Command::new(exe).args(&args).spawn() {
            Ok(_) => {
                self.exit_requested = true;
            }
            Err(e) => {
                self.toast(format!("Restart failed: {e}"), ToastKind::Error);
            }
        }
    }

    /// Load a directory listing into the sidebar cache and return a copy.
    pub fn sidebar_entries(&mut self, dir: &Path) -> Vec<FsEntry> {
        let entries = self
            .sidebar_cache
            .entry(dir.to_path_buf())
            .or_insert_with(|| read_dir_sorted(dir));
        entries.clone()
    }

    pub fn sidebar_is_expanded(&self, dir: &Path) -> bool {
        self.sidebar_expanded.contains(dir)
    }

    pub fn sidebar_toggle_expanded(&mut self, dir: &Path) {
        if !self.sidebar_expanded.remove(dir) {
            self.sidebar_expanded.insert(dir.to_path_buf());
        }
    }
}

fn read_dir_sorted(dir: &Path) -> Vec<FsEntry> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<FsEntry> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                return None;
            }
            let path = e.path();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            Some(FsEntry { name, path, is_dir })
        })
        .collect();
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries
}
