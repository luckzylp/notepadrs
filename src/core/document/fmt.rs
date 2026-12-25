//! Format-marker ("style token") operations for the document.
//!
//! Kept in a separate module so the logic is easy to read and test in isolation
//! from the rope internals. All character indices are char indices into
//! `Document::rope`.

use super::Document;

/// A `(start, end)` char range to transform: the active block rectangle, every
/// non-empty selection, or the word under the primary caret when nothing is
/// selected. Extra (non-primary) carets without a selection are skipped so an
/// operation never silently rewrites text the user did not select.
pub(crate) fn transform_ranges(doc: &Document) -> Vec<(usize, usize)> {
    let len = doc.len_chars();
    if let Some(b) = doc.active_block() {
        let (l0, c0, l1, c1) = b.normalized();
        let last = l1.min(doc.len_lines().saturating_sub(1));
        let mut out = Vec::new();
        for line in l0..=last {
            let s = doc.line_start(line) + c0.min(doc.line_chars(line));
            let e = doc.line_start(line) + c1.min(doc.line_chars(line));
            if e > s {
                out.push((s.min(len), e.min(len)));
            }
        }
        return out;
    }
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (i, &(pos, anchor)) in doc.caret_states().iter().enumerate() {
        let pos = pos.min(len);
        match anchor {
            Some(a) if a.min(len) != pos => {
                let a = a.min(len);
                out.push((a.min(pos), a.max(pos)));
            }
            _ if i == 0 => {
                let (s, e) = super::word_range(&doc.rope, pos);
                if e > s {
                    out.push((s, e));
                }
            }
            _ => {}
        }
    }
    merge_ranges(out)
}

/// Sort and merge overlapping or touching ranges (0-length ranges are dropped).
fn merge_ranges(ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    let mut sorted: Vec<(usize, usize)> = ranges.into_iter().filter(|(s, e)| e > s).collect();
    sorted.sort_by_key(|&(s, _)| s);
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (s, e) in sorted {
        if let Some(last) = out.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        out.push((s, e));
    }
    out
}

/// Insert a format marker pair around every selected range (Notepad++ "Style
/// Token"), e.g. `**` for Bold or `color:red` for a custom marker. A range that
/// already starts with the opening marker and ends with the closing marker (or
/// sits inside such a pair) is left untouched, so styling twice is idempotent.
///
/// Returns the number of ranges that were wrapped.
pub fn style_selection(doc: &mut Document, open: &str, close: &str) -> usize {
    if open.is_empty() && close.is_empty() {
        return 0;
    }
    let ranges = transform_ranges(doc);
    if ranges.is_empty() {
        return 0;
    }
    let open_len = open.chars().count();
    let close_len = close.chars().count();
    let len = doc.len_chars();
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for &(range_s, range_e) in &ranges {
        let (s, e) = (range_s.min(len), range_e.min(len));
        if already_wrapped(doc, (s, e), open, close) {
            continue;
        }
        let src = doc.rope.slice(s..e).to_string();
        edits.push((s, e, format!("{open}{src}{close}")));
    }
    if edits.is_empty() {
        return 0;
    }
    let count = edits.len();
    apply_replacements(doc, &edits);
    // Keep a caret at the end of each wrapped range, and merge ranges that became
    // adjacent so a column selection stays selected as one region.
    let mut targets: Vec<(usize, usize)> = Vec::new();
    for &(range_s, range_e) in &ranges {
        let ns = map_pos(range_s, &edits);
        let ne = map_pos(range_e, &edits);
        if edits.iter().any(|(es, _, _)| *es == range_s) {
            targets.push((ns, ns + open_len + (range_e - range_s) + close_len));
        } else {
            targets.push((ns, ne));
        }
    }
    let merged = merge_ranges(targets);
    store_ranges(doc, &merged);
    count
}

