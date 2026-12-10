//! Time (issue 0774): the time zone variables and _tzset, local time under TZ, mktime and
//! _mkgmtime, gmtime's forms, ctime's _s forms, _strdate/_strtime, wcsftime.
//!
//! Expected values are the lines deusex-web's tools/wineprobe/msvcrt_time.c printed: under Wine
//! 12 (probes/msvcrt_time.wine.txt, .msvcr71.wine.txt) and with Microsoft's own DLLs (source
//! native-ms: msvcrt.dll 6.00.8797.0, probes/msvcrt_time.native.txt; msvcr71.dll 7.10.3052.4,
//! .msvcr71.native.txt). See environ_tests::Oracle for which file a line comes from.

use runtime::Context;

use super::environ_tests::Oracle;
use super::tests::{A, B, C, D, E, ctx, errno, put, putw, set_errno0, w};
use super::*;
use crate::test_util::in_own_process;

const WINE: &str = include_str!("probes/msvcrt_time.wine.txt");
const MS600: &str = include_str!("probes/msvcrt_time.native.txt");
const WINE71: &str = include_str!("probes/msvcrt_time.msvcr71.wine.txt");
const MS71: &str = include_str!("probes/msvcrt_time.msvcr71.native.txt");

/// msvcrt.dll: Microsoft's 6.00, then msvcr71's for the 64-bit functions 6.00 lacks; Wine's for
/// the rest, and where Microsoft's reads past a TZ shorter than three characters (TZ=X, TZ=XY)
/// or past a lone '%' (6.00's wcsftime).
const RT: Oracle = Oracle {
    chain: &[MS600, MS71, WINE],
    keep_last: &["TZ=X:", "TZ=XY:", "wcsftime[10]"],
};

/// msvcr71: Microsoft's 7.10; Wine's where it reads past a short TZ.
const RT71: Oracle = Oracle {
    chain: &[MS71, WINE71],
    keep_last: &["TZ=X:", "TZ=XY:"],
};

/// The times (UTC) the probe shows in local time.
const TIMES: [i32; 26] = [
    0, 15638400, 1120219200, 1143961200, 1143968400, 1162101600, 1162108800, 1173596400,
    1173603600, 1194152400, 1194163200, 1700000000, 0x7fffffff, 1143971999, 1143972000, 1162112399,
    1162112400, 1162115999, 1162116000, 324648000, 325677599, 325677600, 513950400, 545486400,
    341398799, 341398800,
];

/// mktime's cases: year, month, day, hour, minute, second, isdst.
const MK: [[i32; 7]; 43] = [
    [105, 6, 1, 12, 0, 0, -1],
    [105, 6, 1, 12, 0, 0, 0],
    [105, 6, 1, 12, 0, 0, 1],
    [105, 0, 1, 12, 0, 0, -1],
    [105, 0, 1, 12, 0, 0, 1],
    [105, 0, 1, 12, 0, 0, 0],
    [107, 2, 11, 2, 30, 0, -1],
    [107, 10, 4, 1, 30, 0, -1],
    [107, 10, 4, 1, 30, 0, 0],
    [107, 10, 4, 1, 30, 0, 1],
    [106, 3, 2, 2, 30, 0, -1],
    [106, 9, 29, 1, 30, 0, -1],
    [105, 13, 1, 0, 0, 0, -1],
    [105, -1, 1, 0, 0, 0, -1],
    [105, 0, 0, 0, 0, 0, 0],
    [105, 0, 1, 0, 0, -1, 0],
    [105, 0, 1, 25, 61, 61, 0],
    [105, 0, 32, 0, 0, 0, 0],
    [105, 1, 29, 0, 0, 0, 0],
    [104, 1, 29, 0, 0, 0, 0],
    [105, 0, -40, 0, 0, 0, 0],
    [70, 0, 1, 0, 0, 0, 0],
    [69, 11, 31, 23, 0, 0, 0],
    [69, 11, 31, 16, 0, 0, 0],
    [69, 0, 1, 0, 0, 0, 0],
    [138, 0, 19, 3, 14, 7, 0],
    [138, 0, 19, 3, 14, 8, 0],
    [200, 0, 1, 0, 0, 0, 0],
    [1100, 11, 31, 23, 59, 59, 0],
    [1101, 0, 1, 0, 0, 0, 0],
    [70, 24, 1, 0, 0, 0, 0],
    [105, 0, 1, 0, 0, 0, 5],
    [106, 3, 2, 1, 59, 59, -1],
    [106, 3, 2, 2, 0, 0, -1],
    [106, 3, 2, 3, 0, 0, -1],
    [106, 9, 29, 0, 59, 59, -1],
    [106, 9, 29, 1, 0, 0, -1],
    [106, 9, 29, 1, 59, 59, -1],
    [106, 9, 29, 2, 0, 0, -1],
    [80, 3, 15, 12, 0, 0, -1],
    [87, 3, 15, 12, 0, 0, -1],
    [138, 0, 19, 3, 14, 7, -1],
    [69, 11, 31, 23, 0, 0, -1],
];

