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
pub fn sinh(ctx: &mut Context, x: f64) -> f64 {
    // Wine: msvcrt.spec binds sinh to its musl sinh (libs/musl/src/math/sinh.c): expm1 below
    // log(DBL_MAX), __expo2 (msvcrt's exp, whose overflow is a _matherr/ERANGE report) above; a
    // NaN keeps its sign and comes out quiet. (tools/wineprobe/msvcrt_batch2: sinh(1e300) is
    // inf with errno ERANGE.)
    let bits = x.to_bits();
    let h = if bits >> 63 != 0 { -0.5 } else { 0.5 };
    let ax = f64::from_bits(bits & !(1 << 63));
    let w = (ax.to_bits() >> 32) as u32;
    if w < 0x4086_2e42 {
        let t = libm::expm1(ax);
        if w < 0x3ff0_0000 {
            if w < 0x3e50_0000 {
                return x;
            }
            return h * (2.0 * t - t * t / (t + 1.0));
        }
        return h * (t + t / (t + 1.0));
    }
    if w > 0x7ff0_0000 {
        return f64::from_bits(bits | 0x0008_0000_0000_0000);
    }
    expo2(ctx, ax, 2.0 * h)
}

/// musl's __expo2: exp(x - k ln2) * 2^(k-1) with k = 2043, on msvcrt's exp (which reports its
/// overflow).
// Wine: libs/musl/src/math/__expo2.c.
fn expo2(ctx: &mut Context, x: f64, sign: f64) -> f64 {
    let kln2 = f64::from_bits(0x4096_2066_151a_dd8b);
    let scale = f64::from_bits(0x7fc0_0000_0000_0000); // 2^(2043 / 2), as musl builds it
    exp(ctx, x - kln2) * (sign * scale) * scale
}

/// cosh: musl's algorithm on msvcrt's exp. (libm::cosh is the same algorithm on libm's exp,
/// which rounds differently: cosh(-1) one ulp off Wine's; tools/wineprobe/msvcrt_batch1.)
// Wine: msvcrt.spec binds cosh to its musl cosh (libs/musl/src/math/cosh.c), whose exp() is
// msvcrt's own (its overflow a _matherr/ERANGE report): expm1 below log(2), 0.5 * (exp(x) +
// 1/exp(x)) below log(DBL_MAX), __expo2 above; a NaN keeps its sign and comes out quiet.
#[win32_derive::dllexport(cdecl)]
pub fn cosh(ctx: &mut Context, x: f64) -> f64 {
    let bits = x.to_bits();
    let sign = bits & (1 << 63);
    let ax = f64::from_bits(bits & !(1 << 63));
    let w = (ax.to_bits() >> 32) as u32;
    if w < 0x3fe6_2e42 {
        if w < 0x3e50_0000 {
            // (0x3ff00000 - (26 << 20): |x| < 2^-26)
            return 1.0;
        }
        let t = libm::expm1(ax);
        return 1.0 + t * t / (2.0 * (1.0 + t));
    }
    if w < 0x4086_2e42 {
        let t = exp(ctx, ax);
        return 0.5 * (t + 1.0 / t);
    }
    if w > 0x7ff0_0000 {
        return f64::from_bits(ax.to_bits() | sign | 0x0008_0000_0000_0000);
    }
    expo2(ctx, ax, 1.0)
}

#[win32_derive::dllexport(cdecl)]
pub fn tanh(ctx: &mut Context, x: f64) -> f64 {
    // Wine: dlls/msvcrt/math.c MSVCRT_tanh: a NaN is a _DOMAIN error returning it quieted; else
    // musl's tanh, as libm::tanh.
    if x.is_nan() {
        return math_error(ctx, DOMAIN, "tanh", x, 0.0, quiet(x));
    }
    libm::tanh(x)
}

