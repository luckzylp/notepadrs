//! Tree-sitter based syntax highlighting.
//!
//! Layout queries (the upstream `highlights.scm` files) are vendored under
//! `src/core/queries/` and compiled lazily on first use. Captures are mapped to a
//! small palette of semantic categories whose colours are derived from the active
//! syntect theme, so tree-sitter highlighting stays consistent with the rest of
//! the editor while keeping syntect as the fallback for languages without a
//! tree-sitter grammar.

use crate::core::syntax::HighlightSpan;
use egui::Color32;
use std::sync::{LazyLock, OnceLock};
use syntect::highlighting::{Highlighter, Theme};
use syntect::parsing::Scope;
use tree_sitter::{Language, Parser, Query, QueryCursor, StreamingIterator};

macro_rules! query {
    ($name:literal) => {
        include_str!(concat!("queries/", $name, ".scm"))
    };
}

struct Spec {
    key: &'static str,
    /// Display name offered in the language menus.
    name: &'static str,
    /// Lower-case file extensions handled by this grammar.
    extensions: &'static [&'static str],
    language: fn() -> Language,
    /// One or more `highlights.scm` sources concatenated in order.
    queries: &'static [&'static str],
    query: OnceLock<Result<Query, String>>,
}

impl Spec {
    fn compiled_query(&self) -> Option<&Query> {
        let cell = self.query.get_or_init(|| {
            Query::new(&(self.language)(), &self.queries.join("\n")).map_err(|e| e.to_string())
        });
        cell.as_ref().ok()
    }
}

