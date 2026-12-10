// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-data dlls/d3dx9_36/tests/shader.c (LGPL-2.1-or-later)
// Wine's shader test case tables, in this project's tests. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/tests/shader.c:
//   Copyright 2008 Luis Busquets
//   Copyright 2011 Travis Athougies
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! shader.rs against Wine's dlls/d3dx9_36/tests/shader.c (wine-12.0-rc1): test_get_shader_size,
//! test_get_shader_version, test_find_shader_comment, test_get_shader_constant_table_ex,
//! test_constant_tables, test_get_sampler_index, test_get_shader_constant_variables,
//! test_registerset (every row of registerset_data), test_registerset_defaults and
//! test_shader_semantics, with Wine's blobs (shader_test_data.rs, generated from shader.c).
//! The profile choice and the assembler refusal are checked here too.

use super::ctab::ID3DXConstantTable as T;
use super::image_tests::big_context;
use super::shader::{pixel_profile, vertex_profile};
use super::shader_test_data::*;
use super::*;
use crate::d3d9::{self, IDirect3DDevice9 as D};
use crate::test_util::in_own_process;
use runtime::Context;

const DEV: u32 = 0x77;
const FILE: u32 = 0x40_0000;
const OUT: u32 = 0x3000;
const DESC: u32 = 0x3100;
const NAME: u32 = 0x3200;
const IN: u32 = 0x3400;
const INP: u32 = 0x3600;
const REGS: u32 = 0x50_0000;
const FILL: u32 = 0x51_0000;
const S_FALSE: u32 = 1;
const CTAB: u32 = u32::from_le_bytes(*b"CTAB");
const TEXT: u32 = u32::from_le_bytes(*b"TEXT");

fn setup() -> Context {
    let ctx = big_context();
    unsafe {
        T::VTABLE = crate::test_util::RET;
    }
    let mut st = d3d9::lock();
    *st = d3d9::State::default();
    d3d9::reset_states(&mut st, true, 640, 480);
    drop(st);
    ctx
}

fn put_words(ctx: &mut Context, addr: u32, w: &[u32]) {
    let b: Vec<u8> = w.iter().flat_map(|x| x.to_le_bytes()).collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &b));
}

/// A shader blob at FILE.
fn blob(ctx: &mut Context, w: &[u32]) -> u32 {
    put_words(ctx, FILE, w);
    FILE
}

fn read(ctx: &Context, addr: u32) -> u32 {
    ctx.memory.read(addr)
}

fn cstr_at(ctx: &Context, addr: u32) -> String {
    String::from_utf8_lossy(ctx.memory.read_cstr(addr)).into_owned()
}

/// A guest string (one of four slots, so a test can hold a few).
fn name(ctx: &mut Context, slot: u32, s: &str) -> u32 {
    let a = NAME + 64 * slot;
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    assert!(crate::guest::write_bytes(&mut ctx.memory, a, &b));
    a
}

fn table(ctx: &mut Context, w: &[u32]) -> u32 {
    let b = blob(ctx, w);
    assert_eq!(D3DXGetShaderConstantTable(ctx, b, OUT), S_OK);
    let t = read(ctx, OUT);
    assert_ne!(t, 0);
    t
}

fn by_name(ctx: &mut Context, t: u32, parent: u32, s: &str) -> u32 {
    let n = name(ctx, 3, s);
    T::GetConstantByName(ctx, t, parent, n)
}

/// GetConstantDesc as 12 dwords.
fn desc(ctx: &mut Context, t: u32, c: u32) -> Option<[u32; 12]> {
    (T::GetConstantDesc(ctx, t, c, DESC, OUT + 4) == S_OK).then(|| ctx.memory.read(DESC))
}

fn check_desc(ctx: &mut Context, t: u32, got: [u32; 12], e: &Desc, what: &str) {
    assert_eq!(cstr_at(ctx, got[0]), e.name, "{what}");
    let want = [
        e.regset, e.index, e.count, e.class, e.ty, e.rows, e.columns, e.elements, e.members,
        e.bytes,
    ];
    assert_eq!(got[1..11], want, "{what}");
    let _ = t;
}

