//! Shader-constant uploads of array, struct and matrix parameters (issue 975), against
//! Microsoft's d3dx9_27 run natively: deusex-web tools/wineprobe/d3dx9_effect_consts.c and its
//! d3dx9_effect_consts.ms-d3dx9_27.txt (the device's vertex shader constants after BeginPass).
//!
//! ```hlsl
//! float4 w[3]; float2 sm[3]; float4x4 cb[2]; row_major float4x4 rb[2];
//! struct S { float4 a; float4 b; }; S st;
//! ```

use super::effect_consts_test_data::CONSTS_FX;
use super::fx::{Effect, Op};

fn effect() -> Effect {
    let mut e = Effect::parse(CONSTS_FX).unwrap();
    // Stand-ins for the shader objects the caller creates.
    for id in std::mem::take(&mut e.pending) {
        if let Some(p) = e.objects[id].param {
            if e.params[p].bytes >= 4 {
                let off = e.params[p].data;
                e.set_word(off, 0x1000 + id as u32);
            }
        }
    }
    e
}

fn p(e: &Effect, name: &str) -> usize {
    e.get_parameter_by_name(None, name).unwrap()
}

fn floats(from: u32, n: u32) -> Vec<u32> {
    (from..from + n).map(|v| (v as f32).to_bits()).collect()
}

/// The vertex shader float registers c0..c23 after applying the pass (every op since a reset).
fn vs_regs(e: &mut Effect) -> Vec<[f32; 4]> {
    let mut r = vec![[0f32; 4]; 24];
    for op in e.apply_pass(0, 0, true) {
        if let Op::Const(false, 0, index, words) = op {
            for (k, w) in words.iter().enumerate() {
                let (reg, comp) = (index as usize + k / 4, k % 4);
                if let Some(slot) = r.get_mut(reg) {
                    slot[comp] = f32::from_bits(*w);
                }
            }
        }
    }
    r
}

fn set_all(e: &mut Effect) {
    let (w, sm, st) = (p(e, "w"), p(e, "sm"), p(e, "st"));
    e.set_array(w, &floats(1, 12), super::fx::PT_FLOAT).unwrap();
    e.set_array(sm, &floats(101, 6), super::fx::PT_FLOAT)
        .unwrap();
    for (name, base) in [("cb", 201), ("rb", 301)] {
        let q = p(e, name);
        let f = floats(base, 32);
        let ms: Vec<[u32; 16]> = f.chunks(16).map(|c| c.try_into().unwrap()).collect();
        e.set_matrix_array(q, &ms, false).unwrap();
    }
    let bytes: Vec<u8> = floats(401, 8)
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    e.set_value(st, &bytes).unwrap();
}

/// Issue 975: every array element and struct member reaches its registers, as with
/// Microsoft's d3dx9_27 ("set.c*" lines).
#[test]
fn arrays_and_structs_upload_every_element() {
    let mut e = effect();
    set_all(&mut e);
    let r = vs_regs(&mut e);
    #[rustfmt::skip]
    let want: [[f32; 4]; 24] = [
        [201., 205., 209., 213.], [202., 206., 210., 214.], [203., 207., 211., 215.], [204., 208., 212., 216.],
        [217., 221., 225., 229.], [218., 222., 226., 230.], [219., 223., 227., 231.], [220., 224., 228., 232.],
        [301., 302., 303., 304.], [305., 306., 307., 308.], [309., 310., 311., 312.], [313., 314., 315., 316.],
        [317., 318., 319., 320.], [321., 322., 323., 324.], [325., 326., 327., 328.], [329., 330., 331., 332.],
        [1., 2., 3., 4.], [5., 6., 7., 8.], [9., 10., 11., 12.],
        [101., 102., 0., 0.], [103., 104., 0., 0.], [105., 106., 0., 0.],
        [401., 402., 403., 404.], [405., 406., 407., 408.],
    ];
    for (i, (got, want)) in r.iter().zip(want.iter()).enumerate() {
        assert_eq!(got, want, "c{i}");
    }
}

