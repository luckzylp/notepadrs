//! Engine state, commands and their implementations.
//!
//! This module is pure logic: it never touches egui widgets or the window. It is owned
//! by a worker thread (see `crate::engine`) and mutated through [`Action`]s sent by the
//! UI thread; the UI only reads the state behind the mutex while painting.

use crate::core::document::{CaseMode, Document, EditKind, Encoding, Eol};
use crate::core::findfiles::{self, FileMatch, FindFilesRequest};
use crate::core::fold::FoldInfo;
use crate::core::fonts::FontReport;
use crate::core::ops::EditorOp;
use crate::core::print::{self, PrintDoc, PrintOptions};
use crate::core::search::{MATCH_LIMIT, Match, SearchEngine, SearchOptions, next_match};
use crate::core::settings::{RendererKind, Settings};
use crate::core::syntax::SyntaxManager;
use crate::core::theme::Palette;
use crate::editor::hex::HexState;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

pub const APP_NAME: &str = "NotepadRS";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// One open document tab.
pub struct Tab {
    pub doc: Document,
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
    /// Indentation-based code fold ranges and collapsed headers.
    pub folds: FoldInfo,
    /// Bumped by the engine whenever the caret should be scrolled into view.
    pub reveal_seq: u64,
    /// Bumped whenever cached view layout (wrap/fold/highlight) must be recomputed.
    pub invalidate_seq: u64,
}

impl Tab {
    /// True when the text document or the hex buffer has unsaved changes.
    pub fn is_dirty(&self) -> bool {
        self.doc.dirty || self.hex.as_ref().is_some_and(|h| h.dirty)
    }

    pub fn in_hex_mode(&self) -> bool {
        self.hex.is_some()
    }

    /// Ask the UI to scroll the caret into view on its next frame.
    pub fn reveal(&mut self) {
        self.reveal_seq = self.reveal_seq.wrapping_add(1);
    }

    /// Ask the UI to drop cached text layout / highlight state.
    pub fn invalidate(&mut self) {
        self.invalidate_seq = self.invalidate_seq.wrapping_add(1);
    }

    /// Recompute code-fold ranges after an edit (skipped for very large documents).
    pub fn refresh_folds(&mut self, tab_width: usize) {
        if !self.in_hex_mode() && self.folds.is_stale(&self.doc) {
            self.folds.refresh(&self.doc, tab_width);
        }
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
    AddCaretAbove,
    AddCaretBelow,
    Find,
    Replace,
    FindNext,
    FindPrev,
    /// Select the match with this index from the last search (results window click).
    SelectFindMatch(usize),
    /// Open the independent window listing every matching line.
    ShowFindResults,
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
    RemoveEmptyLines {
        blank_chars: bool,
    },
    RemoveDuplicateLines,
    JoinLines,
    TrimTrailing,
    ToggleSidebar,
    ToggleWordWrap,
    ToggleWhitespace,
    ToggleMinimap,
    ToggleCurrentLine,
    ToggleMarkdownPreview,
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
    // Text transformation tools
    SortLines {
        ascending: bool,
        ignore_case: bool,
        unique: bool,
    },
    ChangeCase(CaseMode),
    /// Wrap the selection in a format-marker pair (Notepad++ "Style Token").
    StyleSelection {
        open: String,
        close: String,
    },
    /// Strip a format-marker pair from the selection.
    ClearSelectionStyle {
        open: String,
        close: String,
    },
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
    // Encoding re-decode, folding and printing
    ReloadEncoding(Encoding),
    ToggleFold,
    FoldAll,
    UnfoldAll,
    PrintPreview,
    ClosePrintPreview,
    PrintNow,
    ToggleSidebarDir(PathBuf),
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

/// Results / status of the last Find in Files scan (dialog inputs live in the UI).
#[derive(Default)]
pub struct FindFilesStore {
    pub results: Vec<FileMatch>,
    pub scanning: bool,
    pub status: Option<String>,
    pub files_scanned: usize,
    pub truncated: bool,
}

/// A native file dialog requested by the engine and shown by the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogRequest {
    pub id: u64,
    pub kind: DialogKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogKind {
    OpenFiles,
    OpenFolder,
    SaveAs {
        tab: usize,
        hex: bool,
        then: SaveThen,
    },
}

/// What to do after a pending "Save As" dialog completes successfully.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveThen {
    Nothing,
    CloseTab(usize),
    CloseAll,
    Quit,
}

/// Result of a native dialog shown on the UI thread, sent back to the engine.
#[derive(Clone, Debug, Default)]
pub struct DialogResult {
    pub id: u64,
    pub paths: Vec<PathBuf>,
    pub folder: Option<PathBuf>,
    pub cancelled: bool,
}

/// Every message the UI thread can send to the engine thread.
#[derive(Debug)]
pub enum Action {
    /// Run an application command.
    Cmd(Cmd),
    /// Apply editor operations produced by the canvas (batched per frame).
    Ops(Vec<EditorOp>),
    /// Update the find bar query / replacement / options (mirrored by the UI drafts).
    SetFind {
        query: String,
        replacement: String,
        opts: SearchOptions,
    },
    ClearFindFocus,
    /// Jump to an absolute line number (1-based).
    GotoLine(usize),
    ConfirmSaveAndClose,
    ConfirmDiscardAndClose,
    CancelClose,
    /// A close request coming from the OS window.
    HandleCloseRequest,
    /// Open dropped paths (files open in tabs, folders in the sidebar).
    DropPaths(Vec<PathBuf>),
    /// Expand/collapse a sidebar directory (the engine loads its children).
    ToggleSidebarDir(PathBuf),
    /// Collapse/expand without loading.
    SetSidebarDirExpanded {
        path: PathBuf,
        expanded: bool,
    },
    /// Replace all settings (from the Settings dialog) and persist.
    ApplySettings(Box<Settings>),
    /// Background font-family enumeration finished.
    FontFamiliesLoaded(Vec<String>, Vec<String>),
    /// Enumerate installed font families in the background (opened on demand).
    RefreshFontFamilies,
    /// Run Find in Files with the dialog's current inputs.
    FindFilesRun {
        query: String,
        folder: String,
        include: String,
        regex: bool,
        case_sensitive: bool,
        whole_word: bool,
    },
    /// Background Find in Files scan finished.
    FindFilesDone(Result<crate::core::findfiles::FindFilesResult, String>),
    /// Run a folder-wide replace with the dialog's current inputs.
    ReplaceFilesRun {
        query: String,
        replacement: String,
        folder: String,
        include: String,
        regex: bool,
        case_sensitive: bool,
        whole_word: bool,
    },
    /// Background Replace in Files run finished.
    ReplaceFilesDone(Result<crate::core::findfiles::ReplaceFilesResult, String>),
    /// Result of a native dialog shown by the UI thread.
    DialogResult(DialogResult),
    /// Block until the engine has processed all previous actions (tests / shutdown).
    Sync(Sender<()>),
    /// Ask the engine worker to stop (sent by `Engine::drop`).
    Shutdown,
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
    pub close_confirm: Option<CloseTarget>,

