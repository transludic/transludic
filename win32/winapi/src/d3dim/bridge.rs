//! The bridge between DirectDraw's surfaces (`crate::ddraw`, pixels in guest memory) and
//! Direct3D's GPU copies of them (d3d6 "mirror" surfaces: d3d9 objects drawn by GL).
//!
//! Agreed with the ddraw lane (ddcov, 2026-12-08): every function takes a ddraw surface by any
//! of its interface pointers or by `Surface::addr`; ddraw/ calls them at these points and
//! nowhere else:
//!
//! | ddraw/ call site                                | bridge function          |
//! |-------------------------------------------------|--------------------------|
//! | IDirectDraw*::QueryInterface, before refusing   | `ddraw_qi`               |
//! | IDirectDrawSurface*::QueryInterface, before refusing | `surface_qi`        |
//! | Lock, GetDC, Blt/BltFast source                 | `before_cpu_read`        |
//! | Lock, GetDC, Blt/BltFast destination (before)   | `before_cpu_read`        |
//! | Unlock, ReleaseDC, Blt/BltFast destination (after) | `after_cpu_write`     |
//! | Blt DDBLT_COLORFILL / DDBLT_DEPTHFILL           | `gpu_fill` (true: done)  |
//! | Flip, after rotating the pixels                 | `flip_rotated`           |
//! | Flip / Blt to the primary, before presenting    | `present_from_gpu`       |
//! | AddAttachedSurface / DeleteAttachedSurface      | `attached` / `detached`  |
//! | the surface's last Release                      | `released`               |
//!
//! Which copy is current, per surface, follows wined3d's texture locations (Wine:
//! dlls/wined3d/texture.c wined3d_texture_load_location, WINED3D_LOCATION_SYSMEM and
//! WINED3D_LOCATION_TEXTURE_RGB / DRAWABLE): `Mirror::sysmem_newer` is "the guest copy was
//! written since GL last had it" (upload before the GPU uses it), and the d3d6 mirror's
//! `gl_newer` is "GL drew since the guest copy was read" (read back before the CPU reads it).
//! A surface with neither is current in both places. Flip and a Blt of a whole GPU-drawn surface
//! to the primary present from GL without reading it back. Uploads and read-backs are counted
//! per frame and logged at exit (THESEUS_D3DIM_COUNTERS lines).

// provenance-file: wine-informed dlls/wined3d/texture.c wined3d_texture_load_location (the location model); the hook points are ours

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::*;
use crate::d3d9::fmt;
use crate::ddraw::ddraw::{Surface, surface_of};

/// What a mirror is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    RenderTarget,
    Texture,
    Depth,
}

/// A ddraw surface's GPU copy.
#[derive(Debug, Clone, Copy)]
pub struct Mirror {
    /// The d3d6 surface (and d3d9 object) holding it.
    pub key: u32,
    pub kind: Kind,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    /// The guest copy was written since GL last took it.
    pub sysmem_newer: bool,
}

#[derive(Default)]
pub struct Bridge {
    /// By ddraw::Surface::addr.
    pub mirrors: HashMap<u32, Mirror>,
}

static BRIDGE: std::sync::Mutex<Option<Bridge>> = std::sync::Mutex::new(None);

fn bridge() -> LockedState<Bridge> {
    LockedState::from_or_init_ranked(
        &BRIDGE,
        crate::gil::lock_audit::D3DIM_BRIDGE,
        "d3dim::BRIDGE",
        Default::default,
    )
}

// Counters (condition 3 of the coordinator's go-ahead): totals, and the frames they span.
pub static UPLOADS: AtomicU64 = AtomicU64::new(0);
pub static READBACKS: AtomicU64 = AtomicU64::new(0);
pub static UPLOAD_BYTES: AtomicU64 = AtomicU64::new(0);
pub static READBACK_BYTES: AtomicU64 = AtomicU64::new(0);
pub static GPU_PRESENTS: AtomicU64 = AtomicU64::new(0);
pub static FRAMES: AtomicU64 = AtomicU64::new(0);

