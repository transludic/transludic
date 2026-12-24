//! The x87 control word's precision (PC, bits 8-9) and rounding (RC, bits 10-11) control in
//! arithmetic and in fst m32 (deusex-web issue 2463).
//!
//! The stack keeps f64s, so the f64 operation's result is right as it is when RC is nearest and
//! PC is 53 or 64 bits (`x87_cw_plain`, one test on the control word; PC = 64 is computed at 53
//! bits, an approximation reported once by `note_control`). Otherwise the result is rounded again
//! (`round_cw`), to 24 significand bits when PC = 00, by RC:
//! - Intel SDM vol. 1 8.1.5.2: PC affects only fadd, fsub, fsubr, fmul, fdiv, fdivr (and their
//!   p, m32, m64 and fi* forms) and fsqrt; loads (fld, fild), stores and fist keep the operand.
//!   The host x87 agrees (`x87oracle fild32 07f 01000001` keeps all 25 bits).
//! - PC = 24 rounds the significand only: the extended exponent range stays, so a result is
//!   never rounded to a single's range. The f64 stack can't hold the extended range (results
//!   outside a double's normal range stay approximate), noted by `note_control`.
//! - The reserved PC = 01 computes like PC = 64 on the host x87 (x87oracle fdiv 17f 1 3:
//!   3ffdaaaaaaaaaaaaaaab), so it is treated as 64.
//!
//! Rounding the f64 result x again is exact given the sign of the exact result's distance from x
//! (`delta`, computed only when it decides): the 24-bit values and their midpoints are all
//! doubles, and x is the nearest double to the exact result, so the exact result lies on the
//! same side of each of them as x, unless x is one. If x is a 24-bit value (or, rounding to
//! nearest, a midpoint), the sign decides: chop, floor and ceil move one 24-bit step when the
//! exact result lies beyond x that way (x87oracle fsub c7f 1 2^-60 -> 3fefffffe0000000), and
//! nearest goes to the exact result's side. (Round-to-nearest twice is also innocuous by
//! itself for 24-bit operands, since 53 >= 2*24+2, but x87 operands may have 53 bits.) The
//! sign comes from an exact residual: TwoSum for a sum, fma for a product, quotient and root.
//! PC = 53 (and 64) with a directed RC is the same with no bits dropped.
//!
//! Precision control is opt-in (user, 2026-12-21): by default PC = 24 is ignored and computed at
//! 53 bits, as if PC were 53 (`x87_pc_force`), and reported once (`note_control`). RC always
//! applies. THESEUS_X87_PC=1, read once at startup (winapi interp::configure, dos flat::run;
//! `set_x87_pc`), turns PC = 24 on for the interpreter and tc's Rust through
//! `x87_cw_plain` and `round_cw`, the JIT through its modes (jit ir.rs X87Mode::of and the
//! control-word tests it emits).

use std::sync::atomic::{AtomicPtr, AtomicU8, AtomicU16, Ordering};
use std::sync::{Mutex, MutexGuard};

#[cfg(test)]
mod force_tests;

/// The bits OR'd into the control word before its precision control is read: 0x200 (PC = 53)
/// while PC = 24 is ignored (the default), 0 with THESEUS_X87_PC=1. tc IR always computes at FP64.
static PC_FORCE: AtomicU16 = AtomicU16::new(0x200);

/// Whether precision control applies (THESEUS_X87_PC=1): set once at startup, before any code
/// runs or is compiled (the JIT bakes it into its regions). Tests use `x87_pc_scope` instead
/// (theseus-jit's: its tests_exec::pc_scope, which holds its test lock too).
pub fn set_x87_pc(on: bool) {
    PC_FORCE.store(if on { 0 } else { 0x200 }, Ordering::Relaxed);
}

/// Tests only: the force set to `on` (as `set_x87_pc`) until the scope is dropped, which puts the
/// previous value back. The force is process-wide and cargo runs a binary's tests on parallel
/// threads, so a scope holds a lock for its life: tests that set the force, or whose results
/// depend on it, take one (before any other test lock) and never see another's value.
#[doc(hidden)]
pub fn x87_pc_scope(on: bool) -> X87PcScope {
    static LOCK: Mutex<()> = Mutex::new(());
    // A test that panicked in its scope poisons the lock; its value was put back on unwinding.
    let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev = x87_pc_force();
    set_x87_pc(on);
    X87PcScope { prev, _lock: lock }
}

