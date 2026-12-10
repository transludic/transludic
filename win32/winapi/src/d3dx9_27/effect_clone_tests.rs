//! ID3DXEffect::CloneEffect of a struct, a texture and a string (review of issue 978), against
//! Microsoft's d3dx9_27 run natively: deusex-web tools/wineprobe/d3dx9_effect_clone_struct.c
//! and its d3dx9_effect_clone_struct.ms-d3dx9_27.txt.
//!
//! ```hlsl
//! struct S { float4 c; float f; }; S s; texture t; string name = "abc";
//! technique T { pass P { } }
//! ```

use super::effect_clone_test_data::CLONE_FX;
use super::image_tests::big_context;
use super::*;
use crate::d3d9;
use crate::test_util::in_own_process;
use runtime::Context;

const DEV: u32 = 0x77;
const SRC: u32 = 0x40_0000;
const STR: u32 = 0x41_0000;
const OUT: u32 = 0x3000;
const BUF: u32 = 0x3100;

fn setup() -> Context {
    let mut ctx = big_context();
    unsafe {
        ID3DXEffect::VTABLE = crate::test_util::RET;
    }
    {
        let mut st = d3d9::lock();
        *st = d3d9::State::default();
        d3d9::reset_states(&mut st, true, 640, 480);
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, SRC, CLONE_FX));
    ctx
}

/// A NUL-terminated guest string at slot `slot`.
fn s(c: &mut Context, slot: u32, text: &str) -> u32 {
    let at = STR + 0x100 * slot;
    let mut v = text.as_bytes().to_vec();
    v.push(0);
    assert!(crate::guest::write_bytes(&mut c.memory, at, &v));
    at
}

/// The texture's reference count (AddRef then Release, as the probe's refs()).
fn refs(c: &mut Context, tex: u32) -> u32 {
    d3d9::addref(tex);
    d3d9::release(c, tex)
}

/// The clone keeps s.c = {5, 6, 7, 8}, s.f = 9.5, t and the string "xyz" ("clone.*" lines);
/// it holds its own reference to t ("clone refs 3", "after source release refs 2", "after
/// clone release refs 1"), and its string pointer is the source's ("string pointers differ
/// 0").
#[test]
fn clone_struct_texture_string() {
    in_own_process(
        concat!(module_path!(), "::clone_struct_texture_string"),
        || {
            let mut ctx = setup();
            let c = &mut ctx;
            let n = CLONE_FX.len() as u32;
            assert_eq!(D3DXCreateEffect(c, DEV, SRC, n, 0, 0, 0, 0, OUT, 0), 0);
            let fx = c.memory.read::<u32>(OUT);
            assert_eq!(
                d3d9::IDirect3DDevice9::CreateTexture(c, DEV, 4, 4, 1, 0, 21, 1, OUT, 0),
                0
            );
            let tex = c.memory.read::<u32>(OUT);
            assert_eq!(refs(c, tex), 1, "new texture refs 1");
            let (sc, sf, t, name) = (
                s(c, 0, "s.c"),
                s(c, 1, "s.f"),
                s(c, 2, "t"),
                s(c, 3, "name"),
            );
            let sc = ID3DXEffect::GetParameterByName(c, fx, 0, sc);
            let sf = ID3DXEffect::GetParameterByName(c, fx, 0, sf);
            for (i, v) in [5.0f32, 6.0, 7.0, 8.0].iter().enumerate() {
                c.memory.write::<f32>(BUF + 4 * i as u32, *v);
            }
            assert_eq!(ID3DXEffect::SetVector(c, fx, sc, BUF), 0);
            assert_eq!(ID3DXEffect::SetFloat(c, fx, sf, 9.5), 0);
            assert_eq!(ID3DXEffect::SetTexture(c, fx, t, tex), 0);
            assert_eq!(refs(c, tex), 2, "SetTexture(t) refs 2");
            let xyz = s(c, 4, "xyz");
            assert_eq!(ID3DXEffect::SetString(c, fx, name, xyz), 0);
            assert_eq!(ID3DXEffect::CloneEffect(c, fx, DEV, OUT), 0);
            let clone = c.memory.read::<u32>(OUT);
            assert_ne!(clone, fx);
            assert_eq!(refs(c, tex), 3, "clone refs 3");
            assert_eq!(ID3DXEffect::GetString(c, fx, name, BUF), 0);
            let s1 = c.memory.read::<u32>(BUF);
            assert_eq!(ID3DXEffect::GetString(c, clone, name, BUF), 0);
            assert_eq!(c.memory.read::<u32>(BUF), s1, "string pointers differ 0");
            ID3DXEffect::Release(c, fx);
            assert_eq!(refs(c, tex), 2, "after source release refs 2");
            let (n0, n1) = (s(c, 0, "s.c"), s(c, 1, "s.f"));
            let sc = ID3DXEffect::GetParameterByName(c, clone, 0, n0);
            let sf = ID3DXEffect::GetParameterByName(c, clone, 0, n1);
            assert_eq!(ID3DXEffect::GetVector(c, clone, sc, BUF), 0);
            let v: Vec<f32> = (0..4).map(|i| c.memory.read::<f32>(BUF + 4 * i)).collect();
            assert_eq!(v, [5.0, 6.0, 7.0, 8.0]);
            assert_eq!(ID3DXEffect::GetFloat(c, clone, sf, BUF), 0);
            assert_eq!(c.memory.read::<f32>(BUF), 9.5);
            assert_eq!(ID3DXEffect::GetTexture(c, clone, t, BUF), 0);
            let got = c.memory.read::<u32>(BUF);
            assert_eq!(got, tex);
            d3d9::release(c, got); // GetTexture's reference
            assert_eq!(ID3DXEffect::GetString(c, clone, name, BUF), 0);
            let p = c.memory.read::<u32>(BUF);
            assert_eq!(c.memory.read_cstr(p), b"xyz");
            ID3DXEffect::Release(c, clone);
            assert_eq!(refs(c, tex), 1, "after clone release refs 1");
        },
    );
}
