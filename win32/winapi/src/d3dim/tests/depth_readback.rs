//! A Z-buffer Direct3D drew into reads back through Lock (Wine: wined3d_texture_load_location
//! to SYSMEM; dlls/ddraw/tests/ddraw2.c test_depth_readback, whose tolerance this uses:
//! (0.5 * 0.9 / 640) * z_mask). A transformed vertex's sz is its depth.
// provenance: clean (expected values from Direct3D's TL vertex depth, D3D's Z-buffer formats
// and Wine's test tolerance)

use super::*;

/// A 64x64 video-memory Z-buffer of `bits` a pixel, Z in `zmask`, stencil in `smask`.
fn z_surface(ctx: &mut Context, dd: u32, bits: u32, zmask: u32, smask: u32) -> u32 {
    fill(ctx, DESC, 108, 0);
    w32(ctx, DESC, 108);
    w32(ctx, DESC + 4, 0x1 | 0x2 | 0x4 | 0x1000); // CAPS | HEIGHT | WIDTH | PIXELFORMAT
    w32(ctx, DESC + 8, 64);
    w32(ctx, DESC + 12, 64);
    w32(ctx, DESC + 72, 32);
    // DDPF_ZBUFFER, | DDPF_STENCILBUFFER with a stencil mask.
    w32(
        ctx,
        DESC + 76,
        if smask != 0 { 0x400 | 0x4000 } else { 0x400 },
    );
    w32(ctx, DESC + 84, bits);
    w32(ctx, DESC + 88, smask.count_ones());
    w32(ctx, DESC + 92, zmask);
    w32(ctx, DESC + 96, smask);
    w32(ctx, DESC + 104, ZBUFFER | VIDEOMEMORY);
    let hr = IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0) as u32;
    assert_eq!(hr, 0, "Z-buffer {bits} {zmask:#x} {smask:#x}");
    r32(ctx, OUT)
}

/// The Z-buffer pixel at (x, y) through Lock (`write`: Some(v) stores v there instead).
fn z_px(ctx: &mut Context, z: u32, x: u32, y: u32, bytes: u32, write: Option<u32>) -> u32 {
    fill(ctx, DESC, 108, 0);
    w32(ctx, DESC, 108);
    // DDLOCK_WAIT, | DDLOCK_READONLY to read.
    let flags = if write.is_some() { 0x1 } else { 0x1 | 0x10 };
    let hr = IDirectDrawSurface::Lock(ctx, z, 0, DESC, flags, 0) as u32;
    assert_eq!(hr, 0);
    let (pitch, bits) = (r32(ctx, DESC + 16), r32(ctx, DESC + 36));
    let at = bits + y * pitch + bytes * x;
    let v = match (write, bytes) {
        (Some(v), 2) => {
            ctx.memory.write::<u16>(at, v as u16);
            v
        }
        (Some(v), _) => {
            ctx.memory.write::<u32>(at, v);
            v
        }
        (None, 2) => ctx.memory.read::<u16>(at) as u32,
        (None, _) => ctx.memory.read::<u32>(at),
    };
    IDirectDrawSurface::Unlock(ctx, z, 0);
    v
}

/// A device on a 64x64 target with Z-buffer `z`, Z on: its viewport cleared (D3DCLEAR_TARGET |
/// D3DCLEAR_ZBUFFER, depth 1.0).
fn device_on(ctx: &mut Context, dd: u32, z: u32) -> (u32, u32) {
    let (dev, _rt, vp) = bridge_device(ctx, dd, Some(z));
    IDirect3DDevice2::SetRenderState(ctx, dev, 7, 1); // ZENABLE
    IDirect3DDevice2::SetRenderState(ctx, dev, 14, 1); // ZWRITEENABLE
    for (i, v) in [0u32, 0, 64, 64].iter().enumerate() {
        w32(ctx, RECT + 4 * i as u32, *v);
    }
    IDirect3DViewport3::Clear(ctx, vp, 1, RECT, 3);
    (dev, vp)
}

/// Two TL triangles: (0,0) (60,0) (0,60) at sz 0.5, (44,0) (64,0) (64,20) at sz 0.0.
fn draw(ctx: &mut Context, dev: u32) {
    let mut v = tl_verts().to_vec();
    for p in [[44.0, 0.0], [64.0, 0.0], [64.0, 20.0]] {
        v.push([f(p[0]), f(p[1]), f(0.0), f(1.0), 0xffff_ffff, 0, 0, 0]);
    }
    put_verts(ctx, VERTS, &v);
    IDirect3DDevice2::BeginScene(ctx, dev);
    // D3DPT_TRIANGLELIST, D3DVT_TLVERTEX
    let hr = IDirect3DDevice2::DrawPrimitive(ctx, dev, 4, 3, VERTS, 6, 0);
    assert_eq!(hr, 0);
    IDirect3DDevice2::EndScene(ctx, dev);
}

