//! Streaming file I/O for documents of any size.
//!
//! Files are decoded and encoded incrementally in fixed-size chunks (never loading the
//! whole file into a single `String` / `Vec<u8>`), so memory usage stays proportional to
//! the rope plus a few chunk buffers even for multi-hundred-megabyte files.
//!
//! Supported encodings: UTF-8, UTF-8 with BOM, UTF-8 (lossy fallback for invalid bytes),
//! UTF-16 LE and UTF-16 BE. Line endings (LF, CRLF, CR) are detected while decoding and
//! normalized to LF in memory; saving converts back to the document's EOL style.

use crate::core::document::{Encoding, Eol, rope_contains_cjk};
use ropey::{Rope, RopeBuilder};
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::Path;

/// Chunk size used for streaming reads and writes.
pub const IO_CHUNK: usize = 64 * 1024;
/// Files larger than this many characters are treated as "large files": syntax
/// highlighting and word wrap are disabled to keep the UI responsive.
pub const LARGE_FILE_CHARS: usize = 2_000_000;
/// Number of decoded bytes inspected for NUL bytes when rejecting binaries.
const BINARY_PROBE_LIMIT: usize = 8192;

#[derive(Debug)]
pub struct LoadedFile {
    pub rope: Rope,
    pub eol: Eol,
    pub encoding: Encoding,
    pub has_cjk: bool,
    /// Size of the file on disk in bytes.
    pub disk_bytes: u64,
}

/// Human readable byte size ("1.2 MB").
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if v >= 100.0 {
        format!("{v:.0} {}", UNITS[unit])
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

// ---------------------------------------------------------------------------
// Incremental decoders
// ---------------------------------------------------------------------------

/// Incrementally decodes UTF-8 bytes from arbitrary chunk boundaries. Invalid sequences
/// are replaced with U+FFFD (lossy) and flagged via `had_error`.
#[derive(Default)]
pub struct Utf8Chunker {
    carry: Vec<u8>,
    pub had_error: bool,
}

impl Utf8Chunker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &[u8], out: &mut String) {
        if chunk.is_empty() {
            return;
        }
        if self.carry.is_empty() {
            decode_utf8_piece(chunk, out, &mut self.carry, &mut self.had_error);
        } else {
            let mut combined = std::mem::take(&mut self.carry);
            combined.extend_from_slice(chunk);
            decode_utf8_piece(&combined, out, &mut self.carry, &mut self.had_error);
        }
    }

    /// Flush any trailing incomplete sequence as a replacement character.
    pub fn finish(&mut self, out: &mut String) {
        if !self.carry.is_empty() {
            self.carry.clear();
            self.had_error = true;
            out.push('\u{FFFD}');
        }
    }
}

fn decode_utf8_piece(
    mut bytes: &[u8],
    out: &mut String,
    carry: &mut Vec<u8>,
    had_error: &mut bool,
) {
    loop {
        if bytes.is_empty() {
            return;
        }
        match std::str::from_utf8(bytes) {
            Ok(s) => {
                out.push_str(s);
                return;
            }
            Err(err) => {
                let valid = err.valid_up_to();
                if valid > 0 {
                    // SAFETY: `valid_up_to` guarantees this prefix is valid UTF-8.
                    let s = unsafe { std::str::from_utf8_unchecked(&bytes[..valid]) };
                    out.push_str(s);
                }
                match err.error_len() {
                    Some(bad) => {
                        out.push('\u{FFFD}');
                        *had_error = true;
                        bytes = &bytes[valid + bad..];
                    }
                    None => {
                        // Incomplete code point at the end: carry it to the next chunk.
                        carry.extend_from_slice(&bytes[valid..]);
                        return;
                    }
                }
            }
        }
    }
}

/// Incrementally decodes UTF-16 (LE or BE) bytes across arbitrary chunk boundaries.
pub struct Utf16Chunker {
    little_endian: bool,
    pending_byte: Option<u8>,
    pending_unit: Option<u16>,
    pub had_error: bool,
}

impl Utf16Chunker {
    pub fn new(little_endian: bool) -> Self {
        Self {
            little_endian,
            pending_byte: None,
            pending_unit: None,
            had_error: false,
        }
    }

    #[inline]
    fn push_unit(&mut self, u: u16, out: &mut String) {
        if let Some(high) = self.pending_unit.take() {
            if (0xDC00..=0xDFFF).contains(&u) {
                let cp = 0x10000 + (((high as u32 - 0xD800) << 10) | (u as u32 - 0xDC00));
                if let Some(ch) = char::from_u32(cp) {
                    out.push(ch);
                    return;
                }
            }
            out.push('\u{FFFD}');
            self.had_error = true;
        }
        if (0xD800..=0xDBFF).contains(&u) {
            self.pending_unit = Some(u);
        } else if (0xDC00..=0xDFFF).contains(&u) {
            out.push('\u{FFFD}');
            self.had_error = true;
        } else {
            // SAFETY-free: non-surrogate u16 is always a valid scalar value.
            out.push(char::from_u32(u as u32).unwrap_or('\u{FFFD}'));
        }
    }

