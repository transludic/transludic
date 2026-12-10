// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The store round-trip tests use Wine's CTAB_BASIC test data (shader_test_data.rs, from Wine's
// dlls/d3dx9_36/tests/shader.c; found by the provenance review); the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// provenance-begin: wine-data dlls/d3dx9_36/tests/shader.c ctab_basic / ctab_basic_expected (via shader_test_data.rs) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
//! The shader store: deusex-web tools/shadercap/golden.json's key vectors through the exports
//! (each served from a store file named by its golden key), store round trips (a .cso with a
//! constant table, an .fxo, a .pp), the miss path (E_FAIL and an error buffer, as Wine's failed
//! compile), the FromFileA variants, and SrcDataLen 0 (issue 352).

use super::image_tests::big_context;
use super::shader_test_data::{CTAB_BASIC, CTAB_BASIC_EXPECTED};
use super::store_golden::VECTORS;
use super::tests::TINY;
use super::*;
use crate::d3d9;
use crate::test_util::in_own_process;
use runtime::Context;

const DEV: u32 = 0x77;
const SRC: u32 = 0x40_0000;
const DEFS: u32 = 0x41_0000;
const FUNC: u32 = 0x42_0000;
const PROF: u32 = 0x42_0100;
const NAME: u32 = 0x42_0200;
const OUT: u32 = 0x3000;
const ERR: u32 = 0x3004;
const CT: u32 = 0x3008;

/// A test process whose store is `<temp>/theseus-store-<pid>` (the current directory is the
/// temporary directory, so the guest path is relative).
fn setup() -> (Context, std::path::PathBuf) {
    let ctx = big_context();
    unsafe {
        ID3DXEffect::VTABLE = crate::test_util::RET;
        ID3DXEffectCompiler::VTABLE = crate::test_util::RET;
        ID3DXConstantTable::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DVertexShader9::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DPixelShader9::VTABLE = crate::test_util::RET;
    }
    let mut st = d3d9::lock();
    *st = d3d9::State::default();
    d3d9::reset_states(&mut st, true, 640, 480);
    drop(st);
    let tmp = std::env::temp_dir();
    assert!(std::env::set_current_dir(&tmp).is_ok());
    let name = format!("theseus-store-{}", std::process::id());
    unsafe { envvar::set_var("THESEUS_FX_STORE", &name) };
    let dir = tmp.join(name);
    assert!(std::fs::create_dir_all(&dir).is_ok());
    (ctx, dir)
}

fn put(ctx: &mut Context, addr: u32, b: &[u8]) {
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, b));
}

fn cstr(ctx: &mut Context, addr: u32, b: &[u8]) -> u32 {
    let mut v = b.to_vec();
    v.push(0);
    put(ctx, addr, &v);
    addr
}

/// A D3DXMACRO list at DEFS (strings after it); 0 for None.
fn defines(ctx: &mut Context, d: Option<&[(&[u8], Option<&[u8]>)]>) -> u32 {
    let Some(d) = d else {
        return 0;
    };
    let mut strings = DEFS.wrapping_add((d.len() as u32).wrapping_add(1).wrapping_mul(8));
    let mut list = Vec::new();
    for (n, v) in d {
        let np = cstr(ctx, strings, n);
        strings = strings.wrapping_add(n.len() as u32).wrapping_add(1);
        let vp = match v {
            Some(v) => {
                let p = cstr(ctx, strings, v);
                strings = strings.wrapping_add(v.len() as u32).wrapping_add(1);
                p
            }
            None => 0,
        };
        list.extend([np, vp]);
    }
    list.extend([0, 0]);
    let b: Vec<u8> = list.iter().flat_map(|w| w.to_le_bytes()).collect();
    put(ctx, DEFS, &b);
    DEFS
}

fn opt(ctx: &mut Context, addr: u32, s: Option<&[u8]>) -> u32 {
    s.map_or(0, |s| cstr(ctx, addr, s))
}

