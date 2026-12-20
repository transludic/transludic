//! Shader-constant uploads of array, struct and matrix parameters (issues 975, 976), against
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

fn raw(e: &mut Effect, name: &str, from: u32, offset: u32, bytes: u32) {
    let q = p(e, name);
    let data: Vec<u8> = floats(from, bytes / 4)
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    e.set_raw_value(q, &data, offset).unwrap();
}

fn value(e: &Effect, name: &str) -> Vec<f32> {
    let q = p(e, name);
    let bytes = e.get_value(q, e.params[q].bytes).unwrap();
    bytes
        .chunks(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

fn fl(v: &[u32]) -> Vec<f32> {
    v.iter().map(|&x| x as f32).collect()
}

/// Issue 976: SetRawValue transposes matrix-class parameters float by float (whole matrices,
/// and a partial write lands transposed), and copies vectors and structs as given, as
/// Microsoft's d3dx9_27 does ("SetRawValue"/"GetValue"/"raw.c*" lines).
#[test]
fn set_raw_value_transposes_matrices() {
    let mut e = effect();
    set_all(&mut e);
    raw(&mut e, "rb", 501, 0, 128);
    let t = |b: u32| -> Vec<u32> { (0..16).map(|k| b + (k % 4) * 4 + k / 4).collect() };
    assert_eq!(value(&e, "rb"), fl(&[t(501), t(517)].concat()));
    raw(&mut e, "cb", 601, 0, 128);
    assert_eq!(value(&e, "cb"), fl(&[t(601), t(617)].concat()));
    raw(&mut e, "w", 701, 16, 16);
    assert_eq!(
        value(&e, "w"),
        fl(&[1, 2, 3, 4, 701, 702, 703, 704, 9, 10, 11, 12])
    );
    raw(&mut e, "sm", 701, 0, 8);
    assert_eq!(value(&e, "sm"), fl(&[701, 702, 103, 104, 105, 106]));
    raw(&mut e, "st", 701, 0, 16);
    assert_eq!(
        value(&e, "st"),
        fl(&[701, 702, 703, 704, 405, 406, 407, 408])
    );
    raw(&mut e, "rb", 801, 64, 64);
    assert_eq!(value(&e, "rb"), fl(&[t(501), t(801)].concat()));
    // A partial write (row 1 of matrix 0) lands in column 1.
    raw(&mut e, "rb", 801, 16, 16);
    #[rustfmt::skip]
    let rb0 = [501, 801, 509, 513, 502, 802, 510, 514, 503, 803, 511, 515, 504, 804, 512, 516];
    assert_eq!(value(&e, "rb"), fl(&[&rb0[..], &t(801)].concat()));
    // 144 bytes into rb (128): rb whole from 801.., then 16 more (the probe's m[32..36] =
    // 901..904). Microsoft's excess goes into w[0] (raw.c16 901 902 903 904: its storage puts
    // w after rb) and leaves the struct st after rb as it was; ours stops at the struct and
    // drops it (faked!), so w[0] keeps 1 2 3 4. Known divergence, issue 1238.
    let mut m = floats(801, 32);
    m.extend(floats(901, 4));
    let data: Vec<u8> = m.iter().flat_map(|w| w.to_le_bytes()).collect();
    let q = p(&e, "rb");
    e.set_raw_value(q, &data, 0).unwrap();
    assert_eq!(value(&e, "rb"), fl(&[t(801), t(817)].concat()));
    // The uploads after it, Microsoft's "raw.c*" lines: cb (column-major registers) comes back
    // untransposed, rb as stored.
    let r = vs_regs(&mut e);
    let regs: Vec<f32> = r.iter().flatten().copied().collect();
    assert_eq!(regs[..32], fl(&(601..633).collect::<Vec<_>>())[..]);
    assert_eq!(regs[32..64], fl(&[t(801), t(817)].concat())[..]);
    // Issue 1238 (known divergence): Microsoft's c16 is 901 902 903 904. When this fails
    // the divergence is gone: assert Microsoft's value instead.
    assert_eq!(regs[64..68], fl(&[1, 2, 3, 4])[..], "issue 1238 changed");
    assert_ne!(regs[64..68], fl(&[901, 902, 903, 904])[..]);
    #[rustfmt::skip]
    let rest = [
        701, 702, 703, 704, 9, 10, 11, 12, 701, 702, 0, 0, 103, 104, 0, 0, 105, 106, 0, 0,
        701, 702, 703, 704, 405, 406, 407, 408,
    ];
    assert_eq!(regs[68..96], fl(&rest)[..]);
}

/// An offset past the named parameter's end, inside the next one: Microsoft's d3dx9_27 answers
/// S_OK and changes no parameter ("SetRawValue(w,56,8)" and "(w,72,16)": GetValue of w, sm,
/// cb, rb and st as before); ours writes nothing either.
#[test]
fn set_raw_value_offset_past_the_parameter() {
    let mut e = effect();
    set_all(&mut e);
    let before: Vec<Vec<f32>> = ["w", "sm", "cb", "rb", "st"]
        .iter()
        .map(|n| value(&e, n))
        .collect();
    raw(&mut e, "w", 1001, 56, 8);
    raw(&mut e, "w", 1001, 72, 16);
    let after: Vec<Vec<f32>> = ["w", "sm", "cb", "rb", "st"]
        .iter()
        .map(|n| value(&e, n))
        .collect();
    assert_eq!(after, before);
    let w = p(&e, "w");
    assert_eq!(e.raw_room(w, 56, 8).unwrap(), (0, None));
}
