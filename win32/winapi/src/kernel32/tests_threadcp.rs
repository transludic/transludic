//! The thread locale and CP_THREAD_ACP (issue 1612): SetThreadLocale/GetThreadLocale, the code
//! page CP_THREAD_ACP names after SetThreadLocale (GetCPInfoExA/W, GetCPInfo, IsDBCSLeadByteEx,
//! the conversions), the CPINFOEX of code pages 1251, 932 and 936, and code page 1251's tables.
//! Expected values are the lines deusex-web's tools/wineprobe/codepage_thread.c printed under
//! Wine 12 (testdata/codepage_thread.wine.txt): each case prints its line the way the probe does
//! and looks for it there. Code pages 932 and 936 carry their headers only: their double-byte
//! conversions check the faked mark instead. kernel32.dll's codepage.c test_threadcp (1155, 1178)
//! is what found it.

use runtime::Context;

use super::*;
use crate::test_util::context;

const PROBE: &str = include_str!("testdata/codepage_thread.wine.txt");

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

fn faked(kind: &str, area: &str, prefix: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|&(k, a, what, n)| k == kind && a == area && what.starts_with(prefix) && n >= 1)
}

const EXA: u32 = 0x2000;
const EXW: u32 = 0x3000;
const CPI: u32 = 0x4000;
const BUF: u32 = 0x5000;
const SRC: u32 = 0x5800;

fn hex(ctx: &Context, at: u32, n: u32) -> String {
    (0..n)
        .map(|i| format!("{:02x}", ctx.memory.read::<u8>(at + i)))
        .collect()
}

fn put_wide(s: &[u16]) -> String {
    s.iter()
        .take_while(|&&c| c != 0)
        .map(|&c| {
            if c < 0x80 {
                (c as u8 as char).to_string()
            } else {
                format!("\\u{c:04x}")
            }
        })
        .collect()
}

/// The probe's put_cpinfoex.
fn cpinfoex_line(ctx: &mut Context, what: &str, cp: u32) -> String {
    for i in 0..0x200u32 {
        ctx.memory.write::<u8>(EXA + i, 0xcc);
        ctx.memory.write::<u8>(EXW + i, 0xcc);
        ctx.memory.write::<u8>(CPI + i, 0xcc);
    }
    set_last_error(0xdead);
    let ra = GetCPInfoExA(ctx, cp, 0, EXA);
    let ea = GetLastError(ctx);
    set_last_error(0xdead);
    let rw = GetCPInfoExW(ctx, cp, 0, EXW);
    let ew = GetLastError(ctx);
    set_last_error(0xdead);
    let rc = GetCPInfo(ctx, cp, crate::Ptr::new(CPI));
    let ec = GetLastError(ctx);
    let mut s = format!(
        "{what} cp={cp} A={} err={ea} W={} err={ew} GetCPInfo={} err={ec}",
        ra as u32, rw as u32, rc as u32
    );
    if ra {
        let m = &ctx.memory;
        let name_a: String = m.read_cstr(EXA + 24).iter().map(|&b| b as char).collect();
        let name_w: Vec<u16> = (0..260).map(|i| m.read::<u16>(EXW + 24 + 2 * i)).collect();
        s += &format!(
            " CodePage={} Max={} Default={:02x},{:02x} Lead={} UniDefault={:04x} NameA=\"{name_a}\" NameW=\"{}\"",
            m.read::<u32>(EXA + 20),
            m.read::<u32>(EXA),
            m.read::<u8>(EXA + 4),
            m.read::<u8>(EXA + 5),
            hex(ctx, EXA + 6, 12),
            ctx.memory.read::<u16>(EXA + 18),
            put_wide(&name_w),
        );
        s += &format!(
            " CPINFO Max={} Default={:02x},{:02x} Lead={}",
            ctx.memory.read::<u32>(CPI),
            ctx.memory.read::<u8>(CPI + 4),
            ctx.memory.read::<u8>(CPI + 5),
            hex(ctx, CPI + 6, 12),
        );
    }
    s
}

fn write_wide(ctx: &mut Context, at: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, u);
    }
}

fn write_bytes(ctx: &mut Context, at: u32, b: &[u8]) {
    for (i, &c) in b.iter().enumerate() {
        ctx.memory.write::<u8>(at + i as u32, c);
    }
}

