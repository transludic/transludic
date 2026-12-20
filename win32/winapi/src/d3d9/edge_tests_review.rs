//! The d3d8/d3d9 findings of the d3d retro code review (deusex-web traces/retro-review/d3d.md):
//! issue 1033, D3DRS_ZBIAS.

/// A d3d8 device's ZBIAS (kept in d3d9's DEPTHBIAS slot, an integer) offsets by -ZBIAS depth
/// units and -ZBIAS times the slope, as Wine's WINED3D_LEGACY_DEPTH_BIAS
/// (dlls/wined3d/ffp_gl.c state_depthbias); a d3d9 device's DEPTHBIAS stays a float.
#[test]
fn zbias_is_a_legacy_depth_offset() {
    use super::{
        State,
        pipeline::{DepthBias, pipeline_key},
    };
    let mut st = State::default();
    *st.render_states = vec![0; 256];
    st.render_states[195] = 5; // ZBIAS 5
    st.d3d8 = true;
    let units = -5.0f32;
    let b = pipeline_key(&st).bias.expect("ZBIAS 5 biases");
    assert_eq!(
        b,
        DepthBias {
            bias: units.to_bits(),
            slope: units.to_bits(),
            steps: true
        }
    );
    // Applied in the target's own steps: -5 on D16 as on D24 (glPolygonOffset(-ZBIAS, -ZBIAS)),
    // not -5 24-bit steps that round to 0 on D16.
    assert_eq!(b.steps_of(65535.0).round() as i32, -5);
    assert_eq!(b.steps_of(16_777_215.0).round() as i32, -5);
    st.render_states[195] = 0;
    assert_eq!(pipeline_key(&st).bias, None);
    st.d3d8 = false;
    st.render_states[195] = 0.001f32.to_bits();
    let b = pipeline_key(&st).bias.expect("DEPTHBIAS 0.001 biases");
    assert_eq!(
        b,
        DepthBias {
            bias: 0.001f32.to_bits(),
            slope: 0,
            steps: false
        }
    );
    assert_eq!(b.steps_of(65535.0).round() as i32, 66);
}
