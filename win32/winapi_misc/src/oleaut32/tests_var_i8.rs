//! Unit tests for oleaut32!VarI8FromI1 (ordinal 342).

use super::*;
use crate::test_util::context;

#[test]
fn var_i8_from_i1_sign_extends_and_checks_out_ptr() {
    let mut ctx = context();
    let out = 0x2000;

    // NULL out pointer -> E_INVALIDARG.
    assert_eq!(VarI8FromI1(&mut ctx, 1, 0), 0x8007_0057);

    // Positive value (ignores upper garbage bits in 32-bit stdcall slot).
    assert_eq!(VarI8FromI1(&mut ctx, 0xDEAD_007F, out), 0);
    assert_eq!(ctx.memory.read::<i64>(out), 127);

    // Negative value (-128 = 0x80) sign-extends to -128i64.
    assert_eq!(ordinal342(&mut ctx, 0x0000_0080, out), 0);
    assert_eq!(ctx.memory.read::<i64>(out), -128);

    // -1 (0xFF) sign-extends to -1i64.
    assert_eq!(VarI8FromI1(&mut ctx, 0xFF, out), 0);
    assert_eq!(ctx.memory.read::<i64>(out), -1);

    // Zero.
    assert_eq!(VarI8FromI1(&mut ctx, 0, out), 0);
    assert_eq!(ctx.memory.read::<i64>(out), 0);
}
