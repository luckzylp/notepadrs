//! The text editor canvas: virtualised line rendering, syntax colours, selection, caret,
//! line numbers, minimap and all keyboard / mouse editing interactions.

pub mod hex;

use crate::core::document::{CaseMode, Document};
use crate::core::fold::FoldInfo;
use crate::core::ops::EditorOp;
use crate::core::search::Match;
use crate::core::settings::RendererKind;
use crate::core::syntax::{HighlightCache, MAX_HIGHLIGHT_LINES, SyntaxManager};
use crate::core::theme::Palette;
use egui::text::{ByteIndex, LayoutJob, LayoutSection};
use egui::{
    Align2, Color32, CursorIcon, Event, FontId, Galley, Key, Modifiers, Painter, Pos2, Rect, Sense,
    Stroke, TextFormat, Ui, pos2, vec2,
};
use std::sync::Arc;
use std::time::Duration;

const GUTTER_PAD_LEFT: f32 = 14.0;
const GUTTER_PAD_RIGHT: f32 = 14.0;
const TEXT_PAD_X: f32 = 12.0;
const LINE_GAP: f32 = 3.0;
const MINIMAP_W: f32 = 84.0;
const SCROLLBAR_W: f32 = 9.0;
const HSCROLLBAR_H: f32 = 9.0;
const BLINK_PERIOD: f64 = 1.06;
const BLINK_ON: f64 = 0.62;

/// Stable widget id of the editor canvas (owns keyboard focus while editing).
pub fn editor_canvas_id() -> egui::Id {
    egui::Id::new("rs_editor_canvas")
}

/// Everything the editor canvas needs to know about the current appearance/settings.
pub struct EditorEnv<'a> {
    pub palette: &'a Palette,
    pub font_size: f32,
    pub word_wrap: bool,
    pub show_whitespace: bool,
    pub show_minimap: bool,
    pub highlight_current_line: bool,
    pub tab_width: usize,
    pub insert_spaces: bool,
    pub auto_indent: bool,
    pub language: &'a str,
    pub syntect_theme: &'a str,
    pub disable_syntax: bool,
    pub find: Option<FindPaint<'a>>,
    pub renderer: RendererKind,
    /// False when a modal/overlay is open or a text field had keyboard focus at frame start.
    pub keyboard_enabled: bool,
    /// Bookmarked line numbers (0-based) drawn as markers in the gutter.
    pub bookmarks: &'a [usize],
    /// Code-fold ranges / collapsed headers (indentation based).
    pub folds: &'a FoldInfo,
    /// Coloured text ranges produced by the Style Token format markers.
    pub markers: &'a [crate::core::fmt::ColoredSpan],
}

pub struct FindPaint<'a> {
    pub matches: &'a [Match],
    pub current: Option<usize>,
}

impl EditorEnv<'_> {
    fn highlight_enabled(&self, line: usize) -> bool {
        !self.disable_syntax && line < MAX_HIGHLIGHT_LINES
    }

    fn mono(&self) -> FontId {
        FontId::new(self.font_size, egui::FontFamily::Monospace)
    }
}

struct LayoutKey {
    wrap: bool,
    wrap_width_bits: u32,
    font_bits: u32,
}

impl LayoutKey {
    fn new(wrap: bool, wrap_width: f32, font_size: f32) -> Self {
        Self {
            wrap,
            wrap_width_bits: wrap_width.max(0.0).to_bits(),
            font_bits: font_size.to_bits(),
        }
    }
    fn matches(&self, other: &Self) -> bool {
        self.wrap == other.wrap
            && self.wrap_width_bits == other.wrap_width_bits
            && self.font_bits == other.font_bits
    }
}

/// Cache for wrapped line heights and measured galleys.
struct LayoutCache {
    key: Option<LayoutKey>,
    version: u64,
    epoch: u64,
    applied_edits: usize,
    heights: Vec<f32>,
    /// Cumulative tops; `tops.len() == heights.len() + 1`, `tops[0] == 0`.
    tops: Vec<f32>,
    galleys: Vec<Arc<Galley>>,
}

impl Default for LayoutCache {
    fn default() -> Self {
        Self {
            key: None,
            version: 0,
            epoch: 0,
            applied_edits: 0,
            heights: Vec::new(),
            tops: vec![0.0],
            galleys: Vec::new(),
        }
    }
}

impl LayoutCache {
    fn clear(&mut self) {
        self.heights.clear();
        self.tops.clear();
        self.tops.push(0.0);
        self.galleys.clear();
    }

    fn sync(&mut self, doc: &Document, key: LayoutKey) {
        let changed = !matches!(&self.key, Some(k) if k.matches(&key));
        if changed {
            self.key = Some(key);
            self.clear();
            self.version = doc.version;
            self.epoch = doc.edit_epoch;
            self.applied_edits = doc.edit_log.len();
            return;
        }
        if self.version != doc.version {
            let n = doc.len_lines();
            if n < self.heights.len() {
                self.heights.truncate(n);
                self.tops.truncate(n + 1);
                self.galleys.truncate(n);
            }
            let from = doc
                .earliest_dirty_line_since(self.epoch, self.applied_edits)
                .map(|line| line.min(self.heights.len()))
                .unwrap_or(0);
            self.heights.truncate(from);
            self.tops.truncate(from + 1);
            self.galleys.truncate(from);
            self.version = doc.version;
            self.epoch = doc.edit_epoch;
            self.applied_edits = doc.edit_log.len();
        }
    }

    fn total_height(&self, n_lines: usize, line_h: f32) -> f32 {
        if self.heights.len() >= n_lines {
            *self.tops.last().unwrap_or(&0.0)
        } else if self.heights.is_empty() {
            n_lines as f32 * line_h
        } else {
            let avg = *self.tops.last().unwrap_or(&0.0) / self.heights.len() as f32;
            avg * n_lines as f32
        }
    }

    /// Index of the first line whose bottom is below `y`.
    fn line_at_y(&self, y: f32) -> usize {
        let idx = self.tops.partition_point(|t| *t <= y);
        idx.saturating_sub(1)
            .min(self.heights.len().saturating_sub(1))
    }
}

struct VisibleLine {
    line: usize,
    /// Screen y of the top of the line slot.
    slot_y: f32,
    slot_h: f32,
    /// Screen y of the galley origin.
    text_y: f32,
    galley: Arc<Galley>,
}

/// Persistent per-document view state.
pub struct EditorView {
    pub scroll_y: f32,
    pub scroll_x: f32,
    blink_epoch: f64,
    last_click: Option<(f64, Pos2, u8)>,
    drag_anchor: Option<usize>,
    pub scroll_to_cursor: bool,
    layout: LayoutCache,
    pub highlights: HighlightCache,
    scrollbar_drag: bool,
    /// Vertical offset of the pointer inside the scrollbar thumb while dragging it.
    scrollbar_grab: Option<f32>,
    hscrollbar_drag: bool,
    minimap_drag: bool,
    drag_block: bool,
    drag_seed: Option<(usize, usize)>,
    last_drag: Option<usize>,
    pub last_visible_lines: usize,
    pub last_rect: Rect,
    // Layout metrics of the last painted frame (used for hit-testing and tests).
    pub last_gutter_w: f32,
    pub last_text_x0: f32,
    pub last_row_h: f32,
    pub last_line_h: f32,
    pub last_char_w: f32,
}

impl Default for EditorView {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorView {
    pub fn new() -> Self {
        Self {
            scroll_y: 0.0,
            scroll_x: 0.0,
            blink_epoch: 0.0,
            last_click: None,
            drag_anchor: None,
            scroll_to_cursor: false,
            layout: LayoutCache::default(),
            highlights: HighlightCache::new(),
            scrollbar_drag: false,
            scrollbar_grab: None,
            hscrollbar_drag: false,
            minimap_drag: false,
            drag_block: false,
            drag_seed: None,
            last_drag: None,
            last_visible_lines: 0,
            last_rect: Rect::NOTHING,
            last_gutter_w: 0.0,
            last_text_x0: 0.0,
            last_row_h: 16.0,
            last_line_h: 19.0,
            last_char_w: 8.0,
        }
    }

    /// Ask the next frame to scroll so the caret is visible.
    pub fn reveal_cursor(&mut self) {
        self.scroll_to_cursor = true;
    }

    /// Reset view caches (e.g. after changing language).
    pub fn invalidate(&mut self) {
        self.layout.key = None;
        self.highlights.reset();
    }

    fn touch_blink(&mut self, time: f64) {
        self.blink_epoch = time;
    }
}

// ---------------------------------------------------------------------------
// Galley helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct CaretGeom {
    x: f32,
    y: f32,
    height: f32,
}

/// Position of a caret placed before `char_idx` inside `galley` (in galley-local coords).
fn caret_geom(galley: &Galley, char_idx: usize, fallback_h: f32) -> CaretGeom {
    let mut row_start = 0usize;
    let mut last: Option<CaretGeom> = None;
    for placed in &galley.rows {
        let glyphs = &placed.row.glyphs;
        let n = glyphs.len();
        let y = placed.pos.y;
        let h = placed.row.height().max(1.0);
        if char_idx < row_start + n {
            let g = &glyphs[char_idx - row_start];
            return CaretGeom {
                x: placed.pos.x + g.pos.x,
                y,
                height: h,
            };
        }
        let end_x = placed.pos.x + placed.row.size.x;
        last = Some(CaretGeom {
            x: end_x,
            y,
            height: h,
        });
        row_start += n;
    }
    last.unwrap_or(CaretGeom {
        x: 0.0,
        y: 0.0,
        height: fallback_h,
    })
}

/// x coordinate of a char boundary within a specific row.
fn x_in_row(placed: &egui::epaint::text::PlacedRow, row_start: usize, char_idx: usize) -> f32 {
    let glyphs = &placed.row.glyphs;
    if char_idx >= row_start + glyphs.len() {
        placed.pos.x + placed.row.size.x
    } else if char_idx <= row_start {
        placed.pos.x
    } else {
        placed.pos.x + glyphs[char_idx - row_start].pos.x
    }
}