struct T {
    ctx: Context,
    out: Vec<String>,
}

impl T {
    fn p(&mut self, line: String) {
        self.out.push(line);
    }

    fn i32_at(&self, at: u32) -> i32 {
        self.ctx.memory.read::<i32>(at)
    }

    fn name(&self, at: u32) -> String {
        self.ctx
            .memory
            .read_cstr(at)
            .iter()
            .map(|&b| b as char)
            .collect()
    }

    fn ptm(&mut self, tag: &str, tm: u32) {
        if tm == 0 {
            self.p(format!("{tag}: NULL"));
            return;
        }
        let f: Vec<i32> = (0..9).map(|i| self.i32_at(tm + 4 * i)).collect();
        self.p(format!(
            "{tag}: {} {} {} {} {} {} wday={} yday={} isdst={}",
            f[5], f[4], f[3], f[2], f[1], f[0], f[6], f[7], f[8]
        ));
    }

    fn tzvars(&mut self, tag: &str) {
        let d = __p__daylight(&mut self.ctx);
        let z = __p__timezone(&mut self.ctx);
        let b = __p__dstbias(&mut self.ctx);
        let n = __p__tzname(&mut self.ctx);
        let (n0, n1) = (
            self.ctx.memory.read::<u32>(n),
            self.ctx.memory.read::<u32>(n + 4),
        );
        let (s0, s1) = (self.name(n0), self.name(n1));
        self.p(format!(
            "{tag}: daylight={} timezone={} dstbias={} tzname=\"{s0}\"({}) \"{s1}\"({})",
            self.i32_at(d),
            self.i32_at(z),
            self.i32_at(b),
            self.ctx.memory.read_cstr(n0).len(),
            self.ctx.memory.read_cstr(n1).len()
        ));
    }

    fn set_tz(&mut self, tz: &[u8]) {
        let mut s = b"TZ=".to_vec();
        s.extend_from_slice(tz);
        let at = put(&mut self.ctx, E, &s);
        _putenv(&mut self.ctx, at);
        _tzset(&mut self.ctx);
    }

    fn set_dstbias(&mut self, v: i32) {
        let b = __p__dstbias(&mut self.ctx);
        self.ctx.memory.write::<i32>(b, v);
    }

    fn write_tm(&mut self, at: u32, c: &[i32; 7]) {
        let f = [c[5], c[4], c[3], c[2], c[1], c[0], 9, 999, c[6]];
        for (i, v) in f.iter().enumerate() {
            self.ctx.memory.write::<i32>(at + 4 * i as u32, *v);
        }
    }

    fn hexw(&mut self, tag: &str, at: u32, n: u32) {
        let body: String = (0..n)
            .map(|i| format!("{:04x} ", self.ctx.memory.read::<u16>(at + 2 * i)))
            .collect();
        self.p(format!("{tag}={body}"));
    }
}

