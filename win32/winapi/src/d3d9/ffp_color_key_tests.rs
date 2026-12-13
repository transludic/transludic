//! The fixed-function fragment shader's colour key (PsKey::color_key, State::color_key): Direct3D
//! immediate mode's D3DRENDERSTATE_COLORKEYENABLE. Wine: glsl_shader.c
//! shader_glsl_generate_ffp_fragment_shader (color_key_enabled), utils.c
//! wined3d_format_get_float_color_key; behaviour from dlls/ddraw/tests/ddraw1.c
//! test_colorkey_precision.

use super::{ffp, ffp_wgsl};
use crate::d3dim::float_color_key;
use crate::ddraw::ddraw::ColorKey;
use crate::ddraw::types::DDPIXELFORMAT;

fn keyed(color_key: bool, stage0_uses_texture: bool) -> ffp::PsKey {
    let mut k = ffp::PsKey {
        count: 1,
        color_key,
        ..Default::default()
    };
    let a = if stage0_uses_texture {
        ffp::ta::TEXTURE
    } else {
        ffp::ta::DIFFUSE
    };
    k.stages[0] = ffp::Stage {
        cop: ffp::top::MODULATE,
        carg: [0, a, ffp::ta::DIFFUSE],
        aop: ffp::top::SELECTARG1,
        aarg: [0, a, 0],
        ..Default::default()
    };
    k
}

#[test]
fn glsl_discards_stage_0_texels_in_the_key_range() {
    let f = ffp::fragment(&keyed(true, true));
    assert!(f.contains("uniform vec4 u_colorkey[2];"), "{f}");
    assert!(
        f.contains(
            "if (all(greaterThanEqual(tex0, u_colorkey[0])) && all(lessThan(tex0, u_colorkey[1])))"
        ),
        "{f}"
    );
    // The test comes before the stage ops (Wine: right after sampling).
    assert!(
        f.find("discard").unwrap() < f.find("ret.xyz =").unwrap(),
        "{f}"
    );
}

#[test]
fn the_key_samples_stage_0_even_when_its_ops_do_not() {
    // Wine: stage 0's texture is sampled for color_key_enabled.
    let f = ffp::fragment(&keyed(true, false));
    assert!(f.contains("uniform highp sampler2D s0;"), "{f}");
    assert!(f.contains("vec4 tex0 = texture(s0"), "{f}");
    assert_eq!(ffp_wgsl::samplers(&keyed(true, false)), 1);
    assert_eq!(ffp_wgsl::samplers(&keyed(false, false)), 0);
}

