//! Text document model: rope storage, cursor/selection, undo/redo and file I/O.

use crate::core::fileio;
use ropey::Rope;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod fmt;

/// Line ending style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Eol {
    Lf,
    Crlf,
    Cr,
}

impl Eol {
    pub fn as_str(self) -> &'static str {
        match self {
            Eol::Lf => "\n",
            Eol::Crlf => "\r\n",
            Eol::Cr => "\r",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Eol::Lf => "LF",
            Eol::Crlf => "CRLF",
            Eol::Cr => "CR",
        }
    }

    pub fn all() -> [Eol; 3] {
        [Eol::Lf, Eol::Crlf, Eol::Cr]
    }

    /// Detect the dominant line ending in `text`.
    pub fn detect(text: &str) -> Eol {
        let (mut crlf, mut lf, mut cr) = (0usize, 0usize, 0usize);
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' => {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                        crlf += 1;
                        i += 2;
                        continue;
                    }
                    cr += 1;
                }
                b'\n' => lf += 1,
                _ => {}
            }
            i += 1;
        }
        if crlf >= lf && crlf >= cr && crlf > 0 {
            Eol::Crlf
        } else if cr > lf && cr > 0 {
            Eol::Cr
        } else {
            Eol::Lf
        }
    }
}

/// One edit in char, byte and line/column coordinates (old text -> new text), used
/// for incremental tree-sitter re-parsing and highlighting cache invalidation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditDelta {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
    /// Zero-based line and byte column of the edit start.
    pub start_line: usize,
    pub start_col: usize,
    pub old_end_line: usize,
    pub old_end_col: usize,
    pub new_end_line: usize,
    pub new_end_col: usize,
}

/// Tree-sitter highlighting is bounded to documents within these limits; the same
/// limits also decide whether edit deltas need byte/line positions.
pub(crate) const TREE_SITTER_MAX_BYTES: usize = 512 * 1024;
pub(crate) const TREE_SITTER_MAX_LINES: usize = 20_000;

/// Whether `ch` is in a CJK script that needs the large fallback font.
pub fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x2E80..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2FA1F
    )
}

/// Fast ASCII/Latin rejection before checking Unicode code points.
pub fn text_contains_cjk(text: &str) -> bool {
    if !text.as_bytes().iter().any(|&b| b >= 0xE2) {
        return false;
    }
    text.chars().any(is_cjk_char)
}

pub fn rope_contains_cjk(rope: &Rope) -> bool {
    for chunk in rope.chunks() {
        if chunk.as_bytes().iter().any(|&b| b >= 0xE2) && chunk.chars().any(is_cjk_char) {
            return true;
        }
    }
    false
}

fn next_edit_epoch() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// File encoding.
///
/// Conversion targets: Unicode
/// (UTF-8 with/without BOM, UTF-16 LE/BE with/without BOM, UCS-2 LE/BE BOM, ANSI) plus
/// the common legacy character sets grouped by script/region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Encoding {
    /// System ANSI code page (Windows ACP; Windows-1252 on other platforms).
    Ansi,
    Utf8,
    Utf8Bom,
    /// UTF-16 LE without BOM.
    Utf16Le,
    /// UTF-16 LE with BOM.
    Utf16LeBom,
    /// UTF-16 BE without BOM.
    Utf16Be,
    /// UTF-16 BE with BOM.
    Utf16BeBom,
    /// UCS-2 LE with BOM (BMP only; non-BMP characters become U+FFFD on save).
    Ucs2LeBom,
    /// UCS-2 BE with BOM (BMP only; non-BMP characters become U+FFFD on save).
    Ucs2BeBom,
    /// Internal: file could not be decoded strictly as UTF-8.
    Utf8Lossy,
    // ---- East Asian ----
    Gbk,
    Gb18030,
    Big5,
    ShiftJis,
    EucJp,
    Iso2022Jp,
    EucKr,
    // ---- Single-byte code pages ----
    Windows1250,
    Windows1251,
    Windows1252,
    Windows1253,
    Windows1254,
    Windows1255,
    Windows1256,
    Windows1257,
    Windows1258,
    Windows874,
    Iso8859_2,
    Iso8859_3,
    Iso8859_4,
    Iso8859_5,
    Iso8859_6,
    Iso8859_7,
    Iso8859_8,
    Iso8859_10,
    Iso8859_13,
    Iso8859_14,
    Iso8859_15,
    Iso8859_16,
    Koi8R,
    Koi8U,
    Ibm866,
    Macintosh,
    XMacCyrillic,
}

/// A named group of encodings shown as a submenu in the Encoding menu.
#[derive(Clone, Copy)]
pub struct EncodingGroup {
    pub name: &'static str,
    pub items: &'static [Encoding],
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetACP() -> u32;
}

/// Map a Windows ANSI code page number to the closest `encoding_rs` codec.
pub fn ansi_codec_for_acp(acp: u32) -> &'static encoding_rs::Encoding {
    match acp {
        65001 => encoding_rs::UTF_8,
        936 => encoding_rs::GBK,
        54936 => encoding_rs::GB18030,
        950 => encoding_rs::BIG5,
        932 => encoding_rs::SHIFT_JIS,
        949 => encoding_rs::EUC_KR,
        866 => encoding_rs::IBM866,
        874 => encoding_rs::WINDOWS_874,
        1250 => encoding_rs::WINDOWS_1250,
        1251 => encoding_rs::WINDOWS_1251,
        1252 => encoding_rs::WINDOWS_1252,
        1253 => encoding_rs::WINDOWS_1253,
        1254 => encoding_rs::WINDOWS_1254,
        1255 => encoding_rs::WINDOWS_1255,
        1256 => encoding_rs::WINDOWS_1256,
        1257 => encoding_rs::WINDOWS_1257,
        1258 => encoding_rs::WINDOWS_1258,
        10000 => encoding_rs::MACINTOSH,
        20866 => encoding_rs::KOI8_R,
        21866 => encoding_rs::KOI8_U,
        28591 => encoding_rs::WINDOWS_1252,
        28592 => encoding_rs::ISO_8859_2,
        28593 => encoding_rs::ISO_8859_3,
        28594 => encoding_rs::ISO_8859_4,
        28595 => encoding_rs::ISO_8859_5,
        28596 => encoding_rs::ISO_8859_6,
        28597 => encoding_rs::ISO_8859_7,
        28598 => encoding_rs::ISO_8859_8,
        28603 => encoding_rs::ISO_8859_13,
        28605 => encoding_rs::ISO_8859_15,
        _ => encoding_rs::WINDOWS_1252,
    }
}

/// The codec backing [`Encoding::Ansi`] on this machine (cached).
pub fn ansi_codec() -> &'static encoding_rs::Encoding {
    use std::sync::OnceLock;
    static ANSI: OnceLock<&'static encoding_rs::Encoding> = OnceLock::new();
    ANSI.get_or_init(|| {
        #[cfg(windows)]
        let acp = unsafe { GetACP() };
        #[cfg(not(windows))]
        let acp = 1252u32;
        ansi_codec_for_acp(acp)
    })
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Ansi => "ANSI",
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16LeBom => "UTF-16 LE BOM",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Utf16BeBom => "UTF-16 BE BOM",
            Encoding::Ucs2LeBom => "UCS-2 LE BOM",
            Encoding::Ucs2BeBom => "UCS-2 BE BOM",
            Encoding::Utf8Lossy => "UTF-8 (lossy)",
            Encoding::Gbk => "GB2312 (GBK)",
            Encoding::Gb18030 => "GB18030",
            Encoding::Big5 => "Big5",
            Encoding::ShiftJis => "Shift-JIS",
            Encoding::EucJp => "EUC-JP",
            Encoding::Iso2022Jp => "ISO-2022-JP",
            Encoding::EucKr => "EUC-KR",
            Encoding::Windows1250 => "Windows-1250",
            Encoding::Windows1251 => "Windows-1251",
            Encoding::Windows1252 => "Windows-1252",
            Encoding::Windows1253 => "Windows-1253",
            Encoding::Windows1254 => "Windows-1254",
            Encoding::Windows1255 => "Windows-1255",
            Encoding::Windows1256 => "Windows-1256",
            Encoding::Windows1257 => "Windows-1257",
            Encoding::Windows1258 => "Windows-1258",
            Encoding::Windows874 => "Windows-874 (TIS-620)",
            Encoding::Iso8859_2 => "ISO-8859-2",
            Encoding::Iso8859_3 => "ISO-8859-3",
            Encoding::Iso8859_4 => "ISO-8859-4",
            Encoding::Iso8859_5 => "ISO-8859-5",
            Encoding::Iso8859_6 => "ISO-8859-6",
            Encoding::Iso8859_7 => "ISO-8859-7",
            Encoding::Iso8859_8 => "ISO-8859-8",
            Encoding::Iso8859_10 => "ISO-8859-10",
            Encoding::Iso8859_13 => "ISO-8859-13",
            Encoding::Iso8859_14 => "ISO-8859-14",
            Encoding::Iso8859_15 => "ISO-8859-15",
            Encoding::Iso8859_16 => "ISO-8859-16",
            Encoding::Koi8R => "KOI8-R",
            Encoding::Koi8U => "KOI8-U",
            Encoding::Ibm866 => "IBM866 (DOS Cyrillic)",
            Encoding::Macintosh => "Macintosh",
            Encoding::XMacCyrillic => "Mac Cyrillic",
        }
    }

    /// Encoding menu groups, in a conventional order.
    pub fn groups() -> &'static [EncodingGroup] {
        use Encoding as E;
        const UNICODE: &[Encoding] = &[
            E::Ansi,
            E::Utf8,
            E::Utf8Bom,
            E::Utf16Le,
            E::Utf16LeBom,
            E::Utf16Be,
            E::Utf16BeBom,
            E::Ucs2LeBom,
            E::Ucs2BeBom,
        ];
        const CHINESE: &[Encoding] = &[E::Gb18030, E::Gbk, E::Big5];
        const JAPANESE: &[Encoding] = &[E::ShiftJis, E::EucJp, E::Iso2022Jp];
        const KOREAN: &[Encoding] = &[E::EucKr];
        const WESTERN: &[Encoding] = &[E::Windows1252, E::Iso8859_15, E::Macintosh];
        const CENTRAL: &[Encoding] = &[E::Windows1250, E::Iso8859_2];
        const BALTIC: &[Encoding] = &[E::Windows1257, E::Iso8859_4, E::Iso8859_13];
        const CYRILLIC: &[Encoding] = &[
            E::Windows1251,
            E::Iso8859_5,
            E::Koi8R,
            E::Koi8U,
            E::Ibm866,
            E::XMacCyrillic,
        ];
        const GREEK: &[Encoding] = &[E::Windows1253, E::Iso8859_7];
        const TURKISH: &[Encoding] = &[E::Windows1254];
        const HEBREW: &[Encoding] = &[E::Windows1255, E::Iso8859_8];
        const ARABIC: &[Encoding] = &[E::Windows1256, E::Iso8859_6];
        const THAI: &[Encoding] = &[E::Windows874];
        const VIETNAMESE: &[Encoding] = &[E::Windows1258];
        const OTHER_ISO: &[Encoding] = &[E::Iso8859_3, E::Iso8859_10, E::Iso8859_14, E::Iso8859_16];
        &[
            EncodingGroup {
                name: "Unicode & ANSI",
                items: UNICODE,
            },
            EncodingGroup {
                name: "Chinese",
                items: CHINESE,
            },
            EncodingGroup {
                name: "Japanese",
                items: JAPANESE,
            },
            EncodingGroup {
                name: "Korean",
                items: KOREAN,
            },
            EncodingGroup {
                name: "Western European",
                items: WESTERN,
            },
            EncodingGroup {
                name: "Central European",
                items: CENTRAL,
            },
            EncodingGroup {
                name: "Baltic",
                items: BALTIC,
            },
            EncodingGroup {
                name: "Cyrillic",
                items: CYRILLIC,
            },
            EncodingGroup {
                name: "Greek",
                items: GREEK,
            },
            EncodingGroup {
                name: "Turkish",
                items: TURKISH,
            },
            EncodingGroup {
                name: "Hebrew",
                items: HEBREW,
            },
            EncodingGroup {
                name: "Arabic",
                items: ARABIC,
            },
            EncodingGroup {
                name: "Thai",
                items: THAI,
            },
            EncodingGroup {
                name: "Vietnamese",
                items: VIETNAMESE,
            },
            EncodingGroup {
                name: "Other ISO-8859",
                items: OTHER_ISO,
            },
        ]
    }

    /// Every encoding offered in the encoding menus (UTF-8 lossy is internal only).
    pub fn all() -> Vec<Encoding> {
        let mut out = Vec::new();
        for g in Self::groups() {
            out.extend_from_slice(g.items);
        }
        out
    }

    /// True for the encodings handled natively by the streaming UTF-16/UCS-2 codec.
    pub fn is_utf16(self) -> bool {
        matches!(
            self,
            Encoding::Utf16Le
                | Encoding::Utf16LeBom
                | Encoding::Utf16Be
                | Encoding::Utf16BeBom
                | Encoding::Ucs2LeBom
                | Encoding::Ucs2BeBom
        )
    }

    /// True for UCS-2 (BMP-only) variants.
    pub fn is_ucs2(self) -> bool {
        matches!(self, Encoding::Ucs2LeBom | Encoding::Ucs2BeBom)
    }

    /// True when the on-disk representation starts with a BOM.
    pub fn has_bom(self) -> bool {
        matches!(
            self,
            Encoding::Utf8Bom
                | Encoding::Utf16LeBom
                | Encoding::Utf16BeBom
                | Encoding::Ucs2LeBom
                | Encoding::Ucs2BeBom
        )
    }

    /// Byte order for UTF-16/UCS-2 encodings.
    pub fn is_little_endian(self) -> bool {
        matches!(
            self,
            Encoding::Utf16Le | Encoding::Utf16LeBom | Encoding::Ucs2LeBom
        )
    }

    /// True for the legacy (code-page) encodings handled through `encoding_rs`.
    pub fn is_legacy(self) -> bool {
        self.codec().is_some()
    }

    /// The `encoding_rs` codec for legacy encodings; `None` for Unicode ones.
    pub fn codec(self) -> Option<&'static encoding_rs::Encoding> {
        Some(match self {
            Encoding::Ansi => ansi_codec(),
            Encoding::Gbk => encoding_rs::GBK,
            Encoding::Gb18030 => encoding_rs::GB18030,
            Encoding::Big5 => encoding_rs::BIG5,
            Encoding::ShiftJis => encoding_rs::SHIFT_JIS,
            Encoding::EucJp => encoding_rs::EUC_JP,
            Encoding::Iso2022Jp => encoding_rs::ISO_2022_JP,
            Encoding::EucKr => encoding_rs::EUC_KR,
            Encoding::Windows1250 => encoding_rs::WINDOWS_1250,
            Encoding::Windows1251 => encoding_rs::WINDOWS_1251,
            Encoding::Windows1252 => encoding_rs::WINDOWS_1252,
            Encoding::Windows1253 => encoding_rs::WINDOWS_1253,
            Encoding::Windows1254 => encoding_rs::WINDOWS_1254,
            Encoding::Windows1255 => encoding_rs::WINDOWS_1255,
            Encoding::Windows1256 => encoding_rs::WINDOWS_1256,
            Encoding::Windows1257 => encoding_rs::WINDOWS_1257,
            Encoding::Windows1258 => encoding_rs::WINDOWS_1258,
            Encoding::Windows874 => encoding_rs::WINDOWS_874,
            Encoding::Iso8859_2 => encoding_rs::ISO_8859_2,
            Encoding::Iso8859_3 => encoding_rs::ISO_8859_3,
            Encoding::Iso8859_4 => encoding_rs::ISO_8859_4,
            Encoding::Iso8859_5 => encoding_rs::ISO_8859_5,
            Encoding::Iso8859_6 => encoding_rs::ISO_8859_6,
            Encoding::Iso8859_7 => encoding_rs::ISO_8859_7,
            Encoding::Iso8859_8 => encoding_rs::ISO_8859_8,
            Encoding::Iso8859_10 => encoding_rs::ISO_8859_10,
            Encoding::Iso8859_13 => encoding_rs::ISO_8859_13,
            Encoding::Iso8859_14 => encoding_rs::ISO_8859_14,
            Encoding::Iso8859_15 => encoding_rs::ISO_8859_15,
            Encoding::Iso8859_16 => encoding_rs::ISO_8859_16,
            Encoding::Koi8R => encoding_rs::KOI8_R,
            Encoding::Koi8U => encoding_rs::KOI8_U,
            Encoding::Ibm866 => encoding_rs::IBM866,
            Encoding::Macintosh => encoding_rs::MACINTOSH,
            Encoding::XMacCyrillic => encoding_rs::X_MAC_CYRILLIC,
            _ => return None,
        })
    }

    /// Map an `encoding_rs` codec (e.g. from auto-detection) back to an `Encoding`.
    pub fn from_codec(codec: &'static encoding_rs::Encoding) -> Encoding {
        for g in Self::groups() {
            for &e in g.items {
                if e == Encoding::Ansi || e == Encoding::Utf8Bom {
                    continue;
                }
                if e == Encoding::Utf8 {
                    if codec == encoding_rs::UTF_8 {
                        return Encoding::Utf8;
                    }
                    continue;
                }
                if e.codec() == Some(codec) {
                    return e;
                }
            }
        }
        match codec {
            c if c == encoding_rs::UTF_16LE => Encoding::Utf16Le,
            c if c == encoding_rs::UTF_16BE => Encoding::Utf16Be,
            _ => Encoding::Windows1252,
        }
    }

    /// Parse a user-facing label or alias ("gbk", "utf8", "utf-16le", "shift_jis", …).
    pub fn from_label(s: &str) -> Option<Encoding> {
        let key: String = s
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        Some(match key.as_str() {
            "ansi" | "system" => Encoding::Ansi,
            "utf8" | "utf8nobom" => Encoding::Utf8,
            "utf8bom" | "utf8withbom" => Encoding::Utf8Bom,
            "utf16" | "utf16le" => Encoding::Utf16Le,
            "utf16lebom" | "utf16bomle" | "unicode" => Encoding::Utf16LeBom,
            "utf16be" => Encoding::Utf16Be,
            "utf16bebom" | "utf16bombe" => Encoding::Utf16BeBom,
            "ucs2lebom" | "ucs2le" | "ucs2" => Encoding::Ucs2LeBom,
            "ucs2bebom" | "ucs2be" => Encoding::Ucs2BeBom,
            "gbk" | "cp936" | "ms936" | "gb2312" => Encoding::Gbk,
            "gb18030" | "cp54936" => Encoding::Gb18030,
            "big5" | "cp950" => Encoding::Big5,
            "shiftjis" | "sjis" | "cp932" => Encoding::ShiftJis,
            "eucjp" | "eucjis2004" => Encoding::EucJp,
            "iso2022jp" => Encoding::Iso2022Jp,
            "euckr" | "cp949" => Encoding::EucKr,
            "windows1250" | "cp1250" => Encoding::Windows1250,
            "windows1251" | "cp1251" => Encoding::Windows1251,
            "windows1252" | "cp1252" | "latin1" | "iso88591" => Encoding::Windows1252,
            "windows1253" | "cp1253" => Encoding::Windows1253,
            "windows1254" | "cp1254" | "iso88599" => Encoding::Windows1254,
            "windows1255" | "cp1255" => Encoding::Windows1255,
            "windows1256" | "cp1256" => Encoding::Windows1256,
            "windows1257" | "cp1257" => Encoding::Windows1257,
            "windows1258" | "cp1258" => Encoding::Windows1258,
            "windows874" | "cp874" | "tis620" | "iso885911" => Encoding::Windows874,
            "iso88592" => Encoding::Iso8859_2,
            "iso88593" => Encoding::Iso8859_3,
            "iso88594" => Encoding::Iso8859_4,
            "iso88595" => Encoding::Iso8859_5,
            "iso88596" => Encoding::Iso8859_6,
            "iso88597" => Encoding::Iso8859_7,
            "iso88598" | "iso88598i" => Encoding::Iso8859_8,
            "iso885910" => Encoding::Iso8859_10,
            "iso885913" => Encoding::Iso8859_13,
            "iso885914" => Encoding::Iso8859_14,
            "iso885915" => Encoding::Iso8859_15,
            "iso885916" => Encoding::Iso8859_16,
            "koi8r" | "cp20866" => Encoding::Koi8R,
            "koi8u" | "cp21866" => Encoding::Koi8U,
            "ibm866" | "cp866" | "dos866" => Encoding::Ibm866,
            "macintosh" | "macroman" | "mac" => Encoding::Macintosh,
            "xmaccyrillic" | "maccyrillic" => Encoding::XMacCyrillic,
            _ => return None,
        })
    }
}

