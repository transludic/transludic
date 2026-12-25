// SPDX-License-Identifier: Apache-2.0
// FILTERS is Wine's test_filter_values data; the rest is this project's. See NOTICE and
// doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/tests/texture.c:
//   Copyright 2009 Tony Wasserka
//   Copyright 2010 Owen Rudge for CodeWeavers
//   Copyright 2010 Matteo Bruni for CodeWeavers

//! The texture exports against Wine's checks (dlls/d3dx9_36/tests/texture.c
//! test_D3DXCheckTextureRequirements, test_D3DXFilterTexture, test_D3DXFillTexture,
//! test_D3DXCreate*TextureFromFileInMemory*, test_D3DXSaveTextureToFileInMemory; volume.c
//! test_D3DXLoadVolumeFromFileInMemory; core.c test_ID3DXBuffer), with Wine's images, and
//! bfme2/supcom-style DDS cube and volume maps (mip chains, DXT faces).

use super::image::D3DXERR_INVALIDDATA;
use super::image_test_data::*;
use super::image_tests::{FILE, big_context, put};
use super::texture::{check_texture_requirements, make_pow2, save_texture};
use super::*;
use crate::d3d9::{self, IDirect3DDevice9};
use crate::test_util::in_own_process;
use runtime::Context;

/// Any non-NULL device: winapi's d3d9 methods don't look at it.
const DEV: u32 = 0x77;
const OUT: u32 = 0x3000;
const INFO: u32 = 0x3010;
const BOX: u32 = 0x3040;
const NAME: u32 = 0x3100;
const D3DFMT_R8G8B8: u32 = 20;
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DFMT_X8R8G8B8: u32 = 22;
const D3DFMT_L8: u32 = 50;
const DXT1: u32 = u32::from_le_bytes(*b"DXT1");
const DXT3: u32 = u32::from_le_bytes(*b"DXT3");
const DXT5: u32 = u32::from_le_bytes(*b"DXT5");
const MANAGED: u32 = 1;
const SYSTEMMEM: u32 = 2;
const D3DX_DEFAULT_NONPOW2: u32 = 0xffff_fffe;
const D3DX_FROM_FILE: u32 = 0xffff_fffd;

// provenance: wine-data dlls/d3dx9_36/tests/texture.c [test_filter_values]
/// test_filter_values: (filter, D3DXFilterTexture and the loads' answer).
const FILTERS: [(u32, u32); 8] = [
    (D3DX_DEFAULT, S_OK),
    (0x007f_0001, S_OK),
    (D3DX_DEFAULT_NONPOW2, D3DERR_INVALIDCALL),
    (D3DX_FROM_FILE, D3DERR_INVALIDCALL),
    (0, D3DERR_INVALIDCALL),
    (6, D3DERR_INVALIDCALL),
    (0x0000_ffff, D3DERR_INVALIDCALL),
    (0xff80_0001, D3DERR_INVALIDCALL),
];

fn out(ctx: &Context) -> u32 {
    ctx.memory.read(OUT)
}

fn obj(h: u32) -> d3d9::Object {
    d3d9::lock().objects.get(&h).cloned().unwrap_or_default()
}

/// The texture's levels as (width, height, depth, format) of face 0.
fn level_sizes(tex: u32) -> Vec<[u32; 4]> {
    let o = obj(tex);
    let faces = if o.kind == Some(d3d9::Kind::CubeTexture) {
        6
    } else {
        1
    };
    let n = o.children.len() / faces;
    o.children
        .iter()
        .take(n)
        .map(|c| {
            let l = obj(*c);
            [l.width, l.height, l.depth, l.format]
        })
        .collect()
}

/// A level's bytes (`bytes` of them) from its guest copy.
fn level_bytes(ctx: &mut Context, level: u32, bytes: usize) -> Vec<u8> {
    let (data, _) = d3d9::object_data(ctx, level).unwrap_or_default();
    crate::guest::bytes(&ctx.memory, data, bytes)
        .map(<[u8]>::to_vec)
        .unwrap_or_default()
}

/// Read `rows` rows of `row_bytes` bytes each from a surface using its LockRect pitch.
fn level_row_bytes(ctx: &mut Context, surface: u32, row_bytes: usize, rows: u32) -> Vec<u8> {
    let sc = super::surface::Scratch::new(ctx);
    let (bits, pitch) = super::surface::lock_rect(ctx, &sc, surface, None, 0x10).unwrap();
    sc.done(ctx);
    let mut out = Vec::new();
    for row in 0..rows {
        out.extend_from_slice(
            crate::guest::bytes(
                &ctx.memory,
                bits.wrapping_add(row.wrapping_mul(pitch)),
                row_bytes,
            )
            .unwrap_or_default(),
        );
    }
    super::surface::unlock(ctx, surface);
    out
}

