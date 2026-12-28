// SPDX-License-Identifier: Apache-2.0 AND BSD-3-Clause
// The format engine is a port of FreeBSD libc (the notice below); the rest is Apache-2.0.
// See NOTICE and doc/LICENSING.md.

//! The printf family: one format engine for narrow and wide output, over variadic slots or a
//! va_list.
//!
//! Provenance: `format` is a Rust port of FreeBSD libc's format engine,
//! lib/libc/stdio/vfprintf.c (`__vfprintf`), and `ujtoa` of __ujtoa in printfcommon.h, both
//! BSD-3-Clause (notice below): the conversion switch and the output layout (blank padding,
//! sign, 0x prefix, zero padding, precision zeros, the text, the floating-point digit layout,
//! left-adjust padding). One engine serves the wide functions too (vfwprintf.c is the same
//! code over wchar_t). Float digits come from Rust's exact float formatting instead of dtoa;
//! %a (`hex_float`) is written for msvcrt's form, not taken from FreeBSD. Unlike Microsoft's
//! msvcrt, which prints at most 17 significant digits and then zeros ("%.20f" of 0.1 is
//! 0.10000000000000001000), all digits are exact. Added for msvcrt.dll, following
//! Microsoft's documentation, what Windows does in Wine's msvcrt conformance tests, and
//! where those say nothing, Microsoft's MSVCRT.dll 5.00.7303 (32-bit, run under Wine):
//! - size prefixes I64, I32, I (pointer-sized), z and t only before an integer conversion,
//!   hh as h, L/F/N ignored, w (wide); flags, width, precision and size in that order;
//! - %s/%c narrow and %S/%C wide in the narrow functions, the other way around in the wide
//!   ones (h: narrow, l/w: wide); wide text the narrow output can't hold fails the call;
//! - %p: pointer-sized uppercase hex digits, "0X" with #;
//! - "%%" only right after the '%'; an invalid conversion prints nothing and its character
//!   is read again as text; digits after a * width extend it;
//! - floats: rounding half away from zero on the exact decimal value, at least three
//!   exponent digits, %a with all 13 hex digits (subnormals not normalized); infinities and
//!   NaNs as "1.#INF", "1.#IND", "1.#QNAN", "1.#SNAN" laid out as if they were digits
//!   (precision rounds the characters: "%.2f" gives "1.#J"), zero padding included.
//!
//! FreeBSD's notice for vfprintf.c:
//!
//! Copyright (c) 1990, 1993 The Regents of the University of California. All rights
//! reserved. This code is derived from software contributed to Berkeley by Chris Torek.
//! Copyright (c) 2011 The FreeBSD Foundation. Portions of this software were developed by
//! David Chisnall under sponsorship from the FreeBSD Foundation.
//!
//! Redistribution and use in source and binary forms, with or without modification, are
//! permitted provided that the following conditions are met:
//! 1. Redistributions of source code must retain the above copyright notice, this list of
//!    conditions and the following disclaimer.
//! 2. Redistributions in binary form must reproduce the above copyright notice, this list of
//!    conditions and the following disclaimer in the documentation and/or other materials
//!    provided with the distribution.
//! 3. Neither the name of the University nor the names of its contributors may be used to
//!    endorse or promote products derived from this software without specific prior written
//!    permission.
//!
//! THIS SOFTWARE IS PROVIDED BY THE REGENTS AND CONTRIBUTORS ``AS IS'' AND ANY EXPRESS OR
//! IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF
//! MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE
//! REGENTS OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY,
//! OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//! SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
//! THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR
//! OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
//! POSSIBILITY OF SUCH DAMAGE.

use runtime::Context;

use super::stdio::{self, FileOut};

/// Variadic arguments: consecutive stack slots (a varargs builtin's) or a va_list (a pointer
/// to them). 64-bit code: one 8-byte slot per argument (doubles too). 32-bit code: 4 bytes,
/// 8 for doubles and 64-bit integers.
pub struct Args {
    addr: u32,
    long_mode: bool,
}

impl Args {
    /// The arguments of the running varargs builtin from its `index`th parameter on (0 is the
    /// first). Its return address is at the stack pointer (see the dllexport wrappers).
    pub fn stack(ctx: &Context, index: u32) -> Args {
        let (sp, slot) = if ctx.cpu.long_mode() {
            (crate::rsp(ctx), 8)
        } else {
            (ctx.cpu.regs.esp, 4)
        };
        Args {
            addr: sp + slot * (index + 1),
            long_mode: ctx.cpu.long_mode(),
        }
    }

    /// The arguments a va_list points at.
    pub fn va_list(ctx: &Context, va: u32) -> Args {
        Args {
            addr: va,
            long_mode: ctx.cpu.long_mode(),
        }
    }

    fn step(&mut self, size: u32) -> u32 {
        let at = self.addr;
        self.addr += if self.long_mode { 8 } else { size };
        at
    }

