//! Where Microsoft's runtimes differ from Wine's (issues 0729-0736): the cases of deusex-web's
//! tools/wineprobe/msvcrt_ms.c, as msvcrt.dll and as msvcr71. Expected values are Microsoft's
//! (source native-ms): probes/msvcrt_ms.native.txt (msvcrt.dll 6.00.8797) and
//! probes/msvcrt_ms.msvcr71.native.txt (msvcr71.dll 7.10.3052.4), both run under Wine 12. Where
//! Theseus keeps Wine's answer (Microsoft's runtime faults or reads memory it shouldn't, or the
//! coordinator kept Wine's for msvcrt.dll where 6.00 and 7.10 differ) the line is Wine's
//! (probes/msvcrt_ms.wine.txt, msvcrt_ms.msvcr71.wine.txt).

use runtime::Context;

use super::tests::{A, B, C, D, E, ctx, errno, put, putw, set_errno0, w, wine_in};
use super::*;
use crate::test_util::in_own_process;

const MS0: &str = include_str!("probes/msvcrt_ms.native.txt");
const WINE0: &str = include_str!("probes/msvcrt_ms.wine.txt");
const MS71: &str = include_str!("probes/msvcrt_ms.msvcr71.native.txt");
const WINE71: &str = include_str!("probes/msvcrt_ms.msvcr71.wine.txt");

/// The runtime a test plays and its two oracles.
struct Rt {
    ver: u32,
    ms: &'static str,
    wine: &'static str,
}

impl Rt {
    /// Microsoft's line.
    #[track_caller]
    fn ms(&self, line: &str) {
        wine_in(self.ms, line)
    }