/// One line with the counters; logged at exit (and by tests).
pub fn counters_line() -> String {
    let frames = FRAMES.load(Relaxed);
    let per = |n: u64| {
        if frames == 0 {
            0.0
        } else {
            n as f64 / frames as f64
        }
    };
    let (u, r) = (UPLOADS.load(Relaxed), READBACKS.load(Relaxed));
    format!(
        "THESEUS_D3DIM_COUNTERS frames={frames} gpu_presents={} uploads={u} ({:.2}/frame, {} bytes) readbacks={r} ({:.2}/frame, {} bytes)",
        GPU_PRESENTS.load(Relaxed),
        per(u),
        UPLOAD_BYTES.load(Relaxed),
        per(r),
        READBACK_BYTES.load(Relaxed),
    )
}

/// Log the counters (at ExitProcess, and at power-of-two frames from 64 on, so a run that is
/// cut short still shows them), when any surface was mirrored.
pub fn log_counters() {
    if USED.load(Relaxed) {
        log::info!("{}", counters_line());
    }
}

static USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// provenance: wine-informed dlls/wined3d/texture.c wined3dformat_from_ddrawformat
/// The d3d9 format of a ddraw surface's pixel format (Wine: wined3dformat_from_ddrawformat).
pub fn format_of(s: &Surface) -> Option<u32> {
    let pf = &s.desc.ddpfPixelFormat;
    const DDPF_ALPHAPIXELS: u32 = 1;
    const DDPF_ZBUFFER: u32 = 0x400;
    if pf.dwFlags & DDPF_ZBUFFER != 0 {
        // dwZBufferBitDepth is where dwRGBBitCount is.
        return Some(match pf.dwRGBBitCount {
            16 => fmt::D16,
            32 if pf.dwRBitMask != 0 => fmt::D24S8,
            _ => fmt::D24X8,
        });
    }
    if pf.dwFlags & DDPF_PALETTEINDEXED8 != 0 {
        return Some(fmt::P8);
    }
    let alpha = pf.dwFlags & DDPF_ALPHAPIXELS != 0 && pf.dwRGBAlphaBitMask != 0;
    Some(match (pf.dwRGBBitCount, pf.dwRBitMask, alpha) {
        (16, 0xf800, _) => fmt::R5G6B5,
        (16, 0x7c00, true) => fmt::A1R5G5B5,
        (16, 0x7c00, false) => fmt::X1R5G5B5,
        (16, 0x0f00, true) => fmt::A4R4G4B4,
        (16, 0x0f00, false) => fmt::X4R4G4B4,
        (32, 0xff_0000, true) => fmt::A8R8G8B8,
        (32, 0xff_0000, false) => fmt::X8R8G8B8,
        (24, 0xff_0000, _) => fmt::R8G8B8,
        (8, 0xe0, _) => fmt::R3G3B2,
        _ => return None,
    })
}

pub fn mirror(addr: u32) -> Option<Mirror> {
    bridge().mirrors.get(&addr).copied()
}

/// The ddraw surface's creation interface (Surface::addr) for any of its interface pointers.
pub fn addr_of(this: u32) -> Option<u32> {
    surface_of(this).map(|(addr, _)| addr)
}

/// The GPU copy of surface `this` for `kind`, made on first use from its pixels.
pub fn ensure_mirror(ctx: &mut Context, this: u32, kind: Kind) -> Option<Mirror> {
    let addr = addr_of(this)?;
    if let Some(m) = mirror(addr) {
        return Some(m);
    }
    let (w, h, format, has_pixels) = {
        let dd = crate::ddraw::lock();
        let sb = dd.surface(addr)?;
        (sb.width, sb.height, format_of(sb)?, sb.pixels.is_some())
    };
    if w == 0 || h == 0 {
        return None;
    }
    let caps = match kind {
        Kind::RenderTarget => crate::d3d6::DDSCAPS_3DDEVICE,
        Kind::Texture => crate::d3d6::DDSCAPS_TEXTURE,
        Kind::Depth => crate::d3d6::DDSCAPS_ZBUFFER,
    };
    let key = crate::d3d6::new_mirror(ctx, caps, w, h, format);
    USED.store(true, Relaxed);
    let m = Mirror {
        key,
        kind,
        format,
        width: w,
        height: h,
        // What the program put in the surface before Direct3D used it goes to GL first.
        sysmem_newer: has_pixels,
    };
    bridge().mirrors.insert(addr, m);
    Some(m)
}