    pub fn int(&mut self, ctx: &Context) -> i32 {
        let at = self.step(4);
        ctx.memory.read::<i32>(at)
    }

    pub fn ptr(&mut self, ctx: &Context) -> u32 {
        let at = self.step(4);
        ctx.memory.read::<u32>(at)
    }

    pub fn i64(&mut self, ctx: &Context) -> i64 {
        let at = self.step(8);
        ctx.memory.read::<i64>(at)
    }

    pub fn f64(&mut self, ctx: &Context) -> f64 {
        let at = self.step(8);
        f64::from_bits(ctx.memory.read::<u64>(at))
    }

    /// A signed pointer-sized integer (%Id, %zd, %td): sign-extended from 32 bits outside
    /// long mode.
    fn native_signed(&mut self, ctx: &Context) -> i64 {
        if self.long_mode {
            self.i64(ctx)
        } else {
            self.int(ctx) as i64
        }
    }

    /// A size_t argument, as `#[size_t]` gives one: u32::MAX for a 64-bit caller's value past
    /// 4 GB, which no buffer holds.
    fn size(&mut self, ctx: &Context) -> u32 {
        u32::try_from(self.native(ctx)).unwrap_or(u32::MAX)
    }

    /// A pointer-sized integer (size_t, ptrdiff_t, %p).
    fn native(&mut self, ctx: &Context) -> u64 {
        if self.long_mode {
            self.i64(ctx) as u64
        } else {
            self.ptr(ctx) as u64
        }
    }
}

/// Formatting failed: a wide character with no narrow equivalent (the C locale has bytes
/// only) went to narrow output. The functions then return -1.
pub struct Unrepresentable;

/// A conversion's flags (vfprintf.c's `flags`, with msvcrt's size prefixes).
#[derive(Default)]
struct Flags {
    ladjust: bool,
    alt: bool,
    zeropad: bool,
    /// h (and hh)
    short: bool,
    /// l
    long: bool,
    /// ll, I64, j
    llong: bool,
    /// I, z, t before an integer conversion: pointer-sized
    native: bool,
    /// w
    wide: bool,
}

impl Flags {
    /// Whether a %s/%S/%c/%C argument is wide: by size prefix, else uppercase means the
    /// other width than the API's.
    fn wide_arg(&self, upper: bool, wide_api: bool) -> bool {
        if self.wide || self.long || self.llong {
            true
        } else if self.short {
            false
        } else {
            upper != wide_api
        }
    }
}

const C: fn(u8) -> u16 = |c| c as u16;

