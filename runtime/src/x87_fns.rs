//! x87 steps that the interpreter (interp_isa.rs fpu) and tc IR (tcir.rs's `tcir_*` externs,
//! jit ir::X87Rt) share: one copy of each, never inlined, so both give the same bits on every
//! target, a NaN's included (an inlined copy may order a multiply's operands differently, and
//! with two NaNs x86 keeps the first's).

/// fscale: st(0) * 2^trunc(st(1)), rounded once, as the FPU's (its register holds the scaled
/// value exactly; only the store to a double rounds).
#[inline(never)]
pub fn fscale(st0: f64, st1: f64) -> f64 {
    // 2^n is a normal double here, so one multiply is the answer. A NaN takes the other path.
    if st1 > -1023.0 && st1 < 1024.0 {
        // SAFETY: st1 is within i32's range, and not a NaN.
        let n: i32 = unsafe { st1.to_int_unchecked() };
        return st0 * pow2(n);
    }
    fscale_far(st0, st1)
}

/// 2^n, for a normal double's n (-1022 to 1023).
#[inline(always)]
fn pow2(n: i32) -> f64 {
    f64::from_bits(((n + 1023) as u64) << 52)
}

/// fscale where 2^trunc(st(1)) isn't a normal double.
#[cold]
fn fscale_far(st0: f64, st1: f64) -> f64 {
    if !st1.is_finite() {
        // 2^inf is inf and 2^-inf is 0: 0 * inf and inf * 0 are the FPU's invalid operation.
        return st0 * if st1 == f64::NEG_INFINITY { 0.0 } else { st1 };
    }
    // Past +-2200 every finite st(0) is already an infinity or a zero.
    let mut n = st1.clamp(-2200.0, 2200.0) as i32;
    let mut v = st0;
    while n > 1023 {
        v *= pow2(1023);
        n -= 1023;
    }
    // Down by 2^-969 (-1022 + 53), so that a value which ends up subnormal is still normal
    // before the last multiply: only that one rounds.
    while n < -1022 {
        v *= pow2(-969);
        n += 969;
    }
    v * pow2(n)
}

/// f2xm1: 2^st(0) - 1, by expm1: exp2 and a subtraction lose a small st(0)'s digits (all of
/// them below 2^-53) and -0's sign.
#[inline(never)]
pub fn f2xm1(st0: f64) -> f64 {
    (st0 * std::f64::consts::LN_2).exp_m1()
}

/// fyl2x: st(1) * log2 st(0), the new st(0) once st(0) is popped.
#[inline(never)]
pub fn fyl2x(st0: f64, st1: f64) -> f64 {
    st1 * st0.log2()
}

/// fyl2xp1: st(1) * log2(st(0) + 1), as st(1) * ln_1p(st(0)) * log2(e).
#[inline(never)]
pub fn fyl2xp1(st0: f64, st1: f64) -> f64 {
    st1 * (st0.ln_1p() * std::f64::consts::LOG2_E)
}
