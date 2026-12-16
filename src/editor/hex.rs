//! Hex editing mode (byte-level view).
//!
//! The view shows a classic 16-bytes-per-row dump: hex offset, hexadecimal bytes and an
//! ASCII pane. Bytes can be edited nibble by nibble with the keyboard; saving writes
//! the raw byte buffer to disk and the text document is re-synchronised from it.

use crate::core::document::Document;
use crate::core::fileio;
use crate::editor::EditorEnv;
use egui::{pos2, vec2, Align2, CursorIcon, Event, FontId, Key, Modifiers, Pos2, Rect, Sense, Ui};

/// Largest document (in UTF-8 bytes) that can be opened in hex mode. Keeps memory bounded
/// while still covering typical binary/firmware/asset files.
pub const HEX_LIMIT: usize = 16 * 1024 * 1024;
pub const BYTES_PER_ROW: usize = 16;

/// State of the hex editor for one tab.
#[derive(Clone, Debug)]
pub struct HexState {
    pub bytes: Vec<u8>,
    /// Caret byte index.
    pub cursor: usize,
    /// When true the next hex digit edits the high nibble, otherwise the low nibble.
    pub high_nibble: bool,
    /// True when bytes differ from what is on disk / in the rope.
    pub dirty: bool,
    /// First visible row.
    pub scroll_row: usize,
}