static SPECS: LazyLock<Vec<Spec>> = LazyLock::new(|| {
    vec![
        Spec {
            key: "rust",
            name: "Rust",
            extensions: &["rs"],
            language: || tree_sitter_rust::LANGUAGE.into(),
            queries: &[query!("rust")],
            query: OnceLock::new(),
        },
        Spec {
            key: "python",
            name: "Python",
            extensions: &["py", "pyw", "pyi"],
            language: || tree_sitter_python::LANGUAGE.into(),
            queries: &[query!("python")],
            query: OnceLock::new(),
        },
        Spec {
            key: "javascript",
            name: "JavaScript",
            extensions: &["js", "mjs", "cjs", "jsx"],
            language: || tree_sitter_javascript::LANGUAGE.into(),
            queries: &[query!("javascript")],
            query: OnceLock::new(),
        },
        Spec {
            key: "typescript",
            name: "TypeScript",
            extensions: &["ts", "mts", "cts"],
            language: || tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            queries: &[query!("javascript"), query!("typescript")],
            query: OnceLock::new(),
        },
        Spec {
            key: "tsx",
            name: "TSX",
            extensions: &["tsx"],
            language: || tree_sitter_typescript::LANGUAGE_TSX.into(),
            queries: &[query!("javascript"), query!("typescript")],
            query: OnceLock::new(),
        },
        Spec {
            key: "json",
            name: "JSON",
            extensions: &["json", "jsonc", "json5"],
            language: || tree_sitter_json::LANGUAGE.into(),
            queries: &[query!("json")],
            query: OnceLock::new(),
        },
        Spec {
            key: "c",
            name: "C",
            extensions: &["c", "h"],
            language: || tree_sitter_c::LANGUAGE.into(),
            queries: &[query!("c")],
            query: OnceLock::new(),
        },
        Spec {
            key: "cpp",
            name: "C++",
            extensions: &["cpp", "cc", "cxx", "hpp", "hh", "hxx", "ino"],
            language: || tree_sitter_cpp::LANGUAGE.into(),
            queries: &[query!("c"), query!("cpp")],
            query: OnceLock::new(),
        },
        Spec {
            key: "go",
            name: "Go",
            extensions: &["go"],
            language: || tree_sitter_go::LANGUAGE.into(),
            queries: &[query!("go")],
            query: OnceLock::new(),
        },
        Spec {
            key: "java",
            name: "Java",
            extensions: &["java"],
            language: || tree_sitter_java::LANGUAGE.into(),
            queries: &[query!("java")],
            query: OnceLock::new(),
        },
        Spec {
            key: "bash",
            name: "Bash",
            extensions: &["sh", "bash", "zsh", "ksh"],
            language: || tree_sitter_bash::LANGUAGE.into(),
            queries: &[query!("bash")],
            query: OnceLock::new(),
        },
        Spec {
            key: "css",
            name: "CSS",
            extensions: &["css", "scss", "less"],
            language: || tree_sitter_css::LANGUAGE.into(),
            queries: &[query!("css")],
            query: OnceLock::new(),
        },
        Spec {
            key: "html",
            name: "HTML",
            extensions: &["html", "htm", "xhtml"],
            language: || tree_sitter_html::LANGUAGE.into(),
            queries: &[query!("html")],
            query: OnceLock::new(),
        },
        Spec {
            key: "ruby",
            name: "Ruby",
            extensions: &["rb", "rake", "gemspec"],
            language: || tree_sitter_ruby::LANGUAGE.into(),
            queries: &[query!("ruby")],
            query: OnceLock::new(),
        },
        Spec {
            key: "php",
            name: "PHP",
            extensions: &["php", "phtml"],
            language: || tree_sitter_php::LANGUAGE_PHP.into(),
            queries: &[query!("php")],
            query: OnceLock::new(),
        },
        Spec {
            key: "c_sharp",
            name: "C#",
            extensions: &["cs"],
            language: || tree_sitter_c_sharp::LANGUAGE.into(),
            queries: &[query!("c_sharp")],
            query: OnceLock::new(),
        },
        Spec {
            key: "yaml",
            name: "YAML",
            extensions: &["yaml", "yml"],
            language: || tree_sitter_yaml::LANGUAGE.into(),
            queries: &[query!("yaml")],
            query: OnceLock::new(),
        },
        Spec {
            key: "toml",
            name: "TOML",
            extensions: &["toml"],
            language: || tree_sitter_toml_ng::LANGUAGE.into(),
            queries: &[query!("toml")],
            query: OnceLock::new(),
        },
        Spec {
            key: "lua",
            name: "Lua",
            extensions: &["lua"],
            language: || tree_sitter_lua::LANGUAGE.into(),
            queries: &[query!("lua")],
            query: OnceLock::new(),
        },
        Spec {
            key: "zig",
            name: "Zig",
            extensions: &["zig", "zon"],
            language: || tree_sitter_zig::LANGUAGE.into(),
            queries: &[query!("zig")],
            query: OnceLock::new(),
        },
    ]
});
// end SPECS

/// Map a language/menu name (syntect or tree-sitter style) to a grammar key.
pub fn key_for_language_name(language: &str) -> Option<&'static str> {
    let l = language.trim().to_ascii_lowercase();
    // Most specific names first.
    if l.contains("typescript") || l == "ts" {
        return Some(if l.contains("react") || l.contains("tsx") {
            "tsx"
        } else {
            "typescript"
        });
    }
    if l == "tsx" {
        return Some("tsx");
    }
    if l.contains("javascript") || l == "js" || l == "jsx" || l == "node" {
        return Some("javascript");
    }
    if l.contains("c++") || l.contains("cpp") || l == "cxx" {
        return Some("cpp");
    }
    if l.contains("c#") || l.contains("csharp") {
        return Some("c_sharp");
    }
    if l == "c" || l.starts_with("c (") || l == "c99" || l == "c11" {
        return Some("c");
    }
    if l.contains("bash") || l.contains("shell") || l == "sh" || l == "zsh" || l == "ksh" {
        return Some("bash");
    }
    if l.starts_with("rust") {
        return Some("rust");
    }
    if l.starts_with("python") {
        return Some("python");
    }
    if l == "go" || l.starts_with("go ") || l == "golang" {
        return Some("go");
    }
    if l == "java" || l.starts_with("java ") {
        return Some("java");
    }
    if l == "json" || l.starts_with("json") {
        return Some("json");
    }
    if l == "css" || l.starts_with("css") || l == "scss" || l == "less" {
        return Some("css");
    }
    if l == "html" || l.starts_with("html") {
        return Some("html");
    }
    if l.starts_with("ruby") {
        return Some("ruby");
    }
    if l.starts_with("php") {
        return Some("php");
    }
    if l == "yaml" || l.contains("yaml") {
        return Some("yaml");
    }
    if l == "toml" {
        return Some("toml");
    }
    if l == "lua" {
        return Some("lua");
    }
    if l == "zig" || l == "zon" {
        return Some("zig");
    }
    None
}