/// Map a point in galley-local coordinates to a char index.
fn index_from_local_pos(galley: &Galley, pos: egui::Vec2, fallback_h: f32) -> usize {
    if galley.rows.is_empty() {
        return 0;
    }
    let mut row_start = 0usize;
    for (ri, placed) in galley.rows.iter().enumerate() {
        let glyphs = &placed.row.glyphs;
        let n = glyphs.len();
        let y0 = placed.pos.y;
        let y1 = y0 + placed.row.height().max(fallback_h).max(1.0);
        let is_last = ri + 1 == galley.rows.len();
        if pos.y < y1 || is_last {
            for (k, g) in glyphs.iter().enumerate() {
                let gx0 = placed.pos.x + g.pos.x;
                let gx1 = gx0 + g.advance_width;
                if pos.x < gx0 + (gx1 - gx0) * 0.5 {
                    return row_start + k;
                }
            }
            return row_start + n;
        }
        row_start += n;
    }
    row_start
}

/// Paint a simple char range highlight (no newline) inside a galley.
fn paint_char_range(
    painter: &Painter,
    origin: Pos2,
    galley: &Galley,
    start: usize,
    end: usize,
    color: Color32,
    radius: f32,
) {
    if start >= end {
        return;
    }
    let mut row_start = 0usize;
    for placed in &galley.rows {
        let n = placed.row.glyphs.len();
        let row_end = row_start + n;
        let a = start.max(row_start);
        let b = end.min(row_end);
        if a < b {
            let x0 = origin.x + x_in_row(placed, row_start, a);
            let x1 = origin.x + x_in_row(placed, row_start, b);
            let y0 = origin.y + placed.pos.y;
            let h = placed.row.height().max(1.0);
            painter.rect_filled(
                Rect::from_min_max(pos2(x0, y0), pos2(x1.max(x0 + 1.0), y0 + h)),
                radius,
                color,
            );
        }
        row_start = row_end;
    }
}

/// Horizontal span `(x0, x1)` of the per-caret selections for a multi-caret
/// (column-style) selection band, in screen coordinates.
fn multi_selection_band(
    visible: &[VisibleLine],
    text_x0: f32,
    doc: &Document,
    selections: &[(usize, usize)],
    row_h: f32,
) -> (f32, f32) {
    let mut x0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    for vl in visible {
        let ls = doc.line_start(vl.line);
        let line_chars = doc.line_chars(vl.line);
        let le = doc.line_end_with_newline(vl.line);
        for &(s, e) in selections {
            if e > ls && s < le {
                let local_s = s.saturating_sub(ls).min(line_chars);
                let local_e = e.saturating_sub(ls).min(line_chars);
                let a = text_x0 + caret_geom(&vl.galley, local_s, row_h).x;
                let b = text_x0 + caret_geom(&vl.galley, local_e, row_h).x;
                x0 = x0.min(a);
                x1 = x1.max(b);
            }
        }
    }
    if x0.is_finite() && x1.is_finite() && x1 > x0 {
        (x0, x1)
    } else {
        (0.0, 0.0)
    }
}

/// Paint one rectangle spanning the visible rows `first_line..=last_line` of a
/// multi-caret selection band. Rows are filled edge to edge (no per-line gaps) so
/// the selected lines form a single continuous region.
#[allow(clippy::too_many_arguments)]
fn paint_selection_band(
    painter: &Painter,
    visible: &[VisibleLine],
    first_line: usize,
    last_line: usize,
    x0: f32,
    x1: f32,
    view_bottom: f32,
    color: Color32,
) {
    let vls: Vec<&VisibleLine> = visible
        .iter()
        .filter(|vl| vl.line >= first_line && vl.line <= last_line)
        .collect();
    if vls.is_empty() || x1 <= x0 {
        return;
    }
    let top = vls[0].slot_y;
    let bottom = (vls[vls.len() - 1].slot_y + vls[vls.len() - 1].slot_h).min(view_bottom);
    if bottom > top {
        painter.rect_filled(
            Rect::from_min_max(pos2(x0, top), pos2(x1, bottom)),
            0.0,
            color,
        );
    }
}

/// How a selection row's fill extends vertically so consecutive selected lines
/// join into one continuous region (Zed / VS Code style) instead of separate
/// strips with dark gaps between them.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RowExtend {
    top: bool,
    bottom: bool,
}

