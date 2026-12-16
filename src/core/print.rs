//! Printing: pagination for the print preview and spooling to the OS print system.

use crate::core::document::Document;
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintOptions {
    pub title: String,
    pub line_numbers: bool,
    pub header: bool,
    /// Maximum characters per printed line (long lines wrap).
    pub max_cols: usize,
    /// Body rows per page (excluding header/footer).
    pub rows_per_page: usize,
    pub tab_width: usize,
}

impl Default for PrintOptions {
    fn default() -> Self {
        Self {
            title: String::new(),
            line_numbers: true,
            header: true,
            max_cols: 88,
            rows_per_page: 54,
            tab_width: 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintLine {
    /// 1-based document line number (0 for wrapped continuation rows).
    pub line_no: usize,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintPage {
    pub number: usize,
    pub lines: Vec<PrintLine>,
}

#[derive(Clone, Debug)]
pub struct PrintDoc {
    pub title: String,
    pub pages: Vec<PrintPage>,
    pub total_lines: usize,
    pub options: PrintOptions,
}

fn expand_tabs(line: &str, tab_width: usize) -> String {
    if !line.contains('\t') {
        return line.to_string();
    }
    let w = tab_width.max(1);
    let mut out = String::new();
    let mut col = 0usize;
    for c in line.chars() {
        if c == '\t' {
            let n = w - (col % w);
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(c);
            col += 1;
        }
    }
    out
}

/// Lay out a document into print pages. Long lines wrap into continuation rows and the
/// result is deterministic for a given document and option set.
pub fn paginate(doc: &Document, options: &PrintOptions) -> PrintDoc {
    let max_cols = options.max_cols.max(20);
    let rows = options.rows_per_page.max(5);
    let mut pages: Vec<PrintPage> = Vec::new();
    let mut current: Vec<PrintLine> = Vec::new();
    let mut total_lines = 0usize;
    let n = doc.len_lines();
    for line in 0..n {
        let raw = doc.line_text(line);
        let text = expand_tabs(&raw, options.tab_width);
        total_lines += 1;
        let chars: Vec<char> = text.chars().collect();
        let mut start = 0usize;
        loop {
            let end = (start + max_cols).min(chars.len());
            let chunk: String = chars[start..end].iter().collect();
            current.push(PrintLine {
                line_no: if start == 0 { line + 1 } else { 0 },
                text: chunk,
            });
            if current.len() >= rows {
                pages.push(PrintPage {
                    number: pages.len() + 1,
                    lines: std::mem::take(&mut current),
                });
            }
            if end >= chars.len() {
                break;
            }
            start = end;
        }
    }
    if !current.is_empty() || pages.is_empty() {
        pages.push(PrintPage {
            number: pages.len() + 1,
            lines: current,
        });
    }
    PrintDoc {
        title: options.title.clone(),
        pages,
        total_lines,
        options: options.clone(),
    }
}

/// Plain-text form of the paginated document (form-feed between pages).
pub fn render_text(doc: &PrintDoc) -> String {
    let mut out = String::new();
    let total = doc.pages.len();
    for page in &doc.pages {
        if page.number > 1 {
            out.push('\u{0C}');
        }
        if doc.options.header {
            out.push_str(&format!(
                "{}    Page {} of {}\n\n",
                doc.title, page.number, total
            ));
        }
        for line in &page.lines {
            if doc.options.line_numbers {
                if line.line_no > 0 {
                    out.push_str(&format!("{:>5}  {}\n", line.line_no, line.text));
                } else {
                    out.push_str(&format!("       {}\n", line.text));
                }
            } else {
                out.push_str(&line.text);
                out.push('\n');
            }
        }
    }
    out
}

/// Send the paginated document to the system's default printer.
///
/// * Windows: writes a temporary text file and runs `notepad.exe /p <file>`, which
///   prints through the default printer.
/// * macOS / Linux: writes the file and invokes `lp` (falling back to `lpr`).
///
/// Returns a human-readable status message on success.
pub fn spool(doc: &PrintDoc) -> Result<String, String> {
    let text = render_text(doc);
    let path = std::env::temp_dir().join(format!("notepadrs_print_{}.txt", std::process::id()));
    std::fs::write(&path, text).map_err(|e| format!("Cannot write print spool file: {e}"))?;

    #[cfg(target_os = "windows")]
    {
        let status = Command::new("notepad.exe")
            .arg("/p")
            .arg(&path)
            .spawn()
            .map_err(|e| format!("Cannot start notepad print: {e}"))?;
        let _ = status;
        Ok(format!(
            "Sent {} page(s) to the default printer",
            doc.pages.len()
        ))
    }
    #[cfg(not(target_os = "windows"))]
    {
        for cmd in ["lp", "lpr"] {
            match Command::new(cmd).arg(&path).output() {
                Ok(out) if out.status.success() => {
                    return Ok(format!(
                        "Sent {} page(s) to the printer via {cmd}",
                        doc.pages.len()
                    ));
                }
                Ok(out) => {
                    let err = String::from_utf8_lossy(&out.stderr);
                    if !err.trim().is_empty() {
                        return Err(format!("{cmd}: {}", err.trim()));
                    }
                }
                Err(_) => continue,
            }
        }
        Err("No print command available (install CUPS `lp` / `lpr`)".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn paginates_and_wraps_long_lines() {
        let long = "x".repeat(120);
        let text = format!("first\n\tindented\n{long}\nlast\n");
        let doc = Document::from_text("p.txt", &text);
        let mut opts = PrintOptions::default();
        opts.title = "p.txt".into();
        opts.rows_per_page = 8;
        opts.max_cols = 50;
        let pd = paginate(&doc, &opts);
        assert_eq!(pd.total_lines, 5);
        // first(1) + indented(1) + long wraps into 3 rows (50+50+20) + last(1) + trailing
        // empty line(1) = 7 rows → 1 page.
        assert_eq!(pd.pages.len(), 1);
        assert_eq!(pd.pages[0].lines.len(), 7);
        let texts: Vec<&str> = pd.pages[0].lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts[0], "first");
        assert_eq!(texts[1], "    indented");
        assert_eq!(texts[2].len(), 50);
        assert_eq!(texts[4].len(), 20);
        // Continuation rows have line_no 0.
        assert_eq!(pd.pages[0].lines[3].line_no, 0);
        assert_eq!(pd.pages[0].lines[5].text, "last");
        let rendered = render_text(&pd);
        assert!(rendered.contains("Page 1 of 1"));
        assert!(rendered.contains("    4  "));
        let _ = PrintOptions::default();
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn splits_pages() {
        let text: String = (1..=20).map(|i| format!("line {i}\n")).collect();
        let doc = Document::from_text("p.txt", &text);
        let mut opts = PrintOptions::default();
        opts.rows_per_page = 6;
        let pd = paginate(&doc, &opts);
        assert!(pd.pages.len() >= 4);
        assert_eq!(pd.pages[0].number, 1);
        assert_eq!(pd.pages[0].lines.len(), 6);
        let rendered = render_text(&pd);
        assert!(rendered.contains('\u{0C}'));
    }
}
