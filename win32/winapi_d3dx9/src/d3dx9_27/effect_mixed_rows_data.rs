//! Microsoft's d3dx9_27 answers to ID3DXEffect::SetRawValue on the effect of
//! effect_mixed_test_data.rs, from tools/wineprobe/d3dx9_effect_raw_names.ms-d3dx9_27.txt: each
//! row is a write of floats 1001.. (name, byte offset, byte count) on a fresh effect and the
//! GetValue of the parameters the probe printed afterwards, as the probe printed them (%g;
//! "1.4013e-045" is a bool's 1). In a sweep row every other parameter reads all zero; the
//! other rows give only the parameters they list.

pub(crate) struct RawRow {
    pub name: &'static str,
    pub offset: u32,
    pub bytes: u32,
    /// Every parameter reads zero but the listed ones.
    pub sweep: bool,
    pub values: &'static [(&'static str, &'static [&'static str])],
}

#[rustfmt::skip]
pub(crate) const RAW_ROWS: &[RawRow] = &[
    RawRow { name: "s1", offset: 0, bytes: 4, sweep: true, values: &[
        ("s1", &["1001"]),
    ] },
    RawRow { name: "s1", offset: 0, bytes: 20, sweep: true, values: &[
        ("s1", &["1001"]),
        ("v3", &["1005", "0", "0", "0", "0", "0"]),
    ] },
    RawRow { name: "m44", offset: 0, bytes: 64, sweep: true, values: &[
        ("m44", &["1001", "1005", "1009", "1013", "1002", "1006", "1010", "1014", "1003", "1007", "1011", "1015", "1004", "1008", "1012", "1016"]),
    ] },
    RawRow { name: "m44", offset: 0, bytes: 80, sweep: true, values: &[
        ("m44", &["1001", "1005", "1009", "1013", "1002", "1006", "1010", "1014", "1003", "1007", "1011", "1015", "1004", "1008", "1012", "1016"]),
        ("m33", &["1017", "0", "0", "1018", "0", "0", "1019", "0", "0"]),
    ] },
    RawRow { name: "v3", offset: 0, bytes: 24, sweep: true, values: &[
        ("v3", &["1001", "1002", "1003", "1005", "1006", "0"]),
    ] },
    RawRow { name: "v3", offset: 0, bytes: 40, sweep: true, values: &[
        ("v3", &["1001", "1002", "1003", "1005", "1006", "1007"]),
        ("ia", &["1009"]),
    ] },
    RawRow { name: "ia", offset: 0, bytes: 4, sweep: true, values: &[
        ("ia", &["1001"]),
    ] },
    RawRow { name: "ia", offset: 0, bytes: 20, sweep: true, values: &[
        ("ia", &["1001"]),
        ("bb", &["1.4013e-045", "0"]),
    ] },
    RawRow { name: "m33", offset: 0, bytes: 36, sweep: true, values: &[
        ("m33", &["1001", "1005", "1009", "1002", "1006", "0", "1003", "1007", "0"]),
    ] },
    RawRow { name: "m33", offset: 0, bytes: 52, sweep: true, values: &[
        ("m33", &["1001", "1005", "1009", "1002", "1006", "1010", "1003", "1007", "1011"]),
    ] },
    RawRow { name: "r33", offset: 0, bytes: 36, sweep: true, values: &[
        ("r33", &["1001", "1005", "1009", "1002", "1006", "0", "1003", "1007", "0"]),
    ] },
    RawRow { name: "r33", offset: 0, bytes: 52, sweep: true, values: &[
        ("r33", &["1001", "1005", "1009", "1002", "1006", "1010", "1003", "1007", "1011"]),
    ] },
    RawRow { name: "m22", offset: 0, bytes: 16, sweep: true, values: &[
        ("m22", &["1001", "0", "1002", "0"]),
    ] },
    RawRow { name: "m22", offset: 0, bytes: 32, sweep: true, values: &[
        ("m22", &["1001", "1005", "1002", "1006"]),
    ] },
    RawRow { name: "m43", offset: 0, bytes: 48, sweep: true, values: &[
        ("m43", &["1001", "1005", "1009", "1002", "1006", "1010", "1003", "1007", "1011", "1004", "1008", "1012"]),
    ] },
    RawRow { name: "m43", offset: 0, bytes: 64, sweep: true, values: &[
        ("m43", &["1001", "1005", "1009", "1002", "1006", "1010", "1003", "1007", "1011", "1004", "1008", "1012"]),
    ] },
    RawRow { name: "bb", offset: 0, bytes: 8, sweep: true, values: &[
        ("bb", &["1.4013e-045", "0"]),
    ] },
    RawRow { name: "bb", offset: 0, bytes: 24, sweep: true, values: &[
        ("bb", &["1.4013e-045", "1.4013e-045"]),
    ] },
    RawRow { name: "v4", offset: 0, bytes: 16, sweep: true, values: &[
        ("v4", &["1001", "1002", "1003", "1004"]),
    ] },
    RawRow { name: "v4", offset: 0, bytes: 32, sweep: true, values: &[
        ("v4", &["1001", "1002", "1003", "1004"]),
        ("ts", &["1005", "1006", "0", "0", "0", "0", "0", "0"]),
    ] },
    RawRow { name: "ts", offset: 0, bytes: 32, sweep: true, values: &[
        ("ts", &["1001", "1002", "1005", "0", "1006", "0", "1007", "0"]),
    ] },
    RawRow { name: "ts", offset: 0, bytes: 48, sweep: true, values: &[
        ("ts", &["1001", "1002", "1005", "1009", "1006", "1010", "1007", "1011"]),
    ] },
    RawRow { name: "us", offset: 0, bytes: 20, sweep: true, values: &[
        ("us", &["1001", "1005", "1002", "0", "0"]),
    ] },
    RawRow { name: "us", offset: 0, bytes: 36, sweep: true, values: &[
        ("us", &["1001", "1005", "1002", "1006", "0"]),
    ] },
    RawRow { name: "v3", offset: 16, bytes: 8, sweep: false, values: &[
        ("v3", &["0", "0", "0", "1001", "1002", "0"]),
        ("ia", &["0"]),
    ] },
    RawRow { name: "v3", offset: 24, bytes: 8, sweep: false, values: &[
        ("v3", &["0", "0", "0", "0", "0", "1001"]),
        ("ia", &["0"]),
    ] },
    RawRow { name: "v3", offset: 32, bytes: 8, sweep: false, values: &[
        ("v3", &["0", "0", "0", "0", "0", "0"]),
        ("ia", &["1001"]),
    ] },
    RawRow { name: "v3", offset: 40, bytes: 8, sweep: false, values: &[
        ("v3", &["0", "0", "0", "0", "0", "0"]),
        ("ia", &["0"]),
    ] },
    RawRow { name: "us", offset: 0, bytes: 64, sweep: false, values: &[
        ("us", &["1001", "1005", "1002", "1006", "0"]),
        ("ts", &["0", "0", "0", "0", "0", "0", "0", "0"]),
    ] },
    RawRow { name: "us", offset: 0, bytes: 80, sweep: false, values: &[
        ("us", &["1001", "1005", "1002", "1006", "1017"]),
        ("ts", &["0", "0", "0", "0", "0", "0", "0", "0"]),
    ] },
    RawRow { name: "us", offset: 0, bytes: 96, sweep: false, values: &[
        ("us", &["1001", "1005", "1002", "1006", "1017"]),
        ("ts", &["0", "0", "0", "0", "0", "0", "0", "0"]),
    ] },
];
