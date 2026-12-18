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
    /// Every texel is premultiplied white (`r == g == b == a`), as in the font
    /// atlas. Sampling can then read only the alpha channel and replicate it.
    premultiplied_white: bool,
}

impl Texture {
    fn from_color_image(image: &egui::ColorImage) -> Self {
        let [w, h] = image.size;
        let mut pixels = Vec::with_capacity(w * h * 4);
        let mut premultiplied_white = true;
        for px in &image.pixels {
            let [r, g, b, a] = px.to_array();
            if r != a || g != a || b != a {
                premultiplied_white = false;
            }
            pixels.extend_from_slice(&[r, g, b, a]);
        }
        Self {
            width: w,
            height: h,
            pixels,
            premultiplied_white,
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
    #[inline(always)]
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

    /// Bilinear sample of the alpha channel for premultiplied-white textures.
    #[inline(always)]
    fn sample_bilinear_alpha(&self, u: f32, v: f32) -> f32 {
        if self.width == 0 || self.height == 0 {
            return 1.0;
        }
        let fw = self.width as f32;
        let fh = self.height as f32;
        let x = u * fw - 0.5;
        let y = v * fh - 0.5;
        let x0 = x.floor();
        let y0 = y.floor();
        let tx = x - x0;
        let ty = y - y0;
        let x0i = (x0 as i32).clamp(0, self.width as i32 - 1) as usize;
        let y0i = (y0 as i32).clamp(0, self.height as i32 - 1) as usize;
        let x1i = (x0 as i32 + 1).clamp(0, self.width as i32 - 1) as usize;
        let y1i = (y0 as i32 + 1).clamp(0, self.height as i32 - 1) as usize;
        let row0 = y0i * self.width;
        let row1 = y1i * self.width;
        let a00 = self.pixels[(row0 + x0i) * 4 + 3] as f32;
        let a10 = self.pixels[(row0 + x1i) * 4 + 3] as f32;
        let a01 = self.pixels[(row1 + x0i) * 4 + 3] as f32;
        let a11 = self.pixels[(row1 + x1i) * 4 + 3] as f32;
        let top = a00 * (1.0 - tx) + a10 * tx;
        let bot = a01 * (1.0 - tx) + a11 * tx;
        (top * (1.0 - ty) + bot * ty) / 255.0
    }
}

/// Software renderer: owns textures and a CPU framebuffer.
pub struct SoftwareRenderer {
    textures: HashMap<TextureId, Texture>,
    /// RGBA8 framebuffer (premultiplied).
    fb: Vec<u8>,
    /// Reusable per-frame triangle list (pixel space + precomputed increments).
    prepared: Vec<PreparedTri>,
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
            prepared: Vec::new(),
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

    /// Bytes held by cached textures (diagnostics).
    pub fn texture_bytes(&self) -> usize {
        self.textures.values().map(|t| t.pixels.len()).sum()
    }

    /// Bytes reserved for the prepared triangle list (diagnostics).
    pub fn prepared_bytes(&self) -> usize {
        self.prepared.capacity() * std::mem::size_of::<PreparedTri>()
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
                                    if arr[0] != arr[3] || arr[1] != arr[3] || arr[2] != arr[3] {
                                        tex.premultiplied_white = false;
                                    }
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

    /// Rasterize all primitives into the framebuffer.
    ///
    /// Triangles are prepared once (pixel-space coordinates, flat-colour detection and
    /// incremental interpolation steps), then the framebuffer is split into horizontal
    /// bands that are rasterized in parallel while preserving primitive order inside each
    /// band (so blending stays deterministic and identical to single-threaded output).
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
        let SoftwareRenderer {
            textures,
            fb,
            prepared,
            ..
        } = self;
        let clear_px = clear.to_array();
        for px in fb.as_chunks_mut::<4>().0 {
            *px = clear_px;
        }
        prepared.clear();
        let ppp = pixels_per_point.max(0.01);
        let inv255 = 1.0 / 255.0;
        let mut tex_refs: Vec<&Texture> = Vec::new();
        let mut tri_count = 0usize;

        for prim in primitives {
            let Primitive::Mesh(mesh) = &prim.primitive else {
                continue;
            };
            let clip = prim.clip_rect;
            let clip_x0 = ((clip.min.x * ppp).floor() as i32).clamp(0, w as i32);
            let clip_y0 = ((clip.min.y * ppp).floor() as i32).clamp(0, h as i32);
            let clip_x1 = ((clip.max.x * ppp).ceil() as i32).clamp(0, w as i32);
            let clip_y1 = ((clip.max.y * ppp).ceil() as i32).clamp(0, h as i32);
            if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
                continue;
            }
            let tex = textures.get(&mesh.texture_id);
            let tex_index = tex.map(|t| {
                tex_refs.push(t);
                (tex_refs.len() - 1) as u32
            });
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
                    std::mem::swap(&mut p1, &mut p2);
                    std::mem::swap(&mut c1, &mut c2);
                    std::mem::swap(&mut uv1, &mut uv2);
                    area = -area;
                }
                tri_count += 1;

                let min_x = (p0[0].min(p1[0]).min(p2[0]).floor() as i32).max(clip_x0);
                let max_x = (p0[0].max(p1[0]).max(p2[0]).ceil() as i32).min(clip_x1);
                let min_y = (p0[1].min(p1[1]).min(p2[1]).floor() as i32).max(clip_y0);
                let max_y = (p0[1].max(p1[1]).max(p2[1]).ceil() as i32).min(clip_y1);
                if min_x >= max_x || min_y >= max_y {
                    continue;
                }

                // Flat triangles (uniform colour + uniform UV, i.e. every solid rect and
                // most panel backgrounds) skip barycentric interpolation and per-pixel
                // texture sampling entirely.
                let uniform_color = c0 == c1 && c1 == c2;
                let flat = if c0 == c1 && c1 == c2 && uv0 == uv1 && uv1 == uv2 {
                    let mut src = [
                        c0[0] as f32 * inv255,
                        c0[1] as f32 * inv255,
                        c0[2] as f32 * inv255,
                        c0[3] as f32 * inv255,
                    ];
                    if let Some(tex) = tex {
                        if tex.premultiplied_white {
                            let a = tex.sample_bilinear_alpha(uv0[0], uv0[1]);
                            src = [src[0] * a, src[1] * a, src[2] * a, src[3] * a];
                        } else {
                            let t = tex.sample_bilinear(uv0[0], uv0[1]);
                            src = [src[0] * t[0], src[1] * t[1], src[2] * t[2], src[3] * t[3]];
                        }
                    }
                    let a = to_u8(src[3]);
                    if a == 0 {
                        continue;
                    }
                    Some(FlatFill {
                        c: [to_u8(src[0]), to_u8(src[1]), to_u8(src[2]), a],
                    })
                } else {
                    None
                };

                let inv_area = 1.0 / area;
                let dx0 = -(p2[1] - p1[1]);
                let dx1 = -(p0[1] - p2[1]);
                let dx2 = -(p1[1] - p0[1]);
                let base = [
                    c0[0] as f32 * inv255,
                    c0[1] as f32 * inv255,
                    c0[2] as f32 * inv255,
                    c0[3] as f32 * inv255,
                ];
                let d1 = [
                    (c1[0] as f32 - c0[0] as f32) * inv255,
                    (c1[1] as f32 - c0[1] as f32) * inv255,
                    (c1[2] as f32 - c0[2] as f32) * inv255,
                    (c1[3] as f32 - c0[3] as f32) * inv255,
                ];
                let d2 = [
                    (c2[0] as f32 - c0[0] as f32) * inv255,
                    (c2[1] as f32 - c0[1] as f32) * inv255,
                    (c2[2] as f32 - c0[2] as f32) * inv255,
                    (c2[3] as f32 - c0[3] as f32) * inv255,
                ];
                let duv1 = [uv1[0] - uv0[0], uv1[1] - uv0[1]];
                let duv2 = [uv2[0] - uv0[0], uv2[1] - uv0[1]];
                let db1dx = dx1 * inv_area;
                let db2dx = dx2 * inv_area;
                let dcol_x = [
                    db1dx * d1[0] + db2dx * d2[0],
                    db1dx * d1[1] + db2dx * d2[1],
                    db1dx * d1[2] + db2dx * d2[2],
                    db1dx * d1[3] + db2dx * d2[3],
                ];
                let duv_x = [
                    db1dx * duv1[0] + db2dx * duv2[0],
                    db1dx * duv1[1] + db2dx * duv2[1],
                ];
                prepared.push(PreparedTri {
                    p: [p0, p1, p2],
                    base,
                    d1,
                    d2,
                    uv0,
                    duv1,
                    duv2,
                    dcol_x,
                    duv_x,
                    min_x,
                    max_x,
                    min_y,
                    max_y,
                    inv_area,
                    edge_dx: [dx0, dx1, dx2],
                    tl: [
                        is_top_left(p1, p2),
                        is_top_left(p2, p0),
                        is_top_left(p0, p1),
                    ],
                    flat,
                    uniform_color,
                    tex: if flat.is_none() { tex_index } else { None },
                });
            }
        }
        self.last_triangles = tri_count;

