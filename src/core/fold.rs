//! Indentation-based code folding.
//!
//! Fold regions are derived from indentation: a non-blank line opens a fold that ends
//! at the last following line indented deeper than it. Collapsed regions hide their
//! body lines from the editor canvas (and switch the canvas to unwrapped layout).

use crate::core::document::Document;

/// Documents with more logical lines than this skip fold analysis to stay fast.
pub const MAX_FOLD_LINES: usize = 250_000;

#[derive(Clone, Debug, Default)]
pub struct FoldInfo {
    /// `(header_line, last_line)` for every foldable region, sorted by header.
    pub ranges: Vec<(usize, usize)>,
    /// Header lines whose body is currently hidden, sorted.
    pub collapsed: Vec<usize>,
    /// Document version / tab width the ranges were computed for.
    pub version: u64,
}

fn indent_of(text: &str, tab_width: usize) -> usize {
    let mut col = 0usize;
    for c in text.chars() {
        match c {
            ' ' => col += 1,
            '\t' => col += tab_width.max(1) - (col % tab_width.max(1)),
            _ => break,
        }
    }
    col
}

impl FoldInfo {
    /// Recompute ranges from the document, keeping still-valid collapsed headers.
    pub fn refresh(&mut self, doc: &Document, tab_width: usize) {
        let n = doc.len_lines();
        if n <= 1 || n > MAX_FOLD_LINES {
            self.ranges.clear();
            self.collapsed.clear();
            self.version = doc.version;
            return;
        }
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut stack: Vec<(usize, usize)> = Vec::new(); // (indent, line)
        let mut last_nonblank = 0usize;
        for line in 0..n {
            let text = doc.line_text(line);
            if text.trim().is_empty() {
                continue;
            }
            let indent = indent_of(&text, tab_width);
            // A line that closes a block (starts with a closing bracket) belongs to the
            // fold of the line it dedents to, so `{ ... }` stays together.
            let closes = text.trim_start().starts_with(['}', ']', ')']);
            while let Some(&(si, sl)) = stack.last() {
                if si > indent || (si == indent && !closes) {
                    let end = if closes && si == indent {
                        line
                    } else {
                        last_nonblank
                    };
                    if end > sl {
                        ranges.push((sl, end));
                    }
                    stack.pop();
                } else {
                    break;
                }
            }
            stack.push((indent, line));
            last_nonblank = line;
        }
        while let Some((_si, sl)) = stack.pop() {
            if last_nonblank > sl {
                ranges.push((sl, last_nonblank));
            }
        }
        ranges.retain(|(h, e)| e > h);
        ranges.sort_unstable_by_key(|r| r.0);
        ranges.dedup_by_key(|r| r.0);
        self.ranges = ranges;
        let is_header = |line: usize, ranges: &[(usize, usize)]| {
            ranges.binary_search_by_key(&line, |r| r.0).is_ok()
        };
        self.collapsed.retain(|&h| is_header(h, &self.ranges));
        self.version = doc.version;
    }

    pub fn is_stale(&self, doc: &Document) -> bool {
        self.version != doc.version
    }

    /// End line of the fold whose header is `line`, if any.
    pub fn end_of(&self, line: usize) -> Option<usize> {
        self.ranges
            .binary_search_by_key(&line, |r| r.0)
            .ok()
            .map(|i| self.ranges[i].1)
    }

    pub fn is_header(&self, line: usize) -> bool {
        self.end_of(line).is_some()
    }

    pub fn is_collapsed(&self, line: usize) -> bool {
        self.collapsed.binary_search(&line).is_ok()
    }

    /// True when `line` is hidden inside a collapsed fold body.
    pub fn is_hidden(&self, line: usize) -> bool {
        for &h in &self.collapsed {
            if let Some(end) = self.end_of(h) {
                if line > h && line <= end {
                    return true;
                }
            }
        }
        false
    }

    /// Toggle folding at `header`. Returns true when `header` opens a fold.
    pub fn toggle(&mut self, header: usize) -> bool {
        if !self.is_header(header) {
            return false;
        }
        match self.collapsed.binary_search(&header) {
            Ok(i) => {
                self.collapsed.remove(i);
            }
            Err(i) => self.collapsed.insert(i, header),
        }
        true
    }

    pub fn collapse_all(&mut self) {
        self.collapsed = self.ranges.iter().map(|r| r.0).collect();
    }