/// Bytes per pixel of a d3d9 format the bridge mirrors.
fn bpp(format: u32) -> u32 {
    let (pitch, _) = crate::d3d9::image_size(format, 1, 1);
    pitch
}

/// Copy rows between a ddraw surface's pixels (its stride) and a mirror's guest copy (tight).
fn copy_rows(ctx: &mut Context, addr: u32, data: u32, to_mirror: bool) -> u64 {
    let Some((px, stride, rows)) = ({
        let dd = crate::ddraw::lock();
        dd.surface(addr)
            .and_then(|s| Some((s.pixels?, s.stride(), s.rows())))
    }) else {
        return 0;
    };
    let Some(m) = mirror(addr) else {
        return 0;
    };
    let row = m.width.saturating_mul(bpp(m.format)) as usize;
    let (pitch, _) = crate::d3d9::image_size(m.format, m.width, m.height);
    let mut moved = 0u64;
    for y in 0..m.height.min(rows) {
        let (src, dst) = if to_mirror {
            (
                px.wrapping_add(y.wrapping_mul(stride)),
                data.wrapping_add(y.wrapping_mul(pitch)),
            )
        } else {
            (
                data.wrapping_add(y.wrapping_mul(pitch)),
                px.wrapping_add(y.wrapping_mul(stride)),
            )
        };
        let Some(b) = crate::guest::bytes(&ctx.memory, src, row) else {
            break;
        };
        let buf = b.to_vec();
        if !crate::guest::write_bytes(&mut ctx.memory, dst, &buf) {
            break;
        }
        moved = moved.saturating_add(row as u64);
    }
    moved
}

// provenance: wine-informed dlls/wined3d/texture.c wined3d_texture_load_location
/// Before the GPU uses surface `this` (draws into it, samples it, presents it): upload its
/// guest copy if that is newer (Wine: wined3d_texture_load_location to TEXTURE_RGB from SYSMEM).
pub fn before_gpu_use(ctx: &mut Context, this: u32, kind: Kind) -> Option<Mirror> {
    let m = ensure_mirror(ctx, this, kind)?;
    if !m.sysmem_newer {
        return Some(m);
    }
    let addr = addr_of(this)?;
    // H80: clear `sysmem_newer` before copying (in addition to holding the unified ddraw API
    // lock) so any concurrent CPU write/unlock that lands afterward is never lost.
    if let Some(x) = bridge().mirrors.get_mut(&addr) {
        x.sysmem_newer = false;
    }
    if m.kind == Kind::Depth {
        // Wine: wined3d_texture_load_location to the GPU: the Z-buffer the program wrote (a
        // Lock, a Blt, DDBLT_DEPTHFILL) is uploaded (ddraw2.c test_depth_blit 1552).
        // Depth only: the GPU's stencil (draws, Clear(D3DCLEAR_STENCIL)) is never read back into
        // the guest copy, so the guest's stencil bits are stale and must not overwrite it.
        let (px, width, height, stride, pf) = {
            let dd = crate::ddraw::lock();
            let sb = dd.surface(addr)?;
            (
                sb.pixels,
                sb.width,
                sb.height,
                sb.stride(),
                sb.desc.ddpfPixelFormat.clone(),
            )
        };
        let (depth, _) = get_depth(ctx, px, width, height, stride, &pf);
        // Every upload of a format with stencil bits: whether the guest's stencil is zero or
        // not, it may differ from the GPU's (Clear(D3DCLEAR_STENCIL), stencil draws), which
        // stays (review ddz2 round 1).
        if pf.dwBBitMask != 0 {
            crate::faked::faked!(
                "d3dim",
                "a Z-buffer's stencil written by the CPU (Lock, Blt) isn't uploaded; the GPU keeps its own (and the guest copy never gets the GPU's)"
            );
        }
        let ok = {
            let mut st = crate::d3d9::lock();
            crate::d3d9::backend::write_depth(ctx, &mut st, m.key, &depth, None)
        };
        if ok {
            UPLOADS.fetch_add(1, Relaxed);
            UPLOAD_BYTES.fetch_add((depth.len() as u64).saturating_mul(4), Relaxed);
        } else {
            crate::faked::faked!(
                "d3dim",
                "a Z-buffer written by the CPU isn't uploaded to the GPU depth buffer (no GL depth texture; Wine uploads it)"
            );
        }
    } else if let Some((data, _)) = crate::d3d9::object_data(ctx, m.key) {
        let n = copy_rows(ctx, addr, data, true);
        crate::d3d6::mark_written(m.key);
        UPLOADS.fetch_add(1, Relaxed);
        UPLOAD_BYTES.fetch_add(n, Relaxed);
    }
    mirror(addr)
}

