//! Locales (issue 0609): GetLocaleInfoA/W for en-US and de-DE, their buffer and flag checks,
//! LocaleNameToLCID, LCIDToLocaleName, IsValidLocale and EnumSystemLocalesA. Expected values are
//! the lines deusex-web's tools/wineprobe/locale_named.c printed under Wine 12
//! (testdata/locale_named.wine.txt); each case prints its line the way the probe does and looks
//! for it there. Where kernel32 carries less than Wine (locales other than en-US/de-DE, the
//! invariant locale, alternate sorts), the test checks the faked mark instead.

use runtime::Context;

use super::*;
use crate::Ptr;
use crate::test_util::{CALLBACK_1, ON_CALLBACK, context};

pub(crate) const PROBE: &str = include_str!("testdata/locale_named.wine.txt");

#[track_caller]
fn wine(line: &str) {
    if PROBE.lines().any(|l| l == line) {
        return;
    }
    let key: String = line.split('=').next().unwrap_or(line).to_string();
    let theirs: Vec<&str> = PROBE.lines().filter(|l| l.starts_with(&key)).collect();
    panic!(
        "we print\n  {line}\nWine printed\n  {}",
        theirs.join("\n  ")
    );
}

const A: u32 = 0x2000;
const W: u32 = 0x3000;
const NUM: u32 = 0x4000;

/// The probe's put_bytes: printable ASCII as is, the rest (and '\\', '|') as \xNN.
fn bytes_text(b: &[u8]) -> String {
    b.iter()
        .take_while(|&&c| c != 0)
        .map(|&c| {
            if (0x20..0x7f).contains(&c) && c != b'\\' && c != b'|' {
                (c as char).to_string()
            } else {
                format!("\\x{c:02x}")
            }
        })
        .collect()
}

/// The probe's put_wide.
fn wide_text(w: &[u16]) -> String {
    w.iter()
        .take_while(|&&c| c != 0)
        .map(|&c| {
            if (0x20..0x7f).contains(&c) && c != u16::from(b'\\') && c != u16::from(b'|') {
                (c as u8 as char).to_string()
            } else {
                format!("\\u{c:04x}")
            }
        })
        .collect()
}

fn read_a(ctx: &Context, at: u32, n: usize) -> Vec<u8> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<u8>(at + i))
        .collect()
}

fn read_w(ctx: &Context, at: u32, n: usize) -> Vec<u16> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<u16>(at + 2 * i))
        .collect()
}

fn clear(ctx: &mut Context) {
    for i in 0..0x600u32 {
        ctx.memory.write::<u8>(A + i, 0);
        ctx.memory.write::<u8>(W + i, 0);
    }
}

/// The probe's info(): GetLocaleInfoA/W into 256-unit buffers, the size query, the number.
fn info_line(ctx: &mut Context, lcid: u32, t: u32) -> String {
    clear(ctx);
    set_last_error(0xdead);
    let ra = GetLocaleInfoA(ctx, lcid, t, A, 256);
    let erra = GetLastError(ctx);
    set_last_error(0xdead);
    let rw = GetLocaleInfoW(ctx, lcid, t, W, 256);
    let errw = GetLastError(ctx);
    if ra == 0 && rw == 0 {
        return format!("GLI {lcid:04x} {t:x} A=0 err={erra} W=0 err={errw}");
    }
    let need = GetLocaleInfoA(ctx, lcid, t, 0, 0);
    let a = if ra != 0 {
        bytes_text(&read_a(ctx, A, 256))
    } else {
        format!("err{erra}")
    };
    let w = wide_text(&read_w(ctx, W, 256));
    set_last_error(0xdead);
    ctx.memory.write::<u32>(NUM, 0xdead_beef);
    let num = if GetLocaleInfoW(ctx, lcid, t | 0x2000_0000, NUM, 2) != 0 {
        format!("num={}", ctx.memory.read::<u32>(NUM))
    } else {
        format!("num=err{}", GetLastError(ctx))
    };
    format!("GLI {lcid:04x} {t:x} A={ra} need={need} \"{a}\" W={rw} \"{w}\" {num}")
}