fn new_dd(ctx: &mut Context) -> u32 {
    DirectDrawCreate(ctx, 0, OUT, 0);
    let dd = r32(ctx, OUT);
    IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
    dd
}

#[test]
fn drawn_depth_reads_back() {
    in_own_process(concat!(module_path!(), "::drawn_depth_reads_back"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let dd = new_dd(ctx);
        // D16, D24X8, D32, D24S8 (Z in the top 24 bits, stencil below), D15S1; then formats
        // given with dwZBitMask 0, whose Z bits come from the bit depths (Wine's
        // wined3dformat_from_ddrawformat: 16/1 stencil D15S1, 32/8 D24S8, 16 D16) so the
        // stencil bits stay out of the read-back. (bits, dwZBitMask given, Z bits, stencil.)
        for (bits, given, zmask, smask) in [
            (16u32, 0xffffu32, 0xffffu32, 0u32),
            (24, 0xff_ffff, 0xff_ffff, 0),
            (32, 0xffff_ffff, 0xffff_ffff, 0),
            (32, 0xffff_ff00, 0xffff_ff00, 0xff),
            (16, 0x7fff, 0x7fff, 0x8000),
            (16, 0, 0x7fff, 0x8000),
            (32, 0, 0xff_ffff, 0xff00_0000),
            (16, 0, 0xffff, 0),
        ] {
            let bytes = if bits == 16 { 2 } else { 4 };
            let z = z_surface(ctx, dd, bits, given, smask);
            let (dev, _vp) = device_on(ctx, dd, z);
            // The stencil bits the program wrote stay (a Z read-back writes only Z).
            if smask != 0 {
                let v = z_px(ctx, z, 5, 5, bytes, None);
                z_px(
                    ctx,
                    z,
                    5,
                    5,
                    bytes,
                    Some(v & !smask | (smask & 0xa5a5_a5a5)),
                );
            }
            draw(ctx, dev);
            let (shift, full) = (zmask.trailing_zeros(), zmask >> zmask.trailing_zeros());
            let max_diff = ((0.5f64 * 0.9 / 640.0) * f64::from(full)) as i64;
            for (x, y, want) in [(5, 5, 0.5f64), (62, 62, 1.0), (62, 3, 0.0)] {
                let px = z_px(ctx, z, x, y, bytes, None);
                let got = (px & zmask) >> shift;
                let expected = (want * f64::from(full)) as i64;
                assert!(
                    (i64::from(got) - expected).abs() <= max_diff,
                    "{bits}-bit Z {zmask:#x} (given {given:#x}) at ({x}, {y}): {got:#x}, expected {expected:#x} +/- {max_diff}"
                );
                if smask != 0 && (x, y) == (5, 5) {
                    assert_eq!(
                        px & smask,
                        smask & 0xa5a5_a5a5,
                        "{bits}-bit stencil at (5, 5)"
                    );
                }
            }
            IDirect3DDevice2::Release(ctx, dev);
        }
    });
}

/// A draw with D3DRS_ZWRITEENABLE off leaves the Z-buffer as the CPU last wrote it.
#[test]
fn draw_without_z_write_keeps_the_cpu_copy() {
    in_own_process(
        concat!(module_path!(), "::draw_without_z_write_keeps_the_cpu_copy"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let z = z_surface(ctx, dd, 16, 0xffff, 0);
            let (dev, _vp) = device_on(ctx, dd, z);
            z_px(ctx, z, 5, 5, 2, Some(0x1234));
            IDirect3DDevice2::SetRenderState(ctx, dev, 14, 0); // ZWRITEENABLE
            draw(ctx, dev);
            assert_eq!(z_px(ctx, z, 5, 5, 2, None), 0x1234);
        },
    );
}

/// A cleared depth reads back exactly: 0.75 in 24 bits is 0xbfffff (round(0.75 * 0xffffff)).
#[test]
fn cleared_depth_reads_back_exactly() {
    in_own_process(
        concat!(module_path!(), "::cleared_depth_reads_back_exactly"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let z = z_surface(ctx, dd, 24, 0xff_ffff, 0);
            let (_dev, vp) = device_on(ctx, dd, z);
            // D3DCLEAR_ZBUFFER, z 0.75.
            let hr = IDirect3DViewport3::Clear2(ctx, vp, 1, RECT, 2, 0, 0.75f32.to_bits(), 0);
            assert_eq!(hr, 0);
            assert_eq!(z_px(ctx, z, 5, 5, 4, None) & 0xff_ffff, 0xbf_ffff);
        },
    );
}