/// Paint a selection portion inside one line's galley.
#[allow(clippy::too_many_arguments)]
fn paint_selection_range(
    painter: &Painter,
    origin: Pos2,
    galley: &Galley,
    local_start: usize,
    local_end: usize,
    extends_newline: bool,
    line_chars: usize,
    right_edge_x: f32,
    color: Color32,
    fallback_h: f32,
    extend: RowExtend,
) {
    if local_start > line_chars && !extends_newline {
        return;
    }
    let end_clamped = local_end.min(line_chars);
    if galley.rows.is_empty() {
        if local_start < line_chars || extends_newline {
            let x0 = origin.x;
            let x1 = if extends_newline || end_clamped >= line_chars {
                right_edge_x
            } else {
                origin.x + (end_clamped.saturating_sub(local_start)) as f32 * 7.0
            };
            let y0 = origin.y;
            let top = if extend.top { y0 - LINE_GAP * 0.5 } else { y0 };
            let bottom = y0 + fallback_h + if extend.bottom { LINE_GAP * 0.5 } else { 0.0 };
            painter.rect_filled(
                Rect::from_min_max(pos2(x0, top), pos2(x1, bottom)),
                0.0,
                color,
            );
        }
        return;
    }
    let rows_len = galley.rows.len();
    let mut row_start = 0usize;
    for (ri, placed) in galley.rows.iter().enumerate() {
        let n = placed.row.glyphs.len();
        let row_end = row_start + n;
        let is_last = ri + 1 == rows_len;
        let y0 = origin.y + placed.pos.y;
        let h = placed.row.height().max(1.0);
        let a = local_start.max(row_start);
        let b = end_clamped.min(row_end);
        let continues =
            local_end > row_end || (is_last && extends_newline && local_start <= line_chars);
        if a < b
            || (a == b
                && continues
                && local_start <= row_end
                && end_clamped >= row_end
                && row_end > row_start)
        {
            let x0 = origin.x + x_in_row(placed, row_start, a);
            let mut x1 = origin.x + x_in_row(placed, row_start, b.max(a));
            // A selection that continues past this row fills the remaining row width.
            if (local_end > row_end && !is_last)
                || (is_last && extends_newline && end_clamped >= line_chars && x1 < right_edge_x)
            {
                x1 = right_edge_x;
            }
            if x1 > x0 {
                let top = if ri == 0 && extend.top {
                    y0 - LINE_GAP * 0.5
                } else {
                    y0
                };
                let bottom = if is_last && extend.bottom {
                    y0 + h + LINE_GAP * 0.5
                } else {
                    y0 + h
                };
                painter.rect_filled(
                    Rect::from_min_max(pos2(x0, top), pos2(x1, bottom)),
                    0.0,
                    color,
                );
            }
        }
        row_start = row_end;
    }
    // Trailing newline highlight when selection starts exactly at line end.
    if extends_newline && local_start >= line_chars {
        if let Some(placed) = galley.rows.last() {
            let y0 = origin.y + placed.pos.y;
            let h = placed.row.height().max(1.0);
            let last_start = line_chars.saturating_sub(placed.row.glyphs.len());
            let x0 = origin.x + x_in_row(placed, last_start, line_chars);
            if right_edge_x > x0 {
                let top = if extend.top { y0 - LINE_GAP * 0.5 } else { y0 };
                let bottom = if extend.bottom {
                    y0 + h + LINE_GAP * 0.5
                } else {
                    y0 + h
                };
                painter.rect_filled(
                    Rect::from_min_max(pos2(x0, top), pos2(right_edge_x, bottom)),
                    0.0,
                    color,
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Galley construction
// ---------------------------------------------------------------------------

fn expand_ws_char(c: char) -> char {
    match c {
        ' ' => '·',
        '\t' => '→',
        other => other,
    }
}

fn push_section(
    sections: &mut Vec<LayoutSection>,
    text: &mut String,
    chunk: &str,
    color: Color32,
    font_id: &FontId,
    show_ws: bool,
) {
    if chunk.is_empty() {
        return;
    }
    let start = text.len();
    if show_ws {
        for ch in chunk.chars() {
            text.push(expand_ws_char(ch));
        }
    } else {
        text.push_str(chunk);
    }
    let end = text.len();
    if start == end {
        return;
    }
    sections.push(LayoutSection {
        leading_space: 0.0,
        byte_range: ByteIndex(start)..ByteIndex(end),
        format: TextFormat {
            font_id: font_id.clone(),
            color,
            ..Default::default()
        },
    });
}

/// Build the syntax-coloured layout for one line.
#[allow(clippy::too_many_arguments)]
fn build_galley(
    ui: &Ui,
    doc: &Document,
    highlights: &mut HighlightCache,
    mgr: &SyntaxManager,
    env: &EditorEnv<'_>,
    line: usize,
    wrap_width: f32,
) -> Arc<Galley> {
    let enabled = env.highlight_enabled(line);
    mgr.ensure_highlighted(
        doc,
        highlights,
        env.language,
        env.syntect_theme,
        line,
        enabled,
    );
    let text = doc.line_text(line);
    let mono = env.mono();
    let default_color = env.palette.text;
    let mut job = LayoutJob {
        break_on_newline: false,
        ..Default::default()
    };
    job.wrap.max_width = if wrap_width.is_finite() {
        wrap_width
    } else {
        f32::INFINITY
    };
    let mut out = String::new();
    let mut sections: Vec<LayoutSection> = Vec::new();
    let spans = if enabled {
        highlights.spans(line).unwrap_or(&[])
    } else {
        &[]
    };
    // The fast path (no Style Token markers on this line) reuses the syntax spans
    // directly; only lines that carry a colour marker build a per-char table.
    let line_start = doc.line_start(line);
    let char_count = text.chars().count();
    let marker_spans = marker_spans_for_line(env.markers, line_start, char_count);
    if marker_spans.is_empty() {
        if spans.is_empty() {
            push_section(
                &mut sections,
                &mut out,
                &text,
                default_color,
                &mono,
                env.show_whitespace,
            );
        } else {
            let mut covered = 0usize;
            for sp in spans {
                let s = sp.start.min(text.len());
                let e = sp.end.min(text.len());
                if s > covered {
                    push_section(
                        &mut sections,
                        &mut out,
                        &text[covered..s],
                        default_color,
                        &mono,
                        env.show_whitespace,
                    );
                }
                if e > s {
                    push_section(
                        &mut sections,
                        &mut out,
                        &text[s..e],
                        sp.color,
                        &mono,
                        env.show_whitespace,
                    );
                }
                covered = covered.max(e);
            }
            if covered < text.len() {
                push_section(
                    &mut sections,
                    &mut out,
                    &text[covered..],
                    default_color,
                    &mono,
                    env.show_whitespace,
                );
            }
        }
    } else {
        let colors = merge_colors(&text, spans, &marker_spans, default_color);
        // Emit one section per contiguous same-colour run.
        let mut run_start = 0usize;
        while run_start < colors.len() {
            let color = colors[run_start];
            let mut run_end = run_start + 1;
            while run_end < colors.len() && colors[run_end] == color {
                run_end += 1;
            }
            let byte_start = char_to_byte(&text, run_start);
            let byte_end = char_to_byte(&text, run_end);
            push_section(
                &mut sections,
                &mut out,
                &text[byte_start..byte_end],
                color,
                &mono,
                env.show_whitespace,
            );
            run_start = run_end;
        }
    }
    job.text = out;
    job.sections = sections;
    ui.painter().layout_job(job)
}

/// Convert a char index into a byte index in `s`.
fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

/// Build the per-char colour table for one line: syntax spans first, then the
/// Style Token marker colours override them.
fn merge_colors(
    text: &str,
    syntax: &[crate::core::syntax::HighlightSpan],
    markers: &[(usize, usize, Color32)],
    default_color: Color32,
) -> Vec<Color32> {
    let char_count = text.chars().count();
    let mut colors = vec![default_color; char_count];
    for sp in syntax {
        // Syntax highlight spans use byte offsets within the line.
        let s = byte_to_char(text, sp.start);
        let e = byte_to_char(text, sp.end).min(char_count);
        for c in colors.iter_mut().take(e).skip(s) {
            *c = sp.color;
        }
    }
    for &(s, e, color) in markers {
        for c in colors.iter_mut().take(e).skip(s) {
            *c = color;
        }
    }
    colors
}

/// Convert a byte index into a char index in `s`.
fn byte_to_char(s: &str, byte_idx: usize) -> usize {
    s.char_indices().take_while(|(b, _)| *b < byte_idx).count()
}

/// Byte range of the marker overlay for one line (absolute char offsets in the
/// document) -> colour. `line_start` is the line's first char index.
fn marker_spans_for_line(
    markers: &[crate::core::fmt::ColoredSpan],
    line_start: usize,
    line_len: usize,
) -> Vec<(usize, usize, Color32)> {
    let line_end = line_start + line_len;
    let mut out = Vec::new();
    for m in markers {
        if m.end <= line_start || m.start >= line_end {
            continue;
        }
        let s = m.start.saturating_sub(line_start);
        let e = m.end.min(line_end).saturating_sub(line_start);
        if e > s {
            out.push((s, e, m.color));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Main entry point
// ---------------------------------------------------------------------------

/// Return the foldable header line under a pointer position in the gutter icon's hit
/// area, mirroring the click target.
#[allow(clippy::too_many_arguments)]
fn fold_header_at(
    pos: Pos2,
    rect: Rect,
    gutter_w: f32,
    scroll_y: f32,
    line_h: f32,
    visible_total: usize,
    fold_mode: bool,
    folds: &FoldInfo,
    n_lines: usize,
) -> Option<usize> {
    if !rect.contains(pos) || visible_total == 0 {
        return None;
    }
    // Fold chevrons live in the right side of the gutter, to the right of the line number.
    let icon_left = rect.left() + gutter_w - GUTTER_PAD_RIGHT;
    if pos.x < icon_left || pos.x >= rect.left() + gutter_w {
        return None;
    }
    let row_f = (pos.y - rect.top() + scroll_y) / line_h;
    if row_f < 0.0 {
        return None;
    }
    let row = (row_f.floor() as usize).min(visible_total.saturating_sub(1));
    let line = if fold_mode {
        folds.line_at_row(row, n_lines)
    } else {
        row.min(n_lines.saturating_sub(1))
    };
    folds.is_header(line).then_some(line)
}

/// Draw and interact with the editor canvas. Fills the remaining space of `ui`.
pub fn show(
    ui: &mut Ui,
    doc: &Document,
    view: &mut EditorView,
    mgr: &SyntaxManager,
    env: &EditorEnv<'_>,
    ops: &mut Vec<EditorOp>,
) {
    let avail = ui.available_size();
    let (rect, _) = ui.allocate_exact_size(avail, Sense::hover());
    if rect.width() < 40.0 || rect.height() < 20.0 {
        return;
    }
    // The canvas is a focusable widget: it owns keyboard focus while editing and uses a
    // focus lock filter so Tab / arrow keys reach the editor instead of moving focus.
    let canvas_id = editor_canvas_id();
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
    let time = ui.input(|i| i.time);
    let palette = env.palette;
    let painter = ui.painter_at(rect);
    let mono = env.mono();
    let row_h = ui.fonts_mut(|f| f.row_height(&mono));
    let char_w = ui.fonts_mut(|f| f.glyph_width(&mono, '0')).max(1.0);
    let line_h = row_h + LINE_GAP;
    let n_lines = doc.len_lines();
    let n_chars = doc.len_chars();

    // Keyboard input reaches the editor only while the canvas owns focus, the window is
    // focused, and no overlay was active at frame start (so pressing Enter inside the
    // find field can never leak a newline into the document).
    let window_focused = ui.input(|i| i.focused);
    let keyboard_active = env.keyboard_enabled && has_focus && window_focused;

    // ---- geometry ----
    let digits = n_lines.to_string().len().max(3) as f32;
    let gutter_w = digits * char_w + GUTTER_PAD_LEFT + GUTTER_PAD_RIGHT;
    let minimap_w = if env.show_minimap && rect.width() > 760.0 {
        MINIMAP_W
    } else {
        0.0
    };
    let scrollbar_w = SCROLLBAR_W;
    // The bottom strip is reserved for the horizontal scrollbar so that its appearance
    // does not change the text viewport height.
    let view_h = (rect.height() - HSCROLLBAR_H).max(1.0);
    let view_bottom = rect.top() + view_h;
    let text_area_left = rect.left() + gutter_w;
    let text_area_right = rect.right() - minimap_w - scrollbar_w;
    let text_area_w = (text_area_right - text_area_left).max(40.0);
    let folds = env.folds;
    // Word wrap is suspended while folds are collapsed (hidden rows use row math).
    let wrap = env.word_wrap && !doc.is_large() && folds.collapsed.is_empty();
    let wrap_width = (text_area_w - 2.0 * TEXT_PAD_X).max(60.0);
    let text_x0_base = text_area_left + TEXT_PAD_X;
    let right_edge_x = text_area_right - 4.0;
    view.last_rect = rect;
    view.last_gutter_w = gutter_w;
    view.last_text_x0 = text_x0_base;
    view.last_row_h = row_h;
    view.last_line_h = line_h;
    view.last_char_w = char_w;
    let _ = window_focused;

    // ---- keyboard + clipboard input → EditorOps (applied by the engine thread) ----
    if keyboard_active {
        handle_keyboard(ui, doc, view, rect, line_h, ops);
    }

    // ---- mouse wheel scrolling ----
    let hovered = response.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
        let (delta, shift) = ui.input(|i| (i.smooth_scroll_delta, i.modifiers.shift));
        if delta != egui::Vec2::ZERO {
            if shift || delta.x.abs() > delta.y.abs() {
                view.scroll_x =
                    (view.scroll_x - if delta.x != 0.0 { delta.x } else { delta.y }).max(0.0);
            } else {
                view.scroll_y = (view.scroll_y - delta.y).max(0.0);
            }
        }
    }

    // ---- layout sync ----
    let key = LayoutKey::new(wrap, wrap_width, env.font_size);
    let fold_mode = !folds.collapsed.is_empty();
    let visible_total = if fold_mode {
        folds.visible_rows(n_lines)
    } else {
        n_lines
    };
    // Zed-style affordance: the fold gutter icon shows a pointing hand, not the text caret.
    if hovered {
        if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
            if fold_header_at(
                pos,
                rect,
                gutter_w,
                view.scroll_y,
                line_h,
                visible_total,
                fold_mode,
                folds,
                n_lines,
            )
            .is_some()
            {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
        }
    }
    let total_h;
    if !wrap {
        total_h = visible_total.max(1) as f32 * line_h;
        view.scroll_y = view.scroll_y.clamp(0.0, (total_h - view_h).max(0.0));
        view.layout.sync(doc, key);
    } else {
        view.layout.sync(doc, key);
        // Extend measured lines until the viewport is covered (plus one line of overscan).
        let mut guard = 0usize;
        loop {
            let computed = view.layout.heights.len();
            let need_more = computed < n_lines
                && *view.layout.tops.last().unwrap_or(&0.0) < view.scroll_y + view_h + line_h;
            if !need_more || guard > 4000 {
                break;
            }
            guard += 1;
            let galley = build_galley(
                ui,
                doc,
                &mut view.highlights,
                mgr,
                env,
                computed,
                wrap_width,
            );
            let h = galley.size().y.max(row_h) + LINE_GAP;
            let top = *view.layout.tops.last().unwrap_or(&0.0);
            view.layout.heights.push(h);
            view.layout.tops.push(top + h);
            view.layout.galleys.push(galley);
        }
        total_h = view.layout.total_height(n_lines, line_h);
        view.scroll_y = view.scroll_y.clamp(0.0, (total_h - view_h).max(0.0));
    }

    // ---- collect visible lines ----
    let mut visible: Vec<VisibleLine> = Vec::new();
    if !wrap {
        let first =
            ((view.scroll_y / line_h).floor() as usize).min(visible_total.saturating_sub(1));
        let count = (view_h / line_h).ceil() as usize + 2;
        let last = (first + count).min(visible_total.saturating_sub(1));
        for row in first..=last {
            let line = if fold_mode {
                folds.line_at_row(row, n_lines)
            } else {
                row
            };
            if line >= n_lines {
                continue;
            }
            let galley = build_galley(ui, doc, &mut view.highlights, mgr, env, line, f32::INFINITY);
            let slot_y = rect.top() + row as f32 * line_h - view.scroll_y;
            let slot_h = line_h;
            let text_y = slot_y + LINE_GAP * 0.5;
            visible.push(VisibleLine {
                line,
                slot_y,
                slot_h,
                text_y,
                galley,
            });
        }
    } else {
        let layouts = &view.layout.galleys;
        if !layouts.is_empty() {
            let mut idx = view.layout.line_at_y(view.scroll_y);
            idx = idx.min(layouts.len().saturating_sub(1));
            loop {
                if idx >= layouts.len() {
                    break;
                }
                let top = view.layout.tops[idx];
                let h = view.layout.heights[idx];
                let slot_y = rect.top() + top - view.scroll_y;
                if slot_y > view_bottom {
                    break;
                }
                let galley = layouts[idx].clone();
                visible.push(VisibleLine {
                    line: idx,
                    slot_y,
                    slot_h: h,
                    text_y: slot_y + LINE_GAP * 0.5,
                    galley,
                });
                idx += 1;
                if idx >= n_lines {
                    break;
                }
            }
        }
    }
    view.last_visible_lines = visible.len();
    let mut content_w = if wrap {
        0.0
    } else {
        visible
            .iter()
            .map(|v| v.galley.size().x)
            .fold(0.0_f32, f32::max)
    };

    // ---- reveal caret if requested ----
    if view.scroll_to_cursor {
        let (cur_line, cur_col) = doc.line_col(doc.cursor);
        let cur_row = if fold_mode {
            folds.row_of_line(cur_line, n_lines)
        } else {
            cur_line
        };
        let (top, bottom) = if !wrap {
            (cur_row as f32 * line_h, (cur_row + 1) as f32 * line_h)
        } else if cur_line < view.layout.heights.len() {
            (view.layout.tops[cur_line], view.layout.tops[cur_line + 1])
        } else {
            (total_h - line_h, total_h)
        };
        if top < view.scroll_y {
            view.scroll_y = top;
        } else if bottom > view.scroll_y + view_h {
            view.scroll_y = bottom - view_h;
        }
        view.scroll_y = view.scroll_y.clamp(0.0, (total_h - view_h).max(0.0));
        if !wrap {
            let local_x = if let Some(vl) = visible.iter().find(|v| v.line == cur_line) {
                caret_geom(&vl.galley, cur_col, row_h).x
            } else {
                // The caret line may be outside the previously visible slice (e.g. after
                // Go To Line). Measure it once so horizontal reveal and scroll limits work.
                let galley = build_galley(
                    ui,
                    doc,
                    &mut view.highlights,
                    mgr,
                    env,
                    cur_line,
                    f32::INFINITY,
                );
                content_w = content_w.max(galley.size().x);
                caret_geom(&galley, cur_col, row_h).x
            };
            let x = text_x0_base + local_x;
            let left_limit = text_x0_base;
            let right_limit = text_area_right - 24.0;
            if x - view.scroll_x < left_limit + 8.0 {
                view.scroll_x = (x - left_limit - 8.0).max(0.0);
            } else if x - view.scroll_x > right_limit - 8.0 {
                view.scroll_x = (x - right_limit + 8.0).max(0.0);
            }
        }
        view.scroll_to_cursor = false;
    }
    // Total horizontal scroll range: text starts at `text_x0_base` and should be able to
    // scroll until the widest line's end plus a small right padding is visible.
    let text_view_w = (text_area_right - text_x0_base).max(1.0);
    let max_scroll_x = if wrap {
        0.0
    } else {
        (content_w + TEXT_PAD_X - text_view_w).max(0.0)
    };
    let hbar_visible = max_scroll_x > 0.5;
    let hscrollbar_rect = Rect::from_min_max(
        pos2(text_area_left, view_bottom),
        pos2(text_area_right, rect.bottom()),
    );
    if wrap {
        view.scroll_x = 0.0;
    } else {
        view.scroll_x = view.scroll_x.clamp(0.0, max_scroll_x);
    }
    let text_x0 = text_x0_base - view.scroll_x;

    // ---- mouse interaction (emits EditorOps; the engine mutates the document) ----
    if hovered || response.is_pointer_button_down_on() {
        if let Some(pos) = response.interact_pointer_pos() {
            let hit = |pos: Pos2| -> usize { hit_test(&visible, text_x0, pos, row_h, doc) };
            // The scrollbar / minimap columns and the horizontal scrollbar strip are
            // reserved for scrolling: presses there must never place the caret or
            // start a text selection.
            let in_text_surface = pos.x < text_area_right && pos.y < view_bottom;
            let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
            let secondary_pressed = ui.input(|i| i.pointer.secondary_pressed());
            if secondary_pressed && rect.contains(pos) && in_text_surface {
                // Right-clicking inside a selection keeps it (so Cut/Copy/Delete apply
                // to the selection); right-clicking elsewhere moves the caret there.
                ui.memory_mut(|m| m.request_focus(canvas_id));
                let idx0 = hit(pos).min(n_chars);
                let inside_selection = doc.active_block().is_some()
                    || doc
                        .all_selections()
                        .iter()
                        .any(|&(s, e)| idx0 >= s && idx0 <= e);
                if !inside_selection {
                    let (line, col) = doc.line_col(idx0);
                    ops.push(EditorOp::Click {
                        pos: idx0,
                        line,
                        col,
                        extend: false,
                        count: 1,
                        add_caret: false,
                        block: false,
                    });
                }
                view.touch_blink(time);
                view.scroll_to_cursor = false;
                ui.ctx().request_repaint();
            }
            if primary_pressed && rect.contains(pos) && in_text_surface {
                ui.memory_mut(|m| m.request_focus(canvas_id));
                let mut handled_fold = false;
                if let Some(line) = fold_header_at(
                    pos,
                    rect,
                    gutter_w,
                    view.scroll_y,
                    line_h,
                    visible_total,
                    fold_mode,
                    folds,
                    n_lines,
                ) {
                    ops.push(EditorOp::ToggleFold { line });
                    handled_fold = true;
                }
                if !handled_fold {
                    let mods = ui.input(|i| i.modifiers);
                    let idx0 = hit(pos).min(n_chars);
                    let (line, col) = doc.line_col(idx0);
                    if mods.alt && mods.shift && !mods.command {
                        // Shift+Alt+drag: rectangular column / block selection.
                        view.drag_anchor = None;
                        view.drag_block = true;
                        view.last_drag = Some(idx0);
                        view.drag_seed = Some((line, col));
                        ops.push(EditorOp::Click {
                            pos: idx0,
                            line,
                            col,
                            extend: false,
                            count: 1,
                            add_caret: false,
                            block: true,
                        });
                    } else if mods.command && !mods.alt {
                        // Ctrl+click: add a caret.
                        view.drag_anchor = None;
                        view.drag_block = false;
                        ops.push(EditorOp::Click {
                            pos: idx0,
                            line,
                            col,
                            extend: false,
                            count: 1,
                            add_caret: true,
                            block: false,
                        });
                    } else {
                        let shift = mods.shift;
                        let mut count: u8 = 1;
                        if let Some((t0, p0, c0)) = view.last_click {
                            if time - t0 < 0.42 && p0.distance(pos) < 6.0 {
                                count = (c0 + 1).min(3);
                            }
                        }
                        view.last_click = Some((time, pos, count));
                        view.drag_anchor = if count == 1 { Some(idx0) } else { None };
                        view.drag_block = false;
                        view.last_drag = Some(idx0);
                        ops.push(EditorOp::Click {
                            pos: idx0,
                            line,
                            col,
                            extend: shift && count == 1,
                            count,
                            add_caret: false,
                            block: false,
                        });
                    }
                    view.touch_blink(time);
                }
                view.scroll_to_cursor = false;
                ui.ctx().request_repaint();
            } else if ui.input(|i| i.pointer.primary_down())
                && (view.drag_anchor.is_some() || view.drag_block)
            {
                let mut idx = hit(pos).min(n_chars);
                if pos.y < rect.top() {
                    idx = 0;
                } else if pos.y > rect.bottom() {
                    idx = n_chars;
                }
                let (line, col) = doc.line_col(idx);
                let mods = ui.input(|i| i.modifiers);
                let want_block = mods.alt && mods.shift && !mods.command;
                if !view.drag_block && want_block {
                    // Zed-style: pressing Shift+Alt while the mouse is already
                    // down switches the current drag to column selection,
                    // keeping the press position as the fixed anchor corner.
                    if let Some(anchor_idx) = view.drag_anchor {
                        let (al, ac) = doc.line_col(anchor_idx);
                        view.drag_block = true;
                        view.drag_anchor = None;
                        view.last_drag = Some(idx);
                        ops.push(EditorOp::Click {
                            pos: anchor_idx,
                            line: al,
                            col: ac,
                            extend: false,
                            count: 1,
                            add_caret: false,
                            block: true,
                        });
                        ops.push(EditorOp::DragTo {
                            pos: idx,
                            line,
                            col,
                        });
                        view.touch_blink(time);
                    }
                } else if view.drag_block && view.last_drag != Some(idx) {
                    // Keep the block anchor from the initial click; only the moving
                    // corner follows the pointer.
                    let _ = view.drag_seed;
                    view.last_drag = Some(idx);
                    ops.push(EditorOp::DragTo {
                        pos: idx,
                        line,
                        col,
                    });
                    view.touch_blink(time);
                } else if !view.drag_block && view.last_drag != Some(idx) {
                    view.last_drag = Some(idx);
                    ops.push(EditorOp::DragTo {
                        pos: idx,
                        line,
                        col,
                    });
                    view.touch_blink(time);
                }
                if pos.y < rect.top() + 18.0 {
                    view.scroll_y = (view.scroll_y - line_h).max(0.0);
                } else if pos.y > view_bottom - 18.0 {
                    view.scroll_y = (view.scroll_y + line_h).min((total_h - view_h).max(0.0));
                }
                ui.ctx().request_repaint();
            }
        }
    }
    if ui.input(|i| i.pointer.primary_released()) {
        if view.drag_block {
            ops.push(EditorOp::CommitBlock);
        }
        view.drag_anchor = None;
        view.drag_block = false;
        view.last_drag = None;
        view.drag_seed = None;
    }

    // ---- context menu (secondary click) ----
    // Right-clicks on the scrollbars or minimap do not open the text menu.
    let menu_pos_in_text = ui
        .input(|i| i.pointer.interact_pos())
        .is_none_or(|pos| pos.x < text_area_right && pos.y < view_bottom);
    let menu_open = if response.secondary_clicked() {
        Some(egui::SetOpenCommand::Bool(menu_pos_in_text))
    } else if response.clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    egui::Popup::context_menu(&response)
        .open_memory(menu_open)
        .show(|ui| {
            ui.set_min_width(230.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            let has_sel = doc.has_any_selection() || doc.active_block().is_some();
            let can_undo = doc.can_undo();
            let can_redo = doc.can_redo();
            let clipboard = arboard::Clipboard::new()
                .and_then(|mut c| c.get_text())
                .ok()
                .filter(|t| !t.is_empty());

            if context_menu_item(ui, "Cut", "Ctrl+X", has_sel) {
                let text = doc.clipboard_text();
                if !text.is_empty() {
                    ui.ctx().copy_text(text);
                    ops.push(EditorOp::Cut);
                }
                ui.close();
            }
            if context_menu_item(ui, "Copy", "Ctrl+C", has_sel) {
                let text = doc.clipboard_text();
                if !text.is_empty() {
                    ui.ctx().copy_text(text);
                }
                ui.close();
            }
            if context_menu_item(ui, "Paste", "Ctrl+V", clipboard.is_some()) {
                ops.push(EditorOp::Paste);
                ui.close();
            }
            if context_menu_item(ui, "Delete", "Del", true) {
                ops.push(EditorOp::Delete);
                ui.close();
            }
            ui.separator();
            if context_menu_item(ui, "Undo", "Ctrl+Z", can_undo) {
                ops.push(EditorOp::Undo);
                ui.close();
            }
            if context_menu_item(ui, "Redo", "Ctrl+Y", can_redo) {
                ops.push(EditorOp::Redo);
                ui.close();
            }
            ui.separator();
            if context_menu_item(ui, "Select All", "Ctrl+A", true) {
                ops.push(EditorOp::SelectAll);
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
                    if context_menu_item(ui, label, "", true) {
                        ops.push(EditorOp::ChangeCase(mode));
                        ui.close();
                    }
                }
            });
            ui.menu_button("Style Tokens", |ui| {
                ui.set_min_width(230.0);
                ui.spacing_mut().button_padding = vec2(10.0, 5.0);
                for m in crate::core::fmt::BUILTIN_MARKERS {
                    let n = crate::core::fmt::slot_of(&m).unwrap_or(0);
                    if context_menu_item(ui, &format!("Style {n}: {}", m.label), "", has_sel) {
                        ops.push(EditorOp::StyleSelection {
                            open: m.open.to_string(),
                            close: m.close.to_string(),
                        });
                        ui.close();
                    }
                }
                ui.separator();
                for m in crate::core::fmt::BUILTIN_MARKERS {
                    let n = crate::core::fmt::slot_of(&m).unwrap_or(0);
                    if context_menu_item(ui, &format!("Clear {n}: {}", m.label), "", true) {
                        ops.push(EditorOp::ClearSelectionStyle {
                            open: m.open.to_string(),
                            close: m.close.to_string(),
                        });
                        ui.close();
                    }
                }
            });
        });

    // ---- minimap interaction ----
    let minimap_rect = if minimap_w > 0.0 {
        Rect::from_min_max(
            pos2(text_area_right + scrollbar_w, rect.top()),
            pos2(rect.right(), view_bottom),
        )
    } else {
        Rect::NOTHING
    };
    // Note: the scrollbar sits between text and minimap.
    let scrollbar_rect = Rect::from_min_max(
        pos2(text_area_right, rect.top()),
        pos2(text_area_right + scrollbar_w, view_bottom),
    );
    // Zed-style cursor: over the scrollbars show the default pointer instead of the
    // text caret. Keep it pinned while dragging even if the pointer leaves the track.
    let scrollbar_visible = total_h > view_h + 1.0;
    if view.scrollbar_drag || view.hscrollbar_drag {
        ui.ctx().set_cursor_icon(CursorIcon::Default);
    } else if (scrollbar_visible || hbar_visible) && hovered {
        if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
            if (scrollbar_visible && scrollbar_rect.contains(pos))
                || (hbar_visible && hscrollbar_rect.contains(pos))
            {
                ui.ctx().set_cursor_icon(CursorIcon::Default);
            }
        }
    }
    if minimap_w > 0.0 {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            let pressed = ui.input(|i| i.pointer.primary_pressed());
            let down = ui.input(|i| i.pointer.primary_down());
            if minimap_rect.contains(pos) && (down || pressed) {
                view.minimap_drag = true;
            }
        }
        if view.minimap_drag {
            let down = ui.input(|i| i.pointer.primary_down());
            if down {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    let inner = minimap_rect.shrink2(vec2(8.0, 8.0));
                    let frac = ((pos.y - inner.top()) / inner.height().max(1.0)).clamp(0.0, 1.0);
                    let target = frac * total_h - view_h * 0.5;
                    view.scroll_y = target.clamp(0.0, (total_h - view_h).max(0.0));
                    // Force a relayout on the next frame using the new scroll position.
                    ui.ctx().request_repaint();
                }
            } else {
                view.minimap_drag = false;
            }
        }
    }

    // ---- vertical scrollbar interaction ----
    {
        let pressed = ui.input(|i| i.pointer.primary_pressed());
        let down = ui.input(|i| i.pointer.primary_down());
        if pressed {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if scrollbar_visible && scrollbar_rect.contains(pos) {
                    let (track, thumb) =
                        scrollbar_geometry(scrollbar_rect, total_h, view_h, view.scroll_y);
                    view.scrollbar_drag = true;
                    // Grabbing the thumb keeps the pointer's offset inside it; clicking
                    // the empty track centres the viewport on the pointer.
                    view.scrollbar_grab = thumb.contains(pos).then_some(pos.y - thumb.top());
                    if view.scrollbar_grab.is_none() {
                        let max_scroll = (total_h - view_h).max(0.0);
                        let frac =
                            ((pos.y - track.top()) / track.height().max(1.0)).clamp(0.0, 1.0);
                        view.scroll_y = (frac * total_h - view_h * 0.5).clamp(0.0, max_scroll);
                    }
                    // Dragging the scrollbar must not extend a text selection drag.
                    view.drag_anchor = None;
                    view.drag_block = false;
                    view.last_drag = None;
                    view.drag_seed = None;
                    ui.ctx().request_repaint();
                }
            }
        }
        if view.scrollbar_drag {
            if down {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    let max_scroll = (total_h - view_h).max(0.0);
                    let (track, thumb) =
                        scrollbar_geometry(scrollbar_rect, total_h, view_h, view.scroll_y);
                    if let Some(grab) = view.scrollbar_grab {
                        let travel = (track.height() - thumb.height()).max(1.0);
                        let t = ((pos.y - grab - track.top()) / travel).clamp(0.0, 1.0);
                        view.scroll_y = t * max_scroll;
                    } else {
                        let frac =
                            ((pos.y - track.top()) / track.height().max(1.0)).clamp(0.0, 1.0);
                        view.scroll_y = (frac * total_h - view_h * 0.5).clamp(0.0, max_scroll);
                    }
                    ui.ctx().request_repaint();
                }
            } else {
                view.scrollbar_drag = false;
                view.scrollbar_grab = None;
            }
        }
    }

    // ---- horizontal scrollbar interaction ----
    if hbar_visible {
        let pressed = ui.input(|i| i.pointer.primary_pressed());
        let down = ui.input(|i| i.pointer.primary_down());
        if pressed {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if hscrollbar_rect.contains(pos) {
                    view.hscrollbar_drag = true;
                }
            }
        }
        if view.hscrollbar_drag {
            if down {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    let track_left = hscrollbar_rect.left() + 2.0;
                    let track_w = (hscrollbar_rect.width() - 4.0).max(1.0);
                    let frac = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
                    let total_w = text_area_w + max_scroll_x;
                    view.scroll_x = (frac * total_w - text_area_w * 0.5).clamp(0.0, max_scroll_x);
                    ui.ctx().request_repaint();
                }
            } else {
                view.hscrollbar_drag = false;
            }
        }
    }

    // ---- painting ----
    painter.rect_filled(rect, 0.0, palette.editor_bg);

    // Gutter background.
    let gutter_rect = Rect::from_min_max(rect.min, pos2(rect.left() + gutter_w, rect.bottom()));
    painter.rect_filled(gutter_rect, 0.0, palette.gutter_bg);
    painter.rect_filled(
        Rect::from_min_max(
            pos2(gutter_rect.right() - 1.0, rect.top()),
            pos2(gutter_rect.right(), rect.bottom()),
        ),
        0.0,
        palette.gutter_border,
    );

    let selections = doc.all_selections();
    let has_selection = !selections.is_empty();
    let block_sel = doc.active_block();
    let sel_color = if keyboard_active {
        palette.selection
    } else {
        palette.selection_inactive
    };
    let caret_line = doc.line_col(doc.cursor).0;

    // Text clip region: exclude gutter, minimap and scrollbar.
    let text_clip = Rect::from_min_max(
        pos2(text_area_left + 1.0, rect.top()),
        pos2(text_area_right, view_bottom),
    );
    let text_painter = ui.painter_at(text_clip);

    // Current line highlight.
    if env.highlight_current_line {
        for vl in &visible {
            if vl.line == caret_line {
                let r = Rect::from_min_max(
                    pos2(text_area_left + 1.0, vl.slot_y),
                    pos2(text_area_right, vl.slot_y + vl.slot_h),
                );
                text_painter.rect_filled(r, 0.0, palette.current_line);
            }
        }
    }

    // Selection + find highlights.
    for vl in &visible {
        let ls = doc.line_start(vl.line);
        let line_chars = doc.line_chars(vl.line);
        let origin = pos2(text_x0, vl.text_y);
        let le_with_nl = doc.line_end_with_newline(vl.line);
        for &(s, e) in &selections {
            if e > ls && s < le_with_nl {
                let local_s = s.saturating_sub(ls).min(line_chars);
                let local_e_raw = e.saturating_sub(ls);
                let extends_nl = local_e_raw > line_chars;
                let local_e = local_e_raw.min(line_chars);
                // A row that is part of a multi-line selection extends into the
                // line gap on the side where the selection continues, so
                // consecutive selected lines form one continuous block.
                let extend = RowExtend {
                    top: s < ls,
                    bottom: e > le_with_nl,
                };
                // For wrapped rows the fill can use the galley's right edge; for unwrapped
                // mode it may extend to the edge of the text area.
                paint_selection_range(
                    &text_painter,
                    origin,
                    &vl.galley,
                    local_s,
                    local_e,
                    extends_nl,
                    line_chars,
                    right_edge_x,
                    sel_color,
                    row_h,
                    extend,
                );
            }
        }
        // Multi-caret (column-style) selections: paint one rectangle per contiguous
        // run of covered rows so the region reads as a single continuous selection
        // (Zed / VS Code style) instead of one translucent strip per line.
        if selections.len() > 1 && !visible.is_empty() {
            let (band_x0, band_x1) =
                multi_selection_band(&visible, text_x0, doc, &selections, row_h);
            if band_x1 > band_x0 {
                let mut run: Option<(usize, usize)> = None;
                for vl in &visible {
                    let ls = doc.line_start(vl.line);
                    let le = doc.line_end_with_newline(vl.line);
                    let covered = selections.iter().any(|&(s, e)| e > ls && s < le);
                    match (covered, run) {
                        (true, Some((first, last))) if vl.line == last + 1 => {
                            run = Some((first, vl.line));
                        }
                        (true, _) => {
                            if let Some((first, last)) = run.take() {
                                paint_selection_band(
                                    &text_painter,
                                    &visible,
                                    first,
                                    last,
                                    band_x0,
                                    band_x1,
                                    view_bottom,
                                    sel_color,
                                );
                            }
                            run = Some((vl.line, vl.line));
                        }
                        (false, Some((first, last))) => {
                            paint_selection_band(
                                &text_painter,
                                &visible,
                                first,
                                last,
                                band_x0,
                                band_x1,
                                view_bottom,
                                sel_color,
                            );
                            run = None;
                        }
                        (false, None) => {}
                    }
                }
                if let Some((first, last)) = run {
                    paint_selection_band(
                        &text_painter,
                        &visible,
                        first,
                        last,
                        band_x0,
                        band_x1,
                        view_bottom,
                        sel_color,
                    );
                }
            }
        }
        if let Some(b) = block_sel {
            let (l0, c0, l1, c1) = b.normalized();
            if vl.line >= l0 && vl.line <= l1 {
                // Zed / VS Code style: the rectangular block is painted as one
                // region — every covered row fills from the block's left column to
                // its right edge, and the fills also span the line gap so the rows
                // join into a single continuous rectangle instead of separate
                // per-line strips.
                let x0 = text_x0 + caret_geom(&vl.galley, c0, row_h).x;
                let mut x1 = text_x0 + caret_geom(&vl.galley, c1, row_h).x;
                if c1 <= c0 {
                    x1 = x0 + char_w.min(8.0);
                }
                let x0 = x0.max(text_area_left + 1.0);
                let x1 = x1.min(right_edge_x + char_w).max(x0 + 1.0);
                let top = if vl.line > l0 {
                    vl.slot_y - LINE_GAP * 0.5
                } else {
                    vl.slot_y
                };
                let bottom = if vl.line < l1 {
                    vl.slot_y + vl.slot_h + LINE_GAP * 0.5
                } else {
                    vl.slot_y + vl.slot_h
                };
                if x1 > x0 {
                    text_painter.rect_filled(
                        Rect::from_min_max(pos2(x0, top), pos2(x1, bottom.min(view_bottom))),
                        0.0,
                        sel_color,
                    );
                }
            }
        }
        if let Some(find) = &env.find {
            let le = doc.line_end(vl.line);
            // First match with end > ls.
            let start_idx = find.matches.partition_point(|m| m.end <= ls);
            let mut i = start_idx;
            while i < find.matches.len() {
                let m = &find.matches[i];
                if m.start >= le {
                    break;
                }
                if m.start >= ls && m.end <= le {
                    let a = m.start - ls;
                    let b = m.end - ls;
                    let color = if find.current == Some(i) {
                        palette.find_current
                    } else {
                        palette.find_match
                    };
                    paint_char_range(&text_painter, origin, &vl.galley, a, b, color, 2.0);
                }
                i += 1;
            }
        }
    }

    // Text, end-of-line marks and line numbers.
    for vl in &visible {
        let origin = pos2(text_x0, vl.text_y);
        text_painter.galley(origin, vl.galley.clone(), palette.text);
        if env.show_whitespace {
            let x = origin.x + vl.galley.size().x + 3.0;
            if x < text_area_right - 6.0 {
                let y = vl.text_y + row_h * 0.5;
                text_painter.text(
                    pos2(x, y),
                    Align2::LEFT_CENTER,
                    "¶",
                    FontId::new(env.font_size * 0.95, egui::FontFamily::Monospace),
                    palette.whitespace,
                );
            }
        }
        // Line number.
        let is_active = vl.line == caret_line;
        // Bookmark marker: a small accent ribbon in the left gutter padding.
        if env.bookmarks.binary_search(&vl.line).is_ok() {
            let mark_h = (row_h * 0.86).min(line_h - 4.0).max(6.0);
            let mark = Rect::from_min_size(
                pos2(rect.left() + 5.0, vl.slot_y + (line_h - mark_h) * 0.5),
                vec2(4.5, mark_h),
            );
            painter.rect_filled(mark, 2.0, palette.accent);
        }
        // Fold marker: triangle to the right of the line number, adjacent to the code.
        if let Some(_end) = folds.end_of(vl.line) {
            let cx = rect.left() + gutter_w - GUTTER_PAD_RIGHT * 0.5;
            let cy = vl.slot_y + line_h * 0.5;
            let color = if folds.is_collapsed(vl.line) {
                palette.accent
            } else {
                palette.text_dim
            };
            let pts = if folds.is_collapsed(vl.line) {
                vec![
                    pos2(cx - 3.2, cy - 3.0),
                    pos2(cx + 3.2, cy - 3.0),
                    pos2(cx, cy + 2.6),
                ]
            } else {
                vec![
                    pos2(cx - 3.2, cy - 2.2),
                    pos2(cx + 3.2, cy - 2.2),
                    pos2(cx, cy + 3.2),
                ]
            };
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        let color = if is_active {
            palette.gutter_fg_active
        } else {
            palette.gutter_fg
        };
        let y = vl.slot_y + line_h * 0.5;
        painter.text(
            pos2(gutter_rect.right() - GUTTER_PAD_RIGHT, y),
            Align2::RIGHT_CENTER,
            (vl.line + 1).to_string(),
            FontId::new(env.font_size * 0.86, egui::FontFamily::Monospace),
            color,
        );
    }

    // Caret.
    let caret_visible_line = visible.iter().find(|v| v.line == caret_line);
    if let Some(vl) = caret_visible_line {
        let local_col = doc.cursor.saturating_sub(doc.line_start(vl.line));
        let geom = caret_geom(&vl.galley, local_col, row_h);
        let phase = ((time - view.blink_epoch).rem_euclid(BLINK_PERIOD)).max(0.0);
        let on = phase < BLINK_ON || has_selection;
        let x = text_x0 + geom.x;
        let y0 = vl.text_y + geom.y;
        if on && x >= text_area_left && x <= text_area_right + 2.0 {
            let h = geom.height.max(row_h * 0.92);
            text_painter.rect_filled(
                Rect::from_min_max(pos2(x - 1.0, y0 + 1.0), pos2(x + 1.0, y0 + h)),
                1.0,
                palette.cursor,
            );
        }
        if keyboard_active {
            let delay = if phase < BLINK_ON {
                BLINK_ON - phase
            } else {
                BLINK_PERIOD - phase
            };
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(delay.clamp(0.02, 1.1)));
        }
    }

    // Tell egui-winit that the canvas owns text input while focused so the platform IME
    // (e.g. Chinese/Japanese/Korean input methods) is enabled and positioned at the caret.
    if keyboard_active {
        let cursor_rect = caret_visible_line
            .map(|vl| {
                let local_col = doc.cursor.saturating_sub(doc.line_start(vl.line));
                let geom = caret_geom(&vl.galley, local_col, row_h);
                let x = text_x0 + geom.x;
                let y = vl.text_y + geom.y;
                Rect::from_min_size(pos2(x, y), vec2(1.0, geom.height.max(row_h)))
            })
            .unwrap_or_else(|| Rect::from_min_size(rect.min, vec2(1.0, row_h)));
        let to_global = ui
            .ctx()
            .layer_transform_to_global(ui.layer_id())
            .unwrap_or_default();
        ui.output_mut(|o| {
            o.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect: to_global * rect,
                cursor_rect: to_global * cursor_rect,
                should_interrupt_composition: false,
            });
        });
    }

    // Extra carets (multi-caret editing, Ctrl+Click).
    if !doc.extra_carets.is_empty() {
        let phase = ((time - view.blink_epoch).rem_euclid(BLINK_PERIOD)).max(0.0);
        let on = phase < BLINK_ON;
        if on {
            for &pos in &doc.extra_carets {
                if pos > n_chars {
                    continue;
                }
                let cline = doc.line_col(pos).0;
                let Some(vl) = visible.iter().find(|v| v.line == cline) else {
                    continue;
                };
                let local_col = pos.saturating_sub(doc.line_start(vl.line));
                let geom = caret_geom(&vl.galley, local_col, row_h);
                let x = text_x0 + geom.x;
                if x >= text_area_left && x <= text_area_right + 2.0 {
                    let h = geom.height.max(row_h * 0.92);
                    text_painter.rect_filled(
                        Rect::from_min_max(
                            pos2(x - 1.0, vl.text_y + geom.y + 1.0),
                            pos2(x + 1.0, vl.text_y + geom.y + h),
                        ),
                        1.0,
                        palette.cursor,
                    );
                }
            }
        }
    }

    // Minimap.
    if minimap_w > 0.0 {
        paint_minimap(
            ui,
            minimap_rect,
            doc,
            view,
            palette,
            total_h,
            view_h,
            caret_line,
        );
    }

    // Vertical scrollbar.
    paint_scrollbar(ui, &painter, scrollbar_rect, view, total_h, view_h, palette);
    // Horizontal scrollbar (shown only when the widest visible line overflows the view).
    if hbar_visible {
        paint_hscrollbar(
            ui,
            hscrollbar_rect,
            view.scroll_x,
            max_scroll_x,
            text_area_w,
            view.hscrollbar_drag,
            palette,
        );
    }
}

