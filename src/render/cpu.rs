//! CPU rendering backend: software rasterizer + `softbuffer` presentation.
//! No GPU or graphics driver is required.

use crate::render::software::SoftwareRenderer;
use egui::epaint::textures::TexturesDelta;
use egui::epaint::ClippedPrimitive;
use egui::Color32;
use std::num::NonZeroU32;
use std::sync::Arc;
use winit::dpi::PhysicalSize;
use winit::window::Window;

pub struct CpuBackend {
    context: softbuffer::Context<Arc<Window>>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    renderer: SoftwareRenderer,
    width: u32,
    height: u32,
}

impl CpuBackend {
    pub fn new(window: &Arc<Window>) -> Result<Self, String> {
        let context = softbuffer::Context::new(window.clone())
            .map_err(|e| format!("softbuffer context: {e}"))?;
        let surface = softbuffer::Surface::new(&context, window.clone())
            .map_err(|e| format!("softbuffer surface: {e}"))?;
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let mut renderer = SoftwareRenderer::new();
        renderer.resize(width, height);
        Ok(Self {
            context,
            surface,
            renderer,
            width,
            height,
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
        let (Some(w), Some(h)) = (NonZeroU32::new(self.width), NonZeroU32::new(self.height)) else {
            return Ok(());
        };
        // Keep the softbuffer surface in sync with the framebuffer size.
        let _ = self.surface.resize(w, h);

        // 1. Upload new/changed textures (font atlas etc.).
        self.renderer.apply_texture_set(textures_delta);
        // 2. Rasterize all triangles on the CPU.
        self.renderer.paint(primitives, pixels_per_point, clear);
        // 3. Free textures egui no longer needs.
        self.renderer.apply_texture_free(textures_delta);
        textures_delta.clear();

        // 4. Present the RGBA framebuffer as 0x00RRGGBB pixels through softbuffer.
        let mut buffer = self
            .surface
            .buffer_mut()
            .map_err(|e| format!("softbuffer buffer: {e}"))?;
        let fb = self.renderer.framebuffer();
        let n = buffer.len().min(fb.len() / 4);
        for i in 0..n {
            let p = &fb[i * 4..i * 4 + 4];
            buffer[i] = ((p[0] as u32) << 16) | ((p[1] as u32) << 8) | (p[2] as u32);
        }
        buffer
            .present()
            .map_err(|e| format!("softbuffer present: {e}"))?;
        Ok(())
    }

    /// Keeps the softbuffer context alive.
    pub fn context(&self) -> &softbuffer::Context<Arc<Window>> {
        &self.context
    }
}
