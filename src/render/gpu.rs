//! GPU rendering backend: `wgpu` (Vulkan / Metal / DirectX 12) through `egui-wgpu`.

use egui::epaint::textures::TexturesDelta;
use egui::epaint::ClippedPrimitive;
use std::num::NonZeroU32;
use std::sync::Arc;
use winit::dpi::PhysicalSize;
use winit::window::Window;

pub struct GpuBackend {
    painter: egui_wgpu::winit::Painter,
    info: String,
}

impl GpuBackend {
    pub fn new(
        ctx: &egui::Context,
        window: &Arc<Window>,
        transparent: bool,
    ) -> Result<Self, String> {
        let config = egui_wgpu::WgpuConfiguration {
            wgpu_setup: egui_wgpu::WgpuSetup::from_display_handle(window.clone()),
            ..Default::default()
        };
        let options = egui_wgpu::RendererOptions {
            msaa_samples: 0,
            depth_stencil_format: None,
            dithering: true,
            predictable_texture_filtering: false,
        };
        // When the window is transparent (rounded corners on Linux Wayland/X11 and
        // macOS), ask egui-wgpu for a pre-multiplied alpha swapchain so the corner
        // pixels outside the rounded shape are composited by the desktop instead of
        // being forced opaque.
        let mut painter = pollster::block_on(egui_wgpu::winit::Painter::new(
            ctx.clone(),
            config,
            transparent,
            options,
        ));
        pollster::block_on(painter.set_window(egui::ViewportId::ROOT, Some(window.clone())))
            .map_err(|e| format!("wgpu initialisation failed: {e}"))?;
        let info = match painter.render_state() {
            Some(state) => {
                let adapter = state.adapter.get_info();
                format!("wgpu · {:?} · {}", adapter.backend, adapter.name)
            }
            None => "wgpu".to_string(),
        };
        Ok(Self { painter, info })
    }

    pub fn info(&self) -> String {
        self.info.clone()
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
            self.painter.on_window_resized(egui::ViewportId::ROOT, w, h);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        window: &Arc<Window>,
        primitives: &[ClippedPrimitive],
        textures_delta: &mut TexturesDelta,
        pixels_per_point: f32,
        clear_color: [f32; 4],
    ) -> Result<(), String> {
        self.painter.paint_and_update_textures(
            egui::ViewportId::ROOT,
            pixels_per_point,
            clear_color,
            primitives,
            textures_delta,
            Vec::new(),
            window,
        );
        // The painter consumes the deltas; clear any leftovers so Drop stays quiet.
        textures_delta.clear();
        Ok(())
    }
}
