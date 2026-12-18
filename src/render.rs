//! Rendering backends and the native window event loop.
//!
//! * [`software`] — a pure-CPU rasterizer for egui triangles (no GPU involved).
//! * [`cpu`] — winit + softbuffer (or ARGB Wayland SHM) presentation of the software framebuffer.
//! * [`gpu`] — winit + wgpu hardware accelerated presentation through `egui-wgpu`.
//!
//! Both backends share the exact same application UI (`EditorApp::ui`); only the final
//! presentation step differs.

pub mod cpu;
pub mod gpu;
#[cfg(target_os = "macos")]
mod macos_open;
pub mod software;
#[cfg(target_os = "linux")]
mod wayland_shm;

use crate::app::Action;
use crate::core::settings::RendererKind;
use crate::engine::Engine;
use crate::ui::UiLocal;
use egui::epaint::ClippedPrimitive;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

pub struct RunConfig {
    pub window_size: (f32, f32),
    /// When set, exit after rendering this many frames (used by `--smoke-test`).
    pub smoke_frames: Option<usize>,
    /// Draw rounded window corners.
    pub rounded_corners: bool,
}

#[allow(clippy::large_enum_variant)]
enum Backend {
    Cpu(cpu::CpuBackend),
    Gpu(gpu::GpuBackend),
}

impl Backend {
    fn resize(&mut self, size: winit::dpi::PhysicalSize<u32>) {
        match self {
            Backend::Cpu(b) => b.resize(size),
            Backend::Gpu(b) => b.resize(size),
        }
    }
}

struct Runner {
    ctx: egui::Context,
    engine: Engine,
    local: UiLocal,
    mode: RendererKind,
    egui_winit: Option<egui_winit::State>,
    window: Option<Arc<Window>>,
    backend: Option<Backend>,
    repaint_at: Option<Instant>,
    smoke_frames: Option<usize>,
    frames_rendered: usize,
    last_title: String,
    occluded: bool,
    last_window_logical: Option<(f32, f32)>,
    /// Pointer button state reconciliation for egui. Wayland grabs used by
    /// `xdg_toplevel.move` / resize can swallow the button release, leaving egui
    /// convinced that a button is still held (which suppresses all hover feedback).
    pointer: PointerReconcile,
    last_pointer_pos: Option<egui::Pos2>,
}

/// Tracks winit mouse buttons and synthesizes the releases that the compositor does not
/// deliver after an interactive window move/resize or when focus is lost mid-press.
#[derive(Default)]
struct PointerReconcile {
    down: [bool; 3],
    release: [bool; 3],
}

impl PointerReconcile {
    fn index(button: winit::event::MouseButton) -> Option<usize> {
        use winit::event::MouseButton;
        match button {
            MouseButton::Left => Some(0),
            MouseButton::Right => Some(1),
            MouseButton::Middle => Some(2),
            _ => None,
        }
    }

    fn on_mouse_input(&mut self, button: winit::event::MouseButton, pressed: bool) {
        if let Some(i) = Self::index(button) {
            self.down[i] = pressed;
            if !pressed {
                // The real release arrived, so no synthetic one is needed.
                self.release[i] = false;
            }
        }
    }

    /// A native grab (window move/resize) took over the pointer; make sure egui
    /// receives a release even if the compositor never forwards the real one.
    fn release_after_native_grab(&mut self) {
        self.down[0] = false;
        self.release[0] = true;
    }

    fn on_focus_lost(&mut self) {
        for i in 0..self.down.len() {
            if self.down[i] {
                self.down[i] = false;
                self.release[i] = true;
            }
        }
    }

    fn take(&mut self) -> [bool; 3] {
        std::mem::take(&mut self.release)
    }
}