/// How an edit should be grouped in the undo history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Backspace,
    Delete,
    Other,
}

#[derive(Clone, Debug)]
struct EditRecord {
    start: usize,
    removed: String,
    inserted: String,
    cursor_before: (usize, Option<usize>),
    cursor_after: (usize, Option<usize>),
    /// Extra caret states (position, anchor) before the edit.
    extras_before: Vec<(usize, Option<usize>)>,
    /// Extra caret states after the edit, filled in when the batch edit stores
    /// its remapped carets.
    extras_after: Option<Vec<(usize, Option<usize>)>>,
}

#[derive(Clone, Debug, Default)]
pub struct LineStats {
    pub chars: usize,
    pub words: usize,
}

/// `(caret line/col, anchor line/col)` pair used when remapping through line ops.
type CaretLineCols = ((usize, usize), Option<(usize, usize)>);

/// Rectangular selection in (line, column) coordinates (column / block mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockSel {
    /// Anchor corner (line, column), both 0-based.
    pub anchor: (usize, usize),
    /// Moving corner (line, column).
    pub cursor: (usize, usize),
}

impl BlockSel {
    /// Normalized rectangle `(first_line, first_col, last_line, last_col)` inclusive.
    pub fn normalized(&self) -> (usize, usize, usize, usize) {
        let (al, ac) = self.anchor;
        let (cl, cc) = self.cursor;
        let (l0, l1) = if al <= cl { (al, cl) } else { (cl, al) };
        let (c0, c1) = if ac <= cc { (ac, cc) } else { (cc, ac) };
        (l0, c0, l1, c1)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.cursor
    }
}

/// A single open text document.
#[derive(Clone)]
pub struct Document {
    pub rope: Rope,
    pub path: Option<PathBuf>,
    pub display_name: String,
    /// Whether any loaded/inserted text needs the CJK fallback font.
    pub has_cjk: bool,
    pub dirty: bool,
    pub eol: Eol,
    pub encoding: Encoding,
    /// Size in bytes of the file on disk when it was last loaded/saved.
    pub disk_bytes: u64,
    pub version: u64,
    /// Line from which cached syntax highlighting must be recomputed.
    pub highlight_dirty_from: usize,
    /// Epoch of the current edit log; changes on full buffer replacements.
    pub edit_epoch: u64,
    /// Sequential edits applied in the current epoch (for incremental tree-sitter).
    pub edit_log: Vec<EditDelta>,
    /// Cursor position as a char index.
    pub cursor: usize,
    /// Selection anchor (char index). `None` when there is no selection.
    pub anchor: Option<usize>,
    /// Preferred column for vertical cursor movement.
    pub goal_col: Option<usize>,
    /// Rectangular (column / block) selection (column mode).
    pub block: Option<BlockSel>,
    /// Additional carets for multi-caret editing (char positions, excluding `cursor`).
    pub extra_carets: Vec<usize>,
    /// Selection anchors parallel to `extra_carets` (`None` = caret without a selection).
    extra_anchors: Vec<Option<usize>>,
    /// Preferred columns parallel to `extra_carets` for vertical caret movement.
    extra_goal_cols: Vec<Option<usize>>,

    undo_stack: Vec<EditRecord>,
    redo_stack: Vec<EditRecord>,
    last_kind: Option<EditKind>,
    last_edit_time: Instant,
    saved_version: u64,
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("name", &self.display_name)
            .field("path", &self.path)
            .field("dirty", &self.dirty)
            .field("has_cjk", &self.has_cjk)
            .field("chars", &self.rope.len_chars())
            .field("lines", &self.rope.len_lines())
            .finish()
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::new_untitled(1)
    }
}

impl Document {
    pub fn new_untitled(n: usize) -> Self {
        Self {
            rope: Rope::new(),
            path: None,
            display_name: format!("Untitled-{n}"),
            has_cjk: false,
            dirty: false,
            eol: Eol::Lf,
            encoding: Encoding::Utf8,
            disk_bytes: 0,
            version: 1,
            highlight_dirty_from: 0,
            edit_epoch: next_edit_epoch(),
            edit_log: Vec::new(),
            cursor: 0,
            anchor: None,
            goal_col: None,
            block: None,
            extra_carets: Vec::new(),
            extra_anchors: Vec::new(),
            extra_goal_cols: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_kind: None,
            last_edit_time: Instant::now(),
            saved_version: 0,
        }
    }

    pub fn from_text(name: impl Into<String>, text: &str) -> Self {
        let normalized = normalize_newlines(text);
        let mut doc = Self::new_untitled(1);
        doc.rope = Rope::from_str(&normalized);
        doc.display_name = name.into();
        doc.has_cjk = text_contains_cjk(&normalized);
        doc.eol = Eol::detect(text);
        doc.dirty = false;
        doc.version = 1;
        doc.saved_version = 1;
        doc.disk_bytes = doc.rope.len_bytes() as u64;
        doc
    }

