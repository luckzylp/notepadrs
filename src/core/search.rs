//! Find / replace engine supporting literal, whole-word, case-insensitive and regex modes.

use regex::{Captures, Regex, RegexBuilder};
use ropey::Rope;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// Char index of the match start.
    pub start: usize,
    /// Char index of the match end (exclusive).
    pub end: usize,
    pub start_byte: usize,
    pub end_byte: usize,
}

/// Maximum number of matches collected in one pass.
pub const MATCH_LIMIT: usize = 100_000;

pub struct SearchEngine {
    re: Regex,
    regex_mode: bool,
    /// The original literal query when `regex_mode` is false (used for streaming search).
    literal: Option<String>,
    case_sensitive: bool,
    whole_word: bool,
}

impl std::fmt::Debug for SearchEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchEngine")
            .field("pattern", &self.re.as_str())
            .field("regex_mode", &self.regex_mode)
            .finish()
    }
}

impl SearchEngine {
    pub fn new(query: &str, opts: SearchOptions) -> Result<Self, String> {
        if query.is_empty() {
            return Err("empty search".into());
        }
        if query.len() > 20_000 {
            return Err("search pattern too long".into());
        }
        let body = if opts.regex {
            query.to_string()
        } else {
            regex::escape(query)
        };
        let pattern = if opts.whole_word {
            format!(r"\b(?:{body})\b")
        } else {
            body
        };
        let re = RegexBuilder::new(&pattern)
            .case_insensitive(!opts.case_sensitive)
            .multi_line(true)
            .build()
            .map_err(|e| {
                // Present a compact error message (first line only).
                let msg = e.to_string();
                msg.lines().next().unwrap_or("invalid regex").to_string()
            })?;
        Ok(Self {
            re,
            regex_mode: opts.regex,
            literal: if opts.regex {
                None
            } else {
                Some(query.to_string())
            },
            case_sensitive: opts.case_sensitive,
            whole_word: opts.whole_word,
        })
    }