/// `x87_pc_scope`'s guard: dropping it restores the force, then frees the lock.
#[doc(hidden)]
pub struct X87PcScope {
    prev: u16,
    _lock: MutexGuard<'static, ()>,
}

impl Drop for X87PcScope {
    fn drop(&mut self) {
        PC_FORCE.store(self.prev, Ordering::Relaxed);
    }
}

/// Whether precision control applies (`set_x87_pc`).
pub fn x87_pc_on() -> bool {
    x87_pc_force() == 0
}

/// What to OR into a control word before reading its PC: 0x200 while PC = 24 is ignored, else 0.
#[inline(always)]
pub fn x87_pc_force() -> u16 {
    // Set once at startup: a loop may as well read it once.
    crate::interrupt::polled!(PC_FORCE)
}

/// Whether the f64 operation's result is the x87's (RC nearest, PC 53 or 64 bits or the
/// reserved 01): the common control words 0x027f and 0x037f; with PC = 24 ignored (the default,
/// `x87_pc_force`), any control word with RC nearest.
#[inline(always)]
pub fn x87_cw_plain(cw: u16) -> bool {
    cw & 0xc00 == 0 && (cw & 0x300 != 0 || x87_pc_force() != 0)
}

/// fadd and its forms: `a + b` under the control word `cw`.
#[inline(always)]
pub fn x87_add(cw: u16, a: f64, b: f64) -> f64 {
    let x = a + b;
    if x87_cw_plain(cw) {
        x
    } else {
        add_slow(cw, a, b, x)
    }
}

/// fsub and its forms (fsubr swaps the operands): `a - b` under `cw`.
#[inline(always)]
pub fn x87_sub(cw: u16, a: f64, b: f64) -> f64 {
    let x = a - b;
    if x87_cw_plain(cw) {
        x
    } else {
        add_slow(cw, a, -b, x)
    }
}

/// fmul and its forms: `a * b` under `cw`.
#[inline(always)]
pub fn x87_mul(cw: u16, a: f64, b: f64) -> f64 {
    let x = a * b;
    if x87_cw_plain(cw) {
        x
    } else {
        mul_slow(cw, a, b, x)
    }
}

/// fdiv and its forms (fdivr swaps the operands): `a / b` under `cw`.
#[inline(always)]
pub fn x87_div(cw: u16, a: f64, b: f64) -> f64 {
    let x = a / b;
    if x87_cw_plain(cw) {
        x
    } else {
        div_slow(cw, a, b, x)
    }
}

/// fsqrt: the square root of `a` under `cw`.
#[inline(always)]
pub fn x87_sqrt(cw: u16, a: f64) -> f64 {
    let x = a.sqrt();
    if x87_cw_plain(cw) {
        x
    } else {
        sqrt_slow(cw, a, x)
    }
}

/// fst/fstp m32: `v` rounded to a single by RC (PC doesn't apply; SDM vol. 1 4.8.4).
#[inline(always)]
pub fn x87_to_f32(cw: u16, v: f64) -> f32 {
    let f = v as f32;
    if cw & 0xc00 == 0 {
        f
    } else {
        f32_slow(cw, v, f)
    }
}

/// tc's function-mode forms of the six operations above (codegen func.rs localize; deusex-web
/// issue 2620): `plain` is the function's `x87_cw_plain(control)` as of the last point where the
/// control word could have changed (the function's entry, each call's return, fldcw and the other
/// control-word loads, a resumed fault), so that a loop of x87 arithmetic tests one register
/// instead of reloading the control word after every store. `plain` is never true while `*cw`
/// isn't plain; a stale false only costs the full check against `*cw`, read on that path alone.
#[inline(always)]
pub fn x87_add_p(plain: bool, cw: &u16, a: f64, b: f64) -> f64 {
    if plain { a + b } else { x87_add_n(*cw, a, b) }
}

/// [`x87_sub`] given `plain` (see [`x87_add_p`]).
#[inline(always)]
pub fn x87_sub_p(plain: bool, cw: &u16, a: f64, b: f64) -> f64 {
    if plain { a - b } else { x87_sub_n(*cw, a, b) }
}

/// [`x87_mul`] given `plain` (see [`x87_add_p`]).
#[inline(always)]
pub fn x87_mul_p(plain: bool, cw: &u16, a: f64, b: f64) -> f64 {
    if plain { a * b } else { x87_mul_n(*cw, a, b) }
}