/// Display name of the tree-sitter language best matching a file extension.
pub fn display_name_for_extension(ext: &str) -> Option<&'static str> {
    let e = ext.trim_start_matches('.').to_ascii_lowercase();
    SPECS
        .iter()
        .find(|s| s.extensions.contains(&e.as_str()))
        .map(|s| s.name)
}

/// Display names of every language backed by a tree-sitter grammar.
pub fn display_names() -> impl Iterator<Item = &'static str> {
    SPECS.iter().map(|s| s.name)
}

fn spec_for_key(key: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.key == key)
}

/// Whether highlighting for `language` will be handled by tree-sitter.
pub fn supports_language(language: &str) -> bool {
    key_for_language_name(language)
        .and_then(spec_for_key)
        .is_some_and(|s| s.compiled_query().is_some())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    Keyword,
    Type,
    Function,
    String,
    Escape,
    Number,
    Constant,
    Comment,
    Operator,
    Property,
    Variable,
    VariableBuiltin,
    Attribute,
    Tag,
    Module,
    Punctuation,
    Default,
}

impl Category {
    fn from_capture(name: &str) -> Category {
        let base = name.split('.').next().unwrap_or(name);
        match base {
            "keyword" => Category::Keyword,
            "type" | "constructor" => Category::Type,
            "function" | "method" => Category::Function,
            "string" | "character" => Category::String,
            "escape" => Category::Escape,
            "number" | "boolean" | "float" => Category::Number,
            "constant" => Category::Constant,
            "comment" => Category::Comment,
            "operator" | "delimiter" => Category::Operator,
            "property" | "field" => Category::Property,
            "variable" => {
                if name.contains("builtin") {
                    Category::VariableBuiltin
                } else {
                    Category::Variable
                }
            }
            "parameter" => Category::Variable,
            "attribute" | "label" | "preproc" | "cImport" | "import" | "decorator" | "supports"
            | "media" | "keyframes" | "charset" => Category::Attribute,
            "tag" => Category::Tag,
            "module" | "namespace" => Category::Module,
            "punctuation" => Category::Punctuation,
            _ => Category::Default,
        }
    }

    fn index(self) -> u8 {
        self as u8
    }
}

#[derive(Clone, Copy)]
struct SyntaxColors {
    colors: [Color32; 17],
}