    pub fn push(&mut self, chunk: &[u8], out: &mut String) {
        if chunk.is_empty() {
            return;
        }
        out.reserve(chunk.len());
        let le = self.little_endian;
        let mut i = 0usize;
        if let Some(b) = self.pending_byte.take() {
            self.push_unit(decode_unit(b, chunk[0], le), out);
            i = 1;
        }
        while i + 1 < chunk.len() {
            let u = if le {
                u16::from_le_bytes([chunk[i], chunk[i + 1]])
            } else {
                u16::from_be_bytes([chunk[i], chunk[i + 1]])
            };
            self.push_unit(u, out);
            i += 2;
        }
        if i < chunk.len() {
            self.pending_byte = Some(chunk[i]);
        }
    }

    pub fn finish(&mut self, out: &mut String) {
        if self.pending_unit.take().is_some() || self.pending_byte.take().is_some() {
            self.had_error = true;
            out.push('\u{FFFD}');
        }
    }
}

#[inline]
fn decode_unit(first: u8, second: u8, little_endian: bool) -> u16 {
    if little_endian {
        u16::from_le_bytes([first, second])
    } else {
        u16::from_be_bytes([first, second])
    }
}

// ---------------------------------------------------------------------------
// Line ending scanning + normalization
// ---------------------------------------------------------------------------

#[derive(Default)]
struct EolScanner {
    pending_cr: bool,
    crlf: usize,
    lf: usize,
    cr: usize,
    /// Saw a UTF-8 lead byte that could start a CJK character.
    wide_seen: bool,
}