    pub fn expand_all(&mut self) {
        self.collapsed.clear();
    }

    /// Hidden line intervals `[start, end]` produced by the collapsed folds, with
    /// nested folds merged into their outermost collapsed parent.
    pub fn hidden_intervals(&self) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        let mut covered_until = 0usize;
        for &h in &self.collapsed {
            if let Some(end) = self.end_of(h) {
                if h < covered_until {
                    continue; // nested inside an already hidden fold
                }
                if end > h {
                    out.push((h + 1, end));
                    covered_until = end + 1;
                }
            }
        }
        out
    }

    /// Number of rows visible with the current collapsed set.
    pub fn visible_rows(&self, n_lines: usize) -> usize {
        let hidden: usize = self
            .hidden_intervals()
            .iter()
            .map(|(s, e)| e.min(&n_lines.saturating_sub(1)).saturating_sub(*s) + 1)
            .sum();
        n_lines.saturating_sub(hidden)
    }

    /// Logical line displayed at visible `row` (0-based).
    pub fn line_at_row(&self, row: usize, n_lines: usize) -> usize {
        let intervals = self.hidden_intervals();
        let last = n_lines.saturating_sub(1);
        let mut line = row.min(last);
        loop {
            let mut hidden = 0usize;
            for &(s, e) in &intervals {
                if line >= s {
                    hidden += (e.min(last) + 1).saturating_sub(s);
                }
            }
            let next = (row + hidden).min(last);
            if next == line {
                return line;
            }
            line = next;
            if line >= last {
                return last;
            }
        }
    }

    /// Visible row showing logical `line` (hidden lines map to their fold header's row).
    pub fn row_of_line(&self, line: usize, n_lines: usize) -> usize {
        let intervals = self.hidden_intervals();
        let last = n_lines.saturating_sub(1);
        let mut row = line.min(last);
        for &(s, e) in &intervals {
            if line > e {
                row -= (e.min(last) + 1) - s;
            } else if line >= s {
                row = s.saturating_sub(1);
            }
        }
        row.min(self.visible_rows(n_lines).saturating_sub(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Document {
        Document::from_text(
            "f.txt",
            "fn main() {\n    if a {\n        body();\n    }\n    after();\n}\n\ntail();\n",
        )
    }

    #[test]
    fn indentation_folds_hide_bodies_and_map_rows() {
        let doc = sample();
        let mut f = FoldInfo::default();
        f.refresh(&doc, 4);
        // main (0..=5), if (1..=3)
        assert_eq!(f.end_of(0), Some(5));
        assert_eq!(f.end_of(1), Some(3));
        assert_eq!(f.end_of(2), None);
        assert!(!f.is_header(7));

        assert!(f.toggle(1));
        assert!(f.is_collapsed(1));
        assert!(f.is_hidden(2) && f.is_hidden(3) && !f.is_hidden(1) && !f.is_hidden(4));
        let n = doc.len_lines();
        assert_eq!(f.visible_rows(n), n - 2);
        // Rows: 0,1,4,5,6,7
        assert_eq!(f.line_at_row(2, n), 4);
        assert_eq!(f.line_at_row(5, n), 7);
        assert_eq!(f.row_of_line(4, n), 2);
        // Hidden lines map to header row.
        assert_eq!(f.row_of_line(2, n), 1);

        // Collapsing the outer fold hides everything inside except its header.
        assert!(f.toggle(0));
        let rows = f.visible_rows(n);
        assert_eq!(rows, 4); // lines 0, 6, 7, 8
        assert_eq!(f.line_at_row(0, n), 0);
        assert_eq!(f.line_at_row(1, n), 6);
        assert_eq!(f.line_at_row(2, n), 7);
        assert_eq!(f.line_at_row(3, n), 8);

        // Expanding restores everything.
        f.expand_all();
        assert_eq!(f.visible_rows(n), n);
        assert_eq!(f.line_at_row(4, n), 4);
    }

    #[test]
    fn refresh_keeps_valid_collapsed_headers() {
        let mut doc = sample();
        let mut f = FoldInfo::default();
        f.refresh(&doc, 4);
        f.toggle(1);
        doc.insert_at_cursor("// x", notepadrs_edit());
        f.refresh(&doc, 4);
        assert!(f.is_collapsed(1));
    }

    fn notepadrs_edit() -> crate::core::document::EditKind {
        crate::core::document::EditKind::Other
    }
}
