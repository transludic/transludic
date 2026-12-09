//! Batch 7: msvcr71's gap list (_fpclass, _isnan, _getpid, __p___argv, _sys_errlist, _scprintf,
//! vswprintf, _wtof, wcstod, ungetc, ungetwc, fgetwc, fputwc, swscanf, fscanf, _beginthread,
//! _Getdays, _Getmonths, _Gettnames, _Strftime/strftime, msvcr70/71's security error handler).
//! Expected values are the lines deusex-web's tools/wineprobe/msvcrt_batch7.c printed under
//! Wine 12 (probes/msvcrt_batch7.wine.txt). The probe's printf calls evaluate their arguments
//! right to left, so where one reads the stream twice (ftell, getc) the test does getc first.

use runtime::Context;

use super::tests::{A, B, C, D, E, ctx, errno, put, putw, set_errno0, w, wine_in};
use super::*;
use crate::test_util::in_own_process;

const BATCH7: &str = include_str!("probes/msvcrt_batch7.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(BATCH7, line)
}

/// The probe linked against msvcr71 and run with Microsoft's msvcr71.dll 7.10.3052.4 (civ4bts's;
/// source native-ms: the user's rule, 2026-12-08, Microsoft's behaviour first) and under Wine 12.
const BATCH7_MS71: &str = include_str!("probes/msvcrt_batch7.msvcr71.native.txt");
const BATCH7_WINE71: &str = include_str!("probes/msvcrt_batch7.msvcr71.wine.txt");

/// A line Microsoft's msvcr71 printed.
#[track_caller]
fn ms(line: &str) {
    wine_in(BATCH7_MS71, line)
}

/// A line Wine's msvcr71 printed, for a case Theseus keeps Wine's answer on (Microsoft's faults).
#[track_caller]
fn wine71(line: &str) {
    wine_in(BATCH7_WINE71, line)
}

/// A context in a process running as msvcr71 (each test using it runs in its own process).
fn ctx71() -> Context {
    super::version::set_msvcr_ver(71);
    ctx()
}

/// C's %#x: "0" for zero.
fn alt_hex(v: u32) -> String {
    if v == 0 {
        "0".into()
    } else {
        format!("{v:#x}")
    }
}