impl Runner {
    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let (w, h, palette, title, rounded, dark) = {
            let st = self.engine.state();
            (
                st.settings.window_size[0],
                st.settings.window_size[1],
                st.palette.clone(),
                st.window_title(),
                st.settings.rounded_corners,
                st.palette.dark,
            )
        };
        let theme = if dark {
            winit::window::Theme::Dark
        } else {
            winit::window::Theme::Light
        };
        // The title bar is drawn by the application (frameless window). Outside Windows
        // the window surface is transparent so the rounded corners are composited by the
        // desktop. The CPU renderer can do the same on Linux Wayland through its ARGB SHM
        // presenter; other CPU paths (softbuffer XRGB) stay opaque, and Windows uses DWM.
        let cpu_wayland = cfg!(target_os = "linux")
            && matches!(self.mode, RendererKind::Cpu)
            && crate::core::window_chrome::on_wayland_session();
        let transparent = cfg!(not(target_os = "windows"))
            && rounded
            && (matches!(self.mode, RendererKind::Auto | RendererKind::Gpu) || cpu_wayland);
        let mut attrs = Window::default_attributes()
            .with_title(title)
            .with_inner_size(LogicalSize::new(w as f64, h as f64))
            .with_min_inner_size(LogicalSize::new(720.0, 480.0))
            .with_decorations(false)
            .with_transparent(transparent)
            .with_theme(Some(theme));
        if let Some(icon) = make_icon(&palette) {
            attrs = attrs.with_window_icon(Some(icon));
        }
        // X11 WM_CLASS and the Wayland xdg_toplevel app_id must match the installed
        // desktop entry (`notepadrs.desktop`) so GNOME Shell/Dock shows the app icon
        // instead of the generic gear and groups windows with the launcher.
        #[cfg(target_os = "linux")]
        {
            use winit::platform::startup_notify::{
                EventLoopExtStartupNotify, WindowAttributesExtStartupNotify,
                reset_activation_token_env,
            };
            use winit::platform::wayland::WindowAttributesExtWayland;
            // Complete the startup-notification / xdg_activation handshake advertised by
            // `StartupNotify=true` in notepadrs.desktop. Without this GNOME Shell has no
            // startup sequence to match and only discovers the app once the first frame
            // is mapped, so the Dash icon appears late. Resetting the environment stops
            // child processes from inheriting the one-shot token.
            if let Some(token) = event_loop.read_token_from_env() {
                attrs = attrs.with_activation_token(token);
            }
            reset_activation_token_env();
            attrs = attrs.with_name("notepadrs", "notepadrs");
        }
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|e| format!("cannot create window: {e}"))?,
        );
        crate::core::window_chrome::apply_native_chrome(&window, rounded);
        self.engine.state().transparent_chrome = transparent;
        let egui_winit = egui_winit::State::new(
            self.ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            Some(theme),
            None,
        );

        // Create the requested rendering backend. `Auto` prefers the GPU and falls back
        // to the CPU rasterizer when no usable adapter is available.
        let (backend, actual_mode, info) = match self.mode {
            RendererKind::Auto | RendererKind::Gpu => {
                match gpu::GpuBackend::new(&self.ctx, &window, transparent) {
                    Ok(gpu) => {
                        let info = gpu.info();
                        (Backend::Gpu(gpu), RendererKind::Gpu, info)
                    }
                    Err(err) => {
                        log::error!("GPU backend unavailable: {err}");
                        let cpu = cpu::CpuBackend::new(&window)?;
                        let info = cpu.info();
                        let msg = if self.mode == RendererKind::Auto {
                            format!("No usable GPU ({err}) — using the CPU renderer")
                        } else {
                            format!("GPU init failed ({err}) — falling back to CPU renderer")
                        };
                        self.engine
                            .state()
                            .toast(msg, crate::app::ToastKind::Warning);
                        (Backend::Cpu(cpu), RendererKind::Cpu, info)
                    }
                }
            }
            RendererKind::Cpu => {
                let cpu = cpu::CpuBackend::new(&window)?;
                let info = cpu.info();
                (Backend::Cpu(cpu), RendererKind::Cpu, info)
            }
        };
        {
            let mut st = self.engine.state();
            st.renderer = actual_mode;
            st.renderer_info = info;
            let can_transparent = match &backend {
                Backend::Gpu(_) => true,
                Backend::Cpu(cpu) => cpu.supports_transparency(),
            };
            if !can_transparent {
                st.transparent_chrome = false;
            }
            self.last_title = st.window_title();
        }
        self.egui_winit = Some(egui_winit);
        self.window = Some(window.clone());
        self.backend = Some(backend);
        window.request_redraw();
        self.repaint_at = Some(Instant::now());
        Ok(())
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop, window: &Arc<Window>) {
        if self.occluded {
            return;
        }
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        // Track the restore size while the window is in its normal state (see Resized).
        if !window.is_maximized() {
            let scale = window.scale_factor() as f32;
            self.last_window_logical =
                Some((size.width as f32 / scale, size.height as f32 / scale));
        }
        let (Some(driver), Some(backend)) = (self.egui_winit.as_mut(), self.backend.as_mut())
        else {
            return;
        };
        let mut raw_input = driver.take_egui_input(window);
        // Recover from pointer state that winit/egui never saw released (Wayland
        // window move/resize grabs and focus changes). Inject before the new pointer
        // events so a fresh click in the same frame still wins.
        let releases = self.pointer.take();
        if releases.iter().any(|&r| r) {
            let pos = self
                .last_pointer_pos
                .or_else(|| {
                    raw_input.events.iter().find_map(|e| match e {
                        egui::Event::PointerMoved(p) => Some(*p),
                        egui::Event::PointerButton { pos, .. } => Some(*pos),
                        _ => None,
                    })
                })
                .unwrap_or(egui::Pos2::ZERO);
            let buttons = [
                egui::PointerButton::Primary,
                egui::PointerButton::Secondary,
                egui::PointerButton::Middle,
            ];
            for (i, button) in buttons.into_iter().enumerate() {
                if releases[i] {
                    raw_input.events.insert(
                        0,
                        egui::Event::PointerButton {
                            pos,
                            button,
                            pressed: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    );
                }
            }
        }
        for event in &raw_input.events {
            match event {
                egui::Event::PointerMoved(p) => self.last_pointer_pos = Some(*p),
                egui::Event::PointerButton { pos, .. } => self.last_pointer_pos = Some(*pos),
                _ => {}
            }
        }
        let ctx = self.ctx.clone();
        // Keep egui's viewport info (maximized, focused, monitor size, …) in sync with the real
        // window every frame. Without this `ViewportInfo::maximized` stays at its initial `false`,
        // so the title-bar maximize/restore toggle would keep requesting "maximize" forever.
        {
            let vp = raw_input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default();
            egui_winit::update_viewport_info(vp, &ctx, window, false);
        }
        // UI phase: lock the engine state read-only while painting, collect actions.
        let (mut full_output, actions, window_menu_at) = {
            let mut state = self.engine.state();
            let local = &mut self.local;
            if state.fonts.cjk.is_none() && crate::ui::needs_cjk(&state, local) {
                if let Some(name) = crate::core::fonts::ensure_cjk(&ctx) {
                    state.fonts.cjk = Some(name);
                }
            }
            let full = ctx.run_ui(raw_input, |ui| crate::ui::ui(ui, &state, local));
            let actions = local.pending.take();
            let menu_at = local.pending_window_menu.take();
            (full, actions, menu_at)
        };

        // Native window menu (GNOME Wayland: right-click on the title bar).
        #[cfg(target_os = "linux")]
        if let Some((x, y)) = window_menu_at {
            window.show_window_menu(winit::dpi::LogicalPosition::new(x as f64, y as f64));
        }
        #[cfg(not(target_os = "linux"))]
        let _ = window_menu_at;

        driver.handle_platform_output(window, full_output.platform_output.clone());
        // Apply window-level requests from the UI (drag, resize, minimize, maximize, …).
        if let Some(vp) = full_output.viewport_output.get(&egui::ViewportId::ROOT) {
            let native_grab = vp.commands.iter().any(|c| {
                matches!(
                    c,
                    egui::ViewportCommand::StartDrag | egui::ViewportCommand::BeginResize(_)
                )
            });
            if apply_viewport_commands(window, &vp.commands) {
                // Close request from the viewport goes through the normal quit flow
                // (unsaved documents prompt first).
                self.engine.send(Action::HandleCloseRequest);
            }
            if native_grab {
                self.pointer.release_after_native_grab();
                // Run the synthetic release frame even if no further input arrives.
                window.request_redraw();
            }
        }
        self.engine.send_all(actions);
        let ppp = full_output.pixels_per_point;
        let primitives: Vec<ClippedPrimitive> =
            ctx.tessellate(std::mem::take(&mut full_output.shapes), ppp);
        // With a transparent window the corner pixels outside the rounded app shape
        // must stay alpha = 0 so the desktop shows through.
        let (transparent, window_bg) = {
            let st = self.engine.state();
            (st.transparent_chrome, st.palette.window_bg)
        };
        let clear = if transparent {
            egui::Color32::TRANSPARENT
        } else {
            window_bg
        };
        let clear_f = [
            clear.r() as f32 / 255.0,
            clear.g() as f32 / 255.0,
            clear.b() as f32 / 255.0,
            if transparent { 0.0 } else { 1.0 },
        ];

        let result = match backend {
            Backend::Cpu(b) => b.paint(&primitives, &mut full_output.textures_delta, ppp, clear),
            Backend::Gpu(b) => b.paint(
                window,
                &primitives,
                &mut full_output.textures_delta,
                ppp,
                clear_f,
            ),
        };
        if let Err(err) = result {
            log::error!("present failed: {err}");
        }

        let title = self.engine.state().window_title();
        if title != self.last_title {
            window.set_title(&title);
            self.last_title = title;
        }

        // Schedule the next repaint based on what the UI requested.
        let delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(Duration::MAX);
        if delay.is_zero() {
            self.repaint_at = Some(Instant::now());
            window.request_redraw();
        } else if delay < Duration::from_secs(3600) {
            self.repaint_at = Some(Instant::now() + delay);
        } else {
            self.repaint_at = None;
        }

        self.frames_rendered += 1;
        if let Some(max) = self.smoke_frames {
            if self.frames_rendered >= max {
                {
                    let st = self.engine.state();
                    println!(
                        "smoke-test OK: rendered {} frames with {} ({})",
                        self.frames_rendered,
                        st.renderer.label(),
                        st.renderer_info
                    );
                }
                event_loop.exit();
                return;
            }
        }
        if self.engine.state().exit_requested {
            event_loop.exit();
        }
    }
}

