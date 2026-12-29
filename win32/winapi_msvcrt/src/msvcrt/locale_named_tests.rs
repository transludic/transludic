//! Named locales (issue 0609): setlocale with language names, "Language_Country.codepage" forms,
//! "", per-category and "LC_COLLATE=...;..." strings and invalid names; what a named locale
//! changes (localeconv, ___lc_*, _pctype and __mb_cur_max, the case maps, the ctype functions,
//! _Getdays/_Getmonths). Expected values are the lines deusex-web's tools/wineprobe/locale_named.c
//! printed under Wine 12 (kernel32/testdata/locale_named.wine.txt): each case prints its line as
//! the probe does and looks for it there. Names Wine resolves to a locale kernel32 doesn't carry
//! (en-GB, de-CH, de-AT, code page 850) give NULL here, with a faked mark: NOT_CARRIED.

use runtime::Context;

use super::*;
use crate::test_util::in_own_process;

const PROBE: &str = include_str!("../../../winapi/src/kernel32/testdata/locale_named.wine.txt");

#[track_caller]
fn wine(line: &str) {
    super::tests::wine_in(PROBE, line)
}

/// Names Wine 12 matches to a locale (or code page) kernel32 doesn't carry: NULL here.
const NOT_CARRIED: &[&str] = &[
    "Eng",
    "uk",
    "german-swiss",
    "German_Switzerland",
    "German_Austria",
    "English_United Kingdom",
    "German_Germany.850",
    "German_Germany.OCP",
    ".850",
    ".OCP",
];

/// A context with room for several locales' threadlocinfos on the process heap.
fn big_ctx() -> Context {
    let ctx = crate::test_util::context_with(0x80000);
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x70000);
    ctx
}

const S: u32 = 0x2000;

/// The probe's put_bytes.
fn text(b: &[u8]) -> String {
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

fn cstr(ctx: &Context, a: u32) -> String {
    text(ctx.memory.read_cstr(a))
}

fn set(ctx: &mut Context, cat: i32, name: &str) -> u32 {
    let p = super::tests::put(ctx, S, name.as_bytes());
    setlocale(ctx, cat, p)
}

/// The probe's try_set line.
fn try_set_line(ctx: &mut Context, cat: i32, name: &str) -> String {
    let r = set(ctx, cat, name);
    let shown = text(name.as_bytes());
    if r == 0 {
        format!("setlocale({cat}, \"{shown}\")=NULL")
    } else {
        format!("setlocale({cat}, \"{shown}\")=\"{}\"", cstr(ctx, r))
    }
}

fn u32_at(ctx: &Context, a: u32) -> u32 {
    ctx.memory.read::<u32>(a)
}

fn i8_at(ctx: &Context, a: u32) -> i8 {
    ctx.memory.read::<u8>(a) as i8
}

/// The probe's show_locale lines for the current locale.
fn show_locale(ctx: &mut Context, what: &str) {
    let all = setlocale(ctx, 0, 0);
    wine(&format!("[{what}] all={}", cstr(ctx, all)));
    let l = _get_current_locale(ctx);
    let li = u32_at(ctx, l);
    for i in 1..=5i32 {
        let name = setlocale(ctx, i, 0);
        let id = li + 36 + 6 * i as u32;
        wine(&format!(
            "[{what}] cat{i}={} id={:04x}/{:04x}/{}",
            cstr(ctx, name),
            ctx.memory.read::<u16>(id),
            ctx.memory.read::<u16>(id + 2),
            ctx.memory.read::<u16>(id + 4)
        ));
    }
    let h = ___lc_handle_func(ctx);
    let handles: Vec<String> = (0..6)
        .map(|i| format!("{:x}", u32_at(ctx, h + 4 * i)))
        .collect();
    let mb = data_export(ctx, "__mb_cur_max").map_or(0, |a| u32_at(ctx, a));
    wine(&format!(
        "[{what}] codepage={} collate_cp={} mb_cur_max={mb} handles={} clike={}",
        ___lc_codepage_func(ctx),
        ___lc_collate_cp_func(ctx),
        handles.join(","),
        u32_at(ctx, li + 168)
    ));
    let lc = localeconv(ctx);
    let s = |ctx: &Context, i: u32| cstr(ctx, u32_at(ctx, lc + 4 * i));
    let g = |ctx: &Context, i: u32| {
        let p = u32_at(ctx, lc + 4 * i);
        let mut out = String::new();
        for k in 0..8 {
            let v = i8_at(ctx, p + k);
            if v == 0 {
                break;
            }
            out.push_str(&format!("{v},"));
        }
        out
    };
    let chars: Vec<String> = (40..48).map(|i| i8_at(ctx, lc + i).to_string()).collect();
    wine(&format!(
        "[{what}] lconv dp=\"{}\" ts=\"{}\" grouping={} ics=\"{}\" cs=\"{}\" mdp=\"{}\" mts=\"{}\" mgrouping={} ps=\"{}\" ns=\"{}\" chars {}",
        s(ctx, 0),
        s(ctx, 1),
        g(ctx, 2),
        s(ctx, 3),
        s(ctx, 4),
        s(ctx, 5),
        s(ctx, 6),
        g(ctx, 7),
        s(ctx, 8),
        s(ctx, 9),
        chars.join(" ")
    ));
    let pctype_var = data_export(ctx, "_pctype").unwrap_or(0);
    let pct = u32_at(ctx, pctype_var);
    assert_eq!(pct, __pctype_func(ctx));
    let table: Vec<String> = (0..256u32)
        .map(|i| format!("{:x}", ctx.memory.read::<u16>(pct + 2 * i)))
        .collect();
    wine(&format!("[{what}] pctype={}", table.join(",")));
    let map = |ctx: &Context, p: u32| -> String {
        (0..256u32)
            .map(|i| format!("{:02x}", ctx.memory.read::<u8>(p + i)))
            .collect()
    };
    wine(&format!(
        "[{what}] pctype==locinfo {} clmap={}",
        (pct == u32_at(ctx, li + 200)) as i32,
        map(ctx, u32_at(ctx, li + 204))
    ));
    wine(&format!(
        "[{what}] cumap={}",
        map(ctx, u32_at(ctx, li + 208))
    ));
    wine(&format!(
        "[{what}] isalpha(e4)={} toupper(e4)={:x} tolower(c4)={:x} isupper(c4)={}",
        (isalpha(ctx, 0xe4) != 0) as i32,
        toupper(ctx, 0xe4),
        tolower(ctx, 0xc4),
        (isupper(ctx, 0xc4) != 0) as i32
    ));
    let days = _Getdays(ctx);
    let months = _Getmonths(ctx);
    wine(&format!("[{what}] days={}", cstr(ctx, days)));
    wine(&format!("[{what}] months={}", cstr(ctx, months)));
    let time = u32_at(ctx, li + 212);
    wine(&format!(
        "[{what}] time lcid={:x}",
        u32_at(ctx, time + 43 * 4)
    ));
    free(ctx, days);
    free(ctx, months);
    _free_locale(ctx, l);
}

fn faked_hit(kind: &str, prefix: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|&(k, a, w, n)| k == kind && a == "msvcrt" && w.starts_with(prefix) && n >= 1)
}

