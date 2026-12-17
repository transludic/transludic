//! Colour-key blits (issue 1451), ported from Wine's dlls/ddraw/tests/ddraw1.c test_ck_operation:
//! a source key ignores the X byte of an X8R8G8B8 pixel, and DDBLT_KEYDEST takes its key from
//! the source surface's DESTBLT key, still using it after that key was cleared.
//! Wine: dlls/wined3d/surface.c surface_cpu_blt (keymask, "Destination color keys are taken
//! from the source surface!"), dlls/wined3d/cs.c wined3d_cs_exec_set_color_key.

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // DDSURFACEDESC
const FX: u32 = 0x2200; // DDBLTFX (100 bytes)
const CK: u32 = 0x2280;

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

fn new_ddraw(ctx: &mut Context) -> u32 {
    assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
    let dd = rd(ctx, OUT);
    assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
    dd
}

/// A w x 1 32-bit offscreen surface: X8R8G8B8, or A8R8G8B8 with `alpha`; `src_key` sets
/// DDSD_CKSRCBLT at creation.
fn surface32(ctx: &mut Context, dd: u32, w: u32, alpha: bool, src_key: Option<u32>) -> u32 {
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    let mut flags = 0x1 | 0x2 | 0x4 | 0x1000; // CAPS | HEIGHT | WIDTH | PIXELFORMAT
    if let Some(k) = src_key {
        flags |= 0x10000; // DDSD_CKSRCBLT
        wr(ctx, DESC + 64, k);
        wr(ctx, DESC + 68, k);
    }
    wr(ctx, DESC + 4, flags);
    wr(ctx, DESC + 8, 1);
    wr(ctx, DESC + 12, w);
    let pf = DESC + 72;
    wr(ctx, pf, 32);
    wr(ctx, pf + 4, if alpha { 0x40 | 0x1 } else { 0x40 }); // DDPF_RGB (| ALPHAPIXELS)
    wr(ctx, pf + 12, 32);
    wr(ctx, pf + 16, 0x00ff_0000);
    wr(ctx, pf + 20, 0x0000_ff00);
    wr(ctx, pf + 24, 0x0000_00ff);
    wr(ctx, pf + 28, if alpha { 0xff00_0000 } else { 0 });
    wr(ctx, DESC + 104, 0x40); // DDSCAPS_OFFSCREENPLAIN
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
    rd(ctx, OUT)
}

fn put(ctx: &mut Context, s: u32, px: &[u32]) {
    wr(ctx, DESC, 108);
    assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 0x1, 0), DD::OK);
    let at = rd(ctx, DESC + 36);
    for (i, &v) in px.iter().enumerate() {
        wr(ctx, at + 4 * i as u32, v);
    }
    assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
}

fn get(ctx: &mut Context, s: u32, n: usize) -> Vec<u32> {
    wr(ctx, DESC, 108);
    assert_eq!(
        IDirectDrawSurface::Lock(ctx, s, 0, DESC, 0x1 | 0x10, 0),
        DD::OK
    );
    let at = rd(ctx, DESC + 36);
    let v = (0..n).map(|i| rd(ctx, at + 4 * i as u32)).collect();
    assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
    v
}

fn set_key(ctx: &mut Context, s: u32, which: u32, key: Option<u32>) {
    let p = match key {
        Some(k) => {
            wr(ctx, CK, k);
            wr(ctx, CK + 4, k);
            CK
        }
        None => 0,
    };
    assert_eq!(IDirectDrawSurface::SetColorKey(ctx, s, which, p), DD::OK);
}

const DDCKEY_DESTBLT: u32 = 0x2;
const DDCKEY_SRCBLT: u32 = 0x8;
const DDBLT_KEYDEST: u32 = 0x2000;
const DDBLT_KEYSRC: u32 = 0x8000;
const DDBLTFAST_SRCCOLORKEY: u32 = 0x1;

/// ddraw1.c:12927: key 0x00ff00ff keys 0x77ff00ff too (the X byte is not compared), for both a
/// KEYSRC Blt and a SRCCOLORKEY BltFast.
#[test]
fn source_key_ignores_the_x_byte() {
    in_own_process(
        concat!(module_path!(), "::source_key_ignores_the_x_byte"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx);
            let src = surface32(ctx, dd, 4, false, Some(0x00ff_00ff));
            let dst = surface32(ctx, dd, 4, false, None);
            put(
                ctx,
                src,
                &[0x7701_0203, 0x0001_0203, 0x77ff_00ff, 0x00ff_00ff],
            );
            for fast in [false, true] {
                put(ctx, dst, &[0xcccc_cccc; 4]);
                let hr = if fast {
                    IDirectDrawSurface::BltFast(ctx, dst, 0, 0, src, 0, DDBLTFAST_SRCCOLORKEY)
                } else {
                    IDirectDrawSurface::Blt(ctx, dst, 0, src, 0, DDBLT_KEYSRC, 0)
                };
                assert_eq!(hr, DD::OK);
                assert_eq!(
                    get(ctx, dst, 4),
                    [0x7701_0203, 0x0001_0203, 0xcccc_cccc, 0xcccc_cccc],
                    "fast={fast}"
                );
            }
        },
    );
}

