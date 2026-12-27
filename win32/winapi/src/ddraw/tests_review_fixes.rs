//! The ddraw findings of the retro code review (deusex-web traces/retro-review/ddraw-audio.md,
//! issues 0922-0928), each checked against Wine 12's behaviour: dlls/ddraw/surface.c
//! (ddraw_surface7_Flip, ddraw_surface_blt_clipped, ddraw_surface_set_color_key), ddraw.c
//! (ddraw_set_cooperative_level), main.c (DDRAW_Create) and include/ddraw.h.

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const IID: u32 = 0x2000;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // DDSURFACEDESC(2)
const FX: u32 = 0x2200; // DDBLTFX
const CK: u32 = 0x2280;
const RECT: u32 = 0x2300;
const RGN: u32 = 0x2400;
const ENTRIES: u32 = 0x2800; // 256 PALETTEENTRYs
const USER: u32 = 0x3000; // a program's own pixel memory (16x16 RGB565: 512 bytes)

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

fn guid(ctx: &mut Context, at: u32, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("no IID {name}"));
    crate::guest::write_bytes(&mut ctx.memory, at, &g);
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

fn new_ddraw(ctx: &mut Context, coop: u32) -> u32 {
    assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
    let dd = rd(ctx, OUT);
    assert_eq!(
        IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, coop),
        DD::OK
    );
    dd
}

/// A 16x16 RGB565 system-memory offscreen surface.
fn offscreen(ctx: &mut Context, dd: u32) -> u32 {
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4 | 0x1000); // CAPS | HEIGHT | WIDTH | PIXELFORMAT
    wr(ctx, DESC + 8, 16);
    wr(ctx, DESC + 12, 16);
    let pf = DESC + 72;
    wr(ctx, pf, 32);
    wr(ctx, pf + 4, 0x40); // DDPF_RGB
    wr(ctx, pf + 12, 16);
    wr(ctx, pf + 16, 0xf800);
    wr(ctx, pf + 20, 0x07e0);
    wr(ctx, pf + 24, 0x001f);
    wr(ctx, DESC + 104, 0x40 | 0x800); // OFFSCREENPLAIN | SYSTEMMEMORY
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
    rd(ctx, OUT)
}

/// Whether each surface's memory, its "the program's" mark and the pitch its description
/// reports agree: only USER is the program's, with USER_PITCH (issue 1151: the pitch moves
/// with the memory it describes).
fn owners_agree(s: u32) -> bool {
    let (addr, _) = surface_of(s).expect("surface");
    let dd = super::lock();
    let sb = dd.surface(addr).expect("surface");
    (sb.pixels == Some(USER)) == sb.user_memory
        && (sb.desc.lPitch_dwLinearSize == USER_PITCH) == sb.user_memory
}

/// The program's memory's pitch: wider than a 16-pixel 16-bit row (32).
const USER_PITCH: u32 = 64;

/// Issue 0924: a flip moves each surface's memory, and with it whether the memory is the
/// program's (Wine renames the textures, ddraw_texture_rename_to: the user memory goes with
/// its texture), so a Release never frees the program's memory.
#[test]
fn flip_moves_user_memory_with_the_pixels() {
    in_own_process(
        concat!(module_path!(), "::flip_moves_user_memory_with_the_pixels"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx, 8);
            let (a, b) = (offscreen(ctx, dd), offscreen(ctx, dd));
            assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, a, b), DD::OK);
            guid(ctx, IID, "IID_IDirectDrawSurface7");
            assert_eq!(IDirectDrawSurface::QueryInterface(ctx, b, IID, OUT), DD::OK);
            let b7 = rd(ctx, OUT);
            clear(ctx, DESC, 124);
            wr(ctx, DESC, 124);
            wr(ctx, DESC + 4, 0x800 | 0x8 | 0x4); // DDSD_LPSURFACE | PITCH | WIDTH
            wr(ctx, DESC + 12, 16);
            wr(ctx, DESC + 16, USER_PITCH);
            wr(ctx, DESC + 36, USER);
            assert_eq!(
                IDirectDrawSurface7::SetSurfaceDesc(ctx, b7, DESC, 0),
                DD::OK
            );
            IDirectDrawSurface7::Release(ctx, b7);
            assert!(owners_agree(a) && owners_agree(b));
            // A flip around the ring, then one with an override.
            assert_eq!(IDirectDrawSurface::Flip(ctx, a, 0, 0), DD::OK);
            assert!(owners_agree(a), "after Flip: front");
            assert!(owners_agree(b), "after Flip: back");
            assert_eq!(IDirectDrawSurface::Flip(ctx, a, b, 0), DD::OK);
            assert!(owners_agree(a) && owners_agree(b), "after Flip(override)");
            assert_eq!(IDirectDrawSurface::Flip(ctx, a, 0, 0), DD::OK);
            let (sa_addr, _) = surface_of(a).expect("a");
            {
                let dd = super::lock();
                let sa = dd.surface(sa_addr).expect("a surface");
                assert_eq!(sa.pixels, Some(USER));
                assert!(sa.user_memory);
            }
        },
    );
}