#[test]
fn without_the_key_the_shaders_are_unchanged() {
    for uses in [false, true] {
        let (on, off) = (keyed(true, uses), keyed(false, uses));
        let (g_on, g_off) = (ffp::fragment(&on), ffp::fragment(&off));
        assert!(!g_off.contains("colorkey"), "{g_off}");
        assert!(!g_off.contains("discard"), "{g_off}");
        let (w_on, w_off) = (ffp_wgsl::fragment(&on), ffp_wgsl::fragment(&off));
        assert!(!w_off.contains("discard"), "{w_off}");
        // Only the key's lines differ.
        let strip = |s: &str| {
            s.lines()
                .filter(|l| {
                    !l.contains("colorkey") && !l.contains("discard") && !l.contains("tex0 >=")
                })
                .filter(|l| {
                    uses || !(l.contains("tex0")
                        || l.contains("s0")
                        || l.contains("T0")
                        || l.contains("S0"))
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(strip(&g_on), strip(&g_off));
        assert_eq!(strip(&w_on), strip(&w_off));
    }
    assert_eq!(ffp::PsKey::default().color_key, false);
}

#[test]
fn wgsl_discards_stage_0_texels_in_the_key_range() {
    let f = ffp_wgsl::fragment(&keyed(true, true));
    crate::d3d9::wgsl::tests::validate(&f);
    let (lo, hi) = (ffp_wgsl::ps::COLORKEY, ffp_wgsl::ps::COLORKEY + 1);
    assert!(
        f.contains(&format!(
            "if (all(tex0 >= D[pb + {lo}u]) && all(tex0 < D[pb + {hi}u])) {{ discard; }}"
        )),
        "{f}"
    );
    crate::d3d9::wgsl::tests::validate(&ffp_wgsl::fragment(&keyed(true, false)));
    // Only a keyed shader's constant block grows; the key sits after the unkeyed block.
    assert_eq!(ffp_wgsl::ps_size(&keyed(false, true)), ffp_wgsl::ps::SIZE);
    assert_eq!(
        ffp_wgsl::ps_size(&keyed(true, true)),
        ffp_wgsl::ps::SIZE_KEYED
    );
    assert_eq!(ffp_wgsl::ps::COLORKEY, ffp_wgsl::ps::SIZE);
    assert_eq!(ffp_wgsl::ps::COLORKEY + 2, ffp_wgsl::ps::SIZE_KEYED);
}

fn pf(flags: u32, bits: u32, r: u32, g: u32, b: u32, a: u32) -> DDPIXELFORMAT {
    DDPIXELFORMAT {
        dwSize: 32,
        dwFlags: flags,
        dwFourCC: 0,
        dwRGBBitCount: bits,
        dwRBitMask: r,
        dwGBitMask: g,
        dwBBitMask: b,
        dwRGBAlphaBitMask: a,
    }
}

fn close(a: [f32; 8], b: [f32; 8]) {
    for (x, y) in a.iter().zip(b) {
        assert!((x - y).abs() < 1e-6, "{a:?} vs {b:?}");
    }
}

/// Wine: wined3d_format_get_float_color_key: each channel's value over its maximum, minus
/// (low) and plus (high) 0.5 / maximum; a channel the format lacks matches anything.
#[test]
fn float_key_bounds_follow_wine() {
    // D3DFMT_R5G6B5, G channel 5 (ddraw1.c test_colorkey_precision's 5-bit shift case).
    let rgb565 = pf(0x40, 16, 0xf800, 0x07e0, 0x001f, 0);
    let k = float_color_key(
        &rgb565,
        ColorKey {
            low: 5 << 5,
            high: 5 << 5,
        },
    )
    .unwrap();
    let (r, g, b) = (0.5 / 31.0, 0.5 / 63.0, 0.5 / 31.0);
    close(k, [-r, 5.0 / 63.0 - g, -b, -2.0, r, 5.0 / 63.0 + g, b, 2.0]);
    // D3DFMT_A4R4G4B4 (DDPF_ALPHAPIXELS): alpha takes part.
    let argb4444 = pf(0x41, 16, 0x0f00, 0x00f0, 0x000f, 0xf000);
    let k = float_color_key(
        &argb4444,
        ColorKey {
            low: 0xf00f,
            high: 0xf00f,
        },
    )
    .unwrap();
    let s = 0.5 / 15.0;
    close(k, [-s, -s, 1.0 - s, 1.0 - s, s, s, 1.0 + s, 1.0 + s]);
    // X8R8G8B8 0x345678.
    let x888 = pf(0x40, 32, 0xff_0000, 0xff00, 0xff, 0);
    let k = float_color_key(
        &x888,
        ColorKey {
            low: 0x345678,
            high: 0x345678,
        },
    )
    .unwrap();
    let s = 0.5 / 255.0;
    let (r, g, b) = (
        0x34 as f32 / 255.0,
        0x56 as f32 / 255.0,
        0x78 as f32 / 255.0,
    );
    close(k, [r - s, g - s, b - s, -2.0, r + s, g + s, b + s, 2.0]);
    // Palettized (DDPF_PALETTEINDEXED8) and non-RGB formats are not covered (logged faked!).
    assert!(float_color_key(&pf(0x60, 8, 0, 0, 0, 0), ColorKey { low: 1, high: 1 }).is_none());
    assert!(
        float_color_key(&pf(0x20000, 8, 0xff, 0, 0, 0), ColorKey { low: 1, high: 1 }).is_none()
    );
}
