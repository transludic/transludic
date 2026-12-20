//! ID3DXEffect GetPassDesc, CloneEffect and technique lookup by name (issues 977-979), against
//! Microsoft's d3dx9_27 run natively: deusex-web tools/wineprobe/d3dx9_effect_misc.c and its
//! d3dx9_effect_misc.ms-d3dx9_27.txt.
//!
//! ```hlsl
//! float4 Diffuse = {1, 2, 3, 4}; float4x4 m; int n = 7; texture t;
//! technique Diffuse < int a = 3; > { pass P { ... } }  technique Other { pass P { ... } }
//! ```

use super::effect_misc_test_data::MISC_FX;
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
const D3DXFX_LARGEADDRESSAWARE: u32 = 1 << 17;

fn setup() -> Context {
    let mut ctx = big_context();
    unsafe {
        ID3DXEffect::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DVertexShader9::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DPixelShader9::VTABLE = crate::test_util::RET;
    }
    {
        let mut st = d3d9::lock();
        *st = d3d9::State::default();
        d3d9::reset_states(&mut st, true, 640, 480);
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, SRC, MISC_FX));
    ctx
}

fn create(c: &mut Context, flags: u32) -> u32 {
    let n = MISC_FX.len() as u32;
    assert_eq!(D3DXCreateEffect(c, DEV, SRC, n, 0, 0, flags, 0, OUT, 0), 0);
    c.memory.read::<u32>(OUT)
}

/// A NUL-terminated guest string (one slot per name).
fn s(c: &mut Context, name: &str) -> u32 {
    let at = STR + 0x100 * (name.len() as u32 + name.as_bytes()[0] as u32 % 16);
    let mut v = name.as_bytes().to_vec();
    v.push(0);
    assert!(crate::guest::write_bytes(&mut c.memory, at, &v));
    at
}

fn floats(c: &mut Context, at: u32, v: &[f32]) {
    for (i, f) in v.iter().enumerate() {
        c.memory.write::<f32>(at + 4 * i as u32, *f);
    }
}

fn read_floats(c: &Context, at: u32, n: u32) -> Vec<f32> {
    (0..n).map(|i| c.memory.read::<f32>(at + 4 * i)).collect()
}

/// Issue 977: GetPassDesc hands out the same shader pointer each call ("GetPassDesc.again ...
/// same vs 1"), the bytecode's first dword 0xfffe0200 (vs_2_0); no pixel shader.
#[test]
fn pass_desc_code_is_stable() {
    in_own_process(
        concat!(module_path!(), "::pass_desc_code_is_stable"),
        || {
            let mut ctx = setup();
            let c = &mut ctx;
            let fx = create(c, 0);
            let other = s(c, "Other");
            let pass = ID3DXEffect::GetPass(c, fx, other, 0);
            assert_ne!(pass, 0);
            assert_eq!(ID3DXEffect::GetPassDesc(c, fx, pass, BUF), 0);
            let [_, _, vs1, ps1] = c.memory.read::<[u32; 4]>(BUF);
            assert_eq!(ID3DXEffect::GetPassDesc(c, fx, pass, BUF), 0);
            let [_, _, vs2, ps2] = c.memory.read::<[u32; 4]>(BUF);
            assert_ne!(vs1, 0);
            assert_eq!((vs1, ps1, ps2), (vs2, 0, 0));
            assert_eq!(c.memory.read::<u32>(vs1), 0xfffe_0200);
            ID3DXEffect::Release(c, fx);
        },
    );
}

/// Issue 979: SetTechnique by a name a parameter also has ("SetTechnique(Diffuse)=0", current
/// is that technique), and by name on a D3DXFX_LARGEADDRESSAWARE effect ("laa.SetTechnique(
/// Other)=0").
#[test]
fn technique_by_name() {
    in_own_process(concat!(module_path!(), "::technique_by_name"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let fx = create(c, 0);
        let (diffuse, other) = (s(c, "Diffuse"), s(c, "Other"));
        assert_eq!(ID3DXEffect::SetTechnique(c, fx, other), 0);
        assert_eq!(ID3DXEffect::SetTechnique(c, fx, diffuse), 0);
        let t = ID3DXEffect::GetTechniqueByName(c, fx, diffuse);
        assert_ne!(t, 0);
        assert_eq!(ID3DXEffect::GetCurrentTechnique(c, fx), t);
        let laa = create(c, D3DXFX_LARGEADDRESSAWARE);
        assert_eq!(ID3DXEffect::SetTechnique(c, laa, other), 0);
        let h = ID3DXEffect::GetTechniqueByName(c, laa, other);
        assert_eq!(ID3DXEffect::SetTechnique(c, laa, h), 0);
    });
}

/// Issue 978: a clone keeps the source's values ("clone.*" lines equal "src.*").
#[test]
fn clone_keeps_values() {
    in_own_process(concat!(module_path!(), "::clone_keeps_values"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let fx = create(c, 0);
        let (diffuse, m, n, t) = (s(c, "Diffuse"), s(c, "m"), s(c, "n"), s(c, "t"));
        floats(c, BUF, &[5.0, 6.0, 7.0, 8.0]);
        assert_eq!(ID3DXEffect::SetVector(c, fx, diffuse, BUF), 0);
        let mv: Vec<f32> = (10..26).map(|v| v as f32).collect();
        floats(c, BUF, &mv);
        assert_eq!(ID3DXEffect::SetMatrix(c, fx, m, BUF), 0);
        assert_eq!(ID3DXEffect::SetInt(c, fx, n, 9), 0);
        let tex = 0x0050_0000;
        assert_eq!(ID3DXEffect::SetTexture(c, fx, t, tex), 0);
        assert_eq!(ID3DXEffect::CloneEffect(c, fx, DEV, OUT), 0);
        let clone = c.memory.read::<u32>(OUT);
        assert_ne!(clone, fx);
        assert_eq!(ID3DXEffect::GetVector(c, clone, diffuse, BUF), 0);
        assert_eq!(read_floats(c, BUF, 4), [5.0, 6.0, 7.0, 8.0]);
        assert_eq!(ID3DXEffect::GetMatrix(c, clone, m, BUF), 0);
        assert_eq!(read_floats(c, BUF, 16), mv);
        assert_eq!(ID3DXEffect::GetInt(c, clone, n, BUF), 0);
        assert_eq!(c.memory.read::<i32>(BUF), 9);
        assert_eq!(ID3DXEffect::GetTexture(c, clone, t, BUF), 0);
        assert_eq!(c.memory.read::<u32>(BUF), tex);
    });
}
