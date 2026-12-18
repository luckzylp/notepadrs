//! System font discovery and installation for egui.
//!
//! `fontdb` enumerates the host's installed font families on Windows, macOS and Linux,
//! so the user can pick any UI / editor font from the Settings window (persisted in
//! `Settings::ui_font` / `Settings::editor_font`). A CJK fallback is always appended
//! for the built-in Latin fonts, and a small set of well-known file-system locations
//! is used as a fallback when `fontdb` finds nothing (e.g. minimal containers).

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{FontData, FontDefinitions, FontFamily};
use std::sync::{Arc, OnceLock};

/// Append the CJK fallback to `ctx` without rebuilding the existing UI/monospace
/// definitions. Returns the fallback face name. Call this before `run_ui` so the
/// added font becomes active for the coming pass.
pub fn ensure_cjk(ctx: &egui::Context) -> Option<String> {
    let (name, data) = load_first(CJK_FONTS)?;
    ctx.add_font(FontInsert::new(
        "rs_cjk",
        data,
        vec![
            InsertFontFamily {
                family: FontFamily::Proportional,
                priority: FontPriority::Lowest,
            },
            InsertFontFamily {
                family: FontFamily::Monospace,
                priority: FontPriority::Lowest,
            },
        ],
    ));
    Some(name)
}

#[derive(Clone, Debug, Default)]
pub struct FontReport {
    /// Face name installed as the primary UI font.
    pub ui: Option<String>,
    /// Face name installed as the primary editor (monospace) font.
    pub mono: Option<String>,
    /// Face name installed as the CJK fallback.
    pub cjk: Option<String>,
    /// All selectable proportional families found on this system.
    pub ui_families: Vec<String>,
    /// All selectable monospace families found on this system.
    pub mono_families: Vec<String>,
}

struct Candidate {
    path: &'static str,
    index: u32,
}

const fn c(path: &'static str) -> Candidate {
    Candidate { path, index: 0 }
}

#[cfg(target_os = "windows")]
const UI_FONTS: &[Candidate] = &[
    c("C://Windows//Fonts//segoeui.ttf"),
    c("C://Windows//Fonts//SegUIVar.ttf"),
    c("C://Windows//Fonts//tahoma.ttf"),
    c("C://Windows//Fonts//arial.ttf"),
];
#[cfg(target_os = "macos")]
const UI_FONTS: &[Candidate] = &[
    c("/System/Library/Fonts/SFNS.ttf"),
    c("/System/Library/Fonts/Helvetica.ttc"),
    c("/Library/Fonts/Arial.ttf"),
];
#[cfg(all(unix, not(target_os = "macos")))]
const UI_FONTS: &[Candidate] = &[
    c("/usr/share/fonts/truetype/inter/Inter-Regular.ttf"),
    c("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf"),
    c("/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf"),
    c("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
    c("/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf"),
];

#[cfg(target_os = "windows")]
const MONO_FONTS: &[Candidate] = &[
    c("C://Windows//Fonts//CascadiaMono.ttf"),
    c("C://Windows//Fonts//consola.ttf"),
    c("C://Windows//Fonts//lucon.ttf"),
    c("C://Windows//Fonts//cour.ttf"),
];
#[cfg(target_os = "macos")]
const MONO_FONTS: &[Candidate] = &[
    c("/System/Library/Fonts/SFNSMono.ttf"),
    c("/System/Library/Fonts/Menlo.ttc"),
    c("/System/Library/Fonts/Monaco.ttf"),
];
#[cfg(all(unix, not(target_os = "macos")))]
const MONO_FONTS: &[Candidate] = &[
    c("/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf"),
    c("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
    c("/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf"),
    c("/usr/share/fonts/truetype/ubuntu/UbuntuMono-R.ttf"),
    c("/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf"),
];

#[cfg(target_os = "windows")]
const CJK_FONTS: &[Candidate] = &[
    c("C://Windows//Fonts//msyh.ttc"),
    c("C://Windows//Fonts//msyh.ttf"),
    c("C://Windows//Fonts//simhei.ttf"),
    c("C://Windows//Fonts//simsun.ttc"),
    c("C://Windows//Fonts//Deng.ttf"),
];
#[cfg(target_os = "macos")]
const CJK_FONTS: &[Candidate] = &[
    c("/System/Library/Fonts/PingFang.ttc"),
    c("/System/Library/Fonts/Hiragino Sans GB.ttc"),
    c("/System/Library/Fonts/STHeiti Light.ttc"),
];
#[cfg(all(unix, not(target_os = "macos")))]
const CJK_FONTS: &[Candidate] = &[
    c("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
    c("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"),
    c("/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc"),
    c("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc"),
    c("/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc"),
    c("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf"),
    c("/usr/share/fonts/truetype/arphic/uming.ttc"),
];

fn database() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

fn load_first(list: &[Candidate]) -> Option<(String, FontData)> {
    for cand in list {
        let path = std::path::Path::new(cand.path);
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if bytes.len() < 4096 {
            continue;
        }
        let mut data = FontData::from_owned(bytes);
        data.index = cand.index;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| cand.path.to_string());
        return Some((name, data));
    }
    None
}

fn load_family(db: &fontdb::Database, family: &str) -> Option<FontData> {
    let query = fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        weight: fontdb::Weight::NORMAL,
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
    };
    let id = db.query(&query)?;
    let (bytes, index) = db.with_face_data(id, |data, index| (data.to_vec(), index))?;
    if bytes.len() < 4096 {
        return None;
    }
    let mut fd = FontData::from_owned(bytes);
    fd.index = index;
    Some(fd)
}

#[cfg(target_os = "linux")]
fn load_family_fontconfig(family: &str) -> Result<Option<FontData>, ()> {
    use std::process::{Command, Stdio};
    let out = Command::new("fc-match")
        .args(["-f", "%{file}\n%{index}\n%{family}\n", family])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| ())?;
    if !out.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let file = lines.next().unwrap_or("");
    let index = lines
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let families = lines.next().unwrap_or("");
    if !families
        .split(',')
        .any(|f| f.trim().eq_ignore_ascii_case(family))
    {
        return Ok(None);
    }
    let bytes = std::fs::read(file).map_err(|_| ())?;
    if bytes.len() < 4096 {
        return Ok(None);
    }
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    Ok(Some(data))
}

