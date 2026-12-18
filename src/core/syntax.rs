//! Syntax highlighting powered by `syntect`, with incremental per-line state caching.

use crate::core::document::{Document, TREE_SITTER_MAX_BYTES, TREE_SITTER_MAX_LINES};
use egui::Color32;
use std::path::Path;
use syntect::easy::HighlightLines;
use syntect::highlighting::{HighlightState, Theme, ThemeSet};
use syntect::parsing::{ParseState, SyntaxReference, SyntaxSet};

/// A coloured byte range inside one line (excluding the line terminator).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    pub start: usize,
    pub end: usize,
    pub color: Color32,
}

/// Upper bound of lines that get syntax highlighted in one document.
pub const MAX_HIGHLIGHT_LINES: usize = 40_000;

pub struct SyntaxManager {
    pub syntax_set: SyntaxSet,
    pub theme_set: ThemeSet,
    languages: Vec<String>,
}

impl SyntaxManager {
    pub fn new() -> Self {
        let syntax_set = SyntaxSet::load_defaults_newlines();
        let theme_set = ThemeSet::load_defaults();
        let mut languages: Vec<String> = syntax_set
            .syntaxes()
            .iter()
            .filter(|s| !s.hidden)
            .map(|s| s.name.clone())
            .collect();
        // Languages covered by tree-sitter grammars that syntect does not name identically.
        for name in crate::core::treesitter::display_names() {
            if !languages.iter().any(|l| l.eq_ignore_ascii_case(name))
                && !languages.iter().any(|l| {
                    crate::core::treesitter::key_for_language_name(l)
                        == crate::core::treesitter::key_for_language_name(name)
                })
            {
                languages.push(name.to_string());
            }
        }
        languages.sort_by_key(|a| a.to_lowercase());
        languages.dedup();
        Self {
            syntax_set,
            theme_set,
            languages,
        }
    }

    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    pub fn plain_text_name(&self) -> String {
        self.syntax_set.find_syntax_plain_text().name.clone()
    }

    pub fn syntax(&self, language: &str) -> &SyntaxReference {
        self.syntax_set
            .find_syntax_by_name(language)
            .unwrap_or_else(|| self.syntax_set.find_syntax_plain_text())
    }

    pub fn theme(&self, name: &str) -> &Theme {
        self.theme_set
            .themes
            .get(name)
            .or_else(|| self.theme_set.themes.values().next())
            .expect("syntect ships default themes")
    }

    pub fn theme_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.theme_set.themes.keys().cloned().collect();
        names.sort();
        names
    }

    /// Detect a language name for a path (and optional first line of the file).
    pub fn detect_language(&self, path: Option<&Path>, first_line: &str) -> String {
        let plain = self.plain_text_name();
        if let Some(path) = path {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let lower = name.to_ascii_lowercase();
                let special = match lower.as_str() {
                    "makefile" | "gnumakefile" | "bsdmakefile" => Some("Makefile"),
                    "dockerfile" => Some("Dockerfile"),
                    "cmakelists.txt" => Some("CMake"),
                    "cargo.toml" | "pyproject.toml" => Some("TOML"),
                    ".gitignore" | ".dockerignore" | ".editorconfig" => Some("Git Ignore"),
                    "gemfile" | "rakefile" | "vagrantfile" | "podfile" => Some("Ruby"),
                    _ => None,
                };
                if let Some(s) = special {
                    if let Some(syn) = self.syntax_set.find_syntax_by_name(s) {
                        return syn.name.clone();
                    }
                }
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if let Some(syn) = self.syntax_set.find_syntax_by_extension(ext) {
                        return syn.name.clone();
                    }
                    if let Some(name) = crate::core::treesitter::display_name_for_extension(ext) {
                        return name.to_string();
                    }
                }
                if let Some(syn) = self.syntax_set.find_syntax_by_extension(&lower) {
                    return syn.name.clone();
                }
                if let Some(name) = crate::core::treesitter::display_name_for_extension(&lower) {
                    return name.to_string();
                }
            }
        }
        if !first_line.trim().is_empty() {
            if let Some(syn) = self.syntax_set.find_syntax_by_first_line(first_line) {
                return syn.name.clone();
            }
        }
        plain
    }

    /// The line-comment token for a language, if it has one.
    pub fn line_comment_prefix(&self, language: &str) -> Option<&'static str> {
        let name = language.to_ascii_lowercase();
        let prefix = if name.contains("python")
            || name.contains("shell")
            || name.contains("bash")
            || name.contains("ruby")
            || name.contains("perl")
            || name.contains("yaml")
            || name.contains("toml")
            || name.contains("makefile")
            || name.contains("dockerfile")
            || name.contains("cmake")
            || name.contains("r ")
            || name == "r"
            || name.contains("powershell")
            || name.contains("coffee")
            || name.contains("tcl")
            || name.contains("awk")
            || name.contains("git")
            || name.contains("ini")
            || name.contains("properties")
            || name.contains("conf")
            || name.contains("nginx")
            || name.contains("nil")
        {
            "#"
        } else if name.contains("lua")
            || name.contains("sql")
            || name.contains("haskell")
            || name.contains("elm")
            || name.contains("purescript")
        {
            "--"
        } else if name.contains("lisp")
            || name.contains("scheme")
            || name.contains("clojure")
            || name.contains("asm")
            || name.contains("assembly")
        {
            ";"
        } else if name.contains("erlang")
            || name.starts_with("tex")
            || name.contains("latex")
            || name.contains("matlab")
            || name.contains("prolog")
        {
            "%"
        } else if name.contains("vim") {
            "\""
        } else if name.contains("xml")
            || name.contains("html")
            || name.contains("markdown")
            || name.contains("plain")
            || name.contains("json")
            || name.contains("text")
        {
            return None;
        } else {
            "//"
        };
        Some(prefix)
    }
}