impl EolScanner {
    /// Append `text` to `out` with CRLF / CR normalized to LF, counting line endings.
    fn feed(&mut self, text: &str, out: &mut String) {
        if text.is_empty() {
            return;
        }
        // Fast path: bulk-copy runs between line breaks and scan raw bytes, only
        // touching line terminators (avoids per-character UTF-8 push overhead).
        if !self.pending_cr {
            out.reserve(text.len());
            let bytes = text.as_bytes();
            let mut start = 0usize;
            let mut i = 0usize;
            while i < bytes.len() {
                match bytes[i] {
                    b'\r' => {
                        if i + 1 < bytes.len() {
                            out.push_str(&text[start..i]);
                            out.push('\n');
                            if bytes[i + 1] == b'\n' {
                                self.crlf += 1;
                                i += 2;
                            } else {
                                self.cr += 1;
                                i += 1;
                            }
                            start = i;
                        } else {
                            // Trailing CR: the next chunk decides between CR and CRLF.
                            out.push_str(&text[start..i]);
                            self.pending_cr = true;
                            return;
                        }
                    }
                    b'\n' => {
                        self.lf += 1;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            if start < text.len() {
                out.push_str(&text[start..]);
            }
            return;
        }
        out.reserve(text.len());
        for ch in text.chars() {
            if self.pending_cr {
                self.pending_cr = false;
                if ch == '\n' {
                    self.crlf += 1;
                    out.push('\n');
                    continue;
                }
                self.cr += 1;
                out.push('\n');
            }
            match ch {
                '\r' => self.pending_cr = true,
                '\n' => {
                    self.lf += 1;
                    out.push('\n');
                }
                other => out.push(other),
            }
        }
    }

    fn finish(&mut self, out: &mut String) {
        if self.pending_cr {
            self.pending_cr = false;
            self.cr += 1;
            out.push('\n');
        }
    }

    fn eol(&self) -> Eol {
        if self.crlf >= self.lf && self.crlf >= self.cr && self.crlf > 0 {
            Eol::Crlf
        } else if self.cr > self.lf && self.cr > 0 {
            Eol::Cr
        } else {
            Eol::Lf
        }
    }
}

// ---------------------------------------------------------------------------
// Streaming load
// ---------------------------------------------------------------------------

/// Append decoded text to the rope, copying only when CR/CRLF normalization is
/// actually needed. The common LF-only path scans once and appends the chunk as-is.
fn push_text(
    raw: &str,
    scanner: &mut EolScanner,
    builder: &mut RopeBuilder,
    normalized: &mut String,
) {
    if raw.is_empty() {
        return;
    }
    if !scanner.pending_cr {
        let bytes = raw.as_bytes();
        if !bytes.contains(&b'\r') {
            scanner.lf += bytes.iter().filter(|&&b| b == b'\n').count();
            if !scanner.wide_seen && !raw.is_ascii() {
                scanner.wide_seen = bytes.iter().any(|&b| b >= 0xE2);
            }
            builder.append(raw);
            return;
        }
        if !scanner.wide_seen && bytes.iter().any(|&b| b >= 0xE2) {
            scanner.wide_seen = true;
        }
    } else if !scanner.wide_seen && raw.as_bytes().iter().any(|&b| b >= 0xE2) {
        scanner.wide_seen = true;
    }
    normalized.clear();
    scanner.feed(raw, normalized);
    if !normalized.is_empty() {
        builder.append(normalized);
    }
}

fn ingest(
    raw: &str,
    scanner: &mut EolScanner,
    probe_left: &mut usize,
    builder: &mut RopeBuilder,
    normalized: &mut String,
) -> Result<(), String> {
    if raw.is_empty() {
        return Ok(());
    }
    if *probe_left > 0 {
        for ch in raw.chars() {
            if *probe_left == 0 {
                break;
            }
            if ch == '\0' {
                return Err("Binary file detected (contains NUL bytes)".into());
            }
            *probe_left -= 1;
        }
    }
    push_text(raw, scanner, builder, normalized);
    Ok(())
}

fn read_chunk(reader: &mut impl Read, buf: &mut [u8], path: &Path) -> Result<usize, String> {
    loop {
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Cannot read {}: {e}", path.display())),
        }
    }
}

/// Load a text file using streaming decoding (auto-detects encoding and line endings).
pub fn load_file(path: &Path) -> Result<LoadedFile, String> {
    load_file_with(path, None)
}

/// Guess UTF-16 without a BOM from the NUL byte distribution of the first bytes.
fn sniff_utf16(head: &[u8]) -> Option<bool> {
    let n = head.len().min(4096) & !1;
    if n < 32 {
        return None;
    }
    let mut zeros_even = 0usize;
    let mut zeros_odd = 0usize;
    for (i, b) in head[..n].iter().enumerate() {
        if *b == 0 {
            if i % 2 == 0 {
                zeros_even += 1;
            } else {
                zeros_odd += 1;
            }
        }
    }
    let pairs = n / 2;
    // Little-endian text: ASCII characters have their NUL in the odd position.
    if zeros_odd * 4 >= pairs && zeros_even * 16 < pairs {
        Some(true)
    } else if zeros_even * 4 >= pairs && zeros_odd * 16 < pairs {
        Some(false)
    } else {
        None
    }
}

/// Detect a legacy code page for non-UTF-8 data using `chardetng`.
fn detect_legacy_encoding(path: &Path, head: &[u8]) -> Encoding {
    let max = 64 * 1024;
    let mut sample = Vec::new();
    if let Ok(mut file) = File::open(path) {
        let _ = std::io::Read::by_ref(&mut file)
            .take(max as u64)
            .read_to_end(&mut sample);
    }
    if sample.is_empty() {
        sample.extend_from_slice(head);
    }
    if sample.is_empty() {
        return Encoding::Utf8;
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(&sample, true);
    let guess = detector.guess(None, false);
    Encoding::from_codec(guess)
}

/// Decode a file with a legacy encoding via `encoding_rs`, streaming through a
/// `Decoder` in fixed-size chunks so memory stays proportional to the rope instead of
/// holding the raw bytes and the full decoded text at once.
fn decode_legacy_file(path: &Path, enc: Encoding) -> Result<LoadedFile, String> {
    let Some(codec) = enc.codec() else {
        return Err(format!("{} is not a legacy encoding", enc.label()));
    };
    let mut file = File::open(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let disk_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut decoder = codec.new_decoder_without_bom_handling();
    let mut builder = RopeBuilder::new();
    let mut scanner = EolScanner::default();
    let mut buf = vec![0u8; IO_CHUNK];
    let mut decoded = String::new();
    let mut normalized = String::new();
    loop {
        let n = read_chunk(&mut file, &mut buf, path)?;
        let last = n == 0;
        let mut src: &[u8] = &buf[..n];
        loop {
            decoded.clear();
            // `decode_to_string` never grows the String, so reserve the worst case
            // (up to 4 UTF-8 bytes per input byte) plus room for decoder state.
            decoded.reserve(src.len() * 4 + 64);
            let (res, read, _) = decoder.decode_to_string(src, &mut decoded, last);
            if !decoded.is_empty() {
                push_text(&decoded, &mut scanner, &mut builder, &mut normalized);
            }
            src = &src[read..];
            match res {
                encoding_rs::CoderResult::InputEmpty => break,
                encoding_rs::CoderResult::OutputFull => {
                    if src.is_empty() || read == 0 {
                        // No input progress; nothing more can be emitted safely.
                        break;
                    }
                }
            }
        }
        if last {
            break;
        }
    }
    normalized.clear();
    scanner.finish(&mut normalized);
    if !normalized.is_empty() {
        builder.append(&normalized);
    }
    let rope = builder.finish();
    let has_cjk = scanner.wide_seen && rope_contains_cjk(&rope);
    Ok(LoadedFile {
        rope,
        eol: scanner.eol(),
        encoding: enc,
        has_cjk,
        disk_bytes,
    })
}

/// Load a text file, optionally forcing an encoding (used by "Reload with Encoding").
///
/// Without a forced encoding the detection order is: BOM → UTF-16 NUL pattern
/// heuristic → strict streaming UTF-8 → `chardetng` legacy detection (GBK, Big5,
/// Shift-JIS, EUC-JP/KR, Windows-125x, …).
pub fn load_file_with(path: &Path, forced: Option<Encoding>) -> Result<LoadedFile, String> {
    let mut file = File::open(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let disk_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);

    // Peek the first bytes to detect a BOM / UTF-16 without BOM.
    let mut head = [0u8; 8192];
    let mut filled = 0usize;
    while filled < head.len() {
        let n = read_chunk(&mut file, &mut head[filled..], path)?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    let head = &head[..filled];

    #[derive(Clone, Copy, PartialEq)]
    enum Mode {
        Utf8,
        Utf16 { little: bool },
    }
    let has_utf8_bom = head.starts_with(&[0xEF, 0xBB, 0xBF]);
    let has_le_bom = head.starts_with(&[0xFF, 0xFE]);
    let has_be_bom = head.starts_with(&[0xFE, 0xFF]);

    let forced_ok = forced.is_some();
    let (mode, skip, bom_out) = match forced {
        Some(enc) if enc.is_legacy() => return decode_legacy_file(path, enc),
        Some(enc) if enc.is_utf16() => {
            let little = enc.is_little_endian();
            let has_bom = if little { has_le_bom } else { has_be_bom };
            (Mode::Utf16 { little }, usize::from(has_bom) * 2, false)
        }
        Some(Encoding::Utf8Bom) => (Mode::Utf8, usize::from(has_utf8_bom) * 3, true),
        Some(_) => (Mode::Utf8, usize::from(has_utf8_bom) * 3, false),
        None => {
            if has_utf8_bom {
                (Mode::Utf8, 3, true)
            } else if has_le_bom {
                (Mode::Utf16 { little: true }, 2, false)
            } else if has_be_bom {
                (Mode::Utf16 { little: false }, 2, false)
            } else if let Some(little) = sniff_utf16(head) {
                (Mode::Utf16 { little }, 0, false)
            } else {
                (Mode::Utf8, 0, false)
            }
        }
    };

    let mut stream = std::io::Cursor::new(&head[skip.min(head.len())..]).chain(file);
    let mut buf = vec![0u8; IO_CHUNK];
    let mut builder = RopeBuilder::new();
    let mut scanner = EolScanner::default();
    let mut probe_left = BINARY_PROBE_LIMIT;
    let mut raw = String::new();
    let mut normalized = String::new();

    let had_error = match mode {
        Mode::Utf8 => {
            let mut decoder = Utf8Chunker::new();
            loop {
                let n = read_chunk(&mut stream, &mut buf, path)?;
                if n == 0 {
                    break;
                }
                raw.clear();
                decoder.push(&buf[..n], &mut raw);
                ingest(
                    &raw,
                    &mut scanner,
                    &mut probe_left,
                    &mut builder,
                    &mut normalized,
                )?;
            }
            raw.clear();
            decoder.finish(&mut raw);
            ingest(
                &raw,
                &mut scanner,
                &mut probe_left,
                &mut builder,
                &mut normalized,
            )?;
            decoder.had_error
        }
        Mode::Utf16 { little } => {
            let mut decoder = Utf16Chunker::new(little);
            loop {
                let n = read_chunk(&mut stream, &mut buf, path)?;
                if n == 0 {
                    break;
                }
                raw.clear();
                decoder.push(&buf[..n], &mut raw);
                ingest(
                    &raw,
                    &mut scanner,
                    &mut probe_left,
                    &mut builder,
                    &mut normalized,
                )?;
            }
            raw.clear();
            decoder.finish(&mut raw);
            ingest(
                &raw,
                &mut scanner,
                &mut probe_left,
                &mut builder,
                &mut normalized,
            )?;
            decoder.had_error
        }
    };

    // Flush a trailing CR that sat at the very end of the file.
    normalized.clear();
    scanner.finish(&mut normalized);
    if !normalized.is_empty() {
        builder.append(&normalized);
    }
    drop(stream);

    if mode == Mode::Utf8 && had_error && !forced_ok && !bom_out {
        // Not valid UTF-8 and no BOM: auto-detect a legacy code page and re-decode.
        let enc = detect_legacy_encoding(path, head);
        if let Some(codec) = enc.codec() {
            // The pre-read head might contain NUL bytes that triggered the binary check
            // before UTF-8 validation finished; legacy re-decode is authoritative here.
            let _ = codec;
            return decode_legacy_file(path, enc);
        }
    }

    let encoding = match forced {
        Some(Encoding::Utf8) if had_error => Encoding::Utf8Lossy,
        Some(Encoding::Utf8Bom) if had_error => {
            return Err("File has a UTF-8 BOM but contains invalid UTF-8".into());
        }
        Some(enc) => enc,
        None => match mode {
            Mode::Utf8 => {
                if bom_out {
                    if had_error {
                        return Err("File has a UTF-8 BOM but contains invalid UTF-8".into());
                    }
                    Encoding::Utf8Bom
                } else if had_error {
                    Encoding::Utf8Lossy
                } else {
                    Encoding::Utf8
                }
            }
            Mode::Utf16 { little: true } => {
                if has_le_bom {
                    Encoding::Utf16LeBom
                } else {
                    Encoding::Utf16Le
                }
            }
            Mode::Utf16 { little: false } => {
                if has_be_bom {
                    Encoding::Utf16BeBom
                } else {
                    Encoding::Utf16Be
                }
            }
        },
    };

    let rope = builder.finish();
    let has_cjk = scanner.wide_seen && rope_contains_cjk(&rope);
    Ok(LoadedFile {
        rope,
        eol: scanner.eol(),
        encoding,
        has_cjk,
        disk_bytes,
    })
}

// ---------------------------------------------------------------------------
// In-memory decode / encode helpers (hex mode, find in files)
// ---------------------------------------------------------------------------

/// Decode a complete byte buffer with the same encoding rules as [`load_file`], but
/// leniently: binary data is never rejected and invalid bytes become U+FFFD
/// (`Encoding::Utf8Lossy`). Used by hex mode to turn raw bytes back into text.
pub fn decode_bytes(bytes: &[u8]) -> (Rope, Eol, Encoding) {
    let _ = bytes;
    decode_bytes_inner(bytes)
}

fn decode_bytes_inner(bytes: &[u8]) -> (Rope, Eol, Encoding) {
    let (utf16, little, skip, mut encoding) = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (false, false, 3, Encoding::Utf8Bom)
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        (true, true, 2, Encoding::Utf16LeBom)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        (true, false, 2, Encoding::Utf16BeBom)
    } else {
        (false, false, 0, Encoding::Utf8)
    };
    let body = &bytes[skip.min(bytes.len())..];
    let mut builder = RopeBuilder::new();
    let mut scanner = EolScanner::default();
    let mut raw = String::new();
    let mut normalized = String::new();

    let had_error = if utf16 {
        let mut decoder = Utf16Chunker::new(little);
        for chunk in body.chunks(IO_CHUNK) {
            raw.clear();
            decoder.push(chunk, &mut raw);
            push_text(&raw, &mut scanner, &mut builder, &mut normalized);
        }
        raw.clear();
        decoder.finish(&mut raw);
        push_text(&raw, &mut scanner, &mut builder, &mut normalized);
        decoder.had_error
    } else {
        let mut decoder = Utf8Chunker::new();
        for chunk in body.chunks(IO_CHUNK) {
            raw.clear();
            decoder.push(chunk, &mut raw);
            push_text(&raw, &mut scanner, &mut builder, &mut normalized);
        }
        raw.clear();
        decoder.finish(&mut raw);
        push_text(&raw, &mut scanner, &mut builder, &mut normalized);
        decoder.had_error
    };
    normalized.clear();
    scanner.finish(&mut normalized);
    if !normalized.is_empty() {
        builder.append(&normalized);
    }
    if encoding == Encoding::Utf8 && had_error {
        encoding = Encoding::Utf8Lossy;
    }
    (builder.finish(), scanner.eol(), encoding)
}

/// Encode a rope into a byte vector using the document's EOL and encoding.
/// Fails when the result would exceed `max_bytes` (checked before allocating and after).
pub fn encode_rope(
    rope: &Rope,
    eol: Eol,
    encoding: Encoding,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    // UTF-8 is the densest supported encoding for ASCII text and a safe lower bound.
    if rope.len_bytes() > max_bytes {
        return Err(format!(
            "Document is too large for this operation (limit {})",
            human_bytes(max_bytes as u64)
        ));
    }
    let mut out: Vec<u8> = Vec::with_capacity((rope.len_bytes() + 16).min(max_bytes + 16));
    write_stream(&mut out, rope, eol, encoding).map_err(|e| format!("Encode failed: {e}"))?;
    if out.len() > max_bytes {
        return Err(format!(
            "Encoded size exceeds the limit of {}",
            human_bytes(max_bytes as u64)
        ));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Streaming save
// ---------------------------------------------------------------------------

/// Write a rope to disk using streaming encoding. No full-file temporary buffer is made.
pub fn write_file(path: &Path, rope: &Rope, eol: Eol, encoding: Encoding) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    let mut writer = BufWriter::with_capacity(IO_CHUNK, file);
    let res = write_stream(&mut writer, rope, eol, encoding).and_then(|()| writer.flush());
    res.map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

/// Convert newlines of one rope chunk into `text` using the document's EOL style.
fn push_with_eol(chunk: &str, eol: Eol, text: &mut String) {
    if eol == Eol::Lf {
        text.push_str(chunk);
    } else {
        let sep = eol.as_str();
        for piece in chunk.split_inclusive('\n') {
            if let Some(stripped) = piece.strip_suffix('\n') {
                text.push_str(stripped);
                text.push_str(sep);
            } else {
                text.push_str(piece);
            }
        }
    }
}

fn write_stream<W: Write>(
    w: &mut W,
    rope: &Rope,
    eol: Eol,
    encoding: Encoding,
) -> std::io::Result<()> {
    const WRITE_BATCH: usize = 16 * 1024;
    match encoding {
        Encoding::Utf8Bom => w.write_all(&[0xEF, 0xBB, 0xBF])?,
        Encoding::Utf16LeBom | Encoding::Ucs2LeBom => w.write_all(&[0xFF, 0xFE])?,
        Encoding::Utf16BeBom | Encoding::Ucs2BeBom => w.write_all(&[0xFE, 0xFF])?,
        _ => {}
    }
    // LF-only UTF-8 can be copied straight from the rope chunks without a
    // temporary String allocation or EOL scan.
    if encoding.codec().is_none() && !encoding.is_utf16() && eol == Eol::Lf {
        for chunk in rope.chunks() {
            w.write_all(chunk.as_bytes())?;
        }
        return Ok(());
    }
    let mut text = String::with_capacity(WRITE_BATCH + 16);

    // Legacy code pages: stream through encoding_rs.
    if let Some(codec) = encoding.codec() {
        let mut encoder = codec.new_encoder();
        let mut out: Vec<u8> = Vec::with_capacity(IO_CHUNK + 16);
        for chunk in rope.chunks() {
            text.clear();
            push_with_eol(chunk, eol, &mut text);
            let mut src = text.as_str();
            while !src.is_empty() {
                out.clear();
                let (res, read, _) = encoder.encode_from_utf8_to_vec(src, &mut out, false);
                w.write_all(&out)?;
                src = &src[read..];
                if matches!(res, encoding_rs::CoderResult::InputEmpty) {
                    break;
                }
                if read == 0 {
                    // Defensive: avoid an infinite loop on a stuck encoder.
                    break;
                }
            }
        }
        loop {
            out.clear();
            let (res, _read, _) = encoder.encode_from_utf8_to_vec("", &mut out, true);
            if !out.is_empty() {
                w.write_all(&out)?;
            }
            if matches!(res, encoding_rs::CoderResult::InputEmpty) {
                break;
            }
        }
        return Ok(());
    }

    let utf16 = encoding.is_utf16();
    let little = encoding.is_little_endian();
    let ucs2 = encoding.is_ucs2();
    let mut units: Vec<u16> = Vec::with_capacity(WRITE_BATCH + 16);
    text.clear();
    for chunk in rope.chunks() {
        push_with_eol(chunk, eol, &mut text);
        if utf16 {
            if text.len() >= WRITE_BATCH {
                write_utf16_chunk(w, &text, little, ucs2, &mut units)?;
                text.clear();
            }
        } else if text.len() >= WRITE_BATCH {
            w.write_all(text.as_bytes())?;
            text.clear();
        }
    }
    if !text.is_empty() {
        if utf16 {
            write_utf16_chunk(w, &text, little, ucs2, &mut units)?;
        } else {
            w.write_all(text.as_bytes())?;
        }
    }
    Ok(())
}

fn write_utf16_chunk<W: Write>(
    w: &mut W,
    text: &str,
    little: bool,
    ucs2: bool,
    units: &mut Vec<u16>,
) -> std::io::Result<()> {
    units.clear();
    if ucs2 {
        // UCS-2 can only represent the BMP; substitute U+FFFD for astral characters.
        units.extend(text.chars().map(|ch| {
            if (ch as u32) <= 0xFFFF {
                ch as u16
            } else {
                0xFFFD
            }
        }));
    } else {
        units.extend(text.encode_utf16());
    }
    // Swap in place on the opposite endianness, then write the raw UTF-16 bytes
    // in one bulk copy instead of encoding unit by unit.
    let swap =
        (cfg!(target_endian = "little") && !little) || (cfg!(target_endian = "big") && little);
    if swap {
        for u in units.iter_mut() {
            *u = u.swap_bytes();
        }
    }
    // SAFETY: `u16` has no padding and the slice length is `units.len() * 2` bytes.
    let bytes = unsafe { std::slice::from_raw_parts(units.as_ptr() as *const u8, units.len() * 2) };
    w.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn temp_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("notepadrs_fileio_tests");
        let _ = std::fs::create_dir_all(&dir);
        dir.join(name)
    }

    #[test]
    fn utf8_chunker_handles_arbitrary_splits() {
        let text = "héllo 世界 🦀 naïve — end";
        let bytes = text.as_bytes();
        for split in 0..=bytes.len() {
            let mut dec = Utf8Chunker::new();
            let mut out = String::new();
            dec.push(&bytes[..split], &mut out);
            dec.push(&bytes[split..], &mut out);
            dec.finish(&mut out);
            assert_eq!(out, text, "split at {split}");
            assert!(!dec.had_error);
        }
        // Byte-by-byte feeding.
        let mut dec = Utf8Chunker::new();
        let mut out = String::new();
        for b in bytes {
            dec.push(std::slice::from_ref(b), &mut out);
        }
        dec.finish(&mut out);
        assert_eq!(out, text);
        assert!(!dec.had_error);
    }

    #[test]
    fn utf8_chunker_is_lossy_for_invalid_bytes() {
        let mut dec = Utf8Chunker::new();
        let mut out = String::new();
        dec.push(b"a\xFFb\xE2\x82", &mut out); // invalid byte + truncated euro sign
        dec.finish(&mut out);
        assert_eq!(out, "a\u{FFFD}b\u{FFFD}");
        assert!(dec.had_error);
    }

    #[test]
    fn utf16_chunker_handles_surrogate_pairs_across_chunks() {
        let text = "Hi 𠀀 世界 😀!";
        for little in [true, false] {
            let mut bytes = Vec::new();
            for u in text.encode_utf16() {
                if little {
                    bytes.extend_from_slice(&u.to_le_bytes());
                } else {
                    bytes.extend_from_slice(&u.to_be_bytes());
                }
            }
            // Feed one byte at a time: surrogate pairs and code units get split.
            let mut dec = Utf16Chunker::new(little);
            let mut out = String::new();
            for b in &bytes {
                dec.push(std::slice::from_ref(b), &mut out);
            }
            dec.finish(&mut out);
            assert_eq!(out, text);
            assert!(!dec.had_error);
        }
    }

    #[test]
    fn eol_scanner_handles_crlf_across_chunks() {
        let mut sc = EolScanner::default();
        let mut out = String::new();
        sc.feed("a\r", &mut out);
        sc.feed("\nb\rc\r\n", &mut out);
        sc.finish(&mut out);
        assert_eq!(out, "a\nb\nc\n");
        assert_eq!(sc.eol(), Eol::Crlf);
        assert_eq!((sc.crlf, sc.lf, sc.cr), (2, 0, 1));
    }

    #[test]
    fn eol_scanner_detects_lone_cr() {
        let mut sc = EolScanner::default();
        let mut out = String::new();
        sc.feed("a\rb\rc", &mut out);
        sc.finish(&mut out);
        assert_eq!(out, "a\nb\nc");
        assert_eq!(sc.eol(), Eol::Cr);
    }

    #[test]
    fn streaming_load_handles_chunk_boundary_cases() {
        // Build a file slightly larger than IO_CHUNK where a multibyte char and a CRLF
        // straddle the 64 KiB boundary.
        let mut content = String::new();
        while content.len() < IO_CHUNK - 2 {
            content.push('x');
        }
        content.push('世'); // starts at IO_CHUNK-2: splits across the first chunk boundary
        content.push_str("\r\nnext line\r\n");
        let path = temp_path("boundary_utf8.txt");
        std::fs::write(&path, content.as_bytes()).unwrap();
        let loaded = load_file(&path).unwrap();
        let expected = format!("{}世\nnext line\n", "x".repeat(IO_CHUNK - 2));
        assert_eq!(loaded.rope.to_string(), expected);
        assert_eq!(loaded.eol, Eol::Crlf);
        assert_eq!(loaded.encoding, Encoding::Utf8);
        assert_eq!(loaded.disk_bytes, content.len() as u64);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn streaming_save_and_load_roundtrip_all_encodings() {
        let base = "line one\nline two\nemoji 😀 中文\n";
        for (enc, eol) in [
            (Encoding::Utf8, Eol::Lf),
            (Encoding::Utf8Bom, Eol::Crlf),
            (Encoding::Utf16Le, Eol::Crlf),
            (Encoding::Utf16LeBom, Eol::Crlf),
            (Encoding::Utf16Be, Eol::Cr),
            (Encoding::Utf16BeBom, Eol::Cr),
        ] {
            let mut rope = Rope::new();
            for _ in 0..2000 {
                rope.insert(rope.len_chars(), base);
            }
            let path = temp_path(&format!(
                "rt_{}_{:?}.txt",
                enc.label().replace(' ', "_"),
                eol
            ));
            write_file(&path, &rope, eol, enc).unwrap();
            let loaded = load_file(&path).unwrap();
            assert_eq!(loaded.rope.len_chars(), rope.len_chars(), "{enc:?} {eol:?}");
            assert_eq!(loaded.rope.to_string(), rope.to_string(), "{enc:?} {eol:?}");
            let expected_eol = eol;
            assert_eq!(loaded.eol, expected_eol, "{enc:?}");
            // UTF-8 BOM, UTF-16 with or without BOM all round-trip to the same variant.
            let expected_enc = enc;
            assert_eq!(loaded.encoding, expected_enc, "{enc:?}");
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn crlf_save_does_not_split_across_rope_chunks() {
        // Rope chunks are ~1 KiB, so newlines frequently fall at the end of a chunk.
        let mut rope = Rope::new();
        for i in 0..5000 {
            rope.insert(rope.len_chars(), &format!("line number {i}\n"));
        }
        let path = temp_path("crlf_chunks.txt");
        write_file(&path, &rope, Eol::Crlf, Encoding::Utf8).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.ends_with("line number 4999\r\n"));
        let lf = raw.matches('\n').count();
        let crlf = raw.matches("\r\n").count();
        assert_eq!(lf, 5000);
        assert_eq!(crlf, 5000);
        let loaded = load_file(&path).unwrap();
        assert_eq!(loaded.rope.len_lines(), 5001);
        assert_eq!(loaded.eol, Eol::Crlf);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn binary_and_bad_bom_are_rejected() {
        let p = temp_path("binary.bin");
        std::fs::write(&p, [0x41, 0x00, 0x42, 0x00]).unwrap();
        assert!(load_file(&p).is_err());
        let _ = std::fs::remove_file(&p);

        let p2 = temp_path("bad_bom.txt");
        std::fs::write(&p2, [0xEF, 0xBB, 0xBF, 0xFF, 0xFE]).unwrap();
        let err = load_file(&p2).unwrap_err();
        assert!(err.contains("BOM"), "{err}");
        let _ = std::fs::remove_file(&p2);
    }

    #[test]
    fn invalid_utf8_auto_detects_legacy_and_forced_utf8_is_lossy() {
        let p = temp_path("lossy.txt");
        std::fs::write(&p, b"ok \xC3\x28 end").unwrap();
        // Auto mode: no BOM and invalid UTF-8 → charset detection picks a legacy code page.
        let loaded = load_file(&p).unwrap();
        assert!(loaded.encoding.is_legacy(), "{:?}", loaded.encoding);
        // Forced UTF-8: decodes leniently and flags the lossy result.
        let forced = load_file_with(&p, Some(Encoding::Utf8)).unwrap();
        assert_eq!(forced.encoding, Encoding::Utf8Lossy);
        assert_eq!(forced.rope.to_string(), "ok \u{FFFD}( end");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn gbk_roundtrip_and_auto_detection() {
        let p = temp_path("gbk.txt");
        let text = "中文测试 GBK 编码转换，包含标点符号。\r\n第二行内容\r\n";
        let (bytes, _, had_errors) = encoding_rs::GBK.encode(text);
        assert!(!had_errors);
        std::fs::write(&p, &bytes).unwrap();
        let loaded = load_file(&p).unwrap();
        assert!(
            matches!(loaded.encoding, Encoding::Gbk | Encoding::Gb18030),
            "detected {:?}",
            loaded.encoding
        );
        assert_eq!(loaded.eol, Eol::Crlf);
        assert_eq!(
            loaded.rope.to_string(),
            "中文测试 GBK 编码转换，包含标点符号。\n第二行内容\n"
        );
        // Saving back with GBK reproduces the original byte stream.
        let out = temp_path("gbk_out.txt");
        write_file(&out, &loaded.rope, Eol::Crlf, Encoding::Gbk).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), bytes.as_ref());
        // Forcing another legacy encoding re-decodes differently.
        let forced = load_file_with(&p, Some(Encoding::Windows1252)).unwrap();
        assert_eq!(forced.encoding, Encoding::Windows1252);
        assert!(forced.rope.to_string().contains('Ö'));
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn utf16_without_bom_is_sniffed() {
        let p = temp_path("u16le_nobom.txt");
        let text = "hello 世界\nsecond line\n";
        let mut bytes = Vec::new();
        for u in text.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(&p, &bytes).unwrap();
        let loaded = load_file(&p).unwrap();
        assert_eq!(loaded.encoding, Encoding::Utf16Le);
        assert_eq!(loaded.rope.to_string(), "hello 世界\nsecond line\n");
        let mut be = Vec::new();
        for u in text.encode_utf16() {
            be.extend_from_slice(&u.to_be_bytes());
        }
        std::fs::write(&p, &be).unwrap();
        let loaded = load_file(&p).unwrap();
        assert_eq!(loaded.encoding, Encoding::Utf16Be);
        assert_eq!(loaded.rope.to_string(), "hello 世界\nsecond line\n");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn human_bytes_formatting() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MB");
        assert!(human_bytes(3 * 1024 * 1024 * 1024).ends_with("GB"));
    }

    #[test]
    fn eof_only_cr_is_normalized() {
        let p = temp_path("eof_cr.txt");
        std::fs::write(&p, b"a\r").unwrap();
        let loaded = load_file(&p).unwrap();
        assert_eq!(loaded.rope.to_string(), "a\n");
        assert_eq!(loaded.eol, Eol::Cr);
        let _ = std::fs::remove_file(&p);
        // tiny reader sanity
        let mut c = Cursor::new(b"x".to_vec());
        let mut b = [0u8; 1];
        assert_eq!(c.read(&mut b).unwrap(), 1);
    }
}
