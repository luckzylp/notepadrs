//! Headless rendering: drives the real UI + engine with an `egui::Context` and the CPU
//! software rasterizer, without opening a window. Used by `--screenshot` and tests.
//!
//! The engine worker thread is real here too; every frame flushes the UI's action queue
//! and synchronises with the worker so tests are deterministic.

use crate::app::{Action, EditorApp};
use crate::core::fonts;
use crate::core::settings::{RendererKind, Settings};
use crate::core::syntax::SyntaxManager;
use crate::core::theme::Palette;
use crate::engine::Engine;
use crate::render::software::{SoftwareRenderer, save_png};
use crate::ui::UiLocal;
use egui::{Event, Pos2, RawInput, Rect, ViewportId, pos2, vec2};
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};

pub struct Headless {
    pub ctx: egui::Context,
    pub engine: Engine,
    pub local: UiLocal,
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
    /// Viewport commands emitted by the last frame (for tests).
    pub last_viewport_commands: Vec<egui::ViewportCommand>,
    /// Every viewport command emitted so far (for tests).
    pub viewport_log: Vec<egui::ViewportCommand>,
    /// Cursor icon requested by the UI on the last frame (for tests).
    pub last_cursor_icon: egui::CursorIcon,
    /// IME request emitted by the UI on the last frame (for tests).
    pub last_ime: Option<egui::output::IMEOutput>,
    /// Simulated OS window maximized state reported through egui's viewport info (for tests).
    pub viewport_maximized: Option<bool>,
    /// Simulated OS window focus reported through egui's viewport info (for tests).
    pub viewport_focused: bool,
    /// Per-phase timings of the last frame in milliseconds (UI layout+paint, tessellation,
    /// software rasterisation + texture upload).
    pub last_ui_ms: f64,
    pub last_tess_ms: f64,
    pub last_paint_ms: f64,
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
    #[allow(clippy::field_reassign_with_default)]
    pub fn with_settings(mut settings: Settings, width: u32, height: u32) -> Self {
        let ctx = egui::Context::default();
        let fonts = fonts::install_with(
            &ctx,
            settings.ui_font.as_deref(),
            settings.editor_font.as_deref(),
        );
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
        let engine = Engine::spawn(ctx.clone(), app);
        let mut local = UiLocal::default();
        local.headless = true;
        local.chrome = crate::core::window_chrome::ButtonLayout::resolve("auto");
        let mut renderer = SoftwareRenderer::new();
        renderer.resize(width, height);
        Self {
            ctx,
            engine,
            local,
            renderer,
            width,
            height,
            time: 0.0,
            frames: 0,
            copied_texts: Vec::new(),
            hovered_overlay: Vec::new(),
            pending_dropped: Vec::new(),
            last_viewport_commands: Vec::new(),
            viewport_log: Vec::new(),
            last_cursor_icon: egui::CursorIcon::Default,
            last_ime: None,
            viewport_maximized: None,
            viewport_focused: true,
            last_ui_ms: 0.0,
            last_tess_ms: 0.0,
            last_paint_ms: 0.0,
        }
    }

    // ---- engine access helpers (tests) ----