    pub sidebar_root: Option<PathBuf>,
    pub sidebar_cache: HashMap<PathBuf, Vec<FsEntry>>,
    pub sidebar_expanded: HashSet<PathBuf>,

    pub toasts: Vec<Toast>,
    /// Updated for each action batch from egui time (seconds since start).
    pub now: f64,
    pub exit_requested: bool,
    /// True when the window surface is transparent and the UI draws rounded corners
    /// with real alpha (GPU backend on Wayland/X11/macOS).
    pub transparent_chrome: bool,
    /// Find in Files results / scan status.
    pub find_files: FindFilesStore,
    /// Native dialog the engine is waiting on (shown by the UI thread).
    pub dialog_request: Option<DialogRequest>,
    next_dialog_id: u64,
    /// Paginated print preview for the active tab.
    pub print_preview: Option<PrintDoc>,
    /// Anchor position for a mouse drag selection.
    pub drag_anchor: Option<usize>,
    /// Channel back to the engine's own queue (used for background job results).
    action_tx: Option<Sender<Action>>,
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
            close_confirm: None,
            sidebar_root: None,
            sidebar_cache: HashMap::new(),
            sidebar_expanded: HashSet::new(),
            toasts: Vec::new(),
            now: 0.0,
            exit_requested: false,
            transparent_chrome: false,
            find_files: FindFilesStore::default(),
            dialog_request: None,
            next_dialog_id: 1,
            print_preview: None,
            drag_anchor: None,
            action_tx: None,
        }
    }

    /// Let the engine spawn background jobs that report back through its own queue.
    pub fn set_action_sender(&mut self, tx: Sender<Action>) {
        self.action_tx = Some(tx);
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
            folds: FoldInfo::default(),
            reveal_seq: 0,
            invalidate_seq: 0,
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
            folds: FoldInfo::default(),
            reveal_seq: 0,
            invalidate_seq: 0,
            id,
            language: lang,
            language_override: language.map(|s| s.to_string()),
            bookmarks: Vec::new(),
            hex: None,
        });
        self.active = self.tabs.len() - 1;
        let width = self.settings.tab_width;
        if let Some(t) = self.tabs.last_mut() {
            t.refresh_folds(width);
        }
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
                    folds: FoldInfo::default(),
                    reveal_seq: 0,
                    invalidate_seq: 0,
                    id,
                    language,
                    language_override: None,
                    bookmarks: Vec::new(),
                    hex: None,
                });
                self.active = self.tabs.len() - 1;
                let width = self.settings.tab_width;
                if let Some(t) = self.tabs.last_mut() {
                    t.refresh_folds(width);
                }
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
                                folds: FoldInfo::default(),
                                reveal_seq: 0,
                                invalidate_seq: 0,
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

    /// Save the tab at `idx`. Without a file path (or with `save_as`) this requests a
    /// native "Save As" dialog from the UI thread and returns false immediately; the
    /// save completes when the dialog result comes back as an action.
    pub fn save_tab(&mut self, idx: usize, save_as: bool) -> bool {
        if idx >= self.tabs.len() {
            return false;
        }
        if self.tabs[idx].in_hex_mode() {
            return self.save_hex_tab(idx, save_as);
        }
        if save_as || self.tabs[idx].doc.path.is_none() {
            self.request_save_as(idx, SaveThen::Nothing);
            return false;
        }
        self.save_tab_to(idx, None)
    }

    fn request_save_as(&mut self, tab: usize, then: SaveThen) {
        let hex = self.tabs.get(tab).map(|t| t.in_hex_mode()).unwrap_or(false);
        let id = self.next_dialog_id;
        self.next_dialog_id += 1;
        self.dialog_request = Some(DialogRequest {
            id,
            kind: DialogKind::SaveAs { tab, hex, then },
        });
    }

    /// Save tab `idx` to its own path or `target` (no dialogs).
    fn save_tab_to(&mut self, idx: usize, target: Option<PathBuf>) -> bool {
        if idx >= self.tabs.len() {
            return false;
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
                        tab.invalidate();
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

    fn save_all_dirty(&mut self) -> bool {
        for i in 0..self.tabs.len() {
            if !self.tabs[i].is_dirty() {
                continue;
            }
            if self.tabs[i].doc.path.is_none() && !self.tabs[i].in_hex_mode() {
                self.request_save_as(i, SaveThen::Nothing);
                return false;
            }
            if !self.save_tab(i, false) {
                return false;
            }
        }
        true
    }

    /// Save every dirty tab (requesting dialogs as needed), then perform `then`.
    fn save_all_then(&mut self, then: SaveThen) {
        for i in 0..self.tabs.len() {
            if !self.tabs[i].is_dirty() {
                continue;
            }
            if self.tabs[i].doc.path.is_none() {
                self.request_save_as(i, then);
                return;
            }
            if !self.save_tab(i, false) {
                return;
            }
        }
        self.finish_save_then(then);
    }

    fn finish_save_then(&mut self, then: SaveThen) {
        match then {
            SaveThen::Nothing => {}
            SaveThen::CloseTab(idx) => {
                self.close_confirm = None;
                self.close_tab_force(idx);
            }
            SaveThen::CloseAll => {
                self.close_confirm = None;
                while !self.tabs.is_empty() {
                    self.close_tab_force(self.tabs.len() - 1);
                }
            }
            SaveThen::Quit => {
                self.close_confirm = None;
                self.exit_requested = true;
            }
        }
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
                if self.tabs[idx].doc.path.is_none() {
                    self.request_save_as(idx, SaveThen::CloseTab(idx));
                    return;
                }
                if self.save_tab(idx, false) {
                    self.close_confirm = None;
                    self.close_tab_force(idx);
                }
            }
            CloseTarget::All => self.save_all_then(SaveThen::CloseAll),
            CloseTarget::Quit => self.save_all_then(SaveThen::Quit),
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

    /// Called when the OS asks to close the window. Returns true to exit immediately.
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

    /// Open dropped paths: files in tabs, folders in the sidebar.
    pub fn drop_paths(&mut self, paths: Vec<PathBuf>) {
        let (mut files, mut folders) = (0usize, 0usize);
        for path in paths {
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
    }

    pub fn close_find(&mut self, _ctx: &egui::Context) {
        self.find.open = false;
        self.find.replace_open = false;
        self.find.focus = None;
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
            tab.reveal();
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
        let current = self
            .find
            .current
            .and_then(|i| self.find.matches.get(i).cloned());
        let sel_pair = sel.unwrap_or((cursor, cursor));
        let at_current = current
            .as_ref()
            .is_some_and(|m| m.start == sel_pair.0 && m.end == sel_pair.1);
        let zero_current = at_current && current.as_ref().is_some_and(|m| m.start == m.end);
        let (idx, wrapped) = if zero_current {
            // A zero-length match leaves no selection behind, so advance by index.
            let len = self.find.matches.len();
            let cur = self.find.current.unwrap_or(0).min(len - 1);
            let idx = if forward {
                (cur + 1) % len
            } else {
                (cur + len - 1) % len
            };
            let wrapped = if forward { idx <= cur } else { idx >= cur };
            (idx, wrapped)
        } else {
            let from = if at_current {
                current
                    .as_ref()
                    .map(|m| if forward { m.end } else { m.start })
                    .unwrap_or(cursor)
            } else if let Some((s, e)) = sel {
                if forward { s } else { e }
            } else {
                cursor
            };
            let Some(idx) = next_match(&self.find.matches, from, forward, true) else {
                return;
            };
            let m = &self.find.matches[idx];
            let wrapped = if forward {
                m.start < from
            } else {
                m.end > from
            };
            (idx, wrapped)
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
            let (s, e) = tab
                .doc
                .selection()
                .unwrap_or((tab.doc.cursor, tab.doc.cursor));
            match self.find.current {
                Some(i) => self
                    .find
                    .matches
                    .get(i)
                    .map(|m| m.start == s && m.end == e)
                    .unwrap_or(false),
                None => false,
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
            tab.reveal();
        }
        self.find.cache_key = None;
        self.refresh_find();
        let from = m.start + inserted_chars;
        let next_idx = if m.start == m.end && inserted_chars == 0 {
            // Replacing an empty match with nothing leaves it in place: move on.
            self.find.matches.iter().position(|x| x.start > m.start).or(
                if self.find.matches.is_empty() {
                    None
                } else {
                    Some(0)
                },
            )
        } else {
            next_match(&self.find.matches, from, true, true)
        };
        if let Some(j) = next_idx {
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
            tab.reveal();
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
            push("Edit", "Add Caret Above", "Ctrl+Alt+↑", Cmd::AddCaretAbove);
            push("Edit", "Add Caret Below", "Ctrl+Alt+↓", Cmd::AddCaretBelow);
            push("Edit", "Duplicate Line", "Ctrl+D", Cmd::DuplicateLine);
            push("Edit", "Delete Line", "Ctrl+Shift+K", Cmd::DeleteLine);
            push("Edit", "Move Line Up", "Alt+↑", Cmd::MoveLineUp);
            push("Edit", "Move Line Down", "Alt+↓", Cmd::MoveLineDown);
            push("Edit", "Toggle Comment", "Ctrl+/", Cmd::ToggleComment);
            push(
                "Edit",
                "Remove Empty Lines",
                "",
                Cmd::RemoveEmptyLines { blank_chars: false },
            );
            push(
                "Edit",
                "Remove Empty Lines (Including Blank Characters)",
                "",
                Cmd::RemoveEmptyLines { blank_chars: true },
            );
            push(
                "Edit",
                "Remove Duplicate Lines",
                "",
                Cmd::RemoveDuplicateLines,
            );
            push("Edit", "Join Lines", "Ctrl+J", Cmd::JoinLines);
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
            push("Search", "Toggle Bookmark", "Ctrl+F2", Cmd::ToggleBookmark);
            push("Search", "Next Bookmark", "F2", Cmd::NextBookmark);
            push("Search", "Previous Bookmark", "Shift+F2", Cmd::PrevBookmark);
            push("Search", "Clear Bookmarks", "", Cmd::ClearBookmarks);
            push("View", "Toggle Hex Mode", "Ctrl+Shift+H", Cmd::ToggleHex);
        }
        push("File", "Print Preview…", "", Cmd::PrintPreview);
        push("File", "Print…", "Ctrl+P", Cmd::PrintNow);
        for e in Encoding::all() {
            push(
                "Encoding",
                &format!("Convert to {}", e.label()),
                if self.active_tab().map(|t| t.doc.encoding) == Some(e) {
                    "Active"
                } else {
                    ""
                },
                Cmd::SetEncoding(e),
            );
            push(
                "Encoding",
                &format!("Reopen with {}", e.label()),
                "",
                Cmd::ReloadEncoding(e),
            );
        }
        for e in Eol::all() {
            push(
                "Edit",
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
            "Search",
            "Show All Matches",
            "Ctrl+Shift+L",
            Cmd::ShowFindResults,
        );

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
        push(
            "View",
            "Toggle Markdown Preview",
            "Ctrl+Shift+V",
            Cmd::ToggleMarkdownPreview,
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
            "Tools",
            "Settings: Renderer Automatic",
            "",
            Cmd::SetRenderer(RendererKind::Auto),
        );
        push(
            "Tools",
            "Settings: Renderer GPU (wgpu)",
            "",
            Cmd::SetRenderer(RendererKind::Gpu),
        );
        push(
            "Tools",
            "Settings: Renderer CPU (software)",
            "",
            Cmd::SetRenderer(RendererKind::Cpu),
        );
        push(
            "Tools",
            "Command Palette…",
            "Ctrl+Shift+P",
            Cmd::CommandPalette,
        );
        push("Tools", "Settings…", "Ctrl+,", Cmd::OpenSettings);
        push("Help", "Keyboard Shortcuts", "F1", Cmd::OpenShortcuts);
        push("Help", "About NotepadRS", "", Cmd::OpenAbout);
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
                    | Cmd::RemoveEmptyLines { .. }
                    | Cmd::RemoveDuplicateLines
                    | Cmd::JoinLines
                    | Cmd::AddCaretAbove
                    | Cmd::AddCaretBelow
                    | Cmd::TrimTrailing
                    | Cmd::SortLines { .. }
                    | Cmd::ChangeCase(_)
                    | Cmd::StyleSelection { .. }
                    | Cmd::ClearSelectionStyle { .. }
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
                        tab.invalidate();
                        tab.reveal();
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
                        tab.reveal();
                    }
                }
            }
            Cmd::Redo => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.redo() {
                        tab.doc.break_coalescing();
                        tab.reveal();
                    }
                }
            }
            Cmd::Cut => {
                if let Some(tab) = self.active_tab_mut() {
                    let text = tab.doc.clipboard_text();
                    if !text.is_empty() {
                        ctx.copy_text(text);
                        tab.doc.cut_smart();
                        tab.doc.break_coalescing();
                        tab.reveal();
                    }
                }
            }
            Cmd::Copy => {
                if let Some(tab) = self.active_tab() {
                    let text = tab.doc.clipboard_text();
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
                        tab.doc.insert_text_smart(&normalized, EditKind::Other);
                        tab.doc.break_coalescing();
                        tab.reveal();
                    }
                }
            }
            Cmd::SelectAll => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.doc.select_all();
                    tab.doc.break_coalescing();
                    tab.reveal();
                }
            }
            cmd @ (Cmd::AddCaretAbove | Cmd::AddCaretBelow) => {
                let down = matches!(cmd, Cmd::AddCaretBelow);
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.add_caret_vertical(down) {
                        tab.doc.break_coalescing();
                        tab.reveal();
                    }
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
            Cmd::SelectFindMatch(idx) => {
                if self.has_tab() {
                    self.refresh_find();
                    if idx < self.find.matches.len() {
                        self.select_match(idx);
                        self.find.open = true;
                    }
                }
            }
            Cmd::ReplaceOne => self.replace_one(),
            Cmd::ReplaceAll => self.replace_all(),
            Cmd::CloseFind => self.close_find(ctx),
            Cmd::GoToLine
            | Cmd::ToggleMarkdownPreview
            | Cmd::CommandPalette
            | Cmd::OpenSettings
            | Cmd::OpenShortcuts
            | Cmd::OpenAbout
            | Cmd::CloseOverlay
            | Cmd::FindInFiles
            | Cmd::CloseFindFiles
            | Cmd::RunFindFiles
            | Cmd::ShowFindResults => {
                // Dialog / overlay toggles are UI-local; the UI intercepts these.
            }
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
                                tab.reveal();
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
                        tab.reveal();
                    }
                }
            }
            Cmd::DeleteLine => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.delete_lines() {
                        tab.doc.break_coalescing();
                        tab.reveal();
                    }
                }
            }
            Cmd::MoveLineUp => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.move_lines(true) {
                        tab.doc.break_coalescing();
                        tab.reveal();
                    }
                }
            }
            Cmd::MoveLineDown => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.move_lines(false) {
                        tab.doc.break_coalescing();
                        tab.reveal();
                    }
                }
            }
            Cmd::RemoveEmptyLines { blank_chars } => {
                let mut removed = 0usize;
                if let Some(tab) = self.active_tab_mut() {
                    removed = tab.doc.remove_empty_lines(blank_chars);
                    if removed > 0 {
                        tab.doc.break_coalescing();
                        tab.reveal();
                    }
                }
                if removed == 0 {
                    self.toast("No empty lines found", ToastKind::Info);
                } else {
                    self.toast(
                        format!(
                            "Removed {removed} empty line{}",
                            if removed == 1 { "" } else { "s" }
                        ),
                        ToastKind::Success,
                    );
                }
            }
            Cmd::RemoveDuplicateLines => {
                let mut removed = 0usize;
                if let Some(tab) = self.active_tab_mut() {
                    removed = tab.doc.remove_duplicate_lines();
                    if removed > 0 {
                        tab.doc.break_coalescing();
                        tab.reveal();
                    }
                }
                if removed == 0 {
                    self.toast("No duplicate lines found", ToastKind::Info);
                } else {
                    self.toast(
                        format!(
                            "Removed {removed} duplicate line{}",
                            if removed == 1 { "" } else { "s" }
                        ),
                        ToastKind::Success,
                    );
                }
            }
            Cmd::JoinLines => {
                if let Some(tab) = self.active_tab_mut() {
                    if tab.doc.join_lines() {
                        tab.doc.break_coalescing();
                        tab.reveal();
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
                self.settings.renderer = kind;
                self.persist();
                let applied_now = match kind {
                    RendererKind::Auto => true,
                    RendererKind::Gpu => self.renderer == RendererKind::Gpu,
                    RendererKind::Cpu => self.renderer == RendererKind::Cpu,
                };
                if applied_now {
                    self.toast(
                        format!("Renderer preference: {}", kind.label()),
                        ToastKind::Info,
                    );
                } else {
                    self.toast(
                        format!(
                            "{} selected — restart to switch from {}",
                            kind.label(),
                            self.renderer.label()
                        ),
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
                    tab.invalidate();
                    self.find.cache_key = None;
                }
                self.toast(format!("Language: {lang}"), ToastKind::Info);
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
                        tab.reveal();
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
                        tab.reveal();
                    }
                }
                if !changed {
                    self.toast("Nothing to convert at the caret", ToastKind::Info);
                }
            }
            Cmd::StyleSelection { open, close } => {
                let tab_width = self.settings.tab_width;
                let mut applied = 0usize;
                if let Some(tab) = self.active_tab_mut() {
                    applied = tab.doc.style_selection(&open, &close);
                    if applied > 0 {
                        tab.doc.break_coalescing();
                        tab.refresh_folds(tab_width);
                        tab.reveal();
                    }
                }
                if applied == 0 {
                    self.toast("Select some text to mark", ToastKind::Info);
                }
            }
            Cmd::ClearSelectionStyle { open, close } => {
                let tab_width = self.settings.tab_width;
                let mut removed = 0usize;
                if let Some(tab) = self.active_tab_mut() {
                    removed = tab.doc.clear_selection_style(&open, &close);
                    if removed > 0 {
                        tab.doc.break_coalescing();
                        tab.refresh_folds(tab_width);
                        tab.reveal();
                    }
                }
                if removed == 0 {
                    self.toast("No format markers found in the selection", ToastKind::Info);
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
                        tab.reveal();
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
                        tab.reveal();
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
            Cmd::OpenFindFileMatch(i) => self.open_find_file_match(i),
            Cmd::ReloadEncoding(enc) => {
                let mut msg: Option<(String, ToastKind)> = None;
                let width = self.settings.tab_width;
                if let Some(tab) = self.active_tab_mut() {
                    match tab.doc.reload_with_encoding(enc) {
                        Ok(()) => {
                            tab.invalidate();
                            tab.reveal();
                            tab.folds = FoldInfo::default();
                            tab.refresh_folds(width);
                            msg = Some((
                                format!("Decoded as {}", tab.doc.encoding.label()),
                                ToastKind::Success,
                            ));
                        }
                        Err(e) => msg = Some((e, ToastKind::Error)),
                    }
                }
                if let Some((text, kind)) = msg {
                    self.toast(text, kind);
                }
            }
            Cmd::ToggleFold => {
                let width = self.settings.tab_width;
                let mut toggled = None;
                if let Some(tab) = self.active_tab_mut() {
                    if !tab.in_hex_mode() {
                        tab.refresh_folds(width);
                        let line = tab.doc.line_col(tab.doc.cursor).0;
                        if tab.folds.toggle(line) {
                            toggled = Some(tab.folds.is_collapsed(line));
                            tab.invalidate();
                            tab.reveal();
                        }
                    }
                }
                if toggled.is_none() {
                    self.toast("No foldable block at this line", ToastKind::Info);
                }
            }
            Cmd::FoldAll | Cmd::UnfoldAll => {
                let width = self.settings.tab_width;
                let fold = matches!(cmd, Cmd::FoldAll);
                if let Some(tab) = self.active_tab_mut() {
                    if !tab.in_hex_mode() {
                        tab.folds.refresh(&tab.doc, width);
                        if fold {
                            tab.folds.collapse_all();
                        } else {
                            tab.folds.expand_all();
                        }
                        tab.invalidate();
                        tab.reveal();
                    }
                }
            }
            Cmd::ToggleSidebarDir(path) => self.toggle_sidebar_dir(&path),
            Cmd::PrintPreview => {
                if let Some(tab) = self.active_tab() {
                    let options = PrintOptions {
                        title: tab.doc.display_name.clone(),
                        tab_width: self.settings.tab_width,
                        ..Default::default()
                    };
                    let doc = if tab.in_hex_mode() {
                        let mut d = Document::from_text(tab.doc.display_name.clone(), "");
                        d.rope = ropey::Rope::from_str("");
                        d
                    } else {
                        tab.doc.clone()
                    };
                    self.print_preview = Some(print::paginate(&doc, &options));
                }
            }
            Cmd::ClosePrintPreview => self.print_preview = None,
            Cmd::PrintNow => {
                let preview = if let Some(p) = &self.print_preview {
                    p.clone()
                } else if let Some(tab) = self.active_tab() {
                    let options = PrintOptions {
                        title: tab.doc.display_name.clone(),
                        tab_width: self.settings.tab_width,
                        ..Default::default()
                    };
                    print::paginate(&tab.doc, &options)
                } else {
                    return;
                };
                match print::spool(&preview) {
                    Ok(msg) => self.toast(msg, ToastKind::Success),
                    Err(e) => self.toast(e, ToastKind::Error),
                }
            }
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
                tab.invalidate();
                tab.reveal();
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

    fn save_hex_tab(&mut self, idx: usize, save_as: bool) -> bool {
        if idx >= self.tabs.len() || self.tabs[idx].hex.is_none() {
            return false;
        }
        if save_as || self.tabs[idx].doc.path.is_none() {
            self.request_save_as(idx, SaveThen::Nothing);
            return false;
        }
        self.save_hex_tab_to(idx, None)
    }

    /// Save the raw hex buffer of tab `idx` to its path or `target` (no dialogs), then
    /// re-synchronise the text document with the written bytes.
    fn save_hex_tab_to(&mut self, idx: usize, target: Option<PathBuf>) -> bool {
        if idx >= self.tabs.len() || self.tabs[idx].hex.is_none() {
            return false;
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
                            tab.invalidate();
                            tab.reveal();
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

    /// Run a Find in Files scan in a background thread; completion arrives as
    /// [`Action::FindFilesDone`] followed by a repaint request.
    #[allow(clippy::too_many_arguments)]
    pub fn run_find_files(
        &mut self,
        query: String,
        folder: String,
        include: String,
        regex: bool,
        case_sensitive: bool,
        whole_word: bool,
        ctx: &egui::Context,
    ) {
        let query = query.trim().to_string();
        if query.is_empty() {
            self.find_files.status = Some("Enter a search term".into());
            return;
        }
        let folder = PathBuf::from(if folder.trim().is_empty() {
            ".".to_string()
        } else {
            folder.trim().to_string()
        });
        let opts = SearchOptions {
            regex,
            case_sensitive,
            whole_word,
        };
        let mut req = FindFilesRequest::new(folder, query, opts);
        req.include = include;
        self.find_files.scanning = true;
        self.find_files.results.clear();
        self.find_files.files_scanned = 0;
        self.find_files.truncated = false;
        self.find_files.status = Some("Searching…".into());
        let tx = self.action_tx.clone();
        let repaint_ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = findfiles::search_folder(&req);
            if let Some(tx) = tx {
                let _ = tx.send(Action::FindFilesDone(res));
            }
            repaint_ctx.request_repaint();
        });
    }

    pub fn find_files_done(
        &mut self,
        res: Result<crate::core::findfiles::FindFilesResult, String>,
    ) {
        let st = &mut self.find_files;
        st.scanning = false;
        match res {
            Ok(r) => {
                st.files_scanned = r.files_scanned;
                st.truncated = r.truncated;
                st.status = Some(if r.matches.is_empty() {
                    format!("No matches in {} files scanned", r.files_scanned)
                } else {
                    format!(
                        "{} match{} in {} files{}",
                        r.matches.len(),
                        if r.matches.len() == 1 { "" } else { "es" },
                        r.files_scanned,
                        if r.truncated { " (limit reached)" } else { "" }
                    )
                });
                st.results = r.matches;
            }
            Err(e) => {
                st.status = Some(e);
                st.results.clear();
            }
        }
    }

    /// Run a folder-wide replace in a background thread; completion arrives as
    /// [`Action::ReplaceFilesDone`] followed by a repaint request.
    #[allow(clippy::too_many_arguments)]
    pub fn run_replace_files(
        &mut self,
        query: String,
        replacement: String,
        folder: String,
        include: String,
        regex: bool,
        case_sensitive: bool,
        whole_word: bool,
        ctx: &egui::Context,
    ) {
        let query = query.trim().to_string();
        if query.is_empty() {
            self.find_files.status = Some("Enter a search term".into());
            return;
        }
        let folder = PathBuf::from(if folder.trim().is_empty() {
            ".".to_string()
        } else {
            folder.trim().to_string()
        });
        let opts = SearchOptions {
            regex,
            case_sensitive,
            whole_word,
        };
        let mut find = FindFilesRequest::new(folder, query, opts);
        find.include = include;
        self.find_files.scanning = true;
        self.find_files.status = Some("Replacing…".into());
        let tx = self.action_tx.clone();
        let repaint_ctx = ctx.clone();
        std::thread::spawn(move || {
            let res =
                findfiles::replace_folder(&findfiles::ReplaceFilesRequest { find, replacement });
            if let Some(tx) = tx {
                let _ = tx.send(Action::ReplaceFilesDone(res));
            }
            repaint_ctx.request_repaint();
        });
    }

    pub fn replace_files_done(
        &mut self,
        res: Result<crate::core::findfiles::ReplaceFilesResult, String>,
    ) {
        let changed: Vec<PathBuf>;
        let (msg, kind) = match res {
            Ok(r) => {
                let st = &mut self.find_files;
                st.scanning = false;
                st.files_scanned = r.files_scanned;
                st.truncated = false;
                st.results.clear();
                changed = r.changed.clone();
                let mut msg = format!(
                    "Replaced {} occurrence{} in {} file{}",
                    r.replacements,
                    if r.replacements == 1 { "" } else { "s" },
                    r.files_changed,
                    if r.files_changed == 1 { "" } else { "s" }
                );
                if !r.errors.is_empty() {
                    msg.push_str(&format!(
                        " ({} file{} could not be written)",
                        r.errors.len(),
                        if r.errors.len() == 1 { "" } else { "s" }
                    ));
                }
                let kind = if r.errors.is_empty() {
                    ToastKind::Success
                } else {
                    ToastKind::Warning
                };
                (msg, kind)
            }
            Err(e) => {
                let st = &mut self.find_files;
                st.scanning = false;
                changed = Vec::new();
                (e, ToastKind::Error)
            }
        };
        self.find_files.status = Some(msg.clone());
        self.toast(msg, kind);
        // Refresh clean open tabs that were rewritten on disk.
        if !changed.is_empty() {
            let mut reloaded = false;
            for tab in &mut self.tabs {
                let Some(p) = &tab.doc.path else { continue };
                if tab.is_dirty() || !changed.iter().any(|c| c == p) {
                    continue;
                }
                if tab.doc.reload().is_ok() {
                    tab.invalidate();
                    tab.reveal();
                    reloaded = true;
                }
            }
            if reloaded {
                self.find.cache_key = None;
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
            tab.reveal();
        }
        self.find.cache_key = None;
    }

    pub fn open_folder(&mut self, dir: PathBuf) {
        self.sidebar_cache.clear();
        self.sidebar_expanded.clear();
        let entries = self.sidebar_entries(&dir);
        self.sidebar_cache.insert(dir.clone(), entries);
        self.sidebar_expanded.insert(dir.clone());
        self.sidebar_root = Some(dir);
        self.settings.sidebar_visible = true;
        self.persist();
    }

    /// Expand / collapse a sidebar directory; expanding loads its entries on the engine.
    pub fn toggle_sidebar_dir(&mut self, path: &Path) {
        if self.sidebar_expanded.remove(path) {
            return;
        }
        if !self.sidebar_cache.contains_key(path) {
            let entries = self.sidebar_entries(path);
            self.sidebar_cache.insert(path.to_path_buf(), entries);
        }
        self.sidebar_expanded.insert(path.to_path_buf());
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
}

fn word_bounds_doc(doc: &Document, pos: usize) -> (usize, usize) {
    let line = doc.line_col(pos).0;
    let ls = doc.line_start(line);
    let le = doc.line_end(line);
    let line_str = doc.line_text(line);
    let chars: Vec<char> = line_str.chars().collect();
    if chars.is_empty() {
        return (ls, ls);
    }
    let local = pos.saturating_sub(ls).min(chars.len().saturating_sub(1));
    let class = |c: char| -> u8 {
        if crate::core::document::is_word_char(c) {
            1
        } else if c.is_whitespace() {
            0
        } else {
            2
        }
    };
    let cl = class(chars[local]);
    let mut a = local;
    while a > 0 && class(chars[a - 1]) == cl {
        a -= 1;
    }
    let mut b = local + 1;
    while b < chars.len() && class(chars[b]) == cl {
        b += 1;
    }
    ((ls + a).min(le), (ls + b).min(le))
}

impl EditorApp {
    /// Apply one high-level action (called on the engine thread).
    pub fn apply(&mut self, action: Action, ctx: &egui::Context) {
        self.now = ctx.input(|i| i.time);
        match action {
            Action::Cmd(cmd) => self.execute(cmd, ctx),
            Action::Ops(ops) => {
                for op in ops {
                    self.apply_op(op);
                }
            }
            Action::SetFind {
                query,
                replacement,
                opts,
            } => {
                self.find.query = query;
                self.find.replacement = replacement;
                self.find.opts = opts;
                self.find.focus = None;
                self.refresh_find();
            }
            Action::ClearFindFocus => self.find.focus = None,
            Action::GotoLine(line_no) => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.doc.clear_extras();
                    let line = line_no.clamp(1, tab.doc.len_lines()) - 1;
                    let pos = tab.doc.line_start(line);
                    tab.doc.move_cursor_to(pos, false);
                    tab.doc.break_coalescing();
                    tab.reveal();
                }
            }
            Action::ConfirmSaveAndClose => self.confirm_save_and_close(),
            Action::ConfirmDiscardAndClose => self.confirm_discard_and_close(),
            Action::CancelClose => self.close_confirm = None,
            Action::HandleCloseRequest => {
                self.handle_close_request();
            }
            Action::DropPaths(paths) => self.drop_paths(paths),
            Action::ToggleSidebarDir(path) => self.toggle_sidebar_dir(&path),
            Action::SetSidebarDirExpanded { path, expanded } => {
                if expanded && !self.sidebar_expanded.contains(&path) {
                    self.toggle_sidebar_dir(&path);
                } else if !expanded {
                    self.sidebar_expanded.remove(&path);
                }
            }
            Action::ApplySettings(settings) => self.apply_settings(*settings, ctx),
            Action::FontFamiliesLoaded(ui, mono) => {
                if !ui.is_empty() {
                    self.fonts.ui_families = ui;
                }
                if !mono.is_empty() {
                    self.fonts.mono_families = mono;
                }
            }
            Action::RefreshFontFamilies => {
                if let Some(tx) = self.action_tx.clone() {
                    let ctx = ctx.clone();
                    let _ = std::thread::Builder::new()
                        .name("notepadrs-fonts".into())
                        .spawn(move || {
                            let (ui, mono) = crate::core::fonts::list_families();
                            let _ = tx.send(Action::FontFamiliesLoaded(ui, mono));
                            ctx.request_repaint();
                        });
                }
            }
            Action::FindFilesRun {
                query,
                folder,
                include,
                regex,
                case_sensitive,
                whole_word,
            } => self.run_find_files(
                query,
                folder,
                include,
                regex,
                case_sensitive,
                whole_word,
                ctx,
            ),
            Action::FindFilesDone(res) => self.find_files_done(res),
            Action::ReplaceFilesRun {
                query,
                replacement,
                folder,
                include,
                regex,
                case_sensitive,
                whole_word,
            } => self.run_replace_files(
                query,
                replacement,
                folder,
                include,
                regex,
                case_sensitive,
                whole_word,
                ctx,
            ),
            Action::ReplaceFilesDone(res) => self.replace_files_done(res),
            Action::DialogResult(res) => self.handle_dialog_result(res),
            Action::Sync(ack) => {
                let _ = ack.send(());
            }
            Action::Shutdown => {
                self.exit_requested = true;
            }
        }
    }

    fn handle_dialog_result(&mut self, res: DialogResult) {
        if self.dialog_request.as_ref().map(|r| r.id) != Some(res.id) {
            return;
        }
        let Some(req) = self.dialog_request.take() else {
            return;
        };
        if res.cancelled {
            return;
        }
        match req.kind {
            DialogKind::OpenFiles => {
                for p in &res.paths {
                    self.open_path(p);
                }
            }
            DialogKind::OpenFolder => {
                if let Some(dir) = res.folder.or_else(|| res.paths.first().cloned()) {
                    self.open_folder(dir);
                }
            }
            DialogKind::SaveAs { tab, hex, then } => {
                let Some(path) = res.paths.into_iter().next() else {
                    return;
                };
                let ok = if hex {
                    self.save_hex_tab_to(tab, Some(path))
                } else {
                    self.save_tab_to(tab, Some(path))
                };
                if ok {
                    self.finish_save_then(then);
                }
            }
        }
    }

    fn apply_settings(&mut self, mut new_settings: Settings, ctx: &egui::Context) {
        new_settings.normalize();
        let fonts_changed = new_settings.ui_font != self.settings.ui_font
            || new_settings.editor_font != self.settings.editor_font;
        let theme_changed = new_settings.theme != self.settings.theme;
        let old_ui_fams = std::mem::take(&mut self.fonts.ui_families);
        let old_mono_fams = std::mem::take(&mut self.fonts.mono_families);
        self.settings = new_settings;
        if theme_changed {
            self.palette = Palette::by_name(&self.settings.theme);
        }
        if fonts_changed {
            let mut report = crate::core::fonts::install_with_options(
                ctx,
                self.settings.ui_font.as_deref(),
                self.settings.editor_font.as_deref(),
                self.fonts.cjk.is_some(),
            );
            if report.ui_families.is_empty() {
                report.ui_families = old_ui_fams;
            }
            if report.mono_families.is_empty() {
                report.mono_families = old_mono_fams;
            }
            self.fonts = report;
            for tab in &mut self.tabs {
                tab.invalidate();
            }
        } else {
            self.fonts.ui_families = old_ui_fams;
            self.fonts.mono_families = old_mono_fams;
        }
        self.persist();
    }

    fn apply_op(&mut self, op: EditorOp) {
        let tab_width = self.settings.tab_width;
        let insert_spaces = self.settings.insert_spaces;
        let auto_indent = self.settings.auto_indent;
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        // Hex mode consumes only hex operations.
        if let Some(hex) = tab.hex.as_mut() {
            match op {
                EditorOp::HexDigit(c) => {
                    hex.hex_digit(c);
                }
                EditorOp::HexMove(d) => hex.move_cursor(d as isize),
                EditorOp::HexHome(end) => {
                    hex.set_cursor(if end { hex.len().saturating_sub(1) } else { 0 });
                }
                EditorOp::HexSetCursor { idx, low_nibble } => {
                    hex.set_cursor(idx);
                    if low_nibble {
                        hex.high_nibble = false;
                    }
                }
                _ => {}
            }
            return;
        }
        match op {
            EditorOp::Click {
                pos,
                line,
                col,
                extend,
                count,
                add_caret,
                block,
            } => {
                let len = tab.doc.len_chars();
                let pos = pos.min(len);
                if add_caret {
                    tab.doc.block = None;
                    tab.doc.toggle_extra_caret(pos);
                    self.drag_anchor = None;
                } else if block {
                    tab.doc.anchor = None;
                    tab.doc.clear_extras();
                    let sel_line = line.min(tab.doc.len_lines().saturating_sub(1));
                    let sel_col = col.min(tab.doc.line_chars(sel_line));
                    tab.doc.block = Some(crate::core::document::BlockSel {
                        anchor: (sel_line, sel_col),
                        cursor: (sel_line, sel_col),
                    });
                    tab.doc.cursor = tab.doc.clamp_to_line(sel_line, sel_col);
                    tab.doc.goal_col = None;
                    self.drag_anchor = None;
                } else {
                    tab.doc.block = None;
                    tab.doc.clear_extra_carets();
                    match count {
                        1 => {
                            tab.doc.move_cursor_to(pos, extend);
                            self.drag_anchor = Some(if extend {
                                tab.doc.anchor.unwrap_or(pos)
                            } else {
                                pos
                            });
                        }
                        2 => {
                            let (a, b) = word_bounds_doc(&tab.doc, pos);
                            tab.doc.anchor = Some(a);
                            tab.doc.cursor = b.min(len);
                            self.drag_anchor = None;
                        }
                        _ => {
                            let line = tab.doc.line_col(pos).0;
                            tab.doc.anchor = Some(tab.doc.line_start(line));
                            tab.doc.cursor = tab.doc.line_end_with_newline(line).min(len);
                            self.drag_anchor = None;
                        }
                    }
                    tab.doc.goal_col = None;
                    tab.doc.break_coalescing();
                }
                tab.doc.break_coalescing();
                tab.reveal();
            }
            EditorOp::DragTo { pos, line, col } => {
                if tab.doc.block.is_some() {
                    let sel_line = line.min(tab.doc.len_lines().saturating_sub(1));
                    let sel_col = col.min(tab.doc.line_chars(sel_line));
                    if let Some(b) = tab.doc.block.as_mut() {
                        b.cursor = (sel_line, sel_col);
                    }
                    tab.doc.cursor = tab.doc.clamp_to_line(sel_line, sel_col);
                    tab.doc.anchor = None;
                    tab.doc.goal_col = None;
                    tab.reveal();
                } else if let Some(anchor) = self.drag_anchor {
                    let len = tab.doc.len_chars();
                    tab.doc.anchor = Some(anchor.min(len));
                    tab.doc.cursor = pos.min(len);
                    tab.doc.goal_col = None;
                    tab.reveal();
                }
            }
            EditorOp::CommitBlock => {
                if tab.doc.commit_block() {
                    tab.doc.break_coalescing();
                    tab.reveal();
                }
            }
            EditorOp::MoveChar { dir, extend } => {
                tab.doc.move_carets_horizontal(dir as isize, extend);
                tab.doc.break_coalescing();
                tab.reveal();
            }
            EditorOp::MoveWord { dir, extend } => {
                tab.doc.move_carets_word(dir, extend);
                tab.doc.break_coalescing();
                tab.reveal();
            }
            EditorOp::MoveVertical { delta, extend } => {
                tab.doc.move_carets_vertical(delta, extend);
                tab.doc.break_coalescing();
                tab.reveal();
            }
            EditorOp::Home { ctrl, extend } => {
                tab.doc.move_carets_home(ctrl, extend);
                tab.doc.break_coalescing();
                tab.reveal();
            }
            EditorOp::End { ctrl, extend } => {
                tab.doc.move_carets_end(ctrl, extend);
                tab.doc.break_coalescing();
                tab.reveal();
            }
            EditorOp::AddCaretVertical { down } => {
                if tab.doc.add_caret_vertical(down) {
                    tab.doc.break_coalescing();
                    tab.reveal();
                }
            }
            EditorOp::InsertText(text) => {
                if !text.is_empty() {
                    tab.doc.insert_text_smart(&text, EditKind::Typing);
                    tab.refresh_folds(tab_width);
                    tab.reveal();
                }
            }
            EditorOp::Paste => {
                let text = arboard::Clipboard::new()
                    .and_then(|mut c| c.get_text())
                    .ok();
                if let Some(text) = text {
                    let normalized = crate::core::document::normalize_newlines(&text);
                    tab.doc.insert_text_smart(&normalized, EditKind::Other);
                    tab.doc.break_coalescing();
                    tab.refresh_folds(tab_width);
                    tab.reveal();
                }
            }
            EditorOp::InsertNewline => {
                tab.doc.insert_newline_smart(auto_indent);
                tab.refresh_folds(tab_width);
                tab.reveal();
            }
            EditorOp::Backspace => {
                if tab.doc.backspace_smart() {
                    tab.refresh_folds(tab_width);
                    tab.reveal();
                }
            }
            EditorOp::Delete => {
                if tab.doc.delete_forward_smart() {
                    tab.refresh_folds(tab_width);
                    tab.reveal();
                }
            }
            EditorOp::Tab { outdent } => {
                if outdent {
                    tab.doc.indent_lines(true, tab_width, false);
                } else if tab.doc.has_any_selection() {
                    tab.doc.indent_lines(false, tab_width, !insert_spaces);
                } else {
                    let text = if insert_spaces {
                        " ".repeat(tab_width.max(1))
                    } else {
                        "\t".to_string()
                    };
                    tab.doc.insert_text_smart(&text, EditKind::Other);
                }
                tab.refresh_folds(tab_width);
                tab.reveal();
            }
            EditorOp::Cut => {
                tab.doc.cut_smart();
                tab.refresh_folds(tab_width);
                tab.reveal();
            }
            EditorOp::Undo => {
                if tab.doc.undo() {
                    tab.doc.break_coalescing();
                    tab.reveal();
                }
            }
            EditorOp::Redo => {
                if tab.doc.redo() {
                    tab.doc.break_coalescing();
                    tab.reveal();
                }
            }
            EditorOp::SelectAll => {
                tab.doc.select_all();
                tab.doc.break_coalescing();
                tab.reveal();
            }
            EditorOp::ChangeCase(mode) => {
                if tab.doc.change_case(mode) {
                    tab.doc.break_coalescing();
                    tab.refresh_folds(tab_width);
                    tab.reveal();
                }
            }
            EditorOp::StyleSelection { open, close } => {
                if tab.doc.style_selection(&open, &close) > 0 {
                    tab.doc.break_coalescing();
                    tab.refresh_folds(tab_width);
                    tab.reveal();
                }
            }
            EditorOp::ClearSelectionStyle { open, close } => {
                if tab.doc.clear_selection_style(&open, &close) > 0 {
                    tab.doc.break_coalescing();
                    tab.refresh_folds(tab_width);
                    tab.reveal();
                }
            }
            EditorOp::ToggleFold { line } => {
                tab.folds.refresh(&tab.doc, tab_width);
                if tab.folds.toggle(line) {
                    tab.invalidate();
                    tab.reveal();
                }
            }
            EditorOp::Escape => {
                tab.doc.clear_extras();
                tab.doc.anchor = None;
                tab.doc.goal_col = None;
                tab.doc.break_coalescing();
            }
            EditorOp::ScrollDown { .. } => {}
            EditorOp::HexDigit(_)
            | EditorOp::HexMove(_)
            | EditorOp::HexHome(_)
            | EditorOp::HexSetCursor { .. } => {}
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