impl SyntaxColors {
    fn from_theme(theme: &Theme) -> Self {
        let bg = theme
            .settings
            .background
            .unwrap_or(syntect::highlighting::Color {
                r: 30,
                g: 30,
                b: 30,
                a: 255,
            });
        let default = theme
            .settings
            .foreground
            .map(|c| Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a))
            .unwrap_or(Color32::from_rgb(220, 220, 220));
        let hl = Highlighter::new(theme);
        let get = |scopes: &[&str]| -> Color32 {
            for s in scopes {
                if let Ok(scope) = Scope::new(s) {
                    let style = hl.style_for_stack(std::slice::from_ref(&scope));
                    let fg = style.foreground;
                    let c = Color32::from_rgba_unmultiplied(fg.r, fg.g, fg.b, fg.a);
                    // Ignore selectors that just resolved to the theme default.
                    if c != default {
                        return c;
                    }
                }
            }
            let _ = bg;
            default
        };
        let mut colors = [default; 17];
        let mut set = |cat: Category, c: Color32| colors[cat.index() as usize] = c;
        set(Category::Default, default);
        set(Category::Variable, default);
        set(Category::Punctuation, default);
        set(
            Category::Keyword,
            get(&["keyword", "keyword.control", "storage.modifier"]),
        );
        set(
            Category::Type,
            get(&[
                "storage.type",
                "entity.name.type",
                "support.type",
                "entity.name.class",
            ]),
        );
        set(
            Category::Function,
            get(&["entity.name.function", "support.function"]),
        );
        set(Category::String, get(&["string", "string.quoted"]));
        set(
            Category::Escape,
            get(&["constant.character.escape", "string.quoted.double"]),
        );
        set(Category::Number, get(&["constant.numeric"]));
        set(Category::Constant, get(&["constant.language", "constant"]));
        set(Category::Comment, get(&["comment", "comment.line"]));
        set(
            Category::Operator,
            get(&["keyword.operator", "keyword.operator.assignment"]),
        );
        set(
            Category::Property,
            get(&[
                "variable.other.property",
                "support.type.property-name",
                "entity.other.attribute-name",
            ]),
        );
        set(
            Category::VariableBuiltin,
            get(&["variable.language", "support.constant"]),
        );
        set(
            Category::Attribute,
            get(&[
                "entity.other.attribute-name",
                "storage.modifier",
                "meta.preprocessor",
                "keyword.other",
            ]),
        );
        set(Category::Tag, get(&["entity.name.tag", "keyword.control"]));
        set(
            Category::Module,
            get(&[
                "entity.name.namespace",
                "entity.name.module",
                "storage.type",
            ]),
        );
        Self { colors }
    }

    fn color(&self, cat: Category) -> Color32 {
        self.colors[cat.index() as usize]
    }
}

/// A tree-sitter parse kept between edits so re-highlighting can be incremental.
pub struct TsState {
    key: &'static str,
    tree: tree_sitter::Tree,
    text: String,
}

/// An edit in char coordinates (see `Document`'s edit log).
#[derive(Clone, Copy, Debug)]
pub struct CharEdit {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
}

/// Byte ranges `(content_start, content_end)` of every line (newline excluded).
fn line_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    for piece in text.split_inclusive('\n') {
        let content_len = piece.strip_suffix('\n').map_or(piece.len(), str::len);
        ranges.push((start, start + content_len));
        start += piece.len();
    }
    if text.is_empty() || text.ends_with('\n') {
        ranges.push((start, start));
    }
    ranges
}

fn collect_captures(
    query: &Query,
    root: tree_sitter::Node,
    text: &str,
    byte_range: Option<std::ops::Range<usize>>,
) -> Vec<(u8, usize, usize, Category)> {
    let capture_names = query.capture_names();
    let mut cursor = QueryCursor::new();
    if let Some(r) = byte_range {
        cursor.set_byte_range(r);
    }
    let mut captures: Vec<(u8, usize, usize, Category)> = Vec::new();
    let mut matches = cursor.matches(query, root, text.as_bytes());
    while let Some(m) = matches.next() {
        for cap in m.captures {
            let Some(name) = capture_names.get(cap.index as usize) else {
                continue;
            };
            let cat = Category::from_capture(name);
            if cat == Category::Default {
                continue;
            }
            let range = cap.node.byte_range();
            if range.start >= range.end {
                continue;
            }
            // Deeper captures (e.g. keyword.return, string.escape) override shallow ones.
            let depth = name.matches('.').count() as u8;
            captures.push((depth, range.start, range.end, cat));
        }
    }
    // Stable sort by specificity so more specific captures are painted last.
    captures.sort_by_key(|c| c.0);
    captures
}