/// Issue 0922: include/ddraw.h's DDCKEY_DESTOVERLAY is 0x4 and DDCKEY_SRCOVERLAY 0x10 (0x1 is
/// DDCKEY_COLORSPACE): each key is set and read back under its own flag, and COLORSPACE alone
/// names no key (ddraw_surface_set_color_key, ddraw_surface7_GetColorKey).
#[test]
fn overlay_color_key_flags_as_wine() {
    in_own_process(
        concat!(module_path!(), "::overlay_color_key_flags_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx, 8);
            let s = offscreen(ctx, dd);
            for (flag, v) in [(0x10, 0x1234), (0x4, 0x5678), (0x8, 0x9abc), (0x2, 0xdef0)] {
                wr(ctx, CK, v);
                wr(ctx, CK + 4, v);
                assert_eq!(
                    IDirectDrawSurface::SetColorKey(ctx, s, flag, CK),
                    DD::OK,
                    "set {flag:#x}"
                );
            }
            for (flag, v) in [(0x10, 0x1234), (0x4, 0x5678), (0x8, 0x9abc), (0x2, 0xdef0)] {
                wr(ctx, CK, 0);
                assert_eq!(
                    IDirectDrawSurface::GetColorKey(ctx, s, flag, CK),
                    DD::OK,
                    "get {flag:#x}"
                );
                assert_eq!(rd(ctx, CK), v, "key {flag:#x}");
            }
            assert_eq!(
                IDirectDrawSurface::GetColorKey(ctx, s, 0x1, CK),
                DD::ERR_INVALIDPARAMS
            );
            // COLORSPACE with a single-value key is the key itself.
            wr(ctx, CK, 0x42);
            wr(ctx, CK + 4, 0x42);
            assert_eq!(
                IDirectDrawSurface::SetColorKey(ctx, s, 0x1 | 0x10, CK),
                DD::OK
            );
            assert_eq!(IDirectDrawSurface::GetColorKey(ctx, s, 0x10, CK), DD::OK);
            assert_eq!(rd(ctx, CK), 0x42);
        },
    );
}

/// Issue 0923: with a clipper, Blt clips the destination rectangle by the clip list before
/// any rectangle check (ddraw_surface_blt_clipped blits each clipped piece), so a destination
/// past the surface fills the part the clip list keeps; without one it is DDERR_INVALIDRECT.
#[test]
fn clipped_blt_clips_before_checking_as_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::clipped_blt_clips_before_checking_as_wine"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx, 8);
            let s = offscreen(ctx, dd);
            clear(ctx, FX, 100);
            wr(ctx, FX, 100);
            wr(ctx, FX + 80, 0xf800); // dwFillColor
            for (i, v) in [0, 0, 32, 32].iter().enumerate() {
                wr(ctx, RECT + 4 * i as u32, *v);
            }
            const COLORFILL: u32 = 0x400;
            assert_eq!(
                IDirectDrawSurface::Blt(ctx, s, RECT, 0, 0, COLORFILL, FX),
                DD::ERR_INVALIDRECT
            );
            assert_eq!(IDirectDraw::CreateClipper(ctx, dd, 0, OUT, 0), DD::OK);
            let c = rd(ctx, OUT);
            // RGNDATA: RGNDATAHEADER (dwSize 32, RDH_RECTANGLES, 1 rect, 16 bytes, bound),
            // then the rect (0, 0)-(8, 8).
            for (i, v) in [32, 1, 1, 16, 0, 0, 8, 8, 0, 0, 8, 8].iter().enumerate() {
                wr(ctx, RGN + 4 * i as u32, *v);
            }
            assert_eq!(IDirectDrawClipper::SetClipList(ctx, c, RGN, 0), DD::OK);
            assert_eq!(IDirectDrawSurface::SetClipper(ctx, s, c), DD::OK);
            assert_eq!(
                IDirectDrawSurface::Blt(ctx, s, RECT, 0, 0, COLORFILL, FX),
                DD::OK
            );
            let (addr, _) = surface_of(s).expect("surface");
            let px = super::lock()
                .surface(addr)
                .expect("surface")
                .pixels
                .expect("pixels");
            let at = |x: u32, y: u32| ctx.memory.read::<u16>(px + y * 32 + x * 2);
            assert_eq!((at(0, 0), at(7, 7)), (0xf800, 0xf800));
            assert_ne!(at(8, 8), 0xf800);
        },
    );
}

