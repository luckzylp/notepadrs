//! Find in Files: chunked, streaming search across a folder tree.
//!
//! Files are read with a hard size cap, binary files are skipped (NUL byte in the first
//! 8 KiB) and matching reuses [`SearchEngine::find_all_rope`] so the same literal /
//! regex / case / whole-word semantics as the in-editor search apply.

use crate::core::fileio;
use crate::core::search::{SearchEngine, SearchOptions};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Directories that are never descended into.
const SKIP_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    ".idea",
    "__pycache__",
    ".venv",
    "venv",
    ".cache",
];

#[derive(Clone, Debug)]
pub struct FindFilesRequest {
    pub folder: PathBuf,
    pub query: String,
    pub opts: SearchOptions,
    /// Comma separated extensions (without dot), e.g. `"rs,txt,md"`. Empty = all files.
    pub include: String,
    pub max_files: usize,
    pub max_matches: usize,
    pub max_file_bytes: u64,
}

impl FindFilesRequest {
    pub fn new(folder: impl Into<PathBuf>, query: impl Into<String>, opts: SearchOptions) -> Self {
        Self {
            folder: folder.into(),
            query: query.into(),
            opts,
            include: String::new(),
            max_files: 5000,
            max_matches: 2000,
            max_file_bytes: 16 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileMatch {
    pub path: PathBuf,
    /// 1-based line number.
    pub line: usize,
    /// 1-based column (in characters).
    pub col: usize,
    /// Char index of the match start inside the file (for jumping after opening).
    pub char_start: usize,
    pub match_len: usize,
    /// Trimmed single-line excerpt around the match.
    pub preview: String,
}

#[derive(Clone, Debug, Default)]
pub struct FindFilesResult {
    pub matches: Vec<FileMatch>,
    pub files_scanned: usize,
    pub files_skipped: usize,
    pub truncated: bool,
}

fn include_list(include: &str) -> Vec<String> {
    include
        .split([',', ';', ' '])
        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn extension_allowed(path: &Path, include: &[String]) -> bool {
    if include.is_empty() {
        return true;
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => {
            let ext = ext.to_ascii_lowercase();
            include.contains(&ext)
        }
        None => false,
    }
}

/// Recursively collect candidate files in a deterministic order.
fn collect_files(root: &Path, include: &[String], max_files: usize) -> (Vec<PathBuf>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        let mut subdirs = Vec::new();
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if name.starts_with('.') || SKIP_DIRS.contains(&name.as_ref()) {
                    continue;
                }
                // Do not follow symlinked directories (avoids cycles).
                if ft.is_symlink() {
                    continue;
                }
                subdirs.push(path);
            } else if ft.is_file() {
                if name.starts_with('.') {
                    continue;
                }
                if !extension_allowed(&path, include) {
                    continue;
                }
                if out.len() >= max_files {
                    truncated = true;
                    return (out, truncated);
                }
                out.push(path);
            }
        }
        // Depth-first, visiting subdirectories in sorted order after the files here.
        for sub in subdirs.into_iter().rev() {
            stack.push(sub);
        }
    }
    (out, truncated)
}

fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|&b| b == 0)
}

/// Build a short single-line preview around `col` (0-based char offset in the line).
fn make_preview(line: &str, col: usize, max_chars: usize) -> String {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= max_chars {
        return trimmed.to_string();
    }
    let half = max_chars / 2;
    let start = col
        .saturating_sub(half)
        .min(chars.len().saturating_sub(max_chars));
    let end = (start + max_chars).min(chars.len());
    let mut s = String::new();
    if start > 0 {
        s.push('…');
    }
    s.extend(&chars[start..end]);
    if end < chars.len() {
        s.push('…');
    }
    s
}

