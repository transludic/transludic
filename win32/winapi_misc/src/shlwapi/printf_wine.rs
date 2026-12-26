// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ntdll/printf.h (LGPL-2.1-or-later)
// Wine 12.0-rc1 dlls/ntdll/printf.h:
//   Copyright 1999, 2009 Alexandre Julliard
//   Copyright 2000 Jon Griffiths
// This file is under the GNU Lesser General Public License, version 2.1 or (at your option)
// any later version, as Wine is (LICENSES/LGPL-2.1-or-later.txt).
//! `shlwapi`/`ntdll` printf format parser and conversion engine ported from Wine's
//! `dlls/ntdll/printf.h`. Contained here so it can be replaced as a unit.

use runtime::Context;

use crate::kernel32;

use super::string::unicode_to_cp1252;

/// Fixed upper bound on per-specifier width/precision padding so huge widths (even with
/// `cchLimitIn = 0x7fffffff`) cannot OOM the host.
const MAX_FMT_PAD: usize = 65_536;

/// Checked variadic argument reader over guest user memory (never reads raw past memory).
pub(super) struct CheckedArgs {
    addr: u32,
    long_mode: bool,
}

impl CheckedArgs {
    pub(super) fn stack(ctx: &Context, index: u32) -> Self {
        let slot: u32 = if ctx.cpu.long_mode() { 8 } else { 4 };
        let sp: u32 = ctx.cpu.regs.esp;
        let off = slot.saturating_mul(index.saturating_add(1));
        Self {
            addr: sp.wrapping_add(off),
            long_mode: ctx.cpu.long_mode(),
        }
    }

    pub(super) fn va_list(ctx: &Context, va: u32) -> Self {
        Self {
            addr: va,
            long_mode: ctx.cpu.long_mode(),
        }
    }

    fn take(&mut self, ctx: &Context, size: u32, call: &str) -> Result<[u8; 8], ()> {
        let at = self.addr;
        let step = if self.long_mode { 8 } else { size };
        self.addr = at.wrapping_add(step);
        let Some(raw) = crate::guest::user_bytes(&ctx.memory, at, size as usize) else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        let mut buf = [0u8; 8];
        for (dst, &src) in buf.iter_mut().zip(raw.iter()) {
            *dst = src;
        }
        Ok(buf)
    }

