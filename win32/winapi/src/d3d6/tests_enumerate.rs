//! DirectDrawEnumerate(Ex)A/W parameter validation in d3d6.

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn enumerate_validates_callback_and_flags() {
    in_own_process(
        concat!(module_path!(), "::enumerate_validates_callback_and_flags"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);

            // NULL callback must return DDERR_INVALIDPARAMS instead of jumping to 0.
            assert_eq!(DirectDrawEnumerateA(ctx, 0, 0), DDERR_INVALIDPARAMS);
            assert_eq!(DirectDrawEnumerateExA(ctx, 0, 0, 0), DDERR_INVALIDPARAMS);

            // Invalid flags (> 0x7) must return DDERR_INVALIDPARAMS before calling callback.
            assert_eq!(
                DirectDrawEnumerateExA(ctx, 0x1000, 0, !0u32),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(
                DirectDrawEnumerateExA(ctx, 0x1000, 0, 0x8),
                DDERR_INVALIDPARAMS
            );
            // Valid flags with NULL callback still fail with DDERR_INVALIDPARAMS.
            assert_eq!(DirectDrawEnumerateExA(ctx, 0, 0, 0x7), DDERR_INVALIDPARAMS);

            // W variants are unsupported on Windows; DirectDrawEnumerateW checks NULL first.
            assert_eq!(DirectDrawEnumerateW(ctx, 0, 0), DDERR_INVALIDPARAMS);
            assert_eq!(DirectDrawEnumerateW(ctx, 0x1000, 0), DDERR_UNSUPPORTED);
            assert_eq!(DirectDrawEnumerateExW(ctx, 0, 0, 0), DDERR_UNSUPPORTED);
            assert_eq!(DirectDrawEnumerateExW(ctx, 0x1000, 0, 0), DDERR_UNSUPPORTED);
        },
    );
}