fn run(ver: u32, oracle: &Oracle) {
    super::version::set_msvcr_ver(ver);
    let mut t = T {
        ctx: ctx(),
        out: Vec::new(),
    };
    let wine_s = ver == 0 || ver >= 80;

    // initial
    t.tzvars("initial");
    let vars = [
        __p__daylight(&mut t.ctx) == data_export(&mut t.ctx, "_daylight").unwrap_or(0),
        __p__timezone(&mut t.ctx) == data_export(&mut t.ctx, "_timezone").unwrap_or(0),
        __p__dstbias(&mut t.ctx) == data_export(&mut t.ctx, "_dstbias").unwrap_or(0),
        __p__tzname(&mut t.ctx) == data_export(&mut t.ctx, "_tzname").unwrap_or(0),
    ]
    .map(i32::from);
    t.p(format!(
        "accessors: daylight {} timezone {} dstbias {} tzname {}",
        vars[0], vars[1], vars[2], vars[3]
    ));
    if wine_s {
        let (a, b) = (__daylight(&mut t.ctx), __p__daylight(&mut t.ctx));
        t.p(format!(
            "__daylight()==__p__daylight() {}",
            i32::from(a == b)
        ));
        let (a, b) = (__dstbias(&mut t.ctx), __p__dstbias(&mut t.ctx));
        t.p(format!("__dstbias()==__p__dstbias() {}", i32::from(a == b)));
    }

    // _tzset with TZ (the short ones read past the end in every runtime: not run).
    for tz in [
        &b"xxx+1yyy"[..],
        b"xxx+1:3:5zzz",
        b"PST8PDT",
        b"EST5",
        b"GMT0",
        b"ABCD+05DEFG",
        b"XY-1:30:15QRS",
        b"CET-1CEST",
        b"UTC",
        b"ABC",
        b"ABC+",
        b"ABC-0:59",
        b"ABC+25DEF",
        b"ABC 5DEF",
        b"ABC5:99:99D",
        b"ABC-12:30:45LONGNAME",
        b"abc+3a",
        b"ABC+3\xe9xy",
    ] {
        t.set_dstbias(12345);
        t.set_tz(tz);
        let tag: String = std::iter::once("TZ=".to_string())
            .chain(std::iter::once(tz.iter().map(|&b| b as char).collect()))
            .collect();
        t.tzvars(&tag);
    }
    // TZ empty or removed: the system's zone, which sets _dstbias.
    t.set_dstbias(12345);
    t.set_tz(b"");
    let bias = __p__dstbias(&mut t.ctx);
    let touched = t.i32_at(bias) != 12345;
    t.p(format!("TZ empty: dstbias touched {}", i32::from(touched)));
    t.set_tz(b"EST5EDT");
    t.set_dstbias(12345);
    let at = put(&mut t.ctx, E, b"TZ=");
    _putenv(&mut t.ctx, at);
    _tzset(&mut t.ctx);
    let bias = __p__dstbias(&mut t.ctx);
    let touched = t.i32_at(bias) != 12345;
    t.p(format!(
        "TZ removed: dstbias touched {}",
        i32::from(touched)
    ));
    t.set_tz(b"PST8PDT");
    let n = __p__tzname(&mut t.ctx);
    let n0 = t.ctx.memory.read::<u32>(n);
    t.set_tz(b"EST5EDT");
    let names = __p__tzname(&mut t.ctx);
    let kept = t.ctx.memory.read::<u32>(names) == n0;
    t.p(format!(
        "tzname[0] buffer kept across _tzset {}",
        i32::from(kept)
    ));

    // localtime under each TZ
    for z in [
        "PST8PDT",
        "EST5EDT",
        "EST5",
        "xxx+1yyy",
        "CET-1CEST",
        "GMT0BST",
    ] {
        t.set_dstbias(-3600);
        t.set_tz(z.as_bytes());
        t.tzvars(z);
        for v in TIMES {
            t.ctx.memory.write::<i32>(A, v);
            let tm = localtime(&mut t.ctx, A);
            t.ptm(&format!("{z} localtime({v})"), tm);
        }
    }
    t.set_tz(b"EST5EDT");
    t.set_dstbias(-1800);
    t.ctx.memory.write::<i32>(A, 1120219200);
    let tm = localtime(&mut t.ctx, A);
    t.ptm("EST5EDT dstbias -1800 localtime(2005-07-01 12:00)", tm);
    t.write_tm(B, &[105, 6, 1, 12, 0, 0, -1]);
    let r = mktime(&mut t.ctx, B);
    t.p(format!(
        "EST5EDT dstbias -1800 mktime(2005-07-01 12:00, isdst -1)={r}"
    ));
    t.set_dstbias(-3600);

    // mktime
    for z in ["PST8PDT", "EST5", "GMT0"] {
        t.set_tz(z.as_bytes());
        for c in MK {
            let tag = format!(
                "{z} mktime({}-{}-{} {}:{}:{} isdst {})",
                c[0], c[1], c[2], c[3], c[4], c[5], c[6]
            );
            t.write_tm(B, &c);
            set_errno0(&mut t.ctx);
            let r = mktime(&mut t.ctx, B);
            let e = errno(&mut t.ctx);
            t.p(format!("{tag}={r} errno={e}"));
            t.ptm(&tag, B);
            t.write_tm(B, &c);
            set_errno0(&mut t.ctx);
            let r = _mktime64(&mut t.ctx, B);
            let e = errno(&mut t.ctx);
            t.p(format!("{tag} _mktime64={r} errno={e}"));
        }
    }
    // _mkgmtime (msvcrt.dll and msvcr80+)
    if wine_s {
        for c in MK {
            let tag = format!(
                "_mkgmtime({}-{}-{} {}:{}:{} isdst {})",
                c[0], c[1], c[2], c[3], c[4], c[5], c[6]
            );
            t.set_tz(b"PST8PDT");
            if ver == 0 {
                t.write_tm(B, &c);
                set_errno0(&mut t.ctx);
                let r = _mkgmtime(&mut t.ctx, B);
                let e = errno(&mut t.ctx);
                t.p(format!("{tag}={r} errno={e}"));
                t.ptm(&tag, B);
            }
            t.write_tm(B, &c);
            set_errno0(&mut t.ctx);
            let r = _mkgmtime32(&mut t.ctx, B);
            let e = errno(&mut t.ctx);
            t.p(format!("{tag} _mkgmtime32={r} errno={e}"));
            t.write_tm(B, &c);
            set_errno0(&mut t.ctx);
            let r = _mkgmtime64(&mut t.ctx, B);
            let e = errno(&mut t.ctx);
            t.p(format!("{tag} _mkgmtime64={r} errno={e}"));
        }
    }

    // localtime's edges
    t.set_tz(b"PST8PDT");
    t.ctx.memory.write::<i32>(A, -1);
    set_errno0(&mut t.ctx);
    let r = localtime(&mut t.ctx, A);
    let e = errno(&mut t.ctx);
    t.p(format!(
        "localtime(-1)={} errno={e}",
        if r == 0 { "NULL" } else { "tm" }
    ));
    for v in [3600, 28799] {
        t.ctx.memory.write::<i32>(A, v);
        let tm = localtime(&mut t.ctx, A);
        t.ptm(&format!("localtime({v})"), tm);
    }
    for v in [-1i64, 0, 32535215999, 32535244799, 32535244800, 0x80000000] {
        t.ctx.memory.write::<i64>(A, v);
        set_errno0(&mut t.ctx);
        let r = _localtime64(&mut t.ctx, A);
        let e = errno(&mut t.ctx);
        let tag = format!("_localtime64({v})");
        t.p(format!("{tag} errno={e}"));
        t.ptm(&tag, r);
    }
    if wine_s {
        localtime_s_cases(&mut t);
    }

    // gmtime
    for v in [0, -1, 0x7fffffff, -43200, -43201, 951782400] {
        t.ctx.memory.write::<i32>(A, v);
        set_errno0(&mut t.ctx);
        let r = gmtime(&mut t.ctx, A);
        let e = errno(&mut t.ctx);
        t.p(format!("gmtime({v}) errno={e}"));
        t.ptm(&format!("gmtime({v})"), r);
        let tm: Vec<i32> = (0..9)
            .map(|i| if r == 0 { 0 } else { t.i32_at(r + 4 * i) })
            .collect();
        if !wine_s {
            continue;
        }
        set_errno0(&mut t.ctx);
        let r32 = _gmtime32(&mut t.ctx, A);
        let e32 = errno(&mut t.ctx);
        if ver == 0 {
            // msvcrt.dll's _gmtime32 is its gmtime (Wine's spec maps one onto the other), which
            // follows Microsoft's 6.00; Wine's lines for _gmtime32 are its own gmtime's.
            let tm32: Vec<i32> = (0..9)
                .map(|i| if r32 == 0 { 0 } else { t.i32_at(r32 + 4 * i) })
                .collect();
            assert_eq!(
                (r32 == 0, e32, tm32),
                (r == 0, e, tm),
                "_gmtime32({v}) as gmtime"
            );
            continue;
        }
        t.p(format!("_gmtime32({v}) errno={e32}"));
        t.ptm(&format!("_gmtime32({v})"), r32);
    }
    if wine_s {
        set_errno0(&mut t.ctx);
        let r = _gmtime32(&mut t.ctx, 0);
        let e = errno(&mut t.ctx);
        t.p(format!(
            "_gmtime32(NULL)={} errno={e}",
            if r == 0 { "NULL" } else { "tm" }
        ));
    }
    for v in [-43200i64, -43201, 32535215999, 32535244799, 32535244800] {
        t.ctx.memory.write::<i64>(A, v);
        set_errno0(&mut t.ctx);
        let r = _gmtime64(&mut t.ctx, A);
        let e = errno(&mut t.ctx);
        t.p(format!("_gmtime64({v}) errno={e}"));
        t.ptm(&format!("_gmtime64({v})"), r);
    }
    if wine_s {
        gmtime_s_cases(&mut t);
    }

    // ctime
    t.set_tz(b"PST8PDT");
    t.ctx.memory.write::<i32>(A, 1120219200);
    let r = ctime(&mut t.ctx, A);
    let s = String::from_utf8_lossy(t.ctx.memory.read_cstr(r)).into_owned();
    t.p(format!("ctime(2005-07-01)={}", s.trim_end_matches('\n')));
    t.ctx.memory.write::<i32>(A, -1);
    set_errno0(&mut t.ctx);
    let r = ctime(&mut t.ctx, A);
    let e = errno(&mut t.ctx);
    t.p(format!("ctime(-1)=NULL errno={e}"));
    assert_eq!(r, 0);
    if wine_s {
        ctime_s_cases(&mut t);
        strdate_s_cases(&mut t);
    }
    // _strdate / _strtime: the shape
    let r = _strdate(&mut t.ctx, C);
    let b = t.ctx.memory.read_cstr(C).to_vec();
    t.p(format!(
        "_strdate: ret==buf {} len={} slashes {} {}",
        i32::from(r == C),
        b.len(),
        i32::from(b[2] == b'/'),
        i32::from(b[5] == b'/')
    ));
    let r = _strtime(&mut t.ctx, C);
    let b = t.ctx.memory.read_cstr(C).to_vec();
    t.p(format!(
        "_strtime: ret==buf {} len={} colons {} {}",
        i32::from(r == C),
        b.len(),
        i32::from(b[2] == b':'),
        i32::from(b[5] == b':')
    ));

    wcsftime_cases(&mut t);

    for line in &t.out {
        oracle.check(line);
    }
}