/// The probe's per-locale "SetThreadLocale <lcid>=..." line: the set, the locale's ANSI code
/// page, IsDBCSLeadByteEx(CP_THREAD_ACP) and the CP_THREAD_ACP/CP_ACP conversions of "foobar".
fn set_line(ctx: &mut Context, lcid: u32) -> String {
    set_last_error(0xdead);
    let r = SetThreadLocale(ctx, lcid);
    let err = GetLastError(ctx);
    let mut s = format!(
        "SetThreadLocale {lcid:04x}={} err={err} GetThreadLocale={:04x}",
        r as u32,
        GetThreadLocale(ctx)
    );
    ctx.memory.write::<u32>(BUF, 0xdead_beef);
    set_last_error(0xdead);
    let n = GetLocaleInfoA(ctx, lcid, 0x1004 | 0x2000_0000, BUF, 4);
    s += &format!(" ansicp={n},{}", ctx.memory.read::<u32>(BUF));
    s += " lead";
    for b in [0x00u32, 0x81, 0xa0, 0xe0] {
        s += &format!(
            " {b:02x}:{}",
            IsDBCSLeadByteEx(ctx, CP_THREAD_ACP, b) as u32
        );
    }
    write_wide(ctx, SRC, "foobar");
    let wc = WideCharToMultiByte(
        ctx,
        CP_THREAD_ACP,
        0,
        crate::Ptr::new(SRC),
        -1,
        crate::Ptr::new(0),
        0,
        crate::Ptr::new(0),
        crate::Ptr::new(0),
    );
    write_bytes(ctx, BUF, b"foobar\0");
    let mb = MultiByteToWideChar(
        ctx,
        CP_THREAD_ACP,
        0,
        crate::Ptr::new(BUF),
        -1,
        crate::Ptr::new(0),
        0,
    );
    let acp_wc = WideCharToMultiByte(
        ctx,
        CP_ACP,
        0,
        crate::Ptr::new(SRC),
        -1,
        crate::Ptr::new(0),
        0,
        crate::Ptr::new(0),
        crate::Ptr::new(0),
    );
    s + &format!(" WC={wc} MB={mb} ACP_WC={acp_wc}")
}

/// codepage.c test_threadcp's locales: SetThreadLocale takes each, GetLocaleInfoA names its ANSI
/// code page (0 for hi-IN and ka-GE), and CP_THREAD_ACP becomes that code page (UTF-8 for a
/// locale without one, as Wine 12 answers) while CP_ACP stays 1252.
#[test]
fn thread_acp_follows_thread_locale() {
    let mut ctx = context();
    for lcid in [0x439u32, 0x437, 0x409, 0x419, 0x411, 0x804] {
        let line = set_line(&mut ctx, lcid);
        wine(&line);
        let line = cpinfoex_line(&mut ctx, &format!("THREAD_ACP {lcid:04x}"), CP_THREAD_ACP);
        wine(&line);
        let line = cpinfoex_line(&mut ctx, &format!("ACP {lcid:04x}"), CP_ACP);
        wine(&line);
    }
}

/// GetThreadLocale starts at the user default (409) and SetThreadLocale's defaults, neutral
/// languages and invalid LCIDs answer as Wine's (ConvertDefaultLocale, then IsValidLocale).
#[test]
fn set_thread_locale_defaults_and_errors() {
    let mut ctx = context();
    let first = GetThreadLocale(&mut ctx);
    let line = format!(
        "GetThreadLocale first={first:04x} user={:04x} system={:04x} GetACP={} GetOEMCP={}",
        GetUserDefaultLCID(&mut ctx),
        GetSystemDefaultLCID(&mut ctx),
        GetACP(&mut ctx),
        GetOEMCP(&mut ctx)
    );
    wine(&line);
    for lcid in [0x400u32, 0x800, 0, 0x19, 0x11, 0x12345, 0x9999] {
        assert!(SetThreadLocale(&mut ctx, 0x419));
        set_last_error(0xdead);
        let r = SetThreadLocale(&mut ctx, lcid);
        let err = GetLastError(&mut ctx);
        let line = format!(
            "SetThreadLocale {lcid:04x}={} err={err} GetThreadLocale={:04x}",
            r as u32,
            GetThreadLocale(&mut ctx)
        );
        wine(&line);
    }
    // The invariant locale (0x7f) Wine takes; kernel32 doesn't carry its data: refused, marked.
    assert!(!SetThreadLocale(&mut ctx, 0x7f));
    assert!(faked("refuses", "kernel32", "locales:"));
}

