//! Math functions: the `libm` crate (Rust ports of FreeBSD's msun), except exp, log and pow
//! (see musl.rs); plus msvcrt's error reporting: the program's matherr handler
//! (__setusermatherr) sees each domain, singularity, overflow and underflow error, and errno
//! is set when it doesn't take over. Which inputs are errors follows msvcrt's documented
//! _matherr cases, as Wine's msvcrt reproduces them.

use runtime::Context;

use super::{
    EDOM, ERANGE, call_cdecl, heap, musl, ptr_size, set_errno, state, static_str, write_ptr,
};

pub(super) const DOMAIN: i32 = 1;
pub(super) const SING: i32 = 2;
pub(super) const OVERFLOW: i32 = 3;
pub(super) const UNDERFLOW: i32 = 4;

/// The NaN x86 produces for an invalid operation (0/0, inf-inf): negative, quiet.
pub(super) fn default_nan() -> f64 {
    f64::from_bits(0xfff8_0000_0000_0000)
}

/// A NaN operand comes out quieted, as x86 arithmetic passes it through.
fn quiet(x: f64) -> f64 {
    f64::from_bits(x.to_bits() | 0x0008_0000_0000_0000)
}

// provenance-begin: wine-informed dlls/msvcrt/math.c math_error (lines 122-151) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Report a math error (msvcrt's _matherr protocol) and return the result: struct _exception goes
/// to the program's handler, which may replace retval; errno is set unless it returns
/// nonzero.
fn math_error(
    ctx: &mut Context,
    kind: i32,
    name: &'static str,
    arg1: f64,
    arg2: f64,
    retval: f64,
) -> f64 {
    let handler = state().matherr;
    if handler != 0 {
        // struct _exception { int type; char *name; double arg1, arg2, retval; }
        let ps = ptr_size(ctx);
        let e = heap::alloc(ctx, 8 + 4 * 8);
        let name = static_str(ctx, name);
        ctx.memory.write::<i32>(e, kind);
        write_ptr(ctx, e + ps, name);
        let d = e + 2 * ps.max(4);
        ctx.memory.write::<u64>(d, arg1.to_bits());
        ctx.memory.write::<u64>(d + 8, arg2.to_bits());
        ctx.memory.write::<u64>(d + 16, retval.to_bits());
        let handled = call_cdecl(ctx, handler, &[e]) != 0;
        let retval = f64::from_bits(ctx.memory.read::<u64>(d + 16));
        heap::release(ctx, e);
        if handled {
            return retval;
        }
        set_math_errno(ctx, kind);
        return retval;
    }
    set_math_errno(ctx, kind);
    retval
}

fn set_math_errno(ctx: &mut Context, kind: i32) {
    match kind {
        DOMAIN => set_errno(ctx, EDOM),
        SING | OVERFLOW => set_errno(ctx, ERANGE),
        _ => {}
    }
}
// provenance-end

