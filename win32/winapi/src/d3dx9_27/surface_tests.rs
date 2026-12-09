// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// Case tables taken from Wine's tests, row for row (test_color_key and others).
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/tests/surface.c:
//   Copyright 2009 Tony Wasserka
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).

//! D3DXLoadSurfaceFromMemory and D3DXSaveSurfaceToFileA against Wine's conformance checks
//! (dlls/d3dx9_36/tests/surface.c: test_D3DXLoadSurface's argument and DXT checks,
//! test_format_conversion, test_color_key, test_D3DXSaveSurfaceToFileInMemory,
//! test_D3DXSaveSurfaceToFile), on d3d9 surfaces in guest memory. Each test runs in a process
//! of its own (d3d9's and kernel32's global state).

use super::surface::save_surface;
use super::surface_test_data::*;
use super::*;
use crate::d3d9::{self, IDirect3DSurface9};
use crate::test_util::{context, in_own_process};
use runtime::Context;

const SRC: u32 = 0x2000;
const RECT: u32 = 0x3000;
const DRECT: u32 = 0x3010;
const LOCKED: u32 = 0x3020;
const NAME: u32 = 0x3100;
const PAL: u32 = 0x4000;

const D3DFMT_R8G8B8: u32 = 20;
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DFMT_X8R8G8B8: u32 = 22;
const D3DFMT_R5G6B5: u32 = 23;
const D3DFMT_A1R5G5B5: u32 = 25;
const D3DFMT_A4R4G4B4: u32 = 26;
const D3DFMT_R3G3B2: u32 = 27;
const D3DFMT_A8B8G8R8: u32 = 32;
const D3DFMT_G16R16: u32 = 34;
const D3DFMT_A16B16G16R16: u32 = 36;
const D3DFMT_A8P8: u32 = 40;
const D3DFMT_P8: u32 = 41;
const D3DFMT_A4L4: u32 = 52;
const D3DFMT_V8U8: u32 = 60;
const D3DFMT_Q8W8V8U8: u32 = 63;
const D3DFMT_V16U16: u32 = 64;
const D3DFMT_D24S8: u32 = 77;
const D3DFMT_Q16W16V16U16: u32 = 110;
const D3DFMT_R32F: u32 = 114;
const D3DFMT_A32B32G32R32F: u32 = 116;
const D3DFMT_DXT5: u32 = u32::from_le_bytes(*b"DXT5");
const NONE: u32 = 1;
const POINT: u32 = 2;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    ctx
}

/// A surface of `w` x `h` `format` (managed pool) at handle `id`.
fn surface(id: u32, w: u32, h: u32, format: u32) -> u32 {
    d3d9::lock()
        .objects
        .insert(id, d3d9::surface(w, h, format, 0, 1, 0));
    id
}

/// The surface's rows, `row_bytes` each.
fn rows(ctx: &mut Context, surf: u32, row_bytes: usize, h: u32) -> Vec<Vec<u8>> {
    assert_eq!(
        IDirect3DSurface9::LockRect(ctx, surf, LOCKED, 0, 0x10),
        S_OK
    );
    let [pitch, bits]: [u32; 2] = ctx.memory.read(LOCKED);
    let out = (0..h)
        .map(|y| {
            crate::guest::bytes(
                &ctx.memory,
                bits.wrapping_add(y.wrapping_mul(pitch)),
                row_bytes,
            )
            .map(<[u8]>::to_vec)
            .unwrap_or_default()
        })
        .collect();
    IDirect3DSurface9::UnlockRect(ctx, surf);
    out
}

#[allow(clippy::too_many_arguments)]
fn load(
    ctx: &mut Context,
    surf: u32,
    dst_rect: Option<[i32; 4]>,
    data: &[u8],
    format: u32,
    pitch: u32,
    palette: Option<&[[u8; 4]; 256]>,
    rect: Option<[i32; 4]>,
    filter: u32,
    ck: u32,
) -> u32 {
    assert!(crate::guest::write_bytes(&mut ctx.memory, SRC, data));
    let pal = match palette {
        Some(p) => {
            let bytes: Vec<u8> = p.iter().flatten().copied().collect();
            assert!(crate::guest::write_bytes(&mut ctx.memory, PAL, &bytes));
            PAL
        }
        None => 0,
    };
    let rect_ptr = match rect {
        Some(r) => {
            ctx.memory.write(RECT, r);
            RECT
        }
        None => 0,
    };
    let drect = match dst_rect {
        Some(r) => {
            ctx.memory.write(DRECT, r);
            DRECT
        }
        None => 0,
    };
    D3DXLoadSurfaceFromMemory(
        ctx, surf, 0, drect, SRC, format, pitch, pal, rect_ptr, filter, ck,
    )
}