fn load_requested_family(family: &str) -> Option<(String, FontData)> {
    #[cfg(target_os = "linux")]
    match load_family_fontconfig(family) {
        Ok(Some(data)) => return Some((family.to_string(), data)),
        Ok(None) => return None,
        Err(()) => {}
    }
    load_family(database(), family).map(|data| (family.to_string(), data))
}

/// List available font families: `(proportional, monospace)` sorted lists.
pub fn list_families() -> (Vec<String>, Vec<String>) {
    let db = database();
    let mut ui = std::collections::BTreeSet::new();
    let mut mono = std::collections::BTreeSet::new();
    let mut mono_names = std::collections::BTreeSet::new();
    for face in db.faces() {
        if face.style != fontdb::Style::Normal {
            continue;
        }
        for (name, _lang) in &face.families {
            if face.monospaced {
                mono_names.insert(name.clone());
            }
            ui.insert(name.clone());
        }
    }
    for m in &mono_names {
        ui.remove(m);
        mono.insert(m.clone());
    }
    (ui.into_iter().collect(), mono.into_iter().collect())
}

/// Install system fonts into the egui context. `ui_choice` / `mono_choice` are optional
/// family names (from the Settings window); unknown names fall back to smart defaults.
pub fn install_with(
    ctx: &egui::Context,
    ui_choice: Option<&str>,
    mono_choice: Option<&str>,
) -> FontReport {
    install_with_options(ctx, ui_choice, mono_choice, false)
}

/// Install fonts, optionally keeping the CJK fallback when the session already needs it.
/// Family enumeration is intentionally left to the background `list_families()` path so
/// startup never scans every installed font just to open the editor.
pub fn install_with_options(
    ctx: &egui::Context,
    ui_choice: Option<&str>,
    mono_choice: Option<&str>,
    include_cjk: bool,
) -> FontReport {
    let mut fonts = FontDefinitions::default();
    let mut report = FontReport::default();

    // ---- UI font ----
    if let Some((name, data)) = ui_choice
        .and_then(load_requested_family)
        .or_else(|| load_first(UI_FONTS))
    {
        fonts.font_data.insert("rs_ui".into(), Arc::new(data));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "rs_ui".into());
        report.ui = Some(name);
    }

    // ---- Editor (monospace) font ----
    if let Some((name, data)) = mono_choice
        .and_then(load_requested_family)
        .or_else(|| load_first(MONO_FONTS))
    {
        fonts.font_data.insert("rs_mono".into(), Arc::new(data));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "rs_mono".into());
        report.mono = Some(name);
    }

    // ---- CJK fallback (only if the session already needs it) ----
    if include_cjk {
        if let Some((name, data)) = load_first(CJK_FONTS) {
            fonts.font_data.insert("rs_cjk".into(), Arc::new(data));
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("rs_cjk".into());
            }
            report.cjk = Some(name);
        }
    }

    ctx.set_fonts(fonts);
    report
}

/// Install fonts with the default family choices.
pub fn install(ctx: &egui::Context) -> FontReport {
    install_with(ctx, None, None)
}

/// Row height of the monospace font. Must be called after at least one frame has been run.
pub fn row_height(ctx: &egui::Context, font_size: f32) -> f32 {
    let font_id = egui::FontId::new(font_size, FontFamily::Monospace);
    ctx.fonts_mut(|f| f.row_height(&font_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_never_panics_and_returns_row_height() {
        let ctx = egui::Context::default();
        let report = install(&ctx);
        println!("fonts: {report:?}");
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 300.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            ui.label("Hello 世界 — NotepadRS");
        });
        out.textures_delta.clear();
        let h = row_height(&ctx, 14.5);
        assert!(h > 8.0 && h < 40.0, "row height {h}");
        assert!(!report.ui_families.is_empty() || report.ui.is_some());
    }

    #[test]
    fn chooses_requested_monospace_family_when_available() {
        let (_, mono) = list_families();
        let ctx = egui::Context::default();
        if let Some(first) = mono.first() {
            let report = install_with(&ctx, None, Some(first));
            assert_eq!(report.mono.as_deref(), Some(first.as_str()));
        }
        let ctx = egui::Context::default();
        let report = install_with(&ctx, Some("No Such Font Family"), Some("No Such Mono"));
        assert!(report.mono.is_some());
    }
}