/// [`x87_div`] given `plain` (see [`x87_add_p`]).
#[inline(always)]
pub fn x87_div_p(plain: bool, cw: &u16, a: f64, b: f64) -> f64 {
    if plain { a / b } else { x87_div_n(*cw, a, b) }
}

/// [`x87_sqrt`] given `plain` (see [`x87_add_p`]).
#[inline(always)]
pub fn x87_sqrt_p(plain: bool, cw: &u16, a: f64) -> f64 {
    if plain { a.sqrt() } else { x87_sqrt_n(*cw, a) }
}

/// [`x87_to_f32`] given `plain` (see [`x87_add_p`]): a plain control word rounds to nearest.
#[inline(always)]
pub fn x87_to_f32_p(plain: bool, cw: &u16, v: f64) -> f32 {
    if plain {
        v as f32
    } else {
        x87_to_f32_n(*cw, v)
    }
}

/// The six `_p` operations' path when the function's control word isn't known to be plain: the
/// full check, out of line, so that each x87 operation adds a call to the translated code rather
/// than the check and the slow path's call (deusex-web issue 2620: tc's x87 functions doubled in
/// size). Under a control word that isn't plain the slow path's call is taken anyway.
#[inline(never)]
fn x87_add_n(cw: u16, a: f64, b: f64) -> f64 {
    x87_add(cw, a, b)
}

#[inline(never)]
fn x87_sub_n(cw: u16, a: f64, b: f64) -> f64 {
    x87_sub(cw, a, b)
}

#[inline(never)]
fn x87_mul_n(cw: u16, a: f64, b: f64) -> f64 {
    x87_mul(cw, a, b)
}

#[inline(never)]
fn x87_div_n(cw: u16, a: f64, b: f64) -> f64 {
    x87_div(cw, a, b)
}

#[inline(never)]
fn x87_sqrt_n(cw: u16, a: f64) -> f64 {
    x87_sqrt(cw, a)
}

#[inline(never)]
fn x87_to_f32_n(cw: u16, v: f64) -> f32 {
    x87_to_f32(cw, v)
}

#[cold]
#[inline(never)]
pub fn add_slow(cw: u16, a: f64, b: f64, x: f64) -> f64 {
    if x.is_infinite() && a.is_finite() && b.is_finite() {
        return overflow_cw(cw, x);
    }
    if x == 0.0 {
        // An exact zero sum of operands of opposite signs is +0, -0 rounding down (SDM vol. 1
        // 4.8.3.2 / IEEE 754 6.3; x87oracle fsub 67f 1 1 -> -0). Zeros of the same sign keep it.
        return if cw & 0xc00 == 0x400 && (a.is_sign_negative() || b.is_sign_negative()) {
            -0.0
        } else {
            x
        };
    }
    round_cw(cw, x, || {
        // TwoSum (Knuth): the exact error of x = a + b, for finite x.
        let bb = x - a;
        (a - (x - bb)) + (b - bb)
    })
}

/// The residual of a product, quotient or root near the bottom of a double's range can be less
/// than half the smallest subnormal: fma then gives 0, "exact" (issue 2937). Its bits go down to
/// 2^-105 of the product's (the dividend's, the radicand's), so below TINY (2^-900) the residual
/// is taken of operands scaled up by 2^200 (UP), which is exact and brings it to 2^-980 at least.
const TINY: f64 = f64::from_bits((1023 - 900) << 52);
const UP: f64 = f64::from_bits((1023 + 200) << 52);
const SQRT_UP: f64 = f64::from_bits((1023 + 100) << 52);

#[cold]
#[inline(never)]
pub fn mul_slow(cw: u16, a: f64, b: f64, x: f64) -> f64 {
    if x.is_infinite() && a.is_finite() && b.is_finite() {
        return overflow_cw(cw, x);
    }
    round_cw(cw, x, || {
        // Even the scaled product can underflow. Only its sign is needed.
        if x == 0.0 && a != 0.0 && b != 0.0 {
            return 1.0f64.copysign(x);
        }
        if x.abs() < TINY {
            // (No overflow: b is at least 2^-1074, so a is below 2^175.)
            (a * UP).mul_add(b, -(x * UP))
        } else {
            a.mul_add(b, -x)
        }
    })
}