// provenance: wine-data dlls/d3dx9_36/tests/surface.c test_D3DXLoadSurface D3DXLoadSurfaceFromMemory checks (lines 2495-3860) (LGPL-2.1-or-later)
/// test_D3DXLoadSurface's D3DXLoadSurfaceFromMemory argument checks, on a 256x256 A8R8G8B8.
#[test]
fn load_arguments() {
    in_own_process(concat!(module_path!(), "::load_arguments"), || {
        let mut ctx = setup();
        let surf = surface(0x9000_0001, 4, 4, D3DFMT_A8R8G8B8);
        let px = [0u8; 16];
        let r = Some([0, 0, 2, 2]);
        let l = |ctx: &mut Context, d: Option<[i32; 4]>, fmt: u32, pitch: u32, f: u32| {
            load(ctx, surf, d, &px, fmt, pitch, None, r, f, 0)
        };
        assert_eq!(l(&mut ctx, None, D3DFMT_A8R8G8B8, 8, NONE), S_OK);
        assert_eq!(l(&mut ctx, None, D3DFMT_A8R8G8B8, 0, NONE), S_OK);
        ctx.memory.write(RECT, [0i32, 0, 2, 2]);
        assert_eq!(
            D3DXLoadSurfaceFromMemory(
                &mut ctx,
                surf,
                0,
                0,
                0,
                D3DFMT_A8R8G8B8,
                8,
                0,
                RECT,
                D3DX_DEFAULT,
                0
            ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXLoadSurfaceFromMemory(
                &mut ctx,
                0,
                0,
                0,
                SRC,
                D3DFMT_A8R8G8B8,
                8,
                0,
                RECT,
                D3DX_DEFAULT,
                0
            ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXLoadSurfaceFromMemory(
                &mut ctx,
                surf,
                0,
                0,
                SRC,
                D3DFMT_A8R8G8B8,
                8,
                0,
                0,
                D3DX_DEFAULT,
                0
            ),
            D3DERR_INVALIDCALL
        );
        assert_eq!(l(&mut ctx, None, 0, 8, D3DX_DEFAULT), E_FAIL);
        for bad in [[-1, -1, 1, 1], [3, 3, 5, 5], [1, 1, 0, 0], [5, 5, 5, 5]] {
            assert_eq!(
                l(&mut ctx, Some(bad), D3DFMT_A8R8G8B8, 8, NONE),
                D3DERR_INVALIDCALL,
                "{bad:?}"
            );
        }
        assert_eq!(
            l(&mut ctx, Some([1, 2, 1, 2]), D3DFMT_A8R8G8B8, 8, NONE),
            S_OK
        );
        // Invalid filters (d3dx_validate_filter), an empty source rect, unknown formats.
        for f in [0, 6, 7, 0x8, 0x8000_0001] {
            assert_eq!(
                l(&mut ctx, None, D3DFMT_A8R8G8B8, 8, f),
                D3DERR_INVALIDCALL,
                "{f:#x}"
            );
        }
        assert_eq!(
            load(
                &mut ctx,
                surf,
                None,
                &px,
                D3DFMT_A8R8G8B8,
                8,
                None,
                Some([1, 0, 1, 2]),
                NONE,
                0
            ),
            E_FAIL
        );
        assert_eq!(l(&mut ctx, None, D3DFMT_D24S8, 8, NONE), E_NOTIMPL);
        let ds = surface(0x9000_0002, 4, 4, D3DFMT_D24S8);
        assert_eq!(
            load(
                &mut ctx,
                ds,
                None,
                &px,
                D3DFMT_A8R8G8B8,
                8,
                None,
                r,
                NONE,
                0
            ),
            E_NOTIMPL
        );
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/surface.c test_format_conversion (lines 1143-1220) (LGPL-2.1-or-later)
/// test_format_conversion: 2x2 sources into the destination format, compared byte for byte.
#[test]
fn format_conversion() {
    in_own_process(concat!(module_path!(), "::format_conversion"), || {
        let mut ctx = setup();
        let cases: [(u32, &[u8], u32, &[u8], u32, u32, bool); 7] = [
            (
                D3DFMT_P8,
                P8_2_2,
                D3DFMT_A8R8G8B8,
                P8_2_2_EXPECTED,
                1,
                4,
                true,
            ),
            (
                D3DFMT_A16B16G16R16,
                A16B16G16R16_2_2,
                D3DFMT_A32B32G32R32F,
                A16B16G16R16_2_2_EXPECTED,
                8,
                16,
                false,
            ),
            (
                D3DFMT_V16U16,
                V16U16_2_2,
                D3DFMT_G16R16,
                V16U16_2_2_EXPECTED,
                4,
                4,
                false,
            ),
            (
                D3DFMT_V16U16,
                V16U16_2_2,
                D3DFMT_A32B32G32R32F,
                V16U16_2_2_EXPECTED2,
                4,
                16,
                false,
            ),
            (
                D3DFMT_V8U8,
                V8U8_2_2,
                D3DFMT_A32B32G32R32F,
                V8U8_2_2_EXPECTED,
                2,
                16,
                false,
            ),
            (
                D3DFMT_Q16W16V16U16,
                Q16W16V16U16_2_2,
                D3DFMT_A32B32G32R32F,
                Q16W16V16U16_2_2_EXPECTED,
                8,
                16,
                false,
            ),
            (
                D3DFMT_A8P8,
                A8P8_2_2,
                D3DFMT_A8R8G8B8,
                A8P8_2_2_EXPECTED,
                2,
                4,
                true,
            ),
        ];
        for (i, (sf, src, df, want, sbpp, dbpp, pal)) in cases.into_iter().enumerate() {
            let surf = surface(0x9000_0010 + i as u32, 2, 2, df);
            let hr = load(
                &mut ctx,
                surf,
                None,
                src,
                sf,
                sbpp * 2,
                pal.then_some(&TEST_PALETTE),
                Some([0, 0, 2, 2]),
                NONE,
                0,
            );
            assert_eq!(hr, S_OK, "case {i}");
            let got: Vec<u8> = rows(&mut ctx, surf, (dbpp * 2) as usize, 2).concat();
            assert_eq!(got, want, "case {i}");
        }
    });
}

// provenance: wine-port dlls/d3dx9_36/tests/surface.c compare_color_4bpp (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine's compare_color_4bpp: each byte within `max_diff`.
fn colors_match(got: &[u8], want: &[u8], max_diff: u8) -> bool {
    got.len() == want.len()
        && got
            .iter()
            .zip(want)
            .all(|(g, w)| g.abs_diff(*w) <= max_diff)
}

// provenance: wine-data dlls/d3dx9_36/tests/surface.c [test_color_key] (LGPL-2.1-or-later)
/// test_color_key: 4x4 sources keyed into A8R8G8B8 (the DXT4 cases Wine marks todo are left
/// out: Wine itself fails them).
#[test]
fn color_key() {
    in_own_process(concat!(module_path!(), "::color_key"), || {
        let mut ctx = setup();
        let mut pal = TEST_PALETTE;
        let p0 = pal.get(0xf0).copied().unwrap_or_default();
        for e in pal.iter_mut().skip(0xf1) {
            *e = p0;
        }
        let surf = surface(0x9000_0020, 4, 4, D3DFMT_A8R8G8B8);
        let cases: [(u32, &[u8], &[u8], u32, u32, u8); 17] = [
            (
                D3DFMT_R8G8B8,
                R8G8B8_4_4,
                R8G8B8_4_4_EXPECTED,
                0x0000_8080,
                3,
                0,
            ),
            (
                D3DFMT_R8G8B8,
                R8G8B8_4_4,
                R8G8B8_4_4_EXPECTED,
                0xff00_8080,
                3,
                0,
            ),
            (D3DFMT_P8, P8_4_4, P8_4_4_EXPECTED, 0xf0c0_c000, 1, 0),
            (D3DFMT_A8P8, A8P8_4_4, A8P8_4_4_EXPECTED, 0x10c0_c000, 2, 0),
            (
                D3DFMT_A32B32G32R32F,
                A32R32G32B32_4_4,
                A32R32G32B32_4_4_EXPECTED,
                0xffff_0000,
                16,
                0,
            ),
            (D3DFMT_R32F, R32_4_4, R32_4_4_EXPECTED, 0xffff_3080, 4, 0),
            (
                D3DFMT_Q8W8V8U8,
                Q8W8V8U8_4_4,
                Q8W8V8U8_4_4_EXPECTED,
                0xb87f_80a8,
                4,
                0,
            ),
            (
                D3DFMT_A8R8G8B8,
                A8R8G8B8_4_4,
                A8R8G8B8_4_4_EXPECTED,
                0x8000_ff00,
                4,
                0,
            ),
            (
                D3DFMT_A8R8G8B8,
                A8R8G8B8_4_4,
                A8R8G8B8_4_4,
                0x0000_ff00,
                4,
                0,
            ),
            (
                D3DFMT_A4R4G4B4,
                A4R4G4B4_4_4,
                A4R4G4B4_4_4_EXPECTED,
                0x8000_9000,
                2,
                0,
            ),
            (
                D3DFMT_A4R4G4B4,
                A4R4G4B4_4_4,
                A4R4G4B4_4_4_EXPECTED2,
                0x0000_f7ff,
                2,
                0,
            ),
            (D3DFMT_A4L4, A4L4_4_4, A4L4_4_4_EXPECTED, 0x8881_8283, 1, 0),
            (D3DFMT_A4L4, A4L4_4_4, A4L4_4_4_EXPECTED2, 0x8881_8200, 1, 0),
            (
                D3DFMT_A1R5G5B5,
                A1R5G5B5_4_4,
                A1R5G5B5_4_4_EXPECTED,
                0x80a1_a8a4,
                2,
                1,
            ),
            (
                D3DFMT_R5G6B5,
                R5G6B5_4_4,
                R5G6B5_4_4_EXPECTED,
                0x81a1_a0a8,
                2,
                1,
            ),
            (
                D3DFMT_R3G3B2,
                R3G3B2_4_4,
                R3G3B2_4_4_EXPECTED,
                0x81a4_c8bf,
                1,
                0,
            ),
            // Wine's 32-bit d3dx9 ignores the key on a compressed source (expected_dst_data_32).
            (
                D3DFMT_DXT5,
                DXT5_4_4,
                DXT5_4_4_EXPECTED_NO_CK,
                0xffff_0000,
                0,
                0,
            ),
        ];
        for (i, (fmt, src, want, key, bpp, max_diff)) in cases.into_iter().enumerate() {
            let pitch = if fmt == D3DFMT_DXT5 { 16 } else { bpp * 4 };
            let hr = load(
                &mut ctx,
                surf,
                None,
                src,
                fmt,
                pitch,
                Some(&pal),
                Some([0, 0, 4, 4]),
                NONE,
                key,
            );
            assert_eq!(hr, S_OK, "case {i}");
            let got = rows(&mut ctx, surf, 16, 4).concat();
            assert!(colors_match(&got, want, max_diff), "case {i}: {got:02x?}");
        }
    });
}

// provenance-begin: wine-data dlls/d3dx9_36/tests/surface.c test_D3DXLoadSurface DXT5 misalignment checks and get_surface_decompressed_readback (LGPL-2.1-or-later)
/// An A8R8G8B8 pixel of a DXT5 8x8 surface, decoded through D3DXLoadSurfaceFromMemory (as
/// Wine's get_surface_decompressed_readback does with D3DXLoadSurfaceFromSurface).
fn dxt_pixels(ctx: &mut Context, dxt: u32) -> Vec<u32> {
    let blocks = rows(ctx, dxt, 32, 2).concat();
    let out = surface(0x9000_00ff, 8, 8, D3DFMT_A8R8G8B8);
    let hr = load(
        ctx,
        out,
        None,
        &blocks,
        D3DFMT_DXT5,
        32,
        None,
        Some([0, 0, 8, 8]),
        NONE,
        0,
    );
    assert_eq!(hr, S_OK);
    rows(ctx, out, 32, 8)
        .concat()
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// test_D3DXLoadSurface's DXT5 misalignment checks: blocks kept outside a destination rect that
/// covers blocks in part, and a source rect that isn't block aligned.
#[test]
fn dxt5_misaligned() {
    in_own_process(concat!(module_path!(), "::dxt5_misaligned"), || {
        let mut ctx = setup();
        let s = surface(0x9000_0030, 8, 8, D3DFMT_DXT5);
        let at = |p: &[u32], x: usize, y: usize| p.get(y * 8 + x).copied().unwrap_or(0);
        assert_eq!(
            load(
                &mut ctx,
                s,
                None,
                DXT5_8_8,
                D3DFMT_DXT5,
                32,
                None,
                Some([0, 0, 8, 8]),
                NONE,
                0
            ),
            S_OK
        );
        let p = dxt_pixels(&mut ctx, s);
        for (x, y, c) in [
            (0, 0, 0xff0000ff),
            (3, 3, 0xff0000ff),
            (7, 0, 0xff00ff00),
            (4, 3, 0xff00ff00),
            (3, 4, 0xffff0000),
            (0, 7, 0xffff0000),
            (4, 4, 0xff000000),
            (7, 7, 0xff000000),
        ] {
            assert_eq!(at(&p, x, y), c, "({x},{y})");
        }
        assert_eq!(
            load(
                &mut ctx,
                s,
                Some([2, 2, 6, 6]),
                DXT5_8_8,
                D3DFMT_DXT5,
                32,
                None,
                Some([4, 4, 8, 8]),
                NONE,
                0
            ),
            S_OK
        );
        let p = dxt_pixels(&mut ctx, s);
        for (x, y, c) in [
            (0, 0, 0xff0000ff),
            (3, 3, 0xff000000),
            (7, 0, 0xff00ff00),
            (4, 3, 0xff000000),
            (3, 4, 0xff000000),
            (0, 7, 0xffff0000),
            (4, 4, 0xff000000),
            (7, 7, 0xff000000),
        ] {
            assert_eq!(at(&p, x, y), c, "({x},{y})");
        }
        assert_eq!(
            load(
                &mut ctx,
                s,
                Some([4, 0, 6, 2]),
                DXT5_8_8,
                D3DFMT_DXT5,
                32,
                None,
                Some([4, 0, 6, 2]),
                NONE,
                0
            ),
            S_OK
        );
        let p = dxt_pixels(&mut ctx, s);
        assert_eq!(at(&p, 4, 0), 0xff00ff00);
        assert_eq!(at(&p, 4, 3), 0xff000000);

        // A8B8G8R8 into two DXT5 blocks of a 32x16 surface: identical blocks (test_D3DXLoadSurface).
        let big = surface(0x9000_0031, 32, 16, D3DFMT_DXT5);
        let fill = [0x40u8; 4 * 8 * 4];
        assert_eq!(
            load(
                &mut ctx,
                big,
                Some([0, 0, 4, 8]),
                &fill,
                D3DFMT_A8B8G8R8,
                16,
                None,
                Some([0, 0, 4, 8]),
                NONE,
                0
            ),
            S_OK
        );
        let r = rows(&mut ctx, big, 16, 2);
        assert_eq!(r.first(), r.get(1));
        // A rect larger than a block but not a multiple of it, with a point filter.
        let tall = surface(0x9000_0032, 4, 8, D3DFMT_DXT5);
        assert_eq!(
            load(
                &mut ctx,
                tall,
                Some([0, 0, 4, 6]),
                DXT5_8_8,
                D3DFMT_DXT5,
                16,
                None,
                Some([0, 0, 4, 6]),
                POINT,
                0
            ),
            S_OK
        );
    });
}
// provenance-end

// provenance: wine-data dlls/d3dx9_36/stb_dxt.h (Wine's tweak); expected values derived from the encoder (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// stb_dxt's constant-colour path and the alpha block, as Wine encodes them.
#[test]
fn dxt_encode_blocks() {
    let block: super::dxt::Block = [[0x40, 0x40, 0x40, 0x40]; 16];
    // A constant block: OMatch endpoints, every index 2 (2/3 max + 1/3 min), decoding back to
    // within one step of the colour.
    let enc = super::dxt::encode(1, &block);
    assert_eq!(enc.get(4..), Some(&[0xaa; 4][..]));
    for p in super::dxt::decode(1, &enc) {
        assert!(
            p[0].abs_diff(0x40) <= 2 && p[1].abs_diff(0x40) <= 1,
            "{p:?}"
        );
    }
    // Wine's tweak: equal alpha endpoints, zero indices.
    assert_eq!(
        super::dxt::compress_alpha_block([0x40; 16]),
        [0x40, 0x40, 0, 0, 0, 0, 0, 0]
    );
    // DXT3: the high nibbles of the alphas, then the colour block.
    let e = super::dxt::encode(3, &block);
    assert_eq!(e.get(..8), Some(&[0x44u8; 8][..]));
    // Round trip of a two-colour block through bc1.
    let mut two: super::dxt::Block = [[0, 0, 0, 0xff]; 16];
    for p in two.iter_mut().skip(8) {
        *p = [0xff, 0xff, 0xff, 0xff];
    }
    let enc = super::dxt::encode(1, &two);
    assert_eq!(super::dxt::decode(1, &enc), two);
}

// provenance-begin: wine-data dlls/d3dx9_36/tests/surface.c test_D3DXSaveSurfaceToFileInMemory tmp_pixdata_4_4 (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// tmp_pixdata_4_4 of test_D3DXSaveSurfaceToFileInMemory into a 4x4 A8R8G8B8.
fn saved_fixture(ctx: &mut Context) -> u32 {
    let px: [u32; 16] = [
        0xff000000, 0xff000000, 0xff000000, 0xff000000, 0x00ff0040, 0x00ff0040, 0x00ff0040,
        0x00ff0040, 0x0000ff80, 0x0000ff80, 0x0000ff80, 0x0000ff80, 0x000000c0, 0x000000c0,
        0x000000c0, 0x000000c0,
    ];
    let bytes: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
    let s = surface(0x9000_0040, 4, 4, D3DFMT_A8R8G8B8);
    assert_eq!(
        load(
            ctx,
            s,
            None,
            &bytes,
            D3DFMT_A8R8G8B8,
            16,
            None,
            Some([0, 0, 4, 4]),
            NONE,
            0
        ),
        S_OK
    );
    s
}

fn word(b: &[u8], i: usize) -> u32 {
    b.get(i * 4..i * 4 + 4)
        .map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
}

fn save(ctx: &mut Context, fmt: u32, s: u32, rect: Option<[i32; 4]>) -> Result<Vec<u8>, u32> {
    let r = match rect {
        Some(r) => {
            ctx.memory.write(RECT, r);
            RECT
        }
        None => 0,
    };
    save_surface(ctx, fmt, s, 0, r)
}
// provenance-end

// provenance: wine-data dlls/d3dx9_36/tests/surface.c test_D3DXSaveSurfaceToFileInMemory (lines 4891-5076) (LGPL-2.1-or-later)
/// test_D3DXSaveSurfaceToFileInMemory: DDS headers for each rect (flags, height, width, the
/// A8R8G8B8 pixel format, caps) and its pixels; TGA headers; DIB saved as BMP.
#[test]
fn save_in_memory() {
    in_own_process(concat!(module_path!(), "::save_in_memory"), || {
        let mut ctx = setup();
        let s = saved_fixture(&mut ctx);
        assert_eq!(
            save(&mut ctx, 0, s, Some([0, 0, 0, 0])).map(|b| b.len()),
            Ok(64)
        );
        for (rect, h, w) in [
            (Some([0, 0, 0, 0]), 0, 0),
            (Some([0, 0, 0, 2]), 2, 0),
            (Some([0, 0, 2, 0]), 0, 2),
            (Some([2, 2, 4, 4]), 2, 2),
            (None, 4, 4),
        ] {
            let dds = save(&mut ctx, 4, s, rect).unwrap_or_default();
            assert_eq!(word(&dds, 0), u32::from_le_bytes(*b"DDS "));
            assert_eq!(word(&dds, 1), 124);
            assert_eq!(word(&dds, 2), 0x1007, "flags {rect:?}");
            assert_eq!((word(&dds, 3), word(&dds, 4)), (h, w), "{rect:?}");
            assert_eq!(
                (19..27).map(|i| word(&dds, i)).collect::<Vec<_>>(),
                [
                    32, 0x41, 0, 32, 0x00ff0000, 0x0000ff00, 0x000000ff, 0xff000000
                ]
            );
            assert_eq!(word(&dds, 27), 0x1002, "caps");
            assert_eq!(dds.len(), 128 + (w * h * 4) as usize);
            if rect == Some([2, 2, 4, 4]) {
                let px: Vec<u32> = (32..36).map(|i| word(&dds, i)).collect();
                assert_eq!(px, [0x0000ff80, 0x0000ff80, 0x000000c0, 0x000000c0]);
            }
        }
        let tga = save(&mut ctx, 2, s, None).unwrap_or_default();
        assert_eq!(tga.len(), 18 + 64);
        assert_eq!(tga.get(2), Some(&2));
        assert_eq!(tga.get(12..18), Some(&[4u8, 0, 4, 0, 32, 0x28][..]));
        let tga = save(&mut ctx, 2, s, Some([0, 0, 0, 0])).unwrap_or_default();
        assert_eq!(tga.len(), 18);
        assert_eq!(tga.get(12..18), Some(&[0u8, 0, 0, 0, 32, 0x28][..]));
        let dib = save(&mut ctx, 6, s, None);
        let bmp = save(&mut ctx, 0, s, None);
        assert_eq!(dib, bmp);
        let bmp = bmp.unwrap_or_default();
        assert_eq!(bmp.get(..2), Some(&b"BM"[..]));
        // 32bpp BI_RGB (A8R8G8B8 saved as X8R8G8B8), bottom-up rows.
        assert_eq!(bmp.get(28..30), Some(&[32u8, 0][..]));
        assert_eq!(bmp.get(30..34), Some(&[0u8; 4][..]), "BI_RGB");
        let first_row = bmp
            .get(54..58)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
        assert_eq!(first_row, Some(0x000000c0));

        // Wine's errors.
        assert_eq!(save(&mut ctx, 5, s, None), Err(E_NOTIMPL)); // PPM
        assert_eq!(save(&mut ctx, 7, s, None), Err(E_NOTIMPL)); // HDR
        assert_eq!(save(&mut ctx, 8, s, None), Err(E_NOTIMPL)); // PFM
        assert_eq!(save(&mut ctx, 9, s, None), Err(D3DERR_INVALIDCALL));
        assert_eq!(save(&mut ctx, 0, 0, None), Err(D3DERR_INVALIDCALL));
        assert_eq!(
            save(&mut ctx, 4, s, Some([0, 0, 5, 4])),
            Err(D3DERR_INVALIDCALL)
        );
        assert_eq!(save(&mut ctx, 1, s, None), Err(D3DERR_INVALIDCALL)); // JPG: faked
        let p8 = surface(0x9000_0041, 2, 2, D3DFMT_P8);
        assert_eq!(save(&mut ctx, 4, p8, None), Err(E_NOTIMPL)); // no palette
    });
}

/// A PNG's IDAT (stored deflate blocks) inflated.
fn png_pixels(png: &[u8]) -> Vec<u8> {
    let mut at = 8usize;
    let mut z = Vec::new();
    while let Some(len) = png.get(at..at + 4) {
        let n = u32::from_be_bytes([len[0], len[1], len[2], len[3]]) as usize;
        if png.get(at + 4..at + 8) == Some(b"IDAT") {
            z.extend_from_slice(png.get(at + 8..at + 8 + n).unwrap_or_default());
        }
        at += 12 + n;
    }
    let mut out = Vec::new();
    let mut i = 2;
    while let Some(&hdr) = z.get(i) {
        let n = z
            .get(i + 1..i + 3)
            .map_or(0, |b| u16::from_le_bytes([b[0], b[1]])) as usize;
        out.extend_from_slice(z.get(i + 5..i + 5 + n).unwrap_or_default());
        i += 5 + n;
        if hdr & 1 != 0 {
            break;
        }
    }
    out
}

/// PNG: RGBA rows with filter 0, the IHDR of an 8-bit RGBA image; R8G8B8 as RGB.
#[test]
fn save_png() {
    in_own_process(concat!(module_path!(), "::save_png"), || {
        let mut ctx = setup();
        let s = saved_fixture(&mut ctx);
        let png = save(&mut ctx, 3, s, Some([0, 1, 2, 2])).unwrap_or_default();
        assert_eq!(
            png.get(..8),
            Some(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a][..])
        );
        assert_eq!(png.get(12..16), Some(&b"IHDR"[..]));
        assert_eq!(
            png.get(16..29),
            Some(&[0, 0, 0, 2, 0, 0, 0, 1, 8, 6, 0, 0, 0][..])
        );
        assert_eq!(png_pixels(&png), [0, 0xff, 0, 0x40, 0, 0xff, 0, 0x40, 0]);
        let rgb = surface(0x9000_0042, 2, 2, D3DFMT_R8G8B8);
        let px = [0xffu8, 0, 0, 0, 0xff, 0, 0, 0, 0xff, 0, 0, 0xff];
        assert_eq!(
            load(
                &mut ctx,
                rgb,
                None,
                &px,
                D3DFMT_R8G8B8,
                6,
                None,
                Some([0, 0, 2, 2]),
                NONE,
                0
            ),
            S_OK
        );
        let png = save(&mut ctx, 3, rgb, None).unwrap_or_default();
        assert_eq!(png.get(24..26), Some(&[8u8, 2][..]));
        assert_eq!(
            png_pixels(&png),
            [0, 0, 0, 0xff, 0, 0xff, 0, 0, 0xff, 0, 0, 0xff, 0, 0]
        );
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/surface.c test_D3DXSaveSurfaceToFile (lines 5078-5203) (LGPL-2.1-or-later)
/// test_D3DXSaveSurfaceToFile: a 2x2 R8G8B8 saved as BMP (24bpp, rows padded to 8 bytes,
/// bottom-up); a NULL name is D3DERR_INVALIDCALL.
#[test]
fn save_to_file() {
    in_own_process(concat!(module_path!(), "::save_to_file"), || {
        let mut ctx = setup();
        let s = surface(0x9000_0050, 2, 2, D3DFMT_R8G8B8);
        let px = [0xffu8, 0, 0, 0, 0xff, 0, 0, 0, 0xff, 0, 0, 0xff];
        assert_eq!(
            load(
                &mut ctx,
                s,
                None,
                &px,
                D3DFMT_R8G8B8,
                6,
                None,
                Some([0, 0, 2, 2]),
                NONE,
                0
            ),
            S_OK
        );
        assert_eq!(
            D3DXSaveSurfaceToFileA(&mut ctx, 0, 0, s, 0, 0),
            D3DERR_INVALIDCALL
        );
        // A relative name, from a temporary current directory (this test's own process).
        let dir = std::env::temp_dir();
        assert!(std::env::set_current_dir(&dir).is_ok());
        let file_name = format!("theseus-d3dx9-save-{}.bmp", std::process::id());
        let path = dir.join(&file_name);
        let name = format!("{file_name}\0");
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            NAME,
            name.as_bytes()
        ));
        assert_eq!(D3DXSaveSurfaceToFileA(&mut ctx, NAME, 0, s, 0, 0), S_OK);
        let file = std::fs::read(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        assert_eq!(file.len(), 54 + 16);
        assert_eq!(file.get(28..30), Some(&[24u8, 0][..]));
        assert_eq!(
            file.get(54..),
            Some(&[0, 0, 0xff, 0, 0, 0xff, 0, 0, 0xff, 0, 0, 0, 0xff, 0, 0, 0][..])
        );
        // X8R8G8B8 round trip of a sub-rect.
        let x = surface(0x9000_0051, 2, 2, D3DFMT_X8R8G8B8);
        assert_eq!(
            load(
                &mut ctx,
                x,
                None,
                &px,
                D3DFMT_R8G8B8,
                6,
                None,
                Some([0, 0, 2, 2]),
                NONE,
                0
            ),
            S_OK
        );
        let r = rows(&mut ctx, x, 8, 2).concat();
        assert_eq!(
            r,
            [0xff, 0, 0, 0, 0, 0xff, 0, 0, 0, 0, 0xff, 0, 0, 0, 0xff, 0]
        );
    });
}