/// setlocale(LC_ALL, name) for each name the probe tried (then back to "C").
#[test]
fn setlocale_names() {
    in_own_process(concat!(module_path!(), "::setlocale_names"), || {
        let mut ctx = big_ctx();
        // The program imports the data exports that follow the locale.
        data_export(&mut ctx, "_pctype");
        data_export(&mut ctx, "__mb_cur_max");
        let mut n = 0;
        let names: Vec<String> = PROBE
            .lines()
            .filter_map(|l| l.strip_prefix("setlocale(0, \""))
            .filter_map(|l| l.split_once("\")=").map(|(n, _)| n.to_string()))
            .collect();
        for name in names.iter().take(42) {
            let line = try_set_line(&mut ctx, 0, name);
            if NOT_CARRIED.contains(&name.as_str()) {
                assert!(line.ends_with("=NULL"), "{line}");
                assert!(
                    PROBE
                        .lines()
                        .any(|l| l.starts_with(&line[..line.len() - 4]) && !l.ends_with("NULL"))
                );
            } else if name == "German_Germany.65001" {
                // Wine keeps LC_CTYPE (C) and names the others ".65001": the same here, with the
                // strings left in 1252 (faked).
                wine(&line);
                assert!(faked_hit("differs", "setlocale: a category in UTF-8"));
            } else {
                wine(&line);
            }
            set(&mut ctx, 0, "C");
            n += 1;
        }
        assert_eq!(n, 42);
        assert!(faked_hit(
            "refuses",
            "setlocale: a locale name that matches no carried"
        ));
        assert!(faked_hit(
            "refuses",
            "setlocale: a code page other than 1252"
        ));
    });
}

