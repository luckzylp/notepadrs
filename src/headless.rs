//! Headless rendering: drives the real application UI with an `egui::Context` and the
//! CPU software rasterizer, without opening a window. Used by `--screenshot`, `--smoke-test`
//! and the integration tests.

use crate::app::EditorApp;
use crate::core::fonts;
use crate::core::settings::{RendererKind, Settings};
use crate::core::syntax::SyntaxManager;
use crate::core::theme::Palette;
use crate::render::software::{save_png, SoftwareRenderer};
use egui::{pos2, vec2, Event, Pos2, RawInput, Rect, ViewportId};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Headless {
    pub ctx: egui::Context,
    pub app: EditorApp,
    pub renderer: SoftwareRenderer,
    pub width: u32,
    pub height: u32,
    pub time: f64,
    pub frames: usize,
    /// Events collected from platform output (e.g. clipboard copies) for tests.
    pub copied_texts: Vec<String>,
    /// Hovered files injected into every frame (simulates dragging over the window).
    pub hovered_overlay: Vec<egui::HoveredFile>,
    pending_dropped: Vec<egui::DroppedFileHandle>,
}

#[derive(Debug)]
struct PathDropped(PathBuf);

impl egui::DroppedFile for PathDropped {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

impl Headless {
    #[allow(clippy::field_reassign_with_default)]
    pub fn new(palette: Palette, width: u32, height: u32) -> Self {
        let mut settings = Settings::default();
        settings.theme = palette.name.to_string();
        settings.sidebar_visible = false;
        Self::with_settings(settings, width, height)
    }

    /// Create a headless session using the given settings (theme, font size, sidebar, …).
    /// The app always renders through the CPU software rasterizer.
    pub fn with_settings(mut settings: Settings, width: u32, height: u32) -> Self {
        let ctx = egui::Context::default();
        let fonts = fonts::install(&ctx);
        ctx.set_pixels_per_point(1.0);
        settings.normalize();
        let syntax = SyntaxManager::new();
        let app = EditorApp::new(
            settings,
            RendererKind::Cpu,
            "software rasterizer · headless CPU mode".to_string(),
            fonts,
            syntax,
        );
        let mut renderer = SoftwareRenderer::new();
        renderer.resize(width, height);
        Self {
            ctx,
            app,
            renderer,
            width,
            height,
            time: 0.0,
            frames: 0,
            copied_texts: Vec::new(),
            hovered_overlay: Vec::new(),
            pending_dropped: Vec::new(),
        }
    }

    /// Simulate dragging the given files over the window (shows the drop overlay).
    pub fn hover_paths(&mut self, paths: &[PathBuf]) {
        self.hovered_overlay = paths
            .iter()
            .map(|p| egui::HoveredFile {
                path: Some(p.clone()),
                ..Default::default()
            })
            .collect();
    }

    pub fn clear_hover(&mut self) {
        self.hovered_overlay.clear();
    }

    /// Simulate dropping a file or folder on the window during the next frame.
    pub fn drop_path(&mut self, path: impl Into<PathBuf>) {
        self.pending_dropped
            .push(Arc::new(PathDropped(path.into())));
    }

    pub fn events_for_platform_output(&mut self, output: &egui::PlatformOutput) {
        for cmd in &output.commands {
            if let egui::OutputCommand::CopyText(text) = cmd {
                self.copied_texts.push(text.clone());
            }
        }
    }

    /// Run one frame with the given input events.
    pub fn frame(&mut self, events: Vec<Event>) {
        self.time += 1.0 / 60.0;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(self.width as f32, self.height as f32),
            )),
            time: Some(self.time),
            events,
            focused: true,
            hovered_files: self.hovered_overlay.clone(),
            dropped_files: std::mem::take(&mut self.pending_dropped),
            ..Default::default()
        };
        let mut full = self.ctx.run_ui(raw, |ui| self.app.ui(ui));
        self.events_for_platform_output(&full.platform_output);
        self.renderer.apply_texture_set(&full.textures_delta);
        let primitives = self
            .ctx
            .tessellate(std::mem::take(&mut full.shapes), full.pixels_per_point);
        let clear = self.app.palette.window_bg;
        self.renderer
            .paint(&primitives, full.pixels_per_point, clear);
        self.renderer.apply_texture_free(&full.textures_delta);
        full.textures_delta.clear();
        let _ = full.platform_output;
        self.frames += 1;
    }

    /// Convenience: run `n` idle frames.
    pub fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(Vec::new());
        }
    }

    pub fn framebuffer(&self) -> &[u8] {
        self.renderer.framebuffer()
    }

    pub fn save_png(&self, path: &std::path::Path) -> Result<(), String> {
        save_png(path, self.width, self.height, self.framebuffer())
    }

    /// Simulate a primary mouse click at `pos` (press + release over two frames).
    pub fn click(&mut self, x: f32, y: f32) {
        let pos = pos2(x, y);
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        self.frame(vec![Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        self.frame(vec![]);
    }

    /// Simulate a key press + release with text input (for printable characters, pass
    /// `text = Some("a")`; for special keys pass `None`).
    pub fn press_key(&mut self, key: egui::Key, modifiers: egui::Modifiers, text: Option<&str>) {
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        if let Some(t) = text {
            self.frame(vec![Event::Text(t.to_string())]);
        }
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers,
        }]);
    }

    /// Type a plain string (each character as a text event).
    pub fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            if ch == '\n' {
                self.press_key(egui::Key::Enter, egui::Modifiers::NONE, None);
            } else {
                let key = key_for_char(ch);
                self.press_key(key, egui::Modifiers::NONE, Some(&ch.to_string()));
            }
        }
        self.frame(vec![]);
    }
}

fn key_for_char(ch: char) -> egui::Key {
    use egui::Key::*;
    match ch.to_ascii_lowercase() {
        'a' => A,
        'b' => B,
        'c' => C,
        'd' => D,
        'e' => E,
        'f' => F,
        'g' => G,
        'h' => H,
        'i' => I,
        'j' => J,
        'k' => K,
        'l' => L,
        'm' => M,
        'n' => N,
        'o' => O,
        'p' => P,
        'q' => Q,
        'r' => R,
        's' => S,
        't' => T,
        'u' => U,
        'v' => V,
        'w' => W,
        'x' => X,
        'y' => Y,
        'z' => Z,
        '0' => Num0,
        '1' => Num1,
        '2' => Num2,
        '3' => Num3,
        '4' => Num4,
        '5' => Num5,
        '6' => Num6,
        '7' => Num7,
        '8' => Num8,
        '9' => Num9,
        ' ' => Space,
        '/' => Slash,
        '.' => Period,
        ',' => Comma,
        '-' => Minus,
        '=' => Equals,
        ';' => Semicolon,
        '\'' => Quote,
        _ => Space,
    }
}

/// Render a screenshot of the welcome screen or the opened files without a GUI session.
pub fn render_screenshot(
    files: &[std::path::PathBuf],
    output: &std::path::Path,
    width: u32,
    height: u32,
    theme: Option<&str>,
    frames: usize,
) -> Result<(), String> {
    let palette = match theme {
        Some(t) => Palette::by_name(t),
        None => Palette::midnight(),
    };
    let mut headless = Headless::new(palette, width, height);
    for f in files {
        headless.app.open_path(f);
    }
    headless.frames(frames.max(3));
    headless.save_png(output)
}

/// Kept for reuse by other modules/tests.
pub fn viewport_id() -> ViewportId {
    ViewportId::ROOT
}