/// Resolve captures into disjoint coloured spans for lines `first_line..=last_line`.
fn build_spans(
    captures: &[(u8, usize, usize, Category)],
    ranges: &[(usize, usize)],
    first_line: usize,
    last_line: usize,
    colors: &SyntaxColors,
) -> Vec<Vec<HighlightSpan>> {
    let count = last_line.saturating_sub(first_line) + 1;
    let mut buckets: Vec<Vec<(usize, usize, Category)>> = vec![Vec::new(); count];
    for &(_depth, s, e, cat) in captures {
        let mut i = ranges.partition_point(|&(_, le)| le <= s);
        if i >= ranges.len() {
            i = ranges.len().saturating_sub(1);
        }
        while i < ranges.len() && ranges[i].0 < e {
            let (ls, le) = ranges[i];
            if i >= first_line && i <= last_line {
                let a = s.max(ls);
                let b = e.min(le);
                if a < b {
                    buckets[i - first_line].push((a - ls, b - ls, cat));
                }
            }
            if le >= e {
                break;
            }
            i += 1;
        }
    }
    let mut lines: Vec<Vec<HighlightSpan>> = Vec::with_capacity(count);
    let mut buf: Vec<u8> = Vec::new();
    for (offset, bucket) in buckets.into_iter().enumerate() {
        let line_idx = first_line + offset;
        let (ls, le) = match ranges.get(line_idx) {
            Some(&r) => r,
            None => {
                lines.push(Vec::new());
                continue;
            }
        };
        let len = le - ls;
        if bucket.is_empty() || len == 0 {
            lines.push(Vec::new());
            continue;
        }
        buf.clear();
        buf.resize(len, u8::MAX);
        for (a, b, cat) in bucket {
            let a = a.min(len);
            let b = b.min(len);
            if a < b {
                buf[a..b].fill(cat.index());
            }
        }
        let mut spans: Vec<HighlightSpan> = Vec::new();
        let mut j = 0usize;
        while j < len {
            let k = buf[j];
            let mut end = j + 1;
            while end < len && buf[end] == k {
                end += 1;
            }
            if k != u8::MAX {
                let color = colors.color(category_from_index(k));
                if let Some(last) = spans.last_mut() {
                    if last.end == j && last.color == color {
                        last.end = end;
                        j = end;
                        continue;
                    }
                }
                spans.push(HighlightSpan {
                    start: j,
                    end,
                    color,
                });
            }
            j = end;
        }
        lines.push(spans);
    }
    lines
}

/// Highlight `text` (whole document) with tree-sitter, returning the parse state and
/// per-line spans with byte offsets relative to each line's content.
pub fn highlight_full(
    text: &str,
    language: &str,
    theme: &Theme,
) -> Option<(TsState, Vec<Vec<HighlightSpan>>)> {
    let spec = spec_for_key(key_for_language_name(language)?)?;
    let query = spec.compiled_query()?;
    let lang = (spec.language)();
    let mut parser = Parser::new();
    parser.set_language(&lang).ok()?;
    let tree = parser.parse(text, None)?;
    let colors = SyntaxColors::from_theme(theme);
    let ranges = line_ranges(text);
    let captures = collect_captures(query, tree.root_node(), text, None);
    let lines = build_spans(
        &captures,
        &ranges,
        0,
        ranges.len().saturating_sub(1),
        &colors,
    );
    Some((
        TsState {
            key: spec.key,
            tree,
            text: text.to_string(),
        },
        lines,
    ))
}

fn char_to_byte(s: &str, char_idx: usize) -> Option<usize> {
    if char_idx == 0 {
        return Some(0);
    }
    let mut count = 0usize;
    for (b, _) in s.char_indices() {
        if count == char_idx {
            return Some(b);
        }
        count += 1;
    }
    if count == char_idx {
        Some(s.len())
    } else {
        None
    }
}

