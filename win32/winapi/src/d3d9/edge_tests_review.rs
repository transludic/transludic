//! The d3d8/d3d9 findings of the d3d retro code review (deusex-web traces/retro-review/d3d.md):
//! issue 1033, D3DRS_ZBIAS.

/// A d3d8 device's ZBIAS (kept in d3d9's DEPTHBIAS slot, an integer) offsets by -ZBIAS depth
/// units and -ZBIAS times the slope, as Wine's WINED3D_LEGACY_DEPTH_BIAS
/// (dlls/wined3d/ffp_gl.c state_depthbias); a d3d9 device's DEPTHBIAS stays a float.
#[test]
fn zbias_is_a_legacy_depth_offset() {
    use super::{State, pipeline::pipeline_key};
    let mut st = State::default();
    st.render_states = vec![0; 256];
    st.render_states[195] = 5; // ZBIAS 5
    st.d3d8 = true;
    let units = -5.0f32;
    assert_eq!(
        pipeline_key(&st).bias,
        Some(((units / 16_777_215.0).to_bits(), units.to_bits()))
    );
    st.render_states[195] = 0;
    assert_eq!(pipeline_key(&st).bias, None);
    st.d3d8 = false;
    st.render_states[195] = 0.001f32.to_bits();
    assert_eq!(pipeline_key(&st).bias, Some((0.001f32.to_bits(), 0)));
}
