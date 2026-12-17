//! An effect compiled by Microsoft's d3dx9_27 loads (issue 1142): its vertex shader without a
//! preshader carries an empty PRES comment (just the fourcc), which Wine reads as no
//! preshader. The effect is deusex-web tools/wineprobe/d3dx9_effect_consts.c's, as Microsoft's
//! compiler wrote it (D3DXCreateEffect=0 in d3dx9_effect_consts.ms-d3dx9_27.txt).

use super::effect_consts_test_data::CONSTS_FX;
use super::fx::Effect;

#[test]
fn ms_compiled_effect_with_empty_pres_loads() {
    let e = Effect::parse(CONSTS_FX);
    assert!(e.is_ok(), "{:?}", e.err().map(|x| x.0));
    let e = e.unwrap_or_else(|_| unreachable!());
    assert_eq!(e.techniques.len(), 1);
    assert_eq!(e.top.len(), 5);
}