impl Default for SyntaxManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Cached highlighting data for one document view.
#[derive(Default)]
pub struct HighlightCache {
    language: String,
    theme: String,
    version: u64,
    /// Highlight spans per computed line.
    spans: Vec<Vec<HighlightSpan>>,
    /// Parser/highlighter state at the start of line `i` (len == spans.len() + 1 after completion).
    states: Vec<(HighlightState, ParseState)>,
    /// Whether highlighting is enabled for this sync.
    enabled: bool,
    /// Whether `spans` were produced by tree-sitter (full-document cache).
    ts: bool,
    /// Cached tree-sitter parse for incremental re-highlighting.
    ts_state: Option<crate::core::treesitter::TsState>,
    ts_epoch: u64,
    ts_applied: usize,
    /// Hash of each cached syntect line, used to reuse unchanged lines after an edit.
    hashes: Vec<u64>,
    /// Document line count at the last completed sync.
    line_count: usize,
    /// Edit-log cursor for precise syntect invalidation.
    sync_epoch: u64,
    sync_applied: usize,
}

impl HighlightCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.spans.clear();
        self.states.clear();
        self.hashes.clear();
        self.version = 0;
        self.ts = false;
        self.ts_state = None;
        self.ts_epoch = 0;
        self.ts_applied = 0;
        self.line_count = 0;
        self.sync_epoch = 0;
        self.sync_applied = 0;
    }

    pub fn invalidate_from(&mut self, line: usize) {
        let keep = line.min(self.spans.len());
        self.spans.truncate(keep);
        self.hashes.truncate(keep);
        self.states
            .truncate(keep.saturating_add(1).min(self.states.len()));
        if keep == 0 {
            self.states.clear();
        }
    }

    pub fn spans(&self, line: usize) -> Option<&[HighlightSpan]> {
        self.spans.get(line).map(|v| v.as_slice())
    }

    pub fn computed_lines(&self) -> usize {
        self.spans.len()
    }
}