fn read(ctx: &Context, a: u32) -> u32 {
    ctx.memory.read(a)
}

fn buffer(ctx: &mut Context, b: u32) -> Vec<u8> {
    let p = ID3DXBuffer::GetBufferPointer(ctx, b);
    let n = ID3DXBuffer::GetBufferSize(ctx, b);
    crate::guest::bytes(&ctx.memory, p, n as usize)
        .map(<[u8]>::to_vec)
        .unwrap_or_default()
}

/// A file in the current (temporary) directory, its guest name at NAME.
fn file(ctx: &mut Context, data: &[u8]) -> (u32, std::path::PathBuf) {
    let name = format!("theseus-store-src-{}.hlsl", std::process::id());
    let path = std::env::temp_dir().join(&name);
    assert!(std::fs::write(&path, data).is_ok());
    (cstr(ctx, NAME, name.as_bytes()), path)
}

/// Each golden vector: its key's store file present, the API it names finds it.
#[test]
fn golden_vectors() {
    in_own_process(concat!(module_path!(), "::golden_vectors"), || {
        let (mut ctx, dir) = setup();
        let c = &mut ctx;
        for v in VECTORS {
            put(c, SRC, v.source);
            let defs = defines(c, v.defines);
            let fun = opt(c, FUNC, v.function);
            let prof = opt(c, PROF, v.profile);
            let len = v.source.len() as u32;
            let read_defs = super::read_defines(c, defs);
            // The Rust key function on what the exports read (S() is Memory::read_str).
            let key = match v.kind {
                "shader" => store::shader_key(
                    v.source,
                    &read_defs,
                    v.key_flags,
                    &v.function.map_or(String::new(), |_| c.memory.read_str(fun)),
                    &v.profile.map_or(String::new(), |_| c.memory.read_str(prof)),
                ),
                _ => store::key(v.source, &read_defs, v.key_flags),
            };
            assert_eq!(key, v.key, "{}", v.name);

            // The export, served by the store file of the golden key.
            let fixture: Vec<u8> = match v.ext {
                "fxo" => TINY.to_vec(),
                "cso" => CTAB_BASIC.iter().flat_map(|w| w.to_le_bytes()).collect(),
                _ => b"preprocessed".to_vec(),
            };
            let store_file = dir.join(format!("{}.{}", v.key, v.ext));
            assert!(std::fs::write(&store_file, &fixture).is_ok());
            c.memory.write::<[u32; 3]>(OUT, [0; 3]);
            let hr = match v.api {
                "D3DXCreateEffect" => {
                    D3DXCreateEffect(c, DEV, SRC, len, defs, 0, v.flags, 0, OUT, ERR)
                }
                "D3DXCreateEffectFromFileA" => {
                    let (n, p) = file(c, v.source);
                    let hr = D3DXCreateEffectFromFileA(c, DEV, n, defs, 0, v.flags, 0, OUT, ERR);
                    let _ = std::fs::remove_file(p);
                    hr
                }
                "D3DXCreateEffectCompiler" => {
                    assert_eq!(
                        D3DXCreateEffectCompiler(c, SRC, len, defs, 0, v.flags, CT, ERR),
                        S_OK
                    );
                    let comp = read(c, CT);
                    let hr = ID3DXEffectCompiler::CompileEffect(c, comp, 0, OUT, ERR);
                    let b = read(c, OUT);
                    assert_eq!(buffer(c, b), fixture, "{}", v.name);
                    hr
                }
                "D3DXCompileShader" => {
                    D3DXCompileShader(c, SRC, len, defs, 0, fun, prof, v.flags, OUT, ERR, 0)
                }
                "D3DXCompileShaderFromFileW" => {
                    // (FromFileA here: the key is the file's bytes either way.)
                    let (n, p) = file(c, v.source);
                    let hr =
                        D3DXCompileShaderFromFileA(c, n, defs, 0, fun, prof, v.flags, OUT, ERR, 0);
                    let _ = std::fs::remove_file(p);
                    hr
                }
                "D3DXPreprocessShader" => D3DXPreprocessShader(c, SRC, len, defs, 0, OUT, ERR),
                other => {
                    assert_eq!(other, "", "no export for this api");
                    E_FAIL
                }
            };
            let _ = std::fs::remove_file(&store_file);
            if v.source.is_empty()
                && v.api.starts_with("D3DXCreateEffect")
                && v.api != "D3DXCreateEffectCompiler"
            {
                // Wine's D3DXCreateEffectEx fails a 0-length source before any compile, so
                // this key is never looked up by the effect APIs (issue 352).
                assert_eq!(hr, E_FAIL, "{}", v.name);
                continue;
            }
            assert_eq!(hr, S_OK, "{}", v.name);
            assert_ne!(read(c, OUT), 0, "{}", v.name);
            assert_eq!(read(c, ERR), 0, "{}", v.name);
        }
        let _ = std::fs::remove_dir_all(dir);
    });
}

