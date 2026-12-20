//! IDirectDraw::GetCaps' HAL and HEL blocks and the DirectDrawCreate driver GUIDs (issue 1453),
//! ported from Wine's dlls/ddraw/tests/ddraw1.c test_caps. Its plain ok() and todo_wine checks
//! are Windows' behaviour: caps_always in the HAL surface caps, exactly caps_hel in the HEL
//! ones with DDBD_16 Z buffers, none in the HEL for DDCREATE_HARDWAREONLY, none in the HAL for
//! DDCREATE_EMULATIONONLY, whose Z buffers are system memory and never 24-bit.

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // DDSURFACEDESC
const HAL: u32 = 0x3000; // DDCAPS (380 bytes)
const HEL: u32 = 0x3200;

fn rd(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn wr(ctx: &mut Context, at: u32, v: u32) {
    ctx.memory.write::<u32>(at, v)
}

fn clear(ctx: &mut Context, at: u32, len: u32) {
    if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, at, len as usize) {
        m.fill(0);
    }
}

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    crate::user32::create_host_window("t", 640, 480);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDraw2::VTABLE = 0x8104;
        IDirectDraw4::VTABLE = 0x8108;
        IDirectDraw7::VTABLE = 0x810c;
        IDirectDrawSurface::VTABLE = 0x8110;
        IDirectDrawSurface2::VTABLE = 0x8114;
        IDirectDrawSurface3::VTABLE = 0x8118;
        IDirectDrawSurface4::VTABLE = 0x811c;
        IDirectDrawSurface7::VTABLE = 0x8120;
        IDirectDrawGammaControl::VTABLE = 0x8124;
        IDirectDrawPalette::VTABLE = 0x8128;
        IDirectDrawClipper::VTABLE = 0x812c;
    }
    ctx
}

const CAPS_HEL: u32 = 0x10 | 0x40 | 0x100 | 0x200 | 0x1000 | 0x20000 | 0x400000;
const CAPS_ALWAYS: u32 = 0x4 | 0x10 | 0x40 | 0x200 | 0x1000 | 0x2000 | 0x20000 | 0x4000 | 0x400000;
// RESERVED1, PRIMARYSURFACELEFT, WRITEONLY, LIVEVIDEO, RESERVED2, 0x01000000, 0x02000000,
// ALLOCONLOAD, VIDEOPORT, OPTIMIZED.
const CAPS_NEVER: u32 = 0x1
    | 0x400
    | 0x10000
    | 0x80000
    | 0x800000
    | 0x0100_0000
    | 0x0200_0000
    | 0x0400_0000
    | 0x0800_0000
    | 0x8000_0000;
const DDBD_16: u32 = 0x400;
const DDBD_24: u32 = 0x200;
const DDBD_32: u32 = 0x100;

/// (HAL ddsCaps, HEL ddsCaps, HAL Z depths, HEL Z depths); each block's ddsOldCaps matches.
fn caps(ctx: &mut Context, dd: u32) -> (u32, u32, u32, u32) {
    for at in [HAL, HEL] {
        clear(ctx, at, 380);
        wr(ctx, at, 380);
    }
    assert_eq!(IDirectDraw::GetCaps(ctx, dd, HAL, HEL), DD::OK);
    for at in [HAL, HEL] {
        assert_eq!(
            rd(ctx, at + 0x84),
            rd(ctx, at + 0x16c),
            "ddsOldCaps == ddsCaps"
        );
    }
    (
        rd(ctx, HAL + 0x16c),
        rd(ctx, HEL + 0x16c),
        rd(ctx, HAL + 0x38),
        rd(ctx, HEL + 0x38),
    )
}

/// include/ddraw.h: DDCREATE_HARDWAREONLY is (GUID *)1, DDCREATE_EMULATIONONLY (GUID *)2
/// (Wine: dlls/ddraw/main.c DDRAW_Create). Issue 1574: they were swapped.
const DDCREATE_HARDWAREONLY: u32 = 1;
const DDCREATE_EMULATIONONLY: u32 = 2;

fn create(ctx: &mut Context, guid: u32) -> u32 {
    assert_eq!(DirectDrawCreate(ctx, guid, OUT, 0), DD::OK);
    let dd = rd(ctx, OUT);
    assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
    dd
}

