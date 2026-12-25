//! Built-in "Style Token" format markers in the Notepad++ style: a pair of strings
//! inserted around the selected text (`<red>text</red>`) and removable again with the
//! corresponding "Clear" command. The editor paints the wrapped text in the marker's
//! colour instead of rendering italics or bold.
//!
//! Each marker is a plain text pair that names a colour; applying one wraps every
//! selected range, and the editor renders the wrapped text in that colour rather
//! than as italics/bold.

use egui::Color32;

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
    /// Colour the wrapped text is drawn in.
    pub color: u32,
}

/// The five classic Notepad++ style tokens, in menu order.
pub const BUILTIN_MARKERS: [FormatMarker; 5] = [
    FormatMarker {
        id: "red",
        label: "Red",
        open: "<red>",
        close: "</red>",
        color: 0xE06C75,
    },
    FormatMarker {
        id: "blue",
        label: "Blue",
        open: "<blue>",
        close: "</blue>",
        color: 0x61AFEF,
    },
    FormatMarker {
        id: "green",
        label: "Green",
        open: "<green>",
        close: "</green>",
        color: 0x98C379,
    },
    FormatMarker {
        id: "orange",
        label: "Orange",
        open: "<orange>",
        close: "</orange>",
        color: 0xE5A050,
    },
    FormatMarker {
        id: "purple",
        label: "Purple",
        open: "<purple>",
        close: "</purple>",
        color: 0xC678DD,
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

/// Colour of a marker's wrapped text.
pub fn marker_color(marker: &FormatMarker) -> Color32 {
    let [r, g, b] = [
        ((marker.color >> 16) & 0xFF) as u8,
        ((marker.color >> 8) & 0xFF) as u8,
        (marker.color & 0xFF) as u8,
    ];
    Color32::from_rgb(r, g, b)
}

/// A run of text inside a marker pair, ready to be coloured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColoredSpan {
    /// Char start (inclusive) inside the document.
    pub start: usize,
    /// Char end (exclusive) inside the document.
    pub end: usize,
    pub color: Color32,
}

/// Scan a document for the colour markers and return the text runs inside them.
///
/// Handles markers that occur within one line (the only shape the Style Token
/// commands produce). Unclosed markers are ignored, and an opening marker with a
/// nested marker inside is treated as the outer one ending at the earliest close.
pub fn colored_spans(doc: &crate::core::document::Document) -> Vec<ColoredSpan> {
    let mut spans = Vec::new();
    let len = doc.len_chars();
    let mut i = 0usize;
    while i < len {
        // Match an opening marker at char index `i`.
        let mut matched = None;
        for m in BUILTIN_MARKERS {
            let open_len = m.open.chars().count();
            if i + open_len <= len && doc_char_slice_eq(doc, i, open_len, m.open) {
                matched = Some(m);
                break;
            }
        }
        let Some(m) = matched else {
            i += 1;
            continue;
        };
        let open_len = m.open.chars().count();
        let close_len = m.close.chars().count();
        let body_start = i + open_len;
        let mut close_start = None;
        let mut j = body_start;
        while j + close_len <= len {
            if doc_char_slice_eq(doc, j, close_len, m.close) {
                close_start = Some(j);
                break;
            }
            j += 1;
        }
        if let Some(close_start) = close_start {
            if close_start > body_start {
                spans.push(ColoredSpan {
                    start: body_start,
                    end: close_start,
                    color: marker_color(&m),
                });
            }
            i = close_start + close_len;
        } else {
            i += 1;
        }
    }
    spans
}

/// True when `len` chars starting at char index `start` in `doc` equal `text`.
fn doc_char_slice_eq(
    doc: &crate::core::document::Document,
    start: usize,
    len: usize,
    text: &str,
) -> bool {
    doc.rope.slice(start..start + len).chars().eq(text.chars())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_cover_all_slots() {
        for (i, m) in BUILTIN_MARKERS.iter().enumerate() {
            assert_eq!(slot_of(m), Some(i + 1));
            assert_eq!(slot_marker(i + 1), Some(*m));
        }
        assert_eq!(slot_marker(0), None);
        assert_eq!(slot_marker(6), None);
    }

    #[test]
    fn colored_spans_find_marker_bodies() {
        let doc =
            crate::core::document::Document::from_text("t", "a <red>hi</red> b <blue>yo</blue>");
        let spans = colored_spans(&doc);
        assert_eq!(spans.len(), 2);
        // "hi" is chars 7..9; "yo" is chars 21..23.
        assert_eq!((spans[0].start, spans[0].end), (7, 9));
        assert_eq!((spans[1].start, spans[1].end), (24, 26));
        assert_eq!(spans[0].color, marker_color(&BUILTIN_MARKERS[0]));
    }
}