/// The value of `key=` in the Wine line starting with `prefix`.
fn wine_field(prefix: &str, key: &str) -> String {
    let line = PROBE
        .lines()
        .find(|l| l.starts_with(prefix))
        .unwrap_or_else(|| panic!("no Wine line {prefix}"));
    let at = line
        .find(&format!(" {key}"))
        .unwrap_or_else(|| panic!("no {key} in {line}"));
    line[at + 1 + key.len()..]
        .split(' ')
        .next()
        .unwrap_or("")
        .to_string()
}

fn faked(kind: &str, area: &str, prefix: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|&(k, a, what, n)| k == kind && a == area && what.starts_with(prefix) && n >= 1)
}

/// Every LCTYPE the probe asked of en-US and de-DE, as Wine 12 answered it (LOCALE_FONTSIGNATURE,
/// binary, isn't carried: refused with a faked mark).
#[test]
fn locale_info_by_lctype() {
    let mut ctx = context();
    let mut n = 0;
    for line in PROBE.lines() {
        let mut f = line.split(' ');
        if f.next() != Some("GLI") {
            continue;
        }
        let (Some(lcid), Some(t)) = (f.next(), f.next()) else {
            continue;
        };
        let (Ok(lcid), Ok(t)) = (u32::from_str_radix(lcid, 16), u32::from_str_radix(t, 16)) else {
            continue;
        };
        if !matches!(lcid, 0x409 | 0x407) {
            continue;
        }
        if t & 0xffff == 0x58 {
            set_last_error(0);
            assert_eq!(GetLocaleInfoW(&mut ctx, lcid, t, W, 256), 0);
            assert_eq!(GetLastError(&mut ctx), 1004);
            assert!(faked("refuses", "kernel32", "GetLocaleInfo: an LCTYPE"));
            continue;
        }
        wine(&info_line(&mut ctx, lcid, t));
        n += 1;
    }
    assert!(n > 250, "only {n} LCTYPE lines checked");
}

/// The default and neutral LCIDs, an invalid LCID or LCTYPE, the flag bits Wine ignores.
#[test]
fn locale_info_aliases_and_errors() {
    let mut ctx = context();
    for (lcid, t) in [
        (0x400, 2),
        (0x800, 2),
        (0, 2),
        (0x07, 2),
        (0x09, 2),
        (0x9999, 2),
        (0x409, 0x7777),
        (0x409, 0x4000_0002),
    ] {
        wine(&info_line(&mut ctx, lcid, t));
    }
    // The invariant locale isn't carried: refused, with a faked mark.
    set_last_error(0);
    assert_eq!(GetLocaleInfoW(&mut ctx, 0x7f, 2, W, 256), 0);
    assert_eq!(GetLastError(&mut ctx), 87);
    assert!(faked("refuses", "kernel32", "locales: an LCID"));
}

/// Short buffers, a NULL buffer with a size, LOCALE_RETURN_NUMBER through the A function.
#[test]
fn locale_info_buffers() {
    let mut ctx = context();
    clear(&mut ctx);
    set_last_error(0xdead);
    let r = GetLocaleInfoA(&mut ctx, 0x409, 2, A, 4);
    let e = GetLastError(&mut ctx);
    wine(&format!(
        "GLI small A={r} err={e} buf={}",
        bytes_text(&read_a(&ctx, A, 4))
    ));
    set_last_error(0xdead);
    let r = GetLocaleInfoW(&mut ctx, 0x407, 2, W, 4);
    let e = GetLastError(&mut ctx);
    wine(&format!("GLI small W={r} err={e}"));
    set_last_error(0xdead);
    let r = GetLocaleInfoA(&mut ctx, 0x409, 2, 0, 5);
    let e = GetLastError(&mut ctx);
    wine(&format!("GLI NULL buf size 5 A={r} err={e}"));
    set_last_error(0xdead);
    let r = GetLocaleInfoA(&mut ctx, 0x409, 0x0b | 0x2000_0000, A, 1);
    let e = GetLastError(&mut ctx);
    wine(&format!("GLI num size1 A={r} err={e}"));
    set_last_error(0xdead);
    ctx.memory.write::<u32>(A, u32::from_le_bytes(*b"Engl"));
    let r = GetLocaleInfoA(&mut ctx, 0x409, 0x0b | 0x2000_0000, A, 2);
    let e = GetLastError(&mut ctx);
    wine(&format!(
        "GLI num size2 A={r} err={e} val={}",
        ctx.memory.read::<u32>(A)
    ));
    set_last_error(0xdead);
    let r = GetLocaleInfoA(&mut ctx, 0x409, 0x02 | 0x2000_0000, A, 2);
    let e = GetLastError(&mut ctx);
    wine(&format!("GLI num of string A={r} err={e}"));
}