fn localtime_s_cases(t: &mut T) {
    let c = &mut t.ctx;
    let mut lines = Vec::new();
    let tm_line = |c: &Context, tag: &str| {
        let f: Vec<i32> = (0..9).map(|i| c.memory.read::<i32>(B + 4 * i)).collect();
        format!(
            "{tag}: {} {} {} {} {} {} wday={} yday={} isdst={}",
            f[5], f[4], f[3], f[2], f[1], f[0], f[6], f[7], f[8]
        )
    };
    let fill = |c: &mut Context| c.memory[B..][..36].fill(0x55);
    c.memory.write::<i32>(A, 1120219200);
    set_errno0(c);
    let r = _localtime32_s(c, B, A);
    let e = errno(c);
    lines.push(format!("_localtime32_s(ok)={r} errno={e}"));
    lines.push(tm_line(c, "_localtime32_s(ok)"));
    c.memory.write::<i32>(A, -1);
    fill(c);
    set_errno0(c);
    let r = _localtime32_s(c, B, A);
    let e = errno(c);
    lines.push(format!("_localtime32_s(-1)={r} errno={e}"));
    lines.push(tm_line(c, "_localtime32_s(-1)"));
    fill(c);
    set_errno0(c);
    let r = _localtime32_s(c, B, 0);
    let e = errno(c);
    lines.push(format!("_localtime32_s(NULL secs)={r} errno={e}"));
    lines.push(tm_line(c, "_localtime32_s(NULL secs)"));
    c.memory.write::<i32>(A, 1120219200);
    set_errno0(c);
    let r = _localtime32_s(c, 0, A);
    let e = errno(c);
    lines.push(format!("_localtime32_s(NULL tm)={r} errno={e}"));

    c.memory.write::<i64>(A, 1120219200);
    set_errno0(c);
    let r = _localtime64_s(c, B, A);
    let e = errno(c);
    lines.push(format!("_localtime64_s(ok)={r} errno={e}"));
    lines.push(tm_line(c, "_localtime64_s(ok)"));
    c.memory.write::<i64>(A, -1);
    fill(c);
    set_errno0(c);
    let r = _localtime64_s(c, B, A);
    let e = errno(c);
    lines.push(format!("_localtime64_s(-1)={r} errno={e}"));
    lines.push(tm_line(c, "_localtime64_s(-1)"));
    c.memory.write::<i64>(A, 32535244800);
    set_errno0(c);
    let r = _localtime64_s(c, B, A);
    let e = errno(c);
    lines.push(format!("_localtime64_s(max+1)={r} errno={e}"));
    c.memory.write::<i64>(A, 32535244799);
    set_errno0(c);
    let r = _localtime64_s(c, B, A);
    let e = errno(c);
    lines.push(format!("_localtime64_s(max)={r} errno={e}"));
    lines.push(tm_line(c, "_localtime64_s(max)"));
    c.memory.write::<i64>(A, 1120219200);
    set_errno0(c);
    let r = _localtime64_s(c, 0, A);
    let e = errno(c);
    lines.push(format!("_localtime64_s(NULL tm)={r} errno={e}"));
    fill(c);
    set_errno0(c);
    let r = _localtime64_s(c, B, 0);
    let e = errno(c);
    lines.push(format!("_localtime64_s(NULL secs)={r} errno={e}"));
    lines.push(tm_line(c, "_localtime64_s(NULL secs)"));
    for l in lines {
        t.p(l);
    }
}