/// Remove `open`/`close` format markers from the selected ranges (or from the
/// word under the caret), the inverse of [`style_selection`].
///
/// Three shapes are recognised:
/// * the selection sits inside a pair (`hi` inside `**hi**`) — the enclosing pair
///   is stripped;
/// * the selection is itself a pair (`**hi**`) — only the markers are stripped;
/// * the selection contains the markers (a column block) — every marker inside
///   the covered region is stripped.
///
/// Returns the number of removed markers (an `open`+`close` pair counts once in
/// paired mode; in the unpaired block scan every marker counts).
pub fn clear_selection_style(doc: &mut Document, open: &str, close: &str) -> usize {
    if open.is_empty() && close.is_empty() {
        return 0;
    }
    let open_len = open.chars().count();
    let close_len = close.chars().count();
    let len = doc.len_chars();
    let ranges = transform_ranges(doc);
    if ranges.is_empty() {
        return 0;
    }
    let is_block = doc.active_block().is_some();
    let scoped = is_block || ranges.len() <= 1;
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut pairs = 0usize;
    let mut merge_whole = false;
    let mut region: Option<(usize, usize)> = None;
    if !scoped && ranges.len() > 1 {
        // Column selection: scan the covered region as one span so a marker pair
        // straddling two lines is stripped as a unit.
        let first = ranges.iter().map(|&(s, _)| s).min().unwrap_or(0).min(len);
        let last = ranges.iter().map(|&(_, e)| e).max().unwrap_or(0).min(len);
        region = Some((first, last));
        merge_whole = true;
        scan_markers(doc, first, last, open, close, false, &mut edits, &mut pairs);
        // `paired=false`: every occurrence of open/close is stripped.
    } else {
        for &(range_s, range_e) in &ranges {
            let (mut s, mut e) = (range_s.min(len), range_e.min(len));
            if scoped {
                if has_pair_just_outside(doc, (s, e), open, close) {
                    s -= open_len;
                    e += close_len;
                }
                if open_len > 0
                    && close_len > 0
                    && e - s >= open_len + close_len
                    && has_pair_just_inside(doc, (s, e), open, close)
                {
                    edits.push((s, s + open_len, String::new()));
                    edits.push((e - close_len, e, String::new()));
                    pairs += 1;
                    region = Some((range_s.min(len), range_e.min(len)));
                    continue;
                }
            }
            region = Some((range_s.min(len), range_e.min(len)));
            scan_markers(doc, s, e, open, close, true, &mut edits, &mut pairs);
        }
    }
    if edits.is_empty() {
        return 0;
    }
    let edits = drop_overlaps(edits);
    apply_replacements(doc, &edits);
    // Re-select the stripped text. A cleared column selection becomes one
    // selection over the whole covered region so the block stays joined.
    let mut targets: Vec<(usize, usize)> = Vec::new();
    if merge_whole {
        if let Some((s, e)) = region {
            let ns = map_pos(s, &edits);
            let ne = map_pos(e, &edits);
            if ne > ns {
                targets.push((ns, ne));
            }
        }
    } else {
        for &(s, e) in &ranges {
            let ns = map_pos(s, &edits);
            let ne = map_pos(e, &edits);
            if ne > ns {
                targets.push((ns, ne));
            }
        }
    }
    store_ranges(doc, &merge_ranges(targets));
    pairs
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn slice_is(doc: &Document, start: usize, text: &str) -> bool {
    let n = text.chars().count();
    start + n <= doc.len_chars() && doc.rope.slice(start..start + n) == text
}

fn has_pair_just_outside(doc: &Document, (s, e): (usize, usize), open: &str, close: &str) -> bool {
    let open_len = open.chars().count();
    let close_len = close.chars().count();
    open_len > 0
        && close_len > 0
        && s >= open_len
        && e + close_len <= doc.len_chars()
        && slice_is(doc, s - open_len, open)
        && slice_is(doc, e, close)
}

fn has_pair_just_inside(doc: &Document, (s, e): (usize, usize), open: &str, close: &str) -> bool {
    let open_len = open.chars().count();
    let close_len = close.chars().count();
    open_len > 0
        && close_len > 0
        && e - s >= open_len + close_len
        && slice_is(doc, s, open)
        && slice_is(doc, e - close_len, close)
}

fn already_wrapped(doc: &Document, (s, e): (usize, usize), open: &str, close: &str) -> bool {
    let open_len = open.chars().count();
    let close_len = close.chars().count();
    let starts_open = open_len > 0 && e - s >= open_len && slice_is(doc, s, open);
    let ends_close = close_len > 0 && e - s >= close_len && slice_is(doc, e - close_len, close);
    if open_len > 0 && open_len == close_len && starts_open && ends_close {
        return true;
    }
    if open_len == 0 || close_len == 0 {
        return false;
    }
    has_pair_just_outside(doc, (s, e), open, close)
}

/// Collect `(start, end, "")` edits for markers inside `s..e`, bumping `pairs`
/// once per removed pair. In `paired` mode an `open` is only removed when a
/// matching `close` follows it in the range (so a single `*` is never mistaken
/// for the closing half of `**`).
#[allow(clippy::too_many_arguments)]
fn scan_markers(
    doc: &Document,
    s: usize,
    e: usize,
    open: &str,
    close: &str,
    paired: bool,
    edits: &mut Vec<(usize, usize, String)>,
    pairs: &mut usize,
) {
    let open_len = open.chars().count();
    let close_len = close.chars().count();
    let mut i = s;
    while i < e {
        if open_len > 0 && i + open_len <= e && slice_is(doc, i, open) {
            if !paired || close_len == 0 {
                edits.push((i, i + open_len, String::new()));
                *pairs += 1;
                i += open_len;
                continue;
            }
            let mut j = i + open_len;
            let mut found: Option<usize> = None;
            while j + close_len <= e {
                if slice_is(doc, j, close) {
                    found = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(j) = found {
                edits.push((i, i + open_len, String::new()));
                edits.push((j, j + close_len, String::new()));
                *pairs += 1;
                i = j + close_len;
                continue;
            }
        }
        if close_len > 0 && !paired && i + close_len <= e && slice_is(doc, i, close) {
            if !edits.iter().any(|(es, _, _)| *es == i) {
                edits.push((i, i + close_len, String::new()));
                *pairs += 1;
            }
            i += close_len;
            continue;
        }
        i += 1;
    }
}

/// Remove edits that overlap the previous one (keeps the first), after sorting.
fn drop_overlaps(mut edits: Vec<(usize, usize, String)>) -> Vec<(usize, usize, String)> {
    edits.sort_by_key(|e| e.0);
    let mut kept: Vec<(usize, usize, String)> = Vec::new();
    for edit in edits {
        if kept.last().is_some_and(|last| edit.0 < last.1) {
            continue;
        }
        kept.push(edit);
    }
    kept
}

/// Apply sorted, non-overlapping `(start, end, replacement)` edits as a single
/// undoable step (`Document::apply_multi_edits`).
fn apply_replacements(doc: &mut Document, edits: &[(usize, usize, String)]) {
    if edits.is_empty() {
        return;
    }
    doc.apply_multi_edits(edits);
}

/// Map a position through sorted, non-overlapping edits.
fn map_pos(pos: usize, edits: &[(usize, usize, String)]) -> usize {
    let mut delta: isize = 0;
    for (start, end, text) in edits {
        let new_len = text.chars().count() as isize;
        let old_len = (*end as isize) - (*start as isize);
        if pos < *start {
            break;
        }
        if pos >= *end {
            delta += new_len - old_len;
        } else {
            return ((*start as isize) + delta).max(0) as usize;
        }
    }
    ((pos as isize) + delta).max(0) as usize
}

/// Store ranges as caret states (last range = primary caret), clamped to the
/// document length.
fn store_ranges(doc: &mut Document, ranges: &[(usize, usize)]) {
    let len = doc.len_chars();
    if ranges.is_empty() {
        doc.anchor = None;
        doc.extra_carets.clear();
        doc.extra_anchors.clear();
        doc.extra_goal_cols.clear();
        doc.cursor = doc.cursor.min(len);
        return;
    }
    let states: Vec<(usize, Option<usize>)> = ranges
        .iter()
        .rev()
        .map(|&(s, e)| (e.min(len), Some(s.min(len))))
        .collect();
    doc.store_caret_states(&states);
}