/// The thread locale is per thread (Wine: the TEB's CurrentLocale): a thread whose TEB hasn't set
/// one starts at the user default, whatever another thread set.
#[test]
fn thread_locale_lives_in_the_teb() {
    let mut ctx = context();
    ctx.cpu.regs.fs_base = 0x6000;
    assert!(SetThreadLocale(&mut ctx, 0x419));
    assert_eq!(ctx.memory.read::<u32>(0x6000 + 0xc4), 0x419);
    ctx.cpu.regs.fs_base = 0x7000;
    let line = format!(
        "new thread GetThreadLocale={:04x}",
        GetThreadLocale(&mut ctx)
    );
    wine(&line);
    ctx.cpu.regs.fs_base = 0x6000;
    let line = format!(
        "this thread GetThreadLocale={:04x}",
        GetThreadLocale(&mut ctx)
    );
    wine(&line);
}

/// The CPINFOEX of code pages 1251, 932, 936 and 1252 named by number.
#[test]
fn cpinfoex_1251_932_936() {
    let mut ctx = context();
    for cp in [1251u32, 932, 936, 1252] {
        let line = cpinfoex_line(&mut ctx, "CP", cp);
        wine(&line);
    }
}

/// Code page 1251: every high byte's character, and every character above 0x7f that
/// WideCharToMultiByte doesn't write as '?' (its own byte or a best fit).
#[test]
fn cp1251_tables() {
    let mut ctx = context();
    let mut line = String::from("MB1251");
    for b in 0x80u32..0x100 {
        ctx.memory.write::<u8>(BUF, b as u8);
        ctx.memory.write::<u16>(SRC, 0);
        let n = MultiByteToWideChar(
            &mut ctx,
            1251,
            0,
            crate::Ptr::new(BUF),
            1,
            crate::Ptr::new(SRC),
            1,
        );
        line += &format!(" {b:02x}:{n}:{:04x}", ctx.memory.read::<u16>(SRC));
    }
    wine(&line);
    let mut ours = Vec::new();
    for u in 0x80u32..0x10000 {
        ctx.memory.write::<u16>(SRC, u as u16);
        ctx.memory.write::<u8>(BUF, 0);
        let n = WideCharToMultiByte(
            &mut ctx,
            1251,
            0,
            crate::Ptr::new(SRC),
            1,
            crate::Ptr::new(BUF),
            1,
            crate::Ptr::new(0),
            crate::Ptr::new(0),
        );
        let b = ctx.memory.read::<u8>(BUF);
        if n == 1 && b != b'?' {
            ours.push(format!("WC1251 {u:04x} {b:02x}"));
        }
        if n != 1 {
            ours.push(format!("WC1251 {u:04x} n={n}"));
        }
    }
    let theirs: Vec<&str> = PROBE
        .lines()
        .filter(|l| l.starts_with("WC1251 ") && !l.starts_with("WC1251 0101 n="))
        .collect();
    assert_eq!(ours, theirs);
}

/// Code pages 932 and 936 carry their headers, not their double-byte tables: a double-byte
/// character converts to the default character, marked faked (Wine: U+3042 and U+5041).
#[test]
fn dbcs_conversion_is_marked() {
    let mut ctx = context();
    assert!(PROBE.lines().any(|l| l == "MB932 82a0 n=2 3042"));
    write_bytes(&mut ctx, BUF, &[0x82, 0xa0, 0]);
    let n = MultiByteToWideChar(
        &mut ctx,
        932,
        0,
        crate::Ptr::new(BUF),
        -1,
        crate::Ptr::new(SRC),
        4,
    );
    // One character and the NUL, as Wine's count.
    assert_eq!(n, 2);
    assert!(faked(
        "differs",
        "kernel32",
        "MultiByteToWideChar/WideCharToMultiByte: code pages 932 and 936"
    ));
}
