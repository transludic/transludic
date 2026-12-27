//! Surface rows are 8-byte aligned (issues 1457, 1578), ported from Wine's
//! dlls/ddraw/tests/ddraw1.c test_create_surface_pitch (63-pixel X8R8G8B8: pitch 0x100 in video
//! and in system memory from 32-bit ddraw, pitch_out32); and every path that steps rows uses
//! that pitch: Blt between differently pitched surfaces, and the frame presenting reads
//! (Surface::to_rgba).

use super::*;
use crate::test_util::{context_of, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
pub(super) const OUT: u32 = 0x2010;
pub(super) const DESC: u32 = 0x2100; // DDSURFACEDESC
const IID: u32 = 0x2000;
/// The program's own pixel memory, past the test heap (0x9000..0x1_9000).
const USER: u32 = 0x1_a000;

pub(super) fn rd(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

pub(super) fn wr(ctx: &mut Context, at: u32, v: u32) {
    ctx.memory.write::<u32>(at, v)
}

pub(super) fn clear(ctx: &mut Context, at: u32, len: u32) {
    if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, at, len as usize) {
        m.fill(0);
    }
}

pub(super) fn setup() -> Context {
    // 128 KiB of guest memory: the heap below holds two 63x63 32-bit surfaces (~0x7e00).
    let ctx = context_of(0x2_0000);
    crate::kernel32::init_state(0, 0..0);
    // Lock allocates each surface's pixels (issue 1496).
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x1_0000);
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

const VIDEOMEMORY: u32 = 0x4000;
pub(super) const SYSTEMMEMORY: u32 = 0x800;

/// A w x h X8R8G8B8 offscreen surface in `mem`.
fn surface(ctx: &mut Context, dd: u32, w: u32, h: u32, mem: u32) -> u32 {
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4 | 0x1000); // CAPS | HEIGHT | WIDTH | PIXELFORMAT
    wr(ctx, DESC + 8, h);
    wr(ctx, DESC + 12, w);
    let pf = DESC + 72;
    wr(ctx, pf, 32);
    wr(ctx, pf + 4, 0x40); // DDPF_RGB
    wr(ctx, pf + 12, 32);
    wr(ctx, pf + 16, 0x00ff_0000);
    wr(ctx, pf + 20, 0x0000_ff00);
    wr(ctx, pf + 24, 0x0000_00ff);
    wr(ctx, DESC + 104, 0x40 | mem); // OFFSCREENPLAIN
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
    rd(ctx, OUT)
}

/// (lpSurface, lPitch) of a lock.
pub(super) fn map(ctx: &mut Context, s: u32) -> (u32, u32) {
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 0x1, 0), DD::OK);
    let m = (rd(ctx, DESC + 36), rd(ctx, DESC + 16));
    assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
    m
}

pub(super) fn new_ddraw(ctx: &mut Context) -> u32 {
    assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
    let dd = rd(ctx, OUT);
    assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
    dd
}

/// ddraw1.c:6978: 63 pixels of 4 bytes: 0x100 in video memory and in system memory (32-bit
/// ddraw's pitch_out32; 0xfc is 64-bit ddraw's).
#[test]
fn video_memory_pitch_is_8_byte_aligned() {
    in_own_process(
        concat!(module_path!(), "::video_memory_pitch_is_8_byte_aligned"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx);
            let v = surface(ctx, dd, 63, 63, VIDEOMEMORY);
            assert_eq!(map(ctx, v).1, 0x100);
            let s = surface(ctx, dd, 63, 63, SYSTEMMEMORY);
            assert_eq!(map(ctx, s).1, 0x100);
        },
    );
}

