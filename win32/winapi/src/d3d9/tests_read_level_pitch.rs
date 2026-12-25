//! C19: read_level must lay out rows at image_size's 4-byte-aligned row pitch for L8, A8, and
//! A8L8 levels whose widths are not 4-byte multiples (so re-locking a dropped managed level
//! does not return a sheared image).
// Wine: dlls/wined3d/resource.c wined3d_format_calculate_pitch

use super::*;
use crate::test_util::{context_with, in_own_process};

const PP: u32 = 0x2000;
const OUT: u32 = 0x5000;
const LOCKED: u32 = 0x5020;

fn setup() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::Heap::new(0x2_0000, 0xc_0000);
    let ret = crate::test_util::RET;
    unsafe {
        IDirect3D9::VTABLE = ret;
        IDirect3DDevice9::VTABLE = ret;
        IDirect3DSurface9::VTABLE = ret;
        IDirect3DSwapChain9::VTABLE = ret;
        IDirect3DTexture9::VTABLE = ret;
    }
    ctx
}

fn device(ctx: &mut Context) -> (u32, u32) {
    let d3d = Direct3DCreate9(ctx, 32);
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (64, 64, D3DFMT_X8R8G8B8, 1, 1, 1);
    ctx.memory.write(PP, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, 0x100, 0x40, PP, OUT),
        S_OK
    );
    (d3d, ctx.memory.read::<u32>(OUT))
}

#[test]
fn read_level_uses_aligned_row_pitch() {
    in_own_process(
        concat!(module_path!(), "::read_level_uses_aligned_row_pitch"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_d3d, dev) = device(ctx);

            // L8 5x3 (raw row 5 -> aligned pitch 8), L8 2x2 (pitch 4), A8 3x2 (pitch 4),
            // A8L8 3x2 (raw row 6 -> aligned pitch 8), A8R8G8B8 3x2 (pitch 12).
            let cases: &[(u32, u32, u32, usize)] = &[
                (format::fmt::L8, 5, 3, 1),
                (format::fmt::L8, 2, 2, 1),
                (format::fmt::A8, 3, 2, 1),
                (format::fmt::A8L8, 3, 2, 2),
                (format::fmt::A8R8G8B8, 3, 2, 4),
            ];
            for &(fmt, w, h, bpp) in cases {
                assert_eq!(
                    IDirect3DDevice9::CreateTexture(
                        ctx,
                        dev,
                        w,
                        h,
                        1,
                        0,
                        fmt,
                        D3DPOOL_MANAGED,
                        OUT,
                        0,
                    ),
                    S_OK
                );
                let tex = ctx.memory.read::<u32>(OUT);
                assert_eq!(IDirect3DTexture9::GetSurfaceLevel(ctx, tex, 0, OUT), S_OK);
                let surf = ctx.memory.read::<u32>(OUT);
                assert_eq!(IDirect3DSurface9::LockRect(ctx, surf, LOCKED, 0, 0), S_OK);
                let [pitch, bits]: [u32; 2] = ctx.memory.read(LOCKED);
                let (exp_pitch, exp_size) = image_size(fmt, w, h);
                assert_eq!(pitch, exp_pitch);

                // Write distinct non-zero byte per (x, y, c) at aligned row pitch.
                let mut expected = vec![0u8; exp_size as usize];
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        for c in 0..bpp {
                            let v = (0x20 + y * 31 + x * 5 + c) as u8;
                            let off = y * (pitch as usize) + x * bpp + c;
                            expected[off] = v;
                            ctx.memory.write::<u8>(bits + off as u32, v);
                        }
                    }
                }
                assert_eq!(IDirect3DSurface9::UnlockRect(ctx, surf), S_OK);

                // Trigger upload + GL readback via read_level (R34: skip only when no GL
                // backend is initialized; otherwise require Some).
                let o = lock().objects.get(&surf).cloned().unwrap();
                let mut st = lock();
                let got = read_level(ctx, &mut st, surf, &o);
                drop(st);
                if glbackend::test_has_gl() {
                    let got = got.expect("read_level returned None with active GL backend");
                    assert_eq!(got.len(), expected.len(), "fmt={fmt:#x} {w}x{h}");
                    for y in 0..h as usize {
                        let row_start = y * (pitch as usize);
                        let row_end = row_start + (w as usize) * bpp;
                        assert_eq!(
                            &got[row_start..row_end],
                            &expected[row_start..row_end],
                            "fmt={fmt:#x} {w}x{h} row {y}"
                        );
                    }
                }
                IDirect3DSurface9::Release(ctx, surf);
                IDirect3DTexture9::Release(ctx, tex);
            }
        },
    );
}

#[test]
fn pack_level_from_rgba_aligns_rows() {
    // L8 5x3 -> aligned pitch 8, size 24; padding bytes remain 0.
    let mut px = Vec::new();
    for y in 0u8..3 {
        for x in 0u8..5 {
            px.extend_from_slice(&[0x10 + y * 16 + x, 0, 0, 0xff]);
        }
    }
    let got = pack_level_from_rgba(format::fmt::L8, 5, 3, &px).unwrap();
    assert_eq!(got.len(), 24);
    assert_eq!(&got[0..8], &[0x10, 0x11, 0x12, 0x13, 0x14, 0, 0, 0]);
    assert_eq!(&got[8..16], &[0x20, 0x21, 0x22, 0x23, 0x24, 0, 0, 0]);
    assert_eq!(&got[16..24], &[0x30, 0x31, 0x32, 0x33, 0x34, 0, 0, 0]);

    // A8L8 3x2 -> raw row 6, aligned pitch 8, size 16.
    let mut px2 = Vec::new();
    for y in 0u8..2 {
        for x in 0u8..3 {
            px2.extend_from_slice(&[0x40 + y * 10 + x, 0x80 + y * 10 + x, 0, 0xff]);
        }
    }
    let got2 = pack_level_from_rgba(format::fmt::A8L8, 3, 2, &px2).unwrap();
    assert_eq!(got2.len(), 16);
    assert_eq!(&got2[0..8], &[0x40, 0x80, 0x41, 0x81, 0x42, 0x82, 0, 0]);
    assert_eq!(&got2[8..16], &[0x4a, 0x8a, 0x4b, 0x8b, 0x4c, 0x8c, 0, 0]);

    // A8R8G8B8 swizzles RGBA -> BGRA; A8B8G8R8 preserves RGBA.
    let rgba = [0x11u8, 0x22, 0x33, 0x44];
    assert_eq!(
        pack_level_from_rgba(format::fmt::A8R8G8B8, 1, 1, &rgba).unwrap(),
        vec![0x33, 0x22, 0x11, 0x44]
    );
    assert_eq!(
        pack_level_from_rgba(format::fmt::A8B8G8R8, 1, 1, &rgba).unwrap(),
        vec![0x11, 0x22, 0x33, 0x44]
    );
}