/// ddraw1.c:13152 and 13285: DDBLT_KEYDEST uses the source surface's DESTBLT key (0xaa), not
/// the destination's (0xff0000), and still does after the source's key is cleared.
#[test]
fn keydest_uses_the_source_surfaces_key() {
    in_own_process(
        concat!(module_path!(), "::keydest_uses_the_source_surfaces_key"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx);
            let dst = surface32(ctx, dd, 6, true, None);
            let src = surface32(ctx, dd, 6, true, None);
            set_key(ctx, dst, DDCKEY_SRCBLT, Some(0x0000_ff00));
            set_key(ctx, dst, DDCKEY_DESTBLT, Some(0x00ff_0000));
            set_key(ctx, src, DDCKEY_SRCBLT, Some(0x0000_00ff));
            set_key(ctx, src, DDCKEY_DESTBLT, Some(0x0000_00aa));
            let src_px = [
                0x0000_00ff,
                0x0000_00aa,
                0x00ff_0000,
                0x0000_ff00,
                0x0000_1100,
                0x0011_0000,
            ];
            put(ctx, src, &src_px);
            let dst_px = [
                0x00ff_0000,
                0x00ff_0000,
                0x0000_1100,
                0x0000_1100,
                0x0000_00aa,
                0x0000_00aa,
            ];
            let want = [
                0x00ff_0000,
                0x00ff_0000,
                0x0000_1100,
                0x0000_1100,
                0x0000_1100,
                0x0011_0000,
            ];
            clear(ctx, FX, 100);
            wr(ctx, FX, 100);
            put(ctx, dst, &dst_px);
            assert_eq!(
                IDirectDrawSurface::Blt(ctx, dst, 0, src, 0, DDBLT_KEYDEST, FX),
                DD::OK
            );
            assert_eq!(get(ctx, dst, 6), want, "KEYDEST with the source's key set");
            // Without keys in the source: KEYSRC now fails, KEYDEST uses the old key.
            set_key(ctx, src, DDCKEY_SRCBLT, None);
            set_key(ctx, src, DDCKEY_DESTBLT, None);
            assert_eq!(
                IDirectDrawSurface::Blt(ctx, dst, 0, src, 0, DDBLT_KEYSRC, FX),
                DD::ERR_INVALIDPARAMS
            );
            put(ctx, dst, &dst_px);
            assert_eq!(
                IDirectDrawSurface::Blt(ctx, dst, 0, src, 0, DDBLT_KEYDEST, FX),
                DD::OK
            );
            assert_eq!(
                get(ctx, dst, 6),
                want,
                "KEYDEST after the source's key was cleared"
            );
            // The cleared key reads as unset.
            assert_eq!(
                IDirectDrawSurface::GetColorKey(ctx, src, DDCKEY_DESTBLT, CK),
                DD::ERR_NOCOLORKEY
            );
        },
    );
}

/// The `iid` interface of surface `s` (QueryInterface through IDirectDrawSurface).
fn query(ctx: &mut Context, s: u32, iid: &str) -> u32 {
    const IID: u32 = 0x22a0;
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == iid)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("no IID {iid}"));
    assert!(crate::guest::write_bytes(&mut ctx.memory, IID, &g));
    assert_eq!(IDirectDrawSurface::QueryInterface(ctx, s, IID, OUT), DD::OK);
    rd(ctx, OUT)
}

/// ddraw4.c:15976, ddraw7.c:15610 and ddraw1.c:13183 (Windows; todo_wine, Wine takes the
/// source's key for every version): a DDBLT_KEYDEST Blt through IDirectDrawSurface4 or 7 takes
/// the DESTINATION surface's DESTBLT key (0xff0000), so only pixels 0 and 1 change (issue 1494).
#[test]
fn keydest_through_v4_and_v7_uses_the_destinations_key() {
    in_own_process(
        concat!(
            module_path!(),
            "::keydest_through_v4_and_v7_uses_the_destinations_key"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx);
            let dst = surface32(ctx, dd, 6, true, None);
            let src = surface32(ctx, dd, 6, true, None);
            set_key(ctx, dst, DDCKEY_SRCBLT, Some(0x0000_ff00));
            set_key(ctx, dst, DDCKEY_DESTBLT, Some(0x00ff_0000));
            set_key(ctx, src, DDCKEY_SRCBLT, Some(0x0000_00ff));
            set_key(ctx, src, DDCKEY_DESTBLT, Some(0x0000_00aa));
            put(
                ctx,
                src,
                &[
                    0x0000_00ff,
                    0x0000_00aa,
                    0x00ff_0000,
                    0x0000_ff00,
                    0x0000_1100,
                    0x0011_0000,
                ],
            );
            let dst_px = [
                0x00ff_0000,
                0x00ff_0000,
                0x0000_1100,
                0x0000_1100,
                0x0000_00aa,
                0x0000_00aa,
            ];
            let want = [
                0x0000_00ff,
                0x0000_00aa,
                0x0000_1100,
                0x0000_1100,
                0x0000_00aa,
                0x0000_00aa,
            ];
            clear(ctx, FX, 100);
            wr(ctx, FX, 100);
            for iid in ["IID_IDirectDrawSurface4", "IID_IDirectDrawSurface7"] {
                let (dst_n, src_n) = (query(ctx, dst, iid), query(ctx, src, iid));
                put(ctx, dst, &dst_px);
                let hr = if iid.ends_with('4') {
                    IDirectDrawSurface4::Blt(ctx, dst_n, 0, src_n, 0, DDBLT_KEYDEST, FX)
                } else {
                    IDirectDrawSurface7::Blt(ctx, dst_n, 0, src_n, 0, DDBLT_KEYDEST, FX)
                };
                assert_eq!(hr, DD::OK);
                assert_eq!(get(ctx, dst, 6), want, "KEYDEST through {iid}");
            }
        },
    );
}
