//! Persistent user settings (stored as JSON in the platform config directory).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Which rendering backend to use for the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RendererKind {
    /// Pick the best backend automatically: GPU (`wgpu`) when a usable adapter exists,
    /// otherwise fall back to the CPU software rasterizer.
    #[default]
    Auto,
    /// Hardware accelerated rendering through `wgpu` (Vulkan / Metal / DirectX 12).
    Gpu,
    /// Pure software rasterizer presented through `softbuffer` (or an ARGB Wayland SHM
    /// presenter on Linux Wayland); needs no GPU.
    Cpu,
}

impl RendererKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "automatic" | "default" => Some(RendererKind::Auto),
            "gpu" | "wgpu" => Some(RendererKind::Gpu),
            "cpu" | "software" | "sw" => Some(RendererKind::Cpu),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RendererKind::Auto => "auto",
            RendererKind::Gpu => "gpu",
            RendererKind::Cpu => "cpu",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RendererKind::Auto => "Automatic (GPU, else CPU)",
            RendererKind::Gpu => "GPU (wgpu)",
            RendererKind::Cpu => "CPU (software)",
        }
    }

    /// Short label used in menus and status tooltips.
    pub fn short_label(self) -> &'static str {
        match self {
            RendererKind::Auto => "Automatic",
            RendererKind::Gpu => "GPU (wgpu)",
            RendererKind::Cpu => "CPU (software)",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub font_size: f32,
    pub renderer: RendererKind,
    pub word_wrap: bool,
    pub show_whitespace: bool,
    pub show_minimap: bool,
    pub sidebar_visible: bool,
    pub highlight_current_line: bool,
    pub tab_width: usize,
    pub insert_spaces: bool,
    pub auto_indent: bool,
    pub trim_on_save: bool,
    pub recent_files: Vec<String>,
    pub window_size: [f32; 2],
    /// Title-bar window button layout: `"auto"` (follow the desktop, e.g. GNOME
    /// `button-layout` on Wayland), or an explicit spec such as
    /// `":minimize,maximize,close"` (right) / `"close,minimize,maximize:"` (left).
    pub button_layout: String,
    /// Rounded window corners (DWM on Windows 11, transparent compositing on GPU and
    /// on the CPU/Wayland ARGB presenter).
    pub rounded_corners: bool,
    /// UI proportional font family (None = automatic).
    pub ui_font: Option<String>,
    /// Editor monospace font family (None = automatic).
    pub editor_font: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "Midnight".into(),
            font_size: 14.5,
            renderer: RendererKind::Auto,
            word_wrap: false,
            show_whitespace: false,
            show_minimap: true,
            sidebar_visible: false,
            highlight_current_line: true,
            tab_width: 4,
            insert_spaces: true,
            auto_indent: true,
            trim_on_save: false,
            recent_files: Vec::new(),
            window_size: [1360.0, 860.0],
            button_layout: "auto".into(),
            rounded_corners: true,
            ui_font: None,
            editor_font: None,
        }
    }
}

impl Settings {
    pub fn normalize(&mut self) {
        self.font_size = self.font_size.clamp(8.0, 42.0);
        self.tab_width = self.tab_width.clamp(1, 8);
        self.window_size[0] = self.window_size[0].clamp(720.0, 7680.0);
        self.window_size[1] = self.window_size[1].clamp(480.0, 4320.0);
        if crate::core::theme::Palette::ALL
            .iter()
            .all(|p| !p.name.eq_ignore_ascii_case(&self.theme))
        {
            self.theme = "Midnight".into();
        }
        // Keep recent list tidy.
        self.recent_files.truncate(20);
    }

    pub fn add_recent(&mut self, path: &std::path::Path) {
        let s = path.to_string_lossy().to_string();
        self.recent_files.retain(|p| p != &s);
        self.recent_files.insert(0, s);
        self.recent_files.truncate(20);
    }

    pub fn remove_recent(&mut self, path: &str) {
        self.recent_files.retain(|p| p != path);
    }

    pub fn config_path() -> Option<PathBuf> {
        // Allow tests and portable setups to redirect the config location.
        if let Ok(dir) = std::env::var("NOTEPADRS_CONFIG_DIR") {
            if !dir.trim().is_empty() {
                return Some(PathBuf::from(dir).join("config.json"));
            }
        }
        dirs::config_dir().map(|d| d.join("notepadrs").join("config.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<Settings>(&text) {
            Ok(mut s) => {
                s.normalize();
                s
            }
            Err(err) => {
                log::warn!("Ignoring invalid config at {}: {err}", path.display());
                Self::default()
            }
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = Self::config_path() else {
            return Err("Cannot determine config directory".into());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Cannot create config dir: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, json).map_err(|e| format!("Cannot write config: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_are_sane() {
        let s = Settings::default();
        assert_eq!(s.renderer, RendererKind::Auto);
        assert_eq!(s.theme, "Midnight");
        assert!(s.font_size >= 12.0);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn settings_roundtrip_json() {
        let mut s = Settings::default();
        s.theme = "Daylight".into();
        s.font_size = 18.0;
        s.renderer = RendererKind::Cpu;
        s.word_wrap = true;
        s.add_recent(std::path::Path::new("/tmp/a.txt"));
        s.add_recent(std::path::Path::new("/tmp/a.txt"));
        s.add_recent(std::path::Path::new("/tmp/b.txt"));
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.theme, "Daylight");
        assert_eq!(back.renderer, RendererKind::Cpu);
        assert!(back.word_wrap);
        assert_eq!(back.recent_files, vec!["/tmp/b.txt", "/tmp/a.txt"]);
    }

    #[test]
    fn unknown_fields_and_missing_fields_are_tolerated() {
        let json = r#"{ "theme": "Nope", "font_size": 1000, "future_field": true }"#;
        let mut s: Settings = serde_json::from_str(json).unwrap();
        s.normalize();
        assert_eq!(s.theme, "Midnight");
        assert_eq!(s.font_size, 42.0);
        assert!(s.show_minimap);
    }

    #[test]
    fn renderer_parse() {
        assert_eq!(RendererKind::parse("CPU"), Some(RendererKind::Cpu));
        assert_eq!(RendererKind::parse("gpu"), Some(RendererKind::Gpu));
        assert_eq!(RendererKind::parse("metal"), None);
    }
}