/// A 64x64 Z buffer of `depth` bits (DDSD_ZBUFFERBITDEPTH): its hr, and its caps when made.
fn zbuffer(ctx: &mut Context, dd: u32, depth: u32) -> (DD, u32) {
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    wr(ctx, DESC + 4, 0x1 | 0x40 | 0x4 | 0x2); // CAPS | ZBUFFERBITDEPTH | WIDTH | HEIGHT
    wr(ctx, DESC + 8, 64);
    wr(ctx, DESC + 12, 64);
    wr(ctx, DESC + 24, depth);
    wr(ctx, DESC + 104, 0x20000); // DDSCAPS_ZBUFFER
    let hr = IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0);
    if hr != DD::OK {
        return (hr, 0);
    }
    let s = rd(ctx, OUT);
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, s, DESC), DD::OK);
    let c = rd(ctx, DESC + 104);
    IDirectDrawSurface::Release(ctx, s);
    (hr, c)
}

/// ddraw1.c:15152-15159: the default object's HAL has caps_always and none of caps_never, its
/// HEL exactly caps_hel with DDBD_16; the HAL Z depths stay within 16/24/32 and each one it
/// names is made in video memory.
#[test]
fn default_object_hal_and_hel_caps() {
    in_own_process(
        concat!(module_path!(), "::default_object_hal_and_hel_caps"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = create(ctx, 0);
            let (hal, hel, hal_z, hel_z) = caps(ctx, dd);
            assert_eq!(hal & CAPS_NEVER, 0, "HAL {hal:#x}");
            assert_eq!(!hal & CAPS_ALWAYS, 0, "HAL {hal:#x}");
            assert_eq!(hel, CAPS_HEL);
            assert_eq!(hal_z & !(DDBD_16 | DDBD_24 | DDBD_32), 0);
            assert_eq!(hel_z, DDBD_16);
            for (depth, flag) in [(16, DDBD_16), (24, DDBD_24), (32, DDBD_32)] {
                let (hr, c) = zbuffer(ctx, dd, depth);
                if hal_z & flag != 0 {
                    assert_eq!(hr, DD::OK, "depth {depth}");
                    assert_eq!(c, 0x4000 | 0x1000_0000 | 0x20000, "depth {depth}");
                }
            }
        },
    );
}

/// ddraw1.c:15219-15221: DDCREATE_HARDWAREONLY keeps the HAL caps and has no HEL surface caps
/// (only STANDARDVGAMODE | MODEX may be there).
#[test]
fn hardware_only_object_has_no_hel_caps() {
    in_own_process(
        concat!(module_path!(), "::hardware_only_object_has_no_hel_caps"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, DDCREATE_HARDWAREONLY, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            let (hal, hel, _, _) = caps(ctx, dd);
            assert_eq!(!hal & CAPS_ALWAYS, 0, "HAL {hal:#x}");
            assert_eq!(hel & !(0x4000_0000 | 0x20_0000), 0, "HEL {hel:#x}");
        },
    );
}

/// ddraw1.c:15248-15281: DDCREATE_EMULATIONONLY has no HAL surface caps and caps_hel in the HEL;
/// its 16- and 32-bit Z buffers are system memory, a 24-bit one DDERR_INVALIDPIXELFORMAT.
#[test]
fn emulation_only_object_caps_and_zbuffers() {
    in_own_process(
        concat!(module_path!(), "::emulation_only_object_caps_and_zbuffers"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = create(ctx, DDCREATE_EMULATIONONLY);
            let (hal, hel, _, _) = caps(ctx, dd);
            assert_eq!(hal & !(0x4000_0000 | 0x20_0000), 0, "HAL {hal:#x}");
            assert_eq!(hel, CAPS_HEL);
            for depth in [16, 32] {
                assert_eq!(
                    zbuffer(ctx, dd, depth),
                    (DD::OK, 0x800 | 0x20000),
                    "depth {depth}"
                );
            }
            assert_eq!(zbuffer(ctx, dd, 24).0, DD::ERR_INVALIDPIXELFORMAT);
        },
    );
}
