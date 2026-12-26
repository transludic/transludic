//! ID3DXEffect::SetRawValue writes into the effect's values as Microsoft's d3dx9_27 lays them
//! out (issues 976 and 1238): the recorded answers of tools/wineprobe/d3dx9_effect_raw_names.c
//! (effect_mixed_rows_data.rs): matrices first, then scalars and vectors, then structs, a slot
//! of 16 bytes per scalar, vector or array element and per matrix column, a write that runs
//! past a parameter's end on into the next one in that order.

use super::effect_mixed_rows_data::RAW_ROWS;
use super::effect_mixed_test_data::MIXED_FX;
use super::fx::Effect;

const ALL: [&str; 12] = [
    "s1", "m44", "v3", "ia", "m33", "r33", "m22", "m43", "bb", "v4", "ts", "us",
];

fn bits(e: &Effect, name: &str) -> Vec<u32> {
    let p = e.get_parameter_by_name(None, name).unwrap();
    e.get_value(p, e.params[p].bytes)
        .unwrap()
        .chunks(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

#[test]
fn raw_writes_follow_microsofts_value_image() {
    for row in RAW_ROWS {
        let mut e = Effect::parse(MIXED_FX).unwrap();
        let p = e.get_parameter_by_name(None, row.name).unwrap();
        let data: Vec<u8> = (0..row.bytes / 4)
            .flat_map(|i| (1001.0 + i as f32).to_le_bytes())
            .collect();
        e.set_raw_value(p, &data, row.offset).unwrap();
        for name in ALL {
            let want: &[&str] = match row.values.iter().find(|(n, _)| *n == name) {
                Some((_, w)) => w,
                None if row.sweep => &[],
                None => continue,
            };
            let got = bits(&e, name);
            let want: Vec<u32> = if want.is_empty() {
                vec![0; got.len()]
            } else {
                want.iter()
                    .map(|v| v.parse::<f32>().unwrap().to_bits())
                    .collect()
            };
            assert_eq!(
                got, want,
                "SetRawValue({},{},{}): {name}",
                row.name, row.offset, row.bytes
            );
        }
    }
}