fn gmtime_s_cases(t: &mut T) {
    let mut lines = Vec::new();
    let c = &mut t.ctx;
    let tm_line = |c: &Context, tag: &str| {
        let f: Vec<i32> = (0..9).map(|i| c.memory.read::<i32>(B + 4 * i)).collect();
        format!(
            "{tag}: {} {} {} {} {} {} wday={} yday={} isdst={}",
            f[5], f[4], f[3], f[2], f[1], f[0], f[6], f[7], f[8]
        )
    };
    c.memory.write::<i32>(A, 951782400);
    set_errno0(c);
    let r = _gmtime32_s(c, B, A);
    let e = errno(c);
    lines.push(format!("_gmtime32_s(ok)={r} errno={e}"));
    lines.push(tm_line(c, "_gmtime32_s(ok)"));
    c.memory.write::<i32>(A, -1);
    c.memory[B..][..36].fill(0x55);
    set_errno0(c);
    let r = _gmtime32_s(c, B, A);
    let e = errno(c);
    lines.push(format!("_gmtime32_s(-1)={r} errno={e}"));
    lines.push(tm_line(c, "_gmtime32_s(-1)"));
    c.memory[B..][..36].fill(0x55);
    set_errno0(c);
    let r = _gmtime32_s(c, B, 0);
    let e = errno(c);
    lines.push(format!("_gmtime32_s(NULL secs)={r} errno={e}"));
    lines.push(tm_line(c, "_gmtime32_s(NULL secs)"));
    c.memory.write::<i32>(A, 951782400);
    set_errno0(c);
    let r = _gmtime32_s(c, 0, A);
    let e = errno(c);
    lines.push(format!("_gmtime32_s(NULL tm)={r} errno={e}"));
    for v in [951782400i64, -43200, -43201, 32535244799, 32535244800] {
        c.memory.write::<i64>(A, v);
        c.memory[B..][..36].fill(0x55);
        set_errno0(c);
        let r = _gmtime64_s(c, B, A);
        let e = errno(c);
        let tag = format!("_gmtime64_s({v})");
        lines.push(format!("{tag}={r} errno={e}"));
        lines.push(tm_line(c, &tag));
    }
    c.memory.write::<i64>(A, 951782400);
    set_errno0(c);
    let r = _gmtime64_s(c, 0, A);
    let e = errno(c);
    lines.push(format!("_gmtime64_s(NULL tm)={r} errno={e}"));
    for l in lines {
        t.p(l);
    }
}