// provenance: other-BSD-3-Clause lib/libc/stdio/printfcommon.h [__ujtoa] (BSD-3-Clause)
/// The digits of `v` in `base` (vfprintf.c's __ujtoa); `octzero`: a leading 0 for # octal.
fn ujtoa(mut v: u64, base: u64, octzero: bool, upper: bool) -> Vec<u16> {
    let xdigs: &[u8] = if upper {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let mut cp = Vec::new();
    loop {
        cp.push(C(xdigs[(v % base) as usize]));
        v /= base;
        if v == 0 {
            break;
        }
    }
    if octzero && cp.last() != Some(&C(b'0')) {
        cp.push(C(b'0'));
    }
    cp.reverse();
    cp
}

// provenance: other-BSD-3-Clause lib/libc/stdio/vfprintf.c [__vfprintf] (BSD-3-Clause)
/// Format `fmt` (code units: bytes for the narrow API, UTF-16 for the wide one) into code
/// units of the same width.
pub fn format(
    ctx: &mut Context,
    fmt: &[u16],
    args: &mut Args,
    wide_api: bool,
) -> Result<Vec<u16>, Unrepresentable> {
    let at = |i: usize| fmt.get(i).copied().unwrap_or(0);
    // ASCII format characters; anything else is never a flag or conversion.
    let ch_at = |i: usize| if at(i) < 0x80 { at(i) as u8 } else { 0xff };
    let digit_at = |i: usize| ch_at(i).is_ascii_digit();
    let mut out: Vec<u16> = Vec::new();
    let mut i = 0;
    loop {
        let start = i;
        while at(i) != 0 && at(i) != C(b'%') {
            i += 1;
        }
        out.extend_from_slice(&fmt[start..i]);
        if at(i) == 0 {
            break;
        }
        i += 1; // skip over '%'
        if at(i) == C(b'%') {
            out.push(C(b'%'));
            i += 1;
            continue;
        }

        let mut f = Flags::default();
        let mut width: i32 = 0;
        let mut prec: i32 = -1;
        let mut sign: u16 = 0;
        // Flags. ``If the space and + flags both appear, the space flag will be ignored.''
        loop {
            match ch_at(i) {
                b' ' if sign == 0 => sign = C(b' '),
                b' ' => {}
                b'+' => sign = C(b'+'),
                b'-' => f.ladjust = true,
                b'#' => f.alt = true,
                b'0' => f.zeropad = true,
                _ => break,
            }
            i += 1;
        }
        // ``A negative field width argument is taken as a - flag followed by a positive
        // field width.''
        if ch_at(i) == b'*' {
            i += 1;
            width = args.int(ctx);
            if width < 0 {
                f.ladjust = true;
                width = width.wrapping_neg();
            }
        }
        while digit_at(i) {
            width = width
                .wrapping_mul(10)
                .wrapping_add((ch_at(i) - b'0') as i32);
            i += 1;
        }
        if ch_at(i) == b'.' {
            i += 1;
            if ch_at(i) == b'*' {
                i += 1;
                prec = args.int(ctx);
            } else {
                prec = 0;
                while digit_at(i) {
                    prec = prec.wrapping_mul(10).wrapping_add((ch_at(i) - b'0') as i32);
                    i += 1;
                }
            }
        }
        let int_next = |j: usize| matches!(ch_at(j), b'd' | b'i' | b'o' | b'u' | b'x' | b'X');
        loop {
            match ch_at(i) {
                b'h' => f.short = true,
                // Microsoft's runtimes before msvcr80 have no "ll": the second l is l again, and
                // one 32-bit argument is read (issue 0729's probe, msvcrt_ms: Wine reads 64 bits).
                // provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 printf (observed)
                // Those runtimes served no 64-bit program: there ll is always 64 bits.
                b'l' if f.long && (ctx.cpu.long_mode() || !super::ms::ms_crt()) => f.llong = true,
                b'l' => f.long = true,
                b'j' => f.llong = true,
                b'w' => f.wide = true,
                b'I' if ch_at(i + 1) == b'6' && ch_at(i + 2) == b'4' => {
                    f.llong = true;
                    i += 2;
                }
                b'I' if ch_at(i + 1) == b'3' && ch_at(i + 2) == b'2' => i += 2,
                b'I' | b'z' | b't' if int_next(i + 1) => f.native = true,
                b'L' | b'F' | b'N' => {}
                _ => break,
            }
            i += 1;
        }
        let conv_at = i;
        let ch = ch_at(i);
        i += 1;

        let mut ox: u16 = 0; // the x or X of a 0x prefix
        let mut dprec: i32 = 0; // minimum digits of an integer conversion
        let cp: Vec<u16>;
        match ch {
            0 => break,
            b'c' | b'C' => {
                let c = args.int(ctx) as u32;
                let unit = if f.wide_arg(ch == b'C', wide_api) {
                    c as u16
                } else {
                    c as u8 as u16
                };
                // A wide character the narrow output can't hold prints nothing.
                if !wide_api && unit > 0xff {
                    continue;
                }
                cp = vec![unit];
                sign = 0;
            }
            b'd' | b'i' => {
                let v: i64 = if f.llong {
                    args.i64(ctx)
                } else if f.native {
                    args.native_signed(ctx)
                } else if f.short {
                    args.int(ctx) as i16 as i64
                } else {
                    args.int(ctx) as i64
                };
                if v < 0 {
                    sign = C(b'-');
                }
                cp = number(v.unsigned_abs(), 10, prec, &mut f, &mut dprec, false);
            }
            b'o' | b'u' | b'x' | b'X' => {
                let v: u64 = if f.llong {
                    args.i64(ctx) as u64
                } else if f.native {
                    args.native(ctx)
                } else if f.short {
                    args.int(ctx) as u16 as u64
                } else {
                    args.int(ctx) as u32 as u64
                };
                let base = match ch {
                    b'o' => 8,
                    b'u' => 10,
                    _ => 16,
                };
                // leading 0x/X only if non-zero
                if base == 16 && f.alt && v != 0 {
                    ox = C(ch);
                }
                sign = 0;
                cp = number(v, base, prec, &mut f, &mut dprec, ch == b'X');
            }
            b'p' => {
                // msvcrt: as %X with every digit of a pointer.
                let v = args.native(ctx);
                let digits = if ctx.cpu.long_mode() { 16 } else { 8 };
                if f.alt && v != 0 {
                    ox = C(b'X');
                }
                sign = 0;
                cp = number(v, 16, digits, &mut f, &mut dprec, true);
            }
            b'n' => {
                let count = out.len();
                let dst = args.ptr(ctx);
                if f.llong {
                    ctx.memory.write::<i64>(dst, count as i64);
                } else if f.short {
                    ctx.memory.write::<i16>(dst, count as i16);
                } else {
                    ctx.memory.write::<i32>(dst, count as i32);
                }
                continue; // no output
            }
            b's' | b'S' => {
                let addr = args.ptr(ctx);
                let wide_arg = f.wide_arg(ch == b'S', wide_api);
                cp = string(ctx, addr, wide_arg, prec);
                if wide_arg && !wide_api && cp.iter().any(|&u| u > 0xff) {
                    return Err(Unrepresentable);
                }
                sign = 0;
            }
            b'Z' => {
                // MSVC extension: ANSI_STRING (%Z, %hZ) or UNICODE_STRING (%wZ, %lZ).
                // 32-bit layout: { Length: u16, MaximumLength: u16, Buffer: u32 };
                // 64-bit layout: { Length: u16, MaximumLength: u16, pad: u32, Buffer: u64 }.
                let addr = args.ptr(ctx);
                let wide_str = f.wide || f.long;
                let buf_off = if ctx.cpu.long_mode() { 8u32 } else { 4u32 };
                let (byte_len, buf_ptr) = if addr == 0 {
                    (0usize, 0u32)
                } else {
                    let len = ctx.memory.read::<u16>(addr) as usize;
                    let bp = super::read_ptr(ctx, addr.wrapping_add(buf_off));
                    (len, bp)
                };
                if addr == 0 || buf_ptr == 0 {
                    cp = b"(null)".iter().map(|&b| C(b)).collect();
                } else if wide_str {
                    let count = byte_len >> 1;
                    let take = if prec >= 0 {
                        count.min(prec as usize)
                    } else {
                        count
                    };
                    let mut v = Vec::with_capacity(take);
                    if let Some(raw) =
                        crate::guest::bytes(&ctx.memory, buf_ptr, take.saturating_mul(2))
                    {
                        for chunk in raw.chunks_exact(2) {
                            if let Ok(arr) = <[u8; 2]>::try_from(chunk) {
                                v.push(u16::from_le_bytes(arr));
                            }
                        }
                    }
                    if !wide_api && v.iter().any(|&u| u > 0xff) {
                        return Err(Unrepresentable);
                    }
                    cp = v;
                } else {
                    let take = if prec >= 0 {
                        byte_len.min(prec as usize)
                    } else {
                        byte_len
                    };
                    cp = crate::guest::bytes(&ctx.memory, buf_ptr, take)
                        .unwrap_or(&[])
                        .iter()
                        .map(|&b| C(b))
                        .collect();
                }
                sign = 0;
            }
            b'a' | b'A' | b'e' | b'E' | b'f' | b'F' | b'g' | b'G' => {
                let v = args.f64(ctx);
                if v.is_sign_negative() {
                    sign = C(b'-');
                }
                if ch == b'a' || ch == b'A' {
                    ox = C(if ch == b'a' { b'x' } else { b'X' });
                }
                cp = float(v, ch, prec, f.alt);
            }
            // msvcrt: not a conversion; its character is text (or starts the next one).
            _ => {
                i = conv_at;
                continue;
            }
        }

        // All reasonable formats wind up here. `cp` is padded to `width` (unless left-
        // adjusted): with zeros after any sign and prefix, else with blanks before them. Then
        // come the zeros an integer precision asks for, the text, and left-adjust blanks.
        let size = cp.len() as i32;
        let mut realsz = dprec.max(size);
        if sign != 0 {
            realsz += 1;
        }
        if ox != 0 {
            realsz += 2;
        }
        let pad = |out: &mut Vec<u16>, n: i32, with: u8| {
            out.extend(std::iter::repeat_n(C(with), n.max(0) as usize));
        };
        if !f.ladjust && !f.zeropad {
            pad(&mut out, width - realsz, b' ');
        }
        if sign != 0 {
            out.push(sign);
        }
        if ox != 0 {
            out.push(C(b'0'));
            out.push(ox);
        }
        if !f.ladjust && f.zeropad {
            pad(&mut out, width - realsz, b'0');
        }
        pad(&mut out, dprec - size, b'0');
        out.extend_from_slice(&cp);
        if f.ladjust {
            pad(&mut out, width - realsz, b' ');
        }
    }
    Ok(out)
}

// provenance: other-BSD-3-Clause FreeBSD libc (freebsd-ltp/fbsd-src/lib/libc) stdio/vfprintf.c __vfprintf, the 'number:' label (within lines 302-1088) (BSD-3-Clause)
/// An integer conversion's digits. ``... diouXx conversions ... if a precision is specified,
/// the 0 flag will be ignored.'' ``The result of converting a zero value with an explicit
/// precision of zero is no characters.'' Defect Report #151: "%#.0o" prints 0.
fn number(v: u64, base: u64, prec: i32, f: &mut Flags, dprec: &mut i32, upper: bool) -> Vec<u16> {
    *dprec = prec;
    if prec >= 0 {
        f.zeropad = false;
    }
    if v != 0 || prec != 0 || (f.alt && base == 8) {
        ujtoa(v, base, f.alt && base == 8, upper)
    } else {
        Vec::new()
    }
}

/// A %s argument as code units, no further than the precision (strnlen); NULL is "(null)".
fn string(ctx: &Context, addr: u32, wide: bool, prec: i32) -> Vec<u16> {
    let limit = if prec >= 0 { prec as usize } else { usize::MAX };
    if addr == 0 {
        return "(null)".encode_utf16().take(limit).collect();
    }
    let mut units = Vec::new();
    let mut a = addr;
    while units.len() < limit {
        let c = if wide {
            ctx.memory.read::<u16>(a)
        } else {
            ctx.memory.read::<u8>(a) as u16
        };
        if c == 0 {
            break;
        }
        units.push(c);
        a += if wide { 2 } else { 1 };
    }
    units
}

/// The exact decimal digits of finite v >= 0 without trailing zeros, and the decimal point's
/// position (dtoa's decpt): v = 0.d1d2d3... * 10^expt. Zero is "0" with expt 1.
fn exact_digits(v: f64) -> (Vec<u8>, i32) {
    if v == 0.0 {
        return (vec![b'0'], 1);
    }
    // Rust formats exactly; 800 significant digits cover every double's whole expansion.
    let s = format!("{v:.800e}");
    let (mant, exp) = s.split_once('e').unwrap();
    let mut digits: Vec<u8> = mant.bytes().filter(|c| c.is_ascii_digit()).collect();
    while digits.len() > 1 && digits.last() == Some(&b'0') {
        digits.pop();
    }
    (digits, exp.parse::<i32>().unwrap() + 1)
}

/// Keep the first `keep` digits, rounding half away from zero on the exact value (msvcrt):
/// up when the first dropped one is '5' or more. Characters are rounded the same way, which
/// is what turns "1#INF" into "1#J". A carry out of the first digit moves the decimal point.
/// Trailing zeros go, as dtoa leaves them out; a result of zero is "0" with expt 1.
fn round_digits(mut digits: Vec<u8>, mut expt: i32, keep: i32) -> (Vec<u8>, i32) {
    if keep < 0 {
        return (vec![b'0'], 1);
    }
    let keep = keep as usize;
    if keep < digits.len() {
        let up = digits[keep] >= b'5';
        digits.truncate(keep);
        if up {
            let mut carry = true;
            for d in digits.iter_mut().rev() {
                if *d == b'9' {
                    *d = b'0';
                } else {
                    *d += 1;
                    carry = false;
                    break;
                }
            }
            if carry {
                digits.insert(0, b'1');
                expt += 1;
            }
        }
    }
    while digits.len() > 1 && digits.last() == Some(&b'0') {
        digits.pop();
    }
    if digits.is_empty() || digits == b"0" {
        return (vec![b'0'], 1);
    }
    (digits, expt)
}

// provenance: other-BSD-3-Clause FreeBSD libc (freebsd-ltp/fbsd-src/lib/libc) stdio/vfprintf.c __vfprintf fp_begin/fp_common and the float output (e.g. 'Make %[gG] smell like %[fF]' at line 784) (BSD-3-Clause)
/// %e %f %g %a of v (its sign is the caller's): vfprintf.c's "fp_begin"/"fp_common" and its
/// digit layout, on msvcrt's digits.
fn float(v: f64, ch: u8, prec: i32, alt: bool) -> Vec<u16> {
    let upper = ch.is_ascii_uppercase();
    // msvcrt's spelling of the non-numbers, laid out as digits after a leading 1. The x86
    // default NaN (negative, no payload) is "indefinite".
    let special: Option<&[u8]> = if v.is_infinite() {
        Some(b"1#INF")
    } else if v.is_nan() {
        let bits = v.to_bits();
        Some(if bits & (1 << 51) == 0 {
            b"1#SNAN"
        } else if bits == 0xfff8_0000_0000_0000 {
            b"1#IND"
        } else {
            b"1#QNAN"
        })
    } else {
        None
    };
    let hex = ch == b'a' || ch == b'A';
    if hex && special.is_none() {
        return hex_float(v.abs(), prec, alt, upper);
    }
    let (digits, expt) = match special {
        Some(s) => (s.to_vec(), 1),
        None => exact_digits(v.abs()),
    };
    let mut prec = prec;
    let mut expchar = Some(match ch {
        b'g' | b'G' => ch - (b'g' - b'e'),
        b'a' | b'A' => ch + (b'p' - b'a'),
        _ => ch,
    });
    let (digits, expt) = match ch {
        b'f' | b'F' => {
            expchar = None;
            if prec < 0 {
                prec = 6;
            }
            round_digits(digits, expt, expt.saturating_add(prec))
        }
        b'e' | b'E' => {
            // account for the digit before the decimal point
            prec = if prec < 0 { 7 } else { prec.saturating_add(1) };
            round_digits(digits, expt, prec)
        }
        b'g' | b'G' => {
            if prec == 0 {
                prec = 1;
            } else if prec < 0 {
                prec = 6;
            }
            round_digits(digits, expt, prec)
        }
        _ => {
            prec = if prec < 0 { 14 } else { prec.saturating_add(1) };
            round_digits(digits, expt, prec)
        }
    };
    let ndig = digits.len() as i32;
    if ch == b'g' || ch == b'G' {
        if expt > -4 && expt <= prec {
            // Make %[gG] smell like %[fF]
            expchar = None;
            prec = if alt { prec - expt } else { ndig - expt }.max(0);
        } else if !alt {
            // Make %[gG] smell like %[eE], but trim trailing zeroes if no # flag.
            prec = ndig;
        }
    }
    let mut out: Vec<u16> = Vec::new();
    // Digits from `from` on, `count` of them, padded with zeros (PRINTANDPAD).
    let print_and_pad = |out: &mut Vec<u16>, from: i32, count: i32| {
        for k in 0..count.max(0) {
            let d = digits.get((from + k) as usize).copied().unwrap_or(b'0');
            out.push(C(d));
        }
    };
    match expchar {
        None => {
            // %[fF] or sufficiently short %[gG]
            let mut cp = 0;
            if expt <= 0 {
                out.push(C(b'0'));
                if prec > 0 || alt {
                    out.push(C(super::locale::decimal_point()));
                }
                out.extend(std::iter::repeat_n(C(b'0'), (-expt) as usize));
                // already handled initial 0's
                prec += expt;
            } else {
                print_and_pad(&mut out, 0, expt);
                cp = expt;
                if prec > 0 || alt {
                    out.push(C(super::locale::decimal_point()));
                }
            }
            print_and_pad(&mut out, cp, prec);
        }
        Some(e) => {
            // %[eE] or sufficiently long %[gG]
            out.push(C(digits[0]));
            if prec > 1 || alt {
                out.push(C(super::locale::decimal_point()));
                print_and_pad(&mut out, 1, prec - 1);
            }
            exponent(&mut out, e, expt - 1);
        }
    }
    out
}

/// The exponent: e+ZZZ (msvcrt: at least three digits), or p+Z for %a.
fn exponent(out: &mut Vec<u16>, expchar: u8, x: i32) {
    out.push(C(expchar));
    out.push(C(if x < 0 { b'-' } else { b'+' }));
    let digits = x.unsigned_abs().to_string();
    let min: usize = if expchar == b'p' || expchar == b'P' {
        1
    } else {
        3
    };
    out.extend(std::iter::repeat_n(
        C(b'0'),
        min.saturating_sub(digits.len()),
    ));
    out.extend(digits.bytes().map(C));
}

/// %a of finite v >= 0, as msvcrt has it: a 1 (0 for zero and subnormals, whose exponent
/// stays -1022), all 13 hex digits of the fraction unless a precision rounds them (at 8, up,
/// a carry reaching the leading digit makes it 2), and the binary exponent.
fn hex_float(v: f64, prec: i32, alt: bool, upper: bool) -> Vec<u16> {
    let bits = v.to_bits();
    let biased = (bits >> 52) as i32;
    let mant = bits & ((1 << 52) - 1);
    let (mut lead, exp) = if biased == 0 {
        (0, if mant == 0 { 0 } else { -1022 })
    } else {
        (1, biased - 1023)
    };
    let mut nibbles: Vec<u8> = (0..13)
        .map(|k| ((mant >> (48 - 4 * k)) & 15) as u8)
        .collect();
    if (0..13).contains(&prec) {
        let p = prec as usize;
        let up = nibbles[p] >= 8;
        nibbles.truncate(p);
        if up {
            let mut carry = true;
            for n in nibbles.iter_mut().rev() {
                if *n == 15 {
                    *n = 0;
                } else {
                    *n += 1;
                    carry = false;
                    break;
                }
            }
            if carry {
                lead += 1;
            }
        }
    }
    let xdigs: &[u8] = if upper {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let total = if prec < 0 { 14 } else { prec.saturating_add(1) };
    let mut out = vec![C(xdigs[lead])];
    if total > 1 || alt {
        out.push(C(super::locale::decimal_point()));
        out.extend(nibbles.iter().map(|&n| C(xdigs[n as usize])));
        out.extend(std::iter::repeat_n(
            C(b'0'),
            (total - 1 - nibbles.len() as i32).max(0) as usize,
        ));
    }
    exponent(&mut out, if upper { b'P' } else { b'p' }, exp);
    out
}

fn narrow_units(bytes: &[u8]) -> Vec<u16> {
    bytes.iter().map(|&b| b as u16).collect()
}

fn read_fmt(ctx: &Context, addr: u32, wide: bool) -> Vec<u16> {
    if wide {
        ctx.memory.read_wstr(addr).into_vec()
    } else {
        narrow_units(ctx.memory.read_cstr(addr))
    }
}

/// Narrow output: each code unit is a byte.
fn to_bytes(units: &[u16]) -> Vec<u8> {
    units.iter().map(|&u| u as u8).collect()
}

/// Write `units` to a narrow (`wide` false) or wide buffer of `count` units, as _vsnprintf
/// and _vsnwprintf do: the terminator only if it fits, -1 if the text doesn't.
fn to_buffer(ctx: &mut Context, buf: u32, count: Option<u32>, units: &[u16], wide: bool) -> i32 {
    let n = units.len() as u32;
    let room = count.unwrap_or(u32::MAX);
    let write = n.min(room);
    for (i, &u) in units[..write as usize].iter().enumerate() {
        if wide {
            ctx.memory.write::<u16>(buf + 2 * i as u32, u);
        } else {
            ctx.memory.write::<u8>(buf + i as u32, u as u8);
        }
    }
    if n < room {
        if wide {
            ctx.memory.write::<u16>(buf + 2 * n, 0);
        } else {
            ctx.memory.write::<u8>(buf + n, 0);
        }
    }
    if n <= room { n as i32 } else { -1 }
}

/// Format into a guest buffer: the body of sprintf and _vsnprintf and their wide forms.
fn print_buffer(
    ctx: &mut Context,
    buf: u32,
    count: Option<u32>,
    fmt: u32,
    mut args: Args,
    wide: bool,
) -> i32 {
    let fmt = read_fmt(ctx, fmt, wide);
    match format(ctx, &fmt, &mut args, wide) {
        Ok(units) => to_buffer(ctx, buf, count, &units, wide),
        Err(Unrepresentable) => -1,
    }
}

/// Format to a stream: printf, fprintf and the wide forms. On a binary-mode stream
/// (`_O_BINARY`), wide functions write UTF-16LE code units directly; on a text stream they
/// narrow to bytes. Returns the count of characters.
fn print_file(ctx: &mut Context, file: FileOut, fmt: u32, mut args: Args, wide: bool) -> i32 {
    let fmt = read_fmt(ctx, fmt, wide);
    let units = match format(ctx, &fmt, &mut args, wide) {
        Ok(units) => units,
        Err(Unrepresentable) => return -1,
    };
    if wide && !stdio::is_text_out(ctx, &file) {
        let mut raw = Vec::with_capacity(units.len().saturating_mul(2));
        for &u in &units {
            raw.extend_from_slice(&u.to_le_bytes());
        }
        return match stdio::write_out(ctx, file, &raw) {
            Ok(()) => units.len() as i32,
            Err(()) => -1,
        };
    }
    if wide && units.iter().any(|&u| u > 0xff) {
        return -1;
    }
    match stdio::write_out(ctx, file, &to_bytes(&units)) {
        Ok(()) => units.len() as i32,
        Err(()) => -1,
    }
}

// Varargs builtins are declared without parameters: the wrapper leaves the caller's stack
// alone, and Args reads the arguments from their slots.

#[win32_derive::dllexport(cdecl)]
pub fn printf(ctx: &mut Context) -> i32 {
    let fmt = Args::stack(ctx, 0).ptr(ctx);
    print_file(ctx, FileOut::Stdout, fmt, Args::stack(ctx, 1), false)
}

#[win32_derive::dllexport(cdecl)]
pub fn vprintf(ctx: &mut Context, fmt: u32, va: u32) -> i32 {
    print_file(ctx, FileOut::Stdout, fmt, Args::va_list(ctx, va), false)
}

#[win32_derive::dllexport(cdecl)]
pub fn fprintf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (file, fmt) = (a.ptr(ctx), a.ptr(ctx));
    print_file(ctx, FileOut::File(file), fmt, a, false)
}

#[win32_derive::dllexport(cdecl)]
pub fn vfprintf(ctx: &mut Context, file: u32, fmt: u32, va: u32) -> i32 {
    print_file(ctx, FileOut::File(file), fmt, Args::va_list(ctx, va), false)
}

#[win32_derive::dllexport(cdecl)]
pub fn fwprintf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (file, fmt) = (a.ptr(ctx), a.ptr(ctx));
    print_file(ctx, FileOut::File(file), fmt, a, true)
}