/// A Z-buffer the CPU wrote reaches the GPU before the next draw (Wine:
/// wined3d_texture_load_location to the GPU; ddraw2.c test_depth_blit 1552): Z 0 written at
/// (5, 5) through Lock over a 1.0 clear keeps the sz 0.5 triangle out of that pixel (Z stays
/// 0) while the pixel beside it takes the triangle's 0.5. D16, D24X8 and D24S8 (GL's
/// DEPTH_COMPONENT16 and DEPTH24_STENCIL8 uploads); the stencil bits the program wrote stay.
#[test]
fn cpu_written_depth_reaches_the_gpu() {
    in_own_process(
        concat!(module_path!(), "::cpu_written_depth_reaches_the_gpu"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            for (bits, zmask, smask) in [
                (16u32, 0xffffu32, 0u32),
                (32, 0xffff_ffff, 0),
                (32, 0xffff_ff00, 0xff),
            ] {
                let bytes = if bits == 16 { 2 } else { 4 };
                let z = z_surface(ctx, dd, bits, zmask, smask);
                let (dev, _vp) = device_on(ctx, dd, z);
                z_px(ctx, z, 5, 5, bytes, Some(smask & 0xa5));
                draw(ctx, dev);
                let px = z_px(ctx, z, 5, 5, bytes, None);
                assert_eq!(
                    px & zmask,
                    0,
                    "{bits}-bit Z {zmask:#x}: the CPU's 0 at (5, 5)"
                );
                assert_eq!(px & smask, smask & 0xa5, "{bits}-bit stencil at (5, 5)");
                let full = zmask >> zmask.trailing_zeros();
                let got = (z_px(ctx, z, 6, 5, bytes, None) & zmask) >> zmask.trailing_zeros();
                let max_diff = ((0.5f64 * 0.9 / 640.0) * f64::from(full)) as i64;
                assert!(
                    (i64::from(got) - (0.5 * f64::from(full)) as i64).abs() <= max_diff,
                    "{bits}-bit Z at (6, 5): {got:#x}"
                );
                IDirect3DDevice2::Release(ctx, dev);
            }
        },
    );
}

/// ddraw2.c test_depth_blit's sequence: an unbound Z-buffer filled with DDBLT_DEPTHFILL 0,
/// Blt into the top-left quarter of the bound one (cleared to 1.0), then a draw at sz 0.5:
/// the quarter keeps Z 0, the rest of the triangle takes 0.5.
#[test]
fn depth_blt_reaches_the_gpu() {
    in_own_process(
        concat!(module_path!(), "::depth_blt_reaches_the_gpu"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let z = z_surface(ctx, dd, 16, 0xffff, 0);
            let z2 = z_surface(ctx, dd, 16, 0xffff, 0);
            let (dev, _vp) = device_on(ctx, dd, z);
            const FX: u32 = MISC;
            fill(ctx, FX, 100, 0);
            w32(ctx, FX, 100);
            w32(ctx, FX + 80, 0); // dwFillDepth
            // DDBLT_DEPTHFILL | DDBLT_WAIT
            let hr = IDirectDrawSurface::Blt(ctx, z2, 0, 0, 0, 0x0200_0000 | 0x0100_0000, FX);
            assert_eq!(hr as u32, 0);
            for (i, v) in [0u32, 0, 32, 32].iter().enumerate() {
                w32(ctx, RECT + 4 * i as u32, *v);
            }
            let hr = IDirectDrawSurface::Blt(ctx, z, RECT, z2, 0, 0x0100_0000, 0);
            assert_eq!(hr as u32, 0);
            draw(ctx, dev);
            assert_eq!(z_px(ctx, z, 5, 5, 2, None), 0, "inside the blitted quarter");
            let got = z_px(ctx, z, 40, 5, 2, None) as i64;
            assert!((got - 0x7fff).abs() <= 0x2e, "outside it: {got:#x}");
            IDirect3DDevice2::Release(ctx, dev);
        },
    );
}

/// Review of ddz-fixes: a DDLOCK_READONLY Lock/Unlock of the Z-buffer leaves the GPU copy
/// current (Wine: a read-only map invalidates no location), so the next draw uploads nothing.
#[test]
fn read_only_lock_uploads_nothing() {
    in_own_process(
        concat!(module_path!(), "::read_only_lock_uploads_nothing"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let z = z_surface(ctx, dd, 32, 0xffff_ff00, 0xff);
            let (dev, _vp) = device_on(ctx, dd, z);
            draw(ctx, dev);
            z_px(ctx, z, 5, 5, 4, None);
            let before = crate::d3dim::bridge::UPLOADS.load(std::sync::atomic::Ordering::Relaxed);
            draw(ctx, dev);
            let after = crate::d3dim::bridge::UPLOADS.load(std::sync::atomic::Ordering::Relaxed);
            assert_eq!(after, before, "a read-only lock re-uploaded the Z-buffer");
            IDirect3DDevice2::Release(ctx, dev);
        },
    );
}

