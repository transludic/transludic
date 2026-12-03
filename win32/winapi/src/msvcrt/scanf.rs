//! sscanf: a port of Wine's scanf.h (msvcrt flavour) over a string. Floats go through the
//! same parser as strtod.

use runtime::Context;

use super::printf::Args;
use super::string::{is_space, parse_float};

/// The digit value of `c` in `base` (Wine's char2digit), or None.
fn digit(c: u8, base: u32) -> Option<u32> {
    (c as char).to_digit(36).filter(|&d| d < base)
}

/// Scan `input` (its terminator is the end) by `fmt`, storing through the pointers in `args`.
/// Returns the count of fields stored, or -1 if the input ends before the first.
fn scan(ctx: &mut Context, input: &[u8], fmt: &[u8], args: &mut Args) -> i32 {
    let ptr64 = ctx.cpu.long_mode;
    let at = |i: usize| input.get(i).copied().unwrap_or(0);
    let f = |i: usize| fmt.get(i).copied().unwrap_or(0);
    // `pos` indexes the current character `nch` (0 = end of input).
    let mut pos = 0;
    let mut rd = 0;
    if at(0) == 0 {
        return -1;
    }
    let mut p = 0;
    while f(p) != 0 {
        if is_space(f(p)) {
            while at(pos) != 0 && is_space(at(pos)) {
                pos += 1;
            }
            p += 1;
            continue;
        }
        if f(p) != b'%' {
            if at(pos) == f(p) {
                pos += 1;
                p += 1;
                continue;
            }
            break;
        }
        p += 1;
        let mut suppress = f(p) == b'*';
        if suppress {
            p += 1;
        }
        let (mut width, mut h, mut l, mut big_l, mut w, mut i64x) =
            (0i32, 0, false, false, false, false);
        loop {
            while f(p).is_ascii_digit() {
                width = width.wrapping_mul(10).wrapping_add((f(p) - b'0') as i32);
                p += 1;
            }
            match f(p) {
                b'h' => h += 1,
                b'l' => {
                    if f(p + 1) == b'l' {
                        i64x = true;
                        p += 1;
                    }
                    l = true;
                }
                b'j' => i64x = true,
                b'w' => w = true,
                b'L' => big_l = true,
                b'I' if f(p + 1) == b'6' && f(p + 2) == b'4' => {
                    i64x = true;
                    p += 2;
                }
                b'I' if f(p + 1) == b'3' && f(p + 2) == b'2' => p += 2,
                b'I' | b'z' => i64x |= ptr64,
                _ => break,
            }
            p += 1;
        }
        if width == 0 {
            width = -1;
        }
        let take = |width: &mut i32| {
            if *width > 0 {
                *width -= 1;
            }
        };
        let mut st = 0;
        let conv = f(p);
        match conv {
            b'p' | b'P' | b'x' | b'X' | b'o' | b'u' | b'd' | b'i' => {
                let mut base = match conv {
                    b'o' => 8,
                    b'u' | b'd' => 10,
                    b'i' => 0,
                    _ => 16,
                };
                if conv == b'p' || conv == b'P' {
                    i64x |= ptr64;
                }
                let (mut cur, mut negative, mut seen) = (0u64, false, false);
                while at(pos) != 0 && is_space(at(pos)) {
                    pos += 1;
                }
                if at(pos) == b'-' || at(pos) == b'+' {
                    negative = at(pos) == b'-';
                    pos += 1;
                    take(&mut width);
                }
                if width != 0 && at(pos) == b'0' && conv != b'p' && conv != b'P' {
                    pos += 1;
                    take(&mut width);
                    seen = true;
                    if width != 0 && (at(pos) == b'x' || at(pos) == b'X') {
                        if base == 0 {
                            base = 16;
                        }
                        if base == 16 {
                            pos += 1;
                            take(&mut width);
                            seen = false;
                        }
                    } else if base == 0 {
                        base = 8;
                    }
                }
                if base == 0 {
                    base = 10;
                }
                while width != 0 && at(pos) == b'0' {
                    pos += 1;
                    take(&mut width);
                    seen = true;
                }
                while width != 0 && at(pos) != 0 {
                    let Some(d) = digit(at(pos), base) else { break };
                    cur = cur.wrapping_mul(base as u64).wrapping_add(d as u64);
                    pos += 1;
                    take(&mut width);
                    seen = true;
                }
                if !seen {
                    break;
                }
                st = 1;
                if !suppress {
                    let v = if negative { cur.wrapping_neg() } else { cur };
                    let dst = args.ptr(ctx);
                    if i64x {
                        ctx.memory.write::<u64>(dst, v);
                    } else if l {
                        ctx.memory.write::<u32>(dst, v as u32);
                    } else if h == 1 {
                        ctx.memory.write::<u16>(dst, v as u16);
                    } else {
                        ctx.memory.write::<u32>(dst, v as u32);
                    }
                }
            }
            b'e' | b'E' | b'f' | b'g' | b'G' => {
                while at(pos) != 0 && is_space(at(pos)) {
                    pos += 1;
                }
                if at(pos) == 0 {
                    break;
                }
                let end = input[pos..]
                    .iter()
                    .position(|&c| c == 0)
                    .map_or(input.len(), |n| pos + n);
                let end = if width > 0 {
                    end.min(pos + width as usize)
                } else {
                    end
                };
                let (v, used, _) = parse_float(&input[pos..end]);
                if used == 0 {
                    break;
                }
                pos += used;
                st = 1;
                if !suppress {
                    let dst = args.ptr(ctx);
                    if l || big_l {
                        ctx.memory.write::<u64>(dst, v.to_bits());
                    } else {
                        ctx.memory.write::<u32>(dst, (v as f32).to_bits());
                    }
                }
            }
            b's' | b'S' => {
                // s: narrow unless l/w; S: wide unless h.
                let wide = w || l || (conv == b'S' && h == 0);
                let dst = if suppress { 0 } else { args.ptr(ctx) };
                let mut out = dst;
                while at(pos) != 0 && is_space(at(pos)) {
                    pos += 1;
                }
                while width != 0 && at(pos) != 0 && !is_space(at(pos)) {
                    if !suppress {
                        out = store_char(ctx, out, at(pos), wide);
                    }
                    st += 1;
                    pos += 1;
                    take(&mut width);
                }
                if at(pos) == 0 && rd == 0 && st == 0 {
                    return -1;
                }
                if st != 0 && !suppress {
                    store_char(ctx, out, 0, wide);
                }
            }
            b'c' | b'C' => {
                let wide = w || l || (conv == b'C' && h == 0);
                let mut out = if suppress { 0 } else { args.ptr(ctx) };
                if width == -1 {
                    width = 1;
                }
                while width != 0 && at(pos) != 0 {
                    if !suppress {
                        out = store_char(ctx, out, at(pos), wide);
                    }
                    st += 1;
                    width -= 1;
                    pos += 1;
                }
            }
            b'n' => {
                if !suppress {
                    let dst = args.ptr(ctx);
                    ctx.memory.write::<i32>(dst, pos as i32);
                }
                // %n stores without counting as a field.
                suppress = true;
                st = 1;
            }
            b'[' => {
                let dst = if suppress { 0 } else { args.ptr(ctx) };
                let mut out = dst;
                let mut set = [false; 256];
                p += 1;
                let invert = f(p) == b'^';
                if invert {
                    p += 1;
                }
                if f(p) == b']' {
                    set[b']' as usize] = true;
                    p += 1;
                }
                while f(p) != 0 && f(p) != b']' {
                    if f(p + 1) == b'-' && f(p + 2) != 0 && f(p + 2) != b']' {
                        let (a, b) = (f(p).min(f(p + 2)), f(p).max(f(p + 2)));
                        for c in a..=b {
                            set[c as usize] = true;
                        }
                        p += 2;
                    } else {
                        set[f(p) as usize] = true;
                    }
                    p += 1;
                }
                while width != 0 && at(pos) != 0 {
                    if set[at(pos) as usize] == invert {
                        break;
                    }
                    if !suppress {
                        out = store_char(ctx, out, at(pos), false);
                    }
                    st += 1;
                    pos += 1;
                    take(&mut width);
                }
                if !suppress {
                    store_char(ctx, out, 0, false);
                }
            }
            // Anything else (%% too) must match the input, after blanks.
            c => {
                while at(pos) != 0 && is_space(at(pos)) {
                    pos += 1;
                }
                if at(pos) == c {
                    suppress = true;
                    st = 1;
                    pos += 1;
                }
            }
        }
        if st != 0 && !suppress {
            rd += 1;
        } else if st == 0 {
            break;
        }
        p += 1;
    }
    rd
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

#[win32_derive::dllexport(cdecl)]
pub fn sscanf(ctx: &mut Context) -> i32 {
    let mut a = Args::stack(ctx, 0);
    let (input, fmt) = (a.ptr(ctx), a.ptr(ctx));
    let input = ctx.memory.read_cstr(input).to_vec();
    let fmt = ctx.memory.read_cstr(fmt).to_vec();
    scan(ctx, &input, &fmt, &mut a)
}