    pub fn state(&self) -> MutexGuard<'_, EditorApp> {
        self.engine.state()
    }

    /// Mutate the engine state directly from a test (blocks the worker while running)
    /// and wait until the worker has caught up.
    pub fn with_state<R>(&self, f: impl FnOnce(&mut EditorApp) -> R) -> R {
        let mut guard = self.engine.state();
        let r = f(&mut guard);
        drop(guard);
        self.engine.sync();
        r
    }

    /// Queue an action for the engine and wait until it has been applied.
    pub fn act(&self, action: Action) {
        self.engine.send(action);
        self.engine.sync();
    }

    pub fn open_path(&self, path: &Path) -> bool {
        self.with_state(|s| s.open_path(path))
    }

    pub fn add_text_document(&self, name: &str, text: &str, language: Option<&str>) -> usize {
        self.with_state(|s| s.add_text_document(name, text, language))
    }

    pub fn active_text(&self) -> String {
        self.state()
            .active_tab()
            .map(|t| t.doc.text())
            .unwrap_or_default()
    }

    // ---- input simulation ----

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

    /// Run one frame with the given input events (UI → actions → engine → sync).
    pub fn frame(&mut self, events: Vec<Event>) {
        self.time += 1.0 / 60.0;
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(self.width as f32, self.height as f32),
            )),
            time: Some(self.time),
            events,
            focused: self.viewport_focused,
            hovered_files: self.hovered_overlay.clone(),
            dropped_files: std::mem::take(&mut self.pending_dropped),
            ..Default::default()
        };
        if self.viewport_maximized.is_some() || !self.viewport_focused {
            let vp = egui::ViewportInfo {
                maximized: self.viewport_maximized,
                focused: Some(self.viewport_focused),
                ..Default::default()
            };
            raw.viewports.insert(ViewportId::ROOT, vp);
        }
        let ctx = self.ctx.clone();
        let mut state = self.engine.state();
        let local = &mut self.local;
        if state.fonts.cjk.is_none() && crate::ui::needs_cjk(&state, local) {
            if let Some(name) = fonts::ensure_cjk(&ctx) {
                state.fonts.cjk = Some(name);
            }
        }
        let t_ui = std::time::Instant::now();
        let mut full = ctx.run_ui(raw, |ui| crate::ui::ui(ui, &state, local));
        let clear = if state.transparent_chrome {
            egui::Color32::TRANSPARENT
        } else {
            state.palette.window_bg
        };
        drop(state);
        let actions = self.local.pending.take();
        self.last_viewport_commands = full
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|v| v.commands.clone())
            .unwrap_or_default();
        self.last_cursor_icon = full.platform_output.cursor_icon;
        self.last_ime = full.platform_output.ime;
        self.viewport_log
            .extend(self.last_viewport_commands.iter().cloned());
        self.events_for_platform_output(&full.platform_output);
        let t_tess = std::time::Instant::now();
        self.last_ui_ms = t_tess.duration_since(t_ui).as_secs_f64() * 1000.0;
        let primitives = self
            .ctx
            .tessellate(std::mem::take(&mut full.shapes), full.pixels_per_point);
        let t_paint = std::time::Instant::now();
        self.last_tess_ms = t_paint.duration_since(t_tess).as_secs_f64() * 1000.0;
        self.renderer.apply_texture_set(&full.textures_delta);
        self.renderer
            .paint(&primitives, full.pixels_per_point, clear);
        self.renderer.apply_texture_free(&full.textures_delta);
        self.last_paint_ms = t_paint.elapsed().as_secs_f64() * 1000.0;
        full.textures_delta.clear();
        self.engine.send_all(actions);
        self.engine.sync();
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

    /// Simulate a primary mouse click at `pos` (press + release over several frames).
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

    /// Simulate a primary mouse click with modifiers (e.g. Ctrl+click, Shift+Alt+click).
    pub fn click_with(&mut self, x: f32, y: f32, modifiers: egui::Modifiers) {
        let pos = pos2(x, y);
        self.frame(vec![
            Event::ModifiersChanged(modifiers),
            Event::PointerMoved(pos),
        ]);
        self.frame(vec![Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers,
        }]);
        self.frame(vec![Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        }]);
        self.frame(vec![Event::ModifiersChanged(egui::Modifiers::NONE)]);
        self.frame(vec![]);
    }

    /// Simulate a key press + release with text input.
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
        headless.open_path(f);
    }
    headless.frames(frames.max(3));
    headless.save_png(output)
}

/// Kept for reuse by other modules/tests.
pub fn viewport_id() -> ViewportId {
    ViewportId::ROOT
}