fn hash_lines(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn line_hash(doc: &Document, line: usize) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for chunk in doc.rope.line(line).chunks() {
        for &b in chunk.as_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

/// Compare only the semantically relevant parts of syntect's states. Their internal
/// style caches can differ even when the parser and scope stack are equivalent, and
/// comparing those caches would prevent reusing unchanged suffix lines.
fn same_highlight_state(
    a: &(HighlightState, ParseState),
    b: &(HighlightState, ParseState),
) -> bool {
    a.1 == b.1 && a.0.path == b.0.path
}

impl SyntaxManager {
    /// Incrementally update `cache` so highlighting is available up to `last_line` (inclusive).
    /// `enabled` allows callers to skip highlighting for very large documents.
    pub fn ensure_highlighted(
        &self,
        doc: &Document,
        cache: &mut HighlightCache,
        language: &str,
        theme_name: &str,
        last_line: usize,
        enabled: bool,
    ) {
        // Reset when language, theme or enabled state changes.
        if cache.language != language || cache.theme != theme_name || cache.enabled != enabled {
            cache.language = language.to_string();
            cache.theme = theme_name.to_string();
            cache.enabled = enabled;
            cache.spans.clear();
            cache.states.clear();
            cache.hashes.clear();
            cache.version = 0;
            cache.ts = false;
            cache.ts_state = None;
            cache.ts_epoch = 0;
            cache.ts_applied = 0;
            cache.line_count = 0;
            cache.sync_epoch = 0;
            cache.sync_applied = 0;
        }

        // Tree-sitter path for supported languages (bounded so parses stay fast).
        // Larger documents fall back to syntect's incremental per-line highlighter.
        if enabled
            && doc.len_lines() <= TREE_SITTER_MAX_LINES
            && doc.rope.len_bytes() <= TREE_SITTER_MAX_BYTES
            && crate::core::treesitter::supports_language(language)
        {
            if cache.ts && cache.version == doc.version {
                return;
            }
            let theme = self.theme(theme_name);
            // Fast path: apply the single edit recorded since the last sync to the cached
            // parse tree and only re-query the changed lines.
            if cache.ts
                && cache.ts_epoch == doc.edit_epoch
                && cache.ts_applied < doc.edit_log.len()
                && doc.edit_log.len() - cache.ts_applied == 1
            {
                let delta = doc.edit_log[cache.ts_applied];
                let inserted = doc.rope.slice(delta.start..delta.new_end).to_string();
                if let Some(state) = cache.ts_state.as_mut() {
                    if crate::core::treesitter::highlight_incremental(
                        state,
                        &mut cache.spans,
                        &inserted,
                        &delta,
                        theme,
                    ) {
                        cache.version = doc.version;
                        cache.ts_applied = doc.edit_log.len();
                        cache.sync_epoch = doc.edit_epoch;
                        cache.sync_applied = doc.edit_log.len();
                        cache.line_count = doc.len_lines();
                        return;
                    }
                }
            }
            // Full (re)parse fallback.
            if let Some((state, lines)) =
                crate::core::treesitter::highlight_full(doc.rope.to_string(), language, theme)
            {
                cache.spans = lines;
                cache.states.clear();
                cache.hashes.clear();
                cache.version = doc.version;
                cache.ts = true;
                cache.ts_state = Some(state);
                cache.ts_epoch = doc.edit_epoch;
                cache.ts_applied = doc.edit_log.len();
                cache.sync_epoch = doc.edit_epoch;
                cache.sync_applied = doc.edit_log.len();
                cache.line_count = doc.len_lines();
                return;
            }
        }
        if cache.ts {
            cache.ts = false;
            cache.ts_state = None;
            cache.spans.clear();
            cache.states.clear();
            cache.hashes.clear();
            cache.version = 0;
            cache.line_count = 0;
            cache.sync_epoch = 0;
            cache.sync_applied = 0;
        }

        // Apply edits since the last sync. When the line count is unchanged, keep
        // the old cache around so unchanged lines can be reused by comparing their
        // content hashes and parse states.
        let version_changed = cache.version != doc.version;
        let mut reuse = false;
        let mut dirty_from = 0usize;
        if version_changed {
            let same_line_count = cache.line_count == doc.len_lines()
                && !cache.spans.is_empty()
                && cache.hashes.len() == cache.spans.len();
            dirty_from = doc
                .earliest_dirty_line_since(cache.sync_epoch, cache.sync_applied)
                .unwrap_or(0);
            if same_line_count {
                reuse = true;
            } else {
                cache.invalidate_from(dirty_from);
            }
            cache.version = doc.version;
        }

        if !enabled {
            cache.sync_epoch = doc.edit_epoch;
            cache.sync_applied = doc.edit_log.len();
            cache.line_count = doc.len_lines();
            return;
        }

        let syntax = self.syntax(language);
        if syntax.name == self.syntax_set.find_syntax_plain_text().name {
            cache.sync_epoch = doc.edit_epoch;
            cache.sync_applied = doc.edit_log.len();
            cache.line_count = doc.len_lines();
            return;
        }
        let theme = self.theme(theme_name);
        let total_lines = doc.len_lines();
        let target = last_line
            .min(total_lines.saturating_sub(1))
            .min(MAX_HIGHLIGHT_LINES.saturating_sub(1));
        if cache.spans.len() > target + 1 {
            // The document got shorter (or the requested range shrank); trim.
            cache.spans.truncate(target + 1);
            cache.hashes.truncate(target + 1);
            cache.states.truncate((target + 2).min(cache.states.len()));
            if cache.spans.is_empty() {
                cache.states.clear();
                cache.hashes.clear();
            }
        }
        let old_len = cache.spans.len();
        if !version_changed && old_len > target {
            return;
        }
        let mut start = if !version_changed || dirty_from > target {
            old_len
        } else {
            dirty_from.min(old_len)
        };
        let last_diff = if reuse {
            let mut last = None;
            let scan_end = target.min(old_len.saturating_sub(1));
            if start <= scan_end {
                for (i, old_hash) in cache
                    .hashes
                    .iter()
                    .enumerate()
                    .take(scan_end + 1)
                    .skip(start)
                {
                    if line_hash(doc, i) != *old_hash {
                        last = Some(i);
                    }
                }
            }
            if old_len <= target {
                last = Some(target);
            }
            last
        } else {
            None
        };
        if reuse && last_diff.is_none() {
            cache.sync_epoch = doc.edit_epoch;
            cache.sync_applied = doc.edit_log.len();
            cache.line_count = total_lines;
            return;
        }
        if cache.spans.is_empty() {
            cache.states.clear();
            let (hs, ps) = HighlightLines::new(syntax, theme).state();
            cache.states.push((hs, ps));
        } else if cache.states.len() <= cache.spans.len() {
            // Should not happen, but recover by recomputing from scratch.
            cache.spans.clear();
            cache.hashes.clear();
            cache.states.clear();
            let (hs, ps) = HighlightLines::new(syntax, theme).state();
            cache.states.push((hs, ps));
            reuse = false;
            start = 0;
        }
        if start > target {
            cache.sync_epoch = doc.edit_epoch;
            cache.sync_applied = doc.edit_log.len();
            cache.line_count = total_lines;
            return;
        }
        let mut cur_state = match cache.states.get(start) {
            Some((hs, ps)) => (hs.clone(), ps.clone()),
            None => HighlightLines::new(syntax, theme).state(),
        };
        let mut old_start = if reuse {
            cache.states.get(start).cloned()
        } else {
            None
        };
        for line_idx in start..=target {
            if reuse {
                if let Some(last) = last_diff {
                    if line_idx > last {
                        let old = old_start.as_ref().or_else(|| cache.states.get(line_idx));
                        if old.is_some_and(|old| same_highlight_state(old, &cur_state)) {
                            break;
                        }
                    }
                }
                if line_idx < old_len {
                    let h = line_hash(doc, line_idx);
                    let old = old_start.as_ref().or_else(|| cache.states.get(line_idx));
                    if cache.hashes.get(line_idx) == Some(&h)
                        && old.is_some_and(|old| same_highlight_state(old, &cur_state))
                    {
                        if let Some(next) = cache.states.get(line_idx + 1).cloned() {
                            cur_state = next;
                            old_start = None;
                            continue;
                        }
                    }
                }
            }
            let old_next = if reuse {
                cache.states.get(line_idx + 1).cloned()
            } else {
                None
            };
            let line_text_owned = doc.rope.line(line_idx).to_string();
            let hash = hash_lines(line_text_owned.as_bytes());
            let line_text = line_text_owned
                .strip_suffix('\n')
                .unwrap_or(&line_text_owned);
            let mut spans: Vec<HighlightSpan> = Vec::new();
            let mut hl = HighlightLines::from_state(theme, cur_state.0, cur_state.1);
            match hl.highlight_line(line_text, &self.syntax_set) {
                Ok(regions) => {
                    let mut byte = 0usize;
                    for (style, text) in regions {
                        let len = text.len();
                        if len > 0 {
                            let fg = style.foreground;
                            let color = Color32::from_rgba_unmultiplied(fg.r, fg.g, fg.b, fg.a);
                            if let Some(last) = spans.last_mut() {
                                if last.end == byte && last.color == color {
                                    last.end = byte + len;
                                    byte += len;
                                    continue;
                                }
                            }
                            spans.push(HighlightSpan {
                                start: byte,
                                end: byte + len,
                                color,
                            });
                            byte += len;
                        }
                    }
                }
                Err(_) => {
                    // On highlighting failure fall back to default colour (no spans).
                }
            }
            let new_state = hl.state();
            if line_idx < cache.spans.len() {
                cache.spans[line_idx] = spans;
                cache.hashes[line_idx] = hash;
            } else {
                debug_assert_eq!(line_idx, cache.spans.len());
                cache.spans.push(spans);
                cache.hashes.push(hash);
            }
            if cache.states.len() > line_idx + 1 {
                cache.states[line_idx + 1] = new_state;
            } else {
                cache.states.push(new_state);
            }
            cur_state = match cache.states.get(line_idx + 1) {
                Some((hs, ps)) => (hs.clone(), ps.clone()),
                None => unreachable!(),
            };
            old_start = old_next;
        }
        cache.sync_epoch = doc.edit_epoch;
        cache.sync_applied = doc.edit_log.len();
        cache.line_count = total_lines;
    }
}

/// Convenience for tests / simple callers: highlight a single line from a fresh state.
pub fn highlight_line_fresh(
    mgr: &SyntaxManager,
    language: &str,
    theme_name: &str,
    line: &str,
) -> Vec<HighlightSpan> {
    let syntax = mgr.syntax(language);
    let theme = mgr.theme(theme_name);
    let mut hl = HighlightLines::new(syntax, theme);
    let mut spans = Vec::new();
    if let Ok(regions) = hl.highlight_line(line, &mgr.syntax_set) {
        let mut byte = 0;
        for (style, text) in regions {
            let len = text.len();
            let fg = style.foreground;
            let color = Color32::from_rgba_unmultiplied(fg.r, fg.g, fg.b, fg.a);
            spans.push(HighlightSpan {
                start: byte,
                end: byte + len,
                color,
            });
            byte += len;
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_syntax_set_loads_and_detects_languages() {
        let mgr = SyntaxManager::new();
        assert!(!mgr.languages().is_empty());
        assert_eq!(mgr.detect_language(Some(Path::new("main.rs")), ""), "Rust");
        assert_eq!(mgr.detect_language(Some(Path::new("foo.py")), ""), "Python");
        assert_eq!(mgr.detect_language(Some(Path::new("a.json")), ""), "JSON");
        assert_eq!(
            mgr.detect_language(Some(Path::new("index.html")), ""),
            "HTML"
        );
        assert_eq!(
            mgr.detect_language(Some(Path::new("script_unknown_ext.zzz")), "#!/bin/bash"),
            "Bourne Again Shell (bash)"
        );
        assert_eq!(
            mgr.detect_language(Some(Path::new("weird.zzz")), "plain text"),
            mgr.plain_text_name()
        );
        assert_eq!(mgr.detect_language(None, ""), mgr.plain_text_name());
    }

    #[test]
    fn comment_prefixes() {
        let mgr = SyntaxManager::new();
        assert_eq!(mgr.line_comment_prefix("Rust"), Some("//"));
        assert_eq!(mgr.line_comment_prefix("Python"), Some("#"));
        assert_eq!(mgr.line_comment_prefix("SQL"), Some("--"));
        assert_eq!(mgr.line_comment_prefix("Plain Text"), None);
    }

    #[test]
    fn theme_names_exist() {
        let mgr = SyntaxManager::new();
        let names = mgr.theme_names();
        assert!(
            names.iter().any(|n| n == "base16-ocean.dark"),
            "themes: {names:?}"
        );
        assert!(
            names.iter().any(|n| n == "InspiredGitHub"),
            "themes: {names:?}"
        );
        assert!(
            names.iter().any(|n| n == "Solarized (dark)"),
            "themes: {names:?}"
        );
    }

    #[test]
    fn incremental_highlighting_caches_states() {
        // SQL has no tree-sitter grammar, so it exercises the incremental syntect path.
        let mgr = SyntaxManager::new();
        let doc = Document::from_text(
            "test.sql",
            "SELECT a FROM t;\nSELECT b FROM u;\nSELECT c FROM v;\n",
        );
        let mut cache = HighlightCache::new();
        mgr.ensure_highlighted(&doc, &mut cache, "SQL", "base16-ocean.dark", 2, true);
        assert_eq!(cache.computed_lines(), 3);
        let spans = cache.spans(0).unwrap();
        assert!(!spans.is_empty());
        // First line starts with the keyword `SELECT`, which should differ from plain text colour.
        let theme_fg = mgr.theme("base16-ocean.dark").settings.foreground.unwrap();
        let plain = Color32::from_rgba_unmultiplied(theme_fg.r, theme_fg.g, theme_fg.b, theme_fg.a);
        assert_ne!(spans[0].color, plain);
        // Extend to the rest of the document; earlier spans stay identical.
        let first_before = cache.spans(0).unwrap().to_vec();
        mgr.ensure_highlighted(&doc, &mut cache, "SQL", "base16-ocean.dark", 10, true);
        assert_eq!(cache.computed_lines(), 4);
        assert_eq!(cache.spans(0).unwrap(), first_before.as_slice());
    }

    #[test]
    fn tree_sitter_highlights_common_languages() {
        let mgr = SyntaxManager::new();
        let samples: &[(&str, &str, &str)] = &[
            (
                "main.rs",
                "fn main() {\n    let x = 42; // hi\n}\n",
                "let x",
            ),
            (
                "app.py",
                "def greet(name):\n    return f\"hi {name}\"\n",
                "def greet",
            ),
            ("index.js", "const x = (a) => a + 1; // js\n", "const x"),
            (
                "main.ts",
                "interface A { x: number }\nconst a: A = { x: 1 };\n",
                "interface A",
            ),
            (
                "App.tsx",
                "export const App = () => <div className=\"a\">hi</div>;\n",
                "export const",
            ),
            ("data.json", "{\"key\": [1, true, null]}\n", "\"key\""),
            ("main.c", "int main(void) { return 0; }\n", "int main"),
            (
                "main.cpp",
                "#include <vector>\nstruct S { int x; };\n",
                "struct S",
            ),
            (
                "main.go",
                "package main\nfunc main() { println(\"hi\") }\n",
                "package main",
            ),
            (
                "Main.java",
                "class Main { public static void main(String[] a) {} }\n",
                "class Main",
            ),
            ("run.sh", "#!/bin/bash\necho \"hi\"\n", "echo"),
            ("style.css", "body { color: #fff; }\n", "body"),
            ("index.html", "<div class=\"a\">hi</div>\n", "div"),
            (
                "app.rb",
                "def hi(name)\n  puts \"hi #{name}\"\nend\n",
                "def hi",
            ),
            (
                "index.php",
                "<?php\nfunction hi($x) { return $x; }\n",
                "function hi",
            ),
            (
                "Program.cs",
                "class P { static void Main() { int x = 1; } }\n",
                "class P",
            ),
            ("config.yaml", "name: value\nlist://n  - 1\n", "name"),
            ("Cargo.toml", "[package]\nname = \"x\"\n", "package"),
            (
                "init.lua",
                "local function hi(x)\n  return x + 1\nend\n",
                "local function",
            ),
            (
                "main.zig",
                "const std = @import(\"std\");\npub fn main() void {}\n",
                "const std",
            ),
        ];
        for (file, src, needle) in samples {
            let lang = mgr.detect_language(Some(Path::new(file)), "");
            assert!(
                crate::core::treesitter::supports_language(&lang),
                "{file}: detected {lang:?} has no tree-sitter grammar"
            );
            let doc = Document::from_text(*file, src);
            let mut cache = HighlightCache::new();
            mgr.ensure_highlighted(
                &doc,
                &mut cache,
                &lang,
                "base16-ocean.dark",
                usize::MAX,
                true,
            );
            let theme_fg = mgr.theme("base16-ocean.dark").settings.foreground.unwrap();
            let plain =
                Color32::from_rgba_unmultiplied(theme_fg.r, theme_fg.g, theme_fg.b, theme_fg.a);
            let mut total = 0usize;
            let mut coloured = 0usize;
            for line in 0..doc.len_lines() {
                for sp in cache.spans(line).unwrap_or(&[]) {
                    total += 1;
                    if sp.color != plain {
                        coloured += 1;
                    }
                }
            }
            assert!(total > 0, "{file} ({lang}): no highlight spans");
            assert!(
                coloured > 0,
                "{file} ({lang}): all spans use the plain colour"
            );
            let needle_line = src.lines().position(|l| l.contains(needle)).unwrap_or(0);
            let needle_col = src
                .lines()
                .nth(needle_line)
                .and_then(|l| l.find(needle))
                .unwrap_or(0);
            let spans = cache.spans(needle_line).unwrap_or(&[]);
            let covered = spans
                .iter()
                .any(|s| s.start <= needle_col && s.end > needle_col && s.color != plain);
            assert!(
                covered,
                "{file} ({lang}): `{needle}` on line {needle_line} (col {needle_col}) is not highlighted: {spans:?}"
            );
        }
        // Tree-sitter-only languages still appear in the language menu.
        assert!(mgr.languages().iter().any(|l| l == "Zig"));
        assert!(mgr.languages().iter().any(|l| l == "TypeScript"));
    }

    #[test]
    fn tree_sitter_cache_rebuilds_after_edit_and_respects_large_limit() {
        let mgr = SyntaxManager::new();
        let mut doc = Document::from_text("t.rs", "fn main() {}\n");
        let mut cache = HighlightCache::new();
        mgr.ensure_highlighted(&doc, &mut cache, "Rust", "base16-ocean.dark", 0, true);
        assert_eq!(cache.computed_lines(), 2);
        doc.apply_edit(0, 0, "// note\n", crate::core::document::EditKind::Other);
        mgr.ensure_highlighted(&doc, &mut cache, "Rust", "base16-ocean.dark", 0, true);
        assert_eq!(cache.computed_lines(), 3);
        // Very large documents fall back to syntect's incremental path (works without panic).
        let big = "let x = 1;\n".repeat(60_000);
        let big_doc = Document::from_text("big.rs", &big);
        let mut big_cache = HighlightCache::new();
        mgr.ensure_highlighted(
            &big_doc,
            &mut big_cache,
            "Rust",
            "base16-ocean.dark",
            2,
            true,
        );
        assert_eq!(big_cache.computed_lines(), 3);
    }

    #[test]
    fn invalidated_lines_are_recomputed() {
        let mgr = SyntaxManager::new();
        let mut doc = Document::from_text("test.rs", "let a = 1;\nlet b = 2;\n");
        let mut cache = HighlightCache::new();
        mgr.ensure_highlighted(&doc, &mut cache, "Rust", "base16-ocean.dark", 2, true);
        assert_eq!(cache.computed_lines(), 3);
        // Insert a multi-line comment at the top, which changes highlighting of following lines.
        doc.apply_edit(0, 0, "/*\n", crate::core::document::EditKind::Other);
        let dirty = doc.highlight_dirty_from;
        assert_eq!(dirty, 0);
        mgr.ensure_highlighted(&doc, &mut cache, "Rust", "base16-ocean.dark", 5, true);
        assert_eq!(cache.computed_lines(), 4);
        // After the edit, `let` on line 1 is inside a block comment, so its colour differs
        // from the keyword colour it had before.
        let spans_line1 = cache.spans(1).unwrap();
        assert!(!spans_line1.is_empty());
        doc.highlight_dirty_from = usize::MAX;
        doc.apply_edit(0, 0, "x", crate::core::document::EditKind::Other);
        assert_eq!(doc.highlight_dirty_from, 0);
    }

    #[test]
    fn plain_text_is_not_highlighted() {
        let mgr = SyntaxManager::new();
        let doc = Document::from_text("a.txt", "hello\n");
        let mut cache = HighlightCache::new();
        let plain = mgr.plain_text_name();
        mgr.ensure_highlighted(&doc, &mut cache, &plain, "base16-ocean.dark", 0, true);
        assert_eq!(cache.computed_lines(), 0);
    }

    #[test]
    fn syntect_single_line_edit_preserves_unchanged_suffix() {
        let mgr = SyntaxManager::new();
        let mut doc = Document::from_text(
            "test.sql",
            "SELECT a FROM t;\nSELECT b FROM u;\nSELECT c FROM v;\n",
        );
        let mut cache = HighlightCache::new();
        mgr.ensure_highlighted(&doc, &mut cache, "SQL", "base16-ocean.dark", 10, true);
        let before: Vec<Vec<HighlightSpan>> = (0..cache.computed_lines())
            .map(|i| cache.spans(i).unwrap().to_vec())
            .collect();
        // Simulate a stale earliest-dirty marker: the cache must still find the changed line
        // by hash and reuse the untouched suffix.
        doc.highlight_dirty_from = 0;
        let pos = doc.line_start(1);
        doc.apply_edit(pos, pos, "x", crate::core::document::EditKind::Other);
        mgr.ensure_highlighted(&doc, &mut cache, "SQL", "base16-ocean.dark", 10, true);
        assert_ne!(cache.spans(1).unwrap(), before[1].as_slice());
        assert_eq!(cache.spans(2).unwrap(), before[2].as_slice());
        assert_eq!(cache.computed_lines(), before.len());
    }

    #[test]
    fn syntect_line_count_change_rehighlights_shifted_lines() {
        let mgr = SyntaxManager::new();
        let mut doc = Document::from_text("test.sql", "SELECT a FROM t;\nSELECT b FROM u;\n");
        let mut cache = HighlightCache::new();
        mgr.ensure_highlighted(&doc, &mut cache, "SQL", "base16-ocean.dark", 10, true);
        doc.apply_edit(
            0,
            0,
            "SELECT z FROM q;\n",
            crate::core::document::EditKind::Other,
        );
        mgr.ensure_highlighted(&doc, &mut cache, "SQL", "base16-ocean.dark", 10, true);
        assert_eq!(cache.computed_lines(), doc.len_lines());
        let keyword = cache.spans(0).unwrap()[0].color;
        assert_eq!(cache.spans(1).unwrap()[0].color, keyword);
        assert_eq!(cache.spans(2).unwrap()[0].color, keyword);
    }

    #[test]
    fn tree_sitter_same_line_edit_updates_only_affected_lines() {
        let mgr = SyntaxManager::new();
        let mut doc = Document::from_text(
            "test.rs",
            "fn main() {\n    let x = 1;\n    let y = 2;\n}\n",
        );
        let mut cache = HighlightCache::new();
        mgr.ensure_highlighted(&doc, &mut cache, "Rust", "base16-ocean.dark", 10, true);
        let before_y = cache.spans(2).unwrap().to_vec();
        let before_x = cache.spans(1).unwrap().to_vec();
        let pos = doc.line_start(1);
        doc.apply_edit(pos, pos, "//", crate::core::document::EditKind::Other);
        mgr.ensure_highlighted(&doc, &mut cache, "Rust", "base16-ocean.dark", 10, true);
        assert_ne!(cache.spans(1).unwrap(), before_x.as_slice());
        assert_eq!(cache.spans(2).unwrap(), before_y.as_slice());
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                (self.next() >> 33) as usize % n
            }
        }
    }

    fn apply_random_edit(doc: &mut Document, rng: &mut Rng) {
        let len = doc.len_chars();
        let start = rng.below(len + 1);
        if len > 1200 {
            let end = (start + 1 + rng.below(40)).min(len);
            doc.apply_edit(start, end, "", crate::core::document::EditKind::Other);
            return;
        }
        if rng.below(4) == 0 && len > 0 {
            let end = (start + 1 + rng.below(20)).min(len);
            doc.apply_edit(start, end, "", crate::core::document::EditKind::Other);
        } else {
            let choices: &[&str] = &[
                "x", "SELECT ", "\n", "/*", "*/", "--", "'", "\"", "中", "//", "fn ", "123",
                " \n    ", "abc", "   ",
            ];
            let text = choices[rng.below(choices.len())];
            doc.apply_edit(start, start, text, crate::core::document::EditKind::Other);
        }
    }

    fn assert_cache_matches_full(
        mgr: &SyntaxManager,
        doc: &Document,
        cache: &mut HighlightCache,
        language: &str,
    ) {
        mgr.ensure_highlighted(doc, cache, language, "base16-ocean.dark", usize::MAX, true);
        let mut fresh = HighlightCache::new();
        mgr.ensure_highlighted(
            doc,
            &mut fresh,
            language,
            "base16-ocean.dark",
            usize::MAX,
            true,
        );
        assert_eq!(
            cache.computed_lines(),
            fresh.computed_lines(),
            "{language}: computed line count differs"
        );
        for line in 0..cache.computed_lines() {
            assert_eq!(
                cache.spans(line),
                fresh.spans(line),
                "{language}: span mismatch at line {line}"
            );
        }
    }

    #[test]
    fn incremental_highlighting_matches_full_after_random_edits() {
        let mgr = SyntaxManager::new();
        for language in ["SQL", "Perl"] {
            let mut doc = Document::from_text(
                "test",
                "SELECT a FROM t WHERE name = 'foo';\n-- comment\nSELECT b FROM u;\nSELECT c FROM v;\n",
            );
            let mut cache = HighlightCache::new();
            assert_cache_matches_full(&mgr, &doc, &mut cache, language);
            let mut rng = Rng(0x1234_5678_9abc_def0);
            for _ in 0..120 {
                apply_random_edit(&mut doc, &mut rng);
                assert_cache_matches_full(&mgr, &doc, &mut cache, language);
            }
        }

        let mut doc = Document::from_text(
            "test.rs",
            "fn main() {\n    // 你好\n    let x = 1;\n    let s = \"hello\";\n    println!(\"{}\", x);\n}\n",
        );
        let mut cache = HighlightCache::new();
        assert_cache_matches_full(&mgr, &doc, &mut cache, "Rust");
        let mut rng = Rng(0xfeed_face_dead_beef);
        for _ in 0..160 {
            apply_random_edit(&mut doc, &mut rng);
            assert_cache_matches_full(&mgr, &doc, &mut cache, "Rust");
        }
    }
}