    /// All matches in `text`, converted to char indices. Zero-length matches (for
    /// example `^`, `$` or `\b`) are included so regex replacements can insert text
    /// at those positions.
    pub fn find_all(&self, text: &str, limit: usize) -> Vec<Match> {
        let mut out = Vec::new();
        if text.is_empty() {
            return out;
        }
        let map = char_to_byte_map(text);
        for m in self.re.find_iter(text) {
            out.push(Match {
                start: byte_to_char(&map, m.start()),
                end: byte_to_char(&map, m.end()),
                start_byte: m.start(),
                end_byte: m.end(),
            });
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    // ------------------------------------------------------------------
    // Streaming (chunked) search over a `Rope` for large documents
    // ------------------------------------------------------------------

    /// Find all matches in a rope without materializing the whole text (zero-length
    /// matches are included). Literal queries are matched exactly across chunk
    /// boundaries; regex queries are scanned in large overlapping blocks (8 MiB+ ropes)
    /// so memory stays bounded.
    pub fn find_all_rope(&self, rope: &Rope, limit: usize) -> Vec<Match> {
        let mut out = Vec::new();
        self.scan_rope(rope, None, limit, &mut |m, _| out.push(m));
        out
    }

    /// Matches paired with their expanded replacement text, streaming over a rope.
    pub fn replacements_in_rope(
        &self,
        rope: &Rope,
        replacement: &str,
        limit: usize,
    ) -> Vec<(Match, String)> {
        let mut out = Vec::new();
        self.scan_rope(rope, Some(replacement), limit, &mut |m, rep| {
            out.push((m, rep))
        });
        out
    }

    /// Expand the replacement for one match whose text lives in `rope`.
    /// In regex mode the matched slice is re-matched against the pattern so capture
    /// groups (`$1`, `${name}`) are expanded without copying the whole document.
    pub fn expand_for_match(&self, rope: &Rope, m: &Match, replacement: &str) -> String {
        if !self.regex_mode {
            return replacement.to_string();
        }
        let slice = rope.slice(m.start..m.end).to_string();
        if let Some(caps) = self.re.captures(&slice) {
            if let Some(g0) = caps.get(0) {
                if g0.start() == 0 && g0.end() == slice.len() {
                    let template = unescape_replacement(replacement);
                    let mut out = String::new();
                    caps.expand(&template, &mut out);
                    return out;
                }
            }
        }
        replacement.to_string()
    }

    fn expand_for_caps(&self, caps: &Captures<'_>, replacement: &str) -> String {
        if self.regex_mode {
            let template = unescape_replacement(replacement);
            expand_caps(caps, &template)
        } else {
            replacement.to_string()
        }
    }

    fn scan_rope(
        &self,
        rope: &Rope,
        replacement: Option<&str>,
        limit: usize,
        on: &mut dyn FnMut(Match, String),
    ) {
        if rope.len_bytes() == 0 || limit == 0 {
            return;
        }
        // The literal fast path is exact only for plain case-sensitive, non-word-boundary
        // queries. Everything else (case-insensitive, whole-word) uses the regex scanner,
        // which handles Unicode case folding and is still chunked for large ropes.
        let plain_literal = self.literal.is_some() && self.case_sensitive && !self.whole_word;
        if plain_literal {
            self.scan_literal_rope(rope, replacement, limit, on);
        } else {
            self.scan_regex_rope(rope, replacement, limit, on);
        }
    }

    fn scan_literal_rope(
        &self,
        rope: &Rope,
        replacement: Option<&str>,
        limit: usize,
        on: &mut dyn FnMut(Match, String),
    ) {
        let needle = match self.literal.as_deref() {
            Some(n) if !n.is_empty() => n,
            _ => return,
        };
        let needle_chars = needle.chars().count();
        let needle_len = needle.len();
        let carry_max = needle_len.saturating_sub(1);
        let mut win = String::new();
        let mut win_start_byte = 0usize;
        let mut win_start_char = 0usize;
        let mut last_end_byte = 0usize;
        let mut count = 0usize;
        for chunk in rope.chunks() {
            win.push_str(chunk);
            let ascii = win.is_ascii();
            // Start searching after the previously accepted match.
            let mut from = last_end_byte.saturating_sub(win_start_byte).min(win.len());
            while from < win.len() && !win.is_char_boundary(from) {
                from += 1;
            }
            let mut char_cursor_local = from;
            let mut char_cursor = if ascii {
                win_start_char + from
            } else {
                win_start_char + win[..from].chars().count()
            };
            let mut pos = from;
            while pos + needle_len <= win.len() {
                match win[pos..].find(needle) {
                    Some(rel) => {
                        let m_local = pos + rel;
                        let g_start = win_start_byte + m_local;
                        if g_start < last_end_byte {
                            pos = m_local + 1;
                            while pos < win.len() && !win.is_char_boundary(pos) {
                                pos += 1;
                            }
                            continue;
                        }
                        let start_char = if ascii {
                            win_start_char + m_local
                        } else {
                            char_cursor += win[char_cursor_local..m_local].chars().count();
                            let start_char = char_cursor;
                            char_cursor_local = m_local;
                            char_cursor = start_char;
                            start_char
                        };
                        let g_end = g_start + needle_len;
                        let rep = replacement.map(|r| r.to_string()).unwrap_or_default();
                        on(
                            Match {
                                start: start_char,
                                end: start_char + needle_chars,
                                start_byte: g_start,
                                end_byte: g_end,
                            },
                            rep,
                        );
                        last_end_byte = g_end;
                        count += 1;
                        if count >= limit {
                            return;
                        }
                        pos = m_local + needle_len;
                    }
                    None => break,
                }
            }
            // Keep a suffix shorter than the needle as carry-over for the next chunk.
            let mut cut = win.len().saturating_sub(carry_max);
            while cut < win.len() && !win.is_char_boundary(cut) {
                cut += 1;
            }
            if cut > 0 {
                win_start_char += if ascii {
                    cut
                } else {
                    win[..cut].chars().count()
                };
                win_start_byte += cut;
                win.drain(..cut);
            }
        }
    }

    fn scan_regex_rope(
        &self,
        rope: &Rope,
        replacement: Option<&str>,
        limit: usize,
        on: &mut dyn FnMut(Match, String),
    ) {
        const WHOLE_LIMIT: usize = 4 * 1024 * 1024;
        const OVERLAP: usize = 64 * 1024;
        const FILL: usize = 256 * 1024;
        if rope.len_bytes() <= WHOLE_LIMIT {
            let text = rope.to_string();
            self.scan_regex_slice(&text, replacement, limit, on);
            return;
        }
        let mut chunks = rope.chunks().peekable();
        let mut window = String::new();
        let mut win_start_byte = 0usize;
        let mut win_start_char = 0usize;
        // Global byte offset: the next accepted match must start at or after it.
        let mut min_start_byte = 0usize;
        let mut eof = false;
        let mut force_pull = false;
        let mut count = 0usize;
        loop {
            while !eof && (window.len() < FILL + OVERLAP || force_pull) {
                force_pull = false;
                match chunks.next() {
                    Some(c) => window.push_str(c),
                    None => {
                        eof = true;
                        break;
                    }
                }
                if window.len() >= FILL + OVERLAP {
                    break;
                }
            }
            if window.is_empty() {
                break;
            }
            let mut boundary = if eof {
                window.len()
            } else {
                window.len().saturating_sub(OVERLAP)
            };
            while boundary > 0 && !window.is_char_boundary(boundary) {
                boundary -= 1;
            }
            let mut drop_local = boundary;
            let ascii = window.is_ascii();
            let mut char_cursor_local = 0usize;
            let mut char_cursor = win_start_char;
            for caps in self.re.captures_iter(&window) {
                let Some(m) = caps.get(0) else { continue };
                let ls = m.start();
                let le = m.end();
                let g_start = win_start_byte + ls;
                if g_start < min_start_byte {
                    continue;
                }
                if le > boundary && !eof {
                    // The match may grow with more input: keep it for the next window.
                    drop_local = ls.min(boundary);
                    break;
                }
                let (start_char, matched_chars) = if ascii {
                    (win_start_char + ls, le - ls)
                } else {
                    char_cursor += window[char_cursor_local..ls].chars().count();
                    let start_char = char_cursor;
                    let matched_chars = m.as_str().chars().count();
                    char_cursor_local = ls;
                    char_cursor = start_char;
                    (start_char, matched_chars)
                };
                let g_end = win_start_byte + le;
                let rep = replacement
                    .map(|r| self.expand_for_caps(&caps, r))
                    .unwrap_or_default();
                // A zero-length match must advance by at least one byte so the next
                // window does not accept the same empty match again.
                min_start_byte = if ls == le { g_end + 1 } else { g_end };
                on(
                    Match {
                        start: start_char,
                        end: start_char + matched_chars,
                        start_byte: g_start,
                        end_byte: g_end,
                    },
                    rep,
                );
                count += 1;
                if count >= limit {
                    return;
                }
            }
            if eof {
                break;
            }
            // Start the next window on a line boundary so `^`, `$` and `\b` see the
            // same context as they do in the full text (the local haystack start must
            // not act as an extra anchor).
            if let Some(rel) = window[..drop_local.min(window.len())].rfind('\n') {
                drop_local = rel + 1;
            }
            if drop_local == 0 {
                force_pull = true;
            }
            let dropped_chars = if ascii {
                drop_local
            } else {
                window[..drop_local].chars().count()
            };
            window.drain(..drop_local);
            win_start_byte += drop_local;
            win_start_char += dropped_chars;
        }
    }

    fn scan_regex_slice(
        &self,
        text: &str,
        replacement: Option<&str>,
        limit: usize,
        on: &mut dyn FnMut(Match, String),
    ) {
        let mut count = 0usize;
        let ascii = text.is_ascii();
        let mut char_cursor_byte = 0usize;
        let mut char_cursor = 0usize;
        for caps in self.re.captures_iter(text) {
            let Some(m) = caps.get(0) else { continue };
            let (start_char, matched_chars) = if ascii {
                (m.start(), m.end() - m.start())
            } else {
                char_cursor += text[char_cursor_byte..m.start()].chars().count();
                let start_char = char_cursor;
                let matched_chars = m.as_str().chars().count();
                char_cursor_byte = m.start();
                char_cursor = start_char;
                (start_char, matched_chars)
            };
            let rep = replacement
                .map(|r| self.expand_for_caps(&caps, r))
                .unwrap_or_default();
            on(
                Match {
                    start: start_char,
                    end: start_char + matched_chars,
                    start_byte: m.start(),
                    end_byte: m.end(),
                },
                rep,
            );
            count += 1;
            if count >= limit {
                return;
            }
        }
    }

    /// Expand the replacement string for one specific match (supports `$1`, `${name}` in
    /// regex mode; literal replacement is returned as-is in literal mode).
    pub fn expand_at(&self, text: &str, m: &Match, replacement: &str) -> String {
        if !self.regex_mode {
            return replacement.to_string();
        }
        let template = unescape_replacement(replacement);
        for caps in self.re.captures_iter(text) {
            if let Some(g) = caps.get(0) {
                if g.start() == m.start_byte && g.end() == m.end_byte {
                    let mut out = String::new();
                    caps.expand(&template, &mut out);
                    return out;
                }
            }
        }
        replacement.to_string()
    }

    /// Matches paired with their expanded replacement text.
    pub fn replacements(
        &self,
        text: &str,
        replacement: &str,
        limit: usize,
    ) -> Vec<(Match, String)> {
        let mut out = Vec::new();
        if text.is_empty() {
            return out;
        }
        let map = char_to_byte_map(text);
        let template = unescape_replacement(replacement);
        let mut buf = String::new();
        for caps in self.re.captures_iter(text) {
            let Some(m) = caps.get(0) else { continue };
            let new_text = if self.regex_mode {
                buf.clear();
                caps.expand(&template, &mut buf);
                buf.clone()
            } else {
                replacement.to_string()
            };
            out.push((
                Match {
                    start: byte_to_char(&map, m.start()),
                    end: byte_to_char(&map, m.end()),
                    start_byte: m.start(),
                    end_byte: m.end(),
                },
                new_text,
            ));
            if out.len() >= limit {
                break;
            }
        }
        out
    }
}

/// Expand backslash escapes in a regex replacement template.
///
/// `\n`, `\r`, `\t`, `\0`, `\\`, `\xHH`, `\uHHHH` and `\u{...}` become their
/// characters; `\$` becomes a literal `$`; any other `\x` sequence is kept verbatim.
/// Runs on the template before capture groups are expanded, so backslashes that come
/// from captured text are never rewritten.
fn unescape_replacement(src: &str) -> String {
    if !src.contains('\\') {
        return src.to_string();
    }
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' || i + 1 >= chars.len() {
            out.push(c);
            i += 1;
            continue;
        }
        match chars[i + 1] {
            'n' => {
                out.push('\n');
                i += 2;
            }
            'r' => {
                out.push('\r');
                i += 2;
            }
            't' => {
                out.push('\t');
                i += 2;
            }
            '0' => {
                out.push('\0');
                i += 2;
            }
            '\\' => {
                out.push('\\');
                i += 2;
            }
            '$' => {
                // The regex crate writes a literal `$` as `$$` in expansions.
                out.push_str("$$");
                i += 2;
            }
            'x' => {
                if let Some((ch, used)) = parse_hex_escape(&chars[i + 2..], 2) {
                    out.push(ch);
                    i += 2 + used;
                } else {
                    out.push('\\');
                    i += 1;
                }
            }
            'u' => {
                if i + 2 < chars.len() && chars[i + 2] == '{' {
                    let closed = chars[i + 3..].iter().position(|&ch| ch == '}');
                    let parsed = closed.and_then(|end| {
                        let hex: String = chars[i + 3..i + 3 + end].iter().collect();
                        let value = u32::from_str_radix(&hex, 16).ok()?;
                        let ch = char::from_u32(value)?;
                        Some((ch, end + 2))
                    });
                    if let Some((ch, used)) = parsed {
                        out.push(ch);
                        i += 2 + used;
                    } else {
                        out.push('\\');
                        i += 1;
                    }
                } else if let Some((ch, used)) = parse_hex_escape(&chars[i + 2..], 4) {
                    out.push(ch);
                    i += 2 + used;
                } else {
                    out.push('\\');
                    i += 1;
                }
            }
            _ => {
                out.push('\\');
                i += 1;
            }
        }
    }
    out
}

