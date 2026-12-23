//! x87 steps that the interpreter (interp_isa.rs fpu) and tc IR (tcir.rs's `tcir_*` externs,
//! jit ir::X87Rt) share: one copy of each, never inlined, so both give the same bits on every
//! target, a NaN's included (an inlined copy may order a multiply's operands differently, and
//! with two NaNs x86 keeps the first's).

/// fscale: st(0) * 2^trunc(st(1)).
#[inline(never)]
pub fn fscale(st0: f64, st1: f64) -> f64 {
    st0 * 2f64.powf(st1.trunc())
}

/// f2xm1: 2^st(0) - 1.
#[inline(never)]
pub fn f2xm1(st0: f64) -> f64 {
    st0.exp2() - 1.0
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