fn ctime_s_cases(t: &mut T) {
    let mut lines = Vec::new();
    let c = &mut t.ctx;
    let out = C;
    let text = |c: &Context| String::from_utf8_lossy(c.memory.read_cstr(out)).into_owned();
    let x = |c: &mut Context| c.memory[out..][..32].fill(b'x');
    c.memory.write::<i32>(A, 1120219200);
    set_errno0(c);
    let r = _ctime32_s(c, out, 26, A);
    let e = errno(c);
    lines.push(format!(
        "_ctime32_s(ok)={r} errno={e} {}",
        text(c).trim_end_matches('\n')
    ));
    for (tag, v, len, null_time) in [
        ("_ctime32_s(-1)", -1, 26, false),
        ("_ctime32_s(len 25)", 1120219200, 25, false),
        ("_ctime32_s(NULL time)", 0, 26, true),
    ] {
        c.memory.write::<i32>(A, v);
        x(c);
        set_errno0(c);
        let r = _ctime32_s(c, out, len, if null_time { 0 } else { A });
        let e = errno(c);
        lines.push(format!(
            "{tag}={r} errno={e} out[0]={:02x}",
            c.memory.read::<u8>(out)
        ));
    }
    c.memory.write::<i32>(A, 1120219200);
    set_errno0(c);
    let r = _ctime32_s(c, 0, 26, A);
    let e = errno(c);
    lines.push(format!("_ctime32_s(NULL out)={r} errno={e}"));
    set_errno0(c);
    let r = _ctime32_s(c, out, 0, A);
    let e = errno(c);
    lines.push(format!("_ctime32_s(len 0)={r} errno={e}"));
    c.memory.write::<i64>(A, 1120219200);
    set_errno0(c);
    let r = _ctime64_s(c, out, 26, A);
    let e = errno(c);
    lines.push(format!(
        "_ctime64_s(ok)={r} errno={e} {}",
        text(c).trim_end_matches('\n')
    ));
    for (tag, v, len) in [
        ("_ctime64_s(-1)", -1i64, 26),
        ("_ctime64_s(max+1)", 32535244800, 26),
        ("_ctime64_s(len 25)", 1120219200, 25),
    ] {
        c.memory.write::<i64>(A, v);
        x(c);
        set_errno0(c);
        let r = _ctime64_s(c, out, len, A);
        let e = errno(c);
        lines.push(format!(
            "{tag}={r} errno={e} out[0]={:02x}",
            c.memory.read::<u8>(out)
        ));
    }
    set_errno0(c);
    let r = _ctime64_s(c, out, 26, 0);
    let e = errno(c);
    lines.push(format!(
        "_ctime64_s(NULL time)={r} errno={e} out[0]={:02x}",
        c.memory.read::<u8>(out)
    ));
    for l in lines {
        t.p(l);
    }
}

fn strdate_s_cases(t: &mut T) {
    let mut lines = Vec::new();
    let c = &mut t.ctx;
    let b = C;
    let x = |c: &mut Context| c.memory[b..][..16].fill(b'x');
    for (date, size) in [
        (true, 9u32),
        (true, 8),
        (true, 0),
        (false, 9),
        (false, 1),
        (false, 0),
    ] {
        x(c);
        set_errno0(c);
        let r = if date {
            _strdate_s(c, b, size)
        } else {
            _strtime_s(c, b, size)
        };
        let e = errno(c);
        let f = if date { "_strdate_s" } else { "_strtime_s" };
        let (b0, b1) = (c.memory.read::<u8>(b), c.memory.read::<u8>(b + 1));
        lines.push(match size {
            9 => format!("{f}(9)={r} errno={e} len={}", c.memory.read_cstr(b).len()),
            0 => format!("{f}(0)={r} errno={e} b[0]={b0:02x}"),
            _ => format!("{f}({size})={r} errno={e} b[0]={b0:02x} b[1]={b1:02x}"),
        });
    }
    set_errno0(c);
    let r = _strdate_s(c, 0, 9);
    let e = errno(c);
    lines.push(format!("_strdate_s(NULL)={r} errno={e}"));
    set_errno0(c);
    let r = _strtime_s(c, 0, 0);
    let e = errno(c);
    lines.push(format!("_strtime_s(NULL)={r} errno={e}"));
    for l in lines {
        t.p(l);
    }
}