fn point_at(s: &str, byte: usize) -> tree_sitter::Point {
    let b = byte.min(s.len());
    let prefix = &s.as_bytes()[..b];
    let row = prefix.iter().filter(|&&c| c == b'\n').count();
    let column = match prefix.iter().rposition(|&c| c == b'\n') {
        Some(pos) => b - pos - 1,
        None => b,
    };
    tree_sitter::Point { row, column }
}

fn line_of_byte(ranges: &[(usize, usize)], byte: usize) -> usize {
    let n = ranges.len();
    if n == 0 {
        return 0;
    }
    let idx = ranges.partition_point(|&(ls, _)| ls <= byte);
    idx.saturating_sub(1).min(n - 1)
}

/// Incrementally update the parse tree and highlight spans after a single edit.
/// Returns `false` when a full rebuild is required (line count changed, huge parent
/// node, …) — the caller then falls back to [`highlight_full`].
pub fn highlight_incremental(
    state: &mut TsState,
    spans: &mut [Vec<HighlightSpan>],
    new_text: &str,
    edit: CharEdit,
    theme: &Theme,
) -> bool {
    let Some(spec) = spec_for_key(state.key) else {
        return false;
    };
    let Some(query) = spec.compiled_query() else {
        return false;
    };
    let ranges = line_ranges(new_text);
    if ranges.len() != spans.len() {
        return false;
    }
    let Some(byte_start) = char_to_byte(&state.text, edit.start) else {
        return false;
    };
    let Some(old_end_byte) = char_to_byte(&state.text, edit.old_end) else {
        return false;
    };
    let Some(new_end_byte) = char_to_byte(new_text, edit.new_end) else {
        return false;
    };
    if old_end_byte < byte_start || new_end_byte < byte_start {
        return false;
    }
    let input_edit = tree_sitter::InputEdit {
        start_byte: byte_start,
        old_end_byte,
        new_end_byte,
        start_position: point_at(&state.text, byte_start),
        old_end_position: point_at(&state.text, old_end_byte),
        new_end_position: point_at(new_text, new_end_byte),
    };
    let lang = (spec.language)();
    let mut parser = Parser::new();
    if parser.set_language(&lang).is_err() {
        return false;
    }
    state.tree.edit(&input_edit);
    let Some(new_tree) = parser.parse(new_text, Some(&state.tree)) else {
        return false;
    };
    let changed: Vec<tree_sitter::Range> = state.tree.changed_ranges(&new_tree).collect();

    let mut intervals: Vec<(usize, usize)> = Vec::new();
    let mut hit_limit = false;
    {
        let root = new_tree.root_node();
        let mut add_range = |lo: usize, hi: usize, hit_limit: &mut bool| {
            let mut lo = lo.min(new_text.len());
            let mut hi = hi.min(new_text.len());
            if hi < lo {
                hi = lo;
            }
            // Expand to enclosing nodes so constructs starting before the edit still
            // take part in the query (e.g. the string literal around an inner escape).
            let node = if lo < hi {
                root.descendant_for_byte_range(lo, hi - 1)
            } else {
                root.descendant_for_byte_range(lo, lo)
            };
            if let Some(mut node) = node {
                loop {
                    lo = lo.min(node.start_byte());
                    hi = hi.max(node.end_byte());
                    let Some(parent) = node.parent() else { break };
                    if parent.id() == root.id() {
                        break;
                    }
                    if parent.start_byte() >= lo && parent.end_byte() <= hi {
                        break;
                    }
                    if parent.end_byte() - parent.start_byte() > 64 * 1024 {
                        *hit_limit = true;
                        break;
                    }
                    node = parent;
                }
            }
            let first = line_of_byte(&ranges, lo);
            let last = line_of_byte(&ranges, hi.saturating_sub(1).max(lo));
            intervals.push((first, last));
        };
        add_range(byte_start, new_end_byte, &mut hit_limit);
        for r in &changed {
            add_range(r.start_byte, r.end_byte, &mut hit_limit);
        }
    }
    if hit_limit {
        return false;
    }
    intervals.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in intervals {
        if let Some(last) = merged.last_mut() {
            if a <= last.1.saturating_add(1) {
                last.1 = last.1.max(b);
                continue;
            }
        }
        merged.push((a, b));
    }

    let colors = SyntaxColors::from_theme(theme);
    let mut updated: Vec<(usize, Vec<Vec<HighlightSpan>>)> = Vec::with_capacity(merged.len());
    {
        let root = new_tree.root_node();
        for &(l0, l1) in &merged {
            let byte_lo = ranges[l0].0;
            let byte_hi = if l1 + 1 < ranges.len() {
                ranges[l1 + 1].0
            } else {
                new_text.len()
            };
            let captures = collect_captures(query, root, new_text, Some(byte_lo..byte_hi));
            // A capture reaching outside the queried window means the partial update
            // would be incomplete; fall back to a full rebuild.
            if captures
                .iter()
                .any(|&(_, s, e, _)| s < byte_lo || e > byte_hi)
            {
                return false;
            }
            let lines = build_spans(&captures, &ranges, l0, l1, &colors);
            updated.push((l0, lines));
        }
    }
    for (l0, lines) in updated {
        for (i, line) in lines.into_iter().enumerate() {
            if let Some(slot) = spans.get_mut(l0 + i) {
                *slot = line;
            }
        }
    }
    state.tree = new_tree;
    state.text.clear();
    state.text.push_str(new_text);
    true
}

