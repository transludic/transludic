//! Video-memory rows are 8-byte aligned (issue 1457), ported from Wine's
//! dlls/ddraw/tests/ddraw1.c test_create_surface_pitch (63-pixel X8R8G8B8: pitch 0x100 in video
//! memory, 0xfc in system memory); and every path that steps rows uses that pitch: Blt between
//! differently aligned surfaces, and the frame presenting reads (Surface::to_rgba).

use super::*;
use crate::test_util::{context_of, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // DDSURFACEDESC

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
const SYSTEMMEMORY: u32 = 0x800;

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
fn map(ctx: &mut Context, s: u32) -> (u32, u32) {
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 0x1, 0), DD::OK);
    let m = (rd(ctx, DESC + 36), rd(ctx, DESC + 16));
    assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
    m
}

fn new_ddraw(ctx: &mut Context) -> u32 {
    assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
    let dd = rd(ctx, OUT);
    assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
    dd
}

/// ddraw1.c:6978: 63 pixels of 4 bytes: 0x100 in video memory, 0xfc in system memory.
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
            assert_eq!(map(ctx, s).1, 0xfc);
        },
    );
}

/// A 3x2 system-memory surface (rows 12 bytes apart) blitted to a video-memory one (16 bytes
/// apart) keeps each row's pixels, and the presented frame reads them packed.
#[test]
fn rows_follow_the_pitch() {
    in_own_process(concat!(module_path!(), "::rows_follow_the_pitch"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let dd = new_ddraw(ctx);
        let src = surface(ctx, dd, 3, 2, SYSTEMMEMORY);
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
        let (d, _) = surface_of(dst).expect("dst");
        let rgba = d
            .borrow()
            .to_rgba(&ctx.memory, &None)
            .expect("frame")
            .into_owned();
        assert_eq!(rgba.len(), 3 * 2 * 4);
        // (0,1) is 0x44: blue 0x44, alpha 0xff.
        assert_eq!(&rgba[12..16], &[0, 0, 0x44, 0xff]);
        assert_eq!(&rgba[0..4], &[0x11, 0, 0, 0xff]);
    });
}