fn parse_hex_escape(chars: &[char], digits: usize) -> Option<(char, usize)> {
    if chars.len() < digits || !chars[..digits].iter().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let hex: String = chars[..digits].iter().collect();
    let value = u32::from_str_radix(&hex, 16).ok()?;
    char::from_u32(value).map(|ch| (ch, digits))
}

fn expand_caps(caps: &Captures<'_>, replacement: &str) -> String {
    let mut out = String::new();
    caps.expand(replacement, &mut out);
    out
}

/// Expand `replacement` for the single match `m` (see [`SearchEngine::expand_at`]).
pub fn expand_replacement(
    query: &str,
    opts: SearchOptions,
    text: &str,
    m: &Match,
    replacement: &str,
) -> String {
    match SearchEngine::new(query, opts) {
        Ok(engine) => engine.expand_at(text, m, replacement),
        Err(_) => replacement.to_string(),
    }
}

/// Map char index → byte index. Length is `text.chars().count() + 1`.
pub fn char_to_byte_map(text: &str) -> Vec<usize> {
    let mut map: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
    map.push(text.len());
    map
}

/// Convert a byte offset (must be on a char boundary) to a char index.
pub fn byte_to_char(map: &[usize], byte: usize) -> usize {
    match map.binary_search(&byte) {
        Ok(i) => i,
        Err(i) => i.min(map.len().saturating_sub(1)),
    }
}