impl HexState {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            cursor: 0,
            high_nibble: true,
            dirty: false,
            scroll_row: 0,
        }
    }

    /// Encode the document (current encoding + EOL) into a byte buffer for hex editing.
    pub fn from_document(doc: &Document) -> Result<Self, String> {
        let bytes = fileio::encode_rope(&doc.rope, doc.eol, doc.encoding, HEX_LIMIT)?;
        Ok(Self::new(bytes))
    }

    /// Load a file's raw bytes for hex editing (capped at [`HEX_LIMIT`]).
    pub fn from_file(path: &std::path::Path) -> Result<Self, String> {
        let meta =
            std::fs::metadata(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        if meta.len() as usize > HEX_LIMIT {
            return Err(format!(
                "{} is too large for hex mode (limit {})",
                path.display(),
                fileio::human_bytes(HEX_LIMIT as u64)
            ));
        }
        let bytes =
            std::fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        Ok(Self::new(bytes))
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn row_count(&self) -> usize {
        self.bytes.len().div_ceil(BYTES_PER_ROW).max(1)
    }

    pub fn cursor_row(&self) -> usize {
        self.cursor.min(self.bytes.len().saturating_sub(1)) / BYTES_PER_ROW
    }

    pub fn byte(&self, idx: usize) -> Option<u8> {
        self.bytes.get(idx).copied()
    }

    /// Overwrite one byte. Returns true when the value changed.
    pub fn set_byte(&mut self, idx: usize, value: u8) -> bool {
        if idx >= self.bytes.len() || self.bytes[idx] == value {
            return false;
        }
        self.bytes[idx] = value;
        self.dirty = true;
        true
    }

    /// Apply one hexadecimal digit at the caret. Advances to the next byte after the
    /// low nibble. Returns true when a byte was modified.
    pub fn hex_digit(&mut self, c: char) -> bool {
        let Some(v) = c.to_digit(16) else {
            return false;
        };
        if self.bytes.is_empty() {
            return false;
        }
        let i = self.cursor.min(self.bytes.len() - 1);
        let cur = self.bytes[i];
        let next = if self.high_nibble {
            ((v as u8) << 4) | (cur & 0x0F)
        } else {
            (cur & 0xF0) | (v as u8)
        };
        let changed = next != cur;
        self.bytes[i] = next;
        if changed {
            self.dirty = true;
        }
        if self.high_nibble {
            self.high_nibble = false;
        } else {
            self.high_nibble = true;
            if self.cursor + 1 < self.bytes.len() {
                self.cursor += 1;
            }
        }
        changed
    }

    /// Move the caret to `pos` (clamped) and reset nibble editing to the high nibble.
    pub fn set_cursor(&mut self, pos: usize) {
        self.cursor = pos.min(self.bytes.len().saturating_sub(1));
        self.high_nibble = true;
    }

    /// Move the caret by `delta` bytes (clamped), resetting to the high nibble.
    pub fn move_cursor(&mut self, delta: isize) {
        let max = self.bytes.len().saturating_sub(1) as isize;
        let p = (self.cursor as isize + delta).clamp(0, max.max(0));
        self.set_cursor(p as usize);
    }
}

/// Stable widget id of the hex canvas.
pub fn hex_canvas_id() -> egui::Id {
    egui::Id::new("rs_hex_canvas")
}

struct Metrics {
    row_h: f32,
    char_w: f32,
    line_h: f32,
    offset_x: f32,
    hex_x: f32,
    ascii_x: f32,
    body_top: f32,
}

fn metrics(ui: &Ui, rect: Rect, font: &FontId) -> Metrics {
    let row_h = ui.fonts_mut(|f| f.row_height(font));
    let char_w = ui.fonts_mut(|f| f.glyph_width(font, '0')).max(1.0);
    let line_h = row_h + 4.0;
    let offset_x = rect.left() + 14.0;
    // "00000000" + two spaces
    let hex_x = offset_x + 10.0 * char_w;
    // 16 bytes * 3 chars + one extra gap after 8 bytes + two spaces
    let ascii_x = hex_x + (BYTES_PER_ROW * 3 + 1 + 2) as f32 * char_w;
    let body_top = rect.top() + line_h + 8.0;
    Metrics {
        row_h,
        char_w,
        line_h,
        offset_x,
        hex_x,
        ascii_x,
        body_top,
    }
}

fn ascii_char(b: u8) -> char {
    if (0x20..=0x7e).contains(&b) {
        b as char
    } else {
        '·'
    }
}

/// Paint and drive the hex view for one frame.
pub fn show(ui: &mut Ui, hex: &mut HexState, env: &EditorEnv<'_>) {
    let palette = env.palette;
    let avail = ui.available_size();
    let (rect, _) = ui.allocate_exact_size(avail, Sense::hover());
    if rect.width() < 80.0 || rect.height() < 40.0 {
        return;
    }
    let canvas_id = hex_canvas_id();
    let response = ui.interact(rect, canvas_id, Sense::click_and_drag());
    let has_focus = ui.memory(|m| m.has_focus(canvas_id));
    if has_focus {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                canvas_id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
    }
    let font = FontId::new((env.font_size - 0.5).max(8.0), egui::FontFamily::Monospace);
    let m = metrics(ui, rect, &font);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, palette.editor_bg);

    // ---- header ----
    let hy = rect.top() + m.line_h + 2.0;
    let header_mid = rect.top() + (m.line_h + 8.0) * 0.5;
    let small = FontId::new(11.5, egui::FontFamily::Proportional);
    painter.text(
        pos2(rect.left() + 14.0, header_mid),
        Align2::LEFT_CENTER,
        "HEX MODE",
        FontId::new(11.0, egui::FontFamily::Monospace),
        palette.accent,
    );
    painter.text(
        pos2(rect.right() - 14.0, header_mid),
        Align2::RIGHT_CENTER,
        format!(
            "{} bytes{}",
            hex.bytes.len(),
            if hex.dirty { " · modified" } else { "" }
        ),
        small,
        if hex.dirty {
            palette.warning
        } else {
            palette.text_dim
        },
    );
    painter.text(
        pos2(m.offset_x, hy),
        Align2::LEFT_CENTER,
        "Offset(h)",
        FontId::new(11.5, egui::FontFamily::Proportional),
        palette.text_dim,
    );
    let mut col_x = m.hex_x;
    for i in 0..BYTES_PER_ROW {
        if i == 8 {
            col_x += m.char_w;
        }
        painter.text(
            pos2(col_x, hy),
            Align2::LEFT_CENTER,
            format!("{i:02X}"),
            FontId::new(11.0, egui::FontFamily::Monospace),
            palette.text_faint,
        );
        col_x += 3.0 * m.char_w;
    }
    painter.text(
        pos2(m.ascii_x, hy),
        Align2::LEFT_CENTER,
        "Decoded text",
        FontId::new(11.5, egui::FontFamily::Proportional),
        palette.text_dim,
    );
    painter.rect_filled(
        Rect::from_min_max(
            pos2(rect.left(), rect.top() + m.line_h + 6.0),
            pos2(rect.right(), rect.top() + m.line_h + 7.0),
        ),
        0.0,
        palette.border,
    );

    // Rows area geometry (below the two header lines).
    let body_top = m.body_top + m.line_h * 0.0;
    let rows_visible = (((rect.bottom() - 6.0 - body_top) / m.line_h).floor() as usize).max(1);
    let total_rows = hex.row_count();
    let max_scroll = total_rows.saturating_sub(rows_visible);

    // ---- wheel scrolling ----
    if response.hovered() {
        let (dy, shift) = ui.input(|i| (i.smooth_scroll_delta.y, i.modifiers.shift));
        if shift && dy != 0.0 {
            // Shift + wheel moves the caret by a row.
            hex.move_cursor(if dy > 0.0 {
                -(BYTES_PER_ROW as isize)
            } else {
                BYTES_PER_ROW as isize
            });
        } else if dy != 0.0 {
            let lines = (dy / m.line_h).round() as isize;
            let step = if lines == 0 {
                if dy > 0.0 {
                    -1
                } else {
                    1
                }
            } else {
                -lines
            };
            let target = (hex.scroll_row as isize + step).clamp(0, max_scroll as isize);
            hex.scroll_row = target as usize;
        }
    }

    // ---- keyboard ----
    let time = ui.input(|i| i.time);
    let window_focused = ui.input(|i| i.focused);
    let keyboard_active = env.keyboard_enabled && has_focus && window_focused;
    if keyboard_active {
        handle_hex_keyboard(ui, hex, rows_visible);
    }

    // Keep the caret row visible.
    let caret_row = hex.cursor_row();
    if caret_row < hex.scroll_row {
        hex.scroll_row = caret_row;
    } else if caret_row >= hex.scroll_row + rows_visible {
        hex.scroll_row = caret_row + 1 - rows_visible;
    }
    let max_scroll = total_rows.saturating_sub(rows_visible);
    hex.scroll_row = hex.scroll_row.min(max_scroll);

    // ---- pointer ----
    let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
    let pos = ui.input(|i| i.pointer.interact_pos());
    if (primary_pressed || response.clicked() || response.dragged())
        && rect.contains(pos.unwrap_or(Pos2::ZERO))
    {
        if let Some(p) = pos {
            if primary_pressed {
                ui.memory_mut(|mm| mm.request_focus(canvas_id));
            }
            if p.y >= body_top && !hex.is_empty() {
                let row = ((p.y - body_top) / m.line_h).floor().max(0.0) as usize + hex.scroll_row;
                let row = row.min(total_rows - 1);
                let col = column_at(&m, p.x, rect);
                let idx = (row * BYTES_PER_ROW + col).min(hex.len() - 1);
                let low_nibble = in_low_nibble(&m, p.x, col);
                hex.set_cursor(idx);
                if low_nibble {
                    hex.high_nibble = false;
                }
            }
        }
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }

    // ---- paint rows ----
    let text_clip = Rect::from_min_max(
        pos2(rect.left(), body_top - 2.0),
        pos2(rect.right(), rect.bottom()),
    );
    let tp = ui.painter_at(text_clip);
    let caret_val = if hex.is_empty() {
        None
    } else {
        Some(hex.cursor)
    };
    let blink_on = keyboard_active && (time.rem_euclid(1.06) < 0.62);
    let last = hex.scroll_row + rows_visible;
    for row in hex.scroll_row..last.min(total_rows) {
        let y = body_top + (row - hex.scroll_row) as f32 * m.line_h;
        let baseline = y + m.row_h * 0.5;
        let row_start = row * BYTES_PER_ROW;
        // Offset column.
        tp.text(
            pos2(m.offset_x, baseline),
            Align2::LEFT_CENTER,
            format!("{:08X}", row_start),
            font.clone(),
            palette.gutter_fg,
        );
        let mut line = String::with_capacity(BYTES_PER_ROW * 3);
        let mut ascii = String::with_capacity(BYTES_PER_ROW);
        for col in 0..BYTES_PER_ROW {
            let idx = row_start + col;
            if col == 8 {
                line.push(' ');
            }
            match hex.bytes.get(idx) {
                Some(b) => {
                    line.push_str(&format!("{b:02X}"));
                    line.push(' ');
                    ascii.push(ascii_char(*b));
                }
                None => {
                    line.push_str("   ");
                    ascii.push(' ');
                }
            }
        }
        // Caret byte highlight (hex cell + ASCII cell).
        if let Some(cur) = caret_val {
            if cur / BYTES_PER_ROW == row {
                let col = cur % BYTES_PER_ROW;
                let gap = if col >= 8 { m.char_w } else { 0.0 };
                let cell_x = m.hex_x + col as f32 * 3.0 * m.char_w + gap;
                let r = Rect::from_min_size(
                    pos2(cell_x - 1.0, y),
                    vec2(2.0 * m.char_w + 2.0, m.line_h),
                );
                tp.rect_filled(r, 3.0, palette.accent_soft);
                let ar = Rect::from_min_size(
                    pos2(m.ascii_x + col as f32 * m.char_w, y),
                    vec2(m.char_w + 2.0, m.line_h),
                );
                tp.rect_filled(ar, 2.0, palette.accent_soft);
                if has_focus {
                    // Nibble caret sits under the active nibble.
                    let nib = if hex.high_nibble { 0.0 } else { m.char_w };
                    let bar = if blink_on {
                        palette.cursor
                    } else {
                        palette.cursor.gamma_multiply(0.25)
                    };
                    tp.rect_filled(
                        Rect::from_min_size(
                            pos2(cell_x + nib - 0.5, y + m.line_h - 3.0),
                            vec2(m.char_w + 0.5, 2.4),
                        ),
                        1.0,
                        bar,
                    );
                }
            }
        }
        tp.text(
            pos2(m.hex_x, baseline),
            Align2::LEFT_CENTER,
            &line,
            font.clone(),
            palette.text,
        );
        tp.text(
            pos2(m.ascii_x, baseline),
            Align2::LEFT_CENTER,
            &ascii,
            font.clone(),
            palette.text_dim,
        );
    }

    // ---- scrollbar (simple thin indicator) ----
    if total_rows > rows_visible {
        let track = Rect::from_min_max(
            pos2(rect.right() - 8.0, body_top),
            pos2(rect.right() - 3.0, rect.bottom() - 4.0),
        );
        painter.rect_filled(track, 2.0, palette.scrollbar.gamma_multiply(0.25));
        let frac = rows_visible as f32 / total_rows as f32;
        let h = (track.height() * frac).max(24.0);
        let t = max_scroll.max(1) as f32;
        let y = track.top() + (track.height() - h) * (hex.scroll_row as f32 / t);
        painter.rect_filled(
            Rect::from_min_size(pos2(track.left(), y), vec2(track.width(), h)),
            2.0,
            palette.scrollbar,
        );
    }
}