/// Round trips: a .cso with its constant table, a .pp with Wine's terminator, an .fxo
/// through CreateEffectFromFileA from a compiled effect file (no store: civ4's case).
#[test]
fn round_trip() {
    in_own_process(concat!(module_path!(), "::round_trip"), || {
        let (mut ctx, dir) = setup();
        let c = &mut ctx;
        let src = b"float4 main() : POSITION { return 0; }";
        put(c, SRC, src);
        let fun = cstr(c, FUNC, b"main");
        let prof = cstr(c, PROF, b"vs_3_0");
        let key = store::shader_key(src, &[], 0, "main", "vs_3_0");
        let cso: Vec<u8> = CTAB_BASIC.iter().flat_map(|w| w.to_le_bytes()).collect();
        assert!(std::fs::write(dir.join(format!("{key}.cso")), &cso).is_ok());
        let n = src.len() as u32;
        assert_eq!(
            D3DXCompileShader(c, SRC, n, 0, 0, fun, prof, 0, OUT, ERR, CT),
            S_OK
        );
        let b = read(c, OUT);
        assert_eq!(buffer(c, b), cso);
        let t = read(c, CT);
        assert_ne!(t, 0);
        assert_eq!(ID3DXConstantTable::GetDesc(c, t, 0x3100), S_OK);
        assert_eq!(read(c, 0x3108) as usize, CTAB_BASIC_EXPECTED.len());
        // No outputs asked for: still S_OK.
        assert_eq!(
            D3DXCompileShader(c, SRC, n, 0, 0, fun, prof, 0, 0, 0, 0),
            S_OK
        );

        let pkey = store::key(src, &[], 0);
        assert!(std::fs::write(dir.join(format!("{pkey}.pp")), b"text").is_ok());
        assert_eq!(D3DXPreprocessShader(c, SRC, n, 0, 0, OUT, ERR), S_OK);
        let b = read(c, OUT);
        assert_eq!(buffer(c, b), b"text\0");

        // A compiled effect file needs no store.
        let (name, p) = file(c, TINY);
        assert_eq!(
            D3DXCreateEffectFromFileA(c, DEV, name, 0, 0, 0, 0, OUT, ERR),
            S_OK
        );
        assert_ne!(read(c, OUT), 0);
        let _ = std::fs::remove_file(p);
        let _ = std::fs::remove_dir_all(dir);
    });
}

