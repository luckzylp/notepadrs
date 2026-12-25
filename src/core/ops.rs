//! Operations produced by the UI layer and executed by the engine thread.

use crate::core::document::CaseMode;

/// An editing / caret operation emitted by the UI editor canvas. The UI never mutates
/// the document itself: it translates input into `EditorOp`s which the engine applies
/// on its own thread, then publishes the new state back for painting.
#[derive(Clone, Debug, PartialEq)]
pub enum EditorOp {
    // ---- mouse ----
    /// Primary click at a document position.
    Click {
        pos: usize,
        line: usize,
        col: usize,
        extend: bool,
        /// 1 = single, 2 = word, 3 = line.
        count: u8,
        /// Ctrl+click adds a caret instead of moving the primary one.
        add_caret: bool,
        /// Shift+Alt+click/drag starts a rectangular block selection.
        block: bool,
    },
    /// Pointer drag while the primary button is held.
    DragTo {
        pos: usize,
        line: usize,
        col: usize,
    },
    /// Convert the active rectangular block into per-line multi-caret selections
    /// when the mouse drag ends (Zed / Notepad++ column editing behavior).
    CommitBlock,
    // ---- caret movement ----
    MoveWord {
        dir: i8,
        extend: bool,
    },
    MoveChar {
        dir: i8,
        extend: bool,
    },
    MoveVertical {
        delta: i32,
        extend: bool,
    },
    Home {
        ctrl: bool,
        extend: bool,
    },
    End {
        ctrl: bool,
        extend: bool,
    },
    /// Add a caret on the line above / below the outermost caret.
    AddCaretVertical {
        down: bool,
    },
    ScrollDown {
        extend: bool,
    }, // placeholder (kept for future touch scrolling)
    // ---- editing ----
    InsertText(String),
    /// Paste the system clipboard at the current selection / caret.
    Paste,
    InsertNewline,
    Backspace,
    Delete,
    Tab {
        outdent: bool,
    },
    Cut,
    /// Context-menu commands that operate on the whole document / undo stack.
    Undo,
    Redo,
    SelectAll,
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
    /// Clear block selection / extra carets / selection.
    Escape,
    // ---- folding ----
    ToggleFold {
        line: usize,
    },
    // ---- hex mode ----
    HexDigit(char),
    HexMove(i32),
    HexHome(bool),
    HexSetCursor {
        idx: usize,
        low_nibble: bool,
    },
}