/// Byte column (0..16) under a pointer x coordinate.
fn column_at(m: &Metrics, x: f32, rect: Rect) -> usize {
    if x >= m.ascii_x - m.char_w * 0.5 && x < rect.right() {
        return (((x - m.ascii_x) / m.char_w).floor().max(0.0) as usize).min(BYTES_PER_ROW - 1);
    }
    for col in 0..BYTES_PER_ROW {
        let gap = if col >= 8 { m.char_w } else { 0.0 };
        let cell_x = m.hex_x + col as f32 * 3.0 * m.char_w + gap;
        if x >= cell_x - 0.75 * m.char_w && x < cell_x + 2.25 * m.char_w {
            return col;
        }
    }
    BYTES_PER_ROW - 1
}

/// True when the pointer sits over the low nibble of the hex cell in `col`.
fn in_low_nibble(m: &Metrics, x: f32, col: usize) -> bool {
    if x >= m.ascii_x - m.char_w * 0.5 {
        return false;
    }
    let gap = if col >= 8 { m.char_w } else { 0.0 };
    let cell_x = m.hex_x + col as f32 * 3.0 * m.char_w + gap;
    x >= cell_x + m.char_w
}

fn handle_hex_keyboard(ui: &Ui, hex: &mut HexState, rows_visible: usize) {
    let consume =
        |mods: Modifiers, key: Key| -> bool { ui.input_mut(|i| i.consume_key(mods, key)) };
    // Text input: hexadecimal digits only.
    let events = ui.input(|i| i.events.clone());
    for ev in events {
        if let Event::Text(text) = ev {
            for c in text.chars() {
                if c.is_ascii_hexdigit() {
                    hex.hex_digit(c);
                }
            }
        }
    }
    let none = Modifiers::NONE;
    let shift = Modifiers::SHIFT;
    let cmd = Modifiers::COMMAND;
    let cmd_shift = Modifiers::COMMAND | Modifiers::SHIFT;
    let last = hex.len().saturating_sub(1);
    let row_step = BYTES_PER_ROW as isize;
    let page = (rows_visible.max(1) * BYTES_PER_ROW) as isize;

    // Most specific modifiers first (egui matches logically and ignores extras).
    if consume(cmd_shift, Key::ArrowLeft) || consume(cmd, Key::Home) {
        hex.set_cursor(0);
    } else if consume(cmd_shift, Key::ArrowRight) || consume(cmd, Key::End) {
        hex.set_cursor(last);
    }
    if consume(shift, Key::Tab) {
        hex.move_cursor(-row_step);
    } else if consume(none, Key::Tab) {
        hex.move_cursor(row_step);
    }
    if consume(shift, Key::ArrowLeft) || consume(none, Key::ArrowLeft) {
        hex.move_cursor(-1);
    }
    if consume(shift, Key::ArrowRight) || consume(none, Key::ArrowRight) {
        hex.move_cursor(1);
    }
    if consume(shift, Key::ArrowUp) || consume(none, Key::ArrowUp) {
        hex.move_cursor(-row_step);
    }
    if consume(shift, Key::ArrowDown) || consume(none, Key::ArrowDown) {
        hex.move_cursor(row_step);
    }
    if consume(shift, Key::PageUp) || consume(none, Key::PageUp) {
        hex.move_cursor(-page);
    }
    if consume(shift, Key::PageDown) || consume(none, Key::PageDown) {
        hex.move_cursor(page);
    }
    if consume(none, Key::Home) || consume(shift, Key::Home) {
        // Start of the current row.
        hex.set_cursor(hex.cursor_row() * BYTES_PER_ROW);
    }
    if consume(none, Key::End) || consume(shift, Key::End) {
        // Last byte of the current row.
        let row_end = ((hex.cursor_row() + 1) * BYTES_PER_ROW)
            .saturating_sub(1)
            .min(last);
        hex.set_cursor(row_end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::document::{Encoding, Eol};

    #[test]
    fn nibble_editing_advances_after_low_nibble() {
        let mut h = HexState::new(vec![0x00, 0xAB, 0xFF]);
        assert!(h.hex_digit('4'));
        assert_eq!(h.bytes[0], 0x40);
        assert!(!h.high_nibble);
        assert_eq!(h.cursor, 0);
        assert!(h.hex_digit('2'));
        assert_eq!(h.bytes[0], 0x42);
        assert!(h.high_nibble);
        assert_eq!(h.cursor, 1);
        // Low nibble edit of byte 1 keeps the caret on byte 1.
        assert!(h.hex_digit('c'));
        assert!(h.hex_digit('d'));
        assert_eq!(h.bytes[1], 0xCD);
        assert_eq!(h.cursor, 2);
        // Last byte: caret does not move past the end.
        h.hex_digit('1');
        h.hex_digit('2');
        assert_eq!(h.bytes[2], 0x12);
        assert_eq!(h.cursor, 2);
        assert!(h.dirty);
        // Non-hex characters are ignored.
        assert!(!h.hex_digit('z'));
        // Same value does not mark dirty again.
        let mut h2 = HexState::new(vec![0x10]);
        h2.dirty = false;
        assert!(!h2.hex_digit('1'));
        assert!(!h2.dirty);
    }

    #[test]
    fn cursor_movement_is_clamped() {
        let mut h = HexState::new(vec![0; 40]);
        h.set_cursor(20);
        h.high_nibble = false;
        h.move_cursor(-100);
        assert_eq!(h.cursor, 0);
        assert!(h.high_nibble);
        h.move_cursor(1000);
        assert_eq!(h.cursor, 39);
        assert_eq!(h.row_count(), 3);
        h.set_cursor(17);
        assert_eq!(h.cursor_row(), 1);
    }

    #[test]
    fn from_document_encodes_with_encoding_and_eol() {
        let doc = Document::from_text("h.txt", "AB\n");
        let h = HexState::from_document(&doc).unwrap();
        assert_eq!(h.bytes, b"AB\n".to_vec());
        let mut crlf = Document::from_text("h2.txt", "AB\n");
        crlf.eol = Eol::Crlf;
        crlf.encoding = Encoding::Utf8Bom;
        let h = HexState::from_document(&crlf).unwrap();
        assert_eq!(h.bytes, vec![0xEF, 0xBB, 0xBF, b'A', b'B', b'\r', b'\n']);
        // An empty document still exposes one (empty) row.
        let mut empty = HexState::new(Vec::new());
        assert_eq!(empty.row_count(), 1);
        assert!(!empty.hex_digit('a'));
    }

    #[test]
    fn set_byte_reports_changes() {
        let mut h = HexState::new(vec![1, 2, 3]);
        assert!(h.set_byte(1, 9));
        assert_eq!(h.bytes, vec![1, 9, 3]);
        assert!(!h.set_byte(1, 9));
        assert!(!h.set_byte(99, 9));
    }
}
