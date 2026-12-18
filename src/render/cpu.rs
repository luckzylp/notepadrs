//! CPU rendering backend: software rasterizer + `softbuffer` presentation, with an
//! ARGB Wayland SHM presenter on Linux Wayland so CPU windows keep transparent rounded
//! corners. No GPU or graphics driver is required.

use crate::render::software::SoftwareRenderer;
use egui::Color32;
use egui::epaint::ClippedPrimitive;
use egui::epaint::textures::TexturesDelta;
use std::num::NonZeroU32;
use std::sync::Arc;
use winit::dpi::PhysicalSize;
use winit::window::Window;

enum Presenter {
    Softbuffer {
        /// Kept alive for the surface.
        context: softbuffer::Context<Arc<Window>>,
        surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    },
    #[cfg(target_os = "linux")]
    Wayland(Box<crate::render::wayland_shm::WaylandShm>),
}

pub struct CpuBackend {
    presenter: Presenter,
    renderer: SoftwareRenderer,
    width: u32,
    height: u32,
    supports_transparency: bool,
}

impl CpuBackend {
    pub fn new(window: &Arc<Window>) -> Result<Self, String> {
        let (presenter, supports_transparency) = make_presenter(window)?;
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let mut renderer = SoftwareRenderer::new();
        renderer.resize(width, height);
        Ok(Self {
            presenter,
            renderer,
            width,
            height,
            supports_transparency,
        })
    }

    pub fn info(&self) -> String {
        format!(
            "software rasterizer · CPU ({} threads) · {}×{} px",
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1),
            self.width,
            self.height
        )
    }

    /// Whether this presentation path can carry transparent rounded-corner pixels.
    pub fn supports_transparency(&self) -> bool {
        self.supports_transparency
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        if size.width != self.width || size.height != self.height {
            self.width = size.width;
            self.height = size.height;
            self.renderer.resize(size.width, size.height);
        }
    }

    pub fn paint(
        &mut self,
        primitives: &[ClippedPrimitive],
        textures_delta: &mut TexturesDelta,
        pixels_per_point: f32,
        clear: Color32,
    ) -> Result<(), String> {
        if self.width == 0 || self.height == 0 {
            return Ok(());
        }

        // 1. Upload new/changed textures (font atlas etc.).
        self.renderer.apply_texture_set(textures_delta);
        // 2. Rasterize all triangles on the CPU.
        self.renderer.paint(primitives, pixels_per_point, clear);
        // 3. Free textures egui no longer needs.
        self.renderer.apply_texture_free(textures_delta);
        textures_delta.clear();

        let fb = self.renderer.framebuffer();
        match &mut self.presenter {
            Presenter::Softbuffer { surface, .. } => {
                let (Some(w), Some(h)) =
                    (NonZeroU32::new(self.width), NonZeroU32::new(self.height))
                else {
                    return Ok(());
                };
                // Keep the softbuffer surface in sync with the framebuffer size.
                let _ = surface.resize(w, h);
                // Present the RGBA framebuffer as 0x00RRGGBB pixels through softbuffer.
                let mut buffer = surface
                    .buffer_mut()
                    .map_err(|e| format!("softbuffer buffer: {e}"))?;
                let n = buffer.len().min(fb.len() / 4);
                for i in 0..n {
                    let p = &fb[i * 4..i * 4 + 4];
                    buffer[i] = ((p[0] as u32) << 16) | ((p[1] as u32) << 8) | (p[2] as u32);
                }
                buffer
                    .present()
                    .map_err(|e| format!("softbuffer present: {e}"))?;
            }
            #[cfg(target_os = "linux")]
            Presenter::Wayland(wayland) => {
                wayland.present(fb, self.width, self.height)?;
            }
        }
        Ok(())
    }

    /// Access the softbuffer context when this backend uses softbuffer.
    pub fn context(&self) -> Option<&softbuffer::Context<Arc<Window>>> {
        match &self.presenter {
            Presenter::Softbuffer { context, .. } => Some(context),
            #[cfg(target_os = "linux")]
            Presenter::Wayland(_) => None,
        }
    }
}

fn make_presenter(window: &Arc<Window>) -> Result<(Presenter, bool), String> {
    #[cfg(target_os = "linux")]
    {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = window.window_handle() {
            if matches!(handle.as_raw(), RawWindowHandle::Wayland(_)) {
                match crate::render::wayland_shm::WaylandShm::new(window) {
                    Ok(presenter) => return Ok((Presenter::Wayland(Box::new(presenter)), true)),
                    Err(err) => {
                        log::warn!("Wayland ARGB presenter unavailable ({err}); using softbuffer");
                    }
                }
            }
        }
    }
    let context =
        softbuffer::Context::new(window.clone()).map_err(|e| format!("softbuffer context: {e}"))?;
    let surface = softbuffer::Surface::new(&context, window.clone())
        .map_err(|e| format!("softbuffer surface: {e}"))?;
    Ok((Presenter::Softbuffer { context, surface }, false))
}