// provenance: wine-informed dlls/wined3d/texture.c wined3d_texture_load_location
/// Before the CPU reads (or partly writes) surface `this`: read GL back into its guest copy if
/// GL drew into it since (Wine: wined3d_texture_load_location to SYSMEM).
pub fn before_cpu_read(ctx: &mut Context, this: u32) {
    let Some(addr) = addr_of(this) else {
        return;
    };
    let Some(m) = mirror(addr) else {
        return;
    };
    let gl_newer = crate::d3d6::surf(m.key).is_some_and(|x| x.gl_newer);
    if !gl_newer {
        return;
    }
    if m.kind == Kind::Depth {
        // Wine: wined3d_texture_load_location to SYSMEM: the depth GL drew is read back.
        let depth = {
            let mut st = crate::d3d9::lock();
            crate::d3d9::backend::read_depth(ctx, &mut st, m.key)
        };
        let Some(depth) = depth else {
            crate::faked::faked!(
                "d3dim",
                "a Z-buffer the GPU wrote reads as its last guest copy (depth read-back unavailable; Wine reads it back)"
            );
            return;
        };
        let Some((px, width, height, stride, pf)) = ({
            let mut dd = crate::ddraw::lock();
            dd.surface_mut(addr).map(|sb| {
                let px = sb.lock(&mut ctx.memory);
                (
                    Some(px),
                    sb.width,
                    sb.height,
                    sb.stride(),
                    sb.desc.ddpfPixelFormat.clone(),
                )
            })
        }) else {
            return;
        };
        let n = put_depth(ctx, px, width, height, stride, &pf, m.width, &depth);
        crate::d3d6::clear_gl_newer(m.key);
        READBACKS.fetch_add(1, Relaxed);
        READBACK_BYTES.fetch_add(n, Relaxed);
        return;
    }
    // d3d6's guest_pixels reads GL into the mirror's guest copy.
    let Some((data, _)) = crate::d3d6::guest_pixels(ctx, m.key) else {
        return;
    };
    // Make sure the ddraw surface has pixels to take them.
    {
        let mut dd = crate::ddraw::lock();
        if let Some(sb) = dd.surface_mut(addr) {
            sb.lock(&mut ctx.memory);
        }
    }
    let n = copy_rows(ctx, addr, data, false);
    READBACKS.fetch_add(1, Relaxed);
    READBACK_BYTES.fetch_add(n, Relaxed);
}