/// The NaN `(a op b)` gives when one of them is NaN, else x86's default NaN.
fn nan_of(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        quiet(a)
    } else if b.is_nan() {
        quiet(b)
    } else {
        default_nan()
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn acos(ctx: &mut Context, x: f64) -> f64 {
    if x.is_nan() {
        x
    } else if x.abs() > 1.0 {
        math_error(ctx, DOMAIN, "acos", x, 0.0, default_nan())
    } else {
        libm::acos(x)
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn asin(ctx: &mut Context, x: f64) -> f64 {
    if x.is_nan() || x.abs() > 1.0 {
        math_error(ctx, DOMAIN, "asin", x, 0.0, nan_of(x, 0.0))
    } else {
        libm::asin(x)
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn atan(ctx: &mut Context, x: f64) -> f64 {
    if x.is_nan() {
        math_error(ctx, DOMAIN, "atan", x, 0.0, x)
    } else {
        libm::atan(x)
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn atan2(_ctx: &mut Context, y: f64, x: f64) -> f64 {
    libm::atan2(y, x)
}

/// sin, cos and tan: an infinite argument is a domain error.
fn trig(ctx: &mut Context, name: &'static str, x: f64, f: fn(f64) -> f64) -> f64 {
    if x.is_infinite() {
        math_error(ctx, DOMAIN, name, x, 0.0, default_nan())
    } else if x.is_nan() {
        quiet(x)
    } else {
        f(x)
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn sin(ctx: &mut Context, x: f64) -> f64 {
    trig(ctx, "sin", x, libm::sin)
}

#[win32_derive::dllexport(cdecl)]
pub fn cos(ctx: &mut Context, x: f64) -> f64 {
    trig(ctx, "cos", x, libm::cos)
}

#[win32_derive::dllexport(cdecl)]
pub fn tan(ctx: &mut Context, x: f64) -> f64 {
    trig(ctx, "tan", x, libm::tan)
}

#[win32_derive::dllexport(cdecl)]
pub fn sinh(_ctx: &mut Context, x: f64) -> f64 {
    libm::sinh(x)
}

#[win32_derive::dllexport(cdecl)]
pub fn cosh(_ctx: &mut Context, x: f64) -> f64 {
    libm::cosh(x)
}

#[win32_derive::dllexport(cdecl)]
pub fn tanh(_ctx: &mut Context, x: f64) -> f64 {
    libm::tanh(x)
}

#[win32_derive::dllexport(cdecl)]
pub fn sqrt(ctx: &mut Context, x: f64) -> f64 {
    if x.is_nan() {
        quiet(x)
    } else if x < 0.0 {
        math_error(ctx, DOMAIN, "sqrt", x, 0.0, default_nan())
    } else {
        libm::sqrt(x)
    }
}

/// The result of one of musl.rs's functions, its errors reported.
fn report(ctx: &mut Context, name: &'static str, x: f64, y: f64, r: musl::MathResult) -> f64 {
    match r {
        Ok(v) => v,
        Err((kind, retval)) => math_error(ctx, kind, name, x, y, retval),
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn log(ctx: &mut Context, x: f64) -> f64 {
    report(ctx, "log", x, 0.0, musl::log(x))
}

/// Zero is a singularity, negatives a domain error.
#[win32_derive::dllexport(cdecl)]
pub fn log10(ctx: &mut Context, x: f64) -> f64 {
    if x == 0.0 {
        math_error(ctx, SING, "log10", x, 0.0, f64::NEG_INFINITY)
    } else if x.is_nan() {
        x
    } else if x < 0.0 {
        math_error(ctx, DOMAIN, "log10", x, 0.0, default_nan())
    } else {
        libm::log10(x)
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn exp(ctx: &mut Context, x: f64) -> f64 {
    if x.is_nan() {
        return math_error(ctx, DOMAIN, "exp", x, 0.0, quiet(x));
    }
    report(ctx, "exp", x, 0.0, musl::exp(x))
}

#[win32_derive::dllexport(cdecl)]
pub fn pow(ctx: &mut Context, x: f64, y: f64) -> f64 {
    report(ctx, "pow", x, y, musl::pow(x, y))
}

#[win32_derive::dllexport(cdecl)]
pub fn fmod(ctx: &mut Context, x: f64, y: f64) -> f64 {
    if x.is_infinite() {
        math_error(ctx, DOMAIN, "fmod", x, y, nan_of(y, 0.0))
    } else if y == 0.0 || y.is_nan() || x.is_nan() {
        nan_of(x, y)
    } else {
        libm::fmod(x, y)
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn floor(_ctx: &mut Context, x: f64) -> f64 {
    libm::floor(x)
}

#[win32_derive::dllexport(cdecl)]
pub fn ceil(_ctx: &mut Context, x: f64) -> f64 {
    libm::ceil(x)
}

#[win32_derive::dllexport(cdecl)]
pub fn fabs(_ctx: &mut Context, x: f64) -> f64 {
    x.abs()
}

#[win32_derive::dllexport(cdecl)]
pub fn ldexp(_ctx: &mut Context, x: f64, e: i32) -> f64 {
    libm::ldexp(x, e)
}

#[win32_derive::dllexport(cdecl)]
pub fn frexp(ctx: &mut Context, x: f64, e: u32) -> f64 {
    let (m, n) = libm::frexp(x);
    ctx.memory.write::<i32>(e, n);
    m
}

#[win32_derive::dllexport(cdecl)]
pub fn modf(ctx: &mut Context, x: f64, int: u32) -> f64 {
    let (frac, whole) = libm::modf(x);
    ctx.memory.write::<u64>(int, whole.to_bits());
    frac
}