#[win32_derive::dllexport(cdecl)]
pub fn vfwprintf(ctx: &mut Context, file: u32, fmt: u32, va: u32) -> i32 {
    print_file(ctx, FileOut::File(file), fmt, Args::va_list(ctx, va), true)
}

#[win32_derive::dllexport(cdecl)]
pub fn wprintf(ctx: &mut Context) -> i32 {
    let fmt = Args::stack(ctx, 0).ptr(ctx);
    print_file(ctx, FileOut::Stdout, fmt, Args::stack(ctx, 1), true)
}

#[win32_derive::dllexport(cdecl)]
pub fn sprintf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (buf, fmt) = (a.ptr(ctx), a.ptr(ctx));
    print_buffer(ctx, buf, None, fmt, a, false)
}

#[win32_derive::dllexport(cdecl)]
pub fn vsprintf(ctx: &mut Context, buf: u32, fmt: u32, va: u32) -> i32 {
    print_buffer(ctx, buf, None, fmt, Args::va_list(ctx, va), false)
}

// Wine: include/msvcrt/stdio.h declares the lengths size_t, of the caller's width.
#[win32_derive::dllexport(cdecl)]
pub fn _snprintf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (buf, count, fmt) = (a.ptr(ctx), a.size(ctx), a.ptr(ctx));
    print_buffer(ctx, buf, Some(count), fmt, a, false)
}