        let threads = if h >= 96 && w >= 96 {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .min(16)
                .min(h / 32)
                .max(1)
        } else {
            1
        };
        let written = if threads <= 1 {
            rasterize_band(fb, w, 0, h as i32, prepared, &tex_refs)
        } else {
            let band_h = h.div_ceil(threads);
            let mut total = 0usize;
            let fb_slice: &mut [u8] = fb.as_mut_slice();
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(threads);
                let mut y0 = 0usize;
                for chunk in fb_slice.chunks_mut(band_h * w * 4) {
                    let rows = chunk.len() / (w * 4);
                    let y_start = y0 as i32;
                    let y_end = (y0 + rows) as i32;
                    y0 += rows;
                    let tris: &[PreparedTri] = prepared;
                    let texs: &[&Texture] = &tex_refs;
                    handles.push(
                        scope.spawn(move || rasterize_band(chunk, w, y_start, y_end, tris, texs)),
                    );
                }
                for handle in handles {
                    total += handle.join().unwrap_or(0);
                }
            });
            total
        };
        self.last_pixels_written = written;
    }
}

/// Uniform fill colour (premultiplied 8-bit) for flat triangles.
#[derive(Clone, Copy)]
struct FlatFill {
    c: [u8; 4],
}

/// A triangle flattened into pixel space with precomputed interpolation steps.
#[derive(Clone, Copy)]
struct PreparedTri {
    p: [[f32; 2]; 3],
    base: [f32; 4],
    d1: [f32; 4],
    d2: [f32; 4],
    uv0: [f32; 2],
    duv1: [f32; 2],
    duv2: [f32; 2],
    dcol_x: [f32; 4],
    duv_x: [f32; 2],
    min_x: i32,
    max_x: i32,
    min_y: i32,
    max_y: i32,
    inv_area: f32,
    edge_dx: [f32; 3],
    tl: [bool; 3],
    flat: Option<FlatFill>,
    uniform_color: bool,
    tex: Option<u32>,
}