impl ApplicationHandler<Vec<PathBuf>> for Runner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        if let Err(err) = self.create_window(event_loop) {
            eprintln!("notepadrs: {err}");
            event_loop.exit();
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            // Finder's "Open With NotepadRS" / double-click documents arrive as Apple
            // events on macOS and are forwarded here through the event loop proxy.
            self.engine.send(Action::DropPaths(paths));
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.window.clone() else {
            return;
        };
        // Track the raw pointer buttons before routing the event to egui-winit.
        match &event {
            WindowEvent::MouseInput { state, button, .. } => {
                self.pointer
                    .on_mouse_input(*button, *state == winit::event::ElementState::Pressed);
            }
            WindowEvent::Focused(false) => self.pointer.on_focus_lost(),
            _ => {}
        }
        match event {
            WindowEvent::CloseRequested => {
                let can_exit = self.engine.state().handle_close_request();
                if can_exit {
                    event_loop.exit();
                } else {
                    window.request_redraw();
                }
            }
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    if let Some(b) = self.backend.as_mut() {
                        b.resize(size);
                    }
                    // Remember the restore (non-maximized) size only, so exiting while maximized
                    // does not persist the full-screen bounds as the next launch's window size.
                    if !window.is_maximized() {
                        let scale = window.scale_factor() as f32;
                        self.last_window_logical =
                            Some((size.width as f32 / scale, size.height as f32 / scale));
                    }
                }
                window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                self.redraw(event_loop, &window);
            }
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                if !occluded {
                    window.request_redraw();
                }
            }
            other => {
                if let Some(driver) = self.egui_winit.as_mut() {
                    let response = driver.on_window_event(&window, &other);
                    if response.repaint {
                        window.request_redraw();
                    }
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.engine.state().exit_requested {
            event_loop.exit();
            return;
        }
        if self.window.is_none() {
            return;
        }
        match self.repaint_at {
            Some(deadline) if Instant::now() >= deadline => {
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
                self.repaint_at = None;
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            Some(deadline) => {
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
            None => {
                event_loop.set_control_flow(ControlFlow::Wait);
            }
        }
    }
}

/// Run the native GUI event loop with the requested rendering backend.
#[allow(clippy::field_reassign_with_default)]
pub fn run(
    ctx: egui::Context,
    engine: Engine,
    mode: RendererKind,
    config: RunConfig,
) -> Result<(), String> {
    let event_loop = EventLoop::<Vec<PathBuf>>::with_user_event()
        .build()
        .map_err(|e| format!("cannot create event loop: {e}"))?;
    #[cfg(target_os = "macos")]
    macos_open::install(event_loop.create_proxy());
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut local = UiLocal::default();
    {
        let st = engine.state();
        local.chrome =
            crate::core::window_chrome::ButtonLayout::resolve(&st.settings.button_layout);
        local.chrome_key = st.settings.button_layout.clone();
    }
    let mut runner = Runner {
        ctx,
        engine,
        local,
        mode,
        egui_winit: None,
        window: None,
        backend: None,
        repaint_at: None,
        smoke_frames: config.smoke_frames,
        frames_rendered: 0,
        last_title: String::new(),
        occluded: false,
        last_window_logical: Some(config.window_size),
        pointer: PointerReconcile::default(),
        last_pointer_pos: None,
    };
    let result = event_loop
        .run_app(&mut runner)
        .map_err(|e| format!("event loop error: {e}"));
    // Persist window size and settings on exit.
    {
        let mut st = runner.engine.state();
        if let Some((w, h)) = runner.last_window_logical {
            if w >= 400.0 && h >= 300.0 {
                st.settings.window_size = [w, h];
            }
        }
        st.persist();
    }
    result
}

/// Procedurally generate a small rounded-square application icon.
fn make_icon(palette: &crate::core::theme::Palette) -> Option<winit::window::Icon> {
    const S: usize = 64;
    let mut rgba = vec![0u8; S * S * 4];
    let accent = palette.accent;
    let fg = palette.accent_text;
    let r = 14.0f32;
    for y in 0..S {
        for x in 0..S {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // Signed distance to a rounded square.
            let dx = (fx - 32.0).abs() - (32.0 - r);
            let dy = (fy - 32.0).abs() - (32.0 - r);
            let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
            let alpha = (0.5 - d).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let mut c = accent;
            let in_page = (18.0..=39.0).contains(&fx) && (12.0..=50.0).contains(&fy);
            let in_line = in_page
                && ((22.0..=25.0).contains(&fy) && (22.0..=35.0).contains(&fx)
                    || (30.0..=33.0).contains(&fy) && (22.0..=35.0).contains(&fx));
            let in_plus_v = (44.0..=50.0).contains(&fx) && (34.0..=56.0).contains(&fy);
            let in_plus_h = (38.0..=56.0).contains(&fx) && (42.0..=48.0).contains(&fy);
            if (in_page && !in_line) || in_plus_v || in_plus_h {
                c = fg;
            }
            let i = (y * S + x) * 4;
            rgba[i] = c.r();
            rgba[i + 1] = c.g();
            rgba[i + 2] = c.b();
            rgba[i + 3] = (alpha * 255.0).round() as u8;
        }
    }
    winit::window::Icon::from_rgba(rgba, S as u32, S as u32).ok()
}

/// Translate egui viewport commands into winit window operations.
/// Returns true when a `Close` command was seen.
fn apply_viewport_commands(window: &Window, commands: &[egui::ViewportCommand]) -> bool {
    use egui::ViewportCommand as V;
    let mut close = false;
    for cmd in commands {
        match cmd {
            V::Close => close = true,
            V::CancelClose => {}
            V::Title(t) => window.set_title(t),
            V::Transparent(b) => window.set_transparent(*b),
            V::Visible(b) => window.set_visible(*b),
            V::StartDrag => {
                if let Err(e) = window.drag_window() {
                    log::warn!("drag_window failed: {e}");
                }
            }
            V::OuterPosition(p) => {
                window.set_outer_position(winit::dpi::LogicalPosition::new(p.x as f64, p.y as f64))
            }
            V::InnerSize(s) => {
                let _ =
                    window.request_inner_size(winit::dpi::LogicalSize::new(s.x as f64, s.y as f64));
            }
            V::MinInnerSize(s) => {
                window
                    .set_min_inner_size(Some(winit::dpi::LogicalSize::new(s.x as f64, s.y as f64)));
            }
            V::MaxInnerSize(s) => {
                window
                    .set_max_inner_size(Some(winit::dpi::LogicalSize::new(s.x as f64, s.y as f64)));
            }
            V::BeginResize(dir) => {
                use winit::window::ResizeDirection as W;
                let d = match dir {
                    egui::ResizeDirection::North => W::North,
                    egui::ResizeDirection::South => W::South,
                    egui::ResizeDirection::East => W::East,
                    egui::ResizeDirection::West => W::West,
                    egui::ResizeDirection::NorthEast => W::NorthEast,
                    egui::ResizeDirection::SouthEast => W::SouthEast,
                    egui::ResizeDirection::NorthWest => W::NorthWest,
                    egui::ResizeDirection::SouthWest => W::SouthWest,
                };
                if let Err(e) = window.drag_resize_window(d) {
                    log::warn!("drag_resize_window failed: {e}");
                }
            }
            V::Resizable(b) => window.set_resizable(*b),
            V::EnableButtons { .. } | V::ResizeIncrements(_) => {}
            V::Minimized(b) => window.set_minimized(*b),
            V::Maximized(b) => window.set_maximized(*b),
            V::Fullscreen(b) => {
                if *b {
                    window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
                } else {
                    window.set_fullscreen(None);
                }
            }
            V::Decorations(b) => window.set_decorations(*b),
            _ => {}
        }
    }
    close
}

#[cfg(test)]
mod tests {
    use super::PointerReconcile;
    use winit::event::MouseButton;

    #[test]
    fn native_grab_and_focus_loss_schedule_synthetic_releases() {
        let mut p = PointerReconcile::default();
        p.release_after_native_grab();
        assert_eq!(p.take(), [true, false, false]);
        assert_eq!(p.take(), [false, false, false]);

        p.on_mouse_input(MouseButton::Left, true);
        p.on_focus_lost();
        assert_eq!(p.take(), [true, false, false]);

        // A real release clears the pending synthetic one.
        p.release_after_native_grab();
        p.on_mouse_input(MouseButton::Left, false);
        assert_eq!(p.take(), [false, false, false]);
    }
}