    /// Open a file from disk using streaming decoding (supports files of any size).
    /// The encoding is auto-detected (BOM, UTF-16 heuristics, UTF-8 validation,
    /// charset detection).
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_with_encoding(path, None)
    }

    /// Open a file forcing an encoding (manual "Reload with Encoding").
    pub fn open_with_encoding(path: &Path, forced: Option<Encoding>) -> Result<Self, String> {
        let loaded = fileio::load_file_with(path, forced)?;
        let path_has_cjk = path.to_string_lossy().chars().any(is_cjk_char);
        let mut doc = Self::new_untitled(1);
        doc.rope = loaded.rope;
        doc.has_cjk = loaded.has_cjk || path_has_cjk;
        doc.path = Some(path.to_path_buf());
        doc.display_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string());
        doc.eol = loaded.eol;
        doc.encoding = loaded.encoding;
        doc.disk_bytes = loaded.disk_bytes;
        doc.dirty = false;
        doc.version = 1;
        doc.saved_version = 1;
        Ok(doc)
    }

    /// Large-file mode: highlighting and word wrap are disabled to keep editing snappy.
    pub fn is_large(&self) -> bool {
        self.len_chars() > fileio::LARGE_FILE_CHARS
    }

    /// Human-readable document size (from disk when available, else in-memory bytes).
    pub fn size_label(&self) -> String {
        let mem = self.rope.len_bytes() as u64;
        fileio::human_bytes(self.disk_bytes.max(mem))
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn len_lines(&self) -> usize {
        self.rope.len_lines().max(1)
    }

    pub fn file_size_hint(&self) -> usize {
        self.rope.len_bytes()
    }

    // ------------------------------------------------------------------
    // Positions and lines
    // ------------------------------------------------------------------

    /// Convert a char index to `(line, col)`. `col` is measured in chars.
    pub fn line_col(&self, pos: usize) -> (usize, usize) {
        let len = self.len_chars();
        let pos = pos.min(len);
        if pos == len {
            let line = self.len_lines() - 1;
            let line_start = self.rope.line_to_char(line);
            return (line, len - line_start);
        }
        let line = self.rope.char_to_line(pos);
        let line_start = self.rope.line_to_char(line);
        (line, pos - line_start)
    }

    /// Char index of the start of a line.
    pub fn line_start(&self, line: usize) -> usize {
        let line = line.min(self.len_lines().saturating_sub(1));
        self.rope.line_to_char(line)
    }

    /// Char index of the end of a line's content (excluding `\n`).
    pub fn line_end(&self, line: usize) -> usize {
        let line = line.min(self.len_lines().saturating_sub(1));
        let start = self.rope.line_to_char(line);
        let mut len = self.rope.line(line).len_chars();
        if len > 0 && self.rope.line(line).char(len - 1) == '\n' {
            len -= 1;
        }
        start + len
    }

    /// Char index just after a line, including its trailing `\n` if present.
    pub fn line_end_with_newline(&self, line: usize) -> usize {
        let line = line.min(self.len_lines().saturating_sub(1));

        if line + 1 < self.len_lines() {
            self.rope.line_to_char(line + 1)
        } else {
            self.len_chars()
        }
    }

    /// Chars of a line, without the trailing newline.
    pub fn line_chars(&self, line: usize) -> usize {
        self.line_end(line).saturating_sub(self.line_start(line))
    }

    /// Content of a line without the trailing newline.
    pub fn line_text(&self, line: usize) -> String {
        let line = line.min(self.len_lines().saturating_sub(1));
        let slice = self.rope.line(line);
        let mut s: String = slice.to_string();
        if s.ends_with('\n') {
            s.pop();
        }
        if s.ends_with('\r') {
            s.pop();
        }
        s
    }

    /// Clamp a position to the content of a line.
    pub fn clamp_to_line(&self, line: usize, col: usize) -> usize {
        self.line_start(line) + col.min(self.line_chars(line))
    }

    /// Full document text with `\n` line endings.
    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// Text encoded with the document's EOL style, ready to be written to disk.
    pub fn text_for_save(&self) -> String {
        match self.eol {
            Eol::Lf => self.rope.to_string(),
            other => self.rope.to_string().replace('\n', other.as_str()),
        }
    }

    pub fn line_count(&self) -> usize {
        self.len_lines()
    }

    // ------------------------------------------------------------------
    // Selection
    // ------------------------------------------------------------------

    /// Sorted selection range, or `None` when there is no (non-empty) selection.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        let c = self.cursor.min(self.len_chars());
        let a = a.min(self.len_chars());
        if a == c {
            None
        } else if a < c {
            Some((a, c))
        } else {
            Some((c, a))
        }
    }

    /// Sorted selection including empty selections (anchor != cursor).
    pub fn selection_or_cursor(&self) -> (usize, usize) {
        match self.selection() {
            Some(r) => r,
            None => (self.cursor, self.cursor),
        }
    }

    pub fn selected_text(&self) -> String {
        match self.selection() {
            Some((a, b)) => self.rope.slice(a..b).to_string(),
            None => String::new(),
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selection().is_some()
            || self.active_block().is_some()
            || !self.all_selections().is_empty()
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    /// Select the whole document.
    pub fn select_all(&mut self) {
        self.clear_extras();
        self.anchor = Some(0);
        self.cursor = self.len_chars();
    }

    /// Set the cursor. When `extend` is true, the existing anchor is kept (or set to the
    /// current cursor if none exists yet).
    pub fn move_cursor_to(&mut self, pos: usize, extend: bool) {
        let pos = pos.min(self.len_chars());
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor.min(self.len_chars()));
            }
            self.cursor = pos;
        } else {
            self.anchor = None;
            self.cursor = pos;
        }
    }

    // ------------------------------------------------------------------
    // Editing primitives
    // ------------------------------------------------------------------

    fn now_ms() -> Instant {
        Instant::now()
    }

    /// Byte offset and zero-based line/byte-column of `char_idx` in the current rope.
    fn rope_point(&self, char_idx: usize) -> (usize, usize, usize) {
        let idx = char_idx.min(self.rope.len_chars());
        let byte = self.rope.char_to_byte(idx);
        let line = self.rope.byte_to_line(byte);
        let col = byte - self.rope.line_to_byte(line);
        (byte, line, col)
    }

    /// Earliest line touched by edits recorded after `(epoch, applied)`, or `None` when
    /// the edit log can no longer describe the change (epoch change / log overflow),
    /// in which case callers must rebuild from the start.
    pub fn earliest_dirty_line_since(&self, epoch: u64, applied: usize) -> Option<usize> {
        if epoch != self.edit_epoch || applied > self.edit_log.len() {
            return None;
        }
        if applied == self.edit_log.len() {
            return Some(usize::MAX);
        }
        let mut earliest = usize::MAX;
        for e in &self.edit_log[applied..] {
            let line = self.rope.char_to_line(e.start.min(self.len_chars()));
            earliest = earliest.min(line);
        }
        Some(earliest)
    }

    fn tracks_edit_points(&self) -> bool {
        self.rope.len_bytes() <= TREE_SITTER_MAX_BYTES
            && self.rope.len_lines() <= TREE_SITTER_MAX_LINES
    }

    /// Record an edit delta for incremental highlighting. If the log grows too long
    /// (e.g. a long batch of programmatic edits) it is reset with a fresh epoch, which
    /// forces the highlighter to do a full rebuild.
    fn record_edit_delta(
        &mut self,
        start: usize,
        old_end: usize,
        new_end: usize,
        start_pos: (usize, usize, usize),
        old_end_pos: (usize, usize, usize),
        new_end_pos: (usize, usize, usize),
    ) {
        if self.edit_log.len() >= 256 {
            self.edit_log.clear();
            self.edit_epoch = next_edit_epoch();
        }
        self.edit_log.push(EditDelta {
            start,
            old_end,
            new_end,
            start_byte: start_pos.0,
            old_end_byte: old_end_pos.0,
            new_end_byte: new_end_pos.0,
            start_line: start_pos.1,
            start_col: start_pos.2,
            old_end_line: old_end_pos.1,
            old_end_col: old_end_pos.2,
            new_end_line: new_end_pos.1,
            new_end_col: new_end_pos.2,
        });
    }

    /// Replace `start..end` (char indices) with `text`, recording an undo entry.
    /// Returns the cursor position after the edit.
    pub fn apply_edit(&mut self, start: usize, end: usize, text: &str, kind: EditKind) -> usize {
        let len = self.len_chars();
        let start = start.min(len);
        let end = end.clamp(start, len);
        if start == end && text.is_empty() {
            return self.cursor;
        }
        let removed = self.rope.slice(start..end).to_string();
        if removed == text {
            return self.cursor;
        }
        let inserted_chars = text.chars().count();
        let track_points = self.tracks_edit_points();
        let missing = (usize::MAX, 0, 0);
        let start_pos = if track_points {
            self.rope_point(start)
        } else {
            missing
        };
        let old_end_pos = if track_points {
            self.rope_point(end)
        } else {
            missing
        };

        // Try to merge with the previous edit for smoother undo granularity.
        let now = Self::now_ms();
        let mut merged = false;
        if kind != EditKind::Other
            && self.last_kind == Some(kind)
            && now.duration_since(self.last_edit_time) < Duration::from_millis(1500)
        {
            if let Some(prev) = self.undo_stack.last_mut() {
                match kind {
                    EditKind::Typing
                        if start == prev.start + prev.inserted.chars().count()
                            && prev.removed.is_empty()
                            && end == start
                            && !text.contains('\n')
                            && !prev.inserted.contains('\n') =>
                    {
                        prev.inserted.push_str(text);
                        prev.cursor_after = (start + inserted_chars, None);
                        merged = true;
                    }
                    EditKind::Backspace
                        if text.is_empty()
                            && end == prev.start
                            && prev.inserted.is_empty()
                            && !removed.contains('\n')
                            && !prev.removed.contains('\n') =>
                    {
                        prev.start = start;
                        prev.removed = format!("{removed}{}", prev.removed);
                        prev.cursor_after = (start, None);
                        merged = true;
                    }
                    EditKind::Delete
                        if text.is_empty()
                            && start == prev.start
                            && prev.inserted.is_empty()
                            && !removed.contains('\n')
                            && !prev.removed.contains('\n') =>
                    {
                        prev.removed.push_str(&removed);
                        prev.cursor_after = (start, None);
                        merged = true;
                    }
                    _ => {}
                }
            }
        }

        // Mutate the rope.
        if end > start {
            self.rope.remove(start..end);
        }
        if !text.is_empty() {
            self.rope.insert(start, text);
        }
        if !self.has_cjk {
            self.has_cjk = text_contains_cjk(text);
        }
        let new_cursor = start + inserted_chars;
        let new_end_pos = if track_points {
            self.rope_point(new_cursor)
        } else {
            missing
        };

        if !merged {
            self.undo_stack.push(EditRecord {
                start,
                removed,
                inserted: text.to_string(),
                cursor_before: (self.cursor, self.anchor),
                cursor_after: (new_cursor, None),
                extras_before: self.extra_states(),
                extras_after: None,
            });
            if self.undo_stack.len() > 4000 {
                self.undo_stack.remove(0);
            }
        }
        self.redo_stack.clear();
        self.last_kind = Some(kind);
        self.last_edit_time = now;

        self.cursor = new_cursor;
        self.anchor = None;
        self.goal_col = None;
        self.version = self.version.wrapping_add(1);
        self.record_edit_delta(start, end, new_cursor, start_pos, old_end_pos, new_end_pos);
        self.highlight_dirty_from = self.highlight_dirty_from.min(
            self.rope
                .char_to_line(start.min(self.rope.len_chars().saturating_sub(1))),
        );
        self.dirty = true;
        new_cursor
    }

    /// Break undo coalescing (e.g. after a cursor movement).
    pub fn break_coalescing(&mut self) {
        self.last_kind = None;
    }

    /// Apply several non-overlapping, ascending edits as a single undoable edit.
    pub fn apply_multi_edits(&mut self, edits: &[(usize, usize, String)]) -> usize {
        if edits.is_empty() {
            return self.cursor;
        }
        let first = edits[0].0;
        let last = edits.iter().map(|e| e.1).max().unwrap_or(first);
        let mut new_text = String::new();
        let mut pos = first;
        for (s, e, text) in edits {
            if *s > pos {
                new_text.push_str(&self.rope.slice(pos..*s).to_string());
            }
            new_text.push_str(text);
            pos = (*e).max(pos);
        }
        if pos < last {
            new_text.push_str(&self.rope.slice(pos..last).to_string());
        }
        self.apply_edit(first, last, &new_text, EditKind::Other)
    }

    /// Replace the current selection (or insert at cursor) as a single edit.
    pub fn insert_at_cursor(&mut self, text: &str, kind: EditKind) -> usize {
        let (s, e) = self.selection_or_cursor();
        // If the caller is replacing a selection, it must never merge with previous typing.
        let kind = if self.selection().is_some() {
            EditKind::Other
        } else {
            kind
        };
        self.apply_edit(s, e, text, kind)
    }

    /// Extra caret states `(position, anchor)` in sorted caret order.
    fn extra_states(&self) -> Vec<(usize, Option<usize>)> {
        self.extra_carets
            .iter()
            .enumerate()
            .map(|(i, &pos)| (pos, self.extra_anchors.get(i).copied().flatten()))
            .collect()
    }

    /// Restore extra carets (and their selections) to `extras`, keeping the
    /// primary cursor as-is, with clamping and duplicate filtering.
    fn restore_extra_states(&mut self, extras: &[(usize, Option<usize>)]) {
        let len = self.len_chars();
        let mut states = Vec::with_capacity(1 + extras.len());
        states.push((self.cursor.min(len), self.anchor, self.goal_col));
        for &(pos, anchor) in extras {
            states.push((pos.min(len), anchor.map(|a| a.min(len)), None));
        }
        self.store_caret_states_full(&states);
    }

    pub fn undo(&mut self) -> bool {
        let Some(mut rec) = self.undo_stack.pop() else {
            return false;
        };
        let s = rec.start;
        let inserted_count = rec.inserted.chars().count();
        let removed_count = rec.removed.chars().count();
        let e = s + inserted_count;
        let track_points = self.tracks_edit_points();
        let missing = (usize::MAX, 0, 0);
        let start_pos = if track_points {
            self.rope_point(s)
        } else {
            missing
        };
        let old_end_pos = if track_points {
            self.rope_point(e)
        } else {
            missing
        };
        if e > s {
            self.rope.remove(s..e);
        }
        if !rec.removed.is_empty() {
            self.rope.insert(s, &rec.removed);
        }
        if !self.has_cjk {
            self.has_cjk = text_contains_cjk(&rec.removed);
        }
        let new_end_pos = if track_points {
            self.rope_point(s + removed_count)
        } else {
            missing
        };
        self.record_edit_delta(
            s,
            s + inserted_count,
            s + removed_count,
            start_pos,
            old_end_pos,
            new_end_pos,
        );
        self.cursor = rec.cursor_before.0.min(self.len_chars());
        self.anchor = rec.cursor_before.1.map(|a| a.min(self.len_chars()));
        self.goal_col = None;
        let extras_before = rec.extras_before.clone();
        self.restore_extra_states(&extras_before);
        self.version = self.version.wrapping_add(1);
        self.last_kind = None;
        self.dirty = true;
        self.highlight_dirty_from = self.highlight_dirty_from.min(
            self.rope
                .char_to_line(s.min(self.rope.len_chars().saturating_sub(1))),
        );
        // For redo, the cursor to restore on undo is the current (post-undo) one.
        rec.cursor_before = (self.cursor, self.anchor);
        self.redo_stack.push(rec);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(mut rec) = self.redo_stack.pop() else {
            return false;
        };
        let s = rec.start;
        let before = (self.cursor, self.anchor);
        let removed_count = rec.removed.chars().count();
        let inserted_count = rec.inserted.chars().count();
        let e = s + removed_count;
        let track_points = self.tracks_edit_points();
        let missing = (usize::MAX, 0, 0);
        let start_pos = if track_points {
            self.rope_point(s)
        } else {
            missing
        };
        let old_end_pos = if track_points {
            self.rope_point(e)
        } else {
            missing
        };
        if e > s {
            self.rope.remove(s..e);
        }
        if !rec.inserted.is_empty() {
            self.rope.insert(s, &rec.inserted);
        }
        if !self.has_cjk {
            self.has_cjk = text_contains_cjk(&rec.inserted);
        }
        let new_end_pos = if track_points {
            self.rope_point(s + inserted_count)
        } else {
            missing
        };
        self.record_edit_delta(
            s,
            s + removed_count,
            s + inserted_count,
            start_pos,
            old_end_pos,
            new_end_pos,
        );
        self.cursor = rec.cursor_after.0.min(self.len_chars());
        self.anchor = rec.cursor_after.1.map(|a| a.min(self.len_chars()));
        self.goal_col = None;
        let extras_after = rec.extras_after.clone().unwrap_or_default();
        self.restore_extra_states(&extras_after);
        self.version = self.version.wrapping_add(1);
        self.last_kind = None;
        self.dirty = true;
        self.highlight_dirty_from = self.highlight_dirty_from.min(
            self.rope
                .char_to_line(s.min(self.rope.len_chars().saturating_sub(1))),
        );
        rec.cursor_before = before;
        self.undo_stack.push(rec);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    // ------------------------------------------------------------------
    // Higher-level line operations
    // ------------------------------------------------------------------

    /// Insert a newline with the same leading indentation as the current line.
    pub fn insert_newline_autoindent(&mut self) -> usize {
        let (line, col) = self.line_col(self.cursor);
        let line_start = self.line_start(line);
        let content_len = self.line_chars(line);
        let prefix_len = col.min(content_len);
        let mut indent = String::new();
        {
            let slice = self.rope.slice(line_start..line_start + prefix_len);
            for ch in slice.chars() {
                if ch == ' ' || ch == '\t' {
                    indent.push(ch);
                } else {
                    break;
                }
            }
        }
        let insert = format!("\n{indent}");
        self.apply_edit(self.cursor, self.cursor, &insert, EditKind::Other)
    }

    /// Backspace at the cursor / selection.
    pub fn backspace(&mut self) -> bool {
        if let Some((s, e)) = self.selection() {
            self.apply_edit(s, e, "", EditKind::Other);
            return true;
        }
        if self.cursor == 0 {
            return false;
        }
        let start = self.cursor - 1;
        self.apply_edit(start, self.cursor, "", EditKind::Backspace);
        true
    }

    /// Delete the character after the cursor / selection.
    pub fn delete_forward(&mut self) -> bool {
        if let Some((s, e)) = self.selection() {
            self.apply_edit(s, e, "", EditKind::Other);
            return true;
        }
        if self.cursor >= self.len_chars() {
            return false;
        }
        let end = self.cursor + 1;
        self.apply_edit(self.cursor, end, "", EditKind::Delete);
        true
    }

    /// Lines touched by the selection (or the current line).
    /// Returns inclusive `(first_line, last_line)`.
    pub fn selected_line_range(&self) -> (usize, usize) {
        let (s, e) = match self.selection() {
            Some((a, b)) => (a, b),
            None => (self.cursor, self.cursor),
        };
        let (l0, _) = self.line_col(s);
        let (mut l1, c1) = self.line_col(e);
        if c1 == 0 && e > s && l1 > l0 {
            l1 -= 1;
        }
        (l0, l1.min(self.len_lines() - 1))
    }

    /// Sorted unique line indices touched by the primary caret/selection, every
    /// extra caret/selection, and an active block selection.
    pub fn affected_lines(&self) -> Vec<usize> {
        let len = self.len_chars();
        let last_line = self.len_lines().saturating_sub(1);
        let mut lines: Vec<usize> = Vec::new();
        for (pos, anchor) in self.caret_states() {
            let pos = pos.min(len);
            let (s, e) = match anchor {
                Some(a) if a.min(len) != pos => {
                    let a = a.min(len);
                    (a.min(pos), a.max(pos))
                }
                _ => (pos, pos),
            };
            let (l0, _) = self.line_col(s);
            let (mut l1, c1) = self.line_col(e);
            if c1 == 0 && e > s && l1 > l0 {
                l1 -= 1;
            }
            for line in l0..=l1.min(last_line) {
                lines.push(line);
            }
        }
        if let Some(b) = self.active_block() {
            let (l0, _, l1, _) = b.normalized();
            for line in l0..=l1.min(last_line) {
                lines.push(line);
            }
        }
        lines.sort_unstable();
        lines.dedup();
        lines
    }

    /// Contiguous inclusive line ranges covered by [`Self::affected_lines`].
    pub fn affected_line_ranges(&self) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        for line in self.affected_lines() {
            if let Some(last) = out.last_mut() {
                if line <= last.1 + 1 {
                    last.1 = last.1.max(line);
                    continue;
                }
            }
            out.push((line, line));
        }
        out
    }

    /// Rewrite each line in `ranges` with `rewrite` while preserving the number of
    /// lines, remapping carets and selections through the per-line column deltas.
    /// `rewrite(line, text)` returns `(new_text, column_delta)`.
    fn rewrite_line_ranges<F>(&mut self, ranges: &[(usize, usize)], mut rewrite: F) -> bool
    where
        F: FnMut(usize, &str) -> (String, isize),
    {
        if ranges.is_empty() {
            return false;
        }
        let old_states = self.caret_states();
        let old_info: Vec<CaretLineCols> = old_states
            .iter()
            .map(|&(pos, anchor)| {
                let pc = self.line_col(pos.min(self.len_chars()));
                let ac = anchor.map(|a| self.line_col(a.min(self.len_chars())));
                (pc, ac)
            })
            .collect();
        let mut deltas: Vec<isize> = vec![0; self.len_lines()];
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for &(a, b) in ranges {
            let mut new_block = String::new();
            for line in a..=b {
                let text = self.line_text(line);
                let ends_nl = self.line_end_with_newline(line) > self.line_end(line);
                let (new_line, delta) = rewrite(line, &text);
                let delta = if new_line == text { 0 } else { delta };
                if line < deltas.len() {
                    deltas[line] = delta;
                }
                new_block.push_str(&new_line);
                if ends_nl {
                    new_block.push('\n');
                }
            }
            let start = self.line_start(a);
            let end = self.line_end_with_newline(b);
            let old_text = self.rope.slice(start..end).to_string();
            if old_text != new_block {
                edits.push((start, end, new_block));
            }
        }
        if edits.is_empty() {
            return false;
        }
        self.apply_multi_edits(&edits);
        let new_len = self.len_chars();
        let out: Vec<(usize, Option<usize>)> = old_info
            .iter()
            .map(|&(pc, ac)| {
                let map = |(line, col): (usize, usize)| -> usize {
                    let delta = deltas.get(line).copied().unwrap_or(0);
                    let col = ((col as isize) + delta).max(0) as usize;
                    self.clamp_to_line(line, col).min(new_len)
                };
                (map(pc), ac.map(map))
            })
            .collect();
        self.store_caret_states(&out);
        true
    }

    /// Apply char-range `edits` and remap carets (and optionally anchors) through
    /// them. Returns false when `edits` is empty.
    fn apply_edits_and_remap(
        &mut self,
        edits: &[(usize, usize, String)],
        old_states: &[(usize, Option<usize>)],
        clear_anchors: bool,
    ) -> bool {
        if edits.is_empty() {
            return false;
        }
        self.apply_multi_edits(edits);
        let out: Vec<(usize, Option<usize>)> = old_states
            .iter()
            .map(|&(pos, anchor)| {
                let p = map_pos_after_edits(pos, edits);
                let a = if clear_anchors {
                    None
                } else {
                    anchor.map(|a| map_pos_after_edits(a, edits))
                };
                (p, a)
            })
            .collect();
        self.store_caret_states(&out);
        true
    }

    /// Indent or outdent the lines touched by the carets / selections. Returns true
    /// when something changed.
    pub fn indent_lines(&mut self, outdent: bool, tab_width: usize, use_tabs: bool) -> bool {
        let ranges = self.affected_line_ranges();
        if ranges.is_empty() {
            return false;
        }
        let indent_unit: String = if use_tabs {
            "\t".to_string()
        } else {
            " ".repeat(tab_width.max(1))
        };
        self.rewrite_line_ranges(&ranges, |_line, text| {
            if outdent {
                let remove_count = if text.starts_with('\t') {
                    1
                } else {
                    text.chars()
                        .take_while(|c| *c == ' ')
                        .count()
                        .min(tab_width.max(1))
                };
                if remove_count > 0 {
                    let new_text: String = text.chars().skip(remove_count).collect();
                    (new_text, -(remove_count as isize))
                } else {
                    (text.to_string(), 0)
                }
            } else {
                (
                    format!("{indent_unit}{text}"),
                    indent_unit.chars().count() as isize,
                )
            }
        });
        true
    }

    /// Toggle line comments for the lines touched by the carets / selections.
    pub fn toggle_comment(&mut self, prefix: &str) -> bool {
        let prefix = prefix.trim_end();
        if prefix.is_empty() {
            return false;
        }
        let ranges = self.affected_line_ranges();
        if ranges.is_empty() {
            return false;
        }
        let lines = self.affected_lines();
        let texts: Vec<String> = lines.iter().map(|&l| self.line_text(l)).collect();
        let non_empty: Vec<&String> = texts.iter().filter(|t| !t.trim().is_empty()).collect();
        let all_commented =
            !non_empty.is_empty() && non_empty.iter().all(|t| t.trim_start().starts_with(prefix));
        let min_indent = non_empty
            .iter()
            .map(|t| t.chars().take_while(|c| *c == ' ' || *c == '\t').count())
            .min()
            .unwrap_or(0);
        self.rewrite_line_ranges(&ranges, |_line, text| {
            let new_line: String = if all_commented {
                let indent_len = text.chars().take_while(|c| *c == ' ' || *c == '\t').count();
                let rest: String = text.chars().skip(indent_len).collect();
                let mut rest = rest.as_str();
                if let Some(r) = rest.strip_prefix(prefix) {
                    rest = r.strip_prefix(' ').unwrap_or(r);
                }
                let indent: String = text.chars().take(indent_len).collect();
                format!("{indent}{rest}")
            } else if text.trim().is_empty() {
                text.to_string()
            } else {
                let chars: Vec<char> = text.chars().collect();
                let (before, after) = chars.split_at(min_indent.min(chars.len()));
                let before: String = before.iter().collect();
                let after: String = after.iter().collect();
                format!("{before}{prefix} {after}")
            };
            let delta = new_line.chars().count() as isize - text.chars().count() as isize;
            (new_line, delta)
        });
        true
    }

    /// Duplicate the lines touched by the carets / selections below themselves.
    pub fn duplicate_lines(&mut self) -> bool {
        let ranges = self.affected_line_ranges();
        if ranges.is_empty() {
            return false;
        }
        let old_states = self.caret_states();
        let old_info: Vec<(usize, usize)> = old_states
            .iter()
            .map(|&(pos, _)| self.line_col(pos.min(self.len_chars())))
            .collect();
        let mut range_info: Vec<(usize, usize, usize, usize)> = Vec::new();
        let mut total_added = 0usize;
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for &(a, b) in &ranges {
            let len = b - a + 1;
            range_info.push((a, b, len, total_added));
            let block_start = self.line_start(a);
            let block_end = self.line_end_with_newline(b);
            let block = self.rope.slice(block_start..block_end).to_string();
            let last_line_has_nl = self.line_end_with_newline(b) > self.line_end(b);
            let text = if last_line_has_nl {
                block
            } else {
                format!("\n{block}")
            };
            edits.push((block_end, block_end, text));
            total_added += len;
        }
        self.apply_multi_edits(&edits);
        let new_len = self.len_chars();
        let out: Vec<(usize, Option<usize>)> = old_info
            .iter()
            .map(|&(line, col)| {
                let mut added_before = 0usize;
                let mut target = None;
                for &(a, b, len, before) in &range_info {
                    if line >= a && line <= b {
                        target = Some(line + before + len);
                        break;
                    }
                    if b < line {
                        added_before += len;
                    }
                }
                let new_line = target.unwrap_or(line + added_before);
                self.clamp_to_line(new_line, col).min(new_len)
            })
            .map(|p| (p, None))
            .collect();
        self.store_caret_states(&out);
        true
    }

    /// Delete all lines touched by the carets / selections.
    pub fn delete_lines(&mut self) -> bool {
        let ranges = self.affected_line_ranges();
        if ranges.is_empty() {
            return false;
        }
        let old_states = self.caret_states();
        let old_info: Vec<CaretLineCols> = old_states
            .iter()
            .map(|&(pos, anchor)| {
                (
                    self.line_col(pos.min(self.len_chars())),
                    anchor.map(|a| self.line_col(a.min(self.len_chars()))),
                )
            })
            .collect();
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for &(a, b) in &ranges {
            let start = self.line_start(a);
            let end = self.line_end_with_newline(b);
            if start < end {
                edits.push((start, end, String::new()));
            }
        }
        if edits.is_empty() {
            return false;
        }
        self.apply_multi_edits(&edits);
        let new_len = self.len_chars();
        let map = |(line, col): (usize, usize)| -> usize {
            let mut removed = 0usize;
            for &(a, b) in &ranges {
                if line < a {
                    break;
                }
                if line <= b {
                    let target = a.saturating_sub(removed);
                    return self.clamp_to_line(target, 0).min(new_len);
                }
                removed += b - a + 1;
            }
            let target = line.saturating_sub(removed);
            self.clamp_to_line(target, col).min(new_len)
        };
        let out: Vec<(usize, Option<usize>)> =
            old_info.iter().map(|&(pc, _)| (map(pc), None)).collect();
        self.store_caret_states(&out);
        true
    }

    /// Move the lines touched by the carets / selections up or down by one line.
    pub fn move_lines(&mut self, up: bool) -> bool {
        let ranges = self.affected_line_ranges();
        if ranges.is_empty() {
            return false;
        }
        let total_lines = self.len_lines();
        let mut movable: Vec<(usize, usize)> = Vec::new();
        for &(a, b) in &ranges {
            if up {
                if a > 0 {
                    movable.push((a, b));
                }
            } else if b + 1 < total_lines {
                movable.push((a, b));
            }
        }
        if movable.is_empty() {
            return false;
        }
        let old_states = self.caret_states();
        let old_info: Vec<CaretLineCols> = old_states
            .iter()
            .map(|&(pos, anchor)| {
                (
                    self.line_col(pos.min(self.len_chars())),
                    anchor.map(|a| self.line_col(a.min(self.len_chars()))),
                )
            })
            .collect();
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for &(a, b) in &movable {
            if up {
                let prev_start = self.line_start(a - 1);
                let block_start = self.line_start(a);
                let block_end = self.line_end_with_newline(b);
                let prev_text = self.rope.slice(prev_start..block_start).to_string();
                let block = self.rope.slice(block_start..block_end).to_string();
                let new_block = if block.ends_with('\n') {
                    format!("{block}{prev_text}")
                } else {
                    let prev_trimmed = prev_text.strip_suffix('\n').unwrap_or(&prev_text);
                    format!("{block}\n{prev_trimmed}")
                };
                edits.push((prev_start, block_end, new_block));
            } else {
                let block_start = self.line_start(a);
                let block_end = self.line_end_with_newline(b);
                let next_start = self.line_start(b + 1);
                let next_end = self.line_end_with_newline(b + 1);
                let block = self.rope.slice(block_start..block_end).to_string();
                let next_text = self.rope.slice(next_start..next_end).to_string();
                let new_block = if next_text.ends_with('\n') {
                    format!("{next_text}{block}")
                } else {
                    let trimmed = block.strip_suffix('\n').unwrap_or(&block);
                    let next_trimmed = next_text.strip_suffix('\n').unwrap_or(&next_text);
                    format!("{next_trimmed}\n{trimmed}")
                };
                edits.push((block_start, next_end, new_block));
            }
        }
        if edits.is_empty() {
            return false;
        }
        self.apply_multi_edits(&edits);
        let new_len = self.len_chars();
        let map = |(line, col): (usize, usize)| -> usize {
            let mut new_line = line;
            for &(a, b) in &movable {
                if up {
                    if line == a - 1 {
                        new_line = b;
                        break;
                    }
                    if line >= a && line <= b {
                        new_line = line - 1;
                        break;
                    }
                } else if line == b + 1 {
                    new_line = a;
                    break;
                } else if line >= a && line <= b {
                    new_line = line + 1;
                    break;
                }
            }
            self.clamp_to_line(new_line, col).min(new_len)
        };
        let out: Vec<(usize, Option<usize>)> = old_info
            .iter()
            .map(|&(pc, ac)| (map(pc), ac.map(map)))
            .collect();
        self.store_caret_states(&out);
        true
    }

    /// Remove empty lines (or whitespace-only lines when `blank_chars` is true) from
    /// the line ranges touched by selections / carets, or from the whole document
    /// when nothing is selected. Returns the number of lines removed.
    pub fn remove_empty_lines(&mut self, blank_chars: bool) -> usize {
        let scoped =
            self.has_any_selection() || !self.extra_carets.is_empty() || self.block.is_some();
        let candidates: Vec<usize> = if scoped {
            let mut lines = self.affected_lines();
            if let Some((a, b)) = lines.first().copied().zip(lines.last().copied()) {
                lines = (a..=b).collect();
            }
            lines
        } else {
            (0..self.len_lines()).collect()
        };
        let old_states = self.caret_states();
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        let mut removed = 0usize;
        for line in candidates {
            let text = self.line_text(line);
            let is_empty = if blank_chars {
                text.trim().is_empty()
            } else {
                text.is_empty()
            };
            if !is_empty {
                continue;
            }
            let start = self.line_start(line);
            let end = self.line_end_with_newline(line);
            if start < end {
                edits.push((start, end, String::new()));
                removed += 1;
            }
        }
        if edits.is_empty() {
            return 0;
        }
        self.apply_edits_and_remap(&edits, &old_states, false);
        removed
    }

    /// Remove duplicate lines (keeping the first occurrence) from the line ranges
    /// touched by selections / carets, or from the whole document when nothing is
    /// selected. Returns the number of lines removed.
    pub fn remove_duplicate_lines(&mut self) -> usize {
        let scoped =
            self.has_any_selection() || !self.extra_carets.is_empty() || self.block.is_some();
        let candidates: Vec<usize> = if scoped {
            let mut lines = self.affected_lines();
            if let Some((a, b)) = lines.first().copied().zip(lines.last().copied()) {
                lines = (a..=b).collect();
            }
            lines
        } else {
            (0..self.len_lines()).collect()
        };
        let old_states = self.caret_states();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        let mut removed = 0usize;
        for line in candidates {
            let text = self.line_text(line);
            if !seen.insert(text) {
                let start = self.line_start(line);
                let end = self.line_end_with_newline(line);
                if start < end {
                    edits.push((start, end, String::new()));
                    removed += 1;
                }
            }
        }
        if edits.is_empty() {
            return 0;
        }
        self.apply_edits_and_remap(&edits, &old_states, false);
        removed
    }

    /// Join the lines touched by selections / carets into single lines, separated by
    /// a single space. With only a caret, joins the current line with the next one.
    /// Returns true when lines were joined.
    pub fn join_lines(&mut self) -> bool {
        let last_line = self.len_lines().saturating_sub(1);
        let virtual_last =
            self.line_start(last_line) == self.len_chars() && self.line_text(last_line).is_empty();
        let has_multi =
            self.has_any_selection() || !self.extra_carets.is_empty() || self.block.is_some();
        let mut ranges: Vec<(usize, usize)> = if has_multi {
            self.affected_line_ranges()
        } else {
            let (line, _) = self.line_col(self.cursor.min(self.len_chars()));
            vec![(line, line)]
        };
        let mut joinable: Vec<(usize, usize)> = Vec::new();
        for (a, b) in ranges.drain(..) {
            let mut b = b;
            if b == a {
                let next = b + 1;
                if next <= last_line && !(next == last_line && virtual_last) {
                    b = next;
                }
            }
            if b == last_line && virtual_last {
                b = b.saturating_sub(1);
            }
            if b > a {
                joinable.push((a, b));
            }
        }
        if joinable.is_empty() {
            return false;
        }
        let old_states = self.caret_states();
        let old_info: Vec<(usize, (usize, usize))> = old_states
            .iter()
            .map(|&(pos, _)| {
                let pos = pos.min(self.len_chars());
                (pos, self.line_col(pos))
            })
            .collect();
        let mut infos: Vec<(usize, usize, usize, usize, usize, usize)> = Vec::new();
        let mut removed_before = 0usize;
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for &(a, b) in &joinable {
            let mut joined = String::new();
            for (i, line) in (a..=b).enumerate() {
                let text = self.line_text(line);
                if i == 0 {
                    joined.push_str(text.trim_end());
                } else {
                    let t = text.trim();
                    if !t.is_empty() {
                        if !joined.is_empty() {
                            joined.push(' ');
                        }
                        joined.push_str(t);
                    }
                }
            }
            let joined_len = joined.chars().count();
            let start = self.line_start(a);
            let end = self.line_end_with_newline(b);
            let ends_nl = end > self.line_end(b);
            let old_text = self.rope.slice(start..end).to_string();
            let new_block = if ends_nl {
                format!("{joined}\n")
            } else {
                joined
            };
            if old_text != new_block {
                edits.push((start, end, new_block));
            }
            infos.push((a, b, joined_len, removed_before, start, end));
            removed_before += b - a;
        }
        if edits.is_empty() {
            return false;
        }
        self.apply_multi_edits(&edits);
        let new_len = self.len_chars();
        let out: Vec<(usize, Option<usize>)> = old_info
            .iter()
            .map(|&(pos, (line, col))| {
                let mut removed = 0usize;
                for &(a, b, joined_len, before, span_start, span_end) in &infos {
                    if pos >= span_start && pos <= span_end {
                        let target = a.saturating_sub(before);
                        return self.clamp_to_line(target, joined_len).min(new_len);
                    }
                    if pos > span_end {
                        removed += b - a;
                    }
                }
                let target = line.saturating_sub(removed);
                self.clamp_to_line(target, col).min(new_len)
            })
            .map(|p| (p, None))
            .collect();
        self.store_caret_states(&out);
        true
    }

    /// Remove trailing spaces and tabs from every line. Returns the number removed.
    pub fn trim_trailing_whitespace(&mut self) -> usize {
        let mut new_text = String::new();
        let lines = self.len_lines();
        let mut removed = 0usize;
        for line in 0..lines {
            let text = self.line_text(line);
            let ends_nl = self.line_end_with_newline(line) > self.line_end(line);
            let trimmed = text.trim_end_matches([' ', '\t']);
            removed += text.chars().count() - trimmed.chars().count();
            new_text.push_str(trimmed);
            if ends_nl {
                new_text.push('\n');
            }
        }
        if removed > 0 {
            self.apply_edit(0, self.len_chars(), &new_text, EditKind::Other);
            self.cursor = self.cursor.min(self.len_chars());
        }
        removed
    }

    /// Convert all line endings to `eol`.
    pub fn set_eol(&mut self, eol: Eol) {
        if self.eol != eol {
            self.eol = eol;
            self.dirty = true;
        }
    }

    // ------------------------------------------------------------------
    // Block (column) selection and multi-caret editing
    // ------------------------------------------------------------------

    /// Characters of `line` covered by the column rectangle `[c0, c1)`, clamped to the
    /// line (without its newline).
    fn block_line_range(&self, line: usize, c0: usize, c1: usize) -> (usize, usize) {
        let ls = self.line_start(line);
        let line_chars = self.line_chars(line).saturating_sub(usize::from(
            self.line_text(line).is_empty()
                && self.line_end_with_newline(line) > self.line_end(line)
                && false,
        ));
        // `line_chars` counts the newline for rope lines that have one; clamp to the
        // visible text length without newline.
        let text_len = self.line_text(line).chars().count();
        let _ = line_chars;
        let start = ls + c0.min(text_len);
        let end = ls + c1.min(text_len);
        (start, end.max(start))
    }

    /// The current block selection rectangle if a non-empty block is active.
    pub fn active_block(&self) -> Option<BlockSel> {
        self.block.filter(|b| !b.is_empty())
    }

    /// Convert the active rectangular block selection into multi-caret selections
    /// (one selection/caret per covered line), as Zed and Notepad++ column editing
    /// does once the mouse drag ends. Returns true when a block was committed.
    pub fn commit_block(&mut self) -> bool {
        let Some(b) = self.block else {
            return false;
        };
        let last_line = self.len_lines().saturating_sub(1);
        let cursor_line = b.cursor.0.min(last_line);
        let (l0, _, l1, _) = b.normalized();
        let l0 = l0.min(last_line);
        let l1 = l1.min(last_line);
        let mut lines: Vec<usize> = (l0..=l1).collect();
        if let Some(pos) = lines.iter().position(|&line| line == cursor_line) {
            let line = lines.remove(pos);
            lines.insert(0, line);
        }
        let mut states = Vec::with_capacity(lines.len());
        for line in lines {
            let ls = self.line_start(line);
            let len = self.line_chars(line);
            let cursor_col = b.cursor.1.min(len);
            let anchor_col = b.anchor.1.min(len);
            let cursor = ls + cursor_col;
            let anchor = if anchor_col == cursor_col {
                None
            } else {
                Some(ls + anchor_col)
            };
            states.push((cursor, anchor, None));
        }
        self.block = None;
        self.store_caret_states_full(&states);
        true
    }

    /// Text inside a block selection: one line per row, separated by `\n`.
    pub fn block_text(&self, b: &BlockSel) -> String {
        let (l0, c0, l1, c1) = b.normalized();
        let mut out = Vec::new();
        let l1 = l1.min(self.len_lines().saturating_sub(1));
        for line in l0..=l1.min(self.len_lines().saturating_sub(1)) {
            let (s, e) = self.block_line_range(line, c0, c1);
            out.push(self.rope.slice(s..e).to_string());
        }
        out.join("\n")
    }

    /// Text that Copy / Cut should place on the clipboard: block, every selection
    /// joined by newlines in multi-caret mode, or the primary selection.
    pub fn clipboard_text(&self) -> String {
        if let Some(b) = self.active_block() {
            return self.block_text(&b);
        }
        let selections = self.all_selections();
        if selections.is_empty() {
            return String::new();
        }
        if selections.len() == 1 {
            let (s, e) = selections[0];
            return self.rope.slice(s..e).to_string();
        }
        selections
            .iter()
            .map(|&(s, e)| self.rope.slice(s..e).to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Delete the rectangular block and return the removed text.
    pub fn delete_block(&mut self, b: &BlockSel) -> String {
        let removed = self.block_text(b);
        let (l0, c0, l1, c1) = b.normalized();
        let last_line = l1.min(self.len_lines().saturating_sub(1));
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for line in l0..=last_line {
            let (s, e) = self.block_line_range(line, c0, c1);
            if e > s {
                edits.push((s, e, String::new()));
            }
        }
        if !edits.is_empty() {
            self.apply_multi_edits(&edits);
        }
        let ls = self.line_start(l0.min(self.len_lines() - 1));
        let text_len = self.line_text(l0.min(self.len_lines() - 1)).chars().count();
        self.cursor = ls + c0.min(text_len);
        self.anchor = None;
        self.goal_col = None;
        self.block = None;
        self.clear_extra_carets();
        removed
    }

    /// Replace the rectangular block on every covered line with `text` (typing in
    /// column mode). Leaves the caret after the inserted text on the first line.
    pub fn replace_block(&mut self, b: &BlockSel, text: &str) -> bool {
        let (l0, c0, l1, c1) = b.normalized();
        let last_line = l1.min(self.len_lines().saturating_sub(1));
        let new_len = text.chars().count();
        let old_len = self.rope.len_chars();
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for line in l0..=last_line {
            let (s, e) = self.block_line_range(line, c0, c1);
            edits.push((s, e, text.to_string()));
        }
        if edits.is_empty() {
            self.block = None;
            return false;
        }
        let caret_anchor = edits[0].0;
        self.apply_multi_edits(&edits);
        // Number of inserted chars before the caret (only edits on the first line).
        let delta = new_len as isize - (edits[0].1 - edits[0].0) as isize;
        let target = if new_len >= (edits[0].1 - edits[0].0) {
            (caret_anchor as isize + new_len as isize).max(0) as usize
        } else {
            (self.cursor as isize).max(0) as usize
        };
        let _ = delta;
        let _ = old_len;
        self.cursor = target.min(self.len_chars());
        self.anchor = None;
        self.goal_col = None;
        self.block = None;
        self.clear_extra_carets();
        true
    }

    /// Caret states `(caret, anchor, goal_column)`, primary first.
    fn caret_states_full(&self) -> Vec<(usize, Option<usize>, Option<usize>)> {
        let len = self.len_chars();
        let clamp = |p: usize| p.min(len);
        let mut states = Vec::with_capacity(1 + self.extra_carets.len());
        states.push((clamp(self.cursor), self.anchor.map(clamp), self.goal_col));
        for (i, &pos) in self.extra_carets.iter().enumerate() {
            let anchor = self.extra_anchors.get(i).copied().flatten().map(clamp);
            let goal = self.extra_goal_cols.get(i).copied().flatten();
            states.push((clamp(pos), anchor, goal));
        }
        states
    }

    /// Caret states without goal columns (primary first).
    pub(in crate::core::document) fn caret_states(&self) -> Vec<(usize, Option<usize>)> {
        self.caret_states_full()
            .into_iter()
            .map(|(pos, anchor, _)| (pos, anchor))
            .collect()
    }

    /// Store caret states back (index 0 = primary). Duplicate carets are merged
    /// (the primary wins), empty selections collapse to plain carets and extra carets
    /// are kept sorted.
    fn store_caret_states_full(&mut self, states: &[(usize, Option<usize>, Option<usize>)]) {
        let len = self.len_chars();
        let clamp = |p: usize| p.min(len);
        let primary = states.first().copied().unwrap_or((0, None, None));
        let primary_pos = clamp(primary.0);
        let primary_anchor = primary.1.map(clamp).filter(|a| *a != primary_pos);
        let mut extras: Vec<(usize, Option<usize>, Option<usize>)> = Vec::new();
        for &(pos, anchor, goal) in states.iter().skip(1) {
            let pos = clamp(pos);
            if pos == primary_pos || extras.iter().any(|(p, _, _)| *p == pos) {
                continue;
            }
            let anchor = anchor.map(clamp).filter(|a| *a != pos);
            extras.push((pos, anchor, goal));
        }
        extras.sort_by_key(|(pos, _, _)| *pos);
        self.cursor = primary_pos;
        self.anchor = primary_anchor;
        self.goal_col = primary.2;
        self.extra_carets = extras.iter().map(|(pos, _, _)| *pos).collect();
        self.extra_anchors = extras.iter().map(|(_, anchor, _)| *anchor).collect();
        self.extra_goal_cols = extras.iter().map(|(_, _, goal)| *goal).collect();
        // Remember the post-edit caret layout on the most recent edit record so
        // undo / redo can restore multi-caret state.
        if self
            .undo_stack
            .last()
            .is_some_and(|r| r.extras_after.is_none())
        {
            let states = self.extra_states();
            if let Some(rec) = self.undo_stack.last_mut() {
                rec.extras_after = Some(states);
            }
        }
    }

    pub(in crate::core::document) fn store_caret_states(
        &mut self,
        states: &[(usize, Option<usize>)],
    ) {
        let full: Vec<(usize, Option<usize>, Option<usize>)> = states
            .iter()
            .map(|&(pos, anchor)| (pos, anchor, None))
            .collect();
        self.store_caret_states_full(&full);
    }

    /// Number of distinct carets (primary + extras).
    pub fn caret_count(&self) -> usize {
        let mut all = self.extra_carets.clone();
        all.push(self.cursor);
        all.sort_unstable();
        all.dedup();
        all.len()
    }

    /// Sorted non-empty selections from the primary caret and every extra caret.
    ///
    /// The ranges are the exact per-caret selections (`anchor..cursor`, sorted).
    /// Visual joining of selected rows is handled at paint time by the editor, so
    /// text operations keep operating on the exact selected characters.
    pub fn all_selections(&self) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        for (pos, anchor) in self.caret_states() {
            if let Some(anchor) = anchor {
                if anchor != pos {
                    out.push((anchor.min(pos), anchor.max(pos)));
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Add a secondary caret at `pos` (does nothing when it coincides with an
    /// existing caret). Returns true when a caret was added.
    pub fn add_extra_caret(&mut self, pos: usize) -> bool {
        let len = self.len_chars();
        let pos = pos.min(len);
        if pos == self.cursor.min(len) || self.extra_carets.contains(&pos) {
            return false;
        }
        let mut states = self.caret_states();
        states.push((pos, None));
        self.store_caret_states(&states);
        true
    }

    /// Toggle a secondary caret at `pos`. Returns true when a caret was added and
    /// false when an existing caret was removed (or nothing happened).
    pub fn toggle_extra_caret(&mut self, pos: usize) -> bool {
        let len = self.len_chars();
        let pos = pos.min(len);
        if let Some(idx) = self.extra_carets.iter().position(|p| *p == pos) {
            self.extra_carets.remove(idx);
            if idx < self.extra_anchors.len() {
                self.extra_anchors.remove(idx);
            }
            if idx < self.extra_goal_cols.len() {
                self.extra_goal_cols.remove(idx);
            }
            return false;
        }
        self.add_extra_caret(pos)
    }

    /// Add a caret on the line above (`down = false`) or below (`down = true`) the
    /// outermost caret, keeping its column. Returns true when a caret was added.
    pub fn add_caret_vertical(&mut self, down: bool) -> bool {
        let lines = self.len_lines();
        if lines <= 1 {
            return false;
        }
        let states = self.caret_states();
        let mut extreme: Option<(usize, usize)> = None;
        for &(pos, _) in &states {
            let (line, col) = self.line_col(pos.min(self.len_chars()));
            let better = match extreme {
                None => true,
                Some((el, ec)) => {
                    if down {
                        line > el || (line == el && col > ec)
                    } else {
                        line < el || (line == el && col < ec)
                    }
                }
            };
            if better {
                extreme = Some((line, col));
            }
        }
        let Some((line, col)) = extreme else {
            return false;
        };
        let target = if down {
            if line + 1 >= lines {
                return false;
            }
            line + 1
        } else {
            let Some(t) = line.checked_sub(1) else {
                return false;
            };
            t
        };
        let pos = self.clamp_to_line(target, col);
        self.add_extra_caret(pos)
    }

    /// Insert `text` at every caret (replacing any per-caret selections) as one
    /// undoable edit.
    fn insert_at_carets(&mut self, text: &str, kind: EditKind) -> bool {
        let states = self.caret_states();
        let texts = vec![text.to_string(); states.len()];
        self.batch_insert_at_states(&texts, kind)
    }

    /// Replace each caret's selection with its own text (or insert at the caret when
    /// there is no selection) in a single undoable edit.
    fn batch_insert_at_states(&mut self, texts: &[String], _kind: EditKind) -> bool {
        let len = self.len_chars();
        let states = self.caret_states();
        let mut entries: Vec<(usize, usize, usize, String)> = Vec::with_capacity(states.len());
        for (i, &(pos, anchor)) in states.iter().enumerate() {
            let pos = pos.min(len);
            let (s, e) = match anchor {
                Some(a) if a.min(len) != pos => {
                    let a = a.min(len);
                    (a.min(pos), a.max(pos))
                }
                _ => (pos, pos),
            };
            let text = texts.get(i).cloned().unwrap_or_default();
            entries.push((s, e, i, text));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let mut kept: Vec<(usize, usize, usize, String)> = Vec::with_capacity(entries.len());
        for entry in &entries {
            if let Some(last) = kept.last() {
                let duplicate_empty = entry.0 == last.0 && entry.1 == last.1 && entry.0 == entry.1;
                if entry.0 < last.1 || duplicate_empty {
                    continue;
                }
            }
            kept.push(entry.clone());
        }
        if kept.is_empty() {
            return false;
        }
        let edits: Vec<(usize, usize, String)> = kept
            .iter()
            .map(|(s, e, _, text)| (*s, *e, text.clone()))
            .collect();
        let mut out: Vec<(usize, Option<usize>)> = states.clone();
        let mut delta: isize = 0;
        let mut next_kept = 0usize;
        for (s, e, idx, text) in &entries {
            let is_kept = kept
                .get(next_kept)
                .is_some_and(|k| k.0 == *s && k.1 == *e && k.2 == *idx);
            if is_kept {
                let inserted = text.chars().count() as isize;
                let pos = ((*s as isize + delta).max(0) as usize).saturating_add(inserted as usize);
                out[*idx] = (pos, None);
                delta += inserted - (*e as isize - *s as isize);
                next_kept += 1;
            } else {
                let pos = ((*s as isize + delta).max(0) as usize).min(len);
                out[*idx] = (pos, None);
            }
        }
        self.apply_multi_edits(&edits);
        self.store_caret_states(&out);
        true
    }

    /// Delete selections or one character per caret as a single undoable edit.
    fn delete_at_carets(&mut self, back: bool) -> bool {
        let len = self.len_chars();
        let states = self.caret_states();
        let mut targets: Vec<usize> = Vec::with_capacity(states.len());
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for &(pos, anchor) in &states {
            let pos = pos.min(len);
            if let Some(a) = anchor {
                let a = a.min(len);
                if a != pos {
                    let (s, e) = (a.min(pos), a.max(pos));
                    ranges.push((s, e));
                    targets.push(s);
                    continue;
                }
            }
            if back {
                if pos > 0 {
                    ranges.push((pos - 1, pos));
                    targets.push(pos - 1);
                } else {
                    targets.push(0);
                }
            } else if pos < len {
                ranges.push((pos, pos + 1));
                targets.push(pos);
            } else {
                targets.push(pos);
            }
        }
        if ranges.is_empty() {
            return false;
        }
        let edits = self.delete_ranges_as_edits(ranges);
        self.apply_multi_edits(&edits);
        let out: Vec<(usize, Option<usize>)> = targets
            .iter()
            .map(|&t| (map_pos_after_edits(t, &edits), None))
            .collect();
        self.store_caret_states(&out);
        true
    }

    /// Delete every non-empty selection at the carets, collapsing each caret to the
    /// start of its selection (carets without a selection stay put).
    fn delete_selections_at_carets(&mut self) -> bool {
        let len = self.len_chars();
        let states = self.caret_states();
        let mut targets: Vec<usize> = Vec::with_capacity(states.len());
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for &(pos, anchor) in &states {
            let pos = pos.min(len);
            let mut has_sel = false;
            if let Some(a) = anchor {
                let a = a.min(len);
                if a != pos {
                    let (s, e) = (a.min(pos), a.max(pos));
                    ranges.push((s, e));
                    targets.push(s);
                    has_sel = true;
                }
            }
            if !has_sel {
                targets.push(pos);
            }
        }
        if ranges.is_empty() {
            return false;
        }
        let edits = self.delete_ranges_as_edits(ranges);
        self.apply_multi_edits(&edits);
        let out: Vec<(usize, Option<usize>)> = targets
            .iter()
            .map(|&t| (map_pos_after_edits(t, &edits), None))
            .collect();
        self.store_caret_states(&out);
        true
    }

    /// Merge overlapping deletion ranges and turn them into empty-replacement edits.
    fn delete_ranges_as_edits(
        &self,
        mut ranges: Vec<(usize, usize)>,
    ) -> Vec<(usize, usize, String)> {
        ranges.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (s, e) in ranges {
            if let Some(last) = merged.last_mut() {
                if s <= last.1 {
                    last.1 = last.1.max(e);
                    continue;
                }
            }
            merged.push((s, e));
        }
        merged
            .into_iter()
            .map(|(s, e)| (s, e, String::new()))
            .collect()
    }

    /// Unified text insertion used by the editor: replaces a block selection, inserts at
    /// every caret in multi-caret mode, or replaces the normal selection/caret.
    pub fn insert_text_smart(&mut self, text: &str, kind: EditKind) -> bool {
        if let Some(b) = self.active_block() {
            return self.replace_block(&b, text);
        }
        if !self.extra_carets.is_empty() {
            return self.insert_at_carets(text, kind);
        }
        self.insert_at_cursor(text, kind);
        true
    }

    /// Leading whitespace of the line prefix ending at `pos` (used for auto-indent).
    fn indent_before(&self, pos: usize) -> String {
        let len = self.len_chars();
        let pos = pos.min(len);
        let (line, _) = self.line_col(pos);
        let ls = self.line_start(line);
        let upto = pos.min(self.line_end(line));
        let mut indent = String::new();
        for ch in self.rope.slice(ls..upto).chars() {
            if ch == ' ' || ch == '\t' {
                indent.push(ch);
            } else {
                break;
            }
        }
        indent
    }

    /// Unified newline insertion (block mode replaces the block with newlines per line).
    pub fn insert_newline_smart(&mut self, auto_indent: bool) -> bool {
        if self.active_block().is_some() {
            return self.insert_text_smart("\n", EditKind::Other);
        }
        if !self.extra_carets.is_empty() {
            if auto_indent {
                let states = self.caret_states();
                let len = self.len_chars();
                let texts: Vec<String> = states
                    .iter()
                    .map(|&(pos, anchor)| {
                        let pos = pos.min(len);
                        let start = anchor.map(|a| a.min(len).min(pos)).unwrap_or(pos);
                        format!("\n{}", self.indent_before(start))
                    })
                    .collect();
                return self.batch_insert_at_states(&texts, EditKind::Other);
            }
            return self.insert_at_carets("\n", EditKind::Other);
        }
        if auto_indent {
            self.insert_newline_autoindent();
        } else {
            self.insert_at_cursor("\n", EditKind::Other);
        }
        true
    }

    /// Unified backspace (block → delete rectangle, multi-caret → per caret).
    pub fn backspace_smart(&mut self) -> bool {
        if let Some(b) = self.active_block() {
            self.delete_block(&b);
            return true;
        }
        if !self.extra_carets.is_empty() {
            return self.delete_at_carets(true);
        }
        self.backspace()
    }

    /// Unified forward delete.
    pub fn delete_forward_smart(&mut self) -> bool {
        if let Some(b) = self.active_block() {
            self.delete_block(&b);
            return true;
        }
        if !self.extra_carets.is_empty() {
            return self.delete_at_carets(false);
        }
        self.delete_forward()
    }

    /// Cut the current block / multi-caret selection, returning the text for the clipboard.
    pub fn cut_smart(&mut self) -> String {
        if let Some(b) = self.active_block() {
            return self.delete_block(&b);
        }
        let text = self.clipboard_text();
        if text.is_empty() {
            return text;
        }
        if !self.extra_carets.is_empty() {
            self.delete_selections_at_carets();
        } else if let Some((s, e)) = self.selection() {
            self.apply_edit(s, e, "", EditKind::Other);
        }
        text
    }

    /// Horizontal caret movement: moves every caret (and extends selections when
    /// `extend` is true).
    pub fn move_carets_horizontal(&mut self, delta: isize, extend: bool) {
        self.block = None;
        let len = self.len_chars();
        let states = self.caret_states();
        let out: Vec<(usize, Option<usize>)> = states
            .into_iter()
            .map(|(pos, anchor)| {
                let target = if !extend {
                    match anchor.map(|a| a.min(len)).filter(|a| *a != pos) {
                        // Like Zed / Notepad++, a plain arrow collapses each
                        // selection to its edge before moving further.
                        Some(a) if delta < 0 => a.min(pos),
                        Some(a) if delta > 0 => a.max(pos),
                        _ => ((pos as isize) + delta).clamp(0, len as isize) as usize,
                    }
                } else {
                    ((pos as isize) + delta).clamp(0, len as isize) as usize
                };
                let new_anchor = if extend {
                    let a = anchor.unwrap_or(pos);
                    if a == target { None } else { Some(a) }
                } else {
                    None
                };
                (target, new_anchor)
            })
            .collect();
        self.store_caret_states(&out);
    }

    /// Vertical caret movement: moves every caret by `delta` lines, keeping each
    /// caret's preferred column and extending selections when `extend` is true.
    pub fn move_carets_vertical(&mut self, delta: i32, extend: bool) {
        self.block = None;
        if delta == 0 {
            return;
        }
        let n_lines = self.len_lines().max(1) as isize;
        let states = self.caret_states_full();
        let out: Vec<(usize, Option<usize>, Option<usize>)> = states
            .into_iter()
            .map(|(pos, anchor, goal)| {
                let (line, col) = self.line_col(pos);
                let goal = goal.unwrap_or(col);
                let target = (line as isize + delta as isize).clamp(0, n_lines - 1) as usize;
                let np = self.clamp_to_line(target, goal);
                let new_anchor = if extend {
                    let a = anchor.unwrap_or(pos);
                    if a == np { None } else { Some(a) }
                } else {
                    None
                };
                (np, new_anchor, Some(goal))
            })
            .collect();
        self.store_caret_states_full(&out);
    }

    /// Move every caret one word left (`dir < 0`) or right.
    pub fn move_carets_word(&mut self, dir: i8, extend: bool) {
        self.block = None;
        let len = self.len_chars();
        let states = self.caret_states();
        let out: Vec<(usize, Option<usize>)> = states
            .into_iter()
            .map(|(pos, anchor)| {
                let pos = pos.min(len);
                let target = if dir < 0 {
                    word_left(&self.rope, pos)
                } else {
                    word_right(&self.rope, pos)
                }
                .min(len);
                let new_anchor = if extend {
                    let a = anchor.unwrap_or(pos);
                    if a == target { None } else { Some(a) }
                } else {
                    None
                };
                (target, new_anchor)
            })
            .collect();
        self.store_caret_states(&out);
    }

    /// Move every caret to the start of its line (or the start of the document with
    /// `ctrl`).
    pub fn move_carets_home(&mut self, ctrl: bool, extend: bool) {
        self.block = None;
        let states = self.caret_states();
        let out: Vec<(usize, Option<usize>)> = states
            .into_iter()
            .map(|(pos, anchor)| {
                let target = if ctrl {
                    0
                } else {
                    let (line, _) = self.line_col(pos);
                    let ls = self.line_start(line);
                    let text = self.line_text(line);
                    let indent = text.chars().take_while(|c| *c == ' ' || *c == '\t').count();
                    let first_non_ws = (ls + indent).min(self.line_end(line));
                    if indent > 0 && pos == first_non_ws {
                        ls
                    } else {
                        first_non_ws
                    }
                };
                let new_anchor = if extend {
                    let a = anchor.unwrap_or(pos);
                    if a == target { None } else { Some(a) }
                } else {
                    None
                };
                (target, new_anchor)
            })
            .collect();
        self.store_caret_states(&out);
    }

    /// Move every caret to the end of its line (or the end of the document with
    /// `ctrl`).
    pub fn move_carets_end(&mut self, ctrl: bool, extend: bool) {
        self.block = None;
        let len = self.len_chars();
        let states = self.caret_states();
        let out: Vec<(usize, Option<usize>)> = states
            .into_iter()
            .map(|(pos, anchor)| {
                let target = if ctrl {
                    len
                } else {
                    let (line, _) = self.line_col(pos);
                    self.line_end(line).min(len)
                };
                let new_anchor = if extend {
                    let a = anchor.unwrap_or(pos);
                    if a == target { None } else { Some(a) }
                } else {
                    None
                };
                (target, new_anchor)
            })
            .collect();
        self.store_caret_states(&out);
    }

    /// Drop block selection and extra carets (normal caret/selection mode).
    pub fn clear_extras(&mut self) {
        self.block = None;
        self.clear_extra_carets();
    }

    /// Drop extra carets and their selections, keeping the primary selection.
    pub fn clear_extra_carets(&mut self) {
        self.extra_carets.clear();
        self.extra_anchors.clear();
        self.extra_goal_cols.clear();
    }

    /// True when any caret (primary or extra) has a non-empty selection.
    pub fn has_any_selection(&self) -> bool {
        !self.all_selections().is_empty()
    }

    // ------------------------------------------------------------------
    // Text transformations (sort, case, tabs/spaces, encoding)
    // ------------------------------------------------------------------

    /// Insert a format marker pair around every selected range (Notepad++ "Style
    /// Token"). See [`fmt::style_selection`].
    pub fn style_selection(&mut self, open: &str, close: &str) -> usize {
        fmt::style_selection(self, open, close)
    }

    /// Remove `open`/`close` format markers from the selected ranges. See
    /// [`fmt::clear_selection_style`].
    pub fn clear_selection_style(&mut self, open: &str, close: &str) -> usize {
        fmt::clear_selection_style(self, open, close)
    }

    /// Sort the selected lines, or the whole document when nothing is selected.
    /// `ignore_case` compares lowercased lines; `unique` removes duplicate lines.
    /// Returns true when the document changed.
    pub fn sort_lines(&mut self, ascending: bool, ignore_case: bool, unique: bool) -> bool {
        let has_sel = self.has_selection();
        let (l0, mut l1) = if has_sel {
            self.selected_line_range()
        } else {
            (0, self.len_lines().saturating_sub(1))
        };
        // A trailing newline creates a virtual empty last line; never sort that.
        if l1 > l0 && self.line_start(l1) == self.len_chars() && self.line_text(l1).is_empty() {
            l1 -= 1;
        }
        if l1 <= l0 && !has_sel {
            return false;
        }
        let block_start = self.line_start(l0);
        let block_end = self.line_end_with_newline(l1);
        let ends_nl = block_end > self.line_end(l1);
        let mut lines: Vec<String> = (l0..=l1).map(|i| self.line_text(i)).collect();
        let before: Vec<String> = lines.clone();
        let key = |s: &str| -> String {
            if ignore_case {
                s.to_lowercase()
            } else {
                s.to_string()
            }
        };
        if unique {
            // Stable de-duplication keeping the first occurrence, then sort.
            let mut seen = std::collections::HashSet::new();
            lines.retain(|line| seen.insert(key(line)));
        }
        if ascending {
            lines.sort_by_key(|a| key(a));
        } else {
            lines.sort_by_key(|a| std::cmp::Reverse(key(a)));
        }
        if lines == before {
            return false;
        }
        let mut new_block = lines.join("\n");
        if ends_nl {
            new_block.push('\n');
        }
        let old_cursor = self.cursor;
        let old_anchor = self.anchor;
        self.apply_edit(block_start, block_end, &new_block, EditKind::Other);
        let new_end = block_start + new_block.chars().count() - usize::from(ends_nl);
        if has_sel {
            self.anchor = Some(block_start);
            self.cursor = new_end.min(self.len_chars());
        } else {
            // Keep the caret on the same line number.
            let (line, col) = self.line_col(old_cursor.min(self.len_chars()));
            let _ = old_anchor;
            self.anchor = None;
            self.cursor = self.clamp_to_line(line, col);
        }
        true
    }

    /// Convert the case of every selection, or of the word under each caret when
    /// there is no selection. Returns true when the text changed.
    pub fn change_case(&mut self, mode: CaseMode) -> bool {
        let len = self.len_chars();
        let states = self.caret_states();
        let mut plans: Vec<Option<(usize, usize)>> = Vec::with_capacity(states.len());
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for &(pos, anchor) in &states {
            let pos = pos.min(len);
            let (start, end) = match anchor {
                Some(a) if a.min(len) != pos => {
                    let a = a.min(len);
                    (a.min(pos), a.max(pos))
                }
                _ => word_range(&self.rope, pos),
            };
            if start >= end {
                plans.push(None);
                continue;
            }
            let src = self.rope.slice(start..end).to_string();
            let out = apply_case_mode(&src, mode);
            let changed = out != src;
            let new_len = out.chars().count();
            if changed && !edits.iter().any(|(s, _, _)| *s == start) {
                edits.push((start, end, out));
            }
            plans.push(Some((start, new_len)));
        }
        if plans.iter().all(|p| p.is_none()) {
            return false;
        }
        edits.sort_by_key(|e| e.0);
        let mut kept: Vec<(usize, usize, String)> = Vec::new();
        for edit in edits {
            if let Some(last) = kept.last() {
                if edit.0 < last.1 {
                    continue;
                }
            }
            kept.push(edit);
        }
        let changed = !kept.is_empty();
        if changed {
            self.apply_multi_edits(&kept);
        }
        let out: Vec<(usize, Option<usize>)> = states
            .iter()
            .zip(plans.iter())
            .map(|(&(pos, _), plan)| match plan {
                Some((start, new_len)) => {
                    let new_start = map_pos_after_edits(*start, &kept);
                    (new_start + *new_len, Some(new_start))
                }
                None => (pos.min(len), None),
            })
            .collect();
        self.store_caret_states(&out);
        changed
    }

    /// Convert tabs to spaces (`to_spaces = true`) or leading spaces to tabs.
    /// Applies to the selected lines, or the whole document when nothing is selected.
    /// Returns the number of characters inserted or removed (0 = unchanged).
    pub fn convert_tabs(&mut self, to_spaces: bool, tab_width: usize) -> usize {
        let tab_width = tab_width.max(1);
        let has_sel = self.has_selection();
        let (l0, l1) = if has_sel {
            self.selected_line_range()
        } else {
            (0, self.len_lines().saturating_sub(1))
        };
        let block_start = self.line_start(l0);
        let block_end = self.line_end_with_newline(l1);
        let ends_nl = block_end > self.line_end(l1);
        let mut changed = 0usize;
        let mut new_lines: Vec<String> = Vec::with_capacity(l1 - l0 + 1);
        for line in l0..=l1 {
            let text = self.line_text(line);
            let (out, delta) = if to_spaces {
                tabs_to_spaces_line(&text, tab_width)
            } else {
                spaces_to_tabs_line(&text, tab_width)
            };
            changed += delta;
            new_lines.push(out);
        }
        if changed == 0 {
            return 0;
        }
        let mut new_block = new_lines.join("\n");
        if ends_nl {
            new_block.push('\n');
        }
        let old_cursor = self.cursor;
        let old_anchor = self.anchor;
        self.apply_edit(block_start, block_end, &new_block, EditKind::Other);
        if has_sel {
            self.anchor = Some(block_start);
            self.cursor = (block_start + new_block.chars().count() - usize::from(ends_nl))
                .min(self.len_chars());
        } else {
            let (line, _) = self.line_col_before(old_cursor);
            let _ = old_anchor;
            self.anchor = None;
            self.cursor = self.line_start(line.min(self.len_lines() - 1));
        }
        changed
    }

    /// Approximate the line of a char index captured before the last edit (clamped).
    fn line_col_before(&self, pos: usize) -> (usize, usize) {
        self.line_col(pos.min(self.len_chars()))
    }

    /// Change the encoding used the next time the document is saved.
    pub fn set_encoding(&mut self, encoding: Encoding) -> bool {
        if self.encoding == encoding {
            return false;
        }
        self.encoding = encoding;
        self.dirty = true;
        true
    }

    /// Replace the buffer with the text decoded from raw bytes (lenient: invalid UTF-8
    /// becomes U+FFFD). Clears undo history and marks the document dirty.
    pub fn replace_from_bytes(&mut self, bytes: &[u8]) {
        let (rope, eol, encoding) = fileio::decode_bytes(bytes);
        if !self.has_cjk {
            self.has_cjk = rope_contains_cjk(&rope);
        }
        self.rope = rope;
        self.eol = eol;
        self.encoding = encoding;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_kind = None;
        self.cursor = 0;
        self.anchor = None;
        self.goal_col = None;
        self.highlight_dirty_from = 0;
        self.edit_epoch = next_edit_epoch();
        self.edit_log.clear();
        self.version = self.version.wrapping_add(1);
        self.dirty = true;
    }

    // ------------------------------------------------------------------
    // Saving
    // ------------------------------------------------------------------

    /// Save to `path` (or the current path). On success the document becomes clean.
    /// Uses streaming encoding so even huge buffers never need a second full-size copy.
    pub fn save(&mut self, path: Option<&Path>) -> Result<PathBuf, String> {
        let target: PathBuf = match path {
            Some(p) => p.to_path_buf(),
            None => self
                .path
                .clone()
                .ok_or_else(|| "No file path specified".to_string())?,
        };
        fileio::write_file(&target, &self.rope, self.eol, self.encoding)?;
        self.path = Some(target.clone());
        self.display_name = target
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| target.display().to_string());
        if !self.has_cjk && self.display_name.chars().any(is_cjk_char) {
            self.has_cjk = true;
        }
        self.dirty = false;
        self.saved_version = self.version;
        if self.encoding == Encoding::Utf8Lossy {
            self.encoding = Encoding::Utf8;
        }
        self.disk_bytes = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
        Ok(target)
    }

    /// Re-read the file from disk forcing `encoding` (re-decodes the bytes), clearing
    /// undo history and adopting the requested encoding.
    pub fn reload_with_encoding(&mut self, encoding: Encoding) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Err("Document is not backed by a file".into());
        };
        let fresh = Document::open_with_encoding(&path, Some(encoding))?;
        let cursor = self.cursor.min(fresh.len_chars());
        *self = fresh;
        self.cursor = cursor;
        Ok(())
    }

    /// Re-synchronise the text model after raw bytes were written to `path` by hex
    /// mode: decodes the bytes leniently, adopts the path and marks the document clean.
    pub fn sync_from_saved_bytes(&mut self, bytes: &[u8], path: &Path) -> Result<(), String> {
        let meta =
            std::fs::metadata(path).map_err(|e| format!("Cannot stat {}: {e}", path.display()))?;
        let (rope, eol, encoding) = fileio::decode_bytes(bytes);
        if !self.has_cjk {
            self.has_cjk = rope_contains_cjk(&rope);
        }
        self.rope = rope;
        self.eol = eol;
        self.encoding = encoding;
        self.path = Some(path.to_path_buf());
        self.display_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string());
        if !self.has_cjk && self.display_name.chars().any(is_cjk_char) {
            self.has_cjk = true;
        }
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_kind = None;
        self.cursor = 0;
        self.anchor = None;
        self.goal_col = None;
        self.highlight_dirty_from = 0;
        self.edit_epoch = next_edit_epoch();
        self.edit_log.clear();
        self.version = self.version.wrapping_add(1);
        self.dirty = false;
        self.saved_version = self.version;
        self.disk_bytes = meta.len();
        Ok(())
    }

    /// Revert to the on-disk contents (clears undo history).
    pub fn reload(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Err("Document is not backed by a file".into());
        };
        let fresh = Document::open(&path)?;
        let cursor = self.cursor.min(fresh.len_chars());
        *self = fresh;
        self.cursor = cursor;
        Ok(())
    }
}

/// Case conversion mode for [`Document::change_case`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseMode {
    Upper,
    Lower,
    Title,
    Invert,
}