fn words(b: &[u8]) -> Vec<u32> {
    b.chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

// provenance: wine-data dlls/d3dx9_36/tests/core.c test_ID3DXBuffer (line 76)
/// D3DXCreateBuffer (core.c test_ID3DXBuffer).
#[test]
fn create_buffer() {
    in_own_process(concat!(module_path!(), "::create_buffer"), || {
        let mut ctx = big_context();
        assert_eq!(D3DXCreateBuffer(&mut ctx, 10, 0), D3DERR_INVALIDCALL);
        assert_eq!(D3DXCreateBuffer(&mut ctx, 0, OUT), S_OK);
        let b = out(&ctx);
        assert_eq!(ID3DXBuffer::GetBufferSize(&mut ctx, b), 0);
        assert_eq!(D3DXCreateBuffer(&mut ctx, 3, OUT), S_OK);
        let b = out(&ctx);
        assert_eq!(ID3DXBuffer::GetBufferSize(&mut ctx, b), 3);
        let p = ID3DXBuffer::GetBufferPointer(&mut ctx, b);
        assert_eq!(crate::guest::bytes(&ctx.memory, p, 3), Some(&[0u8; 3][..]));
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/texture.c test_D3DXCheckTextureRequirements (lines 327-~520)
/// test_D3DXCheckTextureRequirements (no POW2 cap, as winapi's d3d9).
#[test]
fn texture_requirements() {
    in_own_process(concat!(module_path!(), "::texture_requirements"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        let check = |c: &mut Context,
                     w: Option<u32>,
                     h: Option<u32>,
                     m: Option<u32>,
                     usage: u32,
                     f: Option<u32>| {
            let (mut w, mut h, mut m, mut f) = (w, h, m, f);
            let r = check_texture_requirements(c, DEV, &mut w, &mut h, &mut m, usage, &mut f, 0, 3);
            r.map(|()| (w, h, m, f))
        };
        assert!(check(c, None, None, None, 0, None).is_ok());
        assert!(check(c, None, None, None, D3DX_DEFAULT, None).is_ok());
        let (mut n1, mut n2, mut n3, mut n4) = (None, None, None, None);
        assert_eq!(
            check_texture_requirements(c, 0, &mut n1, &mut n2, &mut n3, 0, &mut n4, 0, 3),
            Err(D3DERR_INVALIDCALL)
        );
        let d = D3DX_DEFAULT;
        let wh = |r: Result<(Option<u32>, Option<u32>, Option<u32>, Option<u32>), u32>| {
            r.map(|(w, h, _, _)| (w, h))
        };
        assert_eq!(
            wh(check(c, Some(d), Some(d), None, 0, None)),
            Ok((Some(256), Some(256)))
        );
        assert_eq!(
            wh(check(c, Some(d), None, None, 0, None)),
            Ok((Some(256), None))
        );
        assert_eq!(
            wh(check(c, Some(62), None, None, 0, None)),
            Ok((Some(62), None))
        );
        assert_eq!(
            wh(check(c, Some(d), Some(63), None, 0, None)),
            Ok((Some(63), Some(63)))
        );
        assert_eq!(
            wh(check(c, Some(d), Some(0), None, 0, None)),
            Ok((Some(1), Some(1)))
        );
        assert_eq!(
            wh(check(c, Some(0), Some(0), None, 0, None)),
            Ok((Some(1), Some(1)))
        );
        assert_eq!(
            wh(check(c, Some(0), None, None, 0, None)),
            Ok((Some(1), None))
        );
        assert_eq!(
            wh(check(c, Some(0xffff_fffe), None, None, 0, None)),
            Ok((Some(8192), None))
        );
        assert_eq!(
            wh(check(c, Some(8191), None, None, 0, None)),
            Ok((Some(8191), None))
        );
        let mips = |r: Result<(Option<u32>, Option<u32>, Option<u32>, Option<u32>), u32>| {
            r.map(|(_, _, m, _)| m)
        };
        assert_eq!(
            mips(check(c, Some(64), Some(63), Some(9), 0, None)),
            Ok(Some(7))
        );
        assert_eq!(
            mips(check(c, Some(284), Some(137), Some(20), 0, None)),
            Ok(Some(9))
        );
        assert_eq!(
            mips(check(c, Some(63), Some(63), Some(9), 0, None)),
            Ok(Some(6))
        );
        assert_eq!(mips(check(c, None, None, Some(20), 0, None)), Ok(Some(9)));
        assert_eq!(mips(check(c, None, None, Some(0), 0, None)), Ok(Some(9)));
        for (m, want) in [(0, 0), (1, 1), (2, 0), (6, 0)] {
            assert_eq!(
                mips(check(c, None, None, Some(m), 0x400, None)),
                Ok(Some(want))
            );
        }
        for usage in [8, 0x20, 0x40, 0x80, 0x100] {
            assert_eq!(
                check(c, None, None, None, usage, None),
                Err(D3DERR_INVALIDCALL)
            );
        }
        // Formats: the default is A8R8G8B8; DXT sizes round up to whole blocks.
        let fmt = |r: Result<(Option<u32>, Option<u32>, Option<u32>, Option<u32>), u32>| {
            r.map(|(_, _, _, f)| f)
        };
        assert_eq!(
            fmt(check(c, None, None, None, 0, Some(0))),
            Ok(Some(D3DFMT_A8R8G8B8))
        );
        assert_eq!(
            fmt(check(c, None, None, None, 0, Some(D3DX_DEFAULT))),
            Ok(Some(D3DFMT_A8R8G8B8))
        );
        assert_eq!(
            wh(check(c, Some(2), Some(2), None, 0, Some(DXT1))),
            Ok((Some(4), Some(4)))
        );
        assert_eq!(
            wh(check(c, Some(5), Some(6), None, 0, Some(DXT5))),
            Ok((Some(8), Some(8)))
        );
        assert_eq!(make_pow2(0), 1);
        assert_eq!(make_pow2(5), 8);
        assert_eq!(make_pow2(64), 64);
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/texture.c test_D3DXFilterTexture (lines 1075-1400)
/// test_D3DXFilterTexture: the arguments, pools, cube and volume textures, filter values.
#[test]
fn filter_texture() {
    in_own_process(concat!(module_path!(), "::filter_texture"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        assert_eq!(
            IDirect3DDevice9::CreateTexture(c, DEV, 64, 64, 5, 0, D3DFMT_A8R8G8B8, MANAGED, OUT, 0),
            S_OK
        );
        let tex = out(c);
        assert_eq!(D3DXFilterTexture(c, tex, 0, D3DX_DEFAULT, 1), S_OK);
        assert_eq!(D3DXFilterTexture(c, tex, 0, 0, 1), S_OK);
        for (f, want) in FILTERS {
            assert_eq!(D3DXFilterTexture(c, tex, 0, 0, f), want, "{f:#x}");
        }
        assert_eq!(D3DXFilterTexture(c, tex, 0, 5, 1), D3DERR_INVALIDCALL);
        assert_eq!(D3DXFilterTexture(c, 0, 0, 0, 1), D3DERR_INVALIDCALL);
        for (usage, pool) in [(0, SYSTEMMEM), (0, 3), (0, 0), (0x200, 0)] {
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    c,
                    DEV,
                    64,
                    64,
                    0,
                    usage,
                    D3DFMT_A8R8G8B8,
                    pool,
                    OUT,
                    0
                ),
                S_OK
            );
            assert_eq!(D3DXFilterTexture(c, out(c), 0, 0, 2), S_OK);
        }
        assert_eq!(
            IDirect3DDevice9::CreateCubeTexture(c, DEV, 64, 5, 0, D3DFMT_A8R8G8B8, MANAGED, OUT, 0),
            S_OK
        );
        let cube = out(c);
        assert_eq!(D3DXFilterTexture(c, cube, 0, 0, 1), S_OK);
        assert_eq!(D3DXFilterTexture(c, cube, 0, 0, 6), D3DERR_INVALIDCALL);
        for (f, want) in FILTERS {
            assert_eq!(D3DXFilterTexture(c, cube, 0, 0, f), want, "cube {f:#x}");
        }
        assert_eq!(D3DXFilterTexture(c, cube, 0, 5, 1), D3DERR_INVALIDCALL);
        assert_eq!(
            IDirect3DDevice9::CreateVolumeTexture(
                c,
                DEV,
                32,
                32,
                4,
                0,
                0,
                D3DFMT_A8R8G8B8,
                MANAGED,
                OUT,
                0
            ),
            S_OK
        );
        let vol = out(c);
        assert_eq!(D3DXFilterTexture(c, vol, 0, 0, 1), S_OK);
        assert_eq!(D3DXFilterTexture(c, vol, 0, 0, D3DX_DEFAULT), S_OK);
        assert_eq!(D3DXFilterTexture(c, vol, 0, 6, 1), D3DERR_INVALIDCALL);

        // A box-filtered chain: a level of solid red gives solid red below it.
        assert_eq!(
            IDirect3DDevice9::CreateTexture(c, DEV, 4, 4, 3, 0, D3DFMT_A8R8G8B8, MANAGED, OUT, 0),
            S_OK
        );
        let t = out(c);
        let top = obj(t).children[0];
        let (data, _) = d3d9::object_data(c, top).unwrap_or_default();
        let red: Vec<u8> = [0xffff_0000u32; 16]
            .iter()
            .flat_map(|p| p.to_le_bytes())
            .collect();
        assert!(crate::guest::write_bytes(&mut c.memory, data, &red));
        assert_eq!(D3DXFilterTexture(c, t, 0, 0, D3DX_DEFAULT), S_OK);
        let kids = obj(t).children;
        assert_eq!(words(&level_bytes(c, kids[1], 16)), [0xffff_0000; 4]);
        assert_eq!(words(&level_bytes(c, kids[2], 4)), [0xffff_0000]);
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/texture.c test_D3DXFillTexture/fillfunc (lines 1401-1650) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// test_D3DXFillTexture through the export: a stdcall LPD3DXFILL2D (test_util's CALLBACK_4)
/// gets each texel's centre and size, and its colour lands in the level's format.
#[test]
fn fill_texture() {
    in_own_process(concat!(module_path!(), "::fill_texture"), || {
        use crate::test_util::{CALLBACK_4, ON_CALLBACK};
        let mut ctx = big_context();
        let c = &mut ctx;
        assert_eq!(D3DXFillTexture(c, 0, CALLBACK_4, 0), D3DERR_INVALIDCALL);
        assert_eq!(
            IDirect3DDevice9::CreateTexture(c, DEV, 4, 4, 3, 0, D3DFMT_A8R8G8B8, MANAGED, OUT, 0),
            S_OK
        );
        let tex = out(c);
        assert_eq!(D3DXFillTexture(c, tex, 0, 0), D3DERR_INVALIDCALL);
        // fillfunc: out = (coord.x, coord.y, size.x, 1).
        ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a: [u32; 5]| {
                let coord: [u32; 2] = ctx.memory.read(a[1]);
                let size: [u32; 2] = ctx.memory.read(a[2]);
                assert_eq!(a[3], 0x1234);
                ctx.memory
                    .write(a[0], [coord[0], coord[1], size[0], 1.0f32.to_bits()]);
            }));
        });
        assert_eq!(D3DXFillTexture(c, tex, CALLBACK_4, 0x1234), S_OK);
        let kids = obj(tex).children;
        // Level 0 (4x4): texel (x, y) is ((x + 0.5) / 4, (y + 0.5) / 4, 1/4, 1) as A8R8G8B8.
        let px = words(&level_bytes(c, kids[0], 64));
        for y in 0..4u32 {
            for x in 0..4u32 {
                let f = |v: f32| (v * 255.0 + 0.5) as u32;
                let want = 0xff00_0000
                    | f((x as f32 + 0.5) / 4.0) << 16
                    | f((y as f32 + 0.5) / 4.0) << 8
                    | f(0.25);
                assert_eq!(px[(y * 4 + x) as usize], want, "({x},{y})");
            }
        }
        // Level 2 (1x1): the centre, size 1.
        assert_eq!(words(&level_bytes(c, kids[2], 4)), [0xff80_80ff]);
        // A DXT texture: D3DERR_INVALIDCALL (Wine's unsupported formats).
        assert_eq!(
            IDirect3DDevice9::CreateTexture(c, DEV, 4, 4, 1, 0, DXT5, MANAGED, OUT, 0),
            S_OK
        );
        assert_eq!(
            D3DXFillTexture(c, out(c), CALLBACK_4, 0),
            D3DERR_INVALIDCALL
        );
    });
}

fn create_from(c: &mut Context, data: &[u8], len: usize) -> u32 {
    put(c, data);
    D3DXCreateTextureFromFileInMemory(c, DEV, FILE, len as u32, OUT)
}

// provenance: wine-data dlls/d3dx9_36/tests/texture.c test_D3DXCreateTextureFromFileInMemory/Ex (lines 1971-2696)
/// test_D3DXCreateTextureFromFileInMemory and Ex: DDS (all levels), a cube map's first face, the
/// size and format defaults, the colour-key alpha format, D3DX_DEFAULT's power of two.
#[test]
fn texture_from_file() {
    in_own_process(concat!(module_path!(), "::texture_from_file"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        assert_eq!(create_from(c, DDS_16BIT, DDS_16BIT.len()), S_OK);
        assert_eq!(create_from(c, DDS_24BIT, DDS_24BIT.len()), S_OK);
        let t = out(c);
        assert_eq!(
            level_sizes(t),
            [[2, 2, 1, D3DFMT_R8G8B8], [1, 1, 1, D3DFMT_R8G8B8]]
        );
        assert_eq!(obj(t).pool, MANAGED);
        // Level 0's pixels are the file's (read row-by-row using the 4-byte aligned LockRect pitch).
        let kids = obj(t).children;
        assert_eq!(
            level_row_bytes(c, kids[0], 6, 2),
            DDS_24BIT.get(128..140).unwrap_or_default()
        );
        assert_eq!(
            create_from(c, DDS_24BIT, DDS_24BIT.len() - 1),
            D3DXERR_INVALIDDATA
        );
        assert_eq!(out(c), 0);
        // A cube map's first face.
        assert_eq!(create_from(c, DDS_CUBE_MAP, DDS_CUBE_MAP.len()), S_OK);
        let t = out(c);
        assert_eq!(obj(t).kind, Some(d3d9::Kind::Texture));
        assert_eq!(level_sizes(t).first().copied(), Some([4, 4, 1, DXT5]));
        assert_eq!(
            level_bytes(c, obj(t).children[0], 16),
            DDS_CUBE_MAP.get(128..144).unwrap_or_default()
        );
        // Arguments.
        put(c, DDS_24BIT);
        let n = DDS_24BIT.len() as u32;
        assert_eq!(
            D3DXCreateTextureFromFileInMemory(c, 0, FILE, n, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateTextureFromFileInMemory(c, DEV, 0, n, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateTextureFromFileInMemory(c, DEV, FILE, 0, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateTextureFromFileInMemory(c, DEV, FILE, n, 0),
            D3DERR_INVALIDCALL
        );

        // Ex: sizes from the file, powers of two for D3DX_DEFAULT, levels from the file.
        let ex = |c: &mut Context, data: &[u8], w: u32, h: u32, m: u32, f: u32, ck: u32| {
            put(c, data);
            D3DXCreateTextureFromFileInMemoryEx(
                c,
                DEV,
                FILE,
                data.len() as u32,
                w,
                h,
                m,
                0,
                f,
                MANAGED,
                D3DX_DEFAULT,
                D3DX_DEFAULT,
                ck,
                INFO,
                0,
                OUT,
            )
        };
        assert_eq!(
            ex(
                c,
                DDS_24BIT,
                D3DX_DEFAULT_NONPOW2,
                D3DX_DEFAULT_NONPOW2,
                D3DX_FROM_FILE,
                0,
                0
            ),
            S_OK
        );
        assert_eq!(level_sizes(out(c)).len(), 2);
        assert_eq!(
            c.memory.read::<[u32; 7]>(INFO),
            [2, 2, 1, 2, D3DFMT_R8G8B8, 3, 4]
        );
        // A 2x2 PNG asked as 3x3 (not a power of two kept), format X8R8G8B8 from the file.
        assert_eq!(ex(c, PNG_2_2_24BPP_BGR, 3, 3, 1, 0, 0), S_OK);
        assert_eq!(level_sizes(out(c)), [[3, 3, 1, D3DFMT_X8R8G8B8]]);
        // D3DX_DEFAULT: 3x3 would be 4x4; a colour key takes the format's alpha version.
        assert_eq!(
            ex(
                c,
                PNG_2_2_24BPP_BGR,
                D3DX_DEFAULT,
                D3DX_DEFAULT,
                1,
                0,
                0xff00_0000
            ),
            S_OK
        );
        assert_eq!(level_sizes(out(c)), [[2, 2, 1, D3DFMT_A8R8G8B8]]);
        // A file of the wrong kind of image: the BMP's format as asked.
        assert_eq!(ex(c, BMP_32BPP_ARGB, 0, 0, 1, D3DFMT_A8R8G8B8, 0), S_OK);
        assert_eq!(ex(c, NOIMAGE, 0, 0, 1, 0, 0), D3DXERR_INVALIDDATA);
        // An invalid filter.
        put(c, DDS_24BIT);
        assert_eq!(
            D3DXCreateTextureFromFileInMemoryEx(
                c,
                DEV,
                FILE,
                n,
                0,
                0,
                0,
                0,
                0,
                MANAGED,
                6,
                D3DX_DEFAULT,
                0,
                0,
                0,
                OUT
            ),
            D3DERR_INVALIDCALL
        );
        // D3DPOOL_DEFAULT goes through a SYSTEMMEM texture and UpdateTexture.
        assert_eq!(
            D3DXCreateTextureFromFileInMemoryEx(
                c,
                DEV,
                FILE,
                n,
                0,
                0,
                0,
                0,
                0,
                0,
                D3DX_DEFAULT,
                D3DX_DEFAULT,
                0,
                0,
                0,
                OUT
            ),
            S_OK
        );
        let t = out(c);
        assert_eq!(obj(t).pool, 0);
        assert_eq!(
            level_row_bytes(c, obj(t).children[0], 6, 2),
            DDS_24BIT.get(128..140).unwrap_or_default()
        );
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/texture.c test_D3DXCreateCubeTextureFromFileInMemory (lines 2697-2989)
/// test_D3DXCreateCubeTextureFromFileInMemory(Ex), and a bfme2/supcom-style DXT1 cube map with
/// a full mip chain: each face's levels are the file's.
#[test]
fn cube_texture_from_file() {
    in_own_process(concat!(module_path!(), "::cube_texture_from_file"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        let cube = |c: &mut Context, data: &[u8], dev: u32, n: u32, out_ptr: u32| {
            put(c, data);
            D3DXCreateCubeTextureFromFileInMemory(c, dev, FILE, n, out_ptr)
        };
        let n = DDS_CUBE_MAP.len() as u32;
        assert_eq!(cube(c, DDS_CUBE_MAP, 0, n, OUT), D3DERR_INVALIDCALL);
        assert_eq!(
            D3DXCreateCubeTextureFromFileInMemory(c, DEV, 0, n, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(cube(c, DDS_CUBE_MAP, DEV, 0, OUT), D3DERR_INVALIDCALL);
        assert_eq!(cube(c, DDS_CUBE_MAP, DEV, n, 0), D3DERR_INVALIDCALL);
        assert_eq!(cube(c, DDS_24BIT, DEV, DDS_24BIT.len() as u32, OUT), E_FAIL);
        assert_eq!(
            cube(c, BMP_32BPP_ARGB, DEV, BMP_32BPP_ARGB.len() as u32, OUT),
            E_FAIL
        );
        assert_eq!(cube(c, DDS_CUBE_MAP, DEV, n, OUT), S_OK);
        let t = out(c);
        assert_eq!(obj(t).kind, Some(d3d9::Kind::CubeTexture));
        let sizes = level_sizes(t);
        assert_eq!(sizes.len(), 3);
        assert_eq!(sizes.first().copied(), Some([4, 4, 1, DXT5]));

        // An 8x8 DXT1 cube map with 4 levels (8 + 4 blocks... 32 + 8 + 8 + 8 bytes a face).
        let mut dds = Vec::new();
        for w in [
            u32::from_le_bytes(*b"DDS "),
            124,
            0x2_1007,
            8,
            8,
            0,
            0,
            4,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            32,
            4,
            DXT1,
            0,
            0,
            0,
            0,
            0,
            0x40_1008,
            0xfe00,
            0,
            0,
            0,
        ] {
            dds.extend(w.to_le_bytes());
        }
        let face_bytes = [32usize, 8, 8, 8];
        for face in 0..6u8 {
            for (level, n) in face_bytes.iter().enumerate() {
                // Each block: two endpoint colours named after face and level, index 0.
                for _ in 0..n / 8 {
                    dds.extend([face, level as u8, face, level as u8, 0, 0, 0, 0]);
                }
            }
        }
        assert_eq!(cube(c, &dds, DEV, dds.len() as u32, OUT), S_OK);
        let t = out(c);
        let o = obj(t);
        assert_eq!(
            level_sizes(t),
            [
                [8, 8, 1, DXT1],
                [4, 4, 1, DXT1],
                [2, 2, 1, DXT1],
                [1, 1, 1, DXT1]
            ]
        );
        for face in 0..6usize {
            for (level, n) in face_bytes.iter().enumerate() {
                let got = level_bytes(c, o.children[face * 4 + level], *n);
                // Levels under a block (2x2, 1x1) aren't a simple copy in Wine (their size
                // isn't a multiple of the block's): decoded and encoded again, the solid
                // block keeps its first colour only.
                // Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_load_pixels_from_pixels
                let want = [face as u8, level as u8, face as u8, level as u8];
                let k = if level < 2 { 4 } else { 2 };
                assert_eq!(got.get(..k), want.get(..k), "face {face} level {level}");
            }
        }
        // D3DXCreateCubeTextureFromFileInMemoryEx with the file's levels and an info.
        put(c, &dds);
        assert_eq!(
            D3DXCreateCubeTextureFromFileInMemoryEx(
                c,
                DEV,
                FILE,
                dds.len() as u32,
                D3DX_DEFAULT_NONPOW2,
                D3DX_FROM_FILE,
                0,
                0,
                MANAGED,
                D3DX_DEFAULT,
                D3DX_DEFAULT,
                0,
                INFO,
                0,
                OUT,
            ),
            S_OK
        );
        assert_eq!(c.memory.read::<[u32; 7]>(INFO), [8, 8, 1, 4, DXT1, 5, 4]);
        assert_eq!(level_sizes(out(c)).len(), 4);
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/texture.c test_D3DXCreateVolumeTextureFromFileInMemory (lines 2990-~3100) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// test_D3DXCreateVolumeTextureFromFileInMemory and D3DXCreateVolumeTexture; a 24-bit 4x4x4
/// volume DDS's pixels.
#[test]
fn volume_texture_from_file() {
    in_own_process(
        concat!(module_path!(), "::volume_texture_from_file"),
        || {
            let mut ctx = big_context();
            let c = &mut ctx;
            let n = DDS_VOLUME_MAP.len() as u32;
            put(c, DDS_VOLUME_MAP);
            assert_eq!(
                D3DXCreateVolumeTextureFromFileInMemory(c, 0, FILE, n, OUT),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                D3DXCreateVolumeTextureFromFileInMemory(c, DEV, 0, n, OUT),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                D3DXCreateVolumeTextureFromFileInMemory(c, DEV, FILE, 0, OUT),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                D3DXCreateVolumeTextureFromFileInMemory(c, DEV, FILE, n, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                D3DXCreateVolumeTextureFromFileInMemory(c, DEV, FILE, n, OUT),
                S_OK
            );
            let t = out(c);
            assert_eq!(
                level_sizes(t),
                [[4, 4, 2, DXT3], [2, 2, 1, DXT3], [1, 1, 1, DXT3]]
            );
            assert_eq!(obj(t).pool, MANAGED);
            // The volume's first level is the file's (2 slices of one DXT3 block).
            assert_eq!(
                level_bytes(c, obj(t).children[0], 32),
                DDS_VOLUME_MAP.get(128..160).unwrap_or_default()
            );

            // A 24-bit volume, its file pixels into X8R8G8B8... as the file's R8G8B8.
            put(c, DDS_VOLUME_24BIT_4_4_4);
            let n = DDS_VOLUME_24BIT_4_4_4.len() as u32;
            assert_eq!(
                D3DXCreateVolumeTextureFromFileInMemoryEx(
                    c,
                    DEV,
                    FILE,
                    n,
                    D3DX_DEFAULT,
                    D3DX_DEFAULT,
                    D3DX_DEFAULT,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    MANAGED,
                    1,
                    D3DX_DEFAULT,
                    0,
                    INFO,
                    0,
                    OUT,
                ),
                S_OK
            );
            let info: [u32; 7] = c.memory.read(INFO);
            assert_eq!(info[..3], [4, 4, 4]);
            assert_eq!(info[5], 4);
            let px = words(&level_bytes(c, obj(out(c)).children[0], 4 * 4 * 4 * 4));
            // Every texel came from the file's R8G8B8 (opaque).
            let src = DDS_VOLUME_24BIT_4_4_4.get(128..).unwrap_or_default();
            for (i, p) in px.iter().enumerate() {
                let s = src.get(i * 3..i * 3 + 3).unwrap_or_default();
                let want =
                    0xff00_0000 | u32::from(s[2]) << 16 | u32::from(s[1]) << 8 | u32::from(s[0]);
                assert_eq!(*p, want, "texel {i}");
            }

            // D3DXCreateVolumeTexture.
            assert_eq!(
                D3DXCreateVolumeTexture(c, 0, 4, 4, 4, 0, 0, D3DFMT_A8R8G8B8, MANAGED, OUT),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                D3DXCreateVolumeTexture(c, DEV, 4, 4, 4, 0, 0, D3DFMT_A8R8G8B8, MANAGED, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                D3DXCreateVolumeTexture(c, DEV, 0, 0, 0, 0, 0, 0, MANAGED, OUT),
                S_OK
            );
            assert_eq!(level_sizes(out(c)), [[1, 1, 1, D3DFMT_A8R8G8B8]]);
            assert_eq!(
                D3DXCreateVolumeTexture(c, DEV, 5, 3, 2, 0, 0, D3DFMT_L8, MANAGED, OUT),
                S_OK
            );
            assert_eq!(level_sizes(out(c)).len(), 3);
            assert_eq!(
                level_sizes(out(c)).first().copied(),
                Some([5, 3, 2, D3DFMT_L8])
            );
        },
    );
}

// provenance: wine-data dlls/d3dx9_36/tests/volume.c test_D3DXLoadVolumeFromFileInMemory (lines 213-~300)
/// test_D3DXLoadVolumeFromFileInMemory: the arguments and source boxes; a 2D DDS into a
/// volume with each filter value.
#[test]
fn load_volume_from_file() {
    in_own_process(concat!(module_path!(), "::load_volume_from_file"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        assert_eq!(
            IDirect3DDevice9::CreateVolumeTexture(c, DEV, 4, 4, 2, 1, 0x200, DXT3, 0, OUT, 0),
            S_OK
        );
        let vol = obj(out(c)).children[0];
        let n = DDS_VOLUME_MAP.len() as u32;
        put(c, DDS_VOLUME_MAP);
        let lv = |c: &mut Context, v: u32, data: u32, n: u32, bx: Option<[u32; 6]>| {
            let b = bx.map_or(0, |b| {
                c.memory.write(BOX, b);
                BOX
            });
            D3DXLoadVolumeFromFileInMemory(c, v, 0, 0, data, n, b, D3DX_DEFAULT, 0, 0)
        };
        assert_eq!(lv(c, vol, FILE, n, None), S_OK);
        assert_eq!(lv(c, vol, 0, n, None), D3DERR_INVALIDCALL);
        assert_eq!(lv(c, vol, 0, 0, None), D3DERR_INVALIDCALL);
        assert_eq!(lv(c, vol, FILE, 0, None), D3DERR_INVALIDCALL);
        assert_eq!(lv(c, 0, FILE, n, None), D3DERR_INVALIDCALL);
        assert_eq!(lv(c, vol, FILE, n, Some([0, 0, 4, 4, 0, 2])), S_OK);
        assert_eq!(lv(c, vol, FILE, n, Some([0; 6])), E_FAIL);
        assert_eq!(
            lv(c, vol, FILE, n, Some([0, 0, 5, 4, 0, 2])),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            lv(c, vol, FILE, n, Some([0, 0, 4, 4, 0, 3])),
            D3DERR_INVALIDCALL
        );

        assert_eq!(
            IDirect3DDevice9::CreateVolumeTexture(
                c,
                DEV,
                8,
                8,
                8,
                1,
                0x200,
                D3DFMT_A8R8G8B8,
                0,
                OUT,
                0
            ),
            S_OK
        );
        let vol = obj(out(c)).children[0];
        put(c, DDS_24BIT_8_8);
        let n = DDS_24BIT_8_8.len() as u32;
        for (f, want) in FILTERS {
            assert_eq!(
                D3DXLoadVolumeFromFileInMemory(c, vol, 0, 0, FILE, n, 0, f, 0, 0),
                want,
                "{f:#x}"
            );
        }
        assert_eq!(
            D3DXLoadVolumeFromFileInMemory(c, vol, 0, 0, FILE, n, 0, 2, 0, INFO),
            S_OK
        );
        assert_eq!(
            c.memory.read::<[u32; 7]>(INFO),
            [8, 8, 1, 4, D3DFMT_R8G8B8, 3, 4]
        );
    });
}

/// D3DXLoadSurfaceFromSurface: argument and rect checks, a copy and a 2:1 box filter.
#[test]
fn load_surface_from_surface() {
    in_own_process(
        concat!(module_path!(), "::load_surface_from_surface"),
        || {
            let mut ctx = big_context();
            let c = &mut ctx;
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    c,
                    DEV,
                    4,
                    4,
                    2,
                    0,
                    D3DFMT_A8R8G8B8,
                    MANAGED,
                    OUT,
                    0
                ),
                S_OK
            );
            let kids = obj(out(c)).children;
            let (src, dst) = (kids[0], kids[1]);
            let (data, _) = d3d9::object_data(c, src).unwrap_or_default();
            let px: Vec<u8> = (0..16u32)
                .flat_map(|i| (0xff00_0000 | i * 0x10).to_le_bytes())
                .collect();
            assert!(crate::guest::write_bytes(&mut c.memory, data, &px));
            assert_eq!(
                D3DXLoadSurfaceFromSurface(c, 0, 0, 0, src, 0, 0, 1, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                D3DXLoadSurfaceFromSurface(c, dst, 0, 0, 0, 0, 0, 1, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                D3DXLoadSurfaceFromSurface(c, dst, 0, 0, src, 0, 0, 6, 0),
                D3DERR_INVALIDCALL
            );
            c.memory.write(BOX, [0i32, 0, 0, 2]);
            assert_eq!(
                D3DXLoadSurfaceFromSurface(c, dst, 0, 0, src, 0, BOX, 1, 0),
                S_OK
            );
            assert_eq!(
                D3DXLoadSurfaceFromSurface(c, dst, 0, 0, src, 0, BOX, 2, 0),
                E_FAIL
            );
            c.memory.write(BOX, [0i32, 0, 5, 2]);
            assert_eq!(
                D3DXLoadSurfaceFromSurface(c, dst, 0, 0, src, 0, BOX, 2, 0),
                D3DERR_INVALIDCALL
            );
            // The top-left 2x2, copied.
            c.memory.write(BOX, [0i32, 0, 2, 2]);
            assert_eq!(
                D3DXLoadSurfaceFromSurface(c, dst, 0, 0, src, 0, BOX, 1, 0),
                S_OK
            );
            assert_eq!(
                words(&level_bytes(c, dst, 16)),
                [0xff00_0000, 0xff00_0010, 0xff00_0040, 0xff00_0050]
            );
            // The whole 4x4, box filtered to 2x2: each the mean of its 2x2.
            assert_eq!(
                D3DXLoadSurfaceFromSurface(c, dst, 0, 0, src, 0, 0, 5, 0),
                S_OK
            );
            assert_eq!(
                words(&level_bytes(c, dst, 16)),
                [0xff00_0028, 0xff00_0048, 0xff00_00a8, 0xff00_00c8]
            );
        },
    );
}

// provenance: wine-informed dlls/d3dx9_36/tests/texture.c test_D3DXSaveTextureToFileInMemory (lines 3483-...) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// test_D3DXSaveTextureToFileInMemory's DDS checks: a texture's levels, a cube map's faces and
/// a volume, each read back by D3DXGetImageInfoFromFileInMemory and reloaded byte for byte;
/// D3DXSaveSurfaceToFileInMemory into an ID3DXBuffer; D3DXSaveTextureToFileA and
/// D3DXSaveVolumeToFileA to files.
#[test]
fn save_texture_dds() {
    in_own_process(concat!(module_path!(), "::save_texture_dds"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        assert_eq!(save_texture(c, 4, 0, 0), Err(D3DERR_INVALIDCALL));
        // A 24-bit texture of two levels, saved and compared.
        assert_eq!(create_from(c, DDS_24BIT, DDS_24BIT.len()), S_OK);
        let t = out(c);
        assert_eq!(save_texture(c, 9, t, 0), Err(D3DERR_INVALIDCALL));
        let dds = save_texture(c, 4, t, 0).unwrap_or_default();
        assert_eq!(dds.get(..4), Some(&b"DDS "[..]));
        // 2x2 + 1x1 R8G8B8: 12 + 3 bytes of pixels, two levels in the header.
        assert_eq!(dds.len(), 128 + 15);
        assert_eq!(dds.get(128..143), DDS_24BIT.get(128..143));
        put(c, &dds);
        assert_eq!(
            D3DXGetImageInfoFromFileInMemory(c, FILE, dds.len() as u32, INFO),
            S_OK
        );
        assert_eq!(
            c.memory.read::<[u32; 7]>(INFO),
            [2, 2, 1, 2, D3DFMT_R8G8B8, 3, 4]
        );

        put(c, DDS_CUBE_MAP);
        assert_eq!(
            D3DXCreateCubeTextureFromFileInMemory(c, DEV, FILE, DDS_CUBE_MAP.len() as u32, OUT),
            S_OK
        );
        let cube = save_texture(c, 4, out(c), 0).unwrap_or_default();
        put(c, &cube);
        assert_eq!(
            D3DXGetImageInfoFromFileInMemory(c, FILE, cube.len() as u32, INFO),
            S_OK
        );
        assert_eq!(c.memory.read::<[u32; 7]>(INFO), [4, 4, 1, 3, DXT5, 5, 4]);

        put(c, DDS_VOLUME_MAP);
        assert_eq!(
            D3DXCreateVolumeTextureFromFileInMemory(c, DEV, FILE, DDS_VOLUME_MAP.len() as u32, OUT),
            S_OK
        );
        let vol_tex = out(c);
        let vol = save_texture(c, 4, vol_tex, 0).unwrap_or_default();
        put(c, &vol);
        assert_eq!(
            D3DXGetImageInfoFromFileInMemory(c, FILE, vol.len() as u32, INFO),
            S_OK
        );
        assert_eq!(c.memory.read::<[u32; 7]>(INFO), [4, 4, 2, 3, DXT3, 4, 4]);
        assert_eq!(vol.get(128..160), DDS_VOLUME_MAP.get(128..160));

        // D3DXSaveSurfaceToFileInMemory: the buffer holds the file.
        let level = obj(t).children[0];
        assert_eq!(
            D3DXSaveSurfaceToFileInMemory(c, 0, 4, level, 0, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(D3DXSaveSurfaceToFileInMemory(c, OUT, 4, level, 0, 0), S_OK);
        let b = out(c);
        let size = ID3DXBuffer::GetBufferSize(c, b);
        let p = ID3DXBuffer::GetBufferPointer(c, b);
        assert_eq!(size, 128 + 12);
        assert_eq!(
            crate::guest::bytes(&c.memory, p.wrapping_add(128), 12),
            DDS_24BIT.get(128..140)
        );

        // To files: a relative name, from a temporary current directory.
        let dir = std::env::temp_dir();
        assert!(std::env::set_current_dir(&dir).is_ok());
        for (i, name) in ["theseus-d3dx9-tex", "theseus-d3dx9-vol"]
            .iter()
            .enumerate()
        {
            let file = format!("{name}-{}.dds", std::process::id());
            assert!(crate::guest::write_bytes(
                &mut c.memory,
                NAME,
                format!("{file}\0").as_bytes()
            ));
            let hr = if i == 0 {
                D3DXSaveTextureToFileA(c, NAME, 4, t, 0)
            } else {
                D3DXSaveVolumeToFileA(c, NAME, 4, obj(vol_tex).children[0], 0, 0)
            };
            assert_eq!(hr, S_OK);
            let bytes = std::fs::read(dir.join(&file)).unwrap_or_default();
            let _ = std::fs::remove_file(dir.join(&file));
            assert_eq!(bytes.get(..4), Some(&b"DDS "[..]));
            if i == 1 {
                // One level: 4x4x2 DXT3.
                assert_eq!(bytes.len(), 128 + 32);
            }
        }
        assert_eq!(D3DXSaveTextureToFileA(c, 0, 4, t, 0), D3DERR_INVALIDCALL);
        assert_eq!(
            D3DXSaveVolumeToFileA(c, 0, 4, obj(vol_tex).children[0], 0, 0),
            D3DERR_INVALIDCALL
        );
    });
}

/// D3DXCreate*TextureFromFileExA and D3DXLoadVolumeFromFileA read the file (and answer
/// D3DXERR_INVALIDDATA for a missing one).
#[test]
fn from_file_a() {
    in_own_process(concat!(module_path!(), "::from_file_a"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        let dir = std::env::temp_dir();
        assert!(std::env::set_current_dir(&dir).is_ok());
        let pid = std::process::id();
        let write = |c: &mut Context, name: &str, data: &[u8]| {
            let file = format!("theseus-d3dx9-{name}-{pid}.dds");
            assert!(std::fs::write(dir.join(&file), data).is_ok());
            assert!(crate::guest::write_bytes(
                &mut c.memory,
                NAME,
                format!("{file}\0").as_bytes()
            ));
            dir.join(file)
        };
        let d = D3DX_DEFAULT;
        let p = write(c, "tex", DDS_24BIT);
        assert_eq!(
            D3DXCreateTextureFromFileExA(
                c, DEV, NAME, d, d, d, 0, 0, MANAGED, d, d, 0, INFO, 0, OUT
            ),
            S_OK
        );
        assert_eq!(level_sizes(out(c)).len(), 2);
        assert_eq!(
            D3DXCreateTextureFromFileExA(c, 0, NAME, d, d, d, 0, 0, MANAGED, d, d, 0, 0, 0, OUT),
            D3DERR_INVALIDCALL
        );
        let _ = std::fs::remove_file(p);
        assert_eq!(
            D3DXCreateTextureFromFileExA(c, DEV, NAME, d, d, d, 0, 0, MANAGED, d, d, 0, 0, 0, OUT),
            D3DXERR_INVALIDDATA
        );
        let p = write(c, "cube", DDS_CUBE_MAP);
        assert_eq!(
            D3DXCreateCubeTextureFromFileExA(c, DEV, NAME, d, d, 0, 0, MANAGED, d, d, 0, 0, 0, OUT),
            S_OK
        );
        assert_eq!(obj(out(c)).kind, Some(d3d9::Kind::CubeTexture));
        assert_eq!(
            D3DXCreateCubeTextureFromFileExA(c, DEV, 0, d, d, 0, 0, MANAGED, d, d, 0, 0, 0, OUT),
            D3DERR_INVALIDCALL
        );
        let _ = std::fs::remove_file(p);
        let p = write(c, "vol", DDS_VOLUME_MAP);
        assert_eq!(
            D3DXCreateVolumeTextureFromFileExA(
                c, DEV, NAME, d, d, d, d, 0, 0, MANAGED, d, d, 0, 0, 0, OUT
            ),
            S_OK
        );
        let vol = obj(out(c)).children[0];
        assert_eq!(
            D3DXLoadVolumeFromFileA(c, vol, 0, 0, NAME, 0, d, 0, INFO),
            S_OK
        );
        assert_eq!(c.memory.read::<[u32; 7]>(INFO), [4, 4, 2, 3, DXT3, 4, 4]);
        assert_eq!(
            D3DXLoadVolumeFromFileA(c, vol, 0, 0, 0, 0, d, 0, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXLoadVolumeFromFileA(c, 0, 0, 0, NAME, 0, d, 0, 0),
            D3DERR_INVALIDCALL
        );
        let _ = std::fs::remove_file(p);
        assert_eq!(
            D3DXLoadVolumeFromFileA(c, vol, 0, 0, NAME, 0, d, 0, 0),
            D3DXERR_INVALIDDATA
        );
    });
}
