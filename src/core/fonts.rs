//! Loads pleasant UI / monospace / CJK fonts from the host system when available.
//!
//! egui ships with good Latin fonts, but no CJK coverage. We probe well-known system
//! font locations on Windows, macOS and Linux and register whatever we find as primary
//! or fallback fonts. If nothing is found the built-in fonts are used unchanged.

use egui::{FontData, FontDefinitions, FontFamily};
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct FontReport {
    pub ui: Option<String>,
    pub mono: Option<String>,
    pub cjk: Option<String>,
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
    c("C:\\Windows\\Fonts\\segoeui.ttf"),
    c("C:\\Windows\\Fonts\\SegUIVar.ttf"),
    c("C:\\Windows\\Fonts\\tahoma.ttf"),
    c("C:\\Windows\\Fonts\\arial.ttf"),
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
    c("C:\\Windows\\Fonts\\CascadiaMono.ttf"),
    c("C:\\Windows\\Fonts\\consola.ttf"),
    c("C:\\Windows\\Fonts\\lucon.ttf"),
    c("C:\\Windows\\Fonts\\cour.ttf"),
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
    c("C:\\Windows\\Fonts\\msyh.ttc"),
    c("C:\\Windows\\Fonts\\msyh.ttf"),
    c("C:\\Windows\\Fonts\\simhei.ttf"),
    c("C:\\Windows\\Fonts\\simsun.ttc"),
    c("C:\\Windows\\Fonts\\Deng.ttf"),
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

fn load_first(list: &[Candidate]) -> Option<(String, FontData)> {
    for cand in list {
        let path = Path::new(cand.path);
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

/// Install system fonts into the egui context. Returns which fonts were picked.
pub fn install(ctx: &egui::Context) -> FontReport {
    let mut fonts = FontDefinitions::default();
    let mut report = FontReport::default();

    if let Some((name, data)) = load_first(UI_FONTS) {
        fonts.font_data.insert("rs_ui".into(), Arc::new(data));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "rs_ui".into());
        report.ui = Some(name);
    }
    if let Some((name, data)) = load_first(MONO_FONTS) {
        fonts.font_data.insert("rs_mono".into(), Arc::new(data));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "rs_mono".into());
        report.mono = Some(name);
    }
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

    ctx.set_fonts(fonts);
    report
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
        // At least one system font is normally found on desktop platforms.
        println!("fonts: {report:?}");
        // Run one headless frame so egui builds its font atlas (and parses the fonts).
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
    }
}
