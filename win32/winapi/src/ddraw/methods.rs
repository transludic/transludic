//! The IDirectDraw, IDirectDraw2, IDirectDraw4 and IDirectDraw7 methods, shared by the
//! interface modules (ddraw1.rs, ddraw7.rs), which are thin: as in Wine's dlls/ddraw/ddraw.c,
//! where ddraw1_X .. ddraw4_X convert their arguments and call ddraw7_X. Which interface
//! `this` is decides the structures (DDSURFACEDESC for IDirectDraw and IDirectDraw2,
//! DDSURFACEDESC2 for 4 and 7) and the interface of the surfaces handed out.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use runtime::Context;
use zerocopy::{FromBytes, IntoBytes};

use crate::ddraw::{
    DD,
    ddraw::{DdIface, SurfIface, ddraw_iface_of, surface_addref, surface_iface},
    lock,
    types::*,
};

/// DDSCL_ flags (Wine include/ddraw.h).
pub const DDSCL_FULLSCREEN: u32 = 0x0001;
pub const DDSCL_NORMAL: u32 = 0x0008;
pub const DDSCL_EXCLUSIVE: u32 = 0x0010;

/// The interface version of surfaces a DirectDraw interface hands out, and the "version" Wine
/// records on them (1, 2, 4 or 7: what GetDDInterface answers with).
pub fn surface_version(iface: DdIface) -> (SurfIface, u32) {
    match iface {
        DdIface::V1 => (SurfIface::V1, 1),
        DdIface::V2 => (SurfIface::V1, 2),
        DdIface::V4 => (SurfIface::V4, 4),
        DdIface::V7 => (SurfIface::V7, 7),
    }
}

/// Write a u32 to the guest, logging a bad pointer.
pub fn put_u32(ctx: &mut Context, call: &str, addr: u32, v: u32) -> bool {
    if addr == 0 || !crate::guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes()) {
        crate::guest::bad_pointer(call, addr);
        return false;
    }
    true
}

pub fn get_u32(ctx: &Context, addr: u32) -> Option<u32> {
    let b = crate::guest::bytes(&ctx.memory, addr, 4).filter(|_| addr != 0)?;
    Some(le32(b))
}

/// Write `v` little-endian at `off` in `buf` (nothing past its end).
pub fn put_le(buf: &mut [u8], off: usize, v: &[u8]) {
    if let Some(to) = buf.get_mut(off..off.saturating_add(v.len())) {
        for (d, s) in to.iter_mut().zip(v) {
            *d = *s;
        }
    }
}