fn put_w(ctx: &mut Context, at: u32, s: &str) -> Ptr<u16> {
    for (i, u) in s.encode_utf16().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, u);
    }
    Ptr::new(at)
}

/// LocaleNameToLCID and LCIDToLocaleName (the defaults, neutral and unknown ones).
#[test]
fn locale_names() {
    let mut ctx = context();
    for name in ["en-US", "de-DE", "de", "en", "DE-de", "de_DE", "xx-YY", ""] {
        let p = put_w(&mut ctx, W, name);
        set_last_error(0xdead);
        let got = LocaleNameToLCID(&mut ctx, p, 0);
        let err = GetLastError(&mut ctx);
        wine(&format!("LocaleNameToLCID(\"{name}\")={got:x} err={err}"));
    }
    for lcid in [0x409, 0x407, 0x7, 0x9, 0x400, 0x800, 0, 0x9999] {
        clear(&mut ctx);
        set_last_error(0xdead);
        let r = LCIDToLocaleName(&mut ctx, lcid, W, 85, 0);
        let err = GetLastError(&mut ctx);
        let name = wide_text(&read_w(&ctx, W, 85));
        wine(&format!(
            "LCIDToLocaleName({lcid:x})={r} err={err} \"{name}\""
        ));
    }
    wine(&format!(
        "GetUserDefaultLCID={:x} GetSystemDefaultLCID={:x} GetThreadLocale={:x}",
        GetUserDefaultLCID(&mut ctx),
        GetSystemDefaultLCID(&mut ctx),
        GetThreadLocale(&mut ctx)
    ));
}

/// IsValidLocale: Wine's answers for the carried locales, the neutral German and the defaults;
/// c07 and 809 are valid in Wine but not carried, so they're refused with a faked mark.
#[test]
fn valid_locales() {
    let mut ctx = context();
    for (lcid, key) in [
        (0x409, "409="),
        (0x407, "407="),
        (0x7, "7="),
        (0x400, "400="),
        (0x9999, "9999="),
    ] {
        let ours = (IsValidLocale(&mut ctx, lcid, 2) as i32).to_string();
        assert_eq!(
            ours,
            wine_field("IsValidLocale", key),
            "IsValidLocale({lcid:#x})"
        );
    }
    for (lcid, key) in [(0xc07, "c07="), (0x809, "809=")] {
        assert_eq!(wine_field("IsValidLocale", key), "1");
        assert!(!IsValidLocale(&mut ctx, lcid, 2), "{lcid:#x} isn't carried");
    }
    assert!(faked("refuses", "kernel32", "locales: an LCID"));
}

/// EnumSystemLocalesA lists de-DE before en-US as Wine 12 does (Wine lists hundreds more:
/// faked), as "%08x" names, and stops when the callback returns FALSE.
#[test]
fn enum_system_locales() {
    let mut ctx = context();
    let names = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = names.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
            seen.borrow_mut().push(ctx.memory.read_str(args[0]));
            ctx.cpu.regs.eax = 1;
        }))
    });
    assert!(EnumSystemLocalesA(&mut ctx, CALLBACK_1, 2));
    let got = names.borrow().clone();
    // The carried locales in Wine 12's order (the probe's "EnumSystemLocalesA carried" line:
    // each name's place in Wine's enumeration).
    let carried = PROBE
        .lines()
        .find_map(|l| l.strip_prefix("EnumSystemLocalesA carried "))
        .expect("carried line");
    let mut wine_order: Vec<(u32, &str)> = carried
        .split(' ')
        .filter_map(|f| f.split_once('@'))
        .map(|(n, at)| (at.parse().expect("place"), n))
        .collect();
    wine_order.sort();
    let wine_names: Vec<&str> = wine_order.iter().map(|&(_, n)| n).collect();
    assert_eq!(got, wine_names);
    let i407 = got.iter().position(|n| n == "00000407");
    let i409 = got.iter().position(|n| n == "00000409");
    assert_eq!(
        ((i407 < i409) as i32).to_string(),
        wine_field("EnumSystemLocalesA=1", "407before409 ")
    );
    // Wine lists hundreds (count>100 1): only the carried ones here, with a faked mark.
    assert_eq!(wine_field("EnumSystemLocalesA=1", "count>100 "), "1");
    assert!(faked("faked", "kernel32", "EnumSystemLocales:"));
    // A callback returning FALSE stops the enumeration.
    names.borrow_mut().clear();
    let seen = names.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
            seen.borrow_mut().push(ctx.memory.read_str(args[0]));
            ctx.cpu.regs.eax = 0;
        }))
    });
    assert!(EnumSystemLocalesA(&mut ctx, CALLBACK_1, 0));
    assert_eq!(names.borrow().len(), 1);
    ON_CALLBACK.with(|c| *c.borrow_mut() = None);
}

