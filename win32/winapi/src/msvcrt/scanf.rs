// SPDX-License-Identifier: Apache-2.0 AND BSD-3-Clause
// The scanner is a port of FreeBSD libc (the notice below); the rest is Apache-2.0.
// See NOTICE and doc/LICENSING.md.

//! sscanf over a string.
//!
//! Provenance: a Rust port of FreeBSD libc's lib/libc/stdio/vfscanf.c (`__svfscanf`, its
//! integer recognizer `parseint_fsm`/`parseint` and the scanset parser `__sccl`),
//! BSD-3-Clause (notice below). Added for msvcrt.dll, following Microsoft's documentation and
//! what Windows does in Wine's msvcrt conformance tests:
//! - size prefixes: h once is short, twice no size (an int); l is 32-bit; L is double; I64,
//!   I32, I (pointer-sized); w and l make %s/%c/%[ wide, h narrow, %S/%C are wide by default;
//! - %p reads hexadecimal without a 0x prefix (which stops it after the 0); no binary
//!   (0b) prefixes, %a or %b;
//! - floats are decimal only: no inf, nan or hexadecimal (see string::parse_float), with d/D
//!   exponents as msvcrt's strtod has them;
//! - in scansets a range may be given in either order ("g-e" is e..g), and a '-' after a
//!   range is a plain character;
//! - an unknown conversion character matches itself, as %% does.
//!
//! FreeBSD's notice for vfscanf.c:
//!
//! Copyright (c) 1990, 1993 The Regents of the University of California. All rights
//! reserved. Copyright (c) 2011 The FreeBSD Foundation. Copyright (c) 2023 Dag-Erling
//! Smørgrav. Portions of this software were developed by David Chisnall under sponsorship
//! from the FreeBSD Foundation. This code is derived from software contributed to Berkeley
//! by Chris Torek.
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

use super::printf::Args;
use super::string::{is_space, parse_float};

/// The input string, up to its terminator.
struct Input<'a> {
    s: &'a [u8],
    pos: usize,
}

impl Input<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied().filter(|&c| c != 0)
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(is_space) {
            self.pos += 1;
        }
    }
}

/// A conversion's flags (vfscanf.c's `flags`, with msvcrt's size prefixes).
#[derive(Default)]
struct Flags {
    suppress: bool,
    /// h count
    h: u32,
    long: bool,
    /// ll, I64, j
    llong: bool,
    /// I, z, t: pointer-sized
    native: bool,
    /// L
    ldouble: bool,
    /// w
    wide: bool,
}

// provenance-begin: other-BSD-3-Clause FreeBSD libc (freebsd-ltp/fbsd-src/lib/libc) stdio/vfscanf.c parseint_fsm (lines 304-412) and parseint (lines 421-451) (BSD-3-Clause)
#[derive(PartialEq, Clone, Copy)]
enum IntState {
    Begin,
    HaveSign,
    HaveZero,
    HavePrefix,
    Any,
}

/// Whether `c` continues an integer (vfscanf.c's parseint_fsm, without the 0b prefix).
/// `prefix`: whether 0x may introduce a hexadecimal number.
fn parseint_fsm(c: u8, state: &mut IntState, base: &mut u32, prefix: bool) -> bool {
    use IntState::*;
    match c {
        b'+' | b'-' => {
            if *state == Begin {
                *state = HaveSign;
                return true;
            }
        }
        b'0'..=b'9' => {
            if c == b'0' && matches!(*state, Begin | HaveSign) {
                *state = HaveZero;
                return true;
            }
            if c <= b'7' && *state == HaveZero && *base == 0 {
                *base = 8;
            }
            if matches!(*state, Begin | HaveSign) && *base == 0 {
                *base = 10;
            }
            if *base > (c - b'0') as u32 {
                *state = Any;
                return true;
            }
        }
        b'a'..=b'f' | b'A'..=b'F' => {
            if *base > (c.to_ascii_lowercase() - b'a' + 10) as u32 {
                *state = Any;
                return true;
            }
        }
        b'x' | b'X' => {
            if prefix && *state == HaveZero && (*base == 0 || *base == 16) {
                *state = HavePrefix;
                *base = 16;
                return true;
            }
        }
        _ => {}
    }
    false
}