/// The probe's sequence: English, German, C, LC_NUMERIC German, the LC_ALL string round trip and
/// compound strings, LC_TIME/LC_CTYPE alone, then "" (the user's default, en-US).
#[test]
fn named_locale_contents() {
    in_own_process(concat!(module_path!(), "::named_locale_contents"), || {
        let mut ctx = big_ctx();
        data_export(&mut ctx, "_pctype");
        data_export(&mut ctx, "__mb_cur_max");
        show_locale(&mut ctx, "C");
        wine(&try_set_line(&mut ctx, 0, "English"));
        show_locale(&mut ctx, "English");
        wine(&try_set_line(&mut ctx, 0, "German"));
        show_locale(&mut ctx, "German");
        wine(&try_set_line(&mut ctx, 0, "C"));
        wine(&try_set_line(&mut ctx, 4, "German"));
        show_locale(&mut ctx, "C+numeric German");
        let cur = setlocale(&mut ctx, 0, 0);
        let saved = String::from_utf8_lossy(ctx.memory.read_cstr(cur)).into_owned();
        wine(&try_set_line(&mut ctx, 0, "English"));
        wine(&try_set_line(&mut ctx, 0, &saved));
        for s in [
            "LC_COLLATE=C;LC_CTYPE=German;LC_MONETARY=C;LC_NUMERIC=C;LC_TIME=English",
            "LC_COLLATE=C;LC_CTYPE=Klingon;LC_MONETARY=C;LC_NUMERIC=C;LC_TIME=C",
            "LC_TIME=German",
            "LC_FOO=C",
        ] {
            wine(&try_set_line(&mut ctx, 0, s));
        }
        wine(&try_set_line(&mut ctx, 5, "German_Germany.1252"));
        // Wine then sets LC_CTYPE to German_Germany.850 (its "mixed" lines): code page 850
        // isn't carried, so it fails here (faked) and LC_CTYPE stays C.
        assert_eq!(set(&mut ctx, 2, "German_Germany.850"), 0);
        wine(&try_set_line(&mut ctx, 0, "C"));
        wine(&try_set_line(&mut ctx, 0, ""));
        show_locale(&mut ctx, "default");
        set(&mut ctx, 0, "C");
        // Back in C, the ctype functions are the C locale's again.
        assert_eq!(isalpha(&mut ctx, 0xe4), 0);
    });
}

/// Microsoft's msvcr71 (run natively on Wine 12's kernel32: deusex-web
/// tools/wineprobe/locale_msvcr71.c --native, probes/locale_msvcr71.ms71.txt) is the first
/// oracle. Its answers for the names and lconvs we model are ours. Where it differs from Wine's
/// msvcrt (fuzzy names: "en" is English_Caribbean, "Germ" German_Austria, "de" and "_Germany"
/// NULL, "German_France" accepted: its own matching over every locale), we follow Wine's, which
/// the probe above pins (issue 0728).
#[test]
fn setlocale_as_microsoft_msvcr71() {
    const MS71: &str = include_str!("probes/locale_msvcr71.ms71.txt");
    assert!(MS71.lines().nth(1).is_some_and(|l| l.ends_with(": native")));
    in_own_process(
        concat!(module_path!(), "::setlocale_as_microsoft_msvcr71"),
        || {
            let mut ctx = big_ctx();
            for name in [
                "English",
                "German",
                "German_Germany.1252",
                "English_United States.1252",
                "english",
                "GERMAN",
                "deu",
                "DEU",
                "enu",
                "de-DE",
                "american",
                "German_Germany",
                "German_Germany.ACP",
                ".1252",
                ".ACP",
                "German_DEU",
                "German_Deutschland",
                "Klingon",
                "German_Germany.1234",
                "English_USA",
                "English_US",
                "C",
                "",
            ] {
                let line = try_set_line(&mut ctx, 0, name);
                super::tests::wine_in(MS71, &line);
                set(&mut ctx, 0, "C");
            }
            for n in ["English", "German"] {
                set(&mut ctx, 0, n);
                let lc = localeconv(&mut ctx);
                let s = |ctx: &Context, i: u32| cstr(ctx, u32_at(ctx, lc + 4 * i));
                let g = u32_at(&ctx, lc + 8);
                let chars: Vec<String> =
                    (40..48).map(|i| i8_at(&ctx, lc + i).to_string()).collect();
                let line = format!(
                    "[{n}] lconv dp=\"{}\" ts=\"{}\" grouping={},{} ics=\"{}\" cs=\"{}\" chars {}",
                    s(&ctx, 0),
                    s(&ctx, 1),
                    i8_at(&ctx, g),
                    i8_at(&ctx, g + 1),
                    s(&ctx, 3),
                    s(&ctx, 4),
                    chars.join(" ")
                );
                super::tests::wine_in(MS71, &line);
            }
            set(&mut ctx, 0, "C");
            set(&mut ctx, 4, "German");
            let all = setlocale(&mut ctx, 0, 0);
            super::tests::wine_in(MS71, &format!("mixed all={}", cstr(&ctx, all)));
        },
    );
}

