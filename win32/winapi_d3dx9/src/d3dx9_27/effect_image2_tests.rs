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
/// fires. The scalar `ann1` has one 16-byte slot, of which it keeps the first float: the padding
/// after it is dropped as in an element of an array (raw_value_of_array_annotations), without a
/// report.
#[test]
fn raw_value_past_an_annotation_is_reported() {
    let mut e = obj();
    let an4 = by_name(&e, None, "an4").unwrap();
    let ann1 = e
        .get_annotation_by_name(&e.params[an4].annotations, "ann1")
        .unwrap();
    assert_eq!(e.raw_room(ann1, 0, 4).unwrap(), (4, None));
    assert_eq!(
        e.raw_room(ann1, 0, 20).unwrap(),
        (16, Some(super::values::RawStop::Annotation))
    );
    e.set_raw_value(ann1, &data(55, 2), 0).unwrap();
    assert_eq!(floats(&e, ann1), [55.0]);
}

/// Every row of Microsoft's d3dx9_27 for array annotations (probe d3dx9_effect_raw_annarr.c,
/// `float a8[8]; float3 v3[2]; float4 v4[2]; float2x2 m2[2]; float4x4 m4[2]; float one`): an element
/// takes a 16-byte slot, a matrix four, and the padding is dropped. Each write is on a fresh effect
/// and followed by the values of all six.
#[test]
fn raw_value_of_array_annotations() {
    let text = include_str!("testdata/raw_annotation_arrays.ms-d3dx9_27.txt");
    let hex: String = text
        .lines()
        .filter_map(|l| l.strip_prefix("fx.hex "))
        .collect();
    let fx: Vec<u8> = (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let ann = |e: &Effect, name: &str| {
        let an4 = by_name(e, None, "an4").unwrap();
        e.get_annotation_by_name(&e.params[an4].annotations, name)
            .unwrap()
    };
    let (mut e, mut write) = (Effect::parse(&fx).unwrap(), "");
    let (mut writes, mut rows, mut wrong) = (0, 0, Vec::new());
    for line in text.lines() {
        if let Some(call) = line.strip_prefix("SetRawValue(") {
            let (args, result) = call.split_once(")=").unwrap();
            assert_eq!(result, "0");
            let args: Vec<&str> = args.split(',').collect();
            let (offset, bytes) = (args[1].parse().unwrap(), args[2].parse::<u32>().unwrap());
            (e, write) = (Effect::parse(&fx).unwrap(), line);
            let p = ann(&e, args[0]);
            assert_eq!(
                e.raw_room(p, offset, bytes as usize),
                Ok((bytes as usize, None)),
                "{line}"
            );
            e.set_raw_value(p, &data(1001, bytes / 4), offset).unwrap();
            writes += 1;
        } else if let Some(row) = line.strip_prefix("  ") {
            let (head, values) = row.split_once(" =0 ").unwrap();
            let name = head.split(' ').next().unwrap();
            let values: Vec<f32> = values.split(' ').map(|v| v.parse().unwrap()).collect();
            let ours = floats(&e, ann(&e, name));
            if ours != values {
                wrong.push(format!("{write}: {name} {ours:?}, recorded {values:?}"));
            }
            rows += 1;
        }
    }
    assert_eq!((writes, rows), (12, 72));
    assert!(wrong.is_empty(), "{wrong:#?}");
}
