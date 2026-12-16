//! A pure-software rasterizer for egui output.
//!
//! This is the heart of the CPU rendering backend: it takes the tessellated triangles
//! produced by egui (vertex colours + a texture atlas) and rasterizes them into an RGBA
//! framebuffer on the CPU. No GPU or graphics API is involved.

use egui::epaint::textures::TexturesDelta;
use egui::epaint::{ClippedPrimitive, ImageData, Primitive};
use egui::{Color32, TextureId};
use std::collections::HashMap;

#[derive(Clone)]
struct Texture {
    width: usize,
    height: usize,
    /// Premultiplied RGBA, row-major.
    pixels: Vec<u8>,
}

impl Texture {
    fn from_color_image(image: &egui::ColorImage) -> Self {
        let [w, h] = image.size;
        let mut pixels = Vec::with_capacity(w * h * 4);
        for px in &image.pixels {
            let [r, g, b, a] = px.to_array();
            pixels.extend_from_slice(&[r, g, b, a]);
        }
        Self {
            width: w,
            height: h,
            pixels,
        }
    }

    #[inline]
    fn texel(&self, x: usize, y: usize) -> [u8; 4] {
        let i = (y * self.width + x) * 4;
        [
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        ]
    }

    /// Bilinear sample with normalized UV coordinates, clamped to edge.
    #[inline]
    fn sample_bilinear(&self, u: f32, v: f32) -> [f32; 4] {
        if self.width == 0 || self.height == 0 {
            return [1.0, 1.0, 1.0, 1.0];
        }
        let fw = self.width as f32;
        let fh = self.height as f32;
        let x = u * fw - 0.5;
        let y = v * fh - 0.5;
        let x0 = x.floor();
        let y0 = y.floor();
        let tx = x - x0;
        let ty = y - y0;
        // Clamp each of the two taps independently (like GPU clamp-to-edge sampling).
        let x0i = (x0 as i32).clamp(0, self.width as i32 - 1) as usize;
        let y0i = (y0 as i32).clamp(0, self.height as i32 - 1) as usize;
        let x1i = (x0 as i32 + 1).clamp(0, self.width as i32 - 1) as usize;
        let y1i = (y0 as i32 + 1).clamp(0, self.height as i32 - 1) as usize;
        let c00 = self.texel(x0i, y0i);
        let c10 = self.texel(x1i, y0i);
        let c01 = self.texel(x0i, y1i);
        let c11 = self.texel(x1i, y1i);
        let mut out = [0.0f32; 4];
        for ch in 0..4 {
            let top = c00[ch] as f32 * (1.0 - tx) + c10[ch] as f32 * tx;
            let bot = c01[ch] as f32 * (1.0 - tx) + c11[ch] as f32 * tx;
            out[ch] = (top * (1.0 - ty) + bot * ty) / 255.0;
        }
        out
    }
}

/// Software renderer: owns textures and a CPU framebuffer.
pub struct SoftwareRenderer {
    textures: HashMap<TextureId, Texture>,
    /// RGBA8 framebuffer (premultiplied).
    fb: Vec<u8>,
    width: u32,
    height: u32,
    /// Last frame statistics.
    pub last_triangles: usize,
    pub last_pixels_written: usize,
}