/// Read an integer of at most `width` characters (vfscanf.c's parseint): returns its text
/// and the base it turned out to be in. A lone sign is given back, and so is the x of a lone
/// "0x" prefix (it reads as 0).
fn parseint<'a>(inp: &mut Input<'a>, width: usize, mut base: u32, prefix: bool) -> (&'a [u8], u32) {
    let start = inp.pos;
    let mut state = IntState::Begin;
    let mut n = 0;
    while n < width {
        let Some(c) = inp.peek() else { break };
        if !parseint_fsm(c, &mut state, &mut base, prefix) {
            break;
        }
        inp.pos += 1;
        n += 1;
    }
    if state == IntState::HaveSign || state == IntState::HavePrefix {
        inp.pos -= 1;
    }
    (&inp.s[start..inp.pos], base.max(2))
}
// provenance-end

/// The value of parseint's text, as strtoimax (`signed`) or strtoumax would give it:
/// saturated on overflow, and for strtoumax a negative number is negated in u64.
fn int_value(text: &[u8], base: u32, signed: bool) -> u64 {
    let mut s = text;
    let negative = s.first() == Some(&b'-');
    if matches!(s.first(), Some(b'-' | b'+')) {
        s = &s[1..];
    }
    if base == 16 && s.len() >= 2 && s[0] == b'0' && (s[1] | 0x20) == b'x' {
        s = &s[2..];
    }
    let mut mag: u64 = 0;
    let mut overflow = false;
    for &c in s {
        let d = (c as char).to_digit(16).unwrap_or(0) as u64;
        match mag.checked_mul(base as u64).and_then(|m| m.checked_add(d)) {
            Some(m) => mag = m,
            None => overflow = true,
        }
    }
    if signed {
        let limit = if negative {
            1u64 << 63
        } else {
            i64::MAX as u64
        };
        let mag = if overflow { limit } else { mag.min(limit) };
        if negative { mag.wrapping_neg() } else { mag }
    } else if overflow {
        u64::MAX
    } else if negative {
        mag.wrapping_neg()
    } else {
        mag
    }
}

// provenance: other-BSD-3-Clause lib/libc/stdio/vfscanf.c [__sccl] (BSD-3-Clause)
/// The scanset after "%[" (vfscanf.c's __sccl): the table of accepted characters and where
/// the format continues. The first character may be ']' (or '-') without being special, the
/// last may be '-'.
fn scanset(fmt: &[u8], mut p: usize) -> ([bool; 256], usize) {
    let f = |i: usize| fmt.get(i).copied().unwrap_or(0);
    let mut c = f(p);
    p += 1;
    let negate = c == b'^';
    if negate {
        c = f(p);
        p += 1;
    }
    let mut tab = [negate; 256];
    if c == 0 {
        return (tab, p - 1); // format ended before closing ]
    }
    let v = !negate;
    loop {
        tab[c as usize] = v; // take character c
        let mut from = Some(c); // what a following '-' makes a range from
        loop {
            let n = f(p);
            p += 1;
            match n {
                0 => return (tab, p - 1), // format ended too soon
                b']' => return (tab, p),  // end of scanset
                b'-' => match from {
                    Some(lo) if f(p) != b']' && f(p) != 0 => {
                        let hi = f(p);
                        p += 1;
                        for x in lo.min(hi)..=lo.max(hi) {
                            tab[x as usize] = v;
                        }
                        from = None;
                    }
                    _ => {
                        c = b'-';
                        break;
                    }
                },
                _ => {
                    c = n;
                    break;
                }
            }
        }
    }
}

