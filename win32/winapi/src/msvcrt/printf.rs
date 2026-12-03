//! The printf family: one formatter for narrow and wide output, over variadic slots or a
//! va_list. It follows Wine's printf.h as msvcrt.dll configures it (legacy wide specifiers,
//! "1.#INF00"-style special values, three-digit exponents, rounding half away from zero on the
//! exact decimal value). Float digits come from Rust's exact float formatting.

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
        let (sp, slot) = if ctx.cpu.long_mode {
            (ctx.cpu.regs.rsp as u32, 8)
        } else {
            (ctx.cpu.regs.esp, 4)
        };
        Args {
            addr: sp + slot * (index + 1),
            long_mode: ctx.cpu.long_mode,
        }
    }

    /// The arguments a va_list points at.
    pub fn va_list(ctx: &Context, va: u32) -> Args {
        Args {
            addr: va,
            long_mode: ctx.cpu.long_mode,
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
}

/// One conversion's flags (Wine's pf_flags).
#[derive(Default)]
struct Spec {
    sign: u16,
    left: bool,
    zero: bool,
    alt: bool,
    width: i32,
    prec: i32,
    /// 'l', 'h' or 0
    len: u8,
    /// ll, I64, j
    double: bool,
    /// I, z, t: pointer-sized
    native: bool,
    /// w
    wide: bool,
    format: u16,
}

const C: fn(u8) -> u16 = |c| c as u16;

/// Formatting failed: a wide character with no narrow equivalent (the C locale has bytes
/// only) went to narrow output. The functions then return -1.
pub struct Unrepresentable;

/// Format `fmt` (code units: bytes for the narrow API, UTF-16 for the wide one) into code
/// units of the same width.
pub fn format(
    ctx: &mut Context,
    fmt: &[u16],
    args: &mut Args,
    wide_api: bool,
) -> Result<Vec<u16>, Unrepresentable> {
    let mut out: Vec<u16> = Vec::new();
    let at = |i: usize| fmt.get(i).copied().unwrap_or(0);
    let is_digit = |c: u16| (C(b'0')..=C(b'9')).contains(&c);
    let mut p = 0;
    while at(p) != 0 {
        if at(p) != C(b'%') {
            let q = (p..fmt.len())
                .find(|&i| fmt[i] == C(b'%') || fmt[i] == 0)
                .unwrap_or(fmt.len());
            out.extend_from_slice(&fmt[p..q]);
            p = q;
            continue;
        }
        p += 1;
        if at(p) == C(b'%') {
            out.push(C(b'%'));
            p += 1;
            continue;
        }
        let mut f = Spec::default();
        loop {
            let c = at(p);
            match if c < 0x80 { c as u8 } else { 0 } {
                b'+' | b' ' => {
                    if f.sign != C(b'+') {
                        f.sign = c;
                    }
                }
                b'-' => f.left = true,
                b'0' => f.zero = true,
                b'#' => f.alt = true,
                _ => break,
            }
            p += 1;
        }
        if at(p) == C(b'*') {
            p += 1;
            f.width = args.int(ctx);
            if f.width < 0 {
                f.left = true;
                f.width = f.width.wrapping_neg();
            }
        }
        while is_digit(at(p)) {
            f.width = f
                .width
                .wrapping_mul(10)
                .wrapping_add((at(p) - C(b'0')) as i32);
            p += 1;
        }
        f.prec = -1;
        if at(p) == C(b'.') {
            f.prec = 0;
            p += 1;
            if at(p) == C(b'*') {
                p += 1;
                f.prec = args.int(ctx);
            } else {
                while is_digit(at(p)) {
                    f.prec = f
                        .prec
                        .wrapping_mul(10)
                        .wrapping_add((at(p) - C(b'0')) as i32);
                    p += 1;
                }
            }
        }
        let integer_next = |c: u16| c < 0x80 && b"diouxX".contains(&(c as u8));
        loop {
            let c = at(p);
            if c >= 0x80 {
                break;
            }
            match c as u8 {
                b'l' if at(p + 1) == C(b'l') => {
                    f.double = true;
                    p += 1;
                }
                b'l' => f.len = b'l',
                b'h' => f.len = b'h',
                b'I' => {
                    if at(p + 1) == C(b'6') && at(p + 2) == C(b'4') {
                        f.double = true;
                        p += 2;
                    } else if at(p + 1) == C(b'3') && at(p + 2) == C(b'2') {
                        p += 2;
                    } else if integer_next(at(p + 1)) {
                        f.native = true;
                    } else {
                        break;
                    }
                }
                b'w' => f.wide = true,
                b'z' | b't' if integer_next(at(p + 1)) => f.native = true,
                b'j' => f.double = true,
                // Legacy msvcrt skips L and the F/N (far/near) pointer sizes.
                b'L' | b'F' | b'N' => {}
                _ => break,
            }
            p += 1;
        }
        f.format = at(p);
        let fc = if f.format < 0x80 { f.format as u8 } else { 0 };
        match fc {
            b's' | b'S' => {
                let s = args.ptr(ctx);
                string(ctx, &mut out, s, None, &mut f, wide_api)?;
            }
            b'c' | b'C' => {
                let ch = args.int(ctx) as u32;
                // A character that doesn't convert prints nothing.
                let mut tmp = Vec::new();
                if string(ctx, &mut tmp, 0, Some(ch), &mut f, wide_api).is_ok() {
                    out.extend(tmp);
                }
            }
            b'p' => {
                let v = args.ptr(ctx);
                f.format = C(b'X');
                f.zero = true;
                let prec = f.prec;
                f.prec = if ctx.cpu.long_mode { 16 } else { 8 };
                let digits = integer(v as i64, &mut f);
                f.zero = false;
                f.prec = prec;
                format_str(&mut out, &digits, &mut f);
            }
            b'n' => {
                let at = args.ptr(ctx);
                ctx.memory.write::<i32>(at, out.len() as i32);
            }
            b'd' | b'i' | b'o' | b'u' | b'x' | b'X' => {
                if (fc == b'x' || fc == b'X')
                    && f.zero
                    && f.alt
                    && !f.left
                    && f.prec < f.width.wrapping_sub(2)
                {
                    f.prec = f.width - 2;
                }
                let signed = fc == b'd' || fc == b'i';
                let v = if f.double || (f.native && ctx.cpu.long_mode) {
                    args.i64(ctx)
                } else {
                    let v = args.int(ctx);
                    match (signed, f.len == b'h') {
                        (true, true) => v as i16 as i64,
                        (true, false) => v as i64,
                        (false, true) => v as u16 as i64,
                        (false, false) => v as u32 as i64,
                    }
                };
                let digits = integer(v, &mut f);
                format_str(&mut out, &digits, &mut f);
            }
            b'a' | b'A' | b'e' | b'E' | b'f' | b'F' | b'g' | b'G' => {
                let mut v = args.f64(ctx);
                if v.is_sign_negative() {
                    f.sign = C(b'-');
                    v = -v;
                }
                if !v.is_finite() {
                    special_fp(&mut out, v, &mut f);
                } else if fc == b'a' || fc == b'A' {
                    hex_fp(&mut out, v, &mut f);
                } else {
                    fp(&mut out, v, &mut f);
                }
            }
            // Not a conversion: print it as text (the loop resumes at it).
            _ => continue,
        }
        p += 1;
    }
    Ok(out)
}

/// Sign, alignment and padding before (`left`) or after the converted text (Wine's pf_fill).
fn fill(out: &mut Vec<u16>, len: i32, f: &mut Spec, left: bool) {
    if f.sign != 0 && !(f.format < 0x80 && b"diaAeEfFgG".contains(&(f.format as u8))) {
        f.sign = 0;
    }
    if left && f.sign != 0 {
        f.width -= 1;
        if f.zero {
            out.push(f.sign);
        }
    }
    if left != f.left {
        let ch = if left && f.zero { b'0' } else { b' ' };
        for _ in 0..(f.width - len).max(0) {
            out.push(C(ch));
        }
    }
    if left && f.sign != 0 && !f.zero {
        out.push(f.sign);
    }
}

/// Text in the output's code units, cut to the precision, padded to the width.
fn format_str(out: &mut Vec<u16>, s: &[u16], f: &mut Spec) {
    let mut len = s.len() as i32;
    if f.prec >= 0 && f.prec < len {
        len = f.prec;
    }
    fill(out, len, f, true);
    out.extend_from_slice(&s[..len as usize]);
    fill(out, len, f, false);
}

/// %s, %S, %c, %C: `addr` is a string (`ch` a character) that is narrow or wide by the size
/// prefix and the API (Wine's pf_handle_string with legacy wide specifiers).
fn string(
    ctx: &Context,
    out: &mut Vec<u16>,
    addr: u32,
    ch: Option<u32>,
    f: &mut Spec,
    wide_api: bool,
) -> Result<(), Unrepresentable> {
    let upper = f.format == C(b'S') || f.format == C(b'C');
    let wide_arg = if f.wide || f.len == b'l' {
        true
    } else if f.len == b'h' {
        false
    } else {
        upper != wide_api
    };
    // Read no further than the precision: the string needn't be terminated before it.
    let limit = if f.prec >= 0 {
        f.prec as usize
    } else {
        usize::MAX
    };
    let units: Vec<u16> = match ch {
        Some(c) if wide_arg => vec![c as u16],
        Some(c) => vec![c as u8 as u16],
        None if addr == 0 => "(null)".encode_utf16().collect(),
        None if wide_arg => {
            let mut v = Vec::new();
            let mut a = addr;
            while v.len() < limit {
                let c = ctx.memory.read::<u16>(a);
                if c == 0 {
                    break;
                }
                v.push(c);
                a += 2;
            }
            v
        }
        None => {
            let mut v = Vec::new();
            let mut a = addr;
            while v.len() < limit {
                let c = ctx.memory.read::<u8>(a);
                if c == 0 {
                    break;
                }
                v.push(c as u16);
                a += 1;
            }
            v
        }
    };
    // Narrow output of wide text: the C locale converts only U+0000..U+00FF.
    if wide_arg && !wide_api && units.iter().any(|&c| c > 0xff) {
        return Err(Unrepresentable);
    }
    format_str(out, &units, f);
    Ok(())
}

/// The digits of an integer conversion, with precision zeros and the # prefix (Wine's
/// pf_integer_conv); leaves the sign in `f` and sets the precision to the length.
fn integer(x: i64, f: &mut Spec) -> Vec<u16> {
    let fc = f.format as u8;
    let base: u64 = match fc {
        b'o' => 8,
        b'x' | b'X' => 16,
        _ => 10,
    };
    let digits: &[u8] = if fc == b'X' {
        b"0123456789ABCDEFX"
    } else {
        b"0123456789abcdefx"
    };
    let mut u = x as u64;
    if x < 0 && (fc == b'd' || fc == b'i') {
        u = (x as u64).wrapping_neg();
        f.sign = C(b'-');
    }
    let mut buf: Vec<u16> = Vec::new();
    if u == 0 {
        f.alt = false;
        if f.prec != 0 {
            buf.push(C(b'0'));
        }
    } else {
        while u != 0 {
            buf.push(C(digits[(u % base) as usize]));
            u /= base;
        }
    }
    for _ in 0..(f.prec - buf.len() as i32).max(0) {
        buf.push(C(b'0'));
    }
    if f.alt {
        if base == 16 {
            buf.push(C(digits[16]));
            buf.push(C(b'0'));
        } else if base == 8 && buf.last() != Some(&C(b'0')) {
            buf.push(C(b'0'));
        }
    }
    f.prec = buf.len() as i32;
    buf.reverse();
    buf
}

/// msvcrt's spelling of infinities and NaNs: "1.#INF00", "-1.#IND00", "1.#QNAN0", cut and
/// rounded through the '#' as native does (Wine's pf_output_special_fp, legacy mode).
fn special_fp(out: &mut Vec<u16>, v: f64, f: &mut Spec) {
    let fc = f.format as u8;
    let hex = fc == b'a' || fc == b'A';
    if fc == b'g' || fc == b'G' {
        f.prec -= 1;
    }
    let mut written = false;
    if f.zero && hex {
        if f.sign != 0 {
            out.push(f.sign);
        }
        out.push(C(b'0'));
        out.push(C(if fc == b'a' { b'x' } else { b'X' }));
        f.width -= if f.sign != 0 { 3 } else { 2 };
        written = true;
    }
    let mut pfx: Vec<u16> = Vec::new();
    if !f.zero && hex {
        pfx.push(C(b'0'));
        pfx.push(C(if fc == b'a' { b'x' } else { b'X' }));
    }
    pfx.extend(b"1.#".map(C));
    let kind: &[u8] = if v.is_infinite() {
        b"INF"
    } else if f.sign == C(b'-') {
        b"IND"
    } else {
        b"QNAN"
    };
    pfx.extend(kind.iter().map(|&c| C(c)));
    let frac_len = 1 + kind.len() as i32;
    let pfx_len = pfx.len() as i32;
    if written {
        f.sign = 0;
    }
    if f.prec >= 0 && f.prec < frac_len {
        let i = (pfx_len + f.prec - frac_len - 1) as usize;
        pfx[i] += 1;
    }
    let mut sfx: Vec<u16> = Vec::new();
    if b"aAeE".contains(&fc) {
        sfx.push(C(match fc {
            b'a' => b'p',
            b'A' => b'P',
            c => c,
        }));
        sfx.push(C(b'+'));
        sfx.push(C(b'0'));
        if fc == b'e' || fc == b'E' {
            sfx.push(C(b'0'));
            sfx.push(C(b'0')); // three-digit exponents
        }
    }
    let mut sfx_len = if !f.alt && (fc == b'g' || fc == b'G') {
        frac_len
    } else {
        f.prec
    };
    if sfx_len == -1 {
        if b"fFeE".contains(&fc) {
            sfx_len = 6;
        } else if hex {
            sfx_len = 13;
        }
    }
    sfx_len += sfx.len() as i32 - frac_len;
    if sfx_len > 0 {
        f.width -= sfx_len;
    }
    if f.prec >= 0 {
        if f.prec == 0 {
            f.prec -= 1;
        }
        f.prec += pfx_len - frac_len;
    }
    format_str(out, &pfx, f);
    f.width = sfx_len;
    f.zero = true;
    f.prec = -1;
    f.sign = 0;
    format_str(out, &sfx, f);
}

/// %a: hexadecimal mantissa (Wine's pf_output_hex_fp).
fn hex_fp(out: &mut Vec<u16>, v: f64, f: &mut Spec) {
    let upper = f.format == C(b'A');
    let digits: &[u8] = if upper {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let bits = v.to_bits();
    let mut exp = ((bits >> 52) & 0x7ff) as i32 - 1023;
    let mut mant = bits & ((1u64 << 52) - 1);
    let mut pfx: Vec<u16> = Vec::new();
    let x = C(if upper { b'X' } else { b'x' });
    if f.zero {
        if f.sign != 0 {
            out.push(f.sign);
        }
        out.push(C(b'0'));
        out.push(x);
        f.width -= if f.sign != 0 { 3 } else { 2 };
        f.sign = 0;
    } else {
        pfx.push(C(b'0'));
        pfx.push(x);
    }
    if exp == -1023 {
        if mant == 0 {
            exp = 0;
        } else {
            exp += 1;
        }
        pfx.push(C(b'0'));
    } else {
        pfx.push(C(b'1'));
    }
    let lead = pfx.len() - 1;
    pfx.push(C(b'.'));
    let start = pfx.len();
    let mut hexd = [0u16; 13];
    for r in (0..13).rev() {
        hexd[r] = C(digits[(mant & 15) as usize]);
        mant >>= 4;
    }
    pfx.extend_from_slice(&hexd);
    let mut sfx_len = 0;
    if f.prec == 0 {
        if pfx[start] >= C(b'8') {
            pfx[lead] += 1;
        }
        pfx.truncate(if f.alt { start } else { start - 1 });
    } else if f.prec > 0 && f.prec < 13 {
        let p = f.prec as usize;
        let mut round_up = pfx[start + p] >= C(b'8');
        let mut r = p;
        while r > 0 && round_up {
            r -= 1;
            let d = &mut pfx[start + r];
            round_up = false;
            if *d == C(b'f') || *d == C(b'F') {
                *d = C(b'0');
                round_up = true;
            } else if *d == C(b'9') {
                *d = C(if upper { b'A' } else { b'a' });
            } else {
                *d += 1;
            }
        }
        if round_up {
            pfx[lead] += 1;
        }
        pfx.truncate(start + p);
    } else if f.prec > 13 {
        sfx_len += f.prec - 13;
    }
    let mut sfx: Vec<u16> = vec![C(if upper { b'P' } else { b'p' })];
    sfx.push(C(if exp < 0 { b'-' } else { b'+' }));
    sfx.extend(exp.unsigned_abs().to_string().bytes().map(C));
    sfx_len += sfx.len() as i32;
    f.width -= sfx_len;
    f.prec = -1;
    format_str(out, &pfx, f);
    f.width = sfx_len;
    f.zero = true;
    f.sign = 0;
    format_str(out, &sfx, f);
}

/// The exact decimal digits of finite v >= 0, without trailing zeros, and the position of the
/// decimal point: v = 0.d1d2d3... * 10^radix_pos. Zero is "0" with radix_pos 1.
fn decimal_digits(v: f64) -> (Vec<u8>, i32) {
    // Rust formats exactly; 800 significant digits cover every double's whole expansion.
    let s = format!("{v:.800e}");
    let (mant, exp) = s.split_once('e').unwrap();
    let mut digits: Vec<u8> = mant.bytes().filter(|c| c.is_ascii_digit()).collect();
    while digits.len() > 1 && digits.last() == Some(&b'0') {
        digits.pop();
    }
    (digits, exp.parse::<i32>().unwrap() + 1)
}

/// Round `digits` to `keep` digits, half away from zero (msvcrt only looks at the first
/// dropped digit); a carry past the first digit moves the decimal point.
fn round_digits(digits: &mut Vec<u8>, radix_pos: &mut i32, keep: i32) {
    if keep < 0 {
        digits.clear();
        return;
    }
    let keep = keep as usize;
    if keep >= digits.len() {
        return;
    }
    let up = digits[keep] >= b'5';
    digits.truncate(keep);
    if up {
        let mut i = keep;
        loop {
            if i == 0 {
                digits.insert(0, b'1');
                *radix_pos += 1;
                break;
            }
            i -= 1;
            if digits[i] == b'9' {
                digits[i] = b'0';
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
}

/// %e %f %g for finite non-negative v (Wine's pf_output_fp, on exact digits).
fn fp(out: &mut Vec<u16>, v: f64, f: &mut Spec) {
    if f.prec < 0 {
        f.prec = 6;
    }
    let (mut digits, mut radix_pos) = decimal_digits(v);
    let mut fc = f.format as u8;
    let mut round_pos = f.prec;
    if fc == b'f' || fc == b'F' {
        round_pos = round_pos.saturating_add(radix_pos);
    } else if f.prec == 0 || fc == b'e' || fc == b'E' {
        round_pos += 1;
    }
    round_digits(&mut digits, &mut radix_pos, round_pos);
    let digit = |i: i32| -> u16 {
        if i >= 0 && (i as usize) < digits.len() {
            C(digits[i as usize])
        } else {
            C(b'0')
        }
    };
    let mut trim_tail = false;
    if fc == b'g' || fc == b'G' {
        trim_tail = true;
        if radix_pos >= -3 && radix_pos <= f.prec {
            fc -= 1;
            if f.prec == 0 {
                f.prec += 1;
            }
            f.prec -= radix_pos;
        } else {
            fc -= 2;
            if f.prec > 0 {
                f.prec -= 1;
            }
        }
        f.format = C(fc);
    }
    let is_f = fc == b'f' || fc == b'F';
    // The first fraction digit's index in `digits`.
    let frac_start = if is_f { radix_pos } else { 1 };
    if trim_tail && !f.alt {
        while f.prec > 0 && digit(frac_start + f.prec - 1) == C(b'0') {
            f.prec -= 1;
        }
    }
    let mut len = f.prec;
    if f.prec != 0 || f.alt {
        len += 1;
    }
    let exp = radix_pos - 1;
    let with_exp = !trim_tail || exp != 0;
    if is_f {
        len += radix_pos.max(1);
    } else if with_exp {
        len += 3 + 3;
    } else {
        len += 1;
    }
    fill(out, len, f, true);
    if is_f {
        if radix_pos <= 0 {
            out.push(C(b'0'));
        }
        for i in 0..radix_pos.max(0) {
            out.push(digit(i));
        }
    } else {
        out.push(digit(0));
    }
    if f.prec != 0 || f.alt {
        out.push(C(b'.'));
    }
    for i in 0..f.prec.max(0) {
        out.push(digit(frac_start + i));
    }
    if !is_f && with_exp {
        out.push(C(fc));
        out.push(C(if exp < 0 { b'-' } else { b'+' }));
        out.extend(format!("{:03}", exp.unsigned_abs()).bytes().map(C));
    }
    fill(out, len, f, false);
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

/// Format to a stream: printf, fprintf and the wide forms (whose text the narrow stream
/// gets as bytes). Returns the count of characters.
fn print_file(ctx: &mut Context, file: FileOut, fmt: u32, mut args: Args, wide: bool) -> i32 {
    let fmt = read_fmt(ctx, fmt, wide);
    let units = match format(ctx, &fmt, &mut args, wide) {
        Ok(units) => units,
        Err(Unrepresentable) => return -1,
    };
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

#[win32_derive::dllexport(cdecl)]
pub fn _snprintf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (buf, count, fmt) = (a.ptr(ctx), a.ptr(ctx), a.ptr(ctx));
    print_buffer(ctx, buf, Some(count), fmt, a, false)
}

#[win32_derive::dllexport(cdecl)]
pub fn _vsnprintf(ctx: &mut Context, buf: u32, count: u32, fmt: u32, va: u32) -> i32 {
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

#[win32_derive::dllexport(cdecl)]
pub fn swprintf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (buf, fmt) = (a.ptr(ctx), a.ptr(ctx));
    print_buffer(ctx, buf, None, fmt, a, true)
}

#[win32_derive::dllexport(cdecl)]
pub fn _snwprintf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (buf, count, fmt) = (a.ptr(ctx), a.ptr(ctx), a.ptr(ctx));
    print_buffer(ctx, buf, Some(count), fmt, a, true)
}

#[win32_derive::dllexport(cdecl)]
pub fn _vsnwprintf(ctx: &mut Context, buf: u32, count: u32, fmt: u32, va: u32) -> i32 {
    print_buffer(ctx, buf, Some(count), fmt, Args::va_list(ctx, va), true)
}
