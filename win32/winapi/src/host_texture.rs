//! Texture images that stay on the host: a program-specific layer that produces an image's
//! pixels itself (e.g. decoding a file in place of the guest's own decoder) can keep them out
//! of guest memory when the guest only passes the pointer on to a GL upload. It gives the
//! guest a small block as a token and registers the image here under the block's address; the
//! upload (opengl32_core tex_sub_image) recognises the token and pulls the rows from the
//! image's source a strip at a time, so the whole image is never resident anywhere.
//!
//! The layer can also keep an image smaller than the guest was told it is (`stored`): the guest
//! allocates and uploads a width x height texture, the source gives stored-size rows, and
//! opengl32_core stores the texture at that size (see its `Tex::store`). The guest's texture
//! coordinates are normalized, so it draws the same from a quarter of the pixels.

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
    /// The size of the image `open` gives when it's smaller than the guest was told
    /// (None: width x height). Rows are then this wide, and there are this many.
    pub stored: Option<(u32, u32)>,
    pub open: Box<dyn Fn() -> Option<Box<dyn Rows>> + Send + Sync>,
}

static TEXTURES: Mutex<Option<HashMap<u32, Arc<HostTexture>>>> = Mutex::new(None);
static COUNT: AtomicUsize = AtomicUsize::new(0);
/// How many of them are stored smaller than the guest was told.
static REDUCED: AtomicUsize = AtomicUsize::new(0);
/// Pixels of registered images the host holds right now, and the most it held at once.
static RESIDENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// Register `tex` under the guest address `token` (replacing a stale one there).
pub fn register(token: u32, tex: HostTexture) {
    if tex.stored.is_some() {
        REDUCED.fetch_add(1, Ordering::Relaxed);
    }
    let old = TEXTURES
        .lock()
        .unwrap()
        .get_or_insert_default()
        .insert(token, Arc::new(tex));
    match old {
        None => {
            COUNT.fetch_add(1, Ordering::Relaxed);
        }
        Some(old) if old.stored.is_some() => {
            REDUCED.fetch_sub(1, Ordering::Relaxed);
        }
        Some(_) => {}
    }
}

/// Forget the image registered under `token`, if there is one (the guest frees the block).
pub fn unregister(token: u32) -> Option<Arc<HostTexture>> {
    if COUNT.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let gone = TEXTURES.lock().unwrap().as_mut()?.remove(&token)?;
    COUNT.fetch_sub(1, Ordering::Relaxed);
    if gone.stored.is_some() {
        REDUCED.fetch_sub(1, Ordering::Relaxed);
    }
    Some(gone)
}

/// Whether an image the guest takes for `width` x `height` is registered that is stored
/// smaller: a texture of that size may be about to receive it. One load when there is none.
pub fn reduced_like(width: u32, height: u32) -> bool {
    if REDUCED.load(Ordering::Relaxed) == 0 {
        return false;
    }
    TEXTURES.lock().unwrap().as_ref().is_some_and(|m| {
        m.values()
            .any(|t| t.stored.is_some() && (t.width, t.height) == (width, height))
    })
}

/// `src` (sw x sh pixels of `bpp` bytes, tightly packed) resampled to dw x dh: each pixel is
/// the average of the source pixels its footprint covers (the nearest one when enlarging).
/// For byte-per-channel, non-integer formats.
pub fn resample(
    src: &[u8],
    (sw, sh): (usize, usize),
    (dw, dh): (usize, usize),
    bpp: usize,
) -> Vec<u8> {
    if (sw, sh) == (dw, dh) || sw == 0 || sh == 0 {
        return src.to_vec();
    }
    // The source columns [x0, x1) under each destination column.
    let span = |d: usize, dn: usize, sn: usize| {
        let a = d * sn / dn;
        let b = ((d + 1) * sn).div_ceil(dn).clamp(a + 1, sn);
        (a.min(sn - 1), b)
    };
    let cols: Vec<(usize, usize)> = (0..dw).map(|x| span(x, dw, sw)).collect();
    let mut out = vec![0u8; dw * dh * bpp];
    let mut acc = vec![0u32; dw * bpp];
    for y in 0..dh {
        let (y0, y1) = span(y, dh, sh);
        acc.fill(0);
        for row in src[y0 * sw * bpp..y1 * sw * bpp].chunks_exact(sw * bpp) {
            for (x, &(x0, x1)) in cols.iter().enumerate() {
                for px in row[x0 * bpp..x1 * bpp].chunks_exact(bpp) {
                    for (a, &v) in acc[x * bpp..].iter_mut().zip(px) {
                        *a += v as u32;
                    }
                }
            }
        }
        let dst = &mut out[y * dw * bpp..][..dw * bpp];
        for (x, &(x0, x1)) in cols.iter().enumerate() {
            let n = ((x1 - x0) * (y1 - y0)) as u32;
            for c in 0..bpp {
                dst[x * bpp + c] = ((acc[x * bpp + c] + n / 2) / n) as u8;
            }
        }
    }
    out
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
/// can't take it in strips (produced for this call only). Always width x height, as the guest
/// was told: an image stored smaller is enlarged.
pub fn pixels(token: u32) -> Option<(Vec<u8>, Resident)> {
    let tex = get(token)?;
    let mut rows = (tex.open)()?;
    let (w, h) = tex.stored.unwrap_or((tex.width, tex.height));
    let stride = w as usize * tex.bpp;
    let size = tex.width as usize * tex.height as usize * tex.bpp;
    let guard = resident(size.max(stride * h as usize));
    let mut buf = vec![0u8; stride * h as usize];
    if !rows.next_rows(&mut buf, stride) {
        log::warn!("host texture {:?}: its source failed", tex.name);
        return None;
    }
    if tex.stored.is_some() {
        buf = resample(
            &buf,
            (w as usize, h as usize),
            (tex.width as usize, tex.height as usize),
            tex.bpp,
        );
    }
    log::info!("host texture {:?}: read whole, {} MB", tex.name, size >> 20);
    Some((buf, guard))
}
