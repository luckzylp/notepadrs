//! System font discovery and installation for egui.
//!
//! `fontdb` enumerates the host's installed font families on Windows, macOS and Linux,
//! so the user can pick any UI / editor font from the Settings window (persisted in
//! `Settings::ui_font` / `Settings::editor_font`). A CJK fallback is always appended
//! for the built-in Latin fonts, and a small set of well-known file-system locations
//! is used as a fallback when `fontdb` finds nothing (e.g. minimal containers).

use egui::{FontData, FontDefinitions, FontFamily};
use std::sync::{Arc, OnceLock};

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

const PREFERRED_UI: &[&str] = &[
    "Segoe UI",
    "SF Pro Text",
    "Inter",
    "Noto Sans",
    "Ubuntu",
    "Cantarell",
    "DejaVu Sans",
    "Liberation Sans",
];
const PREFERRED_MONO: &[&str] = &[
    "Cascadia Mono",
    "Cascadia Code",
    "Consolas",
    "JetBrains Mono",
    "SF Mono",
    "Menlo",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Ubuntu Mono",
    "Noto Sans Mono",
];
const PREFERRED_CJK: &[&str] = &[
    "Microsoft YaHei",
    "PingFang SC",
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "WenQuanYi Micro Hei",
    "WenQuanYi Zen Hei",
    "SimSun",
    "Droid Sans Fallback",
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
    // Fast path: with no explicit family choices we avoid scanning every installed font
    // (which can take seconds on systems with many CJK fonts) and use well-known paths.
    let wants_db = ui_choice.is_some() || mono_choice.is_some();
    let db = if wants_db { Some(database()) } else { None };
    let (ui_families, mono_families) = if let Some(db) = db {
        let (u, m) = list_families();
        let _ = db;
        (u, m)
    } else {
        (Vec::new(), Vec::new())
    };
    let mut fonts = FontDefinitions::default();
    let mut report = FontReport {
        ui_families: ui_families.clone(),
        mono_families: mono_families.clone(),
        ..Default::default()
    };

    // ---- UI font ----
    let ui_name = ui_choice
        .filter(|n| ui_families.iter().any(|f| f.eq_ignore_ascii_case(n)))
        .map(|s| s.to_string())
        .or_else(|| {
            db.and_then(|_| {
                PREFERRED_UI
                    .iter()
                    .find(|p| ui_families.iter().any(|f| f.eq_ignore_ascii_case(p)))
                    .map(|s| s.to_string())
            })
        });
    if let (Some(name), Some(db)) = (&ui_name, db) {
        if let Some(fd) = load_family(db, name) {
            fonts.font_data.insert("rs_ui".into(), Arc::new(fd));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "rs_ui".into());
            report.ui = Some(name.clone());
        }
    }
    if report.ui.is_none() {
        if let Some((name, data)) = load_first(UI_FONTS) {
            fonts.font_data.insert("rs_ui".into(), Arc::new(data));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "rs_ui".into());
            report.ui = Some(name);
        }
    }

    // ---- Editor (monospace) font ----
    let mono_name = mono_choice
        .filter(|n| mono_families.iter().any(|f| f.eq_ignore_ascii_case(n)))
        .map(|s| s.to_string())
        .or_else(|| {
            db.and_then(|_| {
                PREFERRED_MONO
                    .iter()
                    .find(|p| mono_families.iter().any(|f| f.eq_ignore_ascii_case(p)))
                    .map(|s| s.to_string())
            })
        });
    if let (Some(name), Some(db)) = (&mono_name, db) {
        if let Some(fd) = load_family(db, name) {
            fonts.font_data.insert("rs_mono".into(), Arc::new(fd));
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "rs_mono".into());
            report.mono = Some(name.clone());
        }
    }
    if report.mono.is_none() {
        if let Some((name, data)) = load_first(MONO_FONTS) {
            fonts.font_data.insert("rs_mono".into(), Arc::new(data));
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "rs_mono".into());
            report.mono = Some(name);
        }
    }

    // ---- CJK fallback (appended to both families) ----
    let cjk = match db {
        Some(db) => PREFERRED_CJK
            .iter()
            .find(|p| ui_families.iter().any(|f| f.eq_ignore_ascii_case(p)))
            .and_then(|n| load_family(db, n).map(|fd| (n.to_string(), fd)))
            .or_else(|| load_first(CJK_FONTS)),
        None => load_first(CJK_FONTS),
    };
    if let Some((name, data)) = cjk {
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
            ui.label("Hello 世界 — rs editor");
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