fn wcsftime_cases(t: &mut T) {
    let tm = A + 256;
    let set_tm = |c: &mut Context, f: [i32; 9]| {
        for (i, v) in f.iter().enumerate() {
            c.memory.write::<i32>(tm + 4 * i as u32, *v);
        }
    };
    let base = [5, 4, 13, 9, 11, 126, 3, 342, 0];
    set_tm(&mut t.ctx, base);
    t.set_tz(b"PST8PDT");
    let fmts = [
        "%Y-%m-%d %H:%M:%S",
        "%a %A %b %B",
        "%c|%x|%X",
        "%#c|%#x",
        "%p %I %j %U %W %w %y",
        "%Z|%z",
        "%%|%n|%t|%e|%D",
        "\u{e9}%Y\u{263a}",
        "",
        "plain",
        "%",
        "%#d %#H %#j",
        "%Ex",
        "%Q",
    ];
    let out = D;
    for (i, f) in fmts.iter().enumerate() {
        let fmt = putw(&mut t.ctx, B, &w(f));
        for k in 0..128 {
            t.ctx.memory.write::<u16>(out + 2 * k, u16::from(b'x'));
        }
        set_errno0(&mut t.ctx);
        let r = wcsftime(&mut t.ctx, out, 128, fmt, tm);
        let e = errno(&mut t.ctx);
        let tag = format!("wcsftime[{i}]");
        t.p(format!("{tag}={r} errno={e}"));
        t.hexw(&tag, out, if r + 1 < 128 { r + 1 } else { 128 });
    }
    let small = |t: &mut T, max: u32, f: &str| -> (u32, i32) {
        let fmt = putw(&mut t.ctx, B, &w(f));
        for k in 0..16 {
            t.ctx.memory.write::<u16>(out + 2 * k, u16::from(b'x'));
        }
        set_errno0(&mut t.ctx);
        let r = wcsftime(&mut t.ctx, out, max, fmt, tm);
        (r, errno(&mut t.ctx))
    };
    let (r, e) = small(t, 4, "%Y-%m");
    t.p(format!("wcsftime(4, %Y-%m)={r} errno={e}"));
    t.hexw("wcsftime small", out, 6);
    let (r, e) = small(t, 5, "%Y");
    t.p(format!("wcsftime(5, %Y)={r} errno={e}"));
    t.hexw("wcsftime fits", out, 6);
    let (r, e) = small(t, 4, "%Y");
    t.p(format!("wcsftime(4, %Y)={r} errno={e}"));
    t.hexw("wcsftime one short", out, 6);
    let (r, e) = small(t, 0, "%Y");
    let o = t.ctx.memory.read::<u16>(out);
    t.p(format!("wcsftime(0, %Y)={r} errno={e} out[0]={o:04x}"));
    let fmt = putw(&mut t.ctx, B, &w("%Y"));
    set_errno0(&mut t.ctx);
    let r = wcsftime(&mut t.ctx, 0, 8, fmt, tm);
    let e = errno(&mut t.ctx);
    t.p(format!("wcsftime(NULL out)={r} errno={e}"));
    let fmt = putw(&mut t.ctx, B, &w("ab"));
    set_errno0(&mut t.ctx);
    let r = wcsftime(&mut t.ctx, out, 8, fmt, 0);
    let e = errno(&mut t.ctx);
    t.p(format!("wcsftime(NULL tm, ab)={r} errno={e}"));
    // %Z with a daylight tm, strftime and wcsftime alike.
    t.set_tz(b"ABCD+05DEFG");
    let mut dst = base;
    dst[8] = 1;
    set_tm(&mut t.ctx, dst);
    let fmt = put(&mut t.ctx, B, b"%Z");
    let ra = strftime(&mut t.ctx, C, 16, fmt, tm);
    let a: String = t
        .ctx
        .memory
        .read_cstr(C)
        .iter()
        .map(|&b| b as char)
        .collect();
    let wfmt = putw(&mut t.ctx, B, &w("%Z"));
    let rw = wcsftime(&mut t.ctx, out, 16, wfmt, tm);
    t.p(format!("%Z isdst: strftime={ra} \"{a}\" wcsftime={rw}"));
    t.hexw(
        "wcsftime %Z isdst",
        out,
        if rw + 1 < 16 { rw + 1 } else { 16 },
    );
}