#[cold]
#[inline(never)]
pub fn div_slow(cw: u16, a: f64, b: f64, x: f64) -> f64 {
    // A finite dividend over zero is an exact infinity (the zero-divide response), not an
    // overflow.
    if x.is_infinite() && a.is_finite() && b.is_finite() && b != 0.0 {
        return overflow_cw(cw, x);
    }
    // a/b - x = (a - x*b) / b: the residual's sign, flipped for a negative divisor.
    round_cw(cw, x, || {
        if x == 0.0 {
            return if a != 0.0 && b.is_finite() {
                1.0f64.copysign(x)
            } else {
                0.0
            };
        }
        let r = if a.abs() < TINY {
            // (No overflow: b is at least 2^-1074, so x is below 2^175.)
            (-(x * UP)).mul_add(b, a * UP)
        } else {
            (-x).mul_add(b, a)
        };
        if b < 0.0 { -r } else { r }
    })
}

#[cold]
#[inline(never)]
pub fn sqrt_slow(cw: u16, a: f64, x: f64) -> f64 {
    // sqrt(a) - x = (a - x*x) / (sqrt(a) + x): the residual's sign.
    round_cw(cw, x, || {
        if a < TINY {
            let y = x * SQRT_UP;
            (-y).mul_add(y, a * UP)
        } else {
            (-x).mul_add(x, a)
        }
    })
}

#[cold]
#[inline(never)]
pub fn f32_slow(cw: u16, v: f64, f: f32) -> f32 {
    let back = f as f64;
    if v.is_nan() || back == v {
        return f;
    }
    // f is v rounded to nearest; step it one single toward the side RC asks for.
    let toward_zero = match (cw >> 10) & 3 {
        3 => true,
        1 => v > 0.0,
        _ => v < 0.0,
    };
    let above = back.abs() > v.abs();
    let b = f.to_bits();
    f32::from_bits(if toward_zero && above {
        b - 1
    } else if !toward_zero && !above {
        b + 1
    } else {
        b
    })
}

/// A result of finite operands past a double's range (`x`, the f64 operation's infinity) under
/// `cw`. The x87 keeps it in the extended exponent range, whatever PC is, and storing it (fst
/// m64) overflows by RC (SDM vol. 1 4.9.1.4): to the largest finite double, of its sign, when RC
/// rounds it toward zero (chop, floor of a positive, ceil of a negative), else to the infinity.
/// The f64 stack keeps what fst m64 stores (x87oracle fadd e7f / 67f 7fefffffffffffff
/// 7fefffffffffffff: m64 7fefffffffffffff; deusex-web issue 2551).
#[inline]
fn overflow_cw(cw: u16, x: f64) -> f64 {
    let toward_zero = match (cw >> 10) & 3 {
        0 => false,
        1 => x > 0.0,
        2 => x < 0.0,
        _ => true,
    };
    if toward_zero { f64::MAX.copysign(x) } else { x }
}

/// `x` (a result rounded to nearest double) rounded by the control word's PC and RC, given
/// `delta`: a value with the sign of (exact result - x), 0 when x is exact; called only when the
/// sign decides. NaN, infinities and exact zeros pass through.
#[inline]
pub fn round_cw(cw: u16, x: f64, delta: impl FnOnce() -> f64) -> f64 {
    let cw = if cw & 0x300 == 0 {
        cw | x87_pc_force()
    } else {
        cw
    };
    if !x.is_finite() {
        return x;
    }
    // A nonzero exact result can be nearer signed zero than the first
    // subnormal. Directed rounding away from zero still needs one ulp.
    if x == 0.0 {
        let away = if x.is_sign_negative() { 0x400 } else { 0x800 };
        return if cw & 0xc00 == away && delta() != 0.0 {
            f64::from_bits(1).copysign(x)
        } else {
            x
        };
    }
    let bits = x.to_bits();
    let sign = bits & 1 << 63;
    let neg = sign != 0;
    let mag = bits ^ sign;
    // The significand bits PC = 24 drops: 29 of a normal double's 53; of a subnormal's, all
    // past its 24th significant bit (approximate: the x87 keeps 24 there too).
    let drop = if cw & 0x300 == 0 {
        let width = if mag >> 52 != 0 {
            53
        } else {
            64 - mag.leading_zeros()
        };
        width.saturating_sub(24)
    } else {
        0
    };
    let one = 1u64 << drop;
    let lo = mag & (one - 1);
    let base = mag - lo;
    // Whether the exact result's magnitude lies above |x|.
    let beyond = |d: f64| -> core::cmp::Ordering {
        if d == 0.0 {
            core::cmp::Ordering::Equal
        } else if (d < 0.0) == neg {
            core::cmp::Ordering::Greater
        } else {
            core::cmp::Ordering::Less
        }
    };
    use core::cmp::Ordering::*;
    let m = match (cw >> 10) & 3 {
        0 => {
            if drop == 0 {
                return x;
            }
            let half = one >> 1;
            let up = match lo.cmp(&half) {
                Greater => true,
                Less => false,
                Equal => match beyond(delta()) {
                    Greater => true,
                    Less => false,
                    Equal => base & one != 0,
                },
            };
            if up { base + one } else { base }
        }
        // Away from zero: ceil of a positive, floor of a negative.
        rc if rc != 3 && (rc == 2) != neg => {
            if lo != 0 || beyond(delta()) == Greater {
                base + one
            } else {
                base
            }
        }
        // Toward zero: chop, floor of a positive, ceil of a negative. One step below a power of
        // two is the integer one below on the bits (the exponent borrows, the kept bits fill).
        _ => {
            if lo == 0 && beyond(delta()) == Less {
                base - one
            } else {
                base
            }
        }
    };
    f64::from_bits(sign | m)
}