/// dwZBitMask for a Z format given without one: the depth bits wined3d's format for its bit
/// depths has (Wine: dlls/ddraw/utils.c wined3dformat_from_ddrawformat and its masks in
/// ddrawformat_from_wined3dformat): with DDPF_STENCILBUFFER 16 bits are D15S1 (0x7fff) and
/// 32 D24S8 or S4X4D24 (0xffffff), so stencil stays out of the mask; without, 16 bits D16
/// (0xffff), 24 X8D24 (0xffffff), 32 D32 (all). (dwZBufferBitDepth is dwRGBBitCount.)
fn z_mask_from_depth(pf: &crate::ddraw::types::DDPIXELFORMAT) -> u32 {
    const DDPF_STENCILBUFFER: u32 = 0x4000;
    let total = pf.dwRGBBitCount;
    let bits = match (pf.dwFlags & DDPF_STENCILBUFFER != 0, total) {
        (true, 0..=16) => 15,
        (true, _) => 24,
        (false, 0..=16) => 16,
        (false, 17..=24) => 24,
        (false, _) => 32,
    };
    u32::MAX
        .checked_shr(32u32.saturating_sub(bits))
        .unwrap_or(0)
}

/// Write 24-bit depth values (`width` a row, as read_depth reads them) into a Z-buffer's guest
/// pixels at its dwZBitMask: scaled to the mask's width (narrower: the top bits; wider: the
/// 24 bits repeated) and shifted to its place; the bits outside the mask (stencil, padding)
/// keep their guest values. dwZBufferBitDepth's size a pixel (16 bits: 2 bytes, else 4).
/// (Wine: wined3d's depth download into the D3DFMT the mask describes: D16, D15S1, D24X8,
/// D24S8, X8D24, D32.)
fn put_depth(
    ctx: &mut Context,
    pixels: Option<u32>,
    surf_width: u32,
    surf_height: u32,
    stride: u32,
    pf: &crate::ddraw::types::DDPIXELFORMAT,
    width: u32,
    depth: &[u32],
) -> u64 {
    let Some(px) = pixels else {
        return 0;
    };
    let bytes = if pf.dwRGBBitCount <= 16 { 2 } else { 4 };
    let mask = match pf.dwGBitMask {
        0 => z_mask_from_depth(pf),
        m => m,
    };
    let (bits, shift) = (mask.count_ones(), mask.trailing_zeros());
    let scale = |v: u32| -> u32 {
        let v = u64::from(v & 0xff_ffff);
        let z = if bits <= 24 {
            v.wrapping_shr(24u32.saturating_sub(bits))
        } else {
            // Widened: the top bits repeat below (0xffffff -> all ones).
            v.wrapping_shl(bits.saturating_sub(24)) | v.wrapping_shr(48u32.saturating_sub(bits))
        };
        (z.wrapping_shl(shift) as u32) & mask
    };
    let mut moved = 0u64;
    let w = width as usize;
    for y in 0..surf_height as usize {
        let Some(row) = depth.get(y.saturating_mul(w)..y.saturating_add(1).saturating_mul(w))
        else {
            break;
        };
        let base = px.wrapping_add((y as u32).wrapping_mul(stride));
        for (x, &v) in row.iter().enumerate().take(surf_width as usize) {
            let at = base.wrapping_add((x as u32).wrapping_mul(bytes));
            let z = scale(v);
            if bytes == 2 {
                let old = u32::from(ctx.memory.read::<u16>(at));
                ctx.memory.write::<u16>(at, (old & !mask | z) as u16);
            } else {
                let old = ctx.memory.read::<u32>(at);
                ctx.memory.write::<u32>(at, old & !mask | z);
            }
            moved = moved.saturating_add(u64::from(bytes));
        }
    }
    moved
}