/// What LC_NUMERIC's decimal point changes (issue 0705): printf's %f/%e/%g/%#.0f/%a and
/// strtod/atof/sscanf, as deusex-web's tools/wineprobe/locale_numeric.c printed them under Wine 12
/// (probes/locale_numeric.wine.txt). (The probe prints its own doubles with %g/%.17g, so under
/// German its lines show ',' too; we print ours the same way through our printf.)
#[test]
fn decimal_point_follows_lc_numeric() {
    const NUMERIC: &str = include_str!("probes/locale_numeric.wine.txt");
    in_own_process(
        concat!(module_path!(), "::decimal_point_follows_lc_numeric"),
        || {
            let mut ctx = big_ctx();
            const BUF: u32 = 0x5000;
            const VA: u32 = 0x5400;
            const FMT: u32 = 0x5800;
            // Our own vsprintf of one format over doubles and ints (8 bytes each double).
            let pf = |ctx: &mut Context, fmt: &str, args: &[f64]| -> String {
                super::tests::put(ctx, FMT, fmt.as_bytes());
                for (i, a) in args.iter().enumerate() {
                    ctx.memory.write::<u64>(VA + 8 * i as u32, a.to_bits());
                }
                vsprintf(ctx, BUF, FMT, VA);
                String::from_utf8_lossy(ctx.memory.read_cstr(BUF)).into_owned()
            };
            for loc in ["C", "English", "German"] {
                set(&mut ctx, 0, loc);
                let p = pf(
                    &mut ctx,
                    "%f|%.2e|%g|%.3g|%#.0f|%a",
                    &[1.5, 1234.5, 0.25, 1e10, 3.0, 1.5],
                );
                super::tests::wine_in(NUMERIC, &format!("[{loc}] printf {p}"));
                for input in ["1,5", "1.5", "1,234.5", "1.234,5", "-0,25e2", ",5"] {
                    let s = super::tests::put(&mut ctx, S, input.as_bytes());
                    let end = 0x5f00;
                    let d = strtod(&mut ctx, s, end);
                    let used = u32_at(&ctx, end) - s;
                    let a = atof(&mut ctx, s);
                    let dt = pf(&mut ctx, "%.17g", &[d]);
                    let at = pf(&mut ctx, "%.17g", &[a]);
                    super::tests::wine_in(
                        NUMERIC,
                        &format!("[{loc}] strtod({input})={dt} used={used} atof={at}"),
                    );
                    // sscanf(input, "%f", &f): a cdecl frame (return, input, format, &f).
                    let fmt = super::tests::put(&mut ctx, 0x5a00, b"%f");
                    let out = 0x5b00;
                    ctx.memory.write::<u32>(out, 0);
                    let saved = ctx.cpu.regs.esp;
                    let frame = 0x6800;
                    ctx.cpu.regs.esp = frame;
                    ctx.memory.write::<u32>(frame, crate::test_util::RET);
                    ctx.memory.write::<u32>(frame + 4, s);
                    ctx.memory.write::<u32>(frame + 8, fmt);
                    ctx.memory.write::<u32>(frame + 12, out);
                    let n = sscanf(&mut ctx);
                    ctx.cpu.regs.esp = saved;
                    let f = f32::from_bits(ctx.memory.read::<u32>(out));
                    let ft = pf(&mut ctx, "%.9g", &[f64::from(f)]);
                    super::tests::wine_in(NUMERIC, &format!("[{loc}] sscanf({input})={n} {ft}"));
                }
            }
            set(&mut ctx, 0, "C");
            set(&mut ctx, 4, "German");
            let p = pf(&mut ctx, "%f", &[2.5]);
            let s = super::tests::put(&mut ctx, S, b"2,5");
            let d = strtod(&mut ctx, s, 0);
            let g = pf(&mut ctx, "%g", &[d]);
            super::tests::wine_in(
                NUMERIC,
                &format!("[C+numeric German] printf {p} strtod(2,5)={g}"),
            );
            set(&mut ctx, 0, "C");
            assert_eq!(pf(&mut ctx, "%.1f", &[0.5]), "0.5");
        },
    );
}