/// msvcrt.dll: Microsoft's 6.00 (msvcr71's for the 64-bit functions), Wine's for its own
/// exports (see `RT`).
#[test]
fn time_as_msvcrt() {
    in_own_process(concat!(module_path!(), "::time_as_msvcrt"), || run(0, &RT));
}

/// msvcr71: Microsoft's 7.10 (see `RT71`).
#[test]
fn time_as_msvcr71() {
    in_own_process(concat!(module_path!(), "::time_as_msvcr71"), || {
        run(71, &RT71)
    });
}

/// The exports each runtime has: the probe's "export" lines.
#[test]
fn time_exports() {
    for (ver, probe) in [(0, WINE), (71, MS71)] {
        for line in probe.lines().filter_map(|l| l.strip_prefix("export ")) {
            let Some((name, has)) = line.split_once(": ") else {
                continue;
            };
            assert_eq!(
                exported_in(name, ver),
                has == "yes",
                "{name} in runtime {ver}"
            );
        }
    }
}

/// TZ's parts, Microsoft's way and Wine's, where the probe can't show them (a TZ shorter than
/// three characters reads past its end in both: no offset, no daylight name here).
#[test]
fn tz_parse_short() {
    let p = super::tz::parse_tz(b"X", true);
    assert_eq!((p.timezone, p.daylight), (0, 0));
    assert_eq!(p.names, [b"X".to_vec(), Vec::new()]);
    let p = super::tz::parse_tz(b"XY", false);
    assert_eq!(p.names, [b"XY".to_vec(), Vec::new()]);
}

/// _ctime64_s formats into the caller's buffer only: the thread's gmtime/localtime tm and
/// asctime text stay as the program last got them (Wine's _ctime64_s uses a local tm).
#[test]
fn ctime_s_leaves_the_thread_buffers() {
    in_own_process(
        concat!(module_path!(), "::ctime_s_leaves_the_thread_buffers"),
        || {
            super::version::set_msvcr_ver(0);
            let mut c = ctx();
            c.memory.write::<i64>(A, 0);
            let tm = _gmtime64(&mut c, A);
            let before: Vec<i32> = (0..9).map(|i| c.memory.read::<i32>(tm + 4 * i)).collect();
            let text = asctime(&mut c, tm);
            let text_before = c.memory.read_cstr(text).to_vec();
            c.memory.write::<i64>(A, 1_120_219_200);
            assert_eq!(_ctime64_s(&mut c, C, 26, A), 0);
            c.memory.write::<i64>(A, -1);
            assert_eq!(_ctime64_s(&mut c, C, 26, A), EINVAL);
            let after: Vec<i32> = (0..9).map(|i| c.memory.read::<i32>(tm + 4 * i)).collect();
            assert_eq!(after, before);
            assert_eq!(c.memory.read_cstr(text), &text_before[..]);
        },
    );
}

/// wcsftime with a huge max asks the heap for what the format can make, not max * 2.
#[test]
fn wcsftime_huge_max() {
    in_own_process(concat!(module_path!(), "::wcsftime_huge_max"), || {
        super::version::set_msvcr_ver(71);
        let mut c = ctx();
        let tm = A;
        for (i, v) in [5, 4, 13, 9, 11, 126, 3, 342, 0].iter().enumerate() {
            c.memory.write::<i32>(tm + 4 * i as u32, *v);
        }
        let fmt = putw(&mut c, B, &w("%Y"));
        assert_eq!(wcsftime(&mut c, D, 0x4000_0000, fmt, tm), 4);
        assert_eq!(c.memory.read::<u16>(D + 8), 0);
    });
}

/// Wine's gmtime/localtime leave the thread's tm all -1 when the time is out of range (their
/// _s form writes it); Microsoft's runtimes leave it alone.
#[test]
fn wine_gmtime_failure_fills_the_thread_tm() {
    in_own_process(
        concat!(module_path!(), "::wine_gmtime_failure_fills_the_thread_tm"),
        || {
            super::version::set_msvcr_ver(80);
            let mut c = ctx();
            c.memory.write::<i64>(A, 0);
            let tm = _gmtime64(&mut c, A);
            c.memory.write::<i64>(A, -50_000);
            assert_eq!(_gmtime64(&mut c, A), 0);
            let f: Vec<i32> = (0..9).map(|i| c.memory.read::<i32>(tm + 4 * i)).collect();
            assert_eq!(f, vec![-1; 9]);
        },
    );
}

/// A signed minutes or seconds field: strtol (Wine) and atol (Microsoft) take the sign.
#[test]
fn tz_parse_signed_fields() {
    let p = super::tz::parse_tz(b"EST5:-30EDT", false);
    assert_eq!(p.timezone, 5 * 3600 - 30 * 60);
    assert_eq!(p.names, [b"ES".to_vec(), b"ED".to_vec()]);
    let p = super::tz::parse_tz(b"EST5:-30EDT", true);
    assert_eq!(p.timezone, 5 * 3600 - 30 * 60);
}