/// A Z-buffer's guest pixels as 24-bit depth values (0 for 0.0, 0xffffff for 1.0) and 8-bit
/// stencil values, row by row: put_depth's inverse. The depth is read at dwZBitMask (z_mask_from_depth
/// when 0) and scaled to 24 bits (narrower: its top bits repeated below, so all ones is 1.0;
/// wider: its top 24 bits); the stencil at dwStencilBitMask, its low 8 bits.
fn get_depth(
    ctx: &Context,
    pixels: Option<u32>,
    surf_width: u32,
    surf_height: u32,
    stride: u32,
    pf: &crate::ddraw::types::DDPIXELFORMAT,
) -> (Vec<u32>, Vec<u8>) {
    let n = (surf_width as usize).saturating_mul(surf_height as usize);
    let (mut depth, mut stencil) = (Vec::new(), Vec::new());
    let Some(px) = pixels else {
        // No guest copy: nothing to upload (write_depth refuses the short list).
        return (depth, stencil);
    };
    let bytes = if pf.dwRGBBitCount <= 16 { 2 } else { 4 };
    let mask = match pf.dwGBitMask {
        0 => z_mask_from_depth(pf),
        m => m,
    };
    let (bits, shift) = (mask.count_ones(), mask.trailing_zeros());
    let smask = pf.dwBBitMask;
    let sshift = smask.trailing_zeros();
    let widen = |z: u64| -> u32 {
        let z = if bits >= 24 {
            z.wrapping_shr(bits.saturating_sub(24))
        } else if bits == 0 {
            0
        } else {
            // Repeat the bits below until 24 are filled (0xffff -> 0xffffff).
            let mut out = 0u64;
            let mut have = 0u32;
            while have < 24 {
                out = out.wrapping_shl(bits) | z;
                have = have.saturating_add(bits);
            }
            out.wrapping_shr(have.saturating_sub(24))
        };
        (z & 0xff_ffff) as u32
    };
    depth.reserve_exact(n);
    stencil.reserve_exact(n);
    for y in 0..surf_height {
        let base = px.wrapping_add(y.wrapping_mul(stride));
        for x in 0..surf_width {
            let at = base.wrapping_add(x.wrapping_mul(bytes));
            let v = if bytes == 2 {
                u32::from(ctx.memory.read::<u16>(at))
            } else {
                ctx.memory.read::<u32>(at)
            };
            depth.push(widen(u64::from((v & mask).checked_shr(shift).unwrap_or(0))));
            stencil.push(((v & smask).checked_shr(sshift).unwrap_or(0) & 0xff) as u8);
        }
    }
    (depth, stencil)
}

/// After the CPU wrote surface `this` (Unlock, ReleaseDC, a Blt into it): GL's copy is stale.
pub fn after_cpu_write(this: u32) {
    let Some(addr) = addr_of(this) else {
        return;
    };
    if let Some(m) = bridge().mirrors.get_mut(&addr) {
        m.sysmem_newer = true;
    }
}

/// The GPU drew into (or cleared) surface `addr`: its guest copy is stale (d3d6's mark_gl set
/// the mirror's gl_newer; nothing to keep here but the guest copy's state).
pub fn after_gpu_write(addr: u32) {
    if let Some(m) = bridge().mirrors.get_mut(&addr) {
        m.sysmem_newer = false;
    }
}

// provenance: wine-informed dlls/wined3d/device.c wined3d_device_context_clear_rendertarget_view
/// A Blt color fill (or depth fill, `depth`) of `rect` (None: all of it) of surface `this` with
/// `value` in the surface's format: done on the GPU when the surface has a GPU copy (Wine:
/// wined3d_device_context_clear_rendertarget_view / ddraw_surface_blt's depth fill), true then.
pub fn gpu_fill(
    ctx: &mut Context,
    this: u32,
    rect: Option<[i32; 4]>,
    value: u32,
    depth: bool,
) -> bool {
    let Some(addr) = addr_of(this) else {
        return false;
    };
    let Some(m) = mirror(addr) else {
        return false;
    };
    let whole = rect.is_none_or(|r| r == [0, 0, m.width as i32, m.height as i32]);
    if !whole {
        // A part of it: the rest of the GPU copy has to be current first.
        let _ = before_gpu_use(ctx, this, m.kind);
    }
    let (flags, color, z) = if depth {
        // D3DCLEAR_ZBUFFER; the fill value scaled by the Z-buffer's depth.
        let max = match m.format {
            fmt::D16 => 65535.0,
            _ => 16_777_215.0,
        };
        (2, 0, (value as f32 / max).clamp(0.0, 1.0))
    } else {
        (1, crate::d3d6::to_argb(m.format, value), 1.0)
    };
    let mut st = crate::d3d9::lock();
    let saved = (st.render_targets, st.depth_stencil, st.viewport);
    if depth {
        st.depth_stencil = m.key;
    } else {
        st.render_targets = [m.key, 0, 0, 0];
    }
    st.viewport = [0, 0, m.width, m.height, 0f32.to_bits(), 1f32.to_bits()];
    let rects: Vec<[i32; 4]> = rect.into_iter().collect();
    crate::d3d9::backend::clear(ctx, &mut st, &rects, flags, color, z, 0);
    (st.render_targets, st.depth_stencil, st.viewport) = saved;
    drop(st);
    crate::d3d6::mark_gl(m.key);
    after_gpu_write(addr);
    true
}

