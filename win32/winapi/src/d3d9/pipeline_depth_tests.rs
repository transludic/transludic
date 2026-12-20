//! The depth part of the pipeline key (issue 1054): with D3DRS_ZENABLE off nothing writes
//! depth, whatever D3DRS_ZWRITEENABLE says (GL's disabled depth test writes none; Wine:
//! dlls/wined3d/state.c state_zenable).

use super::State;
use super::backend::rs;
use super::pipeline::pipeline_key;

fn state(zenable: u32, zwrite: u32, depth_stencil: u32) -> State {
    let mut st = State {
        depth_stencil,
        render_states: vec![0; 256].into(),
        ..Default::default()
    };
    st.render_states[rs::ZENABLE] = zenable;
    st.render_states[rs::ZWRITEENABLE] = zwrite;
    st.render_states[rs::ZFUNC] = 4;
    st
}

#[test]
fn no_depth_write_with_zenable_off() {
    let d = |z, w, ds| {
        let k = pipeline_key(&state(z, w, ds)).depth;
        (k.func, k.write)
    };
    assert_eq!(d(0, 1, 7), (None, false));
    assert_eq!(d(1, 1, 7), (Some(4), true));
    // D3DZB_USEW counts as on.
    assert_eq!(d(2, 1, 7), (Some(4), true));
    assert_eq!(d(1, 0, 7), (Some(4), false));
    assert_eq!(d(1, 1, 0), (None, false));
}