/// A 3x2 system-memory surface over the program's memory with rows 12 bytes apart
/// (SetSurfaceDesc) blitted to a video-memory one (16 bytes apart) keeps each row's pixels, and
/// the presented frame reads them packed.
#[test]
fn rows_follow_the_pitch() {
    in_own_process(concat!(module_path!(), "::rows_follow_the_pitch"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let dd = new_ddraw(ctx);
        let src = surface(ctx, dd, 3, 2, SYSTEMMEMORY);
        assert_eq!(map(ctx, src).1, 16);
        let g = crate::iids::KNOWN
            .iter()
            .find(|(n, _, _)| *n == "IID_IDirectDrawSurface3")
            .map(|(_, g, _)| *g)
            .expect("IID_IDirectDrawSurface3");
        crate::guest::write_bytes(&mut ctx.memory, IID, &g);
        assert_eq!(
            IDirectDrawSurface::QueryInterface(ctx, src, IID, OUT),
            DD::OK
        );
        let src3 = rd(ctx, OUT);
        clear(ctx, DESC, 108);
        wr(ctx, DESC, 108);
        wr(ctx, DESC + 4, 0x800 | 0x8 | 0x4 | 0x2); // LPSURFACE | PITCH | WIDTH | HEIGHT
        wr(ctx, DESC + 8, 2);
        wr(ctx, DESC + 12, 3);
        wr(ctx, DESC + 16, 12);
        wr(ctx, DESC + 36, USER);
        assert_eq!(
            IDirectDrawSurface3::SetSurfaceDesc(ctx, src3, DESC, 0),
            DD::OK
        );
        let dst = surface(ctx, dd, 3, 2, VIDEOMEMORY);
        let (sp, spitch) = map(ctx, src);
        assert_eq!(spitch, 12);
        let px = [
            [0x0011_0000u32, 0x0022_0000, 0x0033_0000],
            [0x44, 0x55, 0x66],
        ];
        for (y, row) in px.iter().enumerate() {
            for (x, &v) in row.iter().enumerate() {
                wr(ctx, sp + y as u32 * spitch + 4 * x as u32, v);
            }
        }
        assert_eq!(IDirectDrawSurface::Blt(ctx, dst, 0, src, 0, 0, 0), DD::OK);
        let (dp, dpitch) = map(ctx, dst);
        assert_eq!(dpitch, 16);
        for (y, row) in px.iter().enumerate() {
            for (x, &v) in row.iter().enumerate() {
                assert_eq!(
                    rd(ctx, dp + y as u32 * dpitch + 4 * x as u32),
                    v,
                    "({x},{y})"
                );
            }
        }
        let (d_addr, _) = surface_of(dst).expect("dst");
        let rgba = {
            let dd = super::lock();
            dd.surface(d_addr)
                .expect("dst surface")
                .to_rgba(&ctx.memory, None)
                .expect("frame")
                .into_owned()
        };
        assert_eq!(rgba.len(), 3 * 2 * 4);
        // (0,1) is 0x44: blue 0x44, alpha 0xff.
        assert_eq!(&rgba[12..16], &[0, 0, 0x44, 0xff]);
        assert_eq!(&rgba[0..4], &[0x11, 0, 0, 0xff]);
    });
}

/// ddraw7.c test_create_surface_pitch tests 9-12 (issue 1578): a program's memory
/// (DDSD_LPSURFACE) needs a pitch of at least the row's bytes and a multiple of 4 (0xfe and
/// 0xf8 are DDERR_INVALIDPARAMS, 0xfc and 0x100 are taken as given), and the surface's
/// description has DDSD_PITCH without DDSD_LPSURFACE and a NULL lpSurface (Wine:
/// dlls/ddraw/surface.c ddraw_texture_init).
#[test]
fn user_memory_pitch_and_description() {
    in_own_process(
        concat!(module_path!(), "::user_memory_pitch_and_description"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let g = crate::iids::KNOWN
                .iter()
                .find(|(n, _, _)| *n == "IID_IDirectDraw7")
                .map(|(_, g, _)| *g)
                .expect("IID_IDirectDraw7");
            crate::guest::write_bytes(&mut ctx.memory, IID, &g);
            assert_eq!(DirectDrawCreateEx(ctx, 0, OUT, IID, 0), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(IDirectDraw7::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
            for (pitch, hr) in [
                (0x100u32, DD::OK),
                (0xfe, DD::ERR_INVALIDPARAMS),
                (0xfc, DD::OK),
                (0xf8, DD::ERR_INVALIDPARAMS),
            ] {
                clear(ctx, DESC, 124);
                wr(ctx, DESC, 124);
                // CAPS | HEIGHT | WIDTH | PITCH | PIXELFORMAT | LPSURFACE
                wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4 | 0x8 | 0x1000 | 0x800);
                wr(ctx, DESC + 8, 63);
                wr(ctx, DESC + 12, 63);
                wr(ctx, DESC + 16, pitch);
                wr(ctx, DESC + 36, USER);
                let pf = DESC + 72;
                wr(ctx, pf, 32);
                wr(ctx, pf + 4, 0x40); // DDPF_RGB
                wr(ctx, pf + 12, 32);
                wr(ctx, pf + 16, 0x00ff_0000);
                wr(ctx, pf + 20, 0x0000_ff00);
                wr(ctx, pf + 24, 0x0000_00ff);
                wr(ctx, DESC + 104, 0x40 | SYSTEMMEMORY); // OFFSCREENPLAIN
                assert_eq!(
                    IDirectDraw7::CreateSurface(ctx, dd, DESC, OUT, 0),
                    hr,
                    "pitch {pitch:#x}"
                );
                if hr != DD::OK {
                    continue;
                }
                let s = rd(ctx, OUT);
                clear(ctx, DESC, 124);
                wr(ctx, DESC, 124);
                assert_eq!(IDirectDrawSurface7::GetSurfaceDesc(ctx, s, DESC), DD::OK);
                assert_eq!(
                    rd(ctx, DESC + 4) & (0x8 | 0x800 | 0x80000),
                    0x8,
                    "pitch {pitch:#x}"
                );
                assert_eq!(rd(ctx, DESC + 16), pitch);
                assert_eq!(rd(ctx, DESC + 36), 0, "lpSurface, pitch {pitch:#x}");
                // Lock hands out the program's memory.
                clear(ctx, DESC, 124);
                wr(ctx, DESC, 124);
                assert_eq!(IDirectDrawSurface7::Lock(ctx, s, 0, DESC, 0, 0), DD::OK);
                assert_eq!(rd(ctx, DESC + 36), USER);
                assert_eq!(IDirectDrawSurface7::Unlock(ctx, s, 0), DD::OK);
                assert_eq!(IDirectDrawSurface7::Release(ctx, s), 0);
            }
        },
    );
}