fn in_temp_dir(name: &str) {
    let dir = std::env::temp_dir().join(format!("crtcov-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
}

/// A cdecl frame for a varargs builtin: [esp] return address, then the arguments.
fn frame(ctx: &mut Context, args: &[u32]) {
    let base = 0x7000;
    ctx.cpu.regs.esp = base;
    ctx.memory.write::<u32>(base, crate::test_util::RET);
    for (i, &a) in args.iter().enumerate() {
        ctx.memory.write::<u32>(base + 4 + 4 * i as u32, a);
    }
}

#[test]
fn fp_classes() {
    in_own_process(concat!(module_path!(), "::fp_classes"), || {
        let mut ctx = ctx71();
        let cases: [(&str, u64); 11] = [
            ("0", 0),
            ("-0", 0x8000_0000_0000_0000),
            ("1", 1f64.to_bits()),
            ("-1", (-1f64).to_bits()),
            ("denorm", 1),
            ("-denorm", 0x8000_0000_0000_0001),
            ("inf", f64::INFINITY.to_bits()),
            ("-inf", f64::NEG_INFINITY.to_bits()),
            ("qnan", 0x7ff8_0000_0000_0000),
            ("snan", 0x7ff0_0000_0000_0001),
            ("-qnan", 0xfff8_0000_0000_0000),
        ];
        for (tag, bits) in cases {
            let d = f64::from_bits(bits);
            ms(&format!(
                "_fpclass({tag})={} _isnan={}",
                alt_hex(_fpclass(&mut ctx, d) as u32),
                _isnan(&mut ctx, d)
            ));
        }
    });
}

#[test]
fn process_and_errlist() {
    in_own_process(concat!(module_path!(), "::process_and_errlist"), || {
        let mut ctx = ctx71();
        let pid = crate::kernel32::GetCurrentProcessId(&mut ctx) as i32;
        ms(&format!(
            "_getpid==GetCurrentProcessId {}",
            (_getpid(&mut ctx) == pid) as i32
        ));
        let argv = data_export(&mut ctx, "__argv").unwrap();
        ms(&format!(
            "*__p___argv==__argv {}",
            (__p___argv(&mut ctx) == argv) as i32
        ));
        let nerr_at = data_export(&mut ctx, "_sys_nerr").unwrap();
        let nerr = ctx.memory.read::<u32>(nerr_at);
        ms(&format!("_sys_nerr={nerr}"));
        let list = data_export(&mut ctx, "_sys_errlist").unwrap();
        for i in 0..=nerr {
            let p = ctx.memory.read::<u32>(list + 4 * i);
            let msg = String::from_utf8_lossy(ctx.memory.read_cstr(p)).into_owned();
            ms(&format!("_sys_errlist[{i}]={msg}"));
            // strerror reads the same table.
            let s = strerror(&mut ctx, i as i32);
            assert_eq!(ctx.memory.read_cstr(s), msg.as_bytes());
        }
    });
}

#[test]
fn printf_and_wcstod() {
    in_own_process(concat!(module_path!(), "::printf_and_wcstod"), || {
        let mut ctx = ctx();
        let fmt = put(&mut ctx, A, b"%d-%s");
        let ab = put(&mut ctx, B, b"ab");
        frame(&mut ctx, &[fmt, 42, ab]);
        wine(&format!("_scprintf={}", _scprintf(&mut ctx)));

        let fmt = putw(&mut ctx, A, &w("%d %s|%c"));
        let xy = putw(&mut ctx, B, &w("xy"));
        for (i, v) in [(-7i32) as u32, xy, 'q' as u32].iter().enumerate() {
            ctx.memory.write::<u32>(C + 4 * i as u32, *v);
        }
        let buf = D;
        let r = vswprintf(&mut ctx, buf, fmt, C);
        let units: String = (0..=r as u32)
            .map(|i| format!("{:04x}.", ctx.memory.read::<u16>(buf + 2 * i)))
            .collect();
        wine(&format!("vswprintf={r} [{units}]"));

        let s = putw(&mut ctx, A, &w(" 1.5e3x"));
        wine(&format!("_wtof={}", _wtof(&mut ctx, s)));
        let s = putw(&mut ctx, A, &w("  -2.25abc"));
        let end = E;
        set_errno0(&mut ctx);
        let d = wcstod(&mut ctx, s, end);
        let used = (ctx.memory.read::<u32>(end) - s) / 2;
        wine(&format!(
            "wcstod(-2.25abc)={d} used={used} errno={}",
            errno(&mut ctx)
        ));
        let cases = ["1e400", "x", "0x10", "inf", "\u{3000}5", ".5", "1e-400"];
        for (i, text) in cases.iter().enumerate() {
            let s = putw(&mut ctx, A, &w(text));
            set_errno0(&mut ctx);
            let d = wcstod(&mut ctx, s, end);
            let used = (ctx.memory.read::<u32>(end) - s) / 2;
            wine(&format!(
                "wcstod[{i}]={:016x} used={used} errno={}",
                d.to_bits(),
                errno(&mut ctx)
            ));
        }
    });
}

#[test]
fn ungetc_and_wide_streams() {
    in_own_process(concat!(module_path!(), "::ungetc_and_wide_streams"), || {
        in_temp_dir("batch7-streams");
        let mut ctx = ctx71();
        let name = put(&mut ctx, A, b"probe7.txt");
        let mode = |ctx: &mut Context, m: &str| put(ctx, B, m.as_bytes());
        std::fs::write("probe7.txt", b"abc").unwrap();
        let r_mode = mode(&mut ctx, "r");
        let f = fopen(&mut ctx, name, r_mode);
        ms(&format!("getc={}", getc(&mut ctx, f)));
        let r = ungetc(&mut ctx, 'Z' as i32, f);
        ms(&format!("ungetc(Z)={r} ftell={}", ftell(&mut ctx, f)));
        ms(&format!("getc after ungetc={}", getc(&mut ctx, f)));
        ms(&format!("getc next={}", getc(&mut ctx, f)));
        ms(&format!("ungetc(EOF)={}", ungetc(&mut ctx, -1, f)));
        ms(&format!("ungetc(0x141)={}", ungetc(&mut ctx, 0x141, f)));
        ms(&format!("getc after 0x141={}", getc(&mut ctx, f)));
        ungetc(&mut ctx, '1' as i32, f);
        let r = ungetc(&mut ctx, '2' as i32, f);
        ms(&format!("ungetc twice second={r}"));
        let (r, i) = (getc(&mut ctx, f), getc(&mut ctx, f));
        ms(&format!("getc getc={r} {i}"));
        while getc(&mut ctx, f) != -1 {}
        ms(&format!("feof={}", (feof(&mut ctx, f) != 0) as i32));
        let r = ungetc(&mut ctx, 'E' as i32, f);
        let g = getc(&mut ctx, f);
        let eof = (feof(&mut ctx, f) != 0) as i32;
        ms(&format!("ungetc at EOF={r} feof={eof} getc={g}"));
        fseek(&mut ctx, f, 0, 0);
        ungetc(&mut ctx, 'S' as i32, f);
        fseek(&mut ctx, f, 0, 0);
        ms(&format!(
            "getc after fseek drops pushback={}",
            getc(&mut ctx, f)
        ));
        fclose(&mut ctx, f);
        let a_mode = mode(&mut ctx, "a");
        let f = fopen(&mut ctx, name, a_mode);
        ms(&format!(
            "ungetc(write-only)={}",
            ungetc(&mut ctx, 'W' as i32, f)
        ));
        fclose(&mut ctx, f);

        std::fs::write("probe7.txt", b"h\xe9AB").unwrap();
        let rt = mode(&mut ctx, "rt");
        let f = fopen(&mut ctx, name, rt);
        let (r, i) = (fgetwc(&mut ctx, f), fgetwc(&mut ctx, f));
        ms(&format!("fgetwc text={} {}", alt_hex(r), alt_hex(i)));
        let r = ungetwc(&mut ctx, 0xe9, f);
        ms(&format!(
            "ungetwc text={} getc={}",
            alt_hex(r),
            alt_hex(getc(&mut ctx, f) as u32)
        ));
        ms(&format!(
            "ungetwc text unmappable={}",
            alt_hex(ungetwc(&mut ctx, 0x4e2d, f))
        ));
        fclose(&mut ctx, f);
        let rb = mode(&mut ctx, "rb");
        let f = fopen(&mut ctx, name, rb);
        ms(&format!("fgetwc binary={}", alt_hex(fgetwc(&mut ctx, f))));
        let r = ungetwc(&mut ctx, 0x4241, f);
        let i = fgetwc(&mut ctx, f);
        ms(&format!(
            "ungetwc binary={} fgetwc={}",
            alt_hex(r),
            alt_hex(i)
        ));
        let (r, i) = (fgetwc(&mut ctx, f), fgetwc(&mut ctx, f));
        ms(&format!(
            "fgetwc binary rest={} eof={}",
            alt_hex(r),
            alt_hex(i)
        ));
        fclose(&mut ctx, f);
        let wt = mode(&mut ctx, "wt");
        let f = fopen(&mut ctx, name, wt);
        let (r, i) = (fputwc(&mut ctx, 0xe9, f), fputwc(&mut ctx, 0x4e2d, f));
        ms(&format!(
            "fputwc text={} unmappable={}",
            alt_hex(r),
            alt_hex(i)
        ));
        fclose(&mut ctx, f);
        let data = std::fs::read("probe7.txt").unwrap();
        ms(&format!(
            "fputwc text wrote={} first={}",
            data.len(),
            alt_hex(data[0] as u32)
        ));
        let wb = mode(&mut ctx, "wb");
        let f = fopen(&mut ctx, name, wb);
        let r = fputwc(&mut ctx, 0x4e2d, f);
        fclose(&mut ctx, f);
        let data = std::fs::read("probe7.txt").unwrap();
        ms(&format!(
            "fputwc binary={} wrote={} bytes={:02x} {:02x}",
            alt_hex(r),
            data.len(),
            data[0],
            data[1]
        ));
    });
}

#[test]
fn swscanf_and_fscanf() {
    in_own_process(concat!(module_path!(), "::swscanf_and_fscanf"), || {
        in_temp_dir("batch7-scanf");
        let mut ctx = ctx71();
        let (pa, pn, pd, ws, ns) = (0x5000u32, 0x5004u32, 0x5008u32, 0x5020u32, 0x5040u32);
        ctx.memory.write::<i32>(pa, -1);
        ctx.memory.write::<i32>(pn, -1);
        let input = putw(&mut ctx, A, &w("  12 ab\u{3000}c\u{4e2d} 3.5x"));
        let fmt = putw(&mut ctx, B, &w("%d %ls %hs%lf%n"));
        frame(&mut ctx, &[input, fmt, pa, ws, ns, pd, pn]);
        let r = swscanf(&mut ctx);
        let wu = |ctx: &Context, i: u32| ctx.memory.read::<u16>(ws + 2 * i);
        ms(&format!(
            "swscanf={r} a={} ws={:04x}.{:04x}.{:04x} ns={:02x}.{:02x} n={} d={}",
            ctx.memory.read::<i32>(pa),
            wu(&ctx, 0),
            wu(&ctx, 1),
            wu(&ctx, 2),
            ctx.memory.read::<u8>(ns),
            ctx.memory.read::<u8>(ns + 1),
            ctx.memory.read::<i32>(pn),
            f64::from_bits(ctx.memory.read::<u64>(pd))
        ));
        let input = putw(&mut ctx, A, &w("7 x"));
        let fmt = putw(&mut ctx, B, &w("%d %d"));
        frame(&mut ctx, &[input, fmt, pa, pn]);
        ms(&format!("swscanf partial={}", swscanf(&mut ctx)));
        let input = putw(&mut ctx, A, &w(""));
        let fmt = putw(&mut ctx, B, &w("%d"));
        frame(&mut ctx, &[input, fmt, pa]);
        ms(&format!("swscanf empty={}", swscanf(&mut ctx)));
        let input = putw(&mut ctx, A, &w("\u{4e2d}\u{4e2e}!"));
        let fmt = putw(&mut ctx, B, &w("%[\u{4e2d}-\u{4e2f}]"));
        frame(&mut ctx, &[input, fmt, ws]);
        let r = swscanf(&mut ctx);
        ms(&format!(
            "swscanf set={r} {:04x}.{:04x}.{:04x}",
            wu(&ctx, 0),
            wu(&ctx, 1),
            wu(&ctx, 2)
        ));
        let input = putw(&mut ctx, A, &w("q"));
        let fmt = putw(&mut ctx, B, &w("%c"));
        frame(&mut ctx, &[input, fmt, ws]);
        let r = swscanf(&mut ctx);
        ms(&format!("swscanf %c={r} {:04x}", wu(&ctx, 0)));

        std::fs::write("probe7.txt", b"  42 word 2.5z -x 9").unwrap();
        let name = put(&mut ctx, C, b"probe7.txt");
        let r_mode = put(&mut ctx, D, b"r");
        let f = fopen(&mut ctx, name, r_mode);
        let fmt = put(&mut ctx, B, b"%d %s %lf");
        frame(&mut ctx, &[f, fmt, pa, ns, pd]);
        let r = fscanf(&mut ctx);
        let next = getc(&mut ctx, f) as u8 as char;
        let pos = ftell(&mut ctx, f);
        ms(&format!(
            "fscanf={r} a={} s={} d={} ftell={pos} next={next}",
            ctx.memory.read::<i32>(pa),
            String::from_utf8_lossy(ctx.memory.read_cstr(ns)),
            f64::from_bits(ctx.memory.read::<u64>(pd)),
        ));
        let fmt = put(&mut ctx, B, b"%d");
        frame(&mut ctx, &[f, fmt, pa]);
        let r = fscanf(&mut ctx);
        let next = getc(&mut ctx, f) as u8 as char;
        ms(&format!(
            "fscanf sign={r} ftell={} next={next}",
            ftell(&mut ctx, f)
        ));
        frame(&mut ctx, &[f, fmt, pa]);
        let r = fscanf(&mut ctx);
        ms(&format!(
            "fscanf last={r} a={} feof={}",
            ctx.memory.read::<i32>(pa),
            (feof(&mut ctx, f) != 0) as i32
        ));
        frame(&mut ctx, &[f, fmt, pa]);
        ms(&format!("fscanf at eof={}", fscanf(&mut ctx)));
        fclose(&mut ctx, f);
    });
}

#[test]
fn threads_and_time_names() {
    in_own_process(concat!(module_path!(), "::threads_and_time_names"), || {
        let mut ctx = ctx();
        set_errno0(&mut ctx);
        let th = _beginthread(&mut ctx, 0, 0, 0);
        wine(&format!(
            "_beginthread(NULL)={} errno={}",
            th as i32,
            errno(&mut ctx)
        ));

        let s = _Getdays(&mut ctx);
        wine(&format!(
            "_Getdays={}",
            String::from_utf8_lossy(ctx.memory.read_cstr(s))
        ));
        free(&mut ctx, s);
        let s = _Getmonths(&mut ctx);
        wine(&format!(
            "_Getmonths={}",
            String::from_utf8_lossy(ctx.memory.read_cstr(s))
        ));
        free(&mut ctx, s);
        let t = _Gettnames(&mut ctx);
        let p = |ctx: &Context, i: u32| ctx.memory.read::<u32>(t + 4 * i);
        let s = |ctx: &Context, i: u32| {
            String::from_utf8_lossy(ctx.memory.read_cstr(p(ctx, i))).into_owned()
        };
        wine(&format!(
            "_Gettnames str[0]={} str[13]={} str[42]={} lcid={} unk={}",
            s(&ctx, 0),
            s(&ctx, 13),
            s(&ctx, 42),
            alt_hex(p(&ctx, 43)),
            p(&ctx, 44)
        ));
        wine(&format!(
            "_Gettnames str inside block {}",
            (p(&ctx, 0) > t && p(&ctx, 42) > p(&ctx, 0)) as i32
        ));
        // Wine: the strings follow the struct (sizeof(__lc_time_data)'s data[]).
        assert_eq!(p(&ctx, 0), t + super::locale::TIME_SIZE);
        free(&mut ctx, t);

        wine(&format!(
            "msvcr71 {} _set_security_error_handler {} __security_error_handler {} msvcrt has {}",
            // msvcr71.dll loads: it is an alias of this runtime with version 71.
            (version::msvcr_ver_of("msvcr71") == 71) as i32,
            exported_in("_set_security_error_handler", 71) as i32,
            exported_in("__security_error_handler", 71) as i32,
            exported_in("__security_error_handler", 0) as i32,
        ));
        assert!(!exported_in("__security_error_handler", 80));
        let first = _set_security_error_handler(&mut ctx, 0x1234);
        let second = _set_security_error_handler(&mut ctx, 0);
        wine(&format!(
            "_set_security_error_handler first={first:08X} second==fn {}",
            (second == 0x1234) as i32
        ));
    });
}

#[test]
fn strftime_c_locale() {
    in_own_process(concat!(module_path!(), "::strftime_c_locale"), || {
        let mut ctx = ctx71();
        // struct tm: sec, min, hour, mday, mon, year, wday, yday, isdst.
        let tm = 0x5000u32;
        let set_tm = |ctx: &mut Context, f: [i32; 9]| {
            for (i, v) in f.iter().enumerate() {
                ctx.memory.write::<i32>(tm + 4 * i as u32, *v);
            }
        };
        let base = [5, 7, 15, 9, 2, 104, 2, 68, 0];
        set_tm(&mut ctx, base);
        let buf = 0x5800u32;
        let fill = |ctx: &mut Context| {
            for i in 0..128 {
                ctx.memory.write::<u8>(buf + i, b'x');
            }
        };
        let text = |ctx: &Context| String::from_utf8_lossy(ctx.memory.read_cstr(buf)).into_owned();
        let fmts = [
            "%a %A %b %B %d %H %I %j %m %M %p %S %U %w %W %y %Y %%",
            "%c|%#c|%x|%#x|%X",
            "%#d|%#j|%#H|%#m|%#y|%#Y|%#U",
            "plain",
            "%Q",
            "%",
            "%#",
        ];
        for (i, f) in fmts.iter().enumerate() {
            fill(&mut ctx);
            set_errno0(&mut ctx);
            let f = put(&mut ctx, A, f.as_bytes());
            let n = strftime(&mut ctx, buf, 128, f, tm);
            let line = format!(
                "strftime[{i}]={n} errno={} [{}]",
                errno(&mut ctx),
                text(&ctx)
            );
            // "%" and "%#" at the end: Microsoft's runtime reads past the format (its line holds
            // the probe's own memory); Theseus keeps Wine's answer.
            if i >= 5 { wine71(&line) } else { ms(&line) }
        }
        let short = |ctx: &mut Context, tag: &str, max: u32, f: &str, tm: u32| {
            fill(ctx);
            set_errno0(ctx);
            let f = put(ctx, A, f.as_bytes());
            let n = strftime(ctx, buf, max, f, tm);
            let line = format!(
                "strftime {tag}={n} errno={} buf0={}",
                errno(ctx),
                ctx.memory.read::<u8>(buf)
            );
            // A month past the table and a NULL tm: Microsoft's runtime reads past the table or
            // faults; Theseus keeps Wine's answer.
            if tag == "bad mon" || tag == "NULL tm" {
                wine71(&line)
            } else {
                ms(&line)
            }
        };
        short(&mut ctx, "small", 5, "%Y-%m", tm);
        short(&mut ctx, "exact", 4, "%Y", tm);
        short(&mut ctx, "literal full", 3, "abc", tm);
        set_tm(&mut ctx, [5, 7, 15, 9, 12, 104, 2, 68, 0]);
        short(&mut ctx, "bad mon", 128, "x%b", tm);
        short(&mut ctx, "bad %m", 128, "%m", tm);
        set_tm(&mut ctx, [5, 7, 15, 9, 2, -1, 2, 68, 0]);
        set_errno0(&mut ctx);
        let f = put(&mut ctx, A, b"%y");
        let n = strftime(&mut ctx, buf, 128, f, tm);
        ms(&format!("strftime %y 1899={n} errno={}", errno(&mut ctx)));
        set_tm(&mut ctx, base);
        short(&mut ctx, "NULL tm", 128, "ab%d", 0);
        let f = put(&mut ctx, A, b"ab");
        let n = strftime(&mut ctx, buf, 128, f, 0);
        wine71(&format!(
            "strftime NULL tm no conversion={n} [{}]",
            text(&ctx)
        ));

        let td = _Gettnames(&mut ctx);
        let f = put(&mut ctx, A, b"%A %B %p|%c");
        let n = _Strftime(&mut ctx, buf, 128, f, tm, td);
        ms(&format!("_Strftime={n} [{}]", text(&ctx)));
        let mardi = put(&mut ctx, C, b"Mardi");
        ctx.memory.write::<u32>(td + 4 * 9, mardi);
        let le = put(&mut ctx, D, b"'le' d MMMM yyyy");
        ctx.memory.write::<u32>(td + 4 * 41, le);
        let f = put(&mut ctx, A, b"%A|%#x|%#c");
        let n = _Strftime(&mut ctx, buf, 128, f, tm, td);
        ms(&format!("_Strftime custom={n} [{}]", text(&ctx)));
        let pat = put(
            &mut ctx,
            D,
            b"dd ddd dddd MM MMM MMMMM y yy yyy yyyyy h hh H HH m mm s ss t tt '' 'q'''",
        );
        ctx.memory.write::<u32>(td + 4 * 41, pat);
        let f = put(&mut ctx, A, b"%#x");
        let n = _Strftime(&mut ctx, buf, 128, f, tm, td);
        ms(&format!("_Strftime pattern={n} [{}]", text(&ctx)));
        free(&mut ctx, td);
    });
}

/// The review's cases (issues 0597, 0598): positions with ungetc's pushback, the scan's
/// lookahead and EOF, fscanf(NULL), %Z from TZ, _Gettnames' layout by runtime.
#[test]
fn review_positions_eof_tz_layout() {
    in_own_process(
        concat!(module_path!(), "::review_positions_eof_tz_layout"),
        || {
            in_temp_dir("batch7-review");
            let mut ctx = ctx71();
            let pa = 0x5000u32;
            let pos = 0x5010u32;
            std::fs::write("probe7.txt", b"12 ab").unwrap();
            let name = put(&mut ctx, C, b"probe7.txt");
            let r_mode = put(&mut ctx, D, b"r");
            let f = fopen(&mut ctx, name, r_mode);
            let fmt = put(&mut ctx, B, b"%d");
            frame(&mut ctx, &[f, fmt, pa]);
            fscanf(&mut ctx);
            let i = fseek(&mut ctx, f, 0, 1);
            let t = ftell(&mut ctx, f);
            let g = getc(&mut ctx, f) as u8 as char;
            ms(&format!(
                "fscanf then fseek(0,SEEK_CUR)={i} ftell={t} getc={g}"
            ));
            rewind(&mut ctx, f);
            getc(&mut ctx, f);
            getc(&mut ctx, f);
            ungetc(&mut ctx, 'Q' as i32, f);
            fgetpos(&mut ctx, f, pos);
            let (r, i) = (
                getc(&mut ctx, f) as u8 as char,
                getc(&mut ctx, f) as u8 as char,
            );
            fsetpos(&mut ctx, f, pos);
            let t = ftell(&mut ctx, f);
            let g = getc(&mut ctx, f) as u8 as char;
            ms(&format!(
                "fgetpos with pushback={} getc {r} {i} after fsetpos ftell={t} getc={g}",
                ctx.memory.read::<i64>(pos)
            ));
            fseek(&mut ctx, f, -1, 2);
            let ch = 0x5020u32;
            let fmt = put(&mut ctx, B, b"%c");
            frame(&mut ctx, &[f, fmt, ch]);
            let r = fscanf(&mut ctx);
            let eof = (feof(&mut ctx, f) != 0) as i32;
            ms(&format!(
                "fscanf %c last byte={r} ch={} feof={eof}",
                ctx.memory.read::<u8>(ch) as char
            ));
            for (tag, f_text) in [("whitespace", " "), ("literal", "x"), ("empty format", "")] {
                let fmt = put(&mut ctx, B, f_text.as_bytes());
                frame(&mut ctx, &[f, fmt]);
                ms(&format!("fscanf {tag} at EOF={}", fscanf(&mut ctx)));
            }
            fclose(&mut ctx, f);
            for (tag, f_text) in [("whitespace", " "), ("empty format", "")] {
                let input = put(&mut ctx, A, b"");
                let fmt = put(&mut ctx, B, f_text.as_bytes());
                frame(&mut ctx, &[input, fmt]);
                ms(&format!("sscanf {tag} on empty={}", sscanf(&mut ctx)));
            }
            set_errno0(&mut ctx);
            let fmt = put(&mut ctx, B, b"%d");
            frame(&mut ctx, &[0, fmt, pa]);
            let r = fscanf(&mut ctx);
            // Microsoft's runtime faults on a NULL stream; Theseus keeps Wine's EINVAL.
            wine71(&format!("fscanf(NULL)={r} errno={}", errno(&mut ctx)));

            // %Z from TZ.
            let tm = 0x5100u32;
            for i in 0..9 {
                ctx.memory.write::<i32>(tm + 4 * i, 0);
            }
            ctx.memory.write::<i32>(tm + 12, 1);
            ctx.memory.write::<i32>(tm + 20, 100);
            let buf = 0x5200u32;
            let zfmt = put(&mut ctx, B, b"[%Z]");
            let mut z = |ctx: &mut Context, env: &[u8], dst: i32| {
                if !env.is_empty() {
                    let e = put(ctx, A, env);
                    _putenv(ctx, e);
                }
                ctx.memory.write::<i32>(tm + 32, dst);
                let n = strftime(ctx, buf, 64, zfmt, tm);
                (
                    n,
                    String::from_utf8_lossy(ctx.memory.read_cstr(buf)).into_owned(),
                )
            };
            let (n1, s1) = z(&mut ctx, b"TZ=ABC+05DEF", 0);
            let (n2, s2) = z(&mut ctx, b"", 1);
            ms(&format!("strftime TZ std={n1} {s1} dst={n2} {s2}"));
            let (n, s) = z(&mut ctx, b"TZ=XY-1:30:15QRS", 1);
            ms(&format!("strftime TZ hms dst={n} {s}"));
            let (n, s) = z(&mut ctx, b"TZ=AB", 1);
            ms(&format!("strftime TZ short dst={n} {s}"));
            let (n, s) = z(&mut ctx, b"", 0);
            ms(&format!("strftime TZ short std={n} {s}"));

            let t = _Gettnames(&mut ctx);
            let at = ctx.memory.read::<u32>(t) - t;
            ms(&format!("msvcrt _Gettnames str[0] at +{at}"));
            free(&mut ctx, t);
            version::set_msvcr_ver(71);
            let t = _Gettnames(&mut ctx);
            let p0 = ctx.memory.read::<u32>(t);
            // Microsoft's msvcr71 has lcid 0x409 here (issue 0737): the locale lane's
            // locale-fixes takes it; until then Wine's 0x9.
            wine71(&format!(
                "msvcr71 _Gettnames str[0] at +{} str[0]={} lcid={}",
                p0 - t,
                String::from_utf8_lossy(ctx.memory.read_cstr(p0)),
                alt_hex(ctx.memory.read::<u32>(t + 43 * 4))
            ));
            free(&mut ctx, t);
            version::set_msvcr_ver(0);
        },
    );
}

/// Second review (issues 0597, 0670, 0671): text-mode '\n' counts twice in ftell, feof after a
/// literal takes the last byte, freopen drops pushback, the ungetc depth mark, _Strftime reads
/// only the names it uses, _endthread's handle close, and a wait holding its object.
#[test]
fn review2_text_ftell_literal_freopen_lazy() {
    in_own_process(
        concat!(module_path!(), "::review2_text_ftell_literal_freopen_lazy"),
        || {
            in_temp_dir("batch7-review2");
            let mut ctx = ctx71();
            let pa = 0x5000u32;
            let name = put(&mut ctx, C, b"probe7.txt");
            let r_mode = put(&mut ctx, D, b"r");

            std::fs::write("probe7.txt", b"12\r\nab").unwrap();
            let f = fopen(&mut ctx, name, r_mode);
            let fmt = put(&mut ctx, B, b"%d");
            frame(&mut ctx, &[f, fmt, pa]);
            let r = fscanf(&mut ctx);
            let t = ftell(&mut ctx, f);
            ms(&format!("text CRLF fscanf={r} ftell={t}"));
            let i = fseek(&mut ctx, f, 0, 1);
            let g = getc(&mut ctx, f);
            ms(&format!("text CRLF fseek(0,SEEK_CUR)={i} getc={g}"));
            fclose(&mut ctx, f);

            std::fs::write("probe7.txt", b"5x").unwrap();
            let f = fopen(&mut ctx, name, r_mode);
            let fmt = put(&mut ctx, B, b"%dx");
            frame(&mut ctx, &[f, fmt, pa]);
            let r = fscanf(&mut ctx);
            let eof = (feof(&mut ctx, f) != 0) as i32;
            ms(&format!(
                "fscanf literal last byte={r} a={} feof={eof}",
                ctx.memory.read::<i32>(pa)
            ));
            fclose(&mut ctx, f);

            std::fs::write("probe7.txt", b"abc").unwrap();
            let f = fopen(&mut ctx, name, r_mode);
            getc(&mut ctx, f);
            ungetc(&mut ctx, 'Z' as i32, f);
            let f = freopen(&mut ctx, name, r_mode, f);
            let g = getc(&mut ctx, f) as u8 as char;
            ms(&format!("freopen drops pushback getc={g}"));
            ungetc(&mut ctx, '1' as i32, f);
            ungetc(&mut ctx, '2' as i32, f);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|&(kind, area, what, _)| {
                        kind == "differs"
                            && area == "msvcrt"
                            && what.starts_with("ungetc: pushback depth")
                    })
            );
            fclose(&mut ctx, f);

            // _Strftime reads only the names a conversion uses: the others may point anywhere.
            let td = _Gettnames(&mut ctx);
            for i in 0..43u32 {
                if i != 7 + 2 {
                    ctx.memory.write::<u32>(td + 4 * i, 0xffff_fff0);
                }
            }
            let tm = 0x5100u32;
            for (i, v) in [5, 7, 15, 9, 2, 104, 2, 68, 0].iter().enumerate() {
                ctx.memory.write::<i32>(tm + 4 * i as u32, *v);
            }
            let fmt = put(&mut ctx, B, b"%A");
            let buf = 0x5200u32;
            let n = _Strftime(&mut ctx, buf, 64, fmt, tm, td);
            ms(&format!(
                "_Strftime unused names unread={n} [{}]",
                String::from_utf8_lossy(ctx.memory.read_cstr(buf))
            ));
        },
    );
}

/// _endthread closes the handle _beginthread gave the thread, and only that one.
#[test]
fn endthread_closes_beginthread_handle() {
    in_own_process(
        concat!(module_path!(), "::endthread_closes_beginthread_handle"),
        || {
            let mut ctx = ctx();
            let h = crate::kernel32::CreateEventA(
                &mut ctx,
                crate::Ptr::new(0),
                true,
                false,
                crate::Ptr::new(0),
            );
            let live = |h: crate::HANDLE| crate::kernel32::lock().objects.get(h).is_some();
            assert!(live(h));
            // A thread _beginthread didn't start has no handle to close.
            super::startup::close_beginthread_handle(&mut ctx);
            assert!(live(h));
            super::state()
                .beginthread_handles
                .insert(ctx.thread_id, h.to_raw());
            super::startup::close_beginthread_handle(&mut ctx);
            assert!(!live(h));
        },
    );
}