/// Find the next match index.
///
/// - forward: first match with `start >= from`
/// - backward: last match with `start < from`
///
/// If nothing fits and `wrap` is true, wrap around to the other end.
pub fn next_match(matches: &[Match], from: usize, forward: bool, wrap: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    if forward {
        if let Some(i) = matches.iter().position(|m| m.start >= from) {
            return Some(i);
        }
        if wrap {
            return Some(0);
        }
    } else if let Some(i) = matches.iter().rposition(|m| m.start < from) {
        return Some(i);
    } else if wrap {
        return Some(matches.len() - 1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_case_insensitive() {
        let eng = SearchEngine::new("foo", SearchOptions::default()).unwrap();
        let text = "Foo bar foo FOO";
        let ms = eng.find_all(text, MATCH_LIMIT);
        assert_eq!(ms.len(), 3);
        assert_eq!((ms[0].start, ms[0].end), (0, 3));
        assert_eq!((ms[1].start, ms[1].end), (8, 11));
        assert_eq!((ms[2].start, ms[2].end), (12, 15));
    }

    #[test]
    fn case_sensitive() {
        let opts = SearchOptions {
            case_sensitive: true,
            ..Default::default()
        };
        let eng = SearchEngine::new("foo", opts).unwrap();
        let ms = eng.find_all("Foo foo FOO", MATCH_LIMIT);
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].start, 4);
    }

    #[test]
    fn whole_word() {
        let opts = SearchOptions {
            whole_word: true,
            ..Default::default()
        };
        let eng = SearchEngine::new("cat", opts).unwrap();
        let ms = eng.find_all("cat catalog cat_x cat", MATCH_LIMIT);
        assert_eq!(ms.len(), 2);
        assert_eq!((ms[0].start, ms[1].start), (0, 18));
    }

    #[test]
    fn regex_with_groups() {
        let opts = SearchOptions {
            regex: true,
            case_sensitive: true,
            whole_word: false,
        };
        let eng = SearchEngine::new(r"(\w+)@(\w+)", opts).unwrap();
        let reps = eng.replacements("mail a@b and c@d", "$2:$1", MATCH_LIMIT);
        assert_eq!(reps.len(), 2);
        assert_eq!(reps[0].1, "b:a");
        assert_eq!(reps[1].1, "d:c");
        assert_eq!((reps[0].0.start, reps[0].0.end), (5, 8));
        assert_eq!((reps[1].0.start, reps[1].0.end), (13, 16));
    }

    #[test]
    fn expand_replacement_for_single_match() {
        let opts = SearchOptions {
            regex: true,
            case_sensitive: true,
            whole_word: false,
        };
        let text = "mail a@b and c@d";
        let ms = SearchEngine::new(r"(\w+)@(\w+)", opts)
            .unwrap()
            .find_all(text, MATCH_LIMIT);
        assert_eq!(
            expand_replacement(r"(\w+)@(\w+)", opts, text, &ms[0], "$2:$1"),
            "b:a"
        );
        assert_eq!(
            expand_replacement(r"(\w+)@(\w+)", opts, text, &ms[1], "$2:$1"),
            "d:c"
        );
        let lit = SearchOptions::default();
        let lms = SearchEngine::new("a", lit)
            .unwrap()
            .find_all(text, MATCH_LIMIT);
        assert_eq!(expand_replacement("a", lit, text, &lms[0], "$1"), "$1");
    }

    #[test]
    fn invalid_regex_is_reported() {
        let opts = SearchOptions {
            regex: true,
            ..Default::default()
        };
        assert!(SearchEngine::new("(unclosed", opts).is_err());
        assert!(SearchEngine::new("", opts).is_err());
    }

    #[test]
    fn unicode_offsets() {
        let opts = SearchOptions::default();
        let eng = SearchEngine::new("世界", opts).unwrap();
        let text = "你好世界 hello 世界";
        let ms = eng.find_all(text, MATCH_LIMIT);
        assert_eq!(ms.len(), 2);
        assert_eq!((ms[0].start, ms[0].end), (2, 4));
        assert_eq!((ms[1].start, ms[1].end), (11, 13));
        // Char indices really slice the right text.
        let chars: Vec<char> = text.chars().collect();
        let s: String = chars[ms[1].start..ms[1].end].iter().collect();
        assert_eq!(s, "世界");
    }

    #[test]
    fn special_chars_are_escaped_in_literal_mode() {
        let eng = SearchEngine::new("a.b[0]", SearchOptions::default()).unwrap();
        let ms = eng.find_all("a.b[0] axb0 a.b[0]", MATCH_LIMIT);
        assert_eq!(ms.len(), 2);
    }

    #[test]
    fn next_match_wraps() {
        let eng = SearchEngine::new("x", SearchOptions::default()).unwrap();
        let ms = eng.find_all("x a x b x", MATCH_LIMIT);
        assert_eq!(next_match(&ms, 1, true, true), Some(1));
        assert_eq!(next_match(&ms, 9, true, true), Some(0));
        assert_eq!(next_match(&ms, 99, true, true), Some(0));
        assert_eq!(next_match(&ms, 99, true, false), None);
        assert_eq!(next_match(&ms, 9, false, true), Some(2));
        assert_eq!(next_match(&ms, 1, false, true), Some(0));
        assert_eq!(next_match(&ms, 0, false, true), Some(2));
        assert_eq!(next_match(&ms, 99, false, false), Some(2));
    }

    #[test]
    fn rope_literal_search_matches_naive_across_chunks() {
        let mut text = String::new();
        let mut line_i = 0usize;
        while text.len() < 260_000 {
            for _ in 0..(line_i % 37) {
                text.push('p');
            }
            text.push_str("NEEDLE");
            text.push_str(" padding text here ");
            line_i += 1;
            if line_i.is_multiple_of(10) {
                text.push('\n');
            }
        }
        let rope = Rope::from_str(&text);
        let opts = SearchOptions {
            case_sensitive: true,
            ..Default::default()
        };
        let eng = SearchEngine::new("NEEDLE", opts).unwrap();
        let via_rope = eng.find_all_rope(&rope, MATCH_LIMIT);
        let naive = eng.find_all(&text, MATCH_LIMIT);
        assert!(naive.len() > 5000);
        assert_eq!(via_rope, naive);
        for m in via_rope.iter().take(50) {
            assert_eq!(rope.slice(m.start..m.end).to_string(), "NEEDLE");
        }
    }

    #[test]
    fn rope_literal_needle_on_leaf_boundaries() {
        let opts = SearchOptions {
            case_sensitive: true,
            ..Default::default()
        };
        let eng = SearchEngine::new("世界NEEDLE", opts).unwrap();
        for k in [100usize, 1022, 1023, 1024, 1025, 2047, 2048, 4095, 65534] {
            let mut text: String = "x".repeat(k);
            text.push_str("世界NEEDLE");
            text.push_str(&"尾".repeat(3000));
            let rope = Rope::from_str(&text);
            let ms = eng.find_all_rope(&rope, MATCH_LIMIT);
            assert_eq!(ms.len(), 1, "k={k}");
            assert_eq!(ms[0].start, k, "k={k}");
            assert_eq!(ms[0].end, k + 8, "k={k}");
            assert_eq!(rope.slice(ms[0].start..ms[0].end).to_string(), "世界NEEDLE");
        }
    }

    #[test]
    fn rope_regex_search_and_replacements_large_path() {
        // > 4 MiB forces the chunked regex scanner.
        let mut text = String::new();
        let mut expected_starts = Vec::new();
        let mut row = 0usize;
        while text.len() < 4_400_000 {
            if row % 5000 == 77 {
                expected_starts.push(text.chars().count());
                text.push_str("KEY(123)\nrow");
            } else {
                text.push_str("plain line of text to fill the file with content\n");
            }
            row += 1;
        }
        assert!(expected_starts.len() >= 4, "{}", expected_starts.len());
        let rope = Rope::from_str(&text);
        let opts = SearchOptions {
            regex: true,
            case_sensitive: true,
            whole_word: false,
        };
        let eng = SearchEngine::new(r"KEY\((\d+)\)\nrow", opts).unwrap();
        let ms = eng.find_all_rope(&rope, MATCH_LIMIT);
        assert_eq!(ms.len(), expected_starts.len());
        for (m, &st) in ms.iter().zip(expected_starts.iter()) {
            assert_eq!(m.start, st);
            assert_eq!(m.end, st + "KEY(123)\nrow".chars().count());
            assert_eq!(rope.slice(m.start..m.end).to_string(), "KEY(123)\nrow");
        }
        let reps = eng.replacements_in_rope(&rope, "row:$1", MATCH_LIMIT);
        assert_eq!(reps.len(), expected_starts.len());
        assert!(reps.iter().all(|(_, r)| r == "row:123"));
        // Single-match expansion on the rope must agree.
        assert_eq!(eng.expand_for_match(&rope, &ms[0], "row:$1"), "row:123");
    }

    #[test]
    fn zero_length_matches_are_supported() {
        let opts = SearchOptions {
            regex: true,
            case_sensitive: true,
            whole_word: false,
        };
        let eng = SearchEngine::new(r"^", opts).unwrap();
        let text = "one\ntwo\nthree";
        let ms = eng.find_all(text, MATCH_LIMIT);
        let spans: Vec<(usize, usize)> = ms.iter().map(|m| (m.start, m.end)).collect();
        assert_eq!(spans, vec![(0, 0), (4, 4), (8, 8)]);
        let reps = eng.replacements(text, "> ", MATCH_LIMIT);
        assert_eq!(reps.len(), 3);
        assert!(reps.iter().all(|(m, r)| m.start == m.end && r == "> "));
        assert_eq!(
            eng.expand_at(text, &ms[1], "> "),
            "> ",
            "empty matches expand their replacement too"
        );

        // A pattern that matches empty at every position is found at each boundary.
        let eng = SearchEngine::new(r"x*", opts).unwrap();
        let ms = eng.find_all("ab", MATCH_LIMIT);
        assert_eq!(ms.len(), 3);
        assert_eq!(
            ms.iter().map(|m| m.start).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );

        // Word boundaries are zero-length too.
        let eng = SearchEngine::new(r"\b", opts).unwrap();
        let ms = eng.find_all("hi there", MATCH_LIMIT);
        assert_eq!(ms.len(), 4);
    }

    #[test]
    fn regex_replacement_escapes_and_literal_dollar() {
        let opts = SearchOptions {
            regex: true,
            case_sensitive: true,
            whole_word: false,
        };
        let eng = SearchEngine::new(r"(\w+)", opts).unwrap();
        let text = "ab cd";
        let reps = eng.replacements(text, r"[$1]\n\t", MATCH_LIMIT);
        assert_eq!(reps.len(), 2);
        assert_eq!(reps[0].1, "[ab]\n\t");
        assert_eq!(reps[1].1, "[cd]\n\t");
        // `\$` yields a literal dollar; `$$` works as well.
        assert_eq!(eng.replacements(text, r"\$1", MATCH_LIMIT)[0].1, "$1");
        assert_eq!(eng.replacements(text, r"$$1", MATCH_LIMIT)[0].1, "$1");
        // `\\` before a group keeps a literal backslash before the expansion.
        assert_eq!(eng.replacements(text, r"\\$1", MATCH_LIMIT)[0].1, "\\ab");
        // Escaped backslash followed by `n` stays literal.
        assert_eq!(eng.replacements(text, r"\\n", MATCH_LIMIT)[0].1, "\\n");
        // Hex and unicode escapes.
        let one = SearchEngine::new("a", opts).unwrap();
        assert_eq!(
            one.replacements("a", r"\x41\u0042\u{43}", MATCH_LIMIT)[0].1,
            "ABC"
        );
        // Unknown escapes are kept verbatim.
        assert_eq!(one.replacements("a", r"\q", MATCH_LIMIT)[0].1, r"\q");
        // Backslashes produced by captured text are not rewritten.
        let cap = SearchEngine::new(r"(a)", opts).unwrap();
        assert_eq!(cap.replacements("a", r"<$1\n>", MATCH_LIMIT)[0].1, "<a\n>");
        // Literal mode leaves escapes and dollars untouched.
        let lit = SearchEngine::new("a", SearchOptions::default()).unwrap();
        assert_eq!(lit.replacements("a", r"\n$1", MATCH_LIMIT)[0].1, r"\n$1");
    }

    #[test]
    fn rope_regex_zero_length_matches_across_chunks() {
        let mut text = String::new();
        let mut rows = 0usize;
        while text.len() < 4_300_000 {
            text.push_str("0123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789\n");
            rows += 1;
        }
        let rope = Rope::from_str(&text);
        let opts = SearchOptions {
            regex: true,
            case_sensitive: true,
            whole_word: false,
        };
        let eng = SearchEngine::new(r"^", opts).unwrap();
        let via_rope = eng.find_all_rope(&rope, MATCH_LIMIT);
        let naive = eng.find_all(&text, MATCH_LIMIT);
        assert!(rows > 1000);
        assert_eq!(via_rope.len(), rows + 1, "one match per line start");
        assert_eq!(via_rope, naive);
        let reps = eng.replacements_in_rope(&rope, "> ", 10);
        assert_eq!(reps.len(), 10);
        assert!(reps.iter().all(|(_, r)| r == "> "));
    }
}
