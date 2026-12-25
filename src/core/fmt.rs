//! Built-in "Style Token" format markers in the Notepad++ style: a pair of strings
//! inserted around the selected text (`**text**`) and removable again with the
//! corresponding "Clear" command.
//!
//! Each marker is a plain text pair; applying one wraps every selected range, and
//! clearing one strips the pair from the selection. Users can also add their own
//! pair (e.g. `color:red` / `color:`) from the "Style Token…" dialog.

/// One format marker definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatMarker {
    /// Stable id used for state (last used / custom markers).
    pub id: &'static str,
    /// Menu label, matching Notepad++ wording.
    pub label: &'static str,
    /// Text inserted before the selection.
    pub open: &'static str,
    /// Text inserted after the selection.
    pub close: &'static str,
}

/// The five classic Notepad++ style tokens, in menu order.
pub const BUILTIN_MARKERS: [FormatMarker; 5] = [
    FormatMarker {
        id: "bold",
        label: "Bold",
        open: "**",
        close: "**",
    },
    FormatMarker {
        id: "italic",
        label: "Italic",
        open: "*",
        close: "*",
    },
    FormatMarker {
        id: "underline",
        label: "Underline",
        open: "<u>",
        close: "</u>",
    },
    FormatMarker {
        id: "strikeout",
        label: "Strikeout",
        open: "~~",
        close: "~~",
    },
    FormatMarker {
        id: "code",
        label: "Inline Code",
        open: "`",
        close: "`",
    },
];

/// Look up a built-in marker by its id.
pub fn builtin_marker(id: &str) -> Option<FormatMarker> {
    BUILTIN_MARKERS.iter().copied().find(|m| m.id == id)
}

/// The marker a "Style 1 … Style 5" slot refers to (1-based).
pub fn slot_marker(slot: usize) -> Option<FormatMarker> {
    BUILTIN_MARKERS.get(slot.checked_sub(1)?).copied()
}

/// Index (1-based) of a built-in marker, if it is one of the five menu slots.
pub fn slot_of(marker: &FormatMarker) -> Option<usize> {
    BUILTIN_MARKERS
        .iter()
        .position(|m| m.id == marker.id)
        .map(|i| i + 1)
}
