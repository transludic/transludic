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
    // Past c: Microsoft's value image goes on into sm, the first struct (GetValue(sm) 503 5 9 13
    // 504 6 10 14 ...: sm.mm's column 0 rows 0 and 1, the rest as before).
    raw(&mut e, "c", 501, 8, 16);
    let [sm_now, sa_now, a_now, b_now, c_now] = all(&e);
    assert_eq!(
        (sa_now, a_now, b_now, c_now),
        (sa, a, b, vec![405, 406, 501, 502])
    );
    #[rustfmt::skip]
    let sm_after = [503, 5, 9, 13, 504, 6, 10, 14, 3, 7, 11, 15, 4, 8, 12, 16, 17, 18, 19, 20];
    assert_eq!(sm_now, sm_after);
}

/// An oversize write from c through the structs after it: c, sm and sa in the value image
/// (the probe's "SetRawValue(c,0,400)" on this effect: c 1001..1004, sm.mm 1005..1020, sm.v
/// 1021..1024, sa 1025..1064); the rest of the 400 bytes isn't written (a faked! logs it).
#[test]
fn oversize_write_runs_through_the_structs() {
    let mut e = Effect::parse(RAW_FX).unwrap();
    let c = p(&e, "c");
    assert_eq!(
        e.raw_room(c, 0, 400).unwrap(),
        (16 + 80 + 160, Some(super::values::RawStop::End))
    );
    raw(&mut e, "c", 1001, 0, 400);
    assert_eq!(value(&e, "c"), vec![1001, 1002, 1003, 1004]);
    let mm = |b: u32| t(b);
    assert_eq!(
        value(&e, "sm"),
        [mm(1005), vec![1021, 1022, 1023, 1024]].concat()
    );
    assert_eq!(
        value(&e, "sa"),
        [
            mm(1025),
            vec![1041, 1042, 1043, 1044],
            mm(1045),
            vec![1061, 1062, 1063, 1064]
        ]
        .concat()
    );
    assert_eq!((value(&e, "a"), value(&e, "b")), (vec![0; 16], vec![0; 4]));
}