#[inline(always)]
fn to_u8(x: f32) -> u8 {
    (x * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

/// Exact `x / 255` for `x < 65280`.
#[inline(always)]
fn div255(x: u32) -> u32 {
    (x + 1 + (x >> 8)) >> 8
}

#[inline(always)]
fn blend_u8(fb: &mut [u8], i: usize, s: [u32; 4]) {
    let sa = s[3];
    if sa == 255 {
        fb[i] = s[0] as u8;
        fb[i + 1] = s[1] as u8;
        fb[i + 2] = s[2] as u8;
        fb[i + 3] = 255;
        return;
    }
    let inv = 255 - sa;
    fb[i] = (s[0] + div255(fb[i] as u32 * inv)).min(255) as u8;
    fb[i + 1] = (s[1] + div255(fb[i + 1] as u32 * inv)).min(255) as u8;
    fb[i + 2] = (s[2] + div255(fb[i + 2] as u32 * inv)).min(255) as u8;
    fb[i + 3] = (s[3] + div255(fb[i + 3] as u32 * inv)).min(255) as u8;
}

#[inline(always)]
fn blend_f32(fb: &mut [u8], i: usize, src: [f32; 4]) {
    let a = (src[3] * 255.0 + 0.5).clamp(0.0, 255.0) as u32;
    if a == 0 {
        return;
    }
    let s = [
        (src[0] * 255.0 + 0.5).clamp(0.0, 255.0) as u32,
        (src[1] * 255.0 + 0.5).clamp(0.0, 255.0) as u32,
        (src[2] * 255.0 + 0.5).clamp(0.0, 255.0) as u32,
        a,
    ];
    blend_u8(fb, i, s);
}

/// Rasterize the triangles intersecting rows `[y0, y1)` into `fb` (which starts at row y0).
fn rasterize_band(
    fb: &mut [u8],
    fb_w: usize,
    y0: i32,
    y1: i32,
    tris: &[PreparedTri],
    textures: &[&Texture],
) -> usize {
    let mut written = 0usize;
    let row_stride = fb_w * 4;
    for tri in tris {
        let rmin_y = tri.min_y.max(y0);
        let rmax_y = tri.max_y.min(y1);
        if rmin_y >= rmax_y {
            continue;
        }
        let [p0, p1, p2] = tri.p;
        let [dx0, dx1, dx2] = tri.edge_dx;
        let [tl0, tl1, tl2] = tri.tl;
        if let Some(flat) = tri.flat {
            let [fr, fg, fbl, fa] = flat.c;
            let width = tri.max_x - tri.min_x;
            let edge_dx = [dx0, dx1, dx2];
            let tl = [tl0, tl1, tl2];
            let packed = [fr, fg, fbl, 255u8];
            let s = [fr as u32, fg as u32, fbl as u32, fa as u32];
            for py in rmin_y..rmax_y {
                let fy = py as f32 + 0.5;
                let fx_start = tri.min_x as f32 + 0.5;
                let e = [
                    edge_px(p1, p2, fx_start, fy),
                    edge_px(p2, p0, fx_start, fy),
                    edge_px(p0, p1, fx_start, fy),
                ];
                let Some((lo, hi)) = flat_span(e, edge_dx, tl, width) else {
                    continue;
                };
                let x0 = tri.min_x + lo;
                let row = (py - y0) as usize * row_stride + x0 as usize * 4;
                let end = row + (hi - lo) as usize * 4;
                written += (hi - lo) as usize;
                if fa == 255 {
                    for px in fb[row..end].as_chunks_mut::<4>().0 {
                        *px = packed;
                    }
                } else {
                    for i in (row..end).step_by(4) {
                        blend_u8(fb, i, s);
                    }
                }
            }
        } else {
            let tex = tri.tex.map(|i| textures[i as usize]);
            if tri.uniform_color {
                if let Some(tex) = tex.filter(|t| t.premultiplied_white) {
                    for py in rmin_y..rmax_y {
                        let fy = py as f32 + 0.5;
                        let fx_start = tri.min_x as f32 + 0.5;
                        let mut e0 = edge_px(p1, p2, fx_start, fy);
                        let mut e1 = edge_px(p2, p0, fx_start, fy);
                        let mut e2 = edge_px(p0, p1, fx_start, fy);
                        let b1 = e1 * tri.inv_area;
                        let b2 = e2 * tri.inv_area;
                        let mut u = tri.uv0[0] + b1 * tri.duv1[0] + b2 * tri.duv2[0];
                        let mut v = tri.uv0[1] + b1 * tri.duv1[1] + b2 * tri.duv2[1];
                        let row = (py - y0) as usize * row_stride;
                        let base = tri.base;
                        for px in tri.min_x..tri.max_x {
                            if (e0 > 0.0 || (e0 == 0.0 && tl0))
                                && (e1 > 0.0 || (e1 == 0.0 && tl1))
                                && (e2 > 0.0 || (e2 == 0.0 && tl2))
                            {
                                let a = tex.sample_bilinear_alpha(u, v);
                                if a > 0.0 && base[3] > 0.0 {
                                    let src = [base[0] * a, base[1] * a, base[2] * a, base[3] * a];
                                    let i = row + px as usize * 4;
                                    blend_f32(fb, i, src);
                                }
                                written += 1;
                            }
                            e0 += dx0;
                            e1 += dx1;
                            e2 += dx2;
                            u += tri.duv_x[0];
                            v += tri.duv_x[1];
                        }
                    }
                    continue;
                }
            }
            for py in rmin_y..rmax_y {
                let fy = py as f32 + 0.5;
                let fx_start = tri.min_x as f32 + 0.5;
                let mut e0 = edge_px(p1, p2, fx_start, fy);
                let mut e1 = edge_px(p2, p0, fx_start, fy);
                let mut e2 = edge_px(p0, p1, fx_start, fy);
                let b1 = e1 * tri.inv_area;
                let b2 = e2 * tri.inv_area;
                let mut col = [
                    tri.base[0] + b1 * tri.d1[0] + b2 * tri.d2[0],
                    tri.base[1] + b1 * tri.d1[1] + b2 * tri.d2[1],
                    tri.base[2] + b1 * tri.d1[2] + b2 * tri.d2[2],
                    tri.base[3] + b1 * tri.d1[3] + b2 * tri.d2[3],
                ];
                let mut u = tri.uv0[0] + b1 * tri.duv1[0] + b2 * tri.duv2[0];
                let mut v = tri.uv0[1] + b1 * tri.duv1[1] + b2 * tri.duv2[1];
                let row = (py - y0) as usize * row_stride;
                for px in tri.min_x..tri.max_x {
                    if (e0 > 0.0 || (e0 == 0.0 && tl0))
                        && (e1 > 0.0 || (e1 == 0.0 && tl1))
                        && (e2 > 0.0 || (e2 == 0.0 && tl2))
                    {
                        let mut src = col;
                        if let Some(tex) = tex {
                            let t = tex.sample_bilinear(u, v);
                            src = [src[0] * t[0], src[1] * t[1], src[2] * t[2], src[3] * t[3]];
                        }
                        let i = row + px as usize * 4;
                        blend_f32(fb, i, src);
                        written += 1;
                    }
                    e0 += dx0;
                    e1 += dx1;
                    e2 += dx2;
                    col[0] += tri.dcol_x[0];
                    col[1] += tri.dcol_x[1];
                    col[2] += tri.dcol_x[2];
                    col[3] += tri.dcol_x[3];
                    u += tri.duv_x[0];
                    v += tri.duv_x[1];
                }
            }
        }
    }
    written
}

#[inline]
fn edge(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

#[inline]
fn edge_px(a: [f32; 2], b: [f32; 2], px: f32, py: f32) -> f32 {
    (b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0])
}

#[inline(always)]
fn edge_ok(e: f32, tl: bool) -> bool {
    e > 0.0 || (e == 0.0 && tl)
}

/// First and last covered pixel columns (relative to the triangle's bbox) for one
/// scanline. Edge values are linear in x, so each half-plane gives a simple interval
/// that can be found with a binary search instead of testing every pixel.
#[inline]
fn flat_span(e: [f32; 3], dx: [f32; 3], tl: [bool; 3], width: i32) -> Option<(i32, i32)> {
    if width <= 0 {
        return None;
    }
    let mut lo = 0i32;
    let mut hi = width;
    for i in 0..3 {
        let step = dx[i];
        if step > 0.0 {
            if !edge_ok(e[i] + step * lo as f32, tl[i]) {
                if !edge_ok(e[i] + step * (hi - 1) as f32, tl[i]) {
                    return None;
                }
                let (mut a, mut b) = (lo, hi);
                while a < b {
                    let m = a + ((b - a) >> 1);
                    if edge_ok(e[i] + step * m as f32, tl[i]) {
                        b = m;
                    } else {
                        a = m + 1;
                    }
                }
                lo = a;
            }
        } else if step < 0.0 {
            if !edge_ok(e[i] + step * lo as f32, tl[i]) {
                return None;
            }
            if !edge_ok(e[i] + step * (hi - 1) as f32, tl[i]) {
                let (mut a, mut b) = (lo, hi);
                while a < b {
                    let m = a + ((b - a) >> 1);
                    if edge_ok(e[i] + step * m as f32, tl[i]) {
                        a = m + 1;
                    } else {
                        b = m;
                    }
                }
                hi = a;
            }
        } else if !edge_ok(e[i], tl[i]) {
            return None;
        }
        if lo >= hi {
            return None;
        }
    }
    Some((lo, hi))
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
    use egui::{ClippedPrimitive, Rect, pos2};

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
        use egui::ColorImage;
        use egui::epaint::ImageDelta;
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
