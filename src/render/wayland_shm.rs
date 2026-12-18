//! A small ARGB Wayland SHM presenter for the CPU renderer.
//!
//! softbuffer's Wayland backend only exposes XRGB8888 buffers, so it cannot carry the
//! transparent rounded-corner pixels that the GPU backend gets from its swapchain.
//! This presenter uses the same `wl_surface` as winit but creates two ARGB8888 SHM
//! buffers and copies the software framebuffer's alpha channel through to the compositor.

use std::fs::File;
use std::os::fd::AsFd;
use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use memmap2::MmapMut;
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_registry, wl_shm, wl_shm_pool, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::Window;

struct State;

fn create_memfile() -> File {
    use rustix::fs::{MemfdFlags, SealFlags};
    let fd = rustix::fs::memfd_create(
        c"notepadrs-shm",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )
    .expect("failed to create memfd for Wayland SHM buffer");
    rustix::fs::fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::SEAL)
        .expect("failed to seal Wayland SHM memfd");
    File::from(fd)
}

fn get_pool_size(width: i32, height: i32) -> i32 {
    ((width as u64 * height as u64 * 4) as u32).next_power_of_two() as i32
}

#[inline]
fn pack_argb(px: &[u8]) -> u32 {
    (u32::from(px[3]) << 24) | (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2])
}

struct ShmBuffer {
    _tempfile: File,
    map: MmapMut,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    width: i32,
    height: i32,
    released: Arc<AtomicBool>,
}

impl ShmBuffer {
    fn new(shm: &wl_shm::WlShm, width: i32, height: i32, qh: &QueueHandle<State>) -> Self {
        let pool_size = get_pool_size(width, height);
        let tempfile = create_memfile();
        let _ = tempfile.set_len(pool_size as u64);
        // SAFETY: the file descriptor is valid and the mapping is only accessed through
        // this owned MmapMut; Wayland reads it while the pool is alive.
        let map = unsafe { MmapMut::map_mut(&tempfile).expect("failed to map Wayland SHM") };
        let pool = shm.create_pool(tempfile.as_fd(), pool_size, qh, ());
        let released = Arc::new(AtomicBool::new(true));
        let buffer = pool.create_buffer(
            0,
            width,
            height,
            width * 4,
            wl_shm::Format::Argb8888,
            qh,
            released.clone(),
        );
        Self {
            _tempfile: tempfile,
            map,
            pool,
            buffer,
            width,
            height,
            released,
        }
    }

    fn resize(&mut self, width: i32, height: i32, qh: &QueueHandle<State>) {
        if self.width == width && self.height == height {
            return;
        }
        self.buffer.destroy();
        let size = get_pool_size(width, height);
        if size > self.map.len() as i32 {
            let _ = self._tempfile.set_len(size as u64);
            self.pool.resize(size);
            // SAFETY: same memfd, remapped after growing the pool.
            self.map = unsafe { MmapMut::map_mut(&self._tempfile).expect("failed to remap SHM") };
        }
        self.buffer = self.pool.create_buffer(
            0,
            width,
            height,
            width * 4,
            wl_shm::Format::Argb8888,
            qh,
            self.released.clone(),
        );
        self.width = width;
        self.height = height;
    }

    fn released(&self) -> bool {
        self.released.load(Ordering::SeqCst)
    }

    fn write_rgba(&mut self, framebuffer: &[u8]) {
        let len = (self.width as usize)
            .saturating_mul(self.height as usize)
            .min(framebuffer.len() / 4);
        // The mmap is page-aligned and u32 has no padding; Wayland expects native-endian
        // ARGB8888 words, which is what we pack here.
        let words = unsafe { slice::from_raw_parts_mut(self.map.as_mut_ptr().cast::<u32>(), len) };
        for (word, px) in words.iter_mut().zip(framebuffer.as_chunks::<4>().0) {
            *word = pack_argb(px);
        }
    }

