//! Unit tests for `D3DRS_DEPTHBIAS` depth-format scaling on GL (`D16` vs `D24` vs `D32F`).

use super::{format, glbackend::Backend, pipeline::DepthBias};

#[test]
fn depth_bias_scale_fallback_distinguishes_d16_d24_d32f() {
    let s16 = Backend::depth_bias_scale_fallback(format::GL_DEPTH_COMPONENT16);
    let s24 = Backend::depth_bias_scale_fallback(format::GL_DEPTH24_STENCIL8);
    let s32 = Backend::depth_bias_scale_fallback(format::GL_DEPTH_COMPONENT32F);
    assert_eq!(s16, 65_535.0);
    assert_eq!(s24, 8_388_608.0);
    assert_eq!(s32, 16_777_215.0);

    let b = DepthBias {
        bias: (-0.2f32).to_bits(),
        slope: 0,
        steps: false,
    };
    assert!((b.steps_of(s16) - (-0.2 * 65_535.0)).abs() < 1e-2);
    assert!((b.steps_of(s24) - (-0.2 * 8_388_608.0)).abs() < 1.0);

    // D3D8 ZBIAS stays in raw steps regardless of depth scale.
    let zbias = DepthBias {
        bias: (-4.0f32).to_bits(),
        slope: (-4.0f32).to_bits(),
        steps: true,
    };
    assert_eq!(zbias.steps_of(s16), -4.0);
    assert_eq!(zbias.steps_of(s24), -4.0);
}
