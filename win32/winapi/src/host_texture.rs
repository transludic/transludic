//! Texture images that stay on the host: a program-specific layer that produces an image's
//! pixels itself (e.g. decoding a file in place of the guest's own decoder) can keep them out
//! of guest memory when the guest only passes the pointer on to a GL upload. It gives the
//! guest a small block as a token and registers the image here under the block's address; the
//! upload (opengl32_core tex_sub_image) recognises the token and pulls the rows from the
//! image's source a strip at a time, so the whole image is never resident anywhere.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// An image's rows in order, top first.
pub trait Rows {
    /// Write the next rows into `dst`, one every `stride` bytes (as many as fit), each
    /// width * bytes per pixel long. False: the source failed.
    fn next_rows(&mut self, dst: &mut [u8], stride: usize) -> bool;
}

/// A registered image: its layout, and how to start reading its rows (again).
pub struct HostTexture {
    pub width: u32,
    pub height: u32,
    /// Tightly packed bytes per pixel, in the layout the guest would have uploaded.
    pub bpp: usize,
    /// For logs.
    pub name: String,
    pub open: Box<dyn Fn() -> Option<Box<dyn Rows>> + Send + Sync>,
}

static TEXTURES: Mutex<Option<HashMap<u32, Arc<HostTexture>>>> = Mutex::new(None);
static COUNT: AtomicUsize = AtomicUsize::new(0);
/// Pixels of registered images the host holds right now, and the most it held at once.
static RESIDENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// Register `tex` under the guest address `token` (replacing a stale one there).
pub fn register(token: u32, tex: HostTexture) {
    let old = TEXTURES
        .lock()
        .unwrap()
        .get_or_insert_default()
        .insert(token, Arc::new(tex));
    if old.is_none() {
        COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

/// Forget the image registered under `token`, if there is one (the guest frees the block).
pub fn unregister(token: u32) -> Option<Arc<HostTexture>> {
    if COUNT.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let gone = TEXTURES.lock().unwrap().as_mut()?.remove(&token)?;
    COUNT.fetch_sub(1, Ordering::Relaxed);
    Some(gone)
}

/// The image registered under `token`, if it is one. One load when none is registered.
pub fn get(token: u32) -> Option<Arc<HostTexture>> {
    if COUNT.load(Ordering::Relaxed) == 0 {
        return None;
    }
    TEXTURES.lock().unwrap().as_ref()?.get(&token).cloned()
}

/// The number of registered images.
pub fn count() -> usize {
    COUNT.load(Ordering::Relaxed)
}

/// Counts `bytes` of image pixels as held by the host until it is dropped.
pub struct Resident(usize);

pub fn resident(bytes: usize) -> Resident {
    let now = RESIDENT.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(now, Ordering::Relaxed);
    Resident(bytes)
}

impl Drop for Resident {
    fn drop(&mut self) {
        RESIDENT.fetch_sub(self.0, Ordering::Relaxed);
    }
}

/// The most image pixels the host held at once, in bytes.
pub fn resident_peak() -> usize {
    PEAK.load(Ordering::Relaxed)
}

/// All the pixels of the image registered under `token`, tightly packed, for an upload that
/// can't take it in strips (produced for this call only).
pub fn pixels(token: u32) -> Option<(Vec<u8>, Resident)> {
    let tex = get(token)?;
    let mut rows = (tex.open)()?;
    let stride = tex.width as usize * tex.bpp;
    let size = stride * tex.height as usize;
    let guard = resident(size);
    let mut buf = vec![0u8; size];
    if !rows.next_rows(&mut buf, stride) {
        log::warn!("host texture {:?}: its source failed", tex.name);
        return None;
    }
    log::info!("host texture {:?}: read whole, {} MB", tex.name, size >> 20);
    Some((buf, guard))
}