/// A miss: E_FAIL, no output, an error buffer naming the key (and a store-miss report).
#[test]
fn miss() {
    in_own_process(concat!(module_path!(), "::miss"), || {
        let (mut ctx, dir) = setup();
        let c = &mut ctx;
        let src = b"float4 ps() : COLOR { return 1; }";
        put(c, SRC, src);
        let n = src.len() as u32;
        let fun = cstr(c, FUNC, b"ps");
        let prof = cstr(c, PROF, b"ps_2_0");
        c.memory.write::<[u32; 3]>(OUT, [0xdead; 3]);
        assert_eq!(
            D3DXCompileShader(c, SRC, n, 0, 0, fun, prof, 0, OUT, ERR, CT),
            E_FAIL
        );
        assert_eq!(read(c, OUT), 0);
        let key = store::shader_key(src, &[], 0, "ps", "ps_2_0");
        let e = read(c, ERR);
        let msg = String::from_utf8(buffer(c, e)).unwrap_or_default();
        assert!(msg.contains(&key), "{msg}");
        assert_eq!(D3DXPreprocessShader(c, SRC, n, 0, 0, OUT, ERR), E_FAIL);
        assert_ne!(read(c, ERR), 0);
        // An HLSL effect the store lacks.
        assert_eq!(
            D3DXCreateEffect(c, DEV, SRC, n, 0, 0, 0, 0, OUT, ERR),
            E_FAIL
        );
        assert_eq!(read(c, OUT), 0);
        let e = read(c, ERR);
        assert!(
            String::from_utf8(buffer(c, e))
                .unwrap_or_default()
                .contains("fxo")
        );
        let _ = std::fs::remove_dir_all(dir);
    });
}

/// The FromFileA variants' argument and file checks (Wine's answers).
#[test]
fn from_file() {
    in_own_process(concat!(module_path!(), "::from_file"), || {
        let (mut ctx, dir) = setup();
        let c = &mut ctx;
        let fun = cstr(c, FUNC, b"main");
        let prof = cstr(c, PROF, b"vs_2_0");
        assert_eq!(
            D3DXCompileShaderFromFileA(c, 0, 0, 0, fun, prof, 0, OUT, ERR, 0),
            D3DXERR_INVALIDDATA
        );
        assert_eq!(
            D3DXPreprocessShaderFromFileA(c, 0, 0, 0, OUT, ERR),
            D3DXERR_INVALIDDATA
        );
        assert_eq!(
            D3DXCreateEffectFromFileA(c, DEV, 0, 0, 0, 0, 0, OUT, ERR),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateEffectCompilerFromFileA(c, 0, 0, 0, 0, OUT, ERR),
            D3DERR_INVALIDCALL
        );
        let missing = cstr(c, NAME, b"theseus-store-no-such-file.hlsl");
        assert_eq!(
            D3DXCompileShaderFromFileA(c, missing, 0, 0, fun, prof, 0, OUT, ERR, 0),
            D3DXERR_INVALIDDATA
        );
        assert_eq!(
            D3DXPreprocessShaderFromFileA(c, missing, 0, 0, OUT, ERR),
            D3DXERR_INVALIDDATA
        );
        assert_eq!(
            D3DXCreateEffectFromFileA(c, DEV, missing, 0, 0, 0, 0, OUT, ERR),
            D3DXERR_INVALIDDATA
        );
        assert_eq!(
            D3DXCreateEffectFromFileA(c, 0, missing, 0, 0, 0, 0, OUT, ERR),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateEffectCompilerFromFileA(c, missing, 0, 0, 0, OUT, ERR),
            D3DXERR_INVALIDDATA
        );

        // An empty file: read as empty by the include path (a compile of nothing, a miss),
        // unmappable for D3DXCreateEffectCompilerFromFileA.
        let (name, p) = file(c, b"");
        assert_eq!(
            D3DXCompileShaderFromFileA(c, name, 0, 0, fun, prof, 0, OUT, ERR, 0),
            E_FAIL
        );
        assert_eq!(
            D3DXCreateEffectCompilerFromFileA(c, name, 0, 0, 0, OUT, ERR),
            D3DXERR_INVALIDDATA
        );
        // D3DXCreateEffect of a 0-length source: E_FAIL (Wine's D3DXCreateEffectEx).
        assert_eq!(
            D3DXCreateEffectFromFileA(c, DEV, name, 0, 0, 0, 0, OUT, ERR),
            E_FAIL
        );
        let _ = std::fs::remove_file(p);

        // A source file: its key is the file's bytes, served from the store.
        let src = b"float4 main() : POSITION { return 0; }";
        let (name, p) = file(c, src);
        let key = store::shader_key(src, &[], 0, "main", "vs_2_0");
        assert!(
            std::fs::write(
                dir.join(format!("{key}.cso")),
                [0, 2, 0xfe, 0xff, 0xff, 0xff, 0, 0]
            )
            .is_ok()
        );
        assert_eq!(
            D3DXCompileShaderFromFileA(c, name, 0, 0, fun, prof, 0, OUT, ERR, 0),
            S_OK
        );
        let pkey = store::key(src, &[], 0);
        assert!(std::fs::write(dir.join(format!("{pkey}.pp")), b"pp").is_ok());
        assert_eq!(D3DXPreprocessShaderFromFileA(c, name, 0, 0, OUT, ERR), S_OK);
        let ekey = store::key(src, &[], 0x8);
        assert!(std::fs::write(dir.join(format!("{ekey}.fxo")), TINY).is_ok());
        assert_eq!(
            D3DXCreateEffectCompilerFromFileA(c, name, 0, 0, 0x8, CT, ERR),
            S_OK
        );
        let comp = read(c, CT);
        assert_eq!(
            ID3DXEffectCompiler::CompileEffect(c, comp, 0, OUT, ERR),
            S_OK
        );
        let b = read(c, OUT);
        assert_eq!(buffer(c, b), TINY);
        let _ = std::fs::remove_file(p);
        let _ = std::fs::remove_dir_all(dir);
    });
}