/// Issue 0925: leaving exclusive mode through IDirectDraw2 (no IDirectDraw
/// SetCooperativeLevel call made) restores the display mode (ddraw_set_cooperative_level's
/// restore_mode_on_normal calls ddraw7_RestoreDisplayMode).
#[test]
fn leaving_exclusive_restores_the_mode_as_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::leaving_exclusive_restores_the_mode_as_wine"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            guid(ctx, IID, "IID_IDirectDraw2");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd, IID, OUT), DD::OK);
            let dd2 = rd(ctx, OUT);
            let bpp = |ctx: &mut Context| {
                clear(ctx, DESC, 108);
                wr(ctx, DESC, 108);
                assert_eq!(IDirectDraw2::GetDisplayMode(ctx, dd2, DESC), DD::OK);
                rd(ctx, DESC + 72 + 12)
            };
            assert_eq!(
                IDirectDraw2::SetCooperativeLevel(ctx, dd2, HWND, 0x10 | 0x1),
                DD::OK
            );
            assert_eq!(
                IDirectDraw2::SetDisplayMode(ctx, dd2, 640, 480, 16, 0, 0),
                DD::OK
            );
            assert_eq!(bpp(ctx), 16);
            assert_eq!(IDirectDraw2::SetCooperativeLevel(ctx, dd2, HWND, 8), DD::OK);
            assert_eq!(bpp(ctx), 32);
        },
    );
}

/// Issue 0926: an offscreen surface's Unlock uploads nothing to the host (nothing shows an
/// offscreen surface's texture).
#[test]
fn offscreen_unlock_uploads_nothing() {
    in_own_process(
        concat!(module_path!(), "::offscreen_unlock_uploads_nothing"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx, 8);
            let s = offscreen(ctx, dd);
            let before =
                crate::ddraw::ddraw::TEXTURE_UPLOADS.load(std::sync::atomic::Ordering::Relaxed);
            clear(ctx, DESC, 108);
            wr(ctx, DESC, 108);
            assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 1, 0), DD::OK);
            assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
            assert_eq!(
                crate::ddraw::ddraw::TEXTURE_UPLOADS.load(std::sync::atomic::Ordering::Relaxed),
                before
            );
        },
    );
}

/// Issue 0927: a palette's SetEntries shows the primary that uses it once, however many of the
/// primary's interfaces the program asked for.
#[test]
fn palette_change_presents_once() {
    in_own_process(
        concat!(module_path!(), "::palette_change_presents_once"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx, 0x10 | 0x1);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 8), DD::OK);
            clear(ctx, DESC, 108);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 4, 0x1); // DDSD_CAPS
            wr(ctx, DESC + 104, 0x200); // PRIMARYSURFACE
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let primary = rd(ctx, OUT);
            clear(ctx, ENTRIES, 1024);
            assert_eq!(
                IDirectDraw::CreatePalette(ctx, dd, 0x4 | 0x40, ENTRIES, OUT, 0), // 8BIT | ALLOW256
                DD::OK
            );
            let pal = rd(ctx, OUT);
            assert_eq!(IDirectDrawSurface::SetPalette(ctx, primary, pal), DD::OK);
            for iid in ["IID_IDirectDrawSurface2", "IID_IDirectDrawSurface7"] {
                guid(ctx, IID, iid);
                assert_eq!(
                    IDirectDrawSurface::QueryInterface(ctx, primary, IID, OUT),
                    DD::OK
                );
            }
            let before = crate::ddraw::ddraw::PRESENTS.load(std::sync::atomic::Ordering::Relaxed);
            wr(ctx, ENTRIES, 0x00ff_0000);
            assert_eq!(
                IDirectDrawPalette::SetEntries(ctx, pal, 0, 0, 1, ENTRIES),
                DD::OK
            );
            assert_eq!(
                crate::ddraw::ddraw::PRESENTS.load(std::sync::atomic::Ordering::Relaxed) - before,
                1
            );
        },
    );
}

/// Issue 0928: DirectDrawCreate with a NULL out pointer writes nothing (Wine's DDRAW_Create
/// faults writing *out; here it is refused).
#[test]
fn create_with_null_out_writes_nothing() {
    in_own_process(
        concat!(module_path!(), "::create_with_null_out_writes_nothing"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            wr(ctx, 0, 0xfeed_f00d);
            assert_eq!(DirectDrawCreate(ctx, 0, 0, 0), DD::ERR_INVALIDPARAMS);
            assert_eq!(rd(ctx, 0), 0xfeed_f00d);
        },
    );
}