// provenance: wine-data dlls/d3dx9_36/tests/shader.c test_get_shader_size/test_get_shader_version/test_find_shader_comment (lines 462-600) (LGPL-2.1-or-later)
#[test]
fn size_version_comment() {
    in_own_process(concat!(module_path!(), "::size_version_comment"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let b = blob(c, SIMPLE_VS);
        assert_eq!(D3DXGetShaderSize(c, b), SIMPLE_VS.len() as u32 * 4);
        assert_eq!(D3DXGetShaderVersion(c, b), 0xfffe_0101);
        let b = blob(c, SIMPLE_PS);
        assert_eq!(D3DXGetShaderSize(c, b), SIMPLE_PS.len() as u32 * 4);
        assert_eq!(D3DXGetShaderVersion(c, b), 0xffff_0101);
        assert_eq!(D3DXGetShaderSize(c, 0), 0);
        assert_eq!(D3DXGetShaderVersion(c, 0), 0);

        // test_find_shader_comment.
        let (data, size) = (OUT, OUT + 4);
        let reset = |c: &mut Context| put_words(c, OUT, &[0xdead_beef, 100]);
        reset(c);
        assert_eq!(
            D3DXFindShaderComment(c, 0, CTAB, data, size),
            D3DERR_INVALIDCALL
        );
        assert_eq!((read(c, data), read(c, size)), (0, 0));
        let b = blob(c, SHADER_WITH_CTAB);
        assert_eq!(D3DXFindShaderComment(c, b, CTAB, 0, size), S_OK);
        assert_eq!(read(c, size), 28);
        assert_eq!(D3DXFindShaderComment(c, b, CTAB, data, 0), S_OK);
        assert_eq!(read(c, data), b + 6 * 4);
        for fcc in [0, u32::from_le_bytes(*b"XXXX")] {
            reset(c);
            assert_eq!(D3DXFindShaderComment(c, b, fcc, data, size), S_FALSE);
            assert_eq!((read(c, data), read(c, size)), (0, 0));
        }
        assert_eq!(D3DXFindShaderComment(c, b, CTAB, data, size), S_OK);
        assert_eq!((read(c, data), read(c, size)), (b + 24, 28));
        for (w, hr) in [
            (SHADER_ZERO, D3DXERR_INVALIDDATA),
            (SHADER_INVALID, D3DXERR_INVALIDDATA),
            (SHADER_EMPTY, S_FALSE),
        ] {
            reset(c);
            let b = blob(c, w);
            assert_eq!(D3DXFindShaderComment(c, b, CTAB, data, size), hr);
            assert_eq!((read(c, data), read(c, size)), (0, 0));
        }
        for w in [SIMPLE_FX, SIMPLE_TX, SIMPLE_7FFE, SIMPLE_7FFF] {
            let b = blob(c, w);
            assert_eq!(D3DXFindShaderComment(c, b, TEXT, data, size), S_OK);
            assert_eq!((read(c, data), read(c, size)), (b + 12, 4));
        }
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/shader.c test_get_shader_constant_table_ex (lines 601-867) (LGPL-2.1-or-later)
/// test_get_shader_constant_table_ex.
#[test]
fn constant_table_ex() {
    in_own_process(concat!(module_path!(), "::constant_table_ex"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let ex = |c: &mut Context, w: Option<&[u32]>, flags: u32| {
            put_words(c, OUT, &[0xdead_beef]);
            let b = w.map_or(0, |w| blob(c, w));
            let hr = D3DXGetShaderConstantTableEx(c, b, flags, OUT);
            (hr, read(c, OUT))
        };
        assert_eq!(ex(c, None, 0), (D3DERR_INVALIDCALL, 0));
        assert_eq!(ex(c, Some(SHADER_ZERO), 0), (S_OK, 0));
        assert_eq!(ex(c, Some(SHADER_INVALID), 0), (S_OK, 0));
        assert_eq!(ex(c, Some(SHADER_EMPTY), 0), (D3DXERR_INVALIDDATA, 0));
        assert_eq!(ex(c, Some(SIMPLE_PS), 0), (D3DXERR_INVALIDDATA, 0));
        assert_eq!(
            ex(c, Some(SHADER_WITH_INVALID_CTAB), 0),
            (D3DXERR_INVALIDDATA, 0)
        );
        assert_eq!(ex(c, Some(SIMPLE_FX), 0), (S_OK, 0));
        assert_eq!(ex(c, Some(SIMPLE_TX), 0), (S_OK, 0));
        assert_eq!(ex(c, Some(FX_SHADER_WITH_CTAB), 0), (S_OK, 0));

        let (hr, t) = ex(c, Some(SHADER_WITH_CTAB), 0);
        assert_eq!(hr, S_OK);
        assert_eq!(T::GetBufferSize(c, t), 28);
        let data = T::GetBufferPointer(c, t);
        let want: Vec<u8> = SHADER_WITH_CTAB[6..13]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        assert_eq!(crate::guest::bytes(&c.memory, data, 28), Some(&want[..]));
        assert_eq!(T::GetDesc(c, t, 0), D3DERR_INVALIDCALL);
        assert_eq!(T::GetDesc(c, t, DESC), S_OK);
        assert_eq!(
            c.memory.read::<[u32; 3]>(DESC),
            [data + 0x10, 0xfffe_0300, 0]
        );
        assert_eq!(T::Release(c, t), 0);

        for flags in [0, 0x20000] {
            let (hr, t) = ex(c, Some(SHADER_WITH_CTAB_CONSTANTS), flags);
            assert_eq!(hr, S_OK);
            assert_eq!(T::GetDesc(c, t, DESC), S_OK);
            let d: [u32; 3] = c.memory.read(DESC);
            assert_eq!(cstr_at(c, d[0]), "Wine project");
            assert_eq!(d[1..], [0xfffe_0300, 3]);
            let k = T::GetConstant(c, t, 0, 0);
            let d = desc(c, t, k).unwrap_or_default();
            assert_eq!(cstr_at(c, d[0]), "Constant1");
            assert_eq!(d[4..8], [1, 3, 1, 4]);
            if flags != 0 {
                assert_eq!(T::Release(c, t), 0);
                continue;
            }
            for (i, n) in [(1, "Constant2"), (2, "Constant3")] {
                let k = T::GetConstant(c, t, 0, i);
                let d = desc(c, t, k).unwrap_or_default();
                assert_eq!(cstr_at(c, d[0]), n);
                assert_eq!(d[4..8], [3, 3, 4, 4]);
            }
            let k2 = T::GetConstant(c, t, 0, 2);
            let saved = desc(c, t, k2);
            assert_eq!(T::GetConstant(c, t, 0, 3), 0);
            assert_eq!(by_name(c, t, 0, "Constant unknown"), 0);
            let k = by_name(c, t, 0, "Constant3");
            assert_eq!(desc(c, t, k), saved);
            let k0 = T::GetConstant(c, t, 0, 0);
            assert_eq!(
                T::GetConstantDesc(c, t, 0, DESC, OUT + 4),
                D3DERR_INVALIDCALL
            );
            assert_eq!(T::GetConstantDesc(c, t, k0, 0, OUT + 4), S_OK);
            assert_eq!(T::GetConstantDesc(c, t, k0, DESC, 0), S_OK);
            let unknown = name(c, 0, "Constant unknown");
            assert_eq!(
                T::GetConstantDesc(c, t, unknown, DESC, OUT + 4),
                D3DERR_INVALIDCALL
            );
            let c3 = name(c, 0, "Constant3");
            assert_eq!(desc(c, t, c3), saved);
            assert_eq!(T::Release(c, t), 0);
        }
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/shader.c test_constant_tables/test_get_sampler_index (lines 868-2048) (LGPL-2.1-or-later)
/// test_constant_tables and test_get_sampler_index.
#[test]
fn constant_tables() {
    in_own_process(concat!(module_path!(), "::constant_tables"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        for (w, expected) in [
            (CTAB_BASIC, CTAB_BASIC_EXPECTED),
            (CTAB_MATRICES, CTAB_MATRICES_EXPECTED),
            (CTAB_MATRICES2, CTAB_MATRICES2_EXPECTED),
            (CTAB_ARRAYS, CTAB_ARRAYS_EXPECTED),
            (CTAB_WITH_DEFAULT_VALUES, CTAB_WITH_DEFAULT_VALUES_EXPECTED),
            (CTAB_SAMPLERS, CTAB_SAMPLERS_EXPECTED),
        ] {
            let t = table(c, w);
            for e in expected {
                let k = by_name(c, t, 0, e.name);
                let got = desc(c, t, k).unwrap_or_default();
                assert_eq!(read(c, OUT + 4), 1);
                check_desc(c, t, got, e, e.name);
                match e.default {
                    None => assert_eq!(got[11], 0, "{}", e.name),
                    Some(v) => {
                        let n = (e.bytes / 4) as usize;
                        let have: Vec<u32> =
                            (0..n as u32).map(|i| read(c, got[11] + 4 * i)).collect();
                        assert_eq!(have[..], v[..n], "{}", e.name);
                    }
                }
            }
            assert_eq!(T::Release(c, t), 0);
        }
        let t = table(c, CTAB_SAMPLERS);
        for (n, want) in [
            ("sampler1", 0),
            ("sampler2", 3),
            ("nonexistent", u32::MAX),
            ("notsampler", u32::MAX),
        ] {
            let s = name(c, 0, n);
            assert_eq!(T::GetSamplerIndex(c, t, s), want, "{n}");
        }
        assert_eq!(T::Release(c, t), 0);
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/shader.c test_get_shader_constant_variables (lines 2049-~2200) (LGPL-2.1-or-later)
/// test_get_shader_constant_variables.
#[test]
fn constant_variables() {
    in_own_process(concat!(module_path!(), "::constant_variables"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let t = table(c, TEST_GET_SHADER_CONSTANT_VARIABLES_BLOB);
        let ctab = T::GetBufferPointer(c, t);
        assert_eq!(read(c, ctab), TEST_GET_SHADER_CONSTANT_VARIABLES_BLOB[3]);
        for v in TEST_GET_SHADER_CONSTANT_VARIABLES_DATA {
            let k = by_name(c, t, 0, v.fullname);
            assert_ne!(k, 0, "{}", v.fullname);
            let got = desc(c, t, k).unwrap_or_default();
            check_desc(c, t, got, &v.desc, v.fullname);
            assert_eq!(
                got[11].wrapping_sub(ctab) / 4,
                v.ctaboffset,
                "{}",
                v.fullname
            );
        }
        let n = |c: &mut Context, slot, s| name(c, slot, s);
        assert_eq!(T::GetConstantElement(c, t, 0, 0), 0);
        let i = by_name(c, t, 0, "i");
        assert_ne!(i, 0);
        assert_eq!(by_name(c, t, 0, "i[0]"), i);
        let s = n(c, 0, "i");
        assert_eq!(T::GetConstantElement(c, t, s, 0), i);
        let f = by_name(c, t, 0, "f");
        assert_eq!(T::GetConstant(c, t, 0, 0), f);
        let s = n(c, 0, "invalid");
        assert_eq!(T::GetConstant(c, t, s, 0), 0);
        let s = n(c, 0, "f");
        assert_eq!(T::GetConstant(c, t, s, 0), 0);
        assert_eq!(by_name(c, t, 0, "f[0]"), f);
        assert_eq!(by_name(c, t, 0, "f[1]"), 0);
        assert_eq!(by_name(c, t, 0, "f[0][0]"), f);
        assert_eq!(by_name(c, t, 0, "f."), 0);
        assert_eq!(T::GetConstantElement(c, t, s, 0), f);
        assert_eq!(T::GetConstantElement(c, t, s, 1), 0);
        let k = by_name(c, t, 0, "f_2[0]");
        assert_ne!(k, 0);
        assert_ne!(by_name(c, t, 0, "f_2"), k);
        let s = n(c, 0, "f_2");
        assert_eq!(T::GetConstantElement(c, t, s, 0), k);
        let k1 = by_name(c, t, 0, "f_2[1]");
        assert_eq!(T::GetConstantElement(c, t, s, 1), k1);
        let k = by_name(c, t, 0, "s_2[0].f");
        assert_ne!(k, 0);
        let s = n(c, 0, "s_2[0]");
        assert_eq!(T::GetConstant(c, t, s, 0), k);
        let f = n(c, 1, "f");
        assert_eq!(T::GetConstantByName(c, t, s, f), k);
        let inv = n(c, 1, "invalid");
        assert_eq!(T::GetConstantByName(c, t, s, inv), 0);
        let k = by_name(c, t, 0, "s_2[0]");
        assert_eq!(T::GetConstantElement(c, t, s, 0), k);
        assert_eq!(T::Release(c, t), 0);
    });
}

// provenance-begin: wine-data dlls/d3dx9_36/tests/shader.c registerset_clear/registerset_compare/registerset_compare_all/registerset_apply (lines 6083-6233) (LGPL-2.1-or-later)
/// registerset_clear: every constant register 0xdededede.
fn clear(c: &mut Context) {
    put_words(c, FILL, &[0xdede_dede; 1024]);
    assert_eq!(D::SetVertexShaderConstantF(c, DEV, 0, FILL, 256), S_OK);
    assert_eq!(D::SetPixelShaderConstantF(c, DEV, 0, FILL, 224), S_OK);
    assert_eq!(D::SetVertexShaderConstantB(c, DEV, 0, FILL, 16), S_OK);
    assert_eq!(D::SetPixelShaderConstantB(c, DEV, 0, FILL, 16), S_OK);
    assert_eq!(D::SetVertexShaderConstantI(c, DEV, 0, FILL, 16), S_OK);
    assert_eq!(D::SetPixelShaderConstantI(c, DEV, 0, FILL, 16), S_OK);
}

/// registerset_compare: the register set's dwords against `expected` from `start` (the
/// rest 0xdededede); the number of mismatches.
fn compare(
    c: &mut Context,
    vs: bool,
    regset: u32,
    start: u32,
    n: u32,
    expected: &[u32],
    what: &str,
) -> u32 {
    let count = match (regset, vs) {
        (0, _) => {
            if vs {
                D::GetVertexShaderConstantB(c, DEV, 0, REGS, 16);
            } else {
                D::GetPixelShaderConstantB(c, DEV, 0, REGS, 16);
            }
            16
        }
        (1, _) => {
            if vs {
                D::GetVertexShaderConstantI(c, DEV, 0, REGS, 16);
            } else {
                D::GetPixelShaderConstantI(c, DEV, 0, REGS, 16);
            }
            64
        }
        (_, true) => {
            D::GetVertexShaderConstantF(c, DEV, 0, REGS, 256);
            1024
        }
        (_, false) => {
            D::GetPixelShaderConstantF(c, DEV, 0, REGS, 224);
            896
        }
    };
    let mut err = 0;
    for i in 0..count {
        let want = if i >= start && i < start + n {
            expected.get((i - start) as usize).copied().unwrap_or(0)
        } else {
            0xdede_dede
        };
        let got = read(c, REGS + 4 * i);
        if got != want {
            eprintln!("{what}: regset {regset} vs {vs} [{i}] got {got:#x} want {want:#x}");
            err += 1;
        }
    }
    err
}

fn compare_all(
    c: &mut Context,
    vs: bool,
    regset: u32,
    start: u32,
    n: u32,
    expected: &[u32],
    what: &str,
) -> u32 {
    let mut err = 0;
    for r in [0, 1, 2] {
        err += if r == regset {
            compare(c, vs, r, start, n, expected, what)
        } else {
            compare(c, vs, r, 0, 0, &[], what)
        };
        err += compare(c, !vs, r, 0, 0, &[], what);
    }
    err
}

/// registerset_apply.
fn apply(c: &mut Context, t: u32, k: u32, index: u32, count: u32, ty: u32) -> u32 {
    // (vector_array_int_float has a row with index 2, past Wine's two input rows: its counts
    // are too small for anything to be read.)
    let input = REGISTERSET_TEST_INPUT
        .get(index as usize)
        .copied()
        .unwrap_or([0; 48]);
    put_words(c, IN, &input);
    // Overlapping matrices, to tell Array from PointerArray.
    put_words(c, INP, &[IN, IN + 15 * 4, IN + 30 * 4]);
    let v = input[0];
    match ty {
        SETINT => T::SetInt(c, t, DEV, k, v),
        SETFLOAT => T::SetFloat(c, t, DEV, k, f32::from_bits(v)),
        SETBOOL => T::SetBool(c, t, DEV, k, v),
        SETINTARRAY => T::SetIntArray(c, t, DEV, k, IN, count),
        SETBOOLARRAY => T::SetBoolArray(c, t, DEV, k, IN, count),
        SETFLOATARRAY => T::SetFloatArray(c, t, DEV, k, IN, count),
        SETMATRIX => T::SetMatrix(c, t, DEV, k, IN),
        SETMATRIXTRANSPOSE => T::SetMatrixTranspose(c, t, DEV, k, IN),
        SETMATRIXARRAY => T::SetMatrixArray(c, t, DEV, k, IN, count),
        SETMATRIXTRANSPOSEARRAY => T::SetMatrixTransposeArray(c, t, DEV, k, IN, count),
        SETVECTOR => T::SetVector(c, t, DEV, k, IN),
        SETVECTORARRAY => T::SetVectorArray(c, t, DEV, k, IN, count),
        SETVALUE => T::SetValue(c, t, DEV, k, IN, count),
        SETMATRIXPOINTERARRAY => T::SetMatrixPointerArray(c, t, DEV, k, INP, count),
        _ => T::SetMatrixTransposePointerArray(c, t, DEV, k, INP, count),
    }
}
// provenance-end

// provenance: wine-data dlls/d3dx9_36/tests/shader.c test_registerset (lines 6234-6538) (LGPL-2.1-or-later)
/// test_registerset: each registerset_data table's descs, then every Set* row (at its min
/// and max count) against the registers Wine's test expects.
#[test]
fn registerset() {
    in_own_process(concat!(module_path!(), "::registerset"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let mut failures = Vec::new();
        for d in REGISTERSET_DATA {
            let t = table(c, d.blob);
            assert_eq!(T::GetDesc(c, t, DESC), S_OK);
            let version = read(c, DESC + 4);
            let ctab = T::GetBufferPointer(c, t);
            assert_eq!(read(c, ctab), d.blob[3], "{}", d.name);
            let vs = version & 0xffff_0000 == 0xfffe_0000;
            for k in d.constants {
                let h = by_name(c, t, 0, k.fullname);
                assert_ne!(h, 0, "{} {}", d.name, k.fullname);
                let got = desc(c, t, h).unwrap_or_default();
                check_desc(c, t, got, &k.desc, &format!("{} {}", d.name, k.fullname));
                if k.ctaboffset != 0 {
                    assert_eq!(
                        got[11].wrapping_sub(ctab) / 4,
                        k.ctaboffset,
                        "{} {}",
                        d.name,
                        k.fullname
                    );
                }
            }
            let h = by_name(c, t, 0, d.var);
            assert_ne!(h, 0, "{} {}", d.name, d.var);
            for (i, test) in d.tests.iter().enumerate() {
                for count in [test.in_count_min, test.in_count_max] {
                    if count == test.in_count_max && test.in_count_max <= test.in_count_min {
                        continue;
                    }
                    clear(c);
                    assert_eq!(
                        apply(c, t, h, test.in_index, count, test.ty),
                        S_OK,
                        "{} {i}",
                        d.name
                    );
                    let what = format!("{} test {i} count {count}", d.name);
                    if compare_all(c, vs, d.regset, d.start, test.out_count, test.out, &what) != 0 {
                        failures.push(what);
                    }
                }
            }
            assert_eq!(T::Release(c, t), 0);
        }
        assert!(
            failures.is_empty(),
            "{} failures: {failures:#?}",
            failures.len()
        );
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/shader.c test_registerset_defaults (lines 6539-6633) (LGPL-2.1-or-later)
/// test_registerset_defaults: SetDefaults writes each table's default values.
#[test]
fn registerset_defaults() {
    in_own_process(concat!(module_path!(), "::registerset_defaults"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        for d in REGISTERSET_DEFAULTS {
            let t = table(c, d.blob);
            assert_eq!(T::GetDesc(c, t, DESC), S_OK);
            let vs = read(c, DESC + 4) & 0xffff_0000 == 0xfffe_0000;
            clear(c);
            assert_eq!(T::SetDefaults(c, t, 0), D3DERR_INVALIDCALL);
            assert_eq!(T::SetDefaults(c, t, DEV), S_OK, "{}", d.name);
            assert_eq!(
                compare(c, vs, 2, 0, d.float_count, d.floats, d.name),
                0,
                "{} floats",
                d.name
            );
            assert_eq!(
                compare(c, vs, 1, 0, d.int_count, d.ints, d.name),
                0,
                "{} ints",
                d.name
            );
            assert_eq!(
                compare(c, vs, 0, 0, d.bool_count, d.bools, d.name),
                0,
                "{} bools",
                d.name
            );
            assert_eq!(T::Release(c, t), 0);
        }
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/shader.c test_shader_semantics (lines 6634-~6720) (LGPL-2.1-or-later)
/// test_shader_semantics.
#[test]
fn semantics() {
    in_own_process(concat!(module_path!(), "::semantics"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        assert_eq!(D3DXGetShaderInputSemantics(c, 0, 0, 0), D3DERR_INVALIDCALL);
        let b = blob(c, INVALID_1);
        assert_eq!(D3DXGetShaderInputSemantics(c, b, 0, 0), D3DXERR_INVALIDDATA);
        for w in [INVALID_2, INVALID_3, VS_1_1] {
            let b = blob(c, w);
            assert_eq!(D3DXGetShaderInputSemantics(c, b, 0, 0), S_OK);
        }
        assert_eq!(D3DXGetShaderInputSemantics(c, b, DESC, 0), S_OK);
        #[rustfmt::skip]
        let tests: [(&[u32], &[(u32, u32)], &[(u32, u32)]); 6] = [
            (VS_1_1, &[(0, 0), (3, 0), (10, 1), (5, 0)], &[(5, 0), (10, 1), (0, 0), (11, 0), (4, 0)]),
            (VS_2_0, &[(0, 0), (3, 0), (10, 1), (5, 0)], &[(5, 0), (10, 1), (0, 0), (11, 0), (4, 0)]),
            (VS_3_0, &[(0, 0), (3, 0), (10, 1), (5, 0)], &[(0, 0), (10, 1), (5, 0), (11, 0), (4, 0)]),
            (PS_1_1, &[(5, 0), (10, 0)], &[(10, 0)]),
            (PS_2_0, &[(10, 0), (5, 0)], &[(10, 0)]),
            (PS_3_0, &[(10, 1), (3, 0), (5, 0), (11, 0)], &[(10, 0), (10, 1), (10, 2), (10, 3), (12, 0)]),
        ];
        for (i, (w, input, output)) in tests.iter().enumerate() {
            let b = blob(c, w);
            for (f, want) in [
                (
                    D3DXGetShaderInputSemantics as fn(&mut Context, u32, u32, u32) -> u32,
                    input,
                ),
                (D3DXGetShaderOutputSemantics, output),
            ] {
                assert_eq!(f(c, b, 0, OUT), S_OK);
                let n = read(c, OUT);
                assert_eq!(f(c, b, DESC, OUT + 4), S_OK);
                assert_eq!(read(c, OUT + 4), n);
                let got: Vec<(u32, u32)> = (0..n)
                    .map(|j| (read(c, DESC + 8 * j), read(c, DESC + 8 * j + 4)))
                    .collect();
                assert_eq!(got[..], want[..], "test {i}");
            }
        }
    });
}

// provenance: wine-informed dlls/d3dx9_36/shader.c D3DXGetPixelShaderProfile/D3DXGetVertexShaderProfile (borderline: see plans/PROVENANCE_INVENTORY.md)
/// D3DXGet{Pixel,Vertex}ShaderProfile: Wine's choice for each caps case, and the export on
/// winapi's device (shader model 3).
#[test]
fn profiles() {
    in_own_process(concat!(module_path!(), "::profiles"), || {
        assert_eq!(pixel_profile(0xffff_0101, 0, 0), Some("ps_1_1"));
        assert_eq!(pixel_profile(0xffff_0104, 0, 0), Some("ps_1_4"));
        assert_eq!(pixel_profile(0xffff_0200, 0x1f, 22), Some("ps_2_a"));
        assert_eq!(pixel_profile(0xffff_0200, 0x0f, 32), Some("ps_2_0"));
        assert_eq!(pixel_profile(0xffff_0200, 0x10, 32), Some("ps_2_b"));
        assert_eq!(pixel_profile(0xffff_0200, 0x1f, 12), Some("ps_2_0"));
        assert_eq!(pixel_profile(0xffff_0300, 0, 0), Some("ps_3_0"));
        assert_eq!(pixel_profile(0xffff_0105, 0, 0), None);
        assert_eq!(vertex_profile(0xfffe_0101, 0, 0, 0), Some("vs_1_1"));
        assert_eq!(vertex_profile(0xfffe_0200, 4, 24, 13), Some("vs_2_a"));
        assert_eq!(vertex_profile(0xfffe_0200, 1, 24, 13), Some("vs_2_0"));
        assert_eq!(vertex_profile(0xfffe_0200, 4, 23, 13), Some("vs_2_0"));
        assert_eq!(vertex_profile(0xfffe_0300, 0, 0, 0), Some("vs_3_0"));
        assert_eq!(vertex_profile(0xfffe_0000, 0, 0, 0), None);
        let mut ctx = setup();
        let c = &mut ctx;
        assert_eq!(D3DXGetPixelShaderProfile(c, 0), 0);
        assert_eq!(D3DXGetVertexShaderProfile(c, 0), 0);
        let p = D3DXGetPixelShaderProfile(c, DEV);
        assert_eq!(cstr_at(c, p), "ps_3_0");
        assert_eq!(D3DXGetPixelShaderProfile(c, DEV), p, "one string");
        let v = D3DXGetVertexShaderProfile(c, DEV);
        assert_eq!(cstr_at(c, v), "vs_3_0");
    });
}

/// D3DXAssembleShader(FromFileA): refused as a failed assembly; QueryInterface's IIDs.
#[test]
fn assembler_and_qi() {
    in_own_process(concat!(module_path!(), "::assembler_and_qi"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        put_words(c, OUT, &[0xdead_beef, 0xdead_beef]);
        let src = name(c, 0, "vs_1_1\nmov oPos, v0\n");
        assert_eq!(
            D3DXAssembleShader(c, src, 22, 0, 0, 0, OUT, OUT + 4),
            D3DXERR_INVALIDDATA
        );
        assert_eq!((read(c, OUT), read(c, OUT + 4)), (0, 0));
        assert_eq!(
            D3DXAssembleShaderFromFileA(c, 0, 0, 0, 0, OUT, OUT + 4),
            D3DXERR_INVALIDDATA
        );

        let t = table(c, CTAB_BASIC);
        #[rustfmt::skip]
        let iids: [([u8; 16], u32); 4] = [
            ([0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46], S_OK),
            ([0x08, 0xfb, 0xa5, 0x8b, 0x95, 0x51, 0xe2, 0x40, 0xac, 0x58, 0x0d, 0x98, 0x9c, 0x3a, 0x01, 0x02], S_OK),
            ([0x90, 0x31, 0xca, 0x9d, 0xb9, 0x38, 0xc3, 0x4f, 0x92, 0xe3, 0x39, 0xc6, 0xdd, 0xfb, 0x35, 0x8b], S_OK),
            // The d3dx9_43 IID: not this version's.
            ([0x8f, 0x75, 0x3c, 0xab, 0x3e, 0x09, 0x56, 0x43, 0xb7, 0x62, 0x4d, 0xb1, 0x8f, 0x1b, 0x3a, 0x01], 0x8000_4002),
        ];
        let mut refs = 1;
        for (iid, hr) in iids {
            assert!(crate::guest::write_bytes(&mut c.memory, DESC, &iid));
            put_words(c, OUT, &[0]);
            assert_eq!(T::QueryInterface(c, t, DESC, OUT), hr);
            if hr == S_OK {
                refs += 1;
                assert_eq!(read(c, OUT), t);
            }
        }
        for r in (0..refs).rev() {
            assert_eq!(T::Release(c, t), r);
        }
    });
}