    fn attach(&self, surface: &wl_surface::WlSurface) {
        self.released.store(false, Ordering::SeqCst);
        surface.attach(Some(&self.buffer), 0, 0);
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

pub struct WaylandShm {
    conn: Option<Connection>,
    event_queue: EventQueue<State>,
    qh: QueueHandle<State>,
    shm: wl_shm::WlShm,
    surface: Option<wl_surface::WlSurface>,
    buffers: Option<(ShmBuffer, ShmBuffer)>,
    size: (u32, u32),
    // Dropped last so the foreign display connection never outlives its owner.
    _window: Arc<Window>,
}

impl WaylandShm {
    pub fn new(window: &Arc<Window>) -> Result<Self, String> {
        let display_handle = window
            .display_handle()
            .map_err(|e| format!("Wayland display handle: {e}"))?;
        let RawDisplayHandle::Wayland(display) = display_handle.as_raw() else {
            return Err("not a Wayland display".into());
        };
        // SAFETY: winit owns the display for the lifetime of the window; we keep an Arc
        // to the window below and drop the connection first.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, event_queue) =
            registry_queue_init(&conn).map_err(|e| format!("Wayland registry roundtrip: {e}"))?;
        let qh = event_queue.handle();
        let shm: wl_shm::WlShm = globals
            .bind(&qh, 1..=1, ())
            .map_err(|e| format!("Wayland wl_shm bind: {e}"))?;
        let window_handle = window
            .window_handle()
            .map_err(|e| format!("Wayland window handle: {e}"))?;
        let RawWindowHandle::Wayland(handle) = window_handle.as_raw() else {
            return Err("not a Wayland window".into());
        };
        // SAFETY: the surface pointer belongs to the window we keep alive.
        let surface_id = unsafe {
            ObjectId::from_ptr(
                wl_surface::WlSurface::interface(),
                handle.surface.as_ptr().cast(),
            )
        }
        .map_err(|e| format!("Wayland surface object id: {e}"))?;
        let surface = wl_surface::WlSurface::from_id(&conn, surface_id)
            .map_err(|e| format!("Wayland surface proxy: {e}"))?;
        Ok(Self {
            conn: Some(conn),
            event_queue,
            qh,
            shm,
            surface: Some(surface),
            buffers: None,
            size: (0, 0),
            _window: window.clone(),
        })
    }

    pub fn present(&mut self, framebuffer: &[u8], width: u32, height: u32) -> Result<(), String> {
        self.event_queue
            .dispatch_pending(&mut State)
            .map_err(|e| format!("Wayland dispatch: {e}"))?;
        let size = (width, height);
        if self.size != size || self.buffers.is_none() {
            let w = i32::try_from(width).map_err(|_| "window too wide")?;
            let h = i32::try_from(height).map_err(|_| "window too tall")?;
            if let Some((front, back)) = self.buffers.as_mut() {
                front.resize(w, h, &self.qh);
                back.resize(w, h, &self.qh);
            } else {
                let (front, back) = (
                    ShmBuffer::new(&self.shm, w, h, &self.qh),
                    ShmBuffer::new(&self.shm, w, h, &self.qh),
                );
                self.buffers = Some((front, back));
            }
            self.size = size;
        }
        let Some(surface) = self.surface.as_ref() else {
            return Ok(());
        };
        let (front, back) = self.buffers.as_mut().unwrap();
        while !back.released() {
            self.event_queue
                .blocking_dispatch(&mut State)
                .map_err(|e| format!("Wayland dispatch: {e}"))?;
        }
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        back.write_rgba(framebuffer);
        std::mem::swap(front, back);
        front.attach(surface);
        if surface.version() < 4 {
            surface.damage(0, 0, i32::MAX, i32::MAX);
        } else {
            surface.damage_buffer(0, 0, w, h);
        }
        surface.commit();
        self.event_queue
            .flush()
            .map_err(|e| format!("Wayland flush: {e}"))?;
        Ok(())
    }
}

impl Drop for WaylandShm {
    fn drop(&mut self) {
        self.buffers = None;
        self.surface = None;
        self.conn = None;
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut State,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(
        _: &mut State,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(
        _: &mut State,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for State {
    fn event(
        _: &mut State,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        released: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let wl_buffer::Event::Release = event {
            released.store(true, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::pack_argb;

    #[test]
    fn packs_rgba_into_argb_with_alpha() {
        assert_eq!(pack_argb(&[0x12, 0x34, 0x56, 0x78]), 0x7812_3456);
        assert_eq!(pack_argb(&[0, 0, 0, 0]), 0);
        assert_eq!(pack_argb(&[10, 20, 30, 255]), 0xff0a_141e);
    }
}
