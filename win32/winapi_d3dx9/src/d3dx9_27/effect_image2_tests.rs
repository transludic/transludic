//! What Microsoft's d3dx9_27 answered in d3dx9_effect_raw_image2.ms-d3dx9_27.txt (probe
//! d3dx9_effect_raw_image2.c) beside the value rows of effect_order_rows_data.rs, on the "obj"
//! effect of effect_image2_test_data.rs:
//!
//! ```hlsl
//! float4 f1; texture t; sampler2D smp = sampler_state { Texture = <t>; }; float4 f2;
//! string str = "x"; float4 f3; float4 an4 < float4 ann = {1, 2, 3, 4}; float ann1 = 7; >;
//! struct N { float a[2]; float4 q; }; N s; N sa[2];
//! ```

use super::effect_image2_test_data::OBJ_FX;
use super::fx::Effect;
use super::values::Fail;

fn obj() -> Effect {
    Effect::parse(OBJ_FX).unwrap()
}

fn by_name(e: &Effect, parent: Option<usize>, name: &str) -> Option<usize> {
    e.get_parameter_by_name(parent, name)
}

fn floats(e: &Effect, p: usize) -> Vec<f32> {
    e.get_value(p, e.params[p].bytes)
        .unwrap()
        .chunks(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

fn data(from: u32, n: u32) -> Vec<u8> {
    (from..from + n)
        .flat_map(|v| (v as f32).to_le_bytes())
        .collect()
}

/// An element index spelled with leading zeros is the same element at every level of a name, a
/// blank in it is no parameter (the probe's "GetParameterByName" lines).
#[test]
fn nested_element_names() {
    let e = obj();
    let s = by_name(&e, None, "s").unwrap();
    let a0 = by_name(&e, None, "s.a[0]").unwrap();
    let a1 = by_name(&e, None, "s.a[1]").unwrap();
    assert_ne!(a0, a1);
    assert_eq!(by_name(&e, None, "s.a[01]"), Some(a1));
    assert_eq!(by_name(&e, None, "s.a[001]"), Some(a1));
    assert_eq!(by_name(&e, None, "s.a[ 1]"), None);
    assert_eq!(by_name(&e, None, "s.a[2]"), None);
    for name in [
        "sa[0].a",
        "sa[1].a",
        "sa[01].a",
        "sa[1].a[01]",
        "sa[01].a[1]",
        "sa[001].q",
        "sa[1].q",
    ] {
        assert!(by_name(&e, None, name).is_some(), "{name}");
    }
    assert_eq!(by_name(&e, Some(s), "a[1]"), Some(a1));
    assert_eq!(by_name(&e, Some(s), "a[01]"), Some(a1));
    let sa1 = by_name(&e, None, "sa[1]").unwrap();
    let sa1a = by_name(&e, None, "sa[1].a").unwrap();
    assert_eq!(by_name(&e, Some(sa1), "a"), Some(sa1a));
    assert!(by_name(&e, Some(sa1), "a[01]").is_some());
}

/// SetRawValue on an annotation writes into its own values, from the byte offset on
/// ("SetRawValue(ann,0,16)", "(ann,4,8)" and "(ann1,0,4)" with the GetValue after each).
#[test]
fn raw_value_of_an_annotation() {
    let mut e = obj();
    let an4 = by_name(&e, None, "an4").unwrap();
    let ann = e
        .get_annotation_by_name(&e.params[an4].annotations, "ann")
        .unwrap();
    assert_eq!(floats(&e, ann), [1.0, 2.0, 3.0, 4.0]);
    e.set_raw_value(ann, &data(1001, 4), 0).unwrap();
    assert_eq!(floats(&e, ann), [1001.0, 1002.0, 1003.0, 1004.0]);
    e.set_raw_value(ann, &data(1001, 2), 4).unwrap();
    assert_eq!(floats(&e, ann), [1001.0, 1001.0, 1002.0, 1004.0]);
    let ann1 = e
        .get_annotation_by_name(&e.params[an4].annotations, "ann1")
        .unwrap();
    e.set_raw_value(ann1, &data(55, 1), 0).unwrap();
    assert_eq!(floats(&e, ann1), [55.0]);
}

/// Ours refuses SetRawValue on an object (a texture, sampler or string); Microsoft's answered
/// S_OK for all three. After (t,0,16) its GetParameterDesc("t") failed, and the probe died in
/// a later GetValue(str) after (str,0,4); the sampler's write showed no change.
#[test]
fn raw_value_of_an_object_is_refused() {
    let mut e = obj();
    for name in ["t", "smp", "str"] {
        let p = by_name(&e, None, name).unwrap();
        assert_eq!(
            e.set_raw_value(p, &data(1001, 4), 0),
            Err(Fail::InvalidCall),
            "{name}"
        );
    }
}

/// An annotation write that doesn't all land is reported (raw_room's stop), so the faked! site
/// fires: 8 bytes to the scalar `ann1` keep the first 4.
#[test]
fn raw_value_past_an_annotation_is_reported() {
    let mut e = obj();
    let an4 = by_name(&e, None, "an4").unwrap();
    let ann1 = e
        .get_annotation_by_name(&e.params[an4].annotations, "ann1")
        .unwrap();
    assert_eq!(e.raw_room(ann1, 0, 4).unwrap(), (4, None));
    assert_eq!(
        e.raw_room(ann1, 0, 8).unwrap(),
        (4, Some(super::values::RawStop::Annotation))
    );
    e.set_raw_value(ann1, &data(55, 2), 0).unwrap();
    assert_eq!(floats(&e, ann1), [55.0]);
}