fn category_from_index(i: u8) -> Category {
    use Category::*;
    const ALL: [Category; 17] = [
        Keyword,
        Type,
        Function,
        String,
        Escape,
        Number,
        Constant,
        Comment,
        Operator,
        Property,
        Variable,
        VariableBuiltin,
        Attribute,
        Tag,
        Module,
        Punctuation,
        Default,
    ];
    ALL.get(i as usize).copied().unwrap_or(Default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_grammar_query_compiles() {
        for spec in SPECS.iter() {
            assert!(
                spec.compiled_query().is_some(),
                "query for {} failed: {:?}",
                spec.key,
                spec.query.get().and_then(|r| r.as_ref().err())
            );
        }
    }

    #[test]
    fn rust_highlighting_produces_categories() {
        let theme = syntect::highlighting::ThemeSet::load_defaults()
            .themes
            .get("base16-ocean.dark")
            .cloned()
            .unwrap();
        let src = "fn main() {\n    // comment\n    let x: i32 = 42;\n    println!(\"hi\");\n}\n";
        let (_state, lines) = highlight_full(src, "Rust", &theme).unwrap();
        assert_eq!(lines.len(), 6);
        // `fn` must be highlighted as a keyword (first span starts at 0).
        assert!(!lines[0].is_empty());
        assert_eq!(lines[0][0].start, 0);
        assert_eq!(lines[0][0].end, 2);
        // Comment line has a span covering the comment.
        assert!(lines[1].iter().any(|s| s.start == 4 && s.end == 14));
        // String literal is highlighted.
        assert!(lines[3].iter().any(|s| s.start <= 13 && s.end >= 17));
    }

    #[test]
    fn names_map_to_grammars() {
        assert_eq!(key_for_language_name("TypeScript"), Some("typescript"));
        assert_eq!(key_for_language_name("TSX"), Some("tsx"));
        assert_eq!(key_for_language_name("C++"), Some("cpp"));
        assert_eq!(
            key_for_language_name("Bourne Again Shell (bash)"),
            Some("bash")
        );
        assert_eq!(key_for_language_name("C#"), Some("c_sharp"));
        assert_eq!(key_for_language_name("Zig"), Some("zig"));
        assert_eq!(display_name_for_extension("tsx"), Some("TSX"));
        assert_eq!(display_name_for_extension("zig"), Some("Zig"));
    }
}