// Wine: include/msvcrt/stdio.h declares the lengths size_t, of the caller's width.
#[win32_derive::dllexport(cdecl)]
pub fn _vsnprintf(ctx: &mut Context, buf: u32, #[size_t] count: u32, fmt: u32, va: u32) -> i32 {
    print_buffer(ctx, buf, Some(count), fmt, Args::va_list(ctx, va), false)
}

#[win32_derive::dllexport(cdecl)]
pub fn _vscprintf(ctx: &mut Context, fmt: u32, va: u32) -> i32 {
    let fmt = read_fmt(ctx, fmt, false);
    match format(ctx, &fmt, &mut Args::va_list(ctx, va), false) {
        Ok(units) => units.len() as i32,
        Err(Unrepresentable) => -1,
    }
}

/// _scprintf: the length printf would give, without writing it (-1 if a wide argument has no
/// ANSI form).
// Wine: dlls/msvcrt/wcs.c _scprintf (_vscprintf over its arguments)
// (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn _scprintf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let fmt = a.ptr(ctx);
    let fmt = read_fmt(ctx, fmt, false);
    match format(ctx, &fmt, &mut a, false) {
        Ok(units) => units.len() as i32,
        Err(Unrepresentable) => -1,
    }
}

/// vswprintf (msvcrt's, without a count): _vswprintf, as swprintf with a va_list.
// Wine: dlls/msvcrt/wcs.c _vswprintf (msvcrt.spec: vswprintf is _vswprintf)
// (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn vswprintf(ctx: &mut Context, buf: u32, fmt: u32, va: u32) -> i32 {
    print_buffer(ctx, buf, None, fmt, Args::va_list(ctx, va), true)
}