#[win32_derive::dllexport(cdecl)]
pub fn sqrt(ctx: &mut Context, x: f64) -> f64 {
    // Wine: dlls/msvcrt/math.c MSVCRT_sqrt (sqrt_validate, i386): a NaN is a _DOMAIN error returning
    // it; a negative number one returning ret_nan(TRUE), (x - x) / (x - x), which Wine 12's
    // build folds to the positive quiet NaN 7ff8... (tools/wineprobe/msvcrt_batch2); zeros and
    // infinities are themselves.
    if x.is_nan() {
        math_error(ctx, DOMAIN, "sqrt", x, 0.0, quiet(x))
    } else if x < 0.0 {
        math_error(
            ctx,
            DOMAIN,
            "sqrt",
            x,
            0.0,
            f64::from_bits(0x7ff8_0000_0000_0000),
        )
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
pub fn ldexp(ctx: &mut Context, x: f64, e: i32) -> f64 {
    // Wine: dlls/msvcrt/math.c ldexp: scalbn, then a finite x going infinite is _OVERFLOW and a
    // nonzero finite x going to zero _UNDERFLOW (_matherr, else errno ERANGE).
    let z = libm::scalbn(x, e);
    if x.is_finite() && !z.is_finite() {
        return math_error(ctx, OVERFLOW, "ldexp", x, e as f64, z);
    }
    if x != 0.0 && x.is_finite() && z == 0.0 {
        return math_error(ctx, UNDERFLOW, "ldexp", x, e as f64, z);
    }
    z
}

#[win32_derive::dllexport(cdecl)]
pub fn frexp(ctx: &mut Context, x: f64, e: u32) -> f64 {
    // Wine: msvcrt.spec binds frexp to musl's (libs/musl/src/math/frexp.c): an infinity or NaN is
    // returned with *e untouched.
    if !x.is_finite() {
        return x;
    }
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

/// sqrt(x² + y²) without undue overflow or underflow.
// Wine: dlls/msvcrt/math.c has none of its own: msvcrt.spec binds _hypot to musl's hypot
// (libs/musl/src/math/hypot.c), as libm::hypot is.
#[win32_derive::dllexport(cdecl)]
pub fn _hypot(_ctx: &mut Context, x: f64, y: f64) -> f64 {
    libm::hypot(x, y)
}

/// The magnitude of a struct _complex { double x, y; }, passed by value.
// Wine: dlls/msvcrt/math.c _cabs: sqrt(x * x + y * y), msvcrt's sqrt (so a NaN is its domain
// error).
#[win32_derive::dllexport(cdecl)]
pub fn _cabs(ctx: &mut Context, x: f64, y: f64) -> f64 {
    sqrt(ctx, x * x + y * y)
}

/// The unbiased exponent of x as a double: |x| for an infinity, NaN for NaN; 0 is a
/// singularity (-inf, ERANGE or the _matherr handler).
// Wine: msvcrt.spec binds _logb to its musl logb (libs/musl/src/math/logb.c): x*x when not
// finite, math_error(_SING, "_logb", x, 0, -inf) for 0, else ilogb(x).
#[win32_derive::dllexport(cdecl)]
pub fn _logb(ctx: &mut Context, x: f64) -> f64 {
    if !x.is_finite() {
        x * x
    } else if x == 0.0 {
        math_error(ctx, SING, "_logb", x, 0.0, f64::NEG_INFINITY)
    } else {
        libm::ilogb(x) as f64
    }
}

/// The next double after x toward y; ERANGE when the result overflows to an infinity or is
/// subnormal or zero (and when x == y is zero or subnormal).
// Wine: msvcrt.spec binds _nextafter to its musl nextafter (libs/musl/src/math/nextafter.c,
// with errno added): the same steps on the bit patterns.
#[win32_derive::dllexport(cdecl)]
pub fn _nextafter(ctx: &mut Context, x: f64, y: f64) -> f64 {
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    let (ux, uy) = (x.to_bits(), y.to_bits());
    let exponent = |u: u64| (u >> 52) & 0x7ff;
    if ux == uy {
        if exponent(ux) == 0 {
            set_errno(ctx, ERANGE);
        }
        return y;
    }
    let (ax, ay) = (ux & !(1 << 63), uy & !(1 << 63));
    let r = if ax == 0 {
        if ay == 0 {
            return y;
        }
        (uy & (1 << 63)) | 1
    } else if ax > ay || (ux ^ uy) & (1 << 63) != 0 {
        ux.wrapping_sub(1)
    } else {
        ux.wrapping_add(1)
    };
    let e = exponent(r);
    if e == 0x7ff || e == 0 {
        set_errno(ctx, ERANGE);
    }
    f64::from_bits(r)
}

/// The _CI* functions take their arguments on the x87 stack and leave the result in st(0):
/// one argument is st(0), popped; two are x = st(1), y = st(0), both popped.
// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1/CREATE_FPU_FUNC2: msvcrt's own function (errno and
// _matherr included) on the popped arguments.
fn ci1(ctx: &mut Context, f: fn(&mut Context, f64) -> f64) {
    let x = ctx.cpu.fpu.get(0);
    let r = f(ctx, x);
    ctx.cpu.fpu.set(0, r);
}

fn ci2(ctx: &mut Context, f: fn(&mut Context, f64, f64) -> f64) {
    let y = ctx.cpu.fpu.get(0);
    let x = ctx.cpu.fpu.get(1);
    ctx.cpu.fpu.pop();
    let r = f(ctx, x, y);
    ctx.cpu.fpu.set(0, r);
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIacos)
#[win32_derive::dllexport(cdecl)]
pub fn _CIacos(ctx: &mut Context) {
    ci1(ctx, acos)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIasin)
#[win32_derive::dllexport(cdecl)]
pub fn _CIasin(ctx: &mut Context) {
    ci1(ctx, asin)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIatan)
#[win32_derive::dllexport(cdecl)]
pub fn _CIatan(ctx: &mut Context) {
    ci1(ctx, atan)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC2(_CIatan2)
#[win32_derive::dllexport(cdecl)]
pub fn _CIatan2(ctx: &mut Context) {
    ci2(ctx, atan2)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIcos)
#[win32_derive::dllexport(cdecl)]
pub fn _CIcos(ctx: &mut Context) {
    ci1(ctx, cos)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIcosh)
#[win32_derive::dllexport(cdecl)]
pub fn _CIcosh(ctx: &mut Context) {
    ci1(ctx, cosh)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIexp)
#[win32_derive::dllexport(cdecl)]
pub fn _CIexp(ctx: &mut Context) {
    ci1(ctx, exp)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC2(_CIfmod)
#[win32_derive::dllexport(cdecl)]
pub fn _CIfmod(ctx: &mut Context) {
    ci2(ctx, fmod)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIlog)
#[win32_derive::dllexport(cdecl)]
pub fn _CIlog(ctx: &mut Context) {
    ci1(ctx, log)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIlog10)
#[win32_derive::dllexport(cdecl)]
pub fn _CIlog10(ctx: &mut Context) {
    ci1(ctx, log10)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC2(_CIpow)
#[win32_derive::dllexport(cdecl)]
pub fn _CIpow(ctx: &mut Context) {
    ci2(ctx, pow)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIsin)
#[win32_derive::dllexport(cdecl)]
pub fn _CIsin(ctx: &mut Context) {
    ci1(ctx, sin)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIsinh)
#[win32_derive::dllexport(cdecl)]
pub fn _CIsinh(ctx: &mut Context) {
    ci1(ctx, sinh)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CIsqrt, sqrt): the same domain errors as sqrt, but
// a negative argument gives the x87 default NaN fff8... (recorded under Wine 12,
// tools/wineprobe/msvcrt_batch1), where sqrt's ret_nan folds to 7ff8....
#[win32_derive::dllexport(cdecl)]
pub fn _CIsqrt(ctx: &mut Context) {
    fn ci_sqrt(ctx: &mut Context, x: f64) -> f64 {
        if x < 0.0 {
            math_error(ctx, DOMAIN, "sqrt", x, 0.0, default_nan())
        } else {
            sqrt(ctx, x)
        }
    }
    ci1(ctx, ci_sqrt)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CItan)
#[win32_derive::dllexport(cdecl)]
pub fn _CItan(ctx: &mut Context) {
    ci1(ctx, tan)
}

// Wine: dlls/msvcrt/math.c CREATE_FPU_FUNC1(_CItanh)
#[win32_derive::dllexport(cdecl)]
pub fn _CItanh(ctx: &mut Context) {
    ci1(ctx, tanh)
}