/// A negative length (issue 0746): GetLocaleInfoEx, LCIDToLocaleName and GetUserDefaultLocaleName
/// take it as a buffer too short (ERROR_INSUFFICIENT_BUFFER, nothing written), only 0 asks for the
/// size; GetLocaleInfoW refuses it (ERROR_INVALID_PARAMETER). Expected values:
/// tools/wineprobe/locale_neglen.c under Wine 12 (testdata/locale_neglen.wine.txt).
#[test]
fn negative_lengths() {
    const NEGLEN: &str = include_str!("testdata/locale_neglen.wine.txt");
    let check = |line: String| {
        assert!(
            NEGLEN.lines().any(|l| l == line),
            "we print\n  {line}\nnot in locale_neglen.wine.txt"
        );
    };
    let mut ctx = context();
    put_w(&mut ctx, 0x2800, "en-US");
    let en_us = || Ptr::<u16>::new(0x2800);
    for len in [-1, -100, 0, 1, 6] {
        let buf0 = |ctx: &Context| ctx.memory.read::<u16>(W);
        ctx.memory.write::<u16>(W, u16::from(b'x'));
        set_last_error(0xdead);
        let r = GetLocaleInfoEx(&mut ctx, en_us(), 0x5c, W, len);
        let e = GetLastError(&mut ctx);
        check(format!(
            "GetLocaleInfoEx(en-US, SNAME, len {len})={r} err={e} buf0={}",
            buf0(&ctx)
        ));
        set_last_error(0xdead);
        let r = GetLocaleInfoEx(&mut ctx, en_us(), 0x5 | 0x2000_0000, W, len);
        let e = GetLastError(&mut ctx);
        check(format!(
            "GetLocaleInfoEx(en-US, ICOUNTRY|NUMBER, len {len})={r} err={e}"
        ));
        ctx.memory.write::<u16>(W, u16::from(b'x'));
        set_last_error(0xdead);
        let r = LCIDToLocaleName(&mut ctx, 0x407, W, len, 0);
        let e = GetLastError(&mut ctx);
        check(format!(
            "LCIDToLocaleName(407, len {len})={r} err={e} buf0={}",
            buf0(&ctx)
        ));
        ctx.memory.write::<u16>(W, u16::from(b'x'));
        set_last_error(0xdead);
        let r = GetUserDefaultLocaleName(&mut ctx, W, len);
        let e = GetLastError(&mut ctx);
        check(format!(
            "GetUserDefaultLocaleName(len {len})={r} err={e} buf0={}",
            buf0(&ctx)
        ));
        set_last_error(0xdead);
        let r = GetLocaleInfoW(&mut ctx, 0x409, 0x5c, W, len);
        let e = GetLastError(&mut ctx);
        check(format!("GetLocaleInfoW(409, SNAME, len {len})={r} err={e}"));
    }
    set_last_error(0xdead);
    let r = GetLocaleInfoEx(&mut ctx, Ptr::new(0), 0x5c, W, 85);
    let e = GetLastError(&mut ctx);
    check(format!("GetLocaleInfoEx(NULL, SNAME)={r} err={e}"));
}
