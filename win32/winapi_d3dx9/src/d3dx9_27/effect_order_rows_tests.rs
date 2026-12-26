//! ID3DXEffect::SetRawValue against every row Microsoft's d3dx9_27 answered in the recordings of
//! effect_order_rows_data.rs: a write of floats 1001.. on a fresh effect, after which every
//! parameter the probe printed must read as it printed it: the parameters outside the write stay
//! zero, a write past a parameter's end goes on into the next ones in the value image
//! (matrices, then scalars and vectors, then structs, each in declaration order; objects take
//! no slot), at any offset.

use super::effect_consts_test_data::CONSTS_FX;
use super::effect_image2_test_data::{MIXED2_FX, OBJ_FX};
use super::effect_order_rows_data::ORDER_ROWS;
use super::effect_raw_test_data::RAW_FX;
use super::fx::Effect;

fn effect(tag: &str) -> Effect {
    let fx = match tag {
        "raw" => RAW_FX,
        "mixed" => MIXED2_FX,
        "obj" => OBJ_FX,
        _ => CONSTS_FX,
    };
    let mut e = Effect::parse(fx).unwrap();
    // Stand-ins for the shader objects the caller creates, as effect_consts_tests.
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

#[test]
fn raw_writes_match_every_recorded_row() {
    for row in ORDER_ROWS {
        let mut e = effect(row.fx);
        let p = e.get_parameter_by_name(None, row.name).unwrap();
        let data: Vec<u8> = (0..row.bytes / 4)
            .flat_map(|i| (1001.0 + i as f32).to_le_bytes())
            .collect();
        e.set_raw_value(p, &data, row.offset).unwrap();
        for (name, want) in row.values {
            let q = e.get_parameter_by_name(None, name).unwrap();
            let got: Vec<u32> = e
                .get_value(q, e.params[q].bytes)
                .unwrap()
                .chunks(4)
                .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                .collect();
            let want: Vec<u32> = want
                .iter()
                .map(|v| v.parse::<f32>().unwrap().to_bits())
                .collect();
            assert_eq!(
                got, want,
                "{}.SetRawValue({},{},{}): {name}",
                row.fx, row.name, row.offset, row.bytes
            );
        }
    }
}
