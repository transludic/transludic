//! Tests for canonical WebGPU blend pipeline keys and GL_CONSTANT_ALPHA blend constants.

use super::draw::{canonical_blend, effective_blend_color};

#[test]
fn canonical_blend_deduplicates_equivalent_alpha_and_minmax_states() {
    const ADD: u32 = 0x8006;
    const MIN: u32 = 0x8007;
    const MAX: u32 = 0x8008;
    const SRC_COLOR: u32 = 0x0300;
    const SRC_ALPHA: u32 = 0x0302;
    const ONE_MINUS_DST_COLOR: u32 = 0x0307;
    const ONE_MINUS_DST_ALPHA: u32 = 0x0305;
    const SRC_ALPHA_SATURATE: u32 = 0x0308;
    const CONST_COLOR: u32 = 0x8001;
    const CONST_ALPHA: u32 = 0x8003;

    // Alpha *_COLOR factors equal *_ALPHA factors, and SRC_ALPHA_SATURATE in alpha equals ONE.
    assert_eq!(
        canonical_blend([ADD, 1, 0, ADD, SRC_COLOR, ONE_MINUS_DST_COLOR]),
        canonical_blend([ADD, 1, 0, ADD, SRC_ALPHA, ONE_MINUS_DST_ALPHA])
    );
    assert_eq!(
        canonical_blend([ADD, 1, 0, ADD, SRC_ALPHA_SATURATE, 0]),
        canonical_blend([ADD, 1, 0, ADD, 1, 0])
    );
    assert_eq!(
        canonical_blend([ADD, CONST_ALPHA, 0, ADD, CONST_ALPHA, 0]),
        canonical_blend([ADD, CONST_COLOR, 0, ADD, CONST_COLOR, 0])
    );

    // MIN / MAX ignore blend factors per GL 1.5 spec.
    assert_eq!(
        canonical_blend([MIN, SRC_COLOR, ONE_MINUS_DST_COLOR, MAX, SRC_ALPHA, 0]),
        canonical_blend([MIN, 1, 1, MAX, 1, 1])
    );
}

#[test]
fn effective_blend_color_broadcasts_alpha_for_constant_alpha_rgb() {
    const CONST_COLOR: u32 = 0x8001;
    const CONST_ALPHA: u32 = 0x8003;
    const ONE_MINUS_CONST_ALPHA: u32 = 0x8004;
    let c = [0.25, 0.0, 1.0, 0.75];

    assert_eq!(
        effective_blend_color(c, CONST_ALPHA, 0),
        [0.75, 0.75, 0.75, 0.75]
    );
    assert_eq!(
        effective_blend_color(c, 1, ONE_MINUS_CONST_ALPHA),
        [0.75, 0.75, 0.75, 0.75]
    );
    assert_eq!(effective_blend_color(c, CONST_COLOR, 0), c);

    // Mixing GL_CONSTANT_COLOR and GL_CONSTANT_ALPHA in RGB factors cannot be represented by
    // WebGPU's single blend constant: must register a faked! divergence (K17).
    let before = crate::faked::snapshot()
        .into_iter()
        .find(|(_, area, what, _)| *area == "gl" && what.contains("GL_CONSTANT_COLOR"))
        .map_or(0, |(_, _, _, n)| n);
    let _ = effective_blend_color(c, CONST_COLOR, CONST_ALPHA);
    let after = crate::faked::snapshot()
        .into_iter()
        .find(|(_, area, what, _)| *area == "gl" && what.contains("GL_CONSTANT_COLOR"))
        .map_or(0, |(_, _, _, n)| n);
    assert!(
        after > before,
        "mixing CONSTANT_COLOR and CONSTANT_ALPHA must register faked!"
    );
}
