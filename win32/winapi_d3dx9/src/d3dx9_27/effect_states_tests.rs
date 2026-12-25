//! Effect state operations of a pass compiled by Microsoft's d3dx9_27 (issue 620): the render
//! states a pass sets on the device are those the effect assigns, in particular the point states
//! (PointSizeMax is operation 62, before PointSpriteEnable), as Microsoft's d3dx9_27 set them
//! (tools/wineprobe/d3dx9_effect_state_ops.ms-d3dx9_27.txt).

use super::effect_states_test_data::{STATE_VALUES, STATES_FX};
use super::fx::{Effect, Op};

#[test]
fn pass_sets_the_assigned_render_states() {
    let mut e = Effect::parse(STATES_FX).unwrap();
    let mut set: Vec<(u32, u32)> = e
        .apply_pass(0, 0, true)
        .into_iter()
        .filter_map(|op| match op {
            Op::RenderState(rs, v) => Some((rs, v)),
            _ => None,
        })
        .collect();
    set.sort_unstable();
    let mut want: Vec<(u32, u32)> = STATE_VALUES.iter().map(|&(_, rs, v)| (rs, v)).collect();
    want.sort_unstable();
    assert_eq!(set, want);
}