fn hit_test(visible: &[VisibleLine], text_x0: f32, pos: Pos2, row_h: f32, doc: &Document) -> usize {
    if visible.is_empty() {
        return 0;
    }
    let mut chosen = visible.last().unwrap();
    for vl in visible {
        if pos.y < vl.slot_y + vl.slot_h {
            if pos.y >= vl.slot_y {
                chosen = vl;
            }
            break;
        }
    }
    if pos.y < visible[0].slot_y {
        chosen = &visible[0];
    }
    let local = vec2(pos.x - text_x0, (pos.y - chosen.text_y).max(0.0));
    let idx = index_from_local_pos(&chosen.galley, local, row_h);
    let line_start = doc.line_start(chosen.line);
    (line_start + idx.min(doc.line_chars(chosen.line))).min(doc.len_chars())
}

#[cfg(test)]
fn word_bounds_at(doc: &Document, pos: usize) -> (usize, usize) {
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

#[allow(clippy::too_many_arguments)]
fn paint_minimap(
    ui: &Ui,
    rect: Rect,
    doc: &Document,
    view: &mut EditorView,
    palette: &Palette,
    total_h: f32,
    view_h: f32,
    caret_line: usize,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, palette.minimap_bg);
    painter.rect_filled(
        Rect::from_min_max(rect.min, pos2(rect.left() + 1.0, rect.bottom())),
        0.0,
        palette.gutter_border,
    );
    let inner = rect.shrink2(vec2(8.0, 8.0));
    let n_lines = doc.len_lines();
    let rows = (inner.height() / 2.6).floor().max(1.0) as usize;
    let step = (n_lines as f32 / rows as f32).max(1.0);
    for k in 0..rows {
        let line = ((k as f32 * step) as usize).min(n_lines.saturating_sub(1));
        let len = doc.line_chars(line).min(160);
        if len == 0 {
            continue;
        }
        let bw = (len as f32 / 90.0 * inner.width()).clamp(2.0, inner.width());
        let y = inner.top() + k as f32 * 2.6;
        let alpha = if line == caret_line { 0.62 } else { 0.38 };
        let color = palette.minimap_line.gamma_multiply(alpha);
        painter.rect_filled(
            Rect::from_min_size(pos2(inner.left(), y), vec2(bw, 1.6)),
            0.7,
            color,
        );
    }
    if total_h > 0.0 {
        let frac0 = (view.scroll_y / total_h).clamp(0.0, 1.0);
        let frac1 = ((view.scroll_y + view_h) / total_h).clamp(0.0, 1.0);
        let y0 = inner.top() + frac0 * inner.height();
        let h = ((frac1 - frac0) * inner.height())
            .max(10.0)
            .min(inner.height());
        let vp = Rect::from_min_size(pos2(inner.left() - 3.0, y0), vec2(inner.width() + 6.0, h));
        painter.rect_filled(vp, 3.0, palette.minimap_viewport);
        painter.rect_stroke(
            vp,
            3.0,
            Stroke::new(1.0, palette.accent.gamma_multiply(0.25)),
            egui::StrokeKind::Inside,
        );
    }
    let _ = (view.scroll_y, view.scroll_x);
}