/// The little-endian u32 at the start of `b` (0 when it is shorter than 4 bytes).
pub fn le32(b: &[u8]) -> u32 {
    b.get(..4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

/// The caller's surface description as a DDSURFACEDESC2: read as one for IDirectDraw4/7,
/// converted from a DDSURFACEDESC for the older interfaces (Wine: utils.c DDSD_to_DDSD2). None
/// when it can't be read or its dwSize isn't that structure's.
pub fn read_desc(ctx: &Context, addr: u32, desc2: bool) -> Option<DDSURFACEDESC2> {
    if addr == 0 {
        return None;
    }
    if desc2 {
        let d = crate::Ptr::<DDSURFACEDESC2>::new(addr).read(&ctx.memory)?;
        (d.dwSize == std::mem::size_of::<DDSURFACEDESC2>() as u32).then_some(d)
    } else {
        let d = crate::Ptr::<DDSURFACEDESC>::new(addr).read(&ctx.memory)?;
        (d.dwSize == std::mem::size_of::<DDSURFACEDESC>() as u32)
            .then(|| DDSURFACEDESC2::from_desc(&d))
    }
}

/// Write `desc` to the caller as a DDSURFACEDESC2 or (Wine: utils.c DDSD2_to_DDSD) a
/// DDSURFACEDESC.
pub fn write_desc(
    ctx: &mut Context,
    call: &str,
    addr: u32,
    desc: &DDSURFACEDESC2,
    desc2: bool,
) -> bool {
    let ok = if desc2 {
        crate::guest::write_bytes(&mut ctx.memory, addr, desc.as_bytes())
    } else {
        crate::guest::write_bytes(
            &mut ctx.memory,
            addr,
            DDSURFACEDESC::from_desc2(desc).as_bytes(),
        )
    };
    if !ok || addr == 0 {
        crate::guest::bad_pointer(call, addr);
    }
    ok && addr != 0
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_Compact: DD_OK.
pub fn compact(this: u32) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_Initialize: DDERR_ALREADYINITIALIZED for an object
/// DirectDrawCreate(Ex) made (every one here; CoCreateInstance's would start uninitialized).
pub fn initialize(this: u32) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    // Wine: dlls/ddraw/ddraw.c ddraw7_Initialize (the GUID is ignored, as Wine's FIXME says).
    let mut st = lock();
    match st.ddraw.as_mut() {
        Some(dd) if !dd.initialized => {
            dd.initialized = true;
            DD::OK
        }
        _ => DD::ERR_ALREADYINITIALIZED,
    }
}

/// The time the raster position is read from: the host's clock when running; in unit tests a
/// fixed time (TEST_RASTER_NS, 0: the frame's first line, outside the vertical blank), so the
/// wtrace replay, whose Wine answers were recorded outside the blank, doesn't land in it on ~4%
/// of runs (issue 1156).
fn raster_clock_ns() -> u64 {
    #[cfg(any(test, feature = "test-util"))]
    {
        TEST_RASTER_NS.load(std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(not(any(test, feature = "test-util")))]
    {
        crate::idle::clock_ns()
    }
}

/// The raster clock of unit tests (raster_clock_ns).
#[cfg(any(test, feature = "test-util"))]
pub(crate) static TEST_RASTER_NS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// The fake raster position Wine gives (dlls/wined3d/directx.c
/// wined3d_output_get_raster_status): a 60 Hz frame of the mode's height plus 20 blank lines,
/// by the performance counter; (scan line, in vertical blank).
pub(crate) fn raster_status(height: u32) -> (u32, bool) {
    let ns = raster_clock_ns();
    const FRAME_NS: u64 = 16_666_666; // 1e9 / 60
    let line_ns = FRAME_NS
        .checked_div((height as u64).saturating_add(20))
        .unwrap_or(1)
        .max(1);
    let line = (ns.checked_rem(FRAME_NS).unwrap_or(0))
        .checked_div(line_ns)
        .unwrap_or(0) as u32;
    if line < height {
        (line, false)
    } else {
        (0, true)
    }
}

fn mode_height(this: u32) -> u32 {
    lock().get_ddraw(this).map_or(480, |dd| dd.display_mode().1)
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_GetScanLine: the raster's line, DDERR_VERTICALBLANKINPROGRESS
/// (line 0) during the vertical blank.
pub fn get_scan_line(ctx: &mut Context, this: u32, out: u32) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    let (line, vblank) = raster_status(mode_height(this));
    if !put_u32(ctx, "IDirectDraw::GetScanLine", out, line) {
        return DD::ERR_INVALIDPARAMS;
    }
    if vblank {
        DD::ERR_VERTICALBLANKINPROGRESS
    } else {
        DD::OK
    }
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_GetVerticalBlankStatus: NULL is DDERR_INVALIDPARAMS.
pub fn get_vertical_blank_status(ctx: &mut Context, this: u32, out: u32) -> DD {
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    let (_, vblank) = raster_status(mode_height(this));
    if !put_u32(
        ctx,
        "IDirectDraw::GetVerticalBlankStatus",
        out,
        vblank as u32,
    ) {
        return DD::ERR_INVALIDPARAMS;
    }
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_WaitForVerticalBlank (a stub there: it doesn't wait):
/// DDWAITVB_BLOCKBEGINEVENT is DDERR_UNSUPPORTED, else DD_OK.
pub fn wait_for_vertical_blank(ctx: &mut Context, this: u32, flags: u32) -> DD {
    const DDWAITVB_BLOCKBEGINEVENT: u32 = 2;
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    if flags & DDWAITVB_BLOCKBEGINEVENT != 0 {
        return DD::ERR_UNSUPPORTED;
    }
    crate::faked::faked!(
        "ddraw",
        "IDirectDraw::WaitForVerticalBlank returns at once (as Wine's)"
    );
    // The program waits for the blank: its frame is done, so a held primary write shows.
    crate::ddraw::flush_held_presents(&mut ctx.memory, false);
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_GetMonitorFrequency: the display mode's refresh rate
/// (wined3d's default mode is 60 Hz).
pub fn get_monitor_frequency(ctx: &mut Context, this: u32, out: u32) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    if !put_u32(ctx, "IDirectDraw::GetMonitorFrequency", out, 60) {
        return DD::ERR_INVALIDPARAMS;
    }
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_GetFourCCCodes: the FourCC formats the device can make
/// textures of in the display mode. This device makes none (its surfaces are RGB and
/// palettized), so the count is 0 and nothing is written to `codes`.
pub fn get_fourcc_codes(ctx: &mut Context, this: u32, count: u32, _codes: u32) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    crate::faked::faked!(
        "ddraw",
        "IDirectDraw::GetFourCCCodes lists no FourCC formats (Wine lists those wined3d can make textures of)"
    );
    if count != 0 && !put_u32(ctx, "IDirectDraw::GetFourCCCodes", count, 0) {
        return DD::ERR_INVALIDPARAMS;
    }
    DD::OK
}

/// The primary surface (the GDI surface) of the DirectDraw object `this` is an interface of, if
/// any (Wine keeps it per object: ddraw->gdi_surface). Another live object's primary is not
/// this one's: with two objects alive, either answer could come first from the map (issue 1278).
fn primary_surface(this: u32) -> Option<u32> {
    let st = lock();
    let generation = st.get_ddraw(this)?.generation;
    // This object's newest one (Wine: ddraw->primary is the last primary created).
    st.surfaces
        .values()
        .filter(|s| {
            s.ddraw_generation == generation
                && s.desc.ddsCaps.dwCaps.bits() & DDSCAPS::PRIMARYSURFACE.bits() != 0
        })
        .max_by_key(|s| s.serial)
        .map(|s| s.addr)
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_GetGDISurface: the primary surface (ddraw->gdi_surface),
/// with a reference added, through the caller's interface version; without one *surface is
/// cleared and the answer is DDERR_NOTFOUND.
pub fn get_gdi_surface(ctx: &mut Context, this: u32, out: u32) -> DD {
    let Some(iface) = ddraw_iface_of(this) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let found = primary_surface(this).and_then(|s| surface_iface(ctx, s, surface_version(iface).0));
    let addr = found.unwrap_or(0);
    if let Some(a) = found {
        surface_addref(a);
    }
    put_u32(ctx, "IDirectDraw::GetGDISurface", out, addr);
    if found.is_some() {
        DD::OK
    } else {
        DD::ERR_NOTFOUND
    }
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_FlipToGDISurface: the GDI surface's error without one; DD_OK
/// when the GDI surface (the primary) is a flip chain's front buffer, else the result of
/// flipping the primary to itself, which ddraw_surface1_Flip refuses with DDERR_NOTFLIPPABLE
/// (ddraw7.c test_gdi_surface: a primary without back buffers is not flippable).
pub fn flip_to_gdi_surface(this: u32) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    let Some(primary) = primary_surface(this) else {
        return DD::ERR_NOTFOUND;
    };
    let front = lock()
        .surface(primary)
        .is_some_and(|p| p.desc.ddsCaps.dwCaps.contains(DDSCAPS::FRONTBUFFER));
    if front { DD::OK } else { DD::ERR_NOTFLIPPABLE }
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_TestCooperativeLevel: DDERR_NOEXCLUSIVEMODE while the
/// device is lost (DDRAW_DEVICE_STATE_LOST: the exclusive window's WM_ACTIVATEAPP(FALSE) until
/// its WM_ACTIVATEAPP(TRUE) or an exclusive SetCooperativeLevel; DirectDraw::device_lost).
pub fn test_cooperative_level(this: u32) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    if lock().get_ddraw(this).is_some_and(|dd| dd.device_lost) {
        return DD::ERR_NOEXCLUSIVEMODE;
    }
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_RestoreAllSurfaces: EnumSurfaces(DDENUMSURFACES_ALL |
/// DDENUMSURFACES_DOESEXIST) with restore_callback, Restore on every surface (each one's own
/// result, such as a primary's DDERR_WRONGMODE, is dropped), DD_OK.
pub fn restore_all_surfaces(this: u32) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    let mut surfaces: Vec<(u64, u32)> = lock()
        .surfaces
        .values()
        .map(|s| (s.serial, s.addr))
        .collect();
    surfaces.sort_unstable();
    surfaces.dedup();
    for (_, addr) in surfaces {
        let _ = crate::ddraw::surface::restore(addr);
    }
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_StartModeTest: no modes is DDERR_INVALIDPARAMS, else DD_OK
/// (a partial stub there: no test runs).
pub fn start_mode_test(this: u32, modes: u32, count: u32) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    if modes == 0 || count == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    crate::faked::faked!(
        "ddraw",
        "IDirectDraw7::StartModeTest runs no test (as Wine's)"
    );
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_EvaluateMode: a stub, DD_OK.
pub fn evaluate_mode(this: u32) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    crate::faked::faked!(
        "ddraw",
        "IDirectDraw7::EvaluateMode does nothing (as Wine's)"
    );
    DD::OK
}

/// The video memory the device has: 256 MB, what d3d9's GetAvailableTextureMem reports.
const VIDEO_MEMORY: u32 = 256 << 20;

/// Wine: dlls/ddraw/ddraw.c ddraw7_GetAvailableVidMem: both pointers NULL is
/// DDERR_INVALIDPARAMS; total and free are the video memory less the display mode's frame
/// buffer (nothing else counts against it here).
/// The video memory this DirectDraw object's live surfaces in video memory take (their rows
/// times their pitch), the primary aside (the display's share is counted apart). Wine's
/// wined3d takes each resource's size from the adapter's video memory as it is made and gives it
/// back when it is freed (wined3d_resource_init, adapter_adjust_memory), which test_create_surface
/// _pitch checks through GetCaps' dwVidMemFree (ddraw1.c:6995-7010).
fn video_memory_used(this: u32) -> u32 {
    let st = lock();
    let Some(generation) = st.get_ddraw(this).map(|dd| dd.generation) else {
        return 0;
    };
    st.surfaces
        .values()
        .filter(|s| {
            let caps = s.desc.ddsCaps.dwCaps.bits();
            s.refs > 0
                && s.ddraw_generation == generation
                && caps & DDSCAPS::VIDEOMEMORY.bits() != 0
                && caps & DDSCAPS::PRIMARYSURFACE.bits() == 0
        })
        .fold(0u32, |sum, s| {
            sum.saturating_add(s.desc.lPitch_dwLinearSize.saturating_mul(s.height))
        })
}

pub fn get_available_vid_mem(ctx: &mut Context, this: u32, total: u32, free: u32) -> DD {
    if total == 0 && free == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some((w, h, bpp)) = lock().get_ddraw(this).map(|dd| dd.display_mode()) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let fb = w
        .saturating_mul(bpp)
        .div_ceil(4)
        .saturating_mul(4)
        .saturating_mul(h);
    let left = VIDEO_MEMORY.saturating_sub(fb);
    for (p, v) in [
        (free, left.saturating_sub(video_memory_used(this))),
        (total, left),
    ] {
        if p != 0 && !put_u32(ctx, "IDirectDraw::GetAvailableVidMem", p, v) {
            return DD::ERR_INVALIDPARAMS;
        }
    }
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_GetCaps: both NULL is DDERR_INVALIDPARAMS; each given DDCAPS
/// gets (by its dwSize, DD_STRUCT_COPY_BYSIZE) the device's caps: blits, color fills, color
/// keys and a palette for the 2D this device does, the video memory, DDCAPS_ALIGNSTRIDE with
/// 8-byte strides, and the surface caps it can make.
pub fn get_caps(ctx: &mut Context, this: u32, driver: u32, hel: u32) -> DD {
    if driver == 0 && hel == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    const DDCAPS_BLT: u32 = 0x40;
    const DDCAPS_BLTCOLORFILL: u32 = 0x0400_0000;
    const DDCAPS_COLORKEY: u32 = 0x0040_0000;
    const DDCAPS_PALETTE: u32 = 0x8000;
    const DDCAPS_ALIGNSTRIDE: u32 = 0x0000_0080;
    const DDCAPS2_PRIMARYGAMMA: u32 = 0x2_0000;
    const DDCKEYCAPS_SRCBLT: u32 = 0x200;
    const DDCKEYCAPS_DESTBLT: u32 = 0x2;
    // DDCAPS_DX7 is 380 bytes: dwSize, dwCaps, dwCaps2, dwCKeyCaps, dwFXCaps, dwFXAlphaCaps,
    // dwPalCaps, dwSVCaps, dwAlphaBltConstBitDepths .. dwAlphaOverlaySurfaceBitDepths (5),
    // dwZBufferBitDepths, dwVidMemTotal, dwVidMemFree, dwMaxVisibleOverlays,
    // dwCurrVisibleOverlays, dwNumFourCCCodes, dwAlignBoundarySrc, dwAlignSizeSrc,
    // dwAlignBoundaryDest, dwAlignSizeDest, dwAlignStrideAlign (offset 0x60), dwRops[8],
    // ddsOldCaps (0x84) ...; ddsCaps (DDSCAPS2) is at 0x16c in the DX7 layout.
    let mut caps = [0u8; 380];
    let mut put = |off: usize, v: u32| put_le(&mut caps, off, &v.to_le_bytes());
    put(0, 380);
    put(
        4,
        DDCAPS_BLT | DDCAPS_BLTCOLORFILL | DDCAPS_COLORKEY | DDCAPS_PALETTE | DDCAPS_ALIGNSTRIDE,
    );
    // "Supports dynamic gamma ramps for the primary surface" (Microsoft, DDCAPS), as
    // IDirectDrawGammaControl does, in both blocks and whatever driver was asked for (recorded).
    put(8, DDCAPS2_PRIMARYGAMMA);
    put(12, DDCKEYCAPS_SRCBLT | DDCKEYCAPS_DESTBLT);
    put(
        24,
        crate::ddraw::palette::DDPCAPS_8BIT | crate::ddraw::palette::DDPCAPS_PRIMARYSURFACE,
    );
    let ((w, h, bpp), create_mode) = lock()
        .get_ddraw(this)
        .map_or(((640, 480, 4), Default::default()), |dd| {
            (dd.display_mode(), dd.create_mode)
        });
    let left = VIDEO_MEMORY.saturating_sub(w.saturating_mul(bpp).saturating_mul(h));
    put(0x3c, left);
    put(0x40, left.saturating_sub(video_memory_used(this)));
    put(0x60, 8);
    let surface_caps = DDSCAPS::BACKBUFFER
        | DDSCAPS::COMPLEX
        | DDSCAPS::FLIP
        | DDSCAPS::FRONTBUFFER
        | DDSCAPS::OFFSCREENPLAIN
        | DDSCAPS::PALETTE
        | DDSCAPS::PRIMARYSURFACE
        | DDSCAPS::SYSTEMMEMORY
        | DDSCAPS::VIDEOMEMORY
        | DDSCAPS::VISIBLE
        | DDSCAPS::LOCALVIDMEM;
    // The HAL block also has the 3D surface caps d3dim gives (Windows' caps_always in
    // ddraw/tests ddraw1.c test_caps: TEXTURE, 3DDEVICE, ZBUFFER, MIPMAP) and 16/24/32-bit Z
    // buffers (DDBD_16 | DDBD_24 | DDBD_32; Wine: ddraw.c get_z_buffer_caps). The HEL block is
    // Windows' caps_hel with DDBD_16. Wine copies one block to both (todo_wine there): Windows
    // is the reference. A hardware-only object has no HEL surface caps, an emulation-only one
    // no HAL ones.
    const DDBD_16: u32 = 0x400;
    const DDBD_24: u32 = 0x200;
    const DDBD_32: u32 = 0x100;
    let hal_caps =
        surface_caps | DDSCAPS::TEXTURE | DDSCAPS::_3DDEVICE | DDSCAPS::ZBUFFER | DDSCAPS::MIPMAP;
    let hel_caps = DDSCAPS::FLIP
        | DDSCAPS::OFFSCREENPLAIN
        | DDSCAPS::PALETTE
        | DDSCAPS::PRIMARYSURFACE
        | DDSCAPS::TEXTURE
        | DDSCAPS::ZBUFFER
        | DDSCAPS::MIPMAP;
    let (hal_caps, hal_z) = match create_mode {
        crate::ddraw::ddraw::CreateMode::EmulationOnly => (0, 0),
        _ => (hal_caps.bits(), DDBD_16 | DDBD_24 | DDBD_32),
    };
    let (hel_caps, hel_z) = match create_mode {
        crate::ddraw::ddraw::CreateMode::HardwareOnly => (0, 0),
        _ => (hel_caps.bits(), DDBD_16),
    };
    let mut hal_block = caps;
    let mut hel_block = caps;
    for (block, sc, z) in [
        (&mut hal_block, hal_caps, hal_z),
        (&mut hel_block, hel_caps, hel_z),
    ] {
        // ddsOldCaps (0x84) and ddsCaps (0x16c) agree (Wine: ddraw7_GetCaps).
        put_le(block, 0x84, &sc.to_le_bytes());
        put_le(block, 0x16c, &sc.to_le_bytes());
        put_le(block, 0x38, &z.to_le_bytes());
    }
    for (p, caps) in [(driver, &hal_block), (hel, &hel_block)] {
        if p == 0 {
            continue;
        }
        let Some(size) = get_u32(ctx, p) else {
            crate::guest::bad_pointer("IDirectDraw::GetCaps", p);
            return DD::ERR_INVALIDPARAMS;
        };
        // Wine: ddraw_private.h DD_STRUCT_COPY_BYSIZE: copies min(sizes) and keeps the
        // caller's dwSize.
        let n = (size as usize).min(caps.len());
        if let Some(rest) = caps.get(4..n) {
            crate::guest::write_bytes(&mut ctx.memory, p.wrapping_add(4), rest);
        }
    }
    DD::OK
}

/// DDDEVICEIDENTIFIER2: the adapter d3d9 reports (d3d9 adapter_identifier), so a program
/// matching its card tables sees one card. Wine: dlls/ddraw/ddraw.c ddraw7_GetDeviceIdentifier
/// (NULL is DDERR_INVALIDPARAMS); IDirectDraw4's is the DDDEVICEIDENTIFIER, without
/// dwWHQLLevel (ddraw4_GetDeviceIdentifier, DDRAW_Convert_DDDEVICEIDENTIFIER_2_To_1).
pub fn get_device_identifier(ctx: &mut Context, this: u32, id: u32, _flags: u32) -> DD {
    if id == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(iface) = ddraw_iface_of(this) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let mut buf = [0u8; 1068];
    put_le(&mut buf, 0, b"theseus_d3d9.dll");
    put_le(&mut buf, 512, b"Theseus Direct3D 9");
    // liDriverVersion 6.14.10.6000; VendorId, DeviceId (GeForce 7800 GTX), SubSysId, Revision;
    // the device GUID; WHQL level 1.
    let words: [(usize, u32); 11] = [
        (1024, (10 << 16) | 6000),
        (1028, (6 << 16) | 14),
        (1032, 0x10de),
        (1036, 0x0091),
        (1040, 0),
        (1044, 0),
        (1048, 0x5448_4553),
        (1052, 0x5553),
        (1056, 0xd3d9),
        (1060, 0x1),
        (1064, 1),
    ];
    for (off, v) in words {
        put_le(&mut buf, off, &v.to_le_bytes());
    }
    let len = if iface == DdIface::V4 { 1064 } else { 1068 };
    if !crate::guest::write_bytes(&mut ctx.memory, id, buf.get(..len).unwrap_or(&buf)) {
        crate::guest::bad_pointer("IDirectDraw::GetDeviceIdentifier", id);
        return DD::ERR_INVALIDPARAMS;
    }
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_GetSurfaceFromDC: NULL out is E_INVALIDARG (=
/// DDERR_INVALIDPARAMS); the surface whose GetDC gave `hdc`, with a reference, as an
/// IDirectDrawSurface7 (IDirectDraw4's: ddraw4_GetSurfaceFromDC answers its
/// IDirectDrawSurface4); else *out cleared and DDERR_NOTFOUND.
pub fn get_surface_from_dc(ctx: &mut Context, this: u32, hdc: u32, out: u32) -> DD {
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(iface) = ddraw_iface_of(this) else {
        return DD::ERR_INVALIDOBJECT;
    };
    // Wine: dlls/ddraw/ddraw.c ddraw4_GetSurfaceFromDC hands out the surface's
    // IDirectDrawSurface interface ("Tests say this is true"); ddraw7's its IDirectDrawSurface7.
    let version = match iface {
        DdIface::V7 => SurfIface::V7,
        _ => SurfIface::V1,
    };
    let found =
        crate::ddraw::ddraw::surface_with_dc(hdc).and_then(|s| surface_iface(ctx, s, version));
    if let Some(a) = found {
        surface_addref(a);
    }
    put_u32(
        ctx,
        "IDirectDraw::GetSurfaceFromDC",
        out,
        found.unwrap_or(0),
    );
    if found.is_some() {
        DD::OK
    } else {
        DD::ERR_NOTFOUND
    }
}

/// The display modes EnumDisplayModes reports: Wine's order is by format (32, 16, then 8
/// bits per pixel, dlls/ddraw/ddraw.c ddraw7_EnumDisplayModes checkFormatList), each format's
/// modes as the output lists them.
const MODES: &[(u32, u32)] = &[(640, 480), (800, 600), (1024, 768)];
const MODE_BPP: &[u32] = &[32, 16, 8];

/// Wine: dlls/ddraw/ddraw.c ddraw7_EnumDisplayModes (ddraw1_EnumDisplayModes converts each
/// mode to a DDSURFACEDESC): a NULL callback is DDERR_INVALIDPARAMS; `filter` (when given)
/// keeps the modes matching its width, height, refresh rate and bit count; each mode's
/// description has DDSD_HEIGHT | WIDTH | PIXELFORMAT | PITCH | REFRESHRATE, a DWORD-aligned
/// pitch, and its refresh rate only with DDEDM_REFRESHRATES; DDENUMRET_CANCEL (0) stops.
pub fn enum_display_modes(
    ctx: &mut Context,
    this: u32,
    flags: u32,
    filter: u32,
    context: u32,
    callback: u32,
) -> DD {
    const DDEDM_REFRESHRATES: u32 = 1;
    if callback == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(iface) = ddraw_iface_of(this) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let desc2 = surface_version(iface).0.desc2();
    let filter = if filter == 0 {
        None
    } else {
        match read_desc_any(ctx, filter, desc2) {
            Some(d) => Some(d),
            None => {
                crate::guest::bad_pointer("IDirectDraw::EnumDisplayModes", filter);
                return DD::ERR_INVALIDPARAMS;
            }
        }
    };
    for &bpp in MODE_BPP {
        for &(width, height) in MODES {
            let refresh = 60;
            if let Some(f) = &filter {
                if f.dwFlags.contains(DDSD::WIDTH) && f.dwWidth != width
                    || f.dwFlags.contains(DDSD::HEIGHT) && f.dwHeight != height
                    || f.dwFlags.contains(DDSD::REFRESHRATE)
                        && f.dwMipMapCount_dwRefreshRate_dwSrcVBHandle != refresh
                    || f.dwFlags.contains(DDSD::PIXELFORMAT)
                        && f.ddpfPixelFormat.dwRGBBitCount != bpp
                {
                    continue;
                }
            }
            let desc = DDSURFACEDESC2 {
                dwSize: std::mem::size_of::<DDSURFACEDESC2>() as u32,
                dwFlags: DDSD::HEIGHT
                    | DDSD::WIDTH
                    | DDSD::PIXELFORMAT
                    | DDSD::PITCH
                    | DDSD::REFRESHRATE,
                dwWidth: width,
                dwHeight: height,
                lPitch_dwLinearSize: ((bpp >> 3).saturating_mul(width).saturating_add(3)) & !3,
                dwMipMapCount_dwRefreshRate_dwSrcVBHandle: if flags & DDEDM_REFRESHRATES != 0 {
                    refresh
                } else {
                    0
                },
                ddpfPixelFormat: crate::ddraw::pixel_format(bpp),
                ..Default::default()
            };
            let bytes: Vec<u8> = if desc2 {
                desc.as_bytes().to_vec()
            } else {
                DDSURFACEDESC::from_desc2(&desc).as_bytes().to_vec()
            };
            let at = crate::kernel32::lock()
                .process_heap
                .alloc(&mut ctx.memory, bytes.len() as u32);
            crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
            let ret = crate::ddraw::without_api_lock(|| {
                ctx.call_guest(runtime::Cont(Context::enter_func, callback), &[at, context])
            });
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, at);
            if ret == 0 {
                return DD::OK;
            }
        }
    }
    DD::OK
}

/// A filter description, whatever its dwSize (EnumDisplayModes and EnumSurfaces don't check
/// it; Wine converts IDirectDraw's with DDSD_TO_DDSD2).
pub fn read_desc_any(ctx: &Context, addr: u32, desc2: bool) -> Option<DDSURFACEDESC2> {
    if desc2 {
        crate::Ptr::<DDSURFACEDESC2>::new(addr).read(&ctx.memory)
    } else {
        crate::Ptr::<DDSURFACEDESC>::new(addr)
            .read(&ctx.memory)
            .map(|d| DDSURFACEDESC2::from_desc(&d))
    }
}

/// Wine: dlls/ddraw/ddraw.c Main_DirectDraw_DDPIXELFORMAT_Match.
fn match_pixel_format(want: &DDPIXELFORMAT, have: &DDPIXELFORMAT) -> bool {
    const PAL1: u32 = 0x1;
    const PAL2: u32 = 0x1000;
    const PAL4: u32 = 0x8;
    const PAL8: u32 = 0x20;
    const FOURCC: u32 = 0x4;
    const ZBUFFER: u32 = 0x400;
    const STENCIL: u32 = 0x4000;
    const RGB: u32 = 0x40;
    const YUV: u32 = 0x200;
    const ALPHA: u32 = 0x2;
    const LUMINANCE: u32 = 0x20000;
    const BUMPDUDV: u32 = 0x80000;
    const ALPHAPIXELS: u32 = 0x1;
    const ZPIXELS: u32 = 0x2000;
    let must_match = PAL1 | PAL2 | PAL4 | PAL8 | FOURCC | ZBUFFER | STENCIL;
    let (w, h) = (want.dwFlags, have.dwFlags);
    if w & h != w || w & must_match != h & must_match {
        return false;
    }
    if w & FOURCC != 0 && want.dwFourCC != have.dwFourCC {
        return false;
    }
    if w & (RGB | YUV | ZBUFFER | ALPHA | LUMINANCE | BUMPDUDV) != 0
        && want.dwRGBBitCount != have.dwRGBBitCount
    {
        return false;
    }
    if w & (RGB | YUV | STENCIL | LUMINANCE | BUMPDUDV) != 0 && want.dwRBitMask != have.dwRBitMask {
        return false;
    }
    if w & (RGB | YUV | ZBUFFER | BUMPDUDV) != 0 && want.dwGBitMask != have.dwGBitMask {
        return false;
    }
    if w & (RGB | YUV | STENCIL | BUMPDUDV) != 0 && want.dwBBitMask != have.dwBBitMask {
        return false;
    }
    if w & (ALPHAPIXELS | ZPIXELS) != 0 && want.dwRGBAlphaBitMask != have.dwRGBAlphaBitMask {
        return false;
    }
    true
}

/// Wine: dlls/ddraw/ddraw.c ddraw_match_surface_desc: the provided description has every flag
/// requested, and each requested field (compared as bytes) and the pixel format match.
fn match_surface_desc(want: &DDSURFACEDESC2, have: &DDSURFACEDESC2) -> bool {
    let wf = want.dwFlags.bits();
    if wf & have.dwFlags.bits() != wf {
        return false;
    }
    let (wb, hb) = (want.as_bytes(), have.as_bytes());
    // (flag, offset, size) in DDSURFACEDESC2.
    const FIELDS: &[(u32, usize, usize)] = &[
        (0x80, 28, 4),      // ALPHABITDEPTH, dwAlphaBitDepth
        (0x20, 20, 4),      // BACKBUFFERCOUNT, dwBackBufferCount
        (0x1, 104, 16),     // CAPS, ddsCaps
        (0x4000, 48, 8),    // CKDESTBLT
        (0x2000, 40, 8),    // CKDESTOVERLAY
        (0x10000, 64, 8),   // CKSRCBLT
        (0x8000, 56, 8),    // CKSRCOVERLAY
        (0x2, 8, 4),        // HEIGHT
        (0x80000, 16, 4),   // LINEARSIZE
        (0x800, 36, 4),     // LPSURFACE
        (0x20000, 24, 4),   // MIPMAPCOUNT
        (0x8, 16, 4),       // PITCH
        (0x40000, 24, 4),   // REFRESHRATE
        (0x100000, 120, 4), // TEXTURESTAGE
        (0x4, 12, 4),       // WIDTH
    ];
    for &(flag, off, size) in FIELDS {
        if wf & flag != 0
            && wb.get(off..off.saturating_add(size)) != hb.get(off..off.saturating_add(size))
        {
            return false;
        }
    }
    if wf & DDSD::PIXELFORMAT.bits() != 0
        && !match_pixel_format(&want.ddpfPixelFormat, &have.ddpfPixelFormat)
    {
        return false;
    }
    true
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_EnumSurfaces, for DDENUMSURFACES_DOESEXIST: a NULL callback
/// is DDERR_INVALIDPARAMS; every live surface (DDENUMSURFACES_ALL) or every one matching (or,
/// with DDENUMSURFACES_NOMATCH, not matching) the description is passed with a reference
/// added (the callback releases it) and a copy of its description; anything but
/// DDENUMRET_OK (1) stops; only this DirectDraw object's surfaces (Wine: ddraw->surface_list).
/// DDENUMSURFACES_CANBECREATED: enum_can_be_created. Neither: DDERR_INVALIDPARAMS.
pub fn enum_surfaces(
    ctx: &mut Context,
    this: u32,
    flags: u32,
    desc: u32,
    context: u32,
    callback: u32,
) -> DD {
    const DDENUMSURFACES_ALL: u32 = 1;
    const DDENUMSURFACES_NOMATCH: u32 = 4;
    const DDENUMSURFACES_CANBECREATED: u32 = 8;
    const DDENUMSURFACES_DOESEXIST: u32 = 0x10;
    if callback == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(iface) = ddraw_iface_of(this) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let (siface, _) = surface_version(iface);
    let want = if desc != 0 {
        read_desc_any(ctx, desc, siface.desc2())
    } else {
        None
    };
    if flags & DDENUMSURFACES_CANBECREATED != 0 {
        return enum_can_be_created(ctx, this, flags, want, context, callback);
    }
    if flags & DDENUMSURFACES_DOESEXIST == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(generation) = lock().get_ddraw(this).map(|dd| dd.generation) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let nomatch = flags & DDENUMSURFACES_NOMATCH != 0;
    // Each surface once, in creation order.
    let mut all: Vec<(u64, u32)> = lock()
        .surfaces
        .values()
        .filter(|s| s.ddraw_generation == generation)
        .map(|s| (s.serial, s.addr))
        .collect();
    all.sort_unstable();
    for (_, s_addr) in all {
        let desc = {
            let st = lock();
            let Some(s) = st.surface(s_addr) else {
                continue;
            };
            if s.refs == 0 {
                continue;
            }
            let take = flags & DDENUMSURFACES_ALL != 0
                || match &want {
                    Some(w) => nomatch != match_surface_desc(w, &s.desc),
                    None => !nomatch,
                };
            if !take {
                continue;
            }
            s.desc.clone()
        };
        let Some(addr) = surface_iface(ctx, s_addr, siface) else {
            continue;
        };
        surface_addref(addr);
        let bytes: Vec<u8> = if siface.desc2() {
            desc.as_bytes().to_vec()
        } else {
            DDSURFACEDESC::from_desc2(&desc).as_bytes().to_vec()
        };
        let at = crate::kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, bytes.len() as u32);
        crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
        let ret = crate::ddraw::without_api_lock(|| {
            ctx.call_guest(
                runtime::Cont(Context::enter_func, callback),
                &[addr, at, context],
            )
        });
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, at);
        if ret != 1 {
            break;
        }
    }
    DD::OK
}

// provenance: wine-informed dlls/ddraw/ddraw.c ddraw7_EnumSurfaces enum_surface_mode_callback
/// DDENUMSURFACES_CANBECREATED: which surfaces like `want` could be made (Wine: dlls/ddraw/
/// ddraw.c ddraw7_EnumSurfaces and enum_surface_mode_callback). Only with DDENUMSURFACES_MATCH
/// (not ALL or NOMATCH), else DDERR_INVALIDPARAMS. With a width or height, one surface is made
/// from the description and, if that works, the callback gets (NULL, its description).
/// Without, each display mode of the current mode's pixel format is tried in its size, pitch
/// and format (the description's other fields kept), and the callback gets (NULL, that
/// description) for each that can be made, until it returns DDENUMRET_CANCEL. Every trial
/// surface is released at once.
fn enum_can_be_created(
    ctx: &mut Context,
    this: u32,
    flags: u32,
    want: Option<DDSURFACEDESC2>,
    context: u32,
    callback: u32,
) -> DD {
    const ALL: u32 = 1;
    const MATCH: u32 = 2;
    const NOMATCH: u32 = 4;
    if flags & (ALL | MATCH | NOMATCH) != MATCH {
        return DD::ERR_INVALIDPARAMS;
    }
    // Wine reads the description here; without one there is nothing to make.
    let Some(want) = want else {
        return DD::ERR_INVALIDPARAMS;
    };
    let Some(iface) = ddraw_iface_of(this) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let siface = surface_version(iface).0;
    let call = |ctx: &mut Context, d: &DDSURFACEDESC2| -> u32 {
        let bytes: Vec<u8> = if siface.desc2() {
            d.as_bytes().to_vec()
        } else {
            DDSURFACEDESC::from_desc2(d).as_bytes().to_vec()
        };
        let at = crate::kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, bytes.len() as u32);
        crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
        let ret = crate::ddraw::without_api_lock(|| {
            ctx.call_guest(
                runtime::Cont(Context::enter_func, callback),
                &[0, at, context],
            )
        });
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, at);
        ret
    };
    if want.dwFlags.intersects(DDSD::WIDTH | DDSD::HEIGHT) {
        if let Some(made) = trial_surface(ctx, this, &want) {
            call(ctx, &made);
        }
        return DD::OK;
    }
    let Some((_, _, bytes)) = lock().get_ddraw(this).map(|dd| dd.display_mode()) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let bpp = bytes.saturating_mul(8);
    for &(width, height) in MODES {
        let mut d = want.clone();
        d.dwFlags |= DDSD::WIDTH | DDSD::HEIGHT | DDSD::PITCH | DDSD::PIXELFORMAT;
        d.dwWidth = width;
        d.dwHeight = height;
        d.lPitch_dwLinearSize = ((bpp >> 3).saturating_mul(width).saturating_add(3)) & !3;
        d.ddpfPixelFormat = crate::ddraw::pixel_format(bpp);
        if trial_surface(ctx, this, &d).is_some() && call(ctx, &d) == 0 {
            break;
        }
    }
    DD::OK
}

/// Make a surface from `desc` as IDirectDraw7::CreateSurface would (the cooperative level and
/// explicit front/back buffer checks, then the chain), take its completed description and
/// release it. None if it can't be made.
fn trial_surface(ctx: &mut Context, this: u32, desc: &DDSURFACEDESC2) -> Option<DDSURFACEDESC2> {
    let iface = ddraw_iface_of(this)?;
    let (siface, version) = surface_version(iface);
    let coop = lock().get_ddraw(this).map_or(0, |dd| dd.cooperative_level);
    if coop & (DDSCL_NORMAL | DDSCL_EXCLUSIVE) == 0 {
        return None;
    }
    if desc.ddsCaps.dwCaps.bits() & (DDSCAPS::FRONTBUFFER.bits() | DDSCAPS::BACKBUFFER.bits()) != 0
    {
        return None;
    }
    // A primary beside a live one is made and released too, as Wine's (no
    // PRIMARYSURFACEALREADYEXISTS in its ddraw7_CreateSurface, nor in our create_surface):
    // release_surface leaves the live primary's hold on the window (ddraw_primary).
    let mut d = desc.clone();
    d.dwSize = std::mem::size_of::<DDSURFACEDESC2>() as u32;
    let addr = crate::ddraw::ddraw::create_surface_chain(ctx, this, d, 0, siface, version).ok()?;
    let made = lock().surface(addr)?.desc.clone();
    crate::ddraw::ddraw::release_surface(ctx, addr);
    Some(made)
}

/// IDirectDraw*::CreateSurface. Wine: dlls/ddraw/ddraw.c ddraw1_CreateSurface ..
/// ddraw7_CreateSurface: no cooperative level is DDERR_NOCOOPERATIVELEVELSET; a description
/// that is NULL or not the interface's size DDERR_INVALIDPARAMS; *surface is cleared; asking
/// for an explicit front or back buffer is DDERR_INVALIDCAPS (IDirectDraw: a primary back
/// buffer, or a flippable front buffer); then ddraw_surface_create. IDirectDraw4 and 7's
/// surfaces hold a reference on that interface (ifaceToRelease).
pub fn create_surface(ctx: &mut Context, this: u32, desc: u32, out: u32, outer: u32) -> DD {
    let Some(iface) = ddraw_iface_of(this) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let (siface, version) = surface_version(iface);
    let coop = lock().get_ddraw(this).map_or(0, |dd| dd.cooperative_level);
    if coop & (DDSCL_NORMAL | DDSCL_EXCLUSIVE) == 0 {
        return DD::ERR_NOCOOPERATIVELEVELSET;
    }
    let Some(desc2) = read_desc(ctx, desc, siface.desc2()) else {
        return DD::ERR_INVALIDPARAMS;
    };
    if out == 0 || !crate::guest::write_bytes(&mut ctx.memory, out, &0u32.to_le_bytes()) {
        return DD::ERR_INVALIDPARAMS;
    }
    let caps = desc2.ddsCaps.dwCaps.bits();
    let (front, back) = (DDSCAPS::FRONTBUFFER.bits(), DDSCAPS::BACKBUFFER.bits());
    let explicit = if version == 1 {
        let (primary, flip) = (DDSCAPS::PRIMARYSURFACE.bits(), DDSCAPS::FLIP.bits());
        caps & (primary | back) == primary | back || caps & (flip | front) == flip | front
    } else {
        caps & (front | back) != 0
    };
    if explicit {
        return DD::ERR_INVALIDCAPS;
    }
    let addr =
        match crate::ddraw::ddraw::create_surface_chain(ctx, this, desc2, outer, siface, version) {
            Ok(s) => s,
            Err(e) => return e,
        };
    if version >= 4 {
        crate::ddraw::ddraw::ddraw_addref(this);
        if let Some(s) = lock().surface_mut(addr) {
            s.holder = Some(this);
        }
    }
    put_u32(ctx, "IDirectDraw::CreateSurface", out, addr);
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c ddraw7_DuplicateSurface (a partial stub there): a new, independent
/// surface made from the source's description (its pixels aren't shared or copied).
pub fn duplicate_surface(ctx: &mut Context, this: u32, src: u32, out: u32) -> DD {
    let Some(iface) = ddraw_iface_of(this) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let Some(desc) = ({
        let st = lock();
        st.surface_addr(src)
            .and_then(|(s, _)| st.surface(s).map(|s| s.desc.clone()))
    }) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let (siface, version) = surface_version(iface);
    crate::faked::faked!(
        "ddraw",
        "IDirectDraw::DuplicateSurface makes an independent surface (as Wine's partial stub)"
    );
    match crate::ddraw::ddraw::create_surface_chain(ctx, this, desc, 0, siface, version) {
        Ok(addr) => {
            put_u32(ctx, "IDirectDraw::DuplicateSurface", out, addr);
            DD::OK
        }
        Err(e) => e,
    }
}

/// Read a little-endian struct the guest passed, if it is all readable.
pub fn read<T: FromBytes>(ctx: &Context, addr: u32) -> Option<T> {
    if addr == 0 {
        return None;
    }
    crate::Ptr::<T>::new(addr).read(&ctx.memory)
}

/// DDSCL_ flags beyond the three above (Wine include/ddraw.h).
const DDSCL_ALLOWREBOOT: u32 = 0x0002;
const DDSCL_NOWINDOWCHANGES: u32 = 0x0004;
const DDSCL_ALLOWMODEX: u32 = 0x0040;
const DDSCL_SETFOCUSWINDOW: u32 = 0x0080;
const DDSCL_SETDEVICEWINDOW: u32 = 0x0100;
const DDSCL_CREATEDEVICEWINDOW: u32 = 0x0200;
const DDSCL_MULTITHREADED: u32 = 0x0400;
const DDSCL_FPUSETUP: u32 = 0x0800;
const DDSCL_FPUPRESERVE: u32 = 0x1000;

/// IDirectDraw*::SetCooperativeLevel. Wine: dlls/ddraw/ddraw.c ddraw_set_cooperative_level:
/// one of DDSCL_SETFOCUSWINDOW, NORMAL and EXCLUSIVE is needed; CREATEDEVICEWINDOW needs
/// EXCLUSIVE; SETFOCUSWINDOW alone (no CREATEDEVICEWINDOW) takes none of the other flags and
/// only sets the focus window; EXCLUSIVE needs FULLSCREEN and a window (or
/// CREATEDEVICEWINDOW, which needs a focus window: DDERR_NOFOCUSWINDOW); leaving exclusive
/// mode restores the display mode (except through IDirectDraw). Errors are
/// DDERR_INVALIDPARAMS. The program's one window is the display: Wine's device window (a
/// window it makes for CREATEDEVICEWINDOW) isn't made (faked).
pub fn set_cooperative_level(ctx: &mut Context, this: u32, hwnd: u32, flags: u32) -> DD {
    // Wine: DDRAW_SCL_RECURSIVE: a call from inside one (the program's WM_ACTIVATEAPP handler
    // during the window's activation, ddraw*.c test_coop_level_activateapp) is DD_OK doing
    // nothing, and clears the flag as it leaves (Wine's `done:`).
    {
        let mut st = lock();
        if let Some(dd) = st.get_ddraw_mut(this) {
            if dd.scl_recursive {
                dd.scl_recursive = false;
                return DD::OK;
            }
            dd.scl_recursive = true;
        }
    }
    let r = set_cooperative_level_inner(ctx, this, hwnd, flags);
    if let Some(dd) = lock().get_ddraw_mut(this) {
        dd.scl_recursive = false;
    }
    r
}

fn set_cooperative_level_inner(ctx: &mut Context, this: u32, hwnd: u32, flags: u32) -> DD {
    let Some(iface) = ddraw_iface_of(this) else {
        return DD::ERR_INVALIDOBJECT;
    };
    if flags & (DDSCL_SETFOCUSWINDOW | DDSCL_NORMAL | DDSCL_EXCLUSIVE) == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    if flags & DDSCL_CREATEDEVICEWINDOW != 0 && flags & DDSCL_EXCLUSIVE == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let host_hwnd = crate::user32::host_window_hwnd();
    let (window, old_window, was_exclusive, leaving_exclusive, restore) = {
        let mut st = lock();
        let Some(dd) = st.get_ddraw_mut(this) else {
            return DD::ERR_INVALIDOBJECT;
        };
        if flags & DDSCL_SETFOCUSWINDOW != 0 && flags & DDSCL_CREATEDEVICEWINDOW == 0 {
            let incompatible = DDSCL_MULTITHREADED
                | DDSCL_FPUSETUP
                | DDSCL_FPUPRESERVE
                | DDSCL_ALLOWREBOOT
                | DDSCL_ALLOWMODEX
                | DDSCL_SETDEVICEWINDOW
                | DDSCL_NORMAL
                | DDSCL_EXCLUSIVE
                | DDSCL_FULLSCREEN;
            if flags & incompatible != 0 {
                return DD::ERR_INVALIDPARAMS;
            }
            // Wine: dlls/ddraw/ddraw.c ddraw_set_focus_window: DDERR_HWNDALREADYSET once a device
            // window exists or exclusive mode already has a destination window.
            if dd.cooperative_level & DDSCL_CREATEDEVICEWINDOW != 0
                || (dd.cooperative_level & DDSCL_EXCLUSIVE != 0 && dd.dest_window != 0)
            {
                return DD::ERR_HWNDALREADYSET;
            }
            dd.focus_window = hwnd;
            // Wine: dlls/ddraw/ddraw.c ddraw1_SetCooperativeLevel sets DDRAW_SCL_DDRAW1 on any
            // successful call, SETFOCUSWINDOW alone included (ddraw2.c test_coop_level_versions
            // 4741-4744, ddraw4.c 5883, ddraw7.c 5789: no mode restore after it).
            if iface == DdIface::V1 {
                dd.scl_ddraw1 = true;
            }
            return DD::OK;
        }
        let mut window = hwnd;
        if flags & DDSCL_EXCLUSIVE != 0 {
            if flags & DDSCL_FULLSCREEN == 0 || (hwnd == 0 && flags & DDSCL_CREATEDEVICEWINDOW == 0)
            {
                return DD::ERR_INVALIDPARAMS;
            }
            if flags & DDSCL_CREATEDEVICEWINDOW != 0 {
                if dd.focus_window == 0 && flags & DDSCL_SETFOCUSWINDOW == 0 {
                    return DD::ERR_NOFOCUSWINDOW;
                }
                crate::faked::faked!(
                    "ddraw",
                    "SetCooperativeLevel(DDSCL_CREATEDEVICEWINDOW): no device window is made; the program's window is the display"
                );
                if flags & DDSCL_SETFOCUSWINDOW != 0 {
                    if hwnd == 0 {
                        return DD::ERR_NOHWND;
                    }
                    dd.focus_window = hwnd;
                }
                window = dd.focus_window;
            }
        } else {
            dd.focus_window = 0;
        }
        let leaving_exclusive =
            flags & DDSCL_EXCLUSIVE == 0 && dd.cooperative_level & DDSCL_EXCLUSIVE != 0;
        let old_window = dd.dest_window;
        let was_exclusive = dd.cooperative_level & DDSCL_EXCLUSIVE != 0;
        dd.set_cooperative_level(crate::user32::HWND::from_raw(window), flags, host_hwnd);
        dd.dest_window = window;
        // Wine: ddraw_create_swapchain, on every call, takes the current mode (d3d_mode).
        dd.swapchain_mode = Some(crate::user32::display_mode());
        // Wine: ddraw_set_cooperative_level(restore_mode_on_normal): leaving exclusive mode puts
        // the registry's mode back, except through IDirectDraw (ddraw1_SetCooperativeLevel, and
        // once any SetCooperativeLevel came through it: DDRAW_SCL_DDRAW1).
        let restore = leaving_exclusive && iface != DdIface::V1 && !dd.scl_ddraw1;
        if iface == DdIface::V1 {
            dd.scl_ddraw1 = true;
        }
        // Windows loses the surfaces when leaving exclusive mode this way for DDSCL_NORMAL alone
        // (ddraw2.c test_lost_device 9397-9405, ddraw4.c 10779-10786, ddraw7.c 10801-10808:
        // todo_wine, so Windows; Wine keeps them); with DDSCL_FULLSCREEN still set it keeps them
        // (ddraw2.c 9516-9519, test_flip 6064-6066), and through IDirectDraw too (ddraw1.c
        // 8859-8871). Issue 1638.
        if restore && flags & DDSCL_FULLSCREEN == 0 {
            dd.mode_changed = true;
        } else if leaving_exclusive
            && iface != DdIface::V1
            && dd.scl_ddraw1
            && flags & DDSCL_FULLSCREEN == 0
        {
            // The loss follows Wine's mode-restore gating (DDRAW_SCL_DDRAW1); no test shows what
            // Windows does for an object that also went through IDirectDraw. Issue 1674.
            crate::faked::faked!(
                "ddraw",
                "leaving exclusive mode through IDirectDraw2+ for DDSCL_NORMAL after an IDirectDraw SetCooperativeLevel keeps the surfaces (Windows untested)"
            );
        }
        (
            window,
            old_window,
            was_exclusive,
            leaving_exclusive,
            restore,
        )
    };
    if flags & DDSCL_EXCLUSIVE != 0 && window != 0 {
        setup_fullscreen_window(ctx, window, flags & DDSCL_NOWINDOWCHANGES != 0);
    } else if leaving_exclusive && flags & DDSCL_NOWINDOWCHANGES == 0 && old_window != 0 {
        // Wine: going from exclusive to normal removes the topmost bit unless this call has
        // DDSCL_NOWINDOWCHANGES: SetWindowPos(HWND_NOTOPMOST, SWP_NOMOVE | SWP_NOSIZE |
        // SWP_NOACTIVATE).
        use crate::user32::fullscreen::{SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
        crate::ddraw::without_api_lock(|| {
            crate::user32::SetWindowPos(
                ctx,
                crate::user32::HWND::from_raw(old_window),
                0xffff_fffe, // HWND_NOTOPMOST
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        });
    }
    if restore {
        // Wine: dlls/ddraw/ddraw.c ddraw_set_cooperative_level: ddraw_create_swapchain makes this
        // call's window the swapchain window, then ddraw7_RestoreDisplayMode runs while the
        // object is still exclusive (cooperative_level is stored last), so the registry mode's
        // WM_DISPLAYCHANGE reaches ddraw's procedure and device_parent_mode_changed refits the
        // swapchain window: this call's window, not the old exclusive one ("If the window is
        // changed at the same time, messages are sent to the new window", ddraw2.c
        // test_coop_level_mode_set 3877-3897, 3960-3982; ddraw7.c 3981-3999, 4066-4086). No
        // window (or the desktop's: ddraw_set_swapchain_window) is "Nothing to resize".
        let fit = Some(window).filter(|&w| w != 0 && w != crate::user32::DESKTOP_HWND);
        restore_display_mode_fitting(ctx, this, fit);
    }
    // Wine: ddraw_set_cooperative_level: wined3d_device_release_focus_window when leaving
    // exclusive mode or changing its window, wined3d_device_acquire_focus_window when entering
    // it or changing its window: the window's procedure is ddraw's while it is exclusive.
    let exclusive = flags & DDSCL_EXCLUSIVE != 0;
    if was_exclusive && (window != old_window || !exclusive) {
        super::focus_window::release(old_window);
    }
    if exclusive {
        // Wine: an exclusive SetCooperativeLevel on another window than the global
        // exclusive_window (NULL after a deactivation) makes device_state NOT_RESTORED: the
        // surfaces are lost. Windows also loses them when exclusive mode is entered again on the
        // same window after a non-exclusive level (ddraw1.c test_flip 5516, todo_wine there;
        // ddraw7.c test_lost_device 10871, 11017; issue 1580).
        let was_window = EXCLUSIVE_WINDOW.swap(window, Relaxed);
        if let Some(dd) = lock().get_ddraw_mut(this) {
            dd.device_lost = false;
            dd.deactivated = false;
            if was_window != window || !was_exclusive {
                dd.mode_changed = true;
            }
        }
    }
    if exclusive && (window != old_window || !was_exclusive) {
        super::focus_window::acquire(ctx, window, "ddraw");
    }
    DD::OK
}

/// Wine: dlls/ddraw/ddraw.c exclusive_window: the window of the last exclusive
/// SetCooperativeLevel, of any DirectDraw object; 0 after a deactivation.
static EXCLUSIVE_WINDOW: AtomicU32 = AtomicU32::new(0);

/// The exclusive window's WM_ACTIVATEAPP, from ddraw's window procedure (Wine:
/// dlls/wined3d/device.c device_process_message -> dlls/wined3d/swapchain.c
/// wined3d_swapchain_activate, and dlls/ddraw/ddraw.c device_parent_activate; with ddraw's
/// WINED3D_RESTORE_MODE_ON_ACTIVATE and
/// WINED3D_FOCUS_MESSAGES; issue 1239; tests/ddraw1.c test_coop_level_mode_set,
/// exclusive_focus_loss_messages and exclusive_focus_restore_messages).
/// - Activated, only after a deactivation (DirectDraw::device_lost; the host's focus return
///   follows its loss, as on Windows, but a program may send WM_ACTIVATEAPP(TRUE) itself): a
///   minimized window is restored (the web host has no taskbar to do it), the window takes the swapchain mode's
///   size (SetWindowPos(NULL, 0, 0, w, h, SWP_NOACTIVATE | SWP_NOZORDER)), then that mode is set
///   again; a change refits the window and
///   is broadcast as for SetDisplayMode, and the surfaces are lost
///   (device_parent_activate(TRUE) only moves LOST to NOT_RESTORED).
/// - Deactivated: the device is lost (TestCooperativeLevel is DDERR_NOEXCLUSIVEMODE), the
///   registry's mode comes back (wined3d_restore_display_modes: the window
///   refitted, WM_DISPLAYCHANGE; DDRAW_RESTORE_MODE stays, so RestoreDisplayMode or the last
///   Release still restore), the surfaces are lost (device_parent_activate(FALSE)), and a shown
///   window is minimized (ShowWindow(SW_MINIMIZE)); nothing of the object is touched after that,
///   as the program may release it there (Wine's comment: Deus Ex).
/// A window no DirectDraw object holds exclusively is left alone.
pub fn activate_app(ctx: &mut Context, window: u32, activate: bool) {
    use crate::user32::fullscreen::{SWP_NOACTIVATE, SWP_NOZORDER, set_window_pos_notified};
    // Wine: device_parent_activate: LOST on deactivation; activation moves LOST on.
    let Some(owner) = with_exclusive_owner(window, |dd| {
        if activate {
            // device_lost may already be cleared by a Restore in the foreground
            // (surface::update_lost_surfaces); the mode is set again all the same.
            dd.device_lost = false;
            if !std::mem::take(&mut dd.deactivated) {
                return None;
            }
            if let Some((_, _, bpp)) = dd.swapchain_mode {
                dd.bytes_per_pixel = bpp >> 3;
            }
        } else {
            // The device is lost below, after the mode is restored.
            dd.bytes_per_pixel = 4; // the registry mode's 32 bits, as RestoreDisplayMode
        }
        Some(dd.swapchain_mode)
    }) else {
        return;
    };
    let Some(swapchain_mode) = owner else {
        crate::faked::faked!(
            kind: "differs",
            "ddraw",
            "exclusive window's WM_ACTIVATEAPP(TRUE) with no deactivation before it (a program's own) does nothing (Wine reapplies the mode on every one)"
        );
        return;
    };
    crate::faked::faked!(
        "ddraw",
        "exclusive-mode WM_ACTIVATEAPP: no screensaver switch, and a lost device is only a mode change (surfaces lost, Restore works)"
    );
    if activate {
        let hwnd = crate::user32::HWND::from_raw(window);
        if crate::user32::IsIconic(ctx, hwnd) {
            crate::faked::faked!(
                kind: "differs",
                "ddraw",
                "exclusive window's WM_ACTIVATEAPP(TRUE) restores it from minimized (Windows: the user's taskbar click; the web host has no taskbar)"
            );
            crate::ddraw::without_api_lock(|| {
                crate::user32::ShowWindow(ctx, hwnd, 9); // SW_RESTORE
            });
        }
        let (w, h, _) = swapchain_mode.unwrap_or_else(crate::user32::display_mode);
        let (w, h) = (
            i32::try_from(w).unwrap_or(i32::MAX),
            i32::try_from(h).unwrap_or(i32::MAX),
        );
        crate::ddraw::without_api_lock(|| {
            set_window_pos_notified(ctx, window, 0, 0, 0, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
        });
        if let Some(mode) = swapchain_mode
            && crate::user32::set_mode(Some(mode))
        {
            with_exclusive_owner(window, |dd| dd.mode_changed = true);
            // Wine: device_parent_mode_changed on the WM_DISPLAYCHANGE (SetWindowPos(HWND_TOP,
            // the desktop rect, SWP_SHOWWINDOW | SWP_NOACTIVATE)), before the program hears.
            crate::ddraw::without_api_lock(|| {
                set_window_pos_notified(ctx, window, 0, 0, 0, w, h, SWP_NOACTIVATE | 0x40);
            });
            broadcast_own_display_change(ctx);
        }
    } else {
        if crate::user32::set_mode(None) {
            fit_window_to_registry_mode(ctx, window);
            // Wine: the restore's WM_DISPLAYCHANGE reaches device_process_message first
            // (wined3d/device.c:5691-5694), whose device_parent_mode_changed resizes the window
            // and then sets NOT_RESTORED (ddraw.c:5036-5040) before the program's handler runs:
            // the surfaces read as lost there while TestCooperativeLevel is still DD_OK.
            with_exclusive_owner(window, |dd| dd.mode_changed = true);
            broadcast_own_display_change(ctx);
        }
        // Wine: wined3d_swapchain_activate(FALSE) restores the display modes first, then
        // device_parent_activate(FALSE): device_state LOST (TestCooperativeLevel is
        // DDERR_NOEXCLUSIVEMODE from here on, not during the restore's messages; ddraw7.c
        // test_coop_level_mode_set exclusive_focus_loss_messages) and exclusive_window = NULL;
        // then ShowWindow(SW_MINIMIZE).
        with_exclusive_owner(window, |dd| {
            dd.device_lost = true;
            dd.deactivated = true;
            dd.mode_changed = true;
        });
        EXCLUSIVE_WINDOW.store(0, Relaxed);
        let hwnd = crate::user32::HWND::from_raw(window);
        if crate::user32::IsWindowVisible(ctx, hwnd) {
            crate::ddraw::without_api_lock(|| {
                crate::user32::ShowWindow(ctx, hwnd, 6); // SW_MINIMIZE
            });
        }
    }
}

/// `f` on the DirectDraw object (the current one or a replaced one) whose exclusive window
/// `window` is, or None. The lock ends before the return.
fn with_exclusive_owner<R>(
    window: u32,
    f: impl FnOnce(&mut super::ddraw::DirectDraw) -> R,
) -> Option<R> {
    let owns = |dd: &super::ddraw::DirectDraw| {
        dd.cooperative_level & DDSCL_EXCLUSIVE != 0 && dd.dest_window == window
    };
    let mut st = lock();
    if let Some(dd) = st.ddraw.as_mut().filter(|dd| owns(dd)) {
        return Some(f(dd));
    }
    st.replaced.iter_mut().find(|dd| owns(dd)).map(f)
}

/// SetCooperativeLevel(EXCLUSIVE | FULLSCREEN)'s window setup: the window covers the display
/// mode (SetWindowPos with its messages: WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED, WM_SIZE);
/// unless DDSCL_NOWINDOWCHANGES, a foreground window is also shown and made topmost.
/// Wine: dlls/wined3d/swapchain.c wined3d_swapchain_state_setup_fullscreen (SWP_SHOWWINDOW and
/// HWND_TOPMOST, or SWP_NOZORDER with WINED3D_SWAPCHAIN_NO_WINDOW_CHANGES, which ddraw's
/// ddraw_attach_d3d_device sets for DDSCL_NOWINDOWCHANGES or a window that isn't the
/// foreground one). Windows keeps the window's style otherwise (Wine's tests/ddraw7.c
/// test_window_style: style | WS_VISIBLE and exstyle | WS_EX_TOPMOST, todo_wine): Wine's
/// fullscreen_style (WS_POPUP, no caption) isn't followed (Microsoft first).
fn setup_fullscreen_window(ctx: &mut Context, window: u32, no_window_changes: bool) {
    use crate::user32::fullscreen::{SWP_NOACTIVATE, SWP_NOZORDER, set_window_pos_notified};
    let (w, h, _) = crate::user32::display_mode();
    let foreground = crate::user32::GetForegroundWindow(ctx).to_raw() == window;
    let changes = !no_window_changes && foreground;
    let (after, swp) = if changes {
        crate::user32::set_visible(crate::user32::HWND::from_raw(window), 8); // SW_SHOWNA
        (0xffff_ffff, SWP_NOACTIVATE) // HWND_TOPMOST
    } else {
        (0, SWP_NOZORDER | SWP_NOACTIVATE)
    };
    crate::ddraw::without_api_lock(|| {
        set_window_pos_notified(ctx, window, after, 0, 0, w as i32, h as i32, swp);
    });
}

/// IDirectDraw*::GetDisplayMode. Wine: dlls/ddraw/ddraw.c ddraw7_GetDisplayMode (ddraw1's
/// passes its DDSURFACEDESC through, the layouts agree up to the caps): NULL, or a dwSize that
/// is neither structure's, is DDERR_INVALIDPARAMS; the caller's dwSize bytes are cleared, then
/// HEIGHT | WIDTH | PIXELFORMAT | PITCH | REFRESHRATE with the mode's values (60 Hz).
pub fn get_display_mode(ctx: &mut Context, this: u32, out: u32) -> DD {
    let Some(iface) = ddraw_iface_of(this) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let Some(size) = get_u32(ctx, out) else {
        if out != 0 {
            crate::guest::bad_pointer("IDirectDraw::GetDisplayMode", out);
        }
        return DD::ERR_INVALIDPARAMS;
    };
    let (d1, d2) = (
        std::mem::size_of::<DDSURFACEDESC>() as u32,
        std::mem::size_of::<DDSURFACEDESC2>() as u32,
    );
    if size != d1 && size != d2 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some((w, h, bpp)) = lock().get_ddraw(this).map(|dd| dd.display_mode()) else {
        return DD::ERR_INVALIDOBJECT;
    };
    let pf = crate::ddraw::pixel_format(bpp.saturating_mul(8));
    let desc = DDSURFACEDESC2 {
        dwSize: if iface == DdIface::V1 || iface == DdIface::V2 {
            d1
        } else {
            d2
        },
        dwFlags: DDSD::HEIGHT | DDSD::WIDTH | DDSD::PIXELFORMAT | DDSD::PITCH | DDSD::REFRESHRATE,
        dwWidth: w,
        dwHeight: h,
        lPitch_dwLinearSize: w.saturating_mul(pf.dwRGBBitCount) >> 3,
        dwMipMapCount_dwRefreshRate_dwSrcVBHandle: 60,
        ddpfPixelFormat: pf,
        ..Default::default()
    };
    let bytes = desc.as_bytes();
    let bytes = bytes.get(..size as usize).unwrap_or(bytes);
    if !crate::guest::write_bytes(&mut ctx.memory, out, bytes) {
        crate::guest::bad_pointer("IDirectDraw::GetDisplayMode", out);
        return DD::ERR_INVALIDPARAMS;
    }
    DD::OK
}

/// IDirectDraw*::SetDisplayMode. Wine: dlls/ddraw/ddraw.c ddraw7_SetDisplayMode: a zero width
/// or height is DD_OK doing nothing; the bit depth names the format (8, 15, 16, 24, 32); a mode
/// the output doesn't have fails (wined3d_output_set_display_mode, WINED3DERR_NOTAVAILABLE:
/// DDERR_UNSUPPORTED). The display here is the program's window: it takes the mode's size, and
/// the depth is the surfaces' default; 8, 16 and 32 bits are the depths it shows.
pub fn set_display_mode(
    ctx: &mut Context,
    this: u32,
    width: u32,
    height: u32,
    bpp: u32,
    _refresh: u32,
    _flags: u32,
) -> DD {
    if ddraw_iface_of(this).is_none() {
        return DD::ERR_INVALIDOBJECT;
    }
    // Wine: ddraw7_SetDisplayMode is DDERR_NOEXCLUSIVEMODE while another object is exclusive
    // (exclusive_ddraw), before any other check (ddraw1.c test_coop_level_mode_set_multi
    // 4105-4120; issue 1567).
    if super::ddraw::another_exclusive(this) {
        return DD::ERR_NOEXCLUSIVEMODE;
    }
    if width == 0 || height == 0 {
        return DD::OK;
    }
    if !matches!(bpp, 8 | 16 | 32) {
        return DD::ERR_UNSUPPORTED;
    }
    let mode = (width, height, bpp);
    if !crate::user32::mode_supported(mode) {
        // Wine: wined3d_output_set_display_mode fails for a mode the output lacks
        // (DDERR_UNSUPPORTED); the programs here were brought up on any size being made.
        crate::faked::faked!(
            kind: "differs",
            "ddraw",
            "SetDisplayMode of a size EnumDisplayModes doesn't list: set anyway (Wine: DDERR_UNSUPPORTED)"
        );
    }
    let (exclusive, host_hwnd) = {
        let mut st = lock();
        let Some(dd) = st.get_ddraw_mut(this) else {
            return DD::ERR_INVALIDOBJECT;
        };
        dd.bytes_per_pixel = bpp >> 3;
        dd.restore_mode = true;
        // Wine: device_state NOT_RESTORED: the surfaces are lost (surface::update_lost_surfaces).
        // Wine's ddraw7_SetDisplayMode does this after any successful mode set, the current mode's
        // too (its InterlockedCompareExchange is outside the success branch).
        dd.mode_changed = true;
        let exclusive = (dd.cooperative_level & DDSCL_EXCLUSIVE != 0).then_some(dd.dest_window);
        (exclusive, dd.window)
    };
    // Wine: ddraw7_SetDisplayMode: the primary takes the new mode's format
    // (ddrawformat_from_wined3dformat on ddraw->primary); see Surface::mode_format.
    if let Some(primary) = primary_surface(this) {
        if let Some(p) = lock().surface_mut(primary) {
            p.mode_format =
                (p.bytes_per_pixel != bpp >> 3).then(|| crate::ddraw::pixel_format(bpp));
        }
    }
    let changed = crate::user32::set_mode(Some(mode));
    match exclusive {
        // The current mode again: no mode change, so no WM_DISPLAYCHANGE and no window move
        // (Wine: dlls/wined3d/directx.c wined3d_output_set_display_mode, "Skipping redundant
        // mode setting call").
        Some(window) if window != 0 && !changed => {}
        // The exclusive window covers the new mode (Wine: dlls/ddraw/ddraw.c
        // device_parent_mode_changed, on the WM_DISPLAYCHANGE: SetWindowPos(HWND_TOP, the
        // desktop rect, SWP_SHOWWINDOW | SWP_NOACTIVATE)), before the program hears of the mode.
        Some(window) if window != 0 => {
            use crate::user32::fullscreen::{SWP_NOACTIVATE, set_window_pos_notified};
            if host_hwnd.is_none_or(|h| h.to_raw() != window) {
                crate::faked::faked!(
                    kind: "differs",
                    "ddraw",
                    "SetDisplayMode: an exclusive window that isn't the host window is resized, the canvas keeps its size"
                );
            }
            crate::ddraw::without_api_lock(|| {
                set_window_pos_notified(
                    ctx,
                    window,
                    0,
                    0,
                    0,
                    width as i32,
                    height as i32,
                    SWP_NOACTIVATE,
                );
            });
        }
        // Not exclusive: Wine leaves the window be. Here the host window (the canvas the
        // display shows on) still takes the mode's size, as it did before the mode was its own
        // state (ddmode), so what the program shows doesn't change.
        _ => {
            if host_hwnd.is_some() {
                crate::faked::faked!(
                    kind: "differs",
                    "ddraw",
                    "SetDisplayMode without exclusive mode resizes the program's window to the mode (Wine leaves it)"
                );
                crate::user32::resize_host_window(ctx, width, height);
            }
        }
    }
    if changed {
        broadcast_own_display_change(ctx);
    }
    DD::OK
}

/// IDirectDraw*::RestoreDisplayMode. Wine: dlls/ddraw/ddraw.c ddraw7_RestoreDisplayMode: DD_OK
/// with nothing to restore (no SetDisplayMode since); else the registry's mode comes back
/// (WM_DISPLAYCHANGE to the top-level windows) and the surfaces are lost. An exclusive window
/// first takes the registry mode's size, as for SetDisplayMode (Wine: device_parent_mode_changed;
/// tests/ddraw1.c test_coop_level_mode_set: WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED, WM_SIZE,
/// then WM_DISPLAYCHANGE, and the window rect is the registry's). When that window is the host
/// window the canvas follows at once (the coordinator's waiver of ddmode design condition 2 for
/// this one call, 12-10). The depth goes back to the desktop's 32 bits.
pub fn restore_display_mode(ctx: &mut Context, this: u32) -> DD {
    let exclusive = {
        let st = lock();
        let Some(dd) = st.get_ddraw(this) else {
            return DD::ERR_INVALIDOBJECT;
        };
        (dd.cooperative_level & DDSCL_EXCLUSIVE != 0)
            .then_some(dd.dest_window)
            .filter(|&w| w != 0)
    };
    restore_display_mode_fitting(ctx, this, exclusive)
}

/// RestoreDisplayMode with the window device_parent_mode_changed refits given: the exclusive
/// window (RestoreDisplayMode), or SetCooperativeLevel's new swapchain window as it leaves
/// exclusive mode (see set_cooperative_level_inner). The mode is the registry's before the
/// window hears of its size (ddraw2.c test_coop_level_mode_set 3893: WM_SIZE sees it).
// provenance: wine-informed dlls/ddraw/ddraw.c ddraw7_RestoreDisplayMode
fn restore_display_mode_fitting(ctx: &mut Context, this: u32, fit: Option<u32>) -> DD {
    // Wine: ddraw7_RestoreDisplayMode is DDERR_NOEXCLUSIVEMODE while another object is exclusive.
    let other_exclusive = super::ddraw::another_exclusive(this);
    {
        let mut st = lock();
        let Some(dd) = st.get_ddraw_mut(this) else {
            return DD::ERR_INVALIDOBJECT;
        };
        if !dd.restore_mode {
            return DD::OK;
        }
        if other_exclusive {
            return DD::ERR_NOEXCLUSIVEMODE;
        }
        dd.restore_mode = false;
        dd.bytes_per_pixel = 4;
        dd.mode_changed = true;
    }
    if crate::user32::set_mode(None) {
        if let Some(window) = fit {
            fit_window_to_registry_mode(ctx, window);
        }
        broadcast_own_display_change(ctx);
    }
    DD::OK
}

thread_local! {
    /// Set while ddraw broadcasts the WM_DISPLAYCHANGE of a mode it set itself, whose window
    /// refit and surface loss it has already done inline (see display_changed). The exclusive
    /// window's procedure takes it (one WM_DISPLAYCHANGE is ddraw's own), so a mode change the
    /// program makes from its own WM_DISPLAYCHANGE handler is handled as the program's.
    static OWN_DISPLAY_CHANGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// WM_DISPLAYCHANGE for a mode ddraw set (SetDisplayMode, RestoreDisplayMode, activation): the
/// exclusive window was refitted and the surfaces lost before it, so display_changed skips it.
fn broadcast_own_display_change(ctx: &mut Context) {
    let outer = OWN_DISPLAY_CHANGE.with(|f| f.replace(true));
    crate::ddraw::without_api_lock(|| crate::user32::broadcast_display_change(ctx));
    OWN_DISPLAY_CHANGE.with(|f| f.set(outer));
}

/// ddraw's window procedure's WM_DISPLAYCHANGE (Wine: dlls/wined3d/device.c
/// device_process_message -> dlls/ddraw/ddraw.c device_parent_mode_changed): a mode change the
/// program made itself (ChangeDisplaySettings) while an object is exclusive on `window`: the
/// window covers the new mode (SetWindowPos(HWND_TOP, the desktop rect, SWP_SHOWWINDOW |
/// SWP_NOACTIVATE)), then the device is NOT_RESTORED (the surfaces are lost), before the
/// program hears of the mode (ddraw1.c test_coop_level_mode_set 3264-3279). Not exclusive:
/// "Nothing to resize".
// provenance: wine-informed dlls/ddraw/ddraw.c device_parent_mode_changed
pub fn display_changed(ctx: &mut Context, window: u32) {
    use crate::user32::fullscreen::{SWP_NOACTIVATE, set_window_pos_notified};
    if with_exclusive_owner(window, |_| ()).is_none()
        || OWN_DISPLAY_CHANGE.with(|f| f.replace(false))
    {
        return;
    }
    let (w, h, _) = crate::user32::display_mode();
    let (w, h) = (
        i32::try_from(w).unwrap_or(i32::MAX),
        i32::try_from(h).unwrap_or(i32::MAX),
    );
    crate::ddraw::without_api_lock(|| {
        set_window_pos_notified(ctx, window, 0, 0, 0, w, h, SWP_NOACTIVATE | 0x40);
    });
    with_exclusive_owner(window, |dd| dd.mode_changed = true);
}

/// The exclusive window covers the registry's mode again after it is restored (Wine:
/// dlls/ddraw/ddraw.c device_parent_mode_changed: SetWindowPos(HWND_TOP, the desktop rect,
/// SWP_SHOWWINDOW | SWP_NOACTIVATE), on the WM_DISPLAYCHANGE before the program's procedure).
pub fn fit_window_to_registry_mode(ctx: &mut Context, window: u32) {
    use crate::user32::fullscreen::{SWP_NOACTIVATE, set_window_pos_notified};
    let (w, h, _) = crate::user32::registry_mode();
    let (w, h) = (
        i32::try_from(w).unwrap_or(i32::MAX),
        i32::try_from(h).unwrap_or(i32::MAX),
    );
    // SWP_SHOWWINDOW (0x40), as Wine's: the window is shown too.
    crate::ddraw::without_api_lock(|| {
        set_window_pos_notified(ctx, window, 0, 0, 0, w, h, SWP_NOACTIVATE | 0x40);
    });
}