fn store_char(ctx: &mut Context, at: u32, c: u8, wide: bool) -> u32 {
    if wide {
        ctx.memory.write::<u16>(at, c as u16);
        at + 2
    } else {
        ctx.memory.write::<u8>(at, c);
        at + 1
    }
}

// provenance: other-BSD-3-Clause lib/libc/stdio/vfscanf.c [__svfscanf] (BSD-3-Clause)
/// Scan `input` by `fmt`, storing through the pointers in `args` (vfscanf.c's __svfscanf).
/// Returns the count of fields assigned, or EOF (-1) if the input ended before the first
/// conversion.
fn scan(ctx: &mut Context, input: &[u8], fmt: &[u8], args: &mut Args) -> i32 {
    let ptr64 = ctx.cpu.long_mode();
    let f = |i: usize| fmt.get(i).copied().unwrap_or(0);
    let mut inp = Input { s: input, pos: 0 };
    let (mut nassigned, mut nconversions) = (0, 0);
    let mut p = 0;
    // `Err(true)`: input failure; `Err(false)`: match failure.
    let result: Result<(), bool> = loop {
        let c = f(p);
        p += 1;
        if c == 0 {
            break Ok(());
        }
        if is_space(c) {
            inp.skip_space();
            continue;
        }
        let literal = |inp: &mut Input, c: u8| -> Result<(), bool> {
            match inp.peek() {
                None => Err(true),
                Some(x) if x != c => Err(false),
                Some(_) => {
                    inp.pos += 1;
                    Ok(())
                }
            }
        };
        if c != b'%' {
            if let Err(e) = literal(&mut inp, c) {
                break Err(e);
            }
            continue;
        }
        let mut fl = Flags::default();
        let mut width: usize = 0;
        let conv = loop {
            let c = f(p);
            p += 1;
            match c {
                b'*' => fl.suppress = true,
                b'h' => fl.h += 1,
                b'l' if fl.long => fl.llong = true,
                b'l' => fl.long = true,
                b'L' => fl.ldouble = true,
                b'j' => fl.llong = true,
                b'z' | b't' => fl.native = true,
                b'w' => fl.wide = true,
                b'I' if f(p) == b'6' && f(p + 1) == b'4' => {
                    fl.llong = true;
                    p += 2;
                }
                b'I' if f(p) == b'3' && f(p + 1) == b'2' => p += 2,
                b'I' => fl.native = true,
                b'0'..=b'9' => width = width.saturating_mul(10).saturating_add((c - b'0') as usize),
                _ => break c,
            }
        };
        let width_or = |default: usize| if width == 0 { default } else { width };
        match conv {
            // "Disgusting backwards compatibility hack."
            0 => return -1,
            b'n' => {
                if !fl.suppress {
                    let dst = args.ptr(ctx);
                    let n = inp.pos;
                    if fl.llong {
                        ctx.memory.write::<u64>(dst, n as u64);
                    } else if fl.h == 1 {
                        ctx.memory.write::<u16>(dst, n as u16);
                    } else {
                        ctx.memory.write::<u32>(dst, n as u32);
                    }
                }
                continue;
            }
            b'd' | b'i' | b'o' | b'u' | b'x' | b'X' | b'p' | b'P' | b'e' | b'E' | b'f' | b'g'
            | b'G' | b's' | b'S' | b'c' | b'C' | b'[' => {}
            // %% and (msvcrt) any other character: match it.
            c => {
                if let Err(e) = literal(&mut inp, c) {
                    break Err(e);
                }
                continue;
            }
        }
        // We have a conversion that requires input.
        if inp.peek().is_none() {
            break Err(true);
        }
        // Consume leading white space, except for formats that suppress this.
        if !matches!(conv, b'c' | b'C' | b'[') {
            inp.skip_space();
            if inp.peek().is_none() {
                break Err(true);
            }
        }
        match conv {
            b'c' | b'C' => {
                let wide = fl.wide || fl.long || (conv == b'C' && fl.h == 0);
                let mut dst = if fl.suppress { 0 } else { args.ptr(ctx) };
                let mut n = 0;
                while n < width_or(1) {
                    let Some(c) = inp.peek() else { break };
                    if !fl.suppress {
                        dst = store_char(ctx, dst, c, wide);
                    }
                    inp.pos += 1;
                    n += 1;
                }
            }
            b'[' => {
                let (tab, next) = scanset(fmt, p);
                p = next;
                let wide = fl.wide || fl.long;
                let mut dst = if fl.suppress { 0 } else { args.ptr(ctx) };
                let mut n = 0;
                while n < width_or(usize::MAX) {
                    let Some(c) = inp.peek().filter(|&c| tab[c as usize]) else {
                        break;
                    };
                    if !fl.suppress {
                        dst = store_char(ctx, dst, c, wide);
                    }
                    inp.pos += 1;
                    n += 1;
                }
                if n == 0 {
                    break Err(false);
                }
                if !fl.suppress {
                    store_char(ctx, dst, 0, wide);
                }
            }
            b's' | b'S' => {
                let wide = fl.wide || fl.long || (conv == b'S' && fl.h == 0);
                let mut dst = if fl.suppress { 0 } else { args.ptr(ctx) };
                let mut n = 0;
                while n < width_or(usize::MAX) {
                    let Some(c) = inp.peek().filter(|&c| !is_space(c)) else {
                        break;
                    };
                    if !fl.suppress {
                        dst = store_char(ctx, dst, c, wide);
                    }
                    inp.pos += 1;
                    n += 1;
                }
                if !fl.suppress {
                    store_char(ctx, dst, 0, wide);
                }
            }
            b'e' | b'E' | b'f' | b'g' | b'G' => {
                let end = inp
                    .s
                    .len()
                    .min(inp.pos.saturating_add(width_or(usize::MAX)));
                let (v, used, _) = parse_float(&inp.s[inp.pos..end]);
                if used == 0 {
                    break Err(false);
                }
                inp.pos += used;
                if !fl.suppress {
                    let dst = args.ptr(ctx);
                    if fl.long || fl.llong || fl.ldouble {
                        ctx.memory.write::<u64>(dst, v.to_bits());
                    } else {
                        ctx.memory.write::<u32>(dst, (v as f32).to_bits());
                    }
                }
            }
            _ => {
                let (base, signed, pointer) = match conv {
                    b'd' => (10, true, false),
                    b'i' => (0, true, false),
                    b'o' => (8, false, false),
                    b'u' => (10, false, false),
                    b'x' | b'X' => (16, false, false),
                    _ => (16, false, true), // p, P
                };
                let (text, base) = parseint(&mut inp, width_or(usize::MAX), base, !pointer);
                if text.is_empty() {
                    break Err(false);
                }
                if !fl.suppress {
                    let res = int_value(text, base, signed);
                    let dst = args.ptr(ctx);
                    if (pointer || fl.native) && ptr64 || fl.llong {
                        ctx.memory.write::<u64>(dst, res);
                    } else if fl.h == 1 {
                        ctx.memory.write::<u16>(dst, res as u16);
                    } else {
                        ctx.memory.write::<u32>(dst, res as u32);
                    }
                }
            }
        }
        if !fl.suppress {
            nassigned += 1;
        }
        nconversions += 1;
    };
    match result {
        Err(true) if nconversions == 0 => -1, // input failure
        _ => nassigned,
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn sscanf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (input, fmt) = (a.ptr(ctx), a.ptr(ctx));
    let input = ctx.memory.read_cstr(input).to_vec();
    let fmt = ctx.memory.read_cstr(fmt).to_vec();
    scan(ctx, &input, &fmt, &mut a)
}