// provenance: wine-informed dlls/wined3d/texture.c ddraw_surface7_Flip
/// Flip rotated the pixels of `ring` (front first) the way ddraw/'s Flip does: front <- ring[1]
/// <- ... <- ring[n-1] <- front. The GPU copies rotate with them (Wine: ddraw_surface7_Flip's
/// ddraw_texture_rename_to walk), and a device drawing into one of them keeps drawing into the
/// same surface, now holding another copy.
pub fn flip_rotated(ctx: &mut Context, ring: &[u32]) {
    let addrs: Vec<u32> = ring.iter().filter_map(|&r| addr_of(r)).collect();
    if addrs.len() < 2 {
        return;
    }
    {
        let mut b = bridge();
        if !addrs.iter().any(|a| b.mirrors.contains_key(a)) {
            return;
        }
        let olds: Vec<Option<Mirror>> = addrs.iter().map(|a| b.mirrors.remove(a)).collect();
        for (a, m) in addrs.iter().zip(olds.iter().cycle().skip(1)) {
            if let Some(m) = m {
                b.mirrors.insert(*a, *m);
            }
        }
    }
    super::device::rebind_targets(ctx);
}

/// Present surface `this` (a Flip's front buffer, or the source of a Blt to the primary) from
/// its GPU copy, if it has one that is current: true when shown (the caller skips its own
/// present), false to present the guest copy as before.
pub fn present_from_gpu(ctx: &mut Context, this: u32) -> bool {
    let Some(addr) = addr_of(this) else {
        return false;
    };
    let Some(m) = mirror(addr) else {
        return false;
    };
    if m.kind != Kind::RenderTarget {
        return false;
    }
    // THESEUS_SHOT_DIR (headless runs' screenshots, taken from the guest copy as ddraw presents
    // it): read GL's frame back and let ddraw present it, so the shots show the 3D frames. A
    // debugging mode only: every frame is then a read-back, and the counters show it.
    static SHOTS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *SHOTS.get_or_init(|| std::env::var_os("THESEUS_SHOT_DIR").is_some()) {
        before_cpu_read(ctx, this);
        FRAMES.fetch_add(1, Relaxed);
        return false;
    }
    // A guest copy written since (2D over the 3D frame) goes up first: one upload, and the
    // frame is shown by one presenter.
    let Some(m) = before_gpu_use(ctx, this, Kind::RenderTarget) else {
        return false;
    };
    crate::d3d6::present(ctx, m.key);
    GPU_PRESENTS.fetch_add(1, Relaxed);
    let f = FRAMES.fetch_add(1, Relaxed).wrapping_add(1);
    if f >= 64 && f.is_power_of_two() {
        log_counters();
    }
    true
}

// provenance: wine-informed dlls/wined3d/texture.c ddraw_surface_attach_surface
/// A surface was attached to `this` (AddAttachedSurface): a Z-buffer on a device's render
/// target becomes its depth buffer (Wine: ddraw_surface_attach_surface ->
/// d3d_device_update_depth_stencil).
pub fn attached(ctx: &mut Context, this: u32, _attach: u32) {
    if let Some(addr) = addr_of(this) {
        super::device::target_changed(ctx, addr);
    }
}