/// Char range `(start, end)` of the word at `pos`. If the caret sits on a word
/// character the word is taken from it; otherwise the word ending at `pos` is used.
/// Map a document position through a sorted list of non-overlapping edits
/// `(start, end, replacement)`. Positions inside a replaced range collapse to the
/// start of the replacement.
fn map_pos_after_edits(pos: usize, edits: &[(usize, usize, String)]) -> usize {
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

pub fn word_range(rope: &Rope, pos: usize) -> (usize, usize) {
    let len = rope.len_chars();
    if len == 0 {
        return (0, 0);
    }
    let mut p = pos.min(len);
    if p == len || !is_word_char(rope.char(p)) {
        if p == 0 || !is_word_char(rope.char(p - 1)) {
            return (0, 0);
        }
        p -= 1;
    }
    let mut start = p;
    while start > 0 && is_word_char(rope.char(start - 1)) {
        start -= 1;
    }
    let mut end = p + 1;
    while end < len && is_word_char(rope.char(end)) {
        end += 1;
    }
    (start, end)
}

/// Apply a [`CaseMode`] to a string.
pub fn apply_case_mode(text: &str, mode: CaseMode) -> String {
    match mode {
        CaseMode::Upper => text.to_uppercase(),
        CaseMode::Lower => text.to_lowercase(),
        CaseMode::Invert => text
            .chars()
            .flat_map(|c| {
                if c.is_uppercase() {
                    c.to_lowercase().collect::<Vec<_>>()
                } else {
                    c.to_uppercase().collect::<Vec<_>>()
                }
            })
            .collect(),
        CaseMode::Title => {
            let mut out = String::with_capacity(text.len());
            let mut start_of_word = true;
            for c in text.chars() {
                if is_word_char(c) {
                    if start_of_word {
                        out.extend(c.to_uppercase());
                    } else {
                        out.extend(c.to_lowercase());
                    }
                    start_of_word = false;
                } else {
                    out.extend(c.to_lowercase());
                    start_of_word = true;
                }
            }
            out
        }
    }
}

fn tabs_to_spaces_line(line: &str, tab_width: usize) -> (String, usize) {
    if !line.contains('\t') {
        return (line.to_string(), 0);
    }
    let mut out = String::with_capacity(line.len());
    let mut col = 0usize;
    let mut replaced = 0usize;
    for c in line.chars() {
        if c == '\t' {
            let n = tab_width - (col % tab_width);
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
            replaced += 1;
        } else {
            out.push(c);
            col += 1;
        }
    }
    (out, replaced)
}

fn spaces_to_tabs_line(line: &str, tab_width: usize) -> (String, usize) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut spaces = 0usize;
    while i < bytes.len() && bytes[i] == b' ' {
        spaces += 1;
        i += 1;
    }
    if spaces < tab_width {
        return (line.to_string(), 0);
    }
    let tabs = spaces / tab_width;
    let rem = spaces % tab_width;
    let mut out = String::with_capacity(line.len() - spaces + tabs + rem);
    out.extend(std::iter::repeat_n('\t', tabs));
    out.extend(std::iter::repeat_n(' ', rem));
    out.push_str(&line[i..]);
    // Report removed characters (tabs replace tab_width spaces).
    (out, spaces - (tabs + rem))
}