    /// Wine's line, where Theseus keeps it.
    #[track_caller]
    fn wine(&self, line: &str) {
        wine_in(self.wine, line)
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

fn text(ctx: &Context, at: u32) -> String {
    String::from_utf8_lossy(ctx.memory.read_cstr(at)).into_owned()
}

fn fp_printf_errlist_ungetc(rt: &Rt, ctx: &mut Context) {
    for (tag, bits) in [
        ("snan", 0x7ff0_0000_0000_0001u64),
        ("-snan", 0xfff0_0000_0000_0001),
    ] {
        let c = _fpclass(ctx, f64::from_bits(bits));
        rt.ms(&format!("_fpclass({tag})={c:#x}"));
    }

    let buf = E;
    for (tag, f, args) in [
        ("ll", "%llx|%d", [0x5566_7788u32, 0x1122_3344, 7]),
        ("I64", "%I64x|%d", [0x5566_7788, 0x1122_3344, 7]),
        ("lld", "%lld|%d", [0xffff_fffb, 0xffff_ffff, 7]),
    ] {
        let fmt = put(ctx, A, f.as_bytes());
        frame(ctx, &[buf, fmt, args[0], args[1], args[2]]);
        sprintf(ctx);
        rt.ms(&format!("printf {tag}=[{}]", text(ctx, buf)));
    }

    rt.ms(&format!("_sys_nerr={}", super::string::SYS_NERR));
    let list = super::string::errlist_block(ctx);
    for i in 0..=super::string::SYS_NERR {
        let p = ctx.memory.read::<u32>(list + 4 * i);
        rt.ms(&format!("_sys_errlist[{i}]={}", text(ctx, p)));
    }
    let s = strerror(ctx, 2);
    rt.ms(&format!("strerror(2)={}", text(ctx, s)));
    let s = strerror(ctx, 99);
    rt.ms(&format!("strerror(99)={}", text(ctx, s)));

    std::fs::write("probe_ms.txt", b"ab").unwrap();
    let name = put(ctx, C, b"probe_ms.txt");
    let mode = put(ctx, D, b"r");
    let f = fopen(ctx, name, mode);
    getc(ctx, f);
    let r = ungetc(ctx, 0x141, f);
    let g = getc(ctx, f);
    rt.ms(&format!("ungetc(0x141)={r} getc={g}"));
    let r = ungetc(ctx, -2, f);
    let g = getc(ctx, f);
    rt.ms(&format!("ungetc(-2)={r} getc={g}"));
    fclose(ctx, f);
}

fn scanf_end_of_input(rt: &Rt, ctx: &mut Context) {
    let (pa, out, ws) = (0x5000u32, 0x5040u32, 0x5080u32);
    let narrow = |ctx: &mut Context, input: &str, f: &str| {
        let i = put(ctx, A, input.as_bytes());
        let f = put(ctx, B, f.as_bytes());
        frame(ctx, &[i, f, pa, pa]);
        sscanf(ctx)
    };
    let wide = |ctx: &mut Context, input: &[u16], f: &str| {
        let i = putw(ctx, A, input);
        let f = putw(ctx, B, &w(f));
        frame(ctx, &[i, f, pa, pa]);
        swscanf(ctx)
    };
    rt.ms(&format!("sscanf empty %d={}", narrow(ctx, "", "%d")));
    rt.ms(&format!("sscanf blanks %d={}", narrow(ctx, "  ", "%d")));
    rt.ms(&format!(
        "sscanf whitespace on empty={}",
        narrow(ctx, "", " ")
    ));
    rt.ms(&format!("sscanf empty literal={}", narrow(ctx, "", "x")));
    let i = put(ctx, A, b"");
    let f = put(ctx, B, b"%c");
    frame(ctx, &[i, f, out]);
    rt.ms(&format!("sscanf empty %c={}", sscanf(ctx)));
    rt.ms(&format!(
        "sscanf empty format on empty={}",
        narrow(ctx, "", "")
    ));
    rt.ms(&format!("sscanf 5 %d %d={}", narrow(ctx, "5", "%d %d")));
    rt.ms(&format!(
        "sscanf 5 blank %d %d={}",
        narrow(ctx, "5 ", "%d %d")
    ));
    rt.ms(&format!(
        "sscanf 5 then literal at end={}",
        narrow(ctx, "5", "%dx")
    ));
    rt.ms(&format!("swscanf empty %d={}", wide(ctx, &[], "%d")));
    rt.ms(&format!("swscanf blanks %d={}", wide(ctx, &w("  "), "%d")));
    rt.ms(&format!(
        "swscanf whitespace on empty={}",
        wide(ctx, &[], " ")
    ));
    rt.ms(&format!("swscanf empty literal={}", wide(ctx, &[], "x")));
    let i = putw(ctx, A, &[]);
    let f = putw(ctx, B, &w("%c"));
    frame(ctx, &[i, f, ws]);
    rt.ms(&format!("swscanf empty %c={}", swscanf(ctx)));
    let i = putw(ctx, A, &[]);
    let f = putw(ctx, B, &w("%ls"));
    frame(ctx, &[i, f, ws]);
    rt.ms(&format!("swscanf empty %ls={}", swscanf(ctx)));
    rt.ms(&format!(
        "swscanf empty format on empty={}",
        wide(ctx, &[], "")
    ));
    rt.ms(&format!("swscanf 5 %d %d={}", wide(ctx, &w("5"), "%d %d")));
    // msvcrt.dll 6.00 faults here; msvcr71 7.10 and Wine agree.
    let line = format!("swscanf 7 x={}", wide(ctx, &w("7 x"), "%d %d"));
    if rt.ver == 0 {
        rt.wine(&line)
    } else {
        rt.ms(&line)
    }

    for sep in [0x3000u16, 0xa0, 0x2028, 0x0b, 0x85, 0x20, 0x09] {
        let ws_len = |ctx: &Context| {
            (0..)
                .take_while(|&i| ctx.memory.read::<u16>(ws + 2 * i) != 0)
                .count()
        };
        ctx.memory.write::<u16>(ws, 0);
        let i = putw(
            ctx,
            A,
            &[u16::from(b'a'), u16::from(b'b'), sep, u16::from(b'c')],
        );
        let f = putw(ctx, B, &w("%ls"));
        frame(ctx, &[i, f, ws]);
        let r = swscanf(ctx);
        let line = format!("swscanf %ls stops at {sep:04x}={r} len={}", ws_len(ctx));
        rt.ms(&line);
        ctx.memory.write::<u16>(ws, 0);
        let i = putw(ctx, A, &[sep, u16::from(b'z')]);
        frame(ctx, &[i, f, ws]);
        let r = swscanf(ctx);
        let line = format!(
            "swscanf %ls skips {sep:04x}={r} [{:04x}]",
            ctx.memory.read::<u16>(ws)
        );
        // Blanks before a field: msvcrt.dll 6.00 doesn't skip U+00A0; msvcr71 and Wine do.
        if rt.ver == 0 && sep == 0xa0 {
            rt.wine(&line)
        } else {
            rt.ms(&line)
        }
    }
    // %hs of a character with no ANSI byte: Microsoft 7.10 moves its pointer back a byte (6.00
    // faults); Wine's answer.
    for i in 0..16 {
        ctx.memory.write::<u8>(out + i, b'?');
    }
    let i = putw(ctx, A, &w("c\u{4e2d}\u{e9} "));
    let f = putw(ctx, B, &w("%hs"));
    frame(ctx, &[i, f, out + 1]);
    let r = swscanf(ctx);
    let b = |i: u32| ctx.memory.read::<u8>(out + i);
    rt.wine(&format!(
        "swscanf %hs non-Latin={r} {:02x}.{:02x}.{:02x}.{:02x} before={:02x}",
        b(1),
        b(2),
        b(3),
        b(4),
        b(0)
    ));
}

fn fscanf_end_of_file(rt: &Rt, ctx: &mut Context) {
    let (pa, out) = (0x5000u32, 0x5040u32);
    let name = put(ctx, C, b"probe_ms.txt");
    let mode = put(ctx, D, b"r");
    let scan = |ctx: &mut Context, f: u32, fmt: &str, arg: u32| {
        let fm = put(ctx, B, fmt.as_bytes());
        frame(ctx, &[f, fm, arg]);
        fscanf(ctx)
    };
    let eof = |ctx: &mut Context, f: u32| (feof(ctx, f) != 0) as i32;

    std::fs::write("probe_ms.txt", b"ab").unwrap();
    let f = fopen(ctx, name, mode);
    getc(ctx, f);
    let r = scan(ctx, f, "%c", out);
    rt.ms(&format!("fscanf %c last byte={r} feof={}", eof(ctx, f)));
    let r = scan(ctx, f, " ", 0);
    // msvcr71 7.10: 0; msvcrt.dll 6.00: -1, as Wine.
    rt.ms(&format!("fscanf whitespace at EOF={r}"));
    rt.ms(&format!("fscanf literal at EOF={}", scan(ctx, f, "x", 0)));
    let r = scan(ctx, f, "%d", pa);
    rt.ms(&format!("fscanf %d at EOF={r} feof={}", eof(ctx, f)));
    rt.ms(&format!(
        "fscanf blank %d at EOF={}",
        scan(ctx, f, " %d", pa)
    ));
    rt.ms(&format!(
        "fscanf empty format at EOF={}",
        scan(ctx, f, "", 0)
    ));
    fclose(ctx, f);

    for (content, fmt, tag) in [
        (&b"5x"[..], "%dx", "literal last byte"),
        (b"7", "%d", "%d last byte"),
        (b"ab", "%s", "%s last byte"),
        (b"ab", "%2c", "%2c whole file"),
    ] {
        std::fs::write("probe_ms.txt", content).unwrap();
        let f = fopen(ctx, name, mode);
        ctx.memory.write::<i32>(pa, -1);
        let arg = if fmt.contains('d') { pa } else { out };
        let r = scan(ctx, f, fmt, arg);
        let line = if tag == "literal last byte" {
            format!(
                "fscanf {tag}={r} a={} feof={}",
                ctx.memory.read::<i32>(pa),
                eof(ctx, f)
            )
        } else {
            format!("fscanf {tag}={r} feof={}", eof(ctx, f))
        };
        rt.ms(&line);
        fclose(ctx, f);
    }
}

/// struct tm: sec min hour mday mon year wday yday isdst.
const TM: [i32; 9] = [0, 0, 15, 9, 2, 104, 2, 68, 0];

fn set_tm(ctx: &mut Context, at: u32, v: [i32; 9]) {
    for (i, x) in v.iter().enumerate() {
        ctx.memory.write::<i32>(at + 4 * i as u32, *x);
    }
}

fn strftime_cases(rt: &Rt, ctx: &mut Context) {
    let (tm, buf) = (0x5000u32, 0x5100u32);
    let fill = |ctx: &mut Context| {
        for i in 0..16 {
            ctx.memory.write::<u8>(buf + i, b'x');
        }
        ctx.memory.write::<u8>(buf + 15, 0);
    };
    let shown = |ctx: &Context| {
        let s = text(ctx, buf);
        s.chars().take(10).collect::<String>()
    };
    set_tm(ctx, tm, TM);
    let tz = put(ctx, E, b"TZ=ABC+05DEF");
    _putenv(ctx, tz);
    super::state().ms_tzname = None; // as _tzset

    for (f, max) in [
        ("%Y-%m", 5),
        ("%Y", 4),
        ("abc", 3),
        ("ab%dcd", 6),
        ("%A", 4),
        ("%d", 3),
        ("%d", 2),
        ("a%A", 8),
        ("%j", 4),
        ("%j", 3),
        ("%p", 2),
        ("%x", 8),
        ("%Z", 2),
        ("%%", 1),
        ("x", 1),
        ("", 1),
    ] {
        fill(ctx);
        set_errno0(ctx);
        let fm = put(ctx, A, f.as_bytes());
        let n = strftime(ctx, buf + 1, max, fm, tm);
        let e = errno(ctx);
        let line = format!("strftime \"{f}\" in {max}={n} errno={e} [{}]", shown(ctx));
        if rt.ver == 71 || n != 0 || f.is_empty() {
            rt.ms(&line);
        } else {
            // msvcrt.dll, buffer full: Microsoft's errno (untouched) and return, Wine's cleared
            // result (6.00 leaves it unterminated; the coordinator kept Wine's there).
            let head = format!("strftime \"{f}\" in {max}={n} errno={e} [");
            assert!(rt.ms.lines().any(|l| l.starts_with(&head)), "{line}");
            let wine_text = rt
                .wine
                .lines()
                .find(|l| l.starts_with(&format!("strftime \"{f}\" in {max}=")))
                .and_then(|l| l.rsplit_once(" ["))
                .map(|(_, t)| t.to_string());
            assert_eq!(Some(format!("{}]", shown(ctx))), wine_text, "{line}");
        }
    }

    // msvcr71 writes the byte before the buffer when nothing fit ("%Y" in 4): recorded.
    let before_buffer = crate::faked::snapshot()
        .iter()
        .any(|(_, _, what, _)| what.contains("the byte before the buffer"));
    assert_eq!(before_buffer, rt.ver == 71);

    for (f, field, value) in [
        ("%m", 4, 12),
        ("%m", 4, -1),
        ("%y", 5, -1),
        ("%y", 5, -101),
        ("%d", 3, 40),
        ("%d", 3, 0),
        ("%d", 3, 123),
        ("%H", 2, 24),
        ("%I", 2, 24),
        ("%M", 1, 60),
        ("%S", 0, 61),
        ("%j", 7, 400),
        ("%j", 7, -2),
        ("%w", 6, 7),
        ("%Y", 5, -1901),
        ("%Y", 5, 9000),
        ("%U", 7, 400),
        ("%W", 6, 9),
        ("%p", 2, 30),
    ] {
        let mut v = TM;
        v[field] = value;
        set_tm(ctx, tm, v);
        fill(ctx);
        set_errno0(ctx);
        let fm = put(ctx, A, f.as_bytes());
        let n = strftime(ctx, buf, 16, fm, tm);
        rt.ms(&format!(
            "strftime {f} field {field}={value}: {n} errno={} [{}]",
            errno(ctx),
            shown(ctx)
        ));
    }
    set_tm(ctx, tm, TM);
    fill(ctx);
    set_errno0(ctx);
    let fm = put(ctx, A, b"a%Qb");
    let n = strftime(ctx, buf, 16, fm, tm);
    rt.ms(&format!(
        "strftime a%Qb={n} errno={} [{}]",
        errno(ctx),
        shown(ctx)
    ));

    let zone = |ctx: &mut Context, dst: i32| {
        ctx.memory.write::<i32>(tm + 32, dst);
        let fm = put(ctx, A, b"[%Z]");
        let n = strftime(ctx, buf, 16, fm, tm);
        (n, text(ctx, buf))
    };
    for env in [
        "TZ=ABC+05DEF",
        "TZ=XYZ-1",
        "TZ=ABCD+05DEFG",
        "TZ=AB",
        "TZ=XY-1:30:15QRS",
    ] {
        let tz = put(ctx, E, env.as_bytes());
        _putenv(ctx, tz);
        super::state().ms_tzname = None; // as _tzset
        let (n0, s0) = zone(ctx, 0);
        let (n1, s1) = zone(ctx, 1);
        let line = format!("{env} after _tzset std={n0} {s0} dst={n1} {s1}");
        // "AB" is shorter than a name: Microsoft's runtime reads on past it for the daylight
        // name; Theseus has none, as Wine.
        if env == "TZ=AB" {
            rt.wine(&line)
        } else {
            rt.ms(&line)
        }
    }
    // Without _tzset strftime keeps the names it read.
    let tz = put(ctx, E, b"TZ=QRS+1");
    _putenv(ctx, tz);
    let (n, s) = zone(ctx, 0);
    rt.ms(&format!("TZ=QRS+1 without _tzset std={n} {s}"));
}

fn all(name: &str, ver: u32) {
    in_temp_dir(name);
    super::version::set_msvcr_ver(ver);
    let rt = if ver == 0 {
        Rt {
            ver,
            ms: MS0,
            wine: WINE0,
        }
    } else {
        Rt {
            ver,
            ms: MS71,
            wine: WINE71,
        }
    };
    let mut ctx = ctx();
    fp_printf_errlist_ungetc(&rt, &mut ctx);
    scanf_end_of_input(&rt, &mut ctx);
    fscanf_end_of_file(&rt, &mut ctx);
    strftime_cases(&rt, &mut ctx);
}

#[test]
fn msvcrt_as_microsoft_6_00() {
    in_own_process(
        concat!(module_path!(), "::msvcrt_as_microsoft_6_00"),
        || all("ms0", 0),
    );
}

#[test]
fn msvcr71_as_microsoft_7_10() {
    in_own_process(
        concat!(module_path!(), "::msvcr71_as_microsoft_7_10"),
        || all("ms71", 71),
    );
}
