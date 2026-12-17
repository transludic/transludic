//! ID3DXEffect::SetRawValue through structs and past a parameter's end (issue 976, review),
//! against Microsoft's d3dx9_27 run natively: deusex-web tools/wineprobe/d3dx9_effect_raw.c
//! and its d3dx9_effect_raw.ms-d3dx9_27.txt ("GetValue" lines).
//!
//! ```hlsl
//! struct SM { float4x4 mm; float4 v; }; SM sm; SM sa[2]; float4x4 a; float4 b; float4 c;
//! ```

use super::effect_raw_test_data::RAW_FX;
use super::fx::Effect;

fn p(e: &Effect, name: &str) -> usize {
    e.get_parameter_by_name(None, name).unwrap()
}

fn raw(e: &mut Effect, name: &str, from: u32, offset: u32, bytes: u32) {
    let q = p(e, name);
    let data: Vec<u8> = (from..from + bytes / 4)
        .flat_map(|v| (v as f32).to_le_bytes())
        .collect();
    e.set_raw_value(q, &data, offset).unwrap();
}

fn value(e: &Effect, name: &str) -> Vec<u32> {
    let q = p(e, name);
    let bytes = e.get_value(q, e.params[q].bytes).unwrap();
    bytes
        .chunks(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()) as u32)
        .collect()
}

/// A 4x4 matrix `b..b+15` as Microsoft stores it from a raw write: transposed.
fn t(b: u32) -> Vec<u32> {
    (0..16).map(|k| b + (k % 4) * 4 + k / 4).collect()
}

/// Every parameter's value, as the probe's "GetValue" lines print them after each step.
fn all(e: &Effect) -> [Vec<u32>; 5] {
    ["sm", "sa", "a", "b", "c"].map(|n| value(e, n))
}

#[test]
fn struct_members_and_past_the_end() {
    let mut e = Effect::parse(RAW_FX).unwrap();
    // Through a struct's handle: its matrix member transposed, its vector as given. An array
    // of structs, then a write from inside element 1's matrix (rows 1-3 -> columns).
    raw(&mut e, "sm", 1, 0, 80);
    raw(&mut e, "sa", 101, 0, 160);
    raw(&mut e, "sa", 201, 96, 48);
    let sm = [t(1), vec![17, 18, 19, 20]].concat();
    #[rustfmt::skip]
    let e1 = [121, 201, 205, 209, 122, 202, 206, 210, 123, 203, 207, 211, 124, 204, 208, 212];
    let sa = [
        t(101),
        vec![117, 118, 119, 120],
        e1.to_vec(),
        vec![137, 138, 139, 140],
    ]
    .concat();
    assert_eq!(
        all(&e),
        [sm.clone(), sa.clone(), vec![0; 16], vec![0; 4], vec![0; 4]]
    );
    // Past the end: a (64 bytes) written with 96 goes on into b and c, as given.
    raw(&mut e, "a", 301, 0, 96);
    let (a, b) = (t(301), vec![317, 318, 319, 320]);
    assert_eq!(
        all(&e),
        [
            sm.clone(),
            sa.clone(),
            a.clone(),
            b,
            vec![321, 322, 323, 324]
        ]
    );
    raw(&mut e, "b", 401, 0, 32);
    let b = vec![401, 402, 403, 404];
    assert_eq!(
        all(&e),
        [
            sm.clone(),
            sa.clone(),
            a.clone(),
            b.clone(),
            vec![405, 406, 407, 408]
        ]
    );
    // Past the effect's last value: what fits is written. Microsoft wraps the rest into sm,
    // its storage's next (GetValue(sm) 503 5 9 13 504 ...: sm.mm's column 0 rows 0-1); ours
    // drops it (logged as faked), so sm stays. Known divergence, issue 1238: when the sm
    // assert fails the divergence is gone, assert Microsoft's sm instead.
    raw(&mut e, "c", 501, 8, 16);
    let [sm_now, sa_now, a_now, b_now, c_now] = all(&e);
    assert_eq!(
        (sa_now, a_now, b_now, c_now),
        (sa, a, b, vec![405, 406, 501, 502])
    );
    assert_eq!(sm_now, sm, "issue 1238 changed");
    assert_ne!(sm_now.get(..4), Some(&[503, 5, 9, 13][..]));
}

/// An oversize write into the last parameter. Ours writes c's own bytes and drops the rest: the
/// storage after c (annotations, state values) is left alone by policy, and sm too, where
/// Microsoft wraps c's excess (the probe's SetRawValue(c,8,16): sm.mm's floats 0 and 4 become
/// 503 and 504). Known divergence, issue 1238.
#[test]
fn oversize_write_leaves_the_rest_of_storage() {
    let mut e = Effect::parse(RAW_FX).unwrap();
    let c = p(&e, "c");
    let c_end = e.params[c].data + e.params[c].bytes as usize;
    let before = e.values.clone();
    let (sa, a, b) = (value(&e, "sa"), value(&e, "a"), value(&e, "b"));
    let sm = value(&e, "sm");
    assert_eq!(
        e.raw_room(c, 0, 4096).unwrap(),
        (16, Some(super::values::RawStop::End))
    );
    let data: Vec<u8> = (0..1024u32)
        .flat_map(|v| (v as f32).to_le_bytes())
        .collect();
    e.set_raw_value(c, &data, 0).unwrap();
    assert_eq!(value(&e, "c"), vec![0, 1, 2, 3]);
    assert_eq!(e.values.get(c_end..), before.get(c_end..));
    // sa, a and b unchanged: our policy (Microsoft likely wraps through them as well; unprobed
    // for this write: issue 1238).
    assert_eq!(
        (value(&e, "sa"), value(&e, "a"), value(&e, "b")),
        (sa, a, b)
    );
    // The probe's write: c gets 501 502, Microsoft's sm gets 503 and 504.
    raw(&mut e, "c", 501, 8, 16);
    let sm_now = value(&e, "sm");
    assert_eq!(sm_now, sm, "issue 1238 changed");
    assert_ne!((sm_now.first(), sm_now.get(4)), (Some(&503), Some(&504)));
}