/// Convert CRLF and lone CR to LF.
pub fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

/// Word character classification used for Ctrl+Arrow navigation.
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Move one "word" to the left from `pos`.
pub fn word_left(rope: &Rope, pos: usize) -> usize {
    let mut p = pos.min(rope.len_chars());
    let mut chars = (0..p).rev().map(|i| rope.char(i));
    // Skip whitespace.
    let mut next = chars.next();
    while let Some(c) = next {
        if c.is_whitespace() {
            p -= 1;
            next = chars.next();
        } else {
            break;
        }
    }
    if let Some(c) = next {
        let word = is_word_char(c);
        // Consume the run of same-class characters.
        loop {
            p -= 1;
            match chars.next() {
                Some(n) if is_word_char(n) == word && n != '\n' => {}
                _ => break,
            }
        }
    }
    p
}

/// Move one "word" to the right from `pos`.
pub fn word_right(rope: &Rope, pos: usize) -> usize {
    let len = rope.len_chars();
    let mut p = pos.min(len);
    let mut chars = (p..len).map(|i| rope.char(i));
    let mut next = chars.next();
    while let Some(c) = next {
        if c.is_whitespace() {
            p += 1;
            next = chars.next();
        } else {
            break;
        }
    }
    if let Some(c) = next {
        let word = is_word_char(c);
        loop {
            p += 1;
            match chars.next() {
                Some(n) if is_word_char(n) == word && n != '\n' => {}
                _ => break,
            }
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_document_basics() {
        let doc = Document::new_untitled(1);
        assert_eq!(doc.len_lines(), 1);
        assert_eq!(doc.len_chars(), 0);
        assert_eq!(doc.line_col(0), (0, 0));
        assert_eq!(doc.line_text(0), "");
    }

    #[test]
    fn cjk_presence_is_tracked_across_load_and_edit() {
        let cjk = Document::from_text("zh.txt", "你好，世界\n");
        assert!(cjk.has_cjk);
        let mut ascii = Document::from_text("en.txt", "hello\n");
        assert!(!ascii.has_cjk);
        ascii.apply_edit(0, 0, "中", EditKind::Other);
        assert!(ascii.has_cjk);
    }

    #[test]
    fn insert_and_undo_redo() {
        let mut doc = Document::new_untitled(1);
        doc.apply_edit(0, 0, "hello", EditKind::Typing);
        assert_eq!(doc.text(), "hello");
        doc.apply_edit(5, 5, " world", EditKind::Typing);
        assert_eq!(doc.text(), "hello world");
        assert_eq!(doc.cursor, 11);
        assert!(doc.undo());
        // typing edits are coalesced
        assert_eq!(doc.text(), "");
        assert!(doc.redo());
        assert_eq!(doc.text(), "hello world");
        assert_eq!(doc.cursor, 11);
        assert!(doc.undo());
        assert_eq!(doc.text(), "");
        assert!(!doc.can_undo());
    }

    #[test]
    fn backspace_coalesces_and_undoes() {
        let mut doc = Document::from_text("t", "abc");
        doc.cursor = 3;
        assert!(doc.backspace());
        assert!(doc.backspace());
        assert_eq!(doc.text(), "a");
        assert_eq!(doc.cursor, 1);
        assert!(doc.undo());
        assert_eq!(doc.text(), "abc");
        assert_eq!(doc.cursor, 3);
    }

    #[test]
    fn line_col_mapping() {
        let doc = Document::from_text("t", "alpha\nbeta\ngamma");
        assert_eq!(doc.len_lines(), 3);
        assert_eq!(doc.line_col(0), (0, 0));
        assert_eq!(doc.line_col(5), (0, 5));
        assert_eq!(doc.line_col(6), (1, 0));
        assert_eq!(doc.line_col(11), (2, 0));
        assert_eq!(doc.line_col(16), (2, 5));
        assert_eq!(doc.line_start(2), 11);
        assert_eq!(doc.line_end(1), 10);
        assert_eq!(doc.line_text(1), "beta");
    }

    #[test]
    fn trailing_newline_creates_empty_line() {
        let doc = Document::from_text("t", "a\n");
        assert_eq!(doc.len_lines(), 2);
        assert_eq!(doc.line_text(1), "");
        assert_eq!(doc.line_col(2), (1, 0));
    }

    #[test]
    fn eol_detection() {
        assert_eq!(Eol::detect("a\r\nb\r\n"), Eol::Crlf);
        assert_eq!(Eol::detect("a\nb\n"), Eol::Lf);
        assert_eq!(Eol::detect("a\rb\r"), Eol::Cr);
        assert_eq!(Eol::detect("plain"), Eol::Lf);
    }

    #[test]
    fn multiline_edit_and_selection() {
        let mut doc = Document::from_text("t", "one\ntwo\nthree");
        doc.anchor = Some(4);
        doc.cursor = 7;
        assert_eq!(doc.selected_text(), "two");
        doc.insert_at_cursor("2", EditKind::Typing);
        assert_eq!(doc.text(), "one\n2\nthree");
        assert_eq!(doc.cursor, 5);
        assert!(doc.undo());
        assert_eq!(doc.text(), "one\ntwo\nthree");
    }

    #[test]
    fn duplicate_line_works() {
        let mut doc = Document::from_text("t", "alpha\nbeta\ngamma");
        doc.cursor = 1; // line 0
        assert!(doc.duplicate_lines());
        assert_eq!(doc.text(), "alpha\nalpha\nbeta\ngamma");
        assert_eq!(doc.line_col(doc.cursor), (1, 1));
        doc.cursor = 15; // beta
        assert!(doc.duplicate_lines());
        assert_eq!(doc.text(), "alpha\nalpha\nbeta\nbeta\ngamma");
        assert!(doc.undo());
        assert_eq!(doc.text(), "alpha\nalpha\nbeta\ngamma");
    }

    #[test]
    fn duplicate_last_line_without_newline() {
        let mut doc = Document::from_text("t", "a\nb");
        doc.cursor = 2;
        assert!(doc.duplicate_lines());
        assert_eq!(doc.text(), "a\nb\nb");
        assert_eq!(doc.line_col(doc.cursor), (2, 0));
    }

    #[test]
    fn delete_lines_works() {
        let mut doc = Document::from_text("t", "a\nb\nc");
        doc.cursor = 2; // line 1
        assert!(doc.delete_lines());
        assert_eq!(doc.text(), "a\nc");
        assert_eq!(doc.line_col(doc.cursor), (1, 0));
        doc.cursor = 2;
        assert!(doc.delete_lines());
        assert_eq!(doc.text(), "a\n");
        assert_eq!(doc.line_col(doc.cursor), (1, 0));
    }

    #[test]
    fn move_lines_up_and_down() {
        let mut doc = Document::from_text("t", "one\ntwo\nthree");
        doc.cursor = 5; // line 1
        assert!(doc.move_lines(true));
        assert_eq!(doc.text(), "two\none\nthree");
        assert_eq!(doc.line_text(0), "two");
        assert_eq!(doc.line_col(doc.cursor), (0, 1));
        assert!(doc.move_lines(false));
        assert_eq!(doc.text(), "one\ntwo\nthree");

        doc.cursor = 8; // line 2 "three"
        assert!(doc.move_lines(true));
        assert_eq!(doc.text(), "one\nthree\ntwo");
        assert!(doc.move_lines(false));
    }

    #[test]
    fn move_last_line_down_swaps_without_trailing_newline() {
        let mut doc = Document::from_text("t", "a\nb");
        doc.cursor = 0;
        assert!(doc.move_lines(false));
        assert_eq!(doc.text(), "b\na");
        assert!(doc.move_lines(true));
        assert_eq!(doc.text(), "a\nb");
    }

    #[test]
    fn indent_and_outdent() {
        let mut doc = Document::from_text("t", "a\nb\nc");
        doc.cursor = 0;
        assert!(doc.indent_lines(false, 4, false));
        assert_eq!(doc.text(), "    a\nb\nc");
        assert_eq!(doc.cursor, 4);
        doc.anchor = Some(0);
        doc.cursor = doc.len_chars();
        assert!(doc.indent_lines(false, 4, false));
        assert_eq!(doc.text(), "        a\n    b\n    c");
        assert!(doc.indent_lines(true, 4, false));
        assert_eq!(doc.text(), "    a\nb\nc");
        assert!(doc.indent_lines(true, 4, false));
        assert_eq!(doc.text(), "a\nb\nc");
    }

    #[test]
    fn toggle_comments() {
        let mut doc = Document::from_text("t", "fn a() {\n    let x = 1;\n}");
        doc.anchor = Some(0);
        doc.cursor = doc.len_chars();
        assert!(doc.toggle_comment("//"));
        assert_eq!(doc.text(), "// fn a() {\n//     let x = 1;\n// }");
        assert!(doc.toggle_comment("//"));
        assert_eq!(doc.text(), "fn a() {\n    let x = 1;\n}");
    }

    #[test]
    fn toggle_comments_mixed_indent() {
        let mut doc = Document::from_text("t", "    a\n  b");
        doc.anchor = Some(0);
        doc.cursor = doc.len_chars();
        assert!(doc.toggle_comment("#"));
        assert_eq!(doc.text(), "  #   a\n  # b");
        assert!(doc.toggle_comment("#"));
        assert_eq!(doc.text(), "    a\n  b");
    }

    #[test]
    fn trim_trailing_whitespace_works() {
        let mut doc = Document::from_text("t", "a  \nb\t\nc");
        assert_eq!(doc.trim_trailing_whitespace(), 3);
        assert_eq!(doc.text(), "a\nb\nc");
        assert!(doc.undo());
        assert_eq!(doc.text(), "a  \nb\t\nc");
    }

    #[test]
    fn style_then_clear_column_selection_roundtrip() {
        let mut doc = Document::from_text("t", "abcdef\n123456\n");
        doc.anchor = Some(1);
        doc.cursor = 3;
        doc.extra_carets = vec![9];
        doc.extra_anchors = vec![Some(8)];
        assert_eq!(doc.style_selection("`", "`"), 2);
        // Both ranges wrapped and reselected.
        assert_eq!(doc.text(), "a`bc`def\n1`2`3456\n");
        assert_eq!(doc.all_selections().len(), 2);
        // Clearing strips the two pairs again.
        assert_eq!(doc.clear_selection_style("`", "`"), 4);
        assert_eq!(doc.text(), "abcdef\n123456\n");
    }

    #[test]
    fn style_selection_wraps_and_clears_markers() {
        let mut doc = Document::from_text("t", "hello world");
        doc.anchor = Some(0);
        doc.cursor = 5;
        assert_eq!(doc.style_selection("<red>", "</red>"), 1);
        assert_eq!(doc.text(), "<red>hello</red> world");
        // Styling again is idempotent.
        assert_eq!(doc.style_selection("<red>", "</red>"), 0);
        assert_eq!(doc.text(), "<red>hello</red> world");
        // Clearing strips the pair and leaves the selection on the text.
        let removed = doc.clear_selection_style("<red>", "</red>");
        assert_eq!(removed, 1);
        assert_eq!(doc.text(), "hello world");
        assert_eq!(doc.selection(), Some((0, 5)));
    }

    #[test]
    fn clear_style_expands_over_caret_only() {
        let mut doc = Document::from_text("t", "say <red>hi</red> now");
        let s = 9; // 'h', the first char inside the markers
        doc.anchor = Some(s);
        doc.cursor = s + 2;
        assert_eq!(doc.clear_selection_style("<red>", "</red>"), 1);
        assert_eq!(doc.text(), "say hi now");
    }

    #[test]
    fn style_selection_handles_asymmetric_markers_and_multi_ranges() {
        let mut doc = Document::from_text("t", "a b");
        doc.anchor = Some(0);
        doc.cursor = 1;
        assert_eq!(doc.style_selection("<red>", "</red>"), 1);
        assert_eq!(doc.text(), "<red>a</red> b");
        // Selecting two words (one existing caret per word) wraps both.
        let doc2 = &mut Document::from_text("t", "ab\ncd");
        doc2.anchor = Some(0);
        doc2.cursor = 2;
        doc2.extra_carets = vec![5];
        doc2.extra_anchors = vec![Some(3)];
        assert_eq!(doc2.style_selection("<red>", "</red>"), 2);
        assert_eq!(doc2.text(), "<red>ab</red>\n<red>cd</red>");
    }

    #[test]
    fn apply_multi_edits_single_undo() {
        let mut doc = Document::from_text("t", "foo bar foo baz foo");
        doc.apply_multi_edits(&[
            (0, 3, "qux".to_string()),
            (8, 11, "qux".to_string()),
            (16, 19, "qux".to_string()),
        ]);
        assert_eq!(doc.text(), "qux bar qux baz qux");
        assert!(doc.undo());
        assert_eq!(doc.text(), "foo bar foo baz foo");
    }

    #[test]
    fn word_navigation() {
        let doc = Document::from_text("t", "hello big_world  foo.bar");
        assert_eq!(word_right(&doc.rope, 0), 5);
        assert_eq!(word_right(&doc.rope, 5), 15);
        assert_eq!(word_right(&doc.rope, 15), 20);
        assert_eq!(word_left(&doc.rope, 22), 21);
        assert_eq!(word_left(&doc.rope, 21), 20);
        assert_eq!(word_left(&doc.rope, 20), 17);
        assert_eq!(word_left(&doc.rope, 17), 6);
        assert_eq!(word_left(&doc.rope, 6), 0);
    }

    #[test]
    fn autoindent_on_newline() {
        let mut doc = Document::from_text("t", "    let x = 1;");
        doc.cursor = 14;
        let pos = doc.insert_newline_autoindent();
        assert_eq!(doc.text(), "    let x = 1;\n    ");
        assert_eq!(pos, 19);
    }

    #[test]
    fn save_and_open_roundtrip() {
        let dir = std::env::temp_dir().join("notepadrs_test_io");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("roundtrip_crlf.txt");
        let mut doc = Document::from_text("x", "a\r\nb\r\n");
        doc.path = Some(path.clone());
        doc.eol = Eol::Crlf;
        doc.apply_edit(0, 0, "zz", EditKind::Other);
        doc.save(None).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes, b"zza\r\nb\r\n");
        let reopened = Document::open(&path).unwrap();
        assert_eq!(reopened.text(), "zza\nb\n");
        assert_eq!(reopened.eol, Eol::Crlf);
        assert_eq!(reopened.encoding, Encoding::Utf8);
        assert!(!reopened.dirty);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn utf16_and_bom_roundtrip() {
        let dir = std::env::temp_dir().join("notepadrs_test_io");
        let _ = std::fs::create_dir_all(&dir);

        let p16 = dir.join("utf16.txt");
        let mut bytes = vec![0xFF, 0xFE];
        for u in "héllo\r\nwörld".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(&p16, bytes).unwrap();
        let mut doc = Document::open(&p16).unwrap();
        assert_eq!(doc.text(), "héllo\nwörld");
        assert_eq!(doc.encoding, Encoding::Utf16LeBom);
        assert_eq!(doc.eol, Eol::Crlf);
        doc.apply_edit(0, 0, ">", EditKind::Other);
        doc.save(None).unwrap();
        let reread = Document::open(&p16).unwrap();
        assert_eq!(reread.text(), ">héllo\nwörld");
        assert_eq!(reread.encoding, Encoding::Utf16LeBom);

        let pb = dir.join("bom.txt");
        std::fs::write(&pb, b"\xEF\xBB\xBFhello").unwrap();
        let doc = Document::open(&pb).unwrap();
        assert_eq!(doc.text(), "hello");
        assert_eq!(doc.encoding, Encoding::Utf8Bom);
        let _ = std::fs::remove_file(&p16);
        let _ = std::fs::remove_file(&pb);
    }

    #[test]
    fn binary_files_are_rejected() {
        let dir = std::env::temp_dir().join("notepadrs_test_io");
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("bin.dat");
        std::fs::write(&p, [0x00, 0x01, 0x02, 0x00, 0xFF]).unwrap();
        assert!(Document::open(&p).is_err());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn reload_discards_changes() {
        let dir = std::env::temp_dir().join("notepadrs_test_io");
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("reload.txt");
        std::fs::write(&p, "original").unwrap();
        let mut doc = Document::open(&p).unwrap();
        doc.apply_edit(0, 0, "X", EditKind::Other);
        assert!(doc.dirty);
        doc.reload().unwrap();
        assert_eq!(doc.text(), "original");
        assert!(!doc.dirty);
        let _ = std::fs::remove_file(&p);
    }
}

#[cfg(test)]
mod parity_tests {
    use super::*;

    #[test]
    fn sort_lines_whole_document_and_selection() {
        let mut doc = Document::from_text("sort.txt", "pear\nApple\nbanana\n");
        assert!(doc.sort_lines(true, false, false));
        assert_eq!(doc.text(), "Apple\nbanana\npear\n");
        assert!(doc.sort_lines(false, true, false));
        assert_eq!(doc.text(), "pear\nbanana\nApple\n");
        // Already sorted → false.
        assert!(!doc.sort_lines(false, true, false));
        // Unique removes duplicates.
        let mut dup = Document::from_text("d.txt", "b\na\nb\nc\n");
        assert!(dup.sort_lines(true, false, true));
        assert_eq!(dup.text(), "a\nb\nc\n");
        // Selection sorts only the selected lines.
        let mut sel = Document::from_text("s.txt", "z\nc\na\ny\n");
        sel.anchor = Some(2);
        sel.cursor = 6; // covers lines 1..2 ("c\na\n")
        assert!(sel.sort_lines(true, false, false));
        assert_eq!(sel.text(), "z\na\nc\ny\n");
        assert!(sel.has_selection());
    }

    #[test]
    fn change_case_modes_and_word_at_cursor() {
        let mut doc = Document::from_text("c.txt", "hello World");
        doc.cursor = 2;
        assert!(doc.change_case(CaseMode::Upper));
        assert_eq!(doc.text(), "HELLO World");
        assert_eq!(doc.selected_text(), "HELLO");
        assert!(doc.change_case(CaseMode::Lower));
        assert_eq!(doc.text(), "hello World");
        assert!(doc.change_case(CaseMode::Title));
        assert_eq!(doc.text(), "Hello World");
        assert!(doc.change_case(CaseMode::Invert));
        // The selection covers the converted word ("Hello"), so only it inverts.
        assert_eq!(doc.text(), "hELLO World");
        // Already upper → no change reported.
        doc.select_all();
        assert!(doc.change_case(CaseMode::Upper));
        assert!(!doc.change_case(CaseMode::Upper));
        assert_eq!(doc.text(), "HELLO WORLD");
        // Title case handles punctuation boundaries.
        assert_eq!(
            apply_case_mode("foo-bar_baz qux", CaseMode::Title),
            "Foo-Bar_baz Qux"
        );
    }

    #[test]
    fn convert_tabs_round_trip() {
        // Tabs expand to the next tab stop: both lines' tabs land on column 4.
        let mut doc = Document::from_text("t.txt", "\ta\n  \tb\n");
        assert_eq!(doc.convert_tabs(true, 4), 2);
        assert_eq!(doc.text(), "    a\n    b\n");
        assert_eq!(doc.convert_tabs(false, 4), 6);
        assert_eq!(doc.text(), "\ta\n\tb\n");
        assert_eq!(doc.convert_tabs(true, 4), 2);
        assert_eq!(doc.text(), "    a\n    b\n");
        // Selection-limited conversion.
        let mut sel = Document::from_text("t2.txt", "\tx\nplain\n\ty\n");
        sel.anchor = Some(0);
        sel.cursor = 2; // first line only
        assert_eq!(sel.convert_tabs(true, 2), 1);
        assert_eq!(sel.text(), "  x\nplain\n\ty\n");
    }

    #[test]
    fn encoding_switch_marks_dirty() {
        let mut doc = Document::from_text("e.txt", "hi");
        assert!(!doc.set_encoding(Encoding::Utf8));
        assert!(doc.set_encoding(Encoding::Utf16Le));
        assert!(doc.dirty);
        assert_eq!(doc.encoding, Encoding::Utf16Le);
    }

    #[test]
    fn replace_from_bytes_decodes_leniently() {
        let mut doc = Document::from_text("h.bin", "ignored");
        doc.replace_from_bytes(&[0x41, 0x00, 0xFF, 0x0A, 0x42]);
        assert_eq!(doc.text(), "A\0\u{FFFD}\nB");
        assert_eq!(doc.encoding, Encoding::Utf8Lossy);
        assert!(doc.dirty);
        // UTF-16 LE BOM with CRLF.
        doc.replace_from_bytes(&[0xFF, 0xFE, b'h', 0, b'i', 0, 13, 0, 10, 0]);
        assert_eq!(doc.text(), "hi\n");
        assert_eq!(doc.eol, Eol::Crlf);
        assert_eq!(doc.encoding, Encoding::Utf16LeBom);
    }

    #[test]
    fn encode_rope_round_trips_through_decode_bytes() {
        let doc = Document::from_text("r.txt", "line1\nline2 世界\n");
        for enc in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16LeBom,
            Encoding::Utf16BeBom,
        ] {
            for eol in [Eol::Lf, Eol::Crlf] {
                let bytes = fileio::encode_rope(&doc.rope, eol, enc, 1 << 20).unwrap();
                let (rope, got_eol, got_enc) = fileio::decode_bytes(&bytes);
                assert_eq!(rope.to_string(), doc.rope.to_string(), "{enc:?} {eol:?}");
                assert_eq!(got_eol, eol);
                assert_eq!(got_enc, enc);
            }
        }
        assert!(fileio::encode_rope(&doc.rope, Eol::Lf, Encoding::Utf8, 4).is_err());
    }

    #[test]
    fn multi_caret_movement_preserves_columns() {
        let mut doc = Document::from_text("t", "abcd\nefgh\nijkl");
        doc.cursor = 1;
        assert!(doc.add_caret_vertical(true));
        assert_eq!(doc.extra_carets, vec![doc.line_start(1) + 1]);
        doc.move_carets_horizontal(1, false);
        assert_eq!(doc.cursor, 2);
        assert_eq!(doc.extra_carets, vec![doc.line_start(1) + 2]);
        doc.move_carets_vertical(1, false);
        assert_eq!(doc.cursor, doc.line_start(1) + 2);
        assert_eq!(doc.extra_carets, vec![doc.line_start(2) + 2]);
        doc.move_carets_home(false, false);
        assert_eq!(doc.cursor, doc.line_start(1));
        assert_eq!(doc.extra_carets, vec![doc.line_start(2)]);
        doc.move_carets_end(false, false);
        assert_eq!(doc.cursor, doc.line_end(1));
        assert_eq!(doc.extra_carets, vec![doc.line_end(2)]);
        doc.move_carets_word(-1, false);
        assert_eq!(doc.cursor, doc.line_start(1));
        assert_eq!(doc.extra_carets, vec![doc.line_start(2)]);

        // Preferred column survives crossing a shorter line.
        let mut doc = Document::from_text("t", "abcdef\nx\nabcdef");
        doc.cursor = doc.line_start(0) + 4;
        doc.move_carets_vertical(1, false);
        assert_eq!(doc.line_col(doc.cursor), (1, 1));
        doc.move_carets_vertical(1, false);
        assert_eq!(doc.line_col(doc.cursor), (2, 4));
    }

    #[test]
    fn multi_caret_add_and_toggle_carets() {
        let mut doc = Document::from_text("t", "one\ntwo\nthree");
        doc.cursor = 1;
        assert!(doc.add_caret_vertical(true));
        assert!(doc.add_caret_vertical(true));
        assert_eq!(doc.caret_count(), 3);
        // Adding past the last line does nothing.
        assert!(!doc.add_caret_vertical(true));
        // Toggling an existing caret removes it.
        let second = doc.line_start(1) + 1;
        assert!(!doc.toggle_extra_caret(second));
        assert!(!doc.extra_carets.contains(&second));
        assert_eq!(doc.caret_count(), 2);
    }

    #[test]
    fn multi_caret_selections_insert_and_cut() {
        let mut doc = Document::from_text("t", "abc\ndef\nghi\n");
        doc.cursor = 0;
        doc.extra_carets = vec![doc.line_start(1), doc.line_start(2)];
        doc.move_carets_horizontal(1, true);
        doc.move_carets_horizontal(1, true);
        assert_eq!(
            doc.all_selections(),
            vec![(0, 2), (4, 6), (8, 10)],
            "each caret should own a two-char selection"
        );
        assert_eq!(doc.clipboard_text(), "ab\nde\ngh");
        assert!(doc.insert_text_smart("X", EditKind::Other));
        assert_eq!(doc.text(), "Xc\nXf\nXi\n");
        assert_eq!(doc.caret_count(), 3);
        assert_eq!(doc.cursor, 1);
        assert_eq!(doc.extra_carets, vec![4, 7]);
        assert!(doc.all_selections().is_empty());

        // Selections cut together, joined by newlines on the clipboard.
        let mut doc = Document::from_text("t", "abc\ndef\nghi\n");
        doc.cursor = 0;
        doc.extra_carets = vec![doc.line_start(1), doc.line_start(2)];
        doc.move_carets_horizontal(1, true);
        doc.move_carets_horizontal(1, true);
        assert_eq!(doc.cut_smart(), "ab\nde\ngh");
        assert_eq!(doc.text(), "c\nf\ni\n");
        assert_eq!(doc.cursor, 0);
        assert_eq!(doc.extra_carets, vec![2, 4]);

        // Backspace removes each selection in one undoable edit.
        let mut doc = Document::from_text("t", "abc\ndef\nghi\n");
        doc.cursor = 0;
        doc.extra_carets = vec![doc.line_start(1), doc.line_start(2)];
        doc.move_carets_horizontal(2, true);
        assert!(doc.backspace_smart());
        assert_eq!(doc.text(), "c\nf\ni\n");
        assert!(doc.undo());
        assert_eq!(doc.text(), "abc\ndef\nghi\n");
    }

    #[test]
    fn multi_caret_newline_autoindent_and_paste() {
        let mut doc = Document::from_text("t", "    one\n    two");
        doc.cursor = doc.line_start(0) + 7;
        doc.extra_carets = vec![doc.line_start(1) + 7];
        assert!(doc.insert_newline_smart(true));
        assert_eq!(doc.text(), "    one\n    \n    two\n    ");
        // Typing after the auto-indented newlines inserts at both carets.
        assert!(doc.insert_text_smart("x", EditKind::Typing));
        assert_eq!(doc.text(), "    one\n    x\n    two\n    x");
    }

    #[test]
    fn multi_caret_line_operations_duplicate_delete_move() {
        // Duplicate disjoint caret lines.
        let mut doc = Document::from_text("t", "one\ntwo\nthree");
        doc.cursor = 1;
        doc.extra_carets = vec![doc.line_start(2) + 1];
        assert!(doc.duplicate_lines());
        assert_eq!(doc.text(), "one\none\ntwo\nthree\nthree");
        assert_eq!(doc.line_col(doc.cursor), (1, 1));
        assert_eq!(doc.line_col(doc.extra_carets[0]), (4, 1));

        // Delete disjoint caret lines.
        let mut doc = Document::from_text("t", "a\nb\nc\nd");
        doc.cursor = 0;
        doc.extra_carets = vec![doc.line_start(2)];
        assert!(doc.delete_lines());
        assert_eq!(doc.text(), "b\nd");
        assert_eq!(doc.line_col(doc.cursor), (0, 0));
        assert_eq!(doc.line_col(doc.extra_carets[0]), (1, 0));

        // Move disjoint caret lines up/down.
        let mut doc = Document::from_text("t", "a\nb\nc\nd");
        doc.cursor = 0;
        doc.extra_carets = vec![doc.line_start(2)];
        assert!(doc.move_lines(false));
        assert_eq!(doc.text(), "b\na\nd\nc");
        assert_eq!(doc.line_col(doc.cursor), (1, 0));
        assert_eq!(doc.line_col(doc.extra_carets[0]), (3, 0));
        assert!(doc.move_lines(true));
        assert_eq!(doc.text(), "a\nb\nc\nd");
        assert_eq!(doc.line_col(doc.cursor), (0, 0));
        assert_eq!(doc.line_col(doc.extra_carets[0]), (2, 0));

        // A caret on the first line cannot move up; the other line still can.
        doc.cursor = 0;
        doc.extra_carets = vec![doc.line_start(2)];
        assert!(doc.move_lines(true));
        assert_eq!(doc.text(), "a\nc\nb\nd");
    }

    #[test]
    fn multi_caret_comment_indent_and_case() {
        let mut doc = Document::from_text("t", "  a\n  b\n  c");
        doc.cursor = 0;
        doc.extra_carets = vec![doc.line_start(2)];
        assert!(doc.toggle_comment("//"));
        assert_eq!(doc.text(), "  // a\n  b\n  // c");
        assert!(doc.toggle_comment("//"));
        assert_eq!(doc.text(), "  a\n  b\n  c");

        assert!(doc.indent_lines(true, 2, false));
        assert_eq!(doc.text(), "a\n  b\nc");
        assert_eq!(doc.line_col(doc.cursor), (0, 0));
        assert_eq!(doc.line_col(doc.extra_carets[0]), (2, 0));
        assert!(doc.indent_lines(false, 2, false));
        assert_eq!(doc.text(), "  a\n  b\n  c");
        assert_eq!(doc.line_col(doc.cursor), (0, 2));
        assert_eq!(doc.line_col(doc.extra_carets[0]), (2, 2));

        // Case conversion converts the word under every caret.
        let mut doc = Document::from_text("t", "one two three");
        doc.cursor = 1;
        doc.extra_carets = vec![9];
        assert!(doc.change_case(CaseMode::Upper));
        assert_eq!(doc.text(), "ONE two THREE");
        assert_eq!(doc.all_selections(), vec![(0, 3), (8, 13)]);
        assert_eq!(doc.clipboard_text(), "ONE\nTHREE");
    }

    #[test]
    fn line_operations_remove_and_join() {
        let mut doc = Document::from_text("t", "a\n\nb\n\n\nc\n");
        assert_eq!(doc.remove_empty_lines(false), 3);
        assert_eq!(doc.text(), "a\nb\nc\n");

        let mut doc = Document::from_text("t", "a\n   \nb\n\t\n");
        assert_eq!(doc.remove_empty_lines(true), 2);
        assert_eq!(doc.text(), "a\nb\n");

        let mut doc = Document::from_text("t", "a\nb\na\nc\nb\n");
        assert_eq!(doc.remove_duplicate_lines(), 2);
        assert_eq!(doc.text(), "a\nb\nc\n");

        // Join with only a caret joins the current line with the next one.
        let mut doc = Document::from_text("t", "foo\n    bar\nbaz\n");
        doc.cursor = 0;
        assert!(doc.join_lines());
        assert_eq!(doc.text(), "foo bar\nbaz\n");
        assert_eq!(doc.line_col(doc.cursor), (0, 7));

        // Join selected lines into one line.
        let mut doc = Document::from_text("t", "foo\nbar\nbaz\n");
        doc.select_all();
        assert!(doc.join_lines());
        assert_eq!(doc.text(), "foo bar baz\n");
        assert_eq!(doc.line_col(doc.cursor), (0, 11));
    }
}