fn paint_scrollbar(
    ui: &Ui,
    _painter: &Painter,
    rect: Rect,
    view: &EditorView,
    total_h: f32,
    view_h: f32,
    palette: &Palette,
) {
    if total_h <= view_h + 1.0 {
        return;
    }
    let painter = ui.painter_at(rect);
    let (track, thumb) = scrollbar_geometry(rect, total_h, view_h, view.scroll_y);
    let hovered = ui.rect_contains_pointer(rect);
    let color = if hovered || view.scrollbar_drag {
        palette.scrollbar_hover
    } else {
        palette.scrollbar
    };
    painter.rect_filled(thumb, track.width() * 0.5, color);
}

/// Track and thumb rectangles of the vertical scrollbar for the current scroll position.
/// Shared by painting and hit testing so grabbing the thumb matches its drawn geometry.
fn scrollbar_geometry(rect: Rect, total_h: f32, view_h: f32, scroll_y: f32) -> (Rect, Rect) {
    let track = rect.shrink2(vec2(1.5, 2.0));
    let frac = (view_h / total_h.max(1.0)).clamp(0.03, 1.0);
    let thumb_h = (track.height() * frac).max(24.0).min(track.height());
    let max_scroll = (total_h - view_h).max(1.0);
    let t = (scroll_y / max_scroll).clamp(0.0, 1.0);
    let y = track.top() + t * (track.height() - thumb_h).max(0.0);
    (
        track,
        Rect::from_min_size(pos2(track.left(), y), vec2(track.width(), thumb_h)),
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_hscrollbar(
    ui: &Ui,
    rect: Rect,
    scroll_x: f32,
    max_scroll_x: f32,
    viewport_w: f32,
    dragging: bool,
    palette: &Palette,
) {
    if max_scroll_x <= 0.5 {
        return;
    }
    let painter = ui.painter_at(rect);
    let track = rect.shrink2(vec2(2.0, 1.5));
    if track.width() <= 1.0 || track.height() <= 0.5 {
        return;
    }
    let total_w = viewport_w + max_scroll_x;
    let frac = (viewport_w / total_w).clamp(0.03, 1.0);
    let thumb_w = (track.width() * frac).max(24.0).min(track.width());
    let t = (scroll_x / max_scroll_x).clamp(0.0, 1.0);
    let x = track.left() + t * (track.width() - thumb_w);
    let hovered = ui.rect_contains_pointer(rect);
    let color = if hovered || dragging {
        palette.scrollbar_hover
    } else {
        palette.scrollbar
    };
    painter.rect_filled(
        Rect::from_min_size(pos2(x, track.top()), vec2(thumb_w, track.height())),
        track.height() * 0.5,
        color,
    );
}

// ---------------------------------------------------------------------------
// Keyboard handling
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn handle_keyboard(
    ui: &Ui,
    doc: &Document,
    view: &mut EditorView,
    rect: Rect,
    line_h: f32,
    ops: &mut Vec<EditorOp>,
) {
    let time = ui.input(|i| i.time);
    let before = ops.len();
    let page_lines = ((rect.height() / line_h).floor() as isize - 2).max(1);
    let consume =
        |mods: Modifiers, key: Key| -> bool { ui.input_mut(|i| i.consume_key(mods, key)) };

    // ---- clipboard & text events ----
    let events = ui.input(|i| i.events.clone());
    for ev in events {
        match ev {
            Event::Copy => {
                let text = doc.clipboard_text();
                if !text.is_empty() {
                    ui.ctx().copy_text(text);
                }
            }
            Event::Cut => {
                let text = doc.clipboard_text();
                if !text.is_empty() {
                    ui.ctx().copy_text(text);
                }
                ops.push(EditorOp::Cut);
            }
            Event::Paste(text) => {
                if !text.is_empty() {
                    let normalized = crate::core::document::normalize_newlines(&text);
                    ops.push(EditorOp::InsertText(normalized));
                }
            }
            Event::Text(text) => {
                let filtered: String = text
                    .chars()
                    .filter(|c| !c.is_control() || *c == '\t')
                    .collect();
                if !filtered.is_empty() {
                    ops.push(EditorOp::InsertText(filtered));
                }
            }
            Event::Ime(egui::ImeEvent::Commit(text)) if !text.is_empty() => {
                let normalized = crate::core::document::normalize_newlines(&text);
                ops.push(EditorOp::InsertText(normalized));
            }
            _ => {}
        }
    }

    let none = Modifiers::NONE;
    let shift = Modifiers::SHIFT;
    let cmd = Modifiers::COMMAND;
    let cmd_shift = Modifiers::COMMAND | Modifiers::SHIFT;

    // ---- caret movement (specific modifiers first) ----
    if consume(cmd_shift, Key::ArrowLeft) {
        ops.push(EditorOp::MoveWord {
            dir: -1,
            extend: true,
        });
    } else if consume(cmd, Key::ArrowLeft) {
        ops.push(EditorOp::MoveWord {
            dir: -1,
            extend: false,
        });
    }
    if consume(shift, Key::ArrowLeft) {
        ops.push(EditorOp::MoveChar {
            dir: -1,
            extend: true,
        });
    } else if consume(none, Key::ArrowLeft) {
        ops.push(EditorOp::MoveChar {
            dir: -1,
            extend: false,
        });
    }

    if consume(cmd_shift, Key::ArrowRight) {
        ops.push(EditorOp::MoveWord {
            dir: 1,
            extend: true,
        });
    } else if consume(cmd, Key::ArrowRight) {
        ops.push(EditorOp::MoveWord {
            dir: 1,
            extend: false,
        });
    }
    if consume(shift, Key::ArrowRight) {
        ops.push(EditorOp::MoveChar {
            dir: 1,
            extend: true,
        });
    } else if consume(none, Key::ArrowRight) {
        ops.push(EditorOp::MoveChar {
            dir: 1,
            extend: false,
        });
    }

    if consume(shift, Key::ArrowUp) {
        ops.push(EditorOp::MoveVertical {
            delta: -1,
            extend: true,
        });
    } else if consume(none, Key::ArrowUp) {
        ops.push(EditorOp::MoveVertical {
            delta: -1,
            extend: false,
        });
    }
    if consume(shift, Key::ArrowDown) {
        ops.push(EditorOp::MoveVertical {
            delta: 1,
            extend: true,
        });
    } else if consume(none, Key::ArrowDown) {
        ops.push(EditorOp::MoveVertical {
            delta: 1,
            extend: false,
        });
    }
    if consume(shift, Key::PageUp) {
        ops.push(EditorOp::MoveVertical {
            delta: -page_lines as i32,
            extend: true,
        });
    } else if consume(none, Key::PageUp) {
        ops.push(EditorOp::MoveVertical {
            delta: -page_lines as i32,
            extend: false,
        });
    }
    if consume(shift, Key::PageDown) {
        ops.push(EditorOp::MoveVertical {
            delta: page_lines as i32,
            extend: true,
        });
    } else if consume(none, Key::PageDown) {
        ops.push(EditorOp::MoveVertical {
            delta: page_lines as i32,
            extend: false,
        });
    }

    for (mods, extend) in [
        (cmd_shift, true),
        (cmd, false),
        (shift, true),
        (none, false),
    ] {
        if consume(mods, Key::Home) {
            ops.push(EditorOp::Home {
                ctrl: mods.command,
                extend,
            });
        }
        if consume(mods, Key::End) {
            ops.push(EditorOp::End {
                ctrl: mods.command,
                extend,
            });
        }
    }

    // ---- editing keys ----
    if consume(none, Key::Enter) || consume(shift, Key::Enter) {
        ops.push(EditorOp::InsertNewline);
    } else if consume(none, Key::Backspace) {
        ops.push(EditorOp::Backspace);
    } else if consume(none, Key::Delete) {
        ops.push(EditorOp::Delete);
    } else if consume(shift, Key::Tab) {
        ops.push(EditorOp::Tab { outdent: true });
    } else if consume(none, Key::Tab) {
        ops.push(EditorOp::Tab { outdent: false });
    } else if consume(none, Key::Escape) {
        ops.push(EditorOp::Escape);
    }

    if ops.len() > before {
        view.touch_blink(time);
        view.scroll_to_cursor = true;
        ui.ctx().request_repaint();
    }
    let _ = (doc, rect, line_h, time);
}

fn context_menu_item(ui: &mut Ui, label: &str, shortcut: &str, enabled: bool) -> bool {
    let mut button = egui::Button::new(label);
    if !shortcut.is_empty() {
        button = button.shortcut_text(shortcut);
    }
    ui.add_enabled(enabled, button).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_colors_applies_marker_overrides_over_syntax() {
        let text = "let x = 1;";
        // Syntax span covering bytes 0..3 ("let") in one color.
        let syntax = [crate::core::syntax::HighlightSpan {
            start: 0,
            end: 3,
            color: Color32::from_rgb(1, 2, 3),
        }];
        // Marker on chars 4..5 ("x") with another color.
        let markers = [(4usize, 5usize, Color32::from_rgb(9, 8, 7))];
        let colors = merge_colors(text, &syntax, &markers, Color32::WHITE);
        assert_eq!(colors[0], Color32::from_rgb(1, 2, 3));
        assert_eq!(colors[4], Color32::from_rgb(9, 8, 7));
        assert_eq!(colors[3], Color32::WHITE);
        // A marker overriding a syntax-highlighted char wins.
        let markers2 = [(0usize, 2usize, Color32::from_rgb(4, 5, 6))];
        let colors2 = merge_colors(text, &syntax, &markers2, Color32::WHITE);
        assert_eq!(colors2[0], Color32::from_rgb(4, 5, 6));
        assert_eq!(colors2[2], Color32::from_rgb(1, 2, 3));
    }

    #[test]
    fn marker_spans_for_line_slices_document_offsets() {
        let m = crate::core::fmt::ColoredSpan {
            start: 10,
            end: 14,
            color: Color32::from_rgb(1, 2, 3),
        };
        // Line begins at 8, 6 chars long -> marker covers local chars 2..6.
        let spans = marker_spans_for_line(std::slice::from_ref(&m), 8, 6);
        assert_eq!(spans, vec![(2, 6, Color32::from_rgb(1, 2, 3))]);
        // Line begins after the marker -> nothing.
        assert!(marker_spans_for_line(&[m], 20, 5).is_empty());
    }

    use crate::core::theme::Palette;

    #[test]
    fn caret_geometry_matches_wrapped_rows() {
        // Build a galley via an egui frame in a headless context.
        let ctx = egui::Context::default();
        crate::core::fonts::install(&ctx);
        let mut galley_out: Option<Arc<Galley>> = None;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let mut job = LayoutJob::default();
            job.wrap.max_width = 100.0;
            job.text = "abcdefghij klmnop".to_string();
            job.sections.push(LayoutSection {
                leading_space: 0.0,
                byte_range: ByteIndex(0)..ByteIndex(job.text.len()),
                format: TextFormat {
                    font_id: FontId::new(14.0, egui::FontFamily::Monospace),
                    color: Color32::WHITE,
                    ..Default::default()
                },
            });
            galley_out = Some(ui.painter().layout_job(job));
        });
        out.textures_delta.clear();
        let galley = galley_out.unwrap();
        assert!(
            galley.rows.len() >= 2,
            "expected wrapped rows, got {}",
            galley.rows.len()
        );
        let g0 = caret_geom(&galley, 0, 16.0);
        let g1 = caret_geom(&galley, 1, 16.0);
        assert!(g1.x > g0.x);
        // First char of the second row should be at x == row origin.
        let second_row_start = galley.rows[0].row.glyphs.len();
        let g2 = caret_geom(&galley, second_row_start, 16.0);
        assert!((g2.y - galley.rows[1].pos.y).abs() < 0.01);
        // Hit testing round trip on the first row.
        let idx = index_from_local_pos(&galley, vec2(g1.x - 0.5, g1.y + 2.0), 16.0);
        assert_eq!(idx, 1);
    }

    #[test]
    fn word_bounds_selection() {
        let doc = Document::from_text("t", "hello big_world  foo.bar");
        let (a, b) = word_bounds_at(&doc, 8);
        assert_eq!((a, b), (6, 15));
        let (a, b) = word_bounds_at(&doc, 20);
        assert_eq!((a, b), (20, 21));
    }

    #[test]
    fn editor_view_defaults() {
        let view = EditorView::new();
        assert_eq!(view.scroll_y, 0.0);
        let _ = Palette::midnight();
        let _ = RendererKind::Cpu;
    }

    #[test]
    fn fold_gutter_hit_test_matches_visible_fold_headers() {
        let folds = crate::core::fold::FoldInfo {
            ranges: vec![(0, 3), (5, 7)],
            collapsed: vec![0],
            version: 1,
        };
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0));
        let gutter_w = 60.0;
        let icon_x = rect.left() + gutter_w - GUTTER_PAD_RIGHT * 0.5;
        let line_h = 20.0;
        let n_lines = 10;
        let visible_total = folds.visible_rows(n_lines);
        // Collapsed header 0 leaves line 4 as the next visible row, then header 5.
        assert_eq!(
            fold_header_at(
                pos2(icon_x, 10.0),
                rect,
                gutter_w,
                0.0,
                line_h,
                visible_total,
                true,
                &folds,
                n_lines
            ),
            Some(0)
        );
        assert_eq!(
            fold_header_at(
                pos2(icon_x, 30.0),
                rect,
                gutter_w,
                0.0,
                line_h,
                visible_total,
                true,
                &folds,
                n_lines
            ),
            None
        );
        assert_eq!(
            fold_header_at(
                pos2(icon_x, 50.0),
                rect,
                gutter_w,
                0.0,
                line_h,
                visible_total,
                true,
                &folds,
                n_lines
            ),
            Some(5)
        );
        // The fold hit area is right of the line number, not over the line number.
        assert_eq!(
            fold_header_at(
                pos2(40.0, 10.0),
                rect,
                gutter_w,
                0.0,
                line_h,
                visible_total,
                true,
                &folds,
                n_lines
            ),
            None
        );
    }
}