/// Run a find-in-files scan synchronously. Returns an error only for invalid queries
/// or a missing folder; unreadable files are skipped.
pub fn search_folder(req: &FindFilesRequest) -> Result<FindFilesResult, String> {
    if req.query.is_empty() {
        return Err("Enter a search term".into());
    }
    if !req.folder.is_dir() {
        return Err(format!("Folder not found: {}", req.folder.display()));
    }
    let engine = SearchEngine::new(&req.query, req.opts)?;
    let include = include_list(&req.include);
    let (files, mut truncated) = collect_files(&req.folder, &include, req.max_files.max(1));
    let max_matches = req.max_matches.max(1);
    let mut result = FindFilesResult::default();
    let mut budget = max_matches;
    'files: for path in files {
        if result.matches.len() >= max_matches {
            truncated = true;
            break;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            result.files_skipped += 1;
            continue;
        };
        if !meta.is_file() || meta.len() > req.max_file_bytes {
            result.files_skipped += 1;
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            result.files_skipped += 1;
            continue;
        };
        if looks_binary(&bytes) {
            result.files_skipped += 1;
            continue;
        }
        result.files_scanned += 1;
        let (rope, _eol, _enc) = fileio::decode_bytes(&bytes);
        drop(bytes);
        let found = engine.find_all_rope(&rope, budget);
        budget = budget.saturating_sub(found.len());
        for m in found {
            if m.end <= m.start {
                continue;
            }
            let line = rope.char_to_line(m.start.min(rope.len_chars()));
            let line_start = rope.line_to_char(line);
            let line_text = rope.line(line).to_string();
            let col0 = m.start.saturating_sub(line_start);
            let preview = make_preview(&line_text, col0, 120);
            result.matches.push(FileMatch {
                path: path.clone(),
                line: line + 1,
                col: col0 + 1,
                char_start: m.start,
                match_len: m.end - m.start,
                preview,
            });
            if result.matches.len() >= max_matches {
                truncated = true;
                break 'files;
            }
        }
    }
    result.truncated = truncated;
    Ok(result)
}

/// A tiny deterministic ordering key used by tests and the UI to sort by modification
/// time when needed.
pub fn modified_time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rseditor_fif_{tag}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_matches_with_line_and_col_and_skips_binaries() {
        let dir = temp_dir("basic");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("a.txt"), "first line\nsecond needle here\n").unwrap();
        std::fs::write(
            dir.join("sub/b.rs"),
            "fn main() {\n    let needle = 1;\n}\n",
        )
        .unwrap();
        std::fs::write(dir.join("sub/c.md"), "no match\n").unwrap();
        std::fs::write(
            dir.join("binary.dat"),
            [b'n', b'e', b'e', b'd', b'l', b'e', 0, 1],
        )
        .unwrap();
        std::fs::write(dir.join(".git/config"), "needle in git\n").unwrap();

        let req = FindFilesRequest::new(&dir, "needle", SearchOptions::default());
        let res = search_folder(&req).unwrap();
        let hits: Vec<(String, usize, usize)> = res
            .matches
            .iter()
            .map(|m| {
                (
                    m.path.file_name().unwrap().to_string_lossy().to_string(),
                    m.line,
                    m.col,
                )
            })
            .collect();
        assert_eq!(
            hits,
            vec![("a.txt".to_string(), 2, 8), ("b.rs".to_string(), 2, 9),]
        );
        assert!(res.matches.iter().all(|m| m.preview.contains("needle")));
        assert_eq!(res.files_scanned, 3);
        assert_eq!(res.files_skipped, 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn include_filter_and_limits_and_regex() {
        let dir = temp_dir("filter");
        for i in 0..5 {
            std::fs::write(dir.join(format!("f{i}.txt")), format!("key {i}\nkey {i}\n")).unwrap();
        }
        std::fs::write(dir.join("f.rs"), "key 9\n").unwrap();
        let mut req = FindFilesRequest::new(
            &dir,
            r"key [0-9]",
            SearchOptions {
                regex: true,
                ..Default::default()
            },
        );
        req.include = "txt".into();
        req.max_matches = 3;
        let res = search_folder(&req).unwrap();
        assert_eq!(res.matches.len(), 3);
        assert!(res.truncated);
        assert!(res
            .matches
            .iter()
            .all(|m| m.path.extension().unwrap() == "txt"));

        let mut only_rs = FindFilesRequest::new(&dir, "key", SearchOptions::default());
        only_rs.include = ".RS".into();
        let res = search_folder(&only_rs).unwrap();
        assert_eq!(res.matches.len(), 1);
        assert!(res.matches[0].path.ends_with("f.rs"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_empty_query_and_missing_folder() {
        let missing = temp_dir("missing").join("nope");
        let req = FindFilesRequest::new(&missing, "x", SearchOptions::default());
        assert!(search_folder(&req).is_err());
        let dir = temp_dir("empty");
        let req = FindFilesRequest::new(&dir, "", SearchOptions::default());
        assert!(search_folder(&req).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn preview_is_trimmed_around_match() {
        let long: String = "a".repeat(100) + "NEEDLE" + &"b".repeat(100);
        let p = make_preview(&long, 102, 40);
        assert!(p.contains("NEEDLE"));
        assert!(p.starts_with('…') && p.ends_with('…'));
        assert!(p.chars().count() <= 42);
    }
}
