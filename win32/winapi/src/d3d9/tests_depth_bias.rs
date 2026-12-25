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

#[test]
fn solve_depth_bias_scale_binary_searches_driver_r_step() {
    // Model the probe geometry: depth clear = 0.5, triangle z ramps linearly from 0.0 at x=0
    // to 0.5 at x=255, so x=125 has z ~= 0.246 and x=131 has z ~= 0.258. With polygon offset
    // `units / true_scale`, a pixel passes LEQUAL (blue = 0xff) iff `z + units / true_scale <= 0.5`.
    let sim = |true_scale: f32| {
        move |units: f32| -> (u8, u8) {
            let offset = units / true_scale;
            let b125 = if (125.0 / 255.0) * 0.5 + offset <= 0.5 {
                0xff
            } else {
                0x00
            };
            let b131 = if (131.0 / 255.0) * 0.5 + offset <= 0.5 {
                0xff
            } else {
                0x00
            };
            (b125, b131)
        }
    };

    assert_eq!(
        Backend::solve_depth_bias_scale(65_535.0, sim(65_536.0)),
        65_536.0
    );
    assert_eq!(
        Backend::solve_depth_bias_scale(8_388_608.0, sim(8_388_608.0)),
        8_388_608.0
    );
    assert_eq!(
        Backend::solve_depth_bias_scale(8_388_608.0, sim(16_777_216.0)),
        16_777_216.0
    );
    // Unresponsive driver (always passes both pixels) returns fallback.
    assert_eq!(
        Backend::solve_depth_bias_scale(8_388_608.0, |_| (0xff, 0xff)),
        8_388_608.0
    );
}