/// The platform's notice for what the x87 model computes differently (winapi: the faked
/// registry, kind "differs"): (kind, area, what).
pub type NoticeFn = fn(&'static str, &'static str, &str);

static NOTICE: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());
/// The notices already given (bit per `Approx`): each once per process.
static NOTED: AtomicU8 = AtomicU8::new(0);

pub fn set_x87_notice(f: NoticeFn) {
    NOTICE.store(f as *mut (), Ordering::Relaxed);
}

/// Forgets the notices given, so that a test can see one fire (each is given once per process).
#[doc(hidden)]
pub fn x87_notice_reset() {
    NOTED.store(0, Ordering::Relaxed);
}

/// The notices given so far (note_control's bits: 1 for PC 24 bits, 2 for PC 64 bits or the
/// reserved value). The JIT compiles a fldcw's check for only the others (deusex-web issue 2620).
pub fn x87_noted() -> u8 {
    NOTED.load(Ordering::Relaxed)
}

/// A control word loaded (fldcw, fldenv, frstor, fxrstor, fninit): report once what stays
/// approximate under it. Costs one test unless PC is 24 or 64 bits.
#[inline]
pub fn note_control(cw: u16) {
    let bit = match cw & 0x300 {
        0x000 => 1,
        0x200 => return,
        _ => 2,
    };
    if NOTED.load(Ordering::Relaxed) & bit == 0 {
        note_slow(bit, cw);
    }
}

#[cold]
fn note_slow(bit: u8, cw: u16) {
    if NOTED.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
        return;
    }
    let what = if bit == 1 && !x87_pc_on() {
        format!(
            "x87 precision control 24 bits (fldcw {cw:#06x}) ignored: arithmetic computed at 53 \
             bits (THESEUS_X87_PC=1 rounds significands to 24 bits)"
        )
    } else if bit == 1 {
        format!(
            "x87 precision control 24 bits (fldcw {cw:#06x}): significands rounded to 24 bits; \
             the extended exponent range is not modelled (f64 stack: results outside a double's \
             normal range differ)"
        )
    } else {
        format!(
            "x87 precision control 64 bits (control word {cw:#06x}): arithmetic computed at 53 \
             bits (f64 stack), so results can differ in the last bits"
        )
    };
    let f = NOTICE.load(Ordering::Relaxed);
    if f.is_null() {
        log::warn!("THESEUS x87 differs: {what}");
    } else {
        // SAFETY: only `set_x87_notice` stores, a NoticeFn.
        let f: NoticeFn = unsafe { std::mem::transmute::<*mut (), NoticeFn>(f) };
        f("differs", "x87", &what);
    }
}

pub(crate) fn note_x87_rc(cw: u16) {
    static WARN: std::sync::Once = std::sync::Once::new();
    if cw & 0xc00 != 0 {
        WARN.call_once(|| eprintln!("Guest returned with non-nearest x87 rounding (CW {cw:#06x}). Compiled arithmetic and single stores assume nearest across calls."));
    }
}