/// A surface was detached from `this` (DeleteAttachedSurface).
pub fn detached(ctx: &mut Context, this: u32, _attach: u32) {
    if let Some(addr) = addr_of(this) {
        super::device::target_changed(ctx, addr);
    }
}

/// Surface `addr` is gone (its last Release): its GPU copy and handle go with it.
pub fn released(ctx: &mut Context, addr: u32) {
    let m = bridge().mirrors.remove(&addr);
    if let Some(m) = m {
        crate::d3d6::free_mirror(ctx, m.key);
    }
    super::texture::surface_released(ctx, addr);
    super::device::surface_released(ctx, addr);
}

/// An HRESULT of this module as ddraw/'s DD (the codes the QueryInterface hooks answer).
pub fn to_dd(hr: u32) -> crate::ddraw::types::DD {
    use crate::ddraw::types::DD;
    match hr {
        D3D_OK => DD::OK,
        E_NOINTERFACE => DD::E_NOINTERFACE,
        DDERR_INVALIDPARAMS => DD::ERR_INVALIDPARAMS,
        DDERR_INVALIDCAPS => DD::ERR_INVALIDCAPS,
        DDERR_INVALIDPIXELFORMAT => DD::ERR_INVALIDPIXELFORMAT,
        DDERR_OUTOFMEMORY => DD::ERR_OUTOFMEMORY,
        DDERR_NOPALETTEATTACHED => DD::ERR_NOPALETTEATTACHED,
        D3DERR_SURFACENOTINVIDMEM => DD::D3DERR_SURFACENOTINVIDMEM,
        other => {
            log::warn!("d3dim: HRESULT {other:#x} has no ddraw DD code; answered DDERR_GENERIC");
            DD::ERR_GENERIC
        }
    }
}

// provenance: wine-informed dlls/wined3d/texture.c ddraw_qi
/// IDirectDraw*::QueryInterface for IID_IDirect3D and IID_IDirect3D2 (Wine:
/// ddraw7_QueryInterface's d3d arms). None: not one of them (the caller refuses as before).
pub fn ddraw_qi(ctx: &mut Context, this: u32, riid: u32, out: u32) -> Option<u32> {
    let version = match guid_name_at(ctx, riid)? {
        "IID_IDirect3D" => 1,
        "IID_IDirect3D2" => 2,
        "IID_IDirect3D3" => 3,
        _ => return None,
    };
    Some(super::d3d::query(ctx, version, this, out))
}

// provenance: wine-informed dlls/wined3d/texture.c ddraw_surface7_QueryInterface
/// IDirectDrawSurface*::QueryInterface for IID_IDirect3DTexture(2) and the device GUIDs of
/// version 1 devices (Wine: ddraw_surface7_QueryInterface, surfaces not of IDirectDraw7). None:
/// not one of them.
pub fn surface_qi(ctx: &mut Context, this: u32, riid: u32, out: u32) -> Option<u32> {
    let name = guid_name_at(ctx, riid);
    let g = guid_at(ctx, riid)?;
    let addr = addr_of(this)?;
    let version = {
        let dd = crate::ddraw::lock();
        dd.surface(addr)?.version
    };
    if version == crate::ddraw::ddraw::SurfIface::V7 {
        return None;
    }
    if g == IID_D3DDEVICE_WINED3D
        || matches!(
            name,
            Some("IID_IDirect3DHALDevice" | "IID_IDirect3DRGBDevice")
        )
    {
        return Some(super::device::create_v1(ctx, this, &g, out));
    }
    match name? {
        "IID_IDirect3DTexture2" => Some(super::texture::query(ctx, this, 2, out)),
        "IID_IDirect3DTexture" => Some(super::texture::query(ctx, this, 1, out)),
        _ => None,
    }
}