/// Review of ddz-fixes: the GPU's stencil (Clear2 D3DCLEAR_STENCIL 0x5a) survives a write
/// lock of the depth: the upload writes depth only, so a draw with the stencil test EQUAL 0x5a
/// still passes at the written pixel (the guest copy's stencil bits there are 0).
#[test]
fn stencil_survives_a_depth_write_lock() {
    in_own_process(
        concat!(module_path!(), "::stencil_survives_a_depth_write_lock"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let z = z_surface(ctx, dd, 32, 0xffff_ff00, 0xff);
            let (dev, rt, vp) = bridge_device(ctx, dd, Some(z));
            for (i, v) in [0u32, 0, 64, 64].iter().enumerate() {
                w32(ctx, RECT + 4 * i as u32, *v);
            }
            // D3DCLEAR_TARGET | D3DCLEAR_ZBUFFER | D3DCLEAR_STENCIL: black, 1.0, 0x5a.
            let hr = IDirect3DViewport3::Clear2(ctx, vp, 1, RECT, 7, 0, 1.0f32.to_bits(), 0x5a);
            assert_eq!(hr, 0);
            // Depth 0 written at (5, 5) with stencil bits 0.
            z_px(ctx, z, 5, 5, 4, Some(0));
            let stencil_note = || {
                crate::faked::snapshot()
                    .iter()
                    .filter(|(_, area, what, _)| {
                        *area == "d3dim" && what.contains("stencil written by the CPU")
                    })
                    .map(|e| e.3)
                    .sum::<u64>()
            };
            let notes = stencil_note();
            IDirect3DDevice2::SetRenderState(ctx, dev, 7, 0); // ZENABLE off
            IDirect3DDevice2::SetRenderState(ctx, dev, 52, 1); // STENCILENABLE
            IDirect3DDevice2::SetRenderState(ctx, dev, 56, 3); // STENCILFUNC EQUAL
            IDirect3DDevice2::SetRenderState(ctx, dev, 57, 0x5a); // STENCILREF
            IDirect3DDevice2::SetRenderState(ctx, dev, 58, 0xff); // STENCILMASK
            draw(ctx, dev);
            // The CPU's zero stencil over the GPU's 0x5a isn't uploaded: logged as faked.
            assert!(
                stencil_note() > notes,
                "no faked line for the zero CPU stencil"
            );
            fill(ctx, DESC, 108, 0);
            w32(ctx, DESC, 108);
            assert_eq!(
                IDirectDrawSurface::Lock(ctx, rt, 0, DESC, 0x11, 0) as u32,
                0
            );
            let (pitch, bits, bpp) = (
                r32(ctx, DESC + 16),
                r32(ctx, DESC + 36),
                r32(ctx, DESC + 84),
            );
            let at = bits + 5 * pitch + (bpp / 8) * 5;
            let px = if bpp == 16 {
                u32::from(ctx.memory.read::<u16>(at))
            } else {
                ctx.memory.read::<u32>(at) & 0xff_ffff
            };
            IDirectDrawSurface::Unlock(ctx, rt, 0);
            assert_ne!(
                px, 0,
                "the stencil test failed at (5, 5): the GPU stencil was overwritten"
            );
            // And the depth went up: the CPU's 0 reads back.
            assert_eq!(z_px(ctx, z, 5, 5, 4, None) & 0xffff_ff00, 0);
            IDirect3DDevice2::Release(ctx, dev);
        },
    );
}

/// A CPU-written 24-bit depth goes up exactly through the stencil-keeping upload (draw_depth),
/// 0xffffff (the far plane, what a clear to 1.0 leaves) and the values just under it included:
/// after a draw elsewhere each reads back as written. Expected values: the values written (a
/// D3DFMT_D24S8 Z-buffer holds the 24 bits it is given).
#[test]
fn cpu_written_depth_goes_up_exactly() {
    in_own_process(
        concat!(module_path!(), "::cpu_written_depth_goes_up_exactly"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let z = z_surface(ctx, dd, 32, 0xffff_ff00, 0xff);
            let (dev, _vp) = device_on(ctx, dd, z);
            const VALUES: [u32; 10] = [
                0xff_ffff, 0xff_fffe, 0xff_fffd, 0xff_fff0, 0xc0_0001, 0x80_0001, 0x80_0000,
                0x7f_ffff, 0x12_3456, 0x00_0001,
            ];
            for (i, v) in VALUES.iter().enumerate() {
                z_px(ctx, z, 50 + i as u32, 50, 4, Some(v << 8 | 0x5a));
            }
            draw(ctx, dev);
            let got: Vec<u32> = (0..VALUES.len())
                .map(|i| z_px(ctx, z, 50 + i as u32, 50, 4, None) >> 8)
                .collect();
            assert_eq!(got, VALUES.to_vec());
            IDirect3DDevice2::Release(ctx, dev);
        },
    );
}