    pub(super) fn read_u32(&mut self, ctx: &Context, call: &str) -> Result<u32, ()> {
        let b = self.take(ctx, 4, call)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(super) fn read_i32(&mut self, ctx: &Context, call: &str) -> Result<i32, ()> {
        self.read_u32(ctx, call).map(|v| v as i32)
    }

    fn read_u64(&mut self, ctx: &Context, call: &str) -> Result<u64, ()> {
        let b = self.take(ctx, 8, call)?;
        Ok(u64::from_le_bytes(b))
    }

    fn read_native(&mut self, ctx: &Context, call: &str) -> Result<u64, ()> {
        if self.long_mode {
            self.read_u64(ctx, call)
        } else {
            self.read_u32(ctx, call).map(u64::from)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FmtIntLen {
    Default,
    Short,
    Long,
}

#[derive(Default)]
struct FmtSpec {
    left_align: bool,
    alt: bool,
    pad_zero: bool,
    sign: Option<u8>,
    width: usize,
    width_clamped: bool,
    prec: Option<usize>,
    prec_clamped: bool,
    int_len: Option<FmtIntLen>,
    int_64: bool,
    int_native: bool,
    wide_str: bool,
}

impl FmtSpec {
    fn int_len(&self) -> FmtIntLen {
        self.int_len.unwrap_or(FmtIntLen::Default)
    }

    /// Whether `%s`/`%S`/`%c`/`%C` reads UTF-16 under `ntdll`/`shlwapi` rules:
    /// - Wide API: short (`h`) forces ANSI; uppercase (`S`/`C`) without `l`/`w` is ANSI; else UTF-16.
    /// - Narrow API: `l`/`w` forces UTF-16; uppercase (`S`/`C`) without `h` is UTF-16; else ANSI.
    /// Note that `ll` and `I64` only affect integer size and do NOT set `wide_str`.
    fn arg_is_wide(&self, upper: bool, wide_api: bool) -> bool {
        if wide_api {
            !(self.int_len() == FmtIntLen::Short || (upper && !self.wide_str))
        } else {
            self.wide_str || (upper && self.int_len() != FmtIntLen::Short)
        }
    }
}

/// Read up to `max_units` bytes of an ANSI string from user memory, stopping at NUL.
pub(super) fn read_user_a_prec(
    ctx: &Context,
    call: &str,
    addr: u32,
    max_units: Option<usize>,
) -> Result<Vec<u8>, ()> {
    let cap = max_units.unwrap_or(usize::MAX);
    let mut out = Vec::new();
    let mut at = addr;
    while out.len() < cap {
        let Some(b) = crate::guest::user_bytes(&ctx.memory, at, 1).and_then(|s| s.first().copied())
        else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        if b == 0 {
            break;
        }
        out.push(b);
        let Some(next) = at.checked_add(1) else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        at = next;
    }
    Ok(out)
}

/// Read up to `max_units` UTF-16 code units from user memory, stopping at NUL.
pub(super) fn read_user_w_prec(
    ctx: &Context,
    call: &str,
    addr: u32,
    max_units: Option<usize>,
) -> Result<Vec<u16>, ()> {
    let cap = max_units.unwrap_or(usize::MAX);
    let mut out = Vec::new();
    let mut at = addr;
    while out.len() < cap {
        let Some(raw) = crate::guest::user_bytes(&ctx.memory, at, 2) else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        let Some(u) = raw
            .first()
            .zip(raw.get(1))
            .map(|(&lo, &hi)| u16::from_le_bytes([lo, hi]))
        else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        if u == 0 {
            break;
        }
        out.push(u);
        let Some(next) = at.checked_add(2) else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        at = next;
    }
    Ok(out)
}

fn format_unsigned_radix(mut v: u64, base: u64, upper: bool) -> Vec<u16> {
    let digits: &[u8] = if upper {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let mut rev = Vec::with_capacity(24);
    while v != 0 {
        let Some(rem) = v.checked_rem(base) else {
            break;
        };
        if let Some(&d) = digits.get(rem as usize) {
            rev.push(u16::from(d));
        }
        let Some(q) = v.checked_div(base) else {
            break;
        };
        v = q;
    }
    rev.reverse();
    rev
}

pub(super) enum FormatOutcome {
    /// Formatted cleanly: `units` holds all characters (fits in `limit` or exact `limit`).
    Fit(Vec<u16>),
    /// Output exceeded `limit`: `prefix` holds `limit - 1` characters to be NUL-terminated.
    Overflow(Vec<u16>),
    /// Hard formatting error (bad pointer, unsupported positional `$` or `%Z`): caller writes `buf[0] = 0` and returns `-1`.
    Error,
}

/// Format `fmt` using `shlwapi`/`ntdll` semantics (code page 1252 narrow<->wide conversions,
/// checked guest memory reads, fixed padding cap, exact `%n` running total across `*` widths,
/// and Wine `test_printf_format` modifier rules).
// Wine: dlls/ntdll/printf.h, dlls/shlwapi/shlwapi_main.c wvnsprintfA/W
pub(super) fn format_shlwapi(
    ctx: &mut Context,
    call: &str,
    fmt: &[u16],
    args: &mut CheckedArgs,
    limit: usize,
    wide_api: bool,
) -> FormatOutcome {
    let mut out: Vec<u16> = Vec::with_capacity(limit.min(256));
    let mut overflow = false;
    let mut i = 0usize;

    let ch_at = |idx: usize| -> u8 {
        fmt.get(idx)
            .copied()
            .filter(|&u| u < 0x80)
            .map_or(0xff, |u| u as u8)
    };

    let push_units = |out: &mut Vec<u16>, overflow: &mut bool, units: &[u16]| {
        if *overflow {
            return;
        }
        let space = limit.saturating_sub(out.len());
        if units.len() > space {
            if let Some(head) = units.get(..space) {
                out.extend_from_slice(head);
            }
            *overflow = true;
        } else {
            out.extend_from_slice(units);
        }
    };

    let push_repeat = |out: &mut Vec<u16>, overflow: &mut bool, ch: u16, count: usize| {
        if *overflow || count == 0 {
            return;
        }
        let space = limit.saturating_sub(out.len());
        if count > space {
            out.extend(std::iter::repeat_n(ch, space));
            *overflow = true;
        } else {
            out.extend(std::iter::repeat_n(ch, count));
        }
    };

    let emit_padded = |out: &mut Vec<u16>,
                       overflow: &mut bool,
                       spec: &FmtSpec,
                       sign: Option<u8>,
                       body: &[u16]| {
        let sign_len = usize::from(sign.is_some());
        let width_target = spec.width;
        let pad_len = width_target.saturating_sub(body.len().saturating_add(sign_len));

        if let Some(s) = sign
            && spec.pad_zero
            && !spec.left_align
        {
            push_units(out, overflow, &[u16::from(s)]);
        }
        if !spec.left_align {
            let fill = if spec.pad_zero {
                b'0' as u16
            } else {
                b' ' as u16
            };
            push_repeat(out, overflow, fill, pad_len);
            if spec.width_clamped {
                *overflow = true;
            }
        }
        if let Some(s) = sign
            && (!spec.pad_zero || spec.left_align)
        {
            push_units(out, overflow, &[u16::from(s)]);
        }
        push_units(out, overflow, body);
        if spec.left_align {
            push_repeat(out, overflow, b' ' as u16, pad_len);
            if spec.width_clamped {
                *overflow = true;
            }
        }
    };

    while i < fmt.len() {
        if overflow {
            break;
        }
        let Some(&u) = fmt.get(i) else {
            break;
        };
        if u != b'%' as u16 {
            push_units(&mut out, &mut overflow, &[u]);
            i = i.saturating_add(1);
            continue;
        }
        i = i.saturating_add(1);
        if fmt.get(i) == Some(&(b'%' as u16)) {
            push_units(&mut out, &mut overflow, &[b'%' as u16]);
            i = i.saturating_add(1);
            continue;
        }

        let mut spec = FmtSpec::default();

        // Flags.
        loop {
            match ch_at(i) {
                b'+' => spec.sign = Some(b'+'),
                b' ' => {
                    if spec.sign != Some(b'+') {
                        spec.sign = Some(b' ');
                    }
                }
                b'-' => spec.left_align = true,
                b'0' => spec.pad_zero = true,
                b'#' => spec.alt = true,
                _ => break,
            }
            i = i.saturating_add(1);
        }

        // Field width: '*' or decimal digits.
        if ch_at(i) == b'*' {
            i = i.saturating_add(1);
            let Ok(raw_w) = args.read_i32(ctx, call) else {
                return FormatOutcome::Error;
            };
            let abs_w = if raw_w < 0 {
                spec.left_align = true;
                usize::try_from(raw_w.unsigned_abs()).unwrap_or(usize::MAX)
            } else {
                usize::try_from(raw_w).unwrap_or(0)
            };
            if abs_w > MAX_FMT_PAD {
                spec.width = MAX_FMT_PAD;
                spec.width_clamped = true;
            } else {
                spec.width = abs_w;
            }
        } else {
            let mut w = 0usize;
            while ch_at(i).is_ascii_digit() {
                w = w
                    .saturating_mul(10)
                    .saturating_add(usize::from(ch_at(i).saturating_sub(b'0')));
                i = i.saturating_add(1);
            }
            if w > MAX_FMT_PAD {
                spec.width = MAX_FMT_PAD;
                spec.width_clamped = true;
            } else {
                spec.width = w;
            }
        }

        // Positional parameter check right after width (e.g. %1$s).
        if ch_at(i) == b'$' {
            crate::faked::faked!(
                "shlwapi",
                "wvnsprintf: positional format parameters ($ syntax) are not supported"
            );
            return FormatOutcome::Error;
        }

        // Precision: '.' followed by '*' or decimal digits.
        if ch_at(i) == b'.' {
            i = i.saturating_add(1);
            if ch_at(i) == b'*' {
                i = i.saturating_add(1);
                let Ok(raw_p) = args.read_i32(ctx, call) else {
                    return FormatOutcome::Error;
                };
                if raw_p >= 0 {
                    let p = usize::try_from(raw_p).unwrap_or(0);
                    if p > MAX_FMT_PAD {
                        spec.prec = Some(MAX_FMT_PAD);
                        spec.prec_clamped = true;
                    } else {
                        spec.prec = Some(p);
                    }
                }
            } else {
                let mut p = 0usize;
                while ch_at(i).is_ascii_digit() {
                    p = p
                        .saturating_mul(10)
                        .saturating_add(usize::from(ch_at(i).saturating_sub(b'0')));
                    i = i.saturating_add(1);
                }
                if p > MAX_FMT_PAD {
                    spec.prec = Some(MAX_FMT_PAD);
                    spec.prec_clamped = true;
                } else {
                    spec.prec = Some(p);
                }
            }
        }

        // Length modifiers matching ntdll / shlwapi test_printf_format.
        loop {
            match ch_at(i) {
                b'l' if ch_at(i.saturating_add(1)) == b'l' => {
                    spec.int_64 = true;
                    i = i.saturating_add(2);
                }
                b'l' => {
                    if spec.int_len() != FmtIntLen::Short {
                        spec.int_len = Some(FmtIntLen::Long);
                    }
                    spec.wide_str = true;
                    i = i.saturating_add(1);
                }
                b'L' | b'F' => {
                    i = i.saturating_add(1);
                }
                b'h' => {
                    spec.int_len = Some(FmtIntLen::Short);
                    i = i.saturating_add(1);
                }
                b'I' => {
                    let c1 = ch_at(i.saturating_add(1));
                    let c2 = ch_at(i.saturating_add(2));
                    if c1 == b'6' && c2 == b'4' {
                        spec.int_64 = true;
                        i = i.saturating_add(3);
                    } else if c1 == b'3' && c2 == b'2' {
                        i = i.saturating_add(3);
                    } else if matches!(c1, b'd' | b'i' | b'o' | b'u' | b'x' | b'X') {
                        spec.int_native = true;
                        i = i.saturating_add(1);
                    } else if c1.is_ascii_digit() || i.saturating_add(1) >= fmt.len() {
                        break;
                    } else {
                        i = i.saturating_add(1);
                    }
                }
                b'w' => {
                    spec.wide_str = true;
                    i = i.saturating_add(1);
                }
                b'z' | b't'
                    if matches!(
                        ch_at(i.saturating_add(1)),
                        b'd' | b'i' | b'o' | b'u' | b'x' | b'X'
                    ) =>
                {
                    spec.int_native = true;
                    i = i.saturating_add(1);
                }
                b'j' => {
                    spec.int_64 = true;
                    i = i.saturating_add(1);
                }
                _ => break,
            }
        }

        let Some(&conv_u) = fmt.get(i) else {
            break;
        };
        let conv = ch_at(i);
        i = i.saturating_add(1);

        match conv {
            b'$' => {
                crate::faked::faked!(
                    "shlwapi",
                    "wvnsprintf: positional format parameters ($ syntax) are not supported"
                );
                return FormatOutcome::Error;
            }
            b'Z' => {
                crate::faked::faked!(
                    "shlwapi",
                    "wvnsprintf: %Z counted-string conversion is not supported"
                );
                return FormatOutcome::Error;
            }
            b's' | b'S' => {
                let Ok(addr) = args.read_u32(ctx, call) else {
                    return FormatOutcome::Error;
                };
                let body: Vec<u16> = if addr == 0 {
                    let s: Vec<u16> = b"(null)".iter().copied().map(u16::from).collect();
                    if let Some(p) = spec.prec {
                        s.get(..p.min(s.len())).unwrap_or(&[]).to_vec()
                    } else {
                        s
                    }
                } else if spec.arg_is_wide(conv == b'S', wide_api) {
                    let Ok(units) = read_user_w_prec(ctx, call, addr, spec.prec) else {
                        return FormatOutcome::Error;
                    };
                    if wide_api {
                        units
                    } else {
                        units
                            .into_iter()
                            .map(|u| u16::from(unicode_to_cp1252(u)))
                            .collect()
                    }
                } else {
                    let Ok(bytes) = read_user_a_prec(ctx, call, addr, spec.prec) else {
                        return FormatOutcome::Error;
                    };
                    if wide_api {
                        bytes.into_iter().map(kernel32::cp1252_to_unicode).collect()
                    } else {
                        bytes.into_iter().map(u16::from).collect()
                    }
                };
                emit_padded(&mut out, &mut overflow, &spec, None, &body);
            }
            b'c' | b'C' => {
                let Ok(raw) = args.read_i32(ctx, call) else {
                    return FormatOutcome::Error;
                };
                let body: Vec<u16> = if spec.prec == Some(0) {
                    Vec::new()
                } else if spec.arg_is_wide(conv == b'C', wide_api) {
                    let ch = raw as u16;
                    if wide_api {
                        vec![ch]
                    } else {
                        vec![u16::from(unicode_to_cp1252(ch))]
                    }
                } else {
                    let ch = raw as u8;
                    if wide_api {
                        vec![kernel32::cp1252_to_unicode(ch)]
                    } else {
                        vec![u16::from(ch)]
                    }
                };
                emit_padded(&mut out, &mut overflow, &spec, None, &body);
            }
            b'n' => {
                let Ok(dst) = args.read_u32(ctx, call) else {
                    return FormatOutcome::Error;
                };
                let written = out.len() as i32;
                if !crate::guest::write_user(&mut ctx.memory, dst, &written.to_le_bytes()) {
                    crate::guest::bad_pointer(call, dst);
                    return FormatOutcome::Error;
                }
            }
            b'p' => {
                let Ok(val) = args.read_native(ctx, call) else {
                    return FormatOutcome::Error;
                };
                let digits = if ctx.cpu.long_mode() { 16 } else { 8 };
                let raw_hex = format_unsigned_radix(val, 16, true);
                let mut body = Vec::with_capacity(digits.max(raw_hex.len()));
                let pad = digits.saturating_sub(raw_hex.len());
                body.extend(std::iter::repeat_n(b'0' as u16, pad));
                body.extend_from_slice(&raw_hex);
                let slice = if let Some(p) = spec.prec {
                    body.get(..p.min(body.len())).unwrap_or(&[])
                } else {
                    body.as_slice()
                };
                let mut p_spec = spec;
                p_spec.pad_zero = false;
                emit_padded(&mut out, &mut overflow, &p_spec, None, slice);
            }
            b'd' | b'i' | b'o' | b'u' | b'x' | b'X' => {
                let is_signed = matches!(conv, b'd' | b'i');
                let (neg, mag): (bool, u64) =
                    if spec.int_64 || (spec.int_native && ctx.cpu.long_mode()) {
                        let Ok(v) = args.read_u64(ctx, call) else {
                            return FormatOutcome::Error;
                        };
                        if is_signed {
                            let sv = v as i64;
                            (sv < 0, sv.unsigned_abs())
                        } else {
                            (false, v)
                        }
                    } else if is_signed {
                        let Ok(v) = args.read_i32(ctx, call) else {
                            return FormatOutcome::Error;
                        };
                        let sv: i64 = if spec.int_len() == FmtIntLen::Short {
                            i64::from(v as i16)
                        } else {
                            i64::from(v)
                        };
                        (sv < 0, sv.unsigned_abs())
                    } else {
                        let Ok(v) = args.read_u32(ctx, call) else {
                            return FormatOutcome::Error;
                        };
                        let uv: u64 = if spec.int_len() == FmtIntLen::Short {
                            u64::from(v as u16)
                        } else {
                            u64::from(v)
                        };
                        (false, uv)
                    };

                let base: u64 = match conv {
                    b'o' => 8,
                    b'x' | b'X' => 16,
                    _ => 10,
                };
                let sign = if is_signed {
                    if neg { Some(b'-') } else { spec.sign }
                } else {
                    None
                };

                let mut prec = spec.prec;
                if matches!(conv, b'x' | b'X')
                    && spec.pad_zero
                    && spec.alt
                    && !spec.left_align
                    && prec.is_none()
                    && spec.width > 2
                {
                    prec = Some(spec.width.saturating_sub(2));
                }

                let mut digits = if mag == 0 {
                    if prec == Some(0) {
                        Vec::new()
                    } else {
                        vec![b'0' as u16]
                    }
                } else {
                    format_unsigned_radix(mag, base, conv == b'X')
                };

                let min_digits = prec.unwrap_or(0);
                let mut body = Vec::with_capacity(digits.len().max(min_digits).saturating_add(2));
                if spec.alt && mag != 0 {
                    if base == 16 {
                        body.push(b'0' as u16);
                        body.push(u16::from(conv));
                    } else if base == 8 && digits.first() != Some(&(b'0' as u16)) {
                        digits.insert(0, b'0' as u16);
                    }
                }
                let zero_pad = min_digits.saturating_sub(digits.len());
                body.extend(std::iter::repeat_n(b'0' as u16, zero_pad));
                body.extend_from_slice(&digits);

                emit_padded(&mut out, &mut overflow, &spec, sign, &body);
                if spec.prec_clamped {
                    overflow = true;
                }
            }
            _ => {
                // Unknown conversion: emit the conversion character literally, consuming 0 args.
                push_units(&mut out, &mut overflow, &[conv_u]);
            }
        }
    }

    if overflow {
        out.truncate(limit.saturating_sub(1));
        FormatOutcome::Overflow(out)
    } else {
        FormatOutcome::Fit(out)
    }
}