// Wine: dlls/msvcrt/wcs.c _vswprintf (_vsnwprintf with no limit).
#[win32_derive::dllexport(cdecl)]
pub fn _vswprintf(ctx: &mut Context, buf: u32, fmt: u32, va: u32) -> i32 {
    vswprintf(ctx, buf, fmt, va)
}

#[win32_derive::dllexport(cdecl)]
pub fn swprintf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (buf, fmt) = (a.ptr(ctx), a.ptr(ctx));
    print_buffer(ctx, buf, None, fmt, a, true)
}

// Wine: include/msvcrt/corecrt_wstdio.h declares the lengths size_t, of the caller's width.
#[win32_derive::dllexport(cdecl)]
pub fn _snwprintf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (buf, count, fmt) = (a.ptr(ctx), a.size(ctx), a.ptr(ctx));
    print_buffer(ctx, buf, Some(count), fmt, a, true)
}

// Wine: include/msvcrt/corecrt_wstdio.h declares the lengths size_t, of the caller's width.
#[win32_derive::dllexport(cdecl)]
pub fn _vsnwprintf(ctx: &mut Context, buf: u32, #[size_t] count: u32, fmt: u32, va: u32) -> i32 {
    print_buffer(ctx, buf, Some(count), fmt, Args::va_list(ctx, va), true)
}

#[cfg(test)]
mod tests {
    use super::{Args, format};
    use crate::test_util::context;

    fn sprintf32(fmt: &str, args: &[u32]) -> String {
        let mut ctx = context();
        let va = 0x4000;
        for (i, &a) in args.iter().enumerate() {
            ctx.memory.write::<u32>(va + 4 * i as u32, a);
        }
        let fmt: Vec<u16> = fmt.bytes().map(|b| b as u16).collect();
        let mut args = Args::va_list(&ctx, va);
        let out = format(&mut ctx, &fmt, &mut args, false).ok().unwrap();
        String::from_utf8(out.iter().map(|&u| u as u8).collect()).unwrap()
    }

    /// In 32-bit code the size prefixes I, z and t make %d/%i pointer-sized and signed; %u/%x
    /// stay unsigned.
    #[test]
    fn native_size_signed_32() {
        let m1 = -1i32 as u32;
        assert_eq!(
            sprintf32("%Id %zd %ti", &[m1, m1, -5i32 as u32]),
            "-1 -1 -5"
        );
        assert_eq!(sprintf32("%Iu %zx", &[m1, m1]), "4294967295 ffffffff");
        assert_eq!(sprintf32("%Id|%d", &[7, m1]), "7|-1");
    }
}