/// SrcDataLen 0 is an empty source (issue 352): D3DXCreateEffect fails it (E_FAIL, Wine),
/// D3DXCompileShader and D3DXCreateEffectCompiler key the empty source, not the C string.
#[test]
fn length_zero() {
    in_own_process(concat!(module_path!(), "::length_zero"), || {
        let (mut ctx, dir) = setup();
        let c = &mut ctx;
        let src = cstr(c, SRC, b"technique t {}");
        assert_eq!(
            D3DXCreateEffect(c, DEV, src, 0, 0, 0, 0, 0, OUT, ERR),
            E_FAIL
        );
        assert_eq!(
            D3DXCreateEffect(c, DEV, src, 14, 0, 0, 0, 0, 0, 0),
            S_OK,
            "NULL effect: D3D_OK"
        );
        assert_eq!(
            D3DXCreateEffect(c, 0, src, 14, 0, 0, 0, 0, OUT, 0),
            D3DERR_INVALIDCALL
        );
        let fun = cstr(c, FUNC, b"main");
        let prof = cstr(c, PROF, b"vs_2_0");
        let key = store::shader_key(b"", &[], 0, "main", "vs_2_0");
        assert!(
            std::fs::write(
                dir.join(format!("{key}.cso")),
                [0, 2, 0xfe, 0xff, 0xff, 0xff, 0, 0]
            )
            .is_ok()
        );
        assert_eq!(
            D3DXCompileShader(c, src, 0, 0, 0, fun, prof, 0, OUT, ERR, 0),
            S_OK
        );
        let ekey = store::key(b"", &[], 0);
        assert!(std::fs::write(dir.join(format!("{ekey}.fxo")), TINY).is_ok());
        assert_eq!(D3DXCreateEffectCompiler(c, src, 0, 0, 0, 0, CT, ERR), S_OK);
        let comp = read(c, CT);
        assert_eq!(
            ID3DXEffectCompiler::CompileEffect(c, comp, 0, OUT, ERR),
            S_OK
        );
        let b = read(c, OUT);
        assert_eq!(buffer(c, b), TINY);
        let _ = std::fs::remove_dir_all(dir);
    });
}
// provenance-end
