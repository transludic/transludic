// SPDX-License-Identifier: Apache-2.0 AND BSD-3-Clause
// The scanner is a port of FreeBSD libc (the notice below); the rest is Apache-2.0.
// See NOTICE and doc/LICENSING.md.

//! sscanf, swscanf and fscanf.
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

// provenance: wine-informed dlls/msvcrt/scanf.h (streams, wide scanning, EOF and lookahead rules) (LGPL-2.1-or-later)
/// The input: a string up to its terminator, or a stream read one character at a time (Wine's
/// _GETC_: fgetc, or fgetwc for wide scanning), what was read but not consumed being given back
/// at the end (_UNGETC_). Characters are UTF-16 units; narrow input's are bytes.
struct Input {
    s: Vec<u16>,
    pos: usize,
    stream: Option<u32>,
    /// Wide scanning (swscanf): blanks are iswspace's, a stream is read with fgetwc.
    wide: bool,
    eof: bool,
}

impl Input {
    fn string(s: Vec<u16>, wide: bool) -> Self {
        Input {
            s,
            pos: 0,
            stream: None,
            wide,
            eof: true,
        }
    }

    /// The character at `i`, reading the stream up to it.
    fn at(&mut self, ctx: &mut Context, i: usize) -> Option<u16> {
        while self.s.len() <= i && !self.eof {
            let Some(file) = self.stream else { break };
            let c = if self.wide {
                let c = super::stdio::fgetwc(ctx, file);
                (c != 0xffff).then_some(c as u16)
            } else {
                let c = super::stdio::fgetc(ctx, file);
                (c >= 0).then_some(c as u16)
            };
            match c {
                Some(c) => self.s.push(c),
                None => self.eof = true,
            }
        }
        self.s
            .get(i)
            .copied()
            .filter(|&c| c != 0 || self.stream.is_some())
    }

    fn peek(&mut self, ctx: &mut Context) -> Option<u16> {
        self.at(ctx, self.pos)
    }

    fn space(&self, c: u16) -> bool {
        if self.wide {
            super::wide::is_wspace(c)
        } else {
            u8::try_from(c).is_ok_and(is_space)
        }
    }

    /// Whether `c` ends a %s field. Microsoft's wide scanning ends one only at the C locale's
    /// blanks (0x09-0x0d, 0x20): U+3000, U+00A0 and U+2028 are part of the field, though they
    /// are skipped before it (issue 0734); Wine ends it at any iswspace character.
    // provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 swscanf %ls (observed)
    fn ends_field(&self, c: u16, ms: bool) -> bool {
        if self.wide && ms {
            u8::try_from(c).is_ok_and(is_space)
        } else {
            self.space(c)
        }
    }

    fn skip_space(&mut self, ctx: &mut Context) {
        while self.peek(ctx).is_some_and(|c| self.space(c)) {
            self.pos = self.pos.wrapping_add(1);
        }
    }