impl Default for SoftwareRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl SoftwareRenderer {
    pub fn new() -> Self {
        Self {
            textures: HashMap::new(),
            fb: Vec::new(),
            width: 0,
            height: 0,
            last_triangles: 0,
            last_pixels_written: 0,
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.fb.resize(width as usize * height as usize * 4, 0);
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The RGBA8 framebuffer (premultiplied alpha), row-major.
    pub fn framebuffer(&self) -> &[u8] {
        &self.fb
    }

    pub fn texture_count(&self) -> usize {
        self.textures.len()
    }

    /// Apply newly uploaded textures. Call before [`Self::paint`].
    pub fn apply_texture_set(&mut self, deltas: &TexturesDelta) {
        for (id, batch) in &deltas.set {
            for delta in batch {
                let ImageData::Color(image) = &delta.image;
                let w = image.size[0];
                let h = image.size[1];
                match delta.pos {
                    None => {
                        self.textures
                            .insert(*id, Texture::from_color_image(image.as_ref()));
                    }
                    Some([px, py]) => {
                        if let Some(tex) = self.textures.get_mut(id) {
                            for y in 0..h {
                                let dy = py + y;
                                if dy >= tex.height {
                                    break;
                                }
                                for x in 0..w {
                                    let dx = px + x;
                                    if dx >= tex.width {
                                        break;
                                    }
                                    let src = (y * w + x) * 4;
                                    let dst = (dy * tex.width + dx) * 4;
                                    let arr = image.pixels[y * w + x].to_array();
                                    tex.pixels[dst..dst + 4].copy_from_slice(&arr);
                                    let _ = src;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Free textures after painting.
    pub fn apply_texture_free(&mut self, deltas: &TexturesDelta) {
        for id in &deltas.free {
            self.textures.remove(id);
        }
    }

    #[inline]
    fn blend_pixel(fb: &mut [u8], fb_w: usize, x: usize, y: usize, src: [f32; 4]) {
        let i = (y * fb_w + x) * 4;
        let sa = src[3].clamp(0.0, 1.0);
        if sa >= 0.9995 && src[0] >= 0.9995 && src[1] >= 0.9995 && src[2] >= 0.9995 {
            fb[i] = 255;
            fb[i + 1] = 255;
            fb[i + 2] = 255;
            fb[i + 3] = 255;
            return;
        }
        let inv = 1.0 - sa;
        for ch in 0..4 {
            let s = src[ch].clamp(0.0, 1.0);
            let d = fb[i + ch] as f32 / 255.0;
            let out = (s + d * inv).clamp(0.0, 1.0);
            fb[i + ch] = (out * 255.0 + 0.5) as u8;
        }
    }

    /// Rasterize all primitives into the framebuffer.
    pub fn paint(
        &mut self,
        primitives: &[ClippedPrimitive],
        pixels_per_point: f32,
        clear: Color32,
    ) {
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 {
            return;
        }
        let [cr, cg, cb, ca] = clear.to_array();
        for px in self.fb.chunks_exact_mut(4) {
            px[0] = cr;
            px[1] = cg;
            px[2] = cb;
            px[3] = ca;
        }
        self.last_triangles = 0;
        self.last_pixels_written = 0;
        let mut written = 0usize;
        let ppp = pixels_per_point.max(0.01);
        for prim in primitives {
            let Primitive::Mesh(mesh) = &prim.primitive else {
                continue;
            };
            let clip = prim.clip_rect;
            let clip_x0 = ((clip.min.x * ppp).floor() as i32).clamp(0, w as i32) as usize;
            let clip_y0 = ((clip.min.y * ppp).floor() as i32).clamp(0, h as i32) as usize;
            let clip_x1 = ((clip.max.x * ppp).ceil() as i32).clamp(0, w as i32) as usize;
            let clip_y1 = ((clip.max.y * ppp).ceil() as i32).clamp(0, h as i32) as usize;
            if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
                continue;
            }
            let tex = self.textures.get(&mesh.texture_id);
            let verts = &mesh.vertices;
            let indices = &mesh.indices;
            let mut tri = 0;
            while tri + 2 < indices.len() {
                let i0 = indices[tri] as usize;
                let i1 = indices[tri + 1] as usize;
                let i2 = indices[tri + 2] as usize;
                tri += 3;
                if i0 >= verts.len() || i1 >= verts.len() || i2 >= verts.len() {
                    continue;
                }
                let v0 = &verts[i0];
                let v1 = &verts[i1];
                let v2 = &verts[i2];

                // Convert to pixel space.
                let p0 = [v0.pos.x * ppp, v0.pos.y * ppp];
                let mut p1 = [v1.pos.x * ppp, v1.pos.y * ppp];
                let mut p2 = [v2.pos.x * ppp, v2.pos.y * ppp];
                let c0 = v0.color.to_array();
                let mut c1 = v1.color.to_array();
                let mut c2 = v2.color.to_array();
                let uv0 = [v0.uv.x, v0.uv.y];
                let mut uv1 = [v1.uv.x, v1.uv.y];
                let mut uv2 = [v2.uv.x, v2.uv.y];

                let mut area = edge(p0, p1, p2);
                if area.abs() < 1e-9 {
                    continue;
                }
                if area < 0.0 {
                    // Swap v1 and v2 to get positive orientation.
                    std::mem::swap(&mut p1, &mut p2);
                    std::mem::swap(&mut c1, &mut c2);
                    std::mem::swap(&mut uv1, &mut uv2);
                    area = -area;
                }
                self.last_triangles += 1;

                let min_x = (p0[0].min(p1[0]).min(p2[0]).floor() as i32).max(clip_x0 as i32);
                let max_x = (p0[0].max(p1[0]).max(p2[0]).ceil() as i32).min(clip_x1 as i32);
                let min_y = (p0[1].min(p1[1]).min(p2[1]).floor() as i32).max(clip_y0 as i32);
                let max_y = (p0[1].max(p1[1]).max(p2[1]).ceil() as i32).min(clip_y1 as i32);
                if min_x >= max_x || min_y >= max_y {
                    continue;
                }
                let inv_area = 1.0 / area;
                let tl0 = is_top_left(p1, p2);
                let tl1 = is_top_left(p2, p0);
                let tl2 = is_top_left(p0, p1);
                // Edge equation increments for stepping one pixel in x / y.
                // e(a, b, p) = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
                // de/dx = -(b.y - a.y), de/dy = (b.x - a.x)
                let dx0 = -(p2[1] - p1[1]);
                let dy0 = p2[0] - p1[0];
                let dx1 = -(p0[1] - p2[1]);
                let dy1 = p0[0] - p2[0];
                let dx2 = -(p1[1] - p0[1]);
                let dy2 = p1[0] - p0[0];

                let ix0 = (c0[0] as f32, c0[1] as f32, c0[2] as f32, c0[3] as f32);
                let ix1 = (c1[0] as f32, c1[1] as f32, c1[2] as f32, c1[3] as f32);
                let ix2 = (c2[0] as f32, c2[1] as f32, c2[2] as f32, c2[3] as f32);
                let inv255 = 1.0 / 255.0;

                for py in min_y..max_y {
                    let fy = py as f32 + 0.5;
                    let fx_start = min_x as f32 + 0.5;
                    let mut e0 = edge_px(p1, p2, fx_start, fy);
                    let mut e1 = edge_px(p2, p0, fx_start, fy);
                    let mut e2 = edge_px(p0, p1, fx_start, fy);
                    for px in min_x..max_x {
                        let inside = (e0 > 0.0 || (e0 == 0.0 && tl0))
                            && (e1 > 0.0 || (e1 == 0.0 && tl1))
                            && (e2 > 0.0 || (e2 == 0.0 && tl2));
                        if inside {
                            let b0 = e0 * inv_area;
                            let b1 = e1 * inv_area;
                            let b2 = e2 * inv_area;
                            let mut src = [
                                (b0 * ix0.0 + b1 * ix1.0 + b2 * ix2.0) * inv255,
                                (b0 * ix0.1 + b1 * ix1.1 + b2 * ix2.1) * inv255,
                                (b0 * ix0.2 + b1 * ix1.2 + b2 * ix2.2) * inv255,
                                (b0 * ix0.3 + b1 * ix1.3 + b2 * ix2.3) * inv255,
                            ];
                            if let Some(tex) = tex {
                                let u = b0 * uv0[0] + b1 * uv1[0] + b2 * uv2[0];
                                let v = b0 * uv0[1] + b1 * uv1[1] + b2 * uv2[1];
                                let t = tex.sample_bilinear(u, v);
                                // Premultiplied source-over multiply (same as egui's shader).
                                src = [src[0] * t[0], src[1] * t[1], src[2] * t[2], src[3] * t[3]];
                            }
                            Self::blend_pixel(&mut self.fb, w, px as usize, py as usize, src);
                            written += 1;
                        }
                        e0 += dx0;
                        e1 += dx1;
                        e2 += dx2;
                    }
                    let _ = (dy0, dy1, dy2);
                }
            }
        }
        self.last_pixels_written = written;
    }
}

#[inline]
fn edge(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

#[inline]
fn edge_px(a: [f32; 2], b: [f32; 2], px: f32, py: f32) -> f32 {
    (b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0])
}

#[inline]
fn is_top_left(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[1] == b[1] && b[0] > a[0]) || b[1] > a[1]
}

/// Write an RGBA8 buffer to a PNG file.
pub fn save_png(
    path: &std::path::Path,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create dir: {e}"))?;
        }
    }
    let file =
        std::fs::File::create(path).map_err(|e| format!("create {}: {e}", path.display()))?;
    let w = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| format!("png header: {e}"))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| format!("png data: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::{Mesh, Vertex};
    use egui::{pos2, ClippedPrimitive, Rect};

    fn solid_quad_primitive(rect: Rect, color: Color32) -> ClippedPrimitive {
        // The egui "white" UV used by untextured shapes: any texture with a white pixel works.
        let mut mesh = Mesh::default();
        let uv = pos2(0.0, 0.0);
        mesh.vertices.push(Vertex {
            pos: rect.min,
            uv,
            color,
        });
        mesh.vertices.push(Vertex {
            pos: pos2(rect.max.x, rect.min.y),
            uv,
            color,
        });
        mesh.vertices.push(Vertex {
            pos: rect.max,
            uv,
            color,
        });
        mesh.vertices.push(Vertex {
            pos: pos2(rect.min.x, rect.max.y),
            uv,
            color,
        });
        mesh.indices = vec![0, 1, 2, 0, 2, 3];
        ClippedPrimitive {
            clip_rect: Rect::EVERYTHING,
            primitive: Primitive::Mesh(mesh),
        }
    }

    #[test]
    fn solid_quad_blends_each_pixel_exactly_once() {
        let mut r = SoftwareRenderer::new();
        r.resize(16, 16);
        // Semi-transparent quad covering pixels [2..12) x [3..11).
        let rect = Rect::from_min_max(pos2(2.0, 3.0), pos2(12.0, 11.0));
        let color = Color32::from_rgba_premultiplied(25, 51, 0, 102); // alpha 0.4
        let prim = solid_quad_primitive(rect, color);
        let bg = Color32::from_rgb(200, 100, 50);
        r.paint(&[prim], 1.0, bg);

        let fb = r.framebuffer();
        let px = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * 16 + x) * 4;
            [fb[i], fb[i + 1], fb[i + 2], fb[i + 3]]
        };
        // Inside pixels (including the diagonal x==y+1 area) must all be identical.
        let first = px(2, 3);
        for y in 3..11 {
            for x in 2..12 {
                assert_eq!(
                    px(x, y),
                    first,
                    "pixel ({x},{y}) differs (diagonal double blend?)"
                );
            }
        }
        // Check blend math: src + dst * (1 - a)
        let a: f32 = 102.0 / 255.0;
        let expect_r = ((25.0f32 / 255.0 + 200.0f32 / 255.0 * (1.0 - a)) * 255.0).round() as u8;
        let expect_b = ((0.0f32 + 50.0f32 / 255.0 * (1.0 - a)) * 255.0).round() as u8;
        assert!(
            (first[0] as i32 - expect_r as i32).abs() <= 1,
            "{first:?} vs {expect_r}"
        );
        assert!(
            (first[2] as i32 - expect_b as i32).abs() <= 1,
            "{first:?} vs {expect_b}"
        );
        assert_eq!(first[3], 255);
        // Outside pixels keep the background.
        assert_eq!(px(0, 0), [200, 100, 50, 255]);
        assert_eq!(px(12, 5), [200, 100, 50, 255]);
    }

    #[test]
    fn texture_sampling_and_upload_patch() {
        use egui::epaint::ImageDelta;
        use egui::ColorImage;
        let mut r = SoftwareRenderer::new();
        r.resize(8, 8);
        let tex_id = TextureId::Managed(1);
        let img = ColorImage::new(
            [2, 2],
            vec![
                Color32::from_rgb(255, 0, 0),
                Color32::from_rgb(0, 255, 0),
                Color32::from_rgb(0, 0, 255),
                Color32::from_rgb(255, 255, 255),
            ],
        );
        let mut delta = TexturesDelta::default();
        delta.push(
            tex_id,
            ImageDelta::full(
                ImageData::Color(std::sync::Arc::new(img)),
                egui::TextureOptions::LINEAR,
            ),
        );
        r.apply_texture_set(&delta);
        delta.clear();
        assert_eq!(r.texture_count(), 1);

        // Full-screen quad using UV (0..1) should show bilinear blend of all four texels.
        let mut mesh = Mesh::default();
        let white = Color32::WHITE;
        mesh.vertices = vec![
            Vertex {
                pos: pos2(0.0, 0.0),
                uv: pos2(0.0, 0.0),
                color: white,
            },
            Vertex {
                pos: pos2(8.0, 0.0),
                uv: pos2(1.0, 0.0),
                color: white,
            },
            Vertex {
                pos: pos2(8.0, 8.0),
                uv: pos2(1.0, 1.0),
                color: white,
            },
            Vertex {
                pos: pos2(0.0, 8.0),
                uv: pos2(0.0, 1.0),
                color: white,
            },
        ];
        mesh.indices = vec![0, 1, 2, 0, 2, 3];
        mesh.texture_id = tex_id;
        let prim = ClippedPrimitive {
            clip_rect: Rect::EVERYTHING,
            primitive: Primitive::Mesh(mesh),
        };
        r.paint(&[prim], 1.0, Color32::BLACK);
        let fb = r.framebuffer();
        // Center pixel (3.5, 3.5) in uv space = (0.4375, 0.4375) blended, should not be black.
        let i = (4 * 8 + 4) * 4;
        assert!(
            fb[i] > 20 && fb[i + 1] > 20 && fb[i + 2] > 20,
            "center pixel {:?}",
            &fb[i..i + 4]
        );
        // Apply free.
        let mut free = TexturesDelta::default();
        free.free.insert(tex_id);
        r.apply_texture_free(&free);
        free.clear();
        assert_eq!(r.texture_count(), 0);
    }

    #[test]
    fn empty_renderer_is_safe() {
        let mut r = SoftwareRenderer::new();
        r.paint(&[], 1.0, Color32::BLACK);
        assert_eq!(r.width(), 0);
    }
}