    /// Give a stream back what was read past the scan's end.
    fn give_back(&mut self, ctx: &mut Context) {
        let Some(file) = self.stream else { return };
        for &c in self.s.get(self.pos..).unwrap_or(&[]).iter().rev() {
            if self.wide {
                super::stdio::ungetwc(ctx, u32::from(c), file);
            } else {
                super::stdio::ungetc(ctx, i32::from(c), file);
            }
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
/// and the base it turned out to be in. From a string a lone sign is given back, and so is the
/// x of a lone "0x" prefix (it reads as 0); from a stream both are consumed and no number is
/// read (Wine's !seendigit).
fn parseint(
    ctx: &mut Context,
    inp: &mut Input,
    width: usize,
    mut base: u32,
    prefix: bool,
) -> (Vec<u8>, u32) {
    let start = inp.pos;
    let mut state = IntState::Begin;
    let mut n = 0;
    while n < width {
        let Some(c) = inp.peek(ctx) else { break };
        if !parseint_fsm(u8::try_from(c).unwrap_or(0), &mut state, &mut base, prefix) {
            break;
        }
        inp.pos = inp.pos.wrapping_add(1);
        n = n.wrapping_add(1);
    }
    // A string gets the sign or the x back; Wine's stream scanning consumes them (it gives back
    // only its one character of lookahead) (tools/wineprobe/msvcrt_batch7: " -x" leaves "x").
    // A stream's lone sign or "0x" is no number (Wine: !seendigit).
    if state == IntState::HaveSign || state == IntState::HavePrefix {
        if inp.stream.is_some() {
            return (Vec::new(), base.max(2));
        }
        inp.pos -= 1;
    }
    let text = inp
        .s
        .get(start..inp.pos)
        .unwrap_or(&[])
        .iter()
        .map(|&c| c as u8)
        .collect();
    (text, base.max(2))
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
/// The scanset after "%[" (vfscanf.c's __sccl): the table of accepted characters (every UTF-16
/// unit) and where the format continues. The first character may be ']' (or '-') without being
/// special, the last may be '-'.
fn scanset(fmt: &[u16], mut p: usize) -> (Vec<bool>, usize) {
    let f = |i: usize| fmt.get(i).copied().unwrap_or(0);
    const CLOSE: u16 = b']' as u16;
    const DASH: u16 = b'-' as u16;
    let mut c = f(p);
    p = p.wrapping_add(1);
    let negate = c == u16::from(b'^');
    if negate {
        c = f(p);
        p = p.wrapping_add(1);
    }
    let mut tab = vec![negate; 0x10000];
    if c == 0 {
        return (tab, p - 1); // format ended before closing ]
    }
    let v = !negate;
    loop {
        tab[c as usize] = v; // take character c
        let mut from = Some(c); // what a following '-' makes a range from
        loop {
            let n = f(p);
            p = p.wrapping_add(1);
            match n {
                0 => return (tab, p - 1), // format ended too soon
                CLOSE => return (tab, p), // end of scanset
                DASH => match from {
                    Some(lo) if f(p) != CLOSE && f(p) != 0 => {
                        let hi = f(p);
                        p = p.wrapping_add(1);
                        for x in lo.min(hi)..=lo.max(hi) {
                            tab[x as usize] = v;
                        }
                        from = None;
                    }
                    _ => {
                        c = DASH;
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

/// Store a character: a narrow destination gets the unit's low byte (Wine's _WIDE2SUPPORTED_ and
/// _CHAR2SUPPORTED_ don't convert).
fn store_char(ctx: &mut Context, at: u32, c: u16, wide: bool) -> u32 {
    if wide {
        ctx.memory.write::<u16>(at, c);
        at.wrapping_add(2)
    } else {
        ctx.memory.write::<u8>(at, c as u8);
        at.wrapping_add(1)
    }
}

/// A format character as ASCII for matching conversions and flags (0xff for any other).
fn ascii(c: u16) -> u8 {
    u8::try_from(c).ok().filter(u8::is_ascii).unwrap_or(0xff)
}

// provenance: wine-informed dlls/msvcrt/scanf.h (the w/l/h prefix and %c/%s/%[ width rules)
/// Whether a conversion stores wide characters: w or l make it wide, then h narrow, else %c, %s
/// and %[ have the scan's own width and %C, %S the other.
// Wine: dlls/msvcrt/scanf.h (case 's', 'S', 'c', 'C', '[': w_prefix || l_prefix, then
// h_prefix, then WIDE_SCANF).
fn wide_conv(fl: &Flags, conv: u8, wide_scan: bool) -> bool {
    if fl.wide || fl.long {
        true
    } else if fl.h > 0 {
        false
    } else if matches!(conv, b'C' | b'S') {
        !wide_scan
    } else {
        wide_scan
    }
}

fn literal(ctx: &mut Context, inp: &mut Input, c: u16) -> Result<(), bool> {
    match inp.peek(ctx) {
        None => Err(true),
        Some(x) if x != c => Err(false),
        Some(_) => {
            inp.pos = inp.pos.wrapping_add(1);
            Ok(())
        }
    }
}

// provenance: other-BSD-3-Clause lib/libc/stdio/vfscanf.c [__svfscanf] (BSD-3-Clause)
/// Scan `inp` by `fmt`, storing through the pointers in `args` (vfscanf.c's __svfscanf).
/// Returns the count of fields assigned, or EOF (-1) if the input ended before the first
/// conversion. A stream gets back what was read past the end.
// Wine: dlls/msvcrt/scanf.h: an empty format reads nothing (0); otherwise the first character
// is read at once and an empty input is EOF (-1) whatever the format; the scan always holds one
// character of lookahead, so reaching a stream's end sets its EOF flag even when the last
// conversion took the last character (issue 0598).
//
// Microsoft's runtimes (msvcrt.dll 6.00, msvcr71 7.10; issue 0733, tools/wineprobe/msvcrt_ms)
// read only what a conversion needs: nothing past the last character a %c, %[n]c or literal took,
// so the stream's EOF flag stays clear; input failure before the first conversion is EOF, so
// sscanf("  ", "%d") is -1 (Wine gives 0); wide scanning never returns EOF (swscanf(L"", L"%d") is
// 0); and in msvcr71 a blank directive at the end isn't EOF (sscanf("", " ") is 0), where
// msvcrt.dll 6.00 still makes an empty narrow input EOF as Wine does.
fn scan(ctx: &mut Context, mut inp: Input, fmt: &[u16], args: &mut Args) -> i32 {
    if fmt.is_empty() {
        return 0;
    }
    // provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 scanf end of input (observed)
    let ms = super::ms::ms_crt_for(ctx);
    let empty_is_eof = !ms || !(inp.wide || super::ms::ms71());
    if empty_is_eof && inp.peek(ctx).is_none() {
        return if ms && inp.wide { 0 } else { -1 };
    }
    let r = scan_input(ctx, &mut inp, fmt, args);
    if !ms {
        inp.peek(ctx);
    }
    inp.give_back(ctx);
    if ms && inp.wide && r == -1 { 0 } else { r }
}

fn scan_input(ctx: &mut Context, inp: &mut Input, fmt: &[u16], args: &mut Args) -> i32 {
    let ptr64 = ctx.cpu.long_mode();
    let ms = super::ms::ms_crt_for(ctx);
    // A narrow scan has reached a %s.
    let mut narrow_s = false;
    let f = |i: usize| fmt.get(i).copied().unwrap_or(0);
    let (mut nassigned, mut nconversions) = (0i32, 0i32);
    let mut p = 0;
    // `Err(true)`: input failure; `Err(false)`: match failure.
    let result: Result<(), bool> = loop {
        let c = f(p);
        p = p.wrapping_add(1);
        if c == 0 {
            break Ok(());
        }
        if inp.space(c) {
            inp.skip_space(ctx);
            continue;
        }
        if c != u16::from(b'%') {
            if let Err(e) = literal(ctx, inp, c) {
                break Err(e);
            }
            continue;
        }
        let mut fl = Flags::default();
        let mut width: usize = 0;
        let (conv, conv_unit) = loop {
            let c = f(p);
            p = p.wrapping_add(1);
            let a = if c == 0 { 0 } else { ascii(c) };
            match a {
                b'*' => fl.suppress = true,
                b'h' => fl.h = fl.h.wrapping_add(1),
                b'l' if fl.long => fl.llong = true,
                b'l' => fl.long = true,
                b'L' => fl.ldouble = true,
                b'j' => fl.llong = true,
                b'z' | b't' => fl.native = true,
                b'w' => fl.wide = true,
                b'I' if f(p) == u16::from(b'6') && f(p.wrapping_add(1)) == u16::from(b'4') => {
                    fl.llong = true;
                    p = p.wrapping_add(2);
                }
                b'I' if f(p) == u16::from(b'3') && f(p.wrapping_add(1)) == u16::from(b'2') => {
                    p = p.wrapping_add(2)
                }
                b'I' => fl.native = true,
                b'0'..=b'9' => {
                    width = width
                        .saturating_mul(10)
                        .saturating_add(usize::from(a.wrapping_sub(b'0')))
                }
                _ => break (a, c),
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
            _ => {
                if let Err(e) = literal(ctx, inp, conv_unit) {
                    break Err(e);
                }
                continue;
            }
        }
        narrow_s |= !inp.wide && matches!(conv, b's' | b'S');
        // We have a conversion that requires input.
        if inp.peek(ctx).is_none() {
            break Err(true);
        }
        // Consume leading white space, except for formats that suppress this.
        if !matches!(conv, b'c' | b'C' | b'[') {
            inp.skip_space(ctx);
            if inp.peek(ctx).is_none() {
                break Err(true);
            }
        }
        match conv {
            b'c' | b'C' => {
                let wide = wide_conv(&fl, conv, inp.wide);
                let mut dst = if fl.suppress { 0 } else { args.ptr(ctx) };
                let mut n = 0;
                while n < width_or(1) {
                    let Some(c) = inp.peek(ctx) else { break };
                    if !fl.suppress {
                        dst = store_char(ctx, dst, c, wide);
                    }
                    inp.pos = inp.pos.wrapping_add(1);
                    n = n.wrapping_add(1);
                }
            }
            b'[' => {
                let (tab, next) = scanset(fmt, p);
                p = next;
                let wide = wide_conv(&fl, conv, inp.wide);
                let mut dst = if fl.suppress { 0 } else { args.ptr(ctx) };
                let mut n = 0;
                while n < width_or(usize::MAX) {
                    let Some(c) = inp
                        .peek(ctx)
                        .filter(|&c| tab.get(usize::from(c)).copied().unwrap_or(false))
                    else {
                        break;
                    };
                    if !fl.suppress {
                        dst = store_char(ctx, dst, c, wide);
                    }
                    inp.pos = inp.pos.wrapping_add(1);
                    n = n.wrapping_add(1);
                }
                if n == 0 {
                    break Err(false);
                }
                if !fl.suppress {
                    store_char(ctx, dst, 0, wide);
                }
            }
            b's' | b'S' => {
                let wide = wide_conv(&fl, conv, inp.wide);
                let mut dst = if fl.suppress { 0 } else { args.ptr(ctx) };
                let mut n = 0;
                while n < width_or(usize::MAX) {
                    let Some(c) = inp.peek(ctx).filter(|&c| !inp.ends_field(c, ms)) else {
                        break;
                    };
                    if !fl.suppress {
                        dst = store_char(ctx, dst, c, wide);
                    }
                    inp.pos = inp.pos.wrapping_add(1);
                    n = n.wrapping_add(1);
                }
                if !fl.suppress {
                    store_char(ctx, dst, 0, wide);
                }
            }
            b'e' | b'E' | b'f' | b'g' | b'G' => {
                // The characters a number can be made of, up to the width (a stream is read
                // that far; what parse_float leaves stays for what follows).
                let limit = width_or(usize::MAX);
                let mut text = Vec::new();
                while text.len() < limit {
                    let Some(c) = inp.at(ctx, inp.pos.wrapping_add(text.len())) else {
                        break;
                    };
                    let a = ascii(c);
                    let dp = super::locale::decimal_point();
                    if !(a.is_ascii_alphanumeric() || matches!(a, b'+' | b'-') || a == dp) {
                        break;
                    }
                    text.push(a);
                }
                let (v, used, _) = parse_float(&text);
                if used == 0 {
                    break Err(false);
                }
                inp.pos = inp.pos.wrapping_add(used);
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
                let (text, base) = parseint(ctx, inp, width_or(usize::MAX), base, !pointer);
                if text.is_empty() {
                    break Err(false);
                }
                if !fl.suppress {
                    let res = int_value(&text, base, signed);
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
            nassigned = nassigned.wrapping_add(1);
        }
        nconversions = nconversions.wrapping_add(1);
    };
    match result {
        // Input failure. A 64-bit program's msvcrt.dll gives EOF only for an empty input
        // (scan) and for a narrow %s that finds nothing but blanks (the recording in
        // tests_crt_rules_x64.rs).
        Err(true) if nconversions == 0 && (!ptr64 || narrow_s) => -1,
        _ => nassigned,
    }
}

fn narrow(ctx: &Context, s: u32) -> Vec<u16> {
    ctx.memory
        .read_cstr(s)
        .iter()
        .map(|&b| u16::from(b))
        .collect()
}

fn wide(ctx: &Context, s: u32) -> Vec<u16> {
    ctx.memory.read_wstr(s).into_vec()
}

// Wine: dlls/msvcrt/scanf.c sscanf (scanf.h with STRING) (tools/wineprobe/msvcrt_batch2, _batch7).
#[win32_derive::dllexport(cdecl)]
pub fn sscanf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (input, fmt) = (a.ptr(ctx), a.ptr(ctx));
    let input = Input::string(narrow(ctx, input), false);
    let fmt = narrow(ctx, fmt);
    scan(ctx, input, &fmt, &mut a)
}

/// swscanf: wide input and format; %s, %c and %[ store wide characters unless h is given.
// Wine: dlls/msvcrt/scanf.c swscanf (scanf.h with WIDE_SCANF and STRING)
// (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn swscanf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (input, fmt) = (a.ptr(ctx), a.ptr(ctx));
    let input = Input::string(wide(ctx, input), true);
    let fmt = wide(ctx, fmt);
    scan(ctx, input, &fmt, &mut a)
}

/// fscanf: the stream is read a character at a time; the characters read past the scan's end
/// are pushed back (ungetc).
// Wine: dlls/msvcrt/scanf.c fscanf (scanf.h with _GETC_ fgetc and _UNGETC_ ungetc; Wine gives
// back only its one character of lookahead, here a rejected sign or "0x" is given back too)
// (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn fscanf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (file, fmt) = (a.ptr(ctx), a.ptr(ctx));
    // Wine: an empty format is 0 before MSVCRT_CHECK_PMT(file) (EINVAL, EOF).
    if file == 0 && ctx.memory.read::<u8>(fmt) != 0 {
        super::set_errno(ctx, super::EINVAL);
        return -1;
    }
    let input = Input {
        s: Vec::new(),
        pos: 0,
        stream: Some(file),
        wide: false,
        eof: file == 0,
    };
    let fmt = narrow(ctx, fmt);
    scan(ctx, input, &fmt, &mut a)
}
