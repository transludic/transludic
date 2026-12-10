//! msvcrt cases outside stdio/startup that no test covered (tools/mutation_check.py survivors,
//! deusex-web coverage/mutation-2026-12-09.json): heap block headers and reuse, ldexp/_nextafter,
//! the _matherr record, printf/scanf's I32/I64 prefixes, strtok, strtol/strtoul's limits, wcslen,
//! _memicmp, wctomb, _wsplitpath's size limit and the _iob data export. Expected values are the
//! lines deusex-web's tools/wineprobe/msvcrt_mutants_misc.c printed under Wine 12
//! (probes/msvcrt_mutants_misc.wine.txt). Found by: mutation.

use runtime::Context;

use super::tests::{A, B, C, D, E, ctx, errno, get, put, putw, set_errno0, w, wine_in};
use super::*;
use crate::test_util::{CALLBACK_C, ON_CALLBACK, in_own_process};

const PROBE: &str = include_str!("probes/msvcrt_mutants_misc.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(PROBE, line)
}

/// A cdecl call frame for a variadic export: 32-bit words, an i64 as two.
enum Arg {
    U(u32),
    L(i64),
}

fn frame(ctx: &mut Context, args: &[Arg]) {
    let base = 0x7000;
    ctx.cpu.regs.esp = base;
    ctx.memory.write::<u32>(base, crate::test_util::RET);
    let mut at = base + 4;
    for a in args {
        match *a {
            Arg::U(v) => {
                ctx.memory.write::<u32>(at, v);
                at += 4;
            }
            Arg::L(v) => {
                ctx.memory.write::<i64>(at, v);
                at += 8;
            }
        }
    }
}

/// realloc keeps a block's bytes; _strdup's block is the string and its NUL; a block operator
/// delete or delete[] freed is the next allocation of its size.
#[test]
fn heap_blocks_and_reuse() {
    in_own_process(concat!(module_path!(), "::heap_blocks_and_reuse"), || {
        let mut ctx = ctx();
        let p = malloc(&mut ctx, 16);
        ctx.memory[p..][..16].fill(0xab);
        let q = realloc(&mut ctx, p, 64);
        let kept = ctx.memory[q..][..16].iter().filter(|&&b| b == 0xab).count();
        wine(&format!(
            "realloc(16->64) kept={kept} msize={}",
            _msize(&mut ctx, q)
        ));
        free(&mut ctx, q);
        let s = put(&mut ctx, A, b"hello");
        let p = _strdup(&mut ctx, s);
        wine(&format!("_strdup msize={}", _msize(&mut ctx, p)));
        free(&mut ctx, p);

        let p = __2_YAPAXI_Z(&mut ctx, 40);
        __3_YAXPAX_Z(&mut ctx, p);
        let q = malloc(&mut ctx, 40);
        wine(&format!(
            "operator delete then malloc same={}",
            (p == q) as i32
        ));
        free(&mut ctx, q);
        let p = __2_YAPAXI_Z(&mut ctx, 48);
        ___V_YAXPAX_Z(&mut ctx, p);
        let q = malloc(&mut ctx, 48);
        wine(&format!(
            "operator delete[] then malloc same={}",
            (p == q) as i32
        ));
        free(&mut ctx, q);
    });
}

/// ldexp of 0 and an underflow; _nextafter toward, away from and across zero; the _exception
/// record sqrt(-1), exp(1000), pow(-1, 0.5) and ldexp's underflow hand the user's _matherr
/// (type, arg1, arg2), and ldexp(0, 5) calls no handler.
#[test]
fn ldexp_nextafter_matherr() {
    in_own_process(concat!(module_path!(), "::ldexp_nextafter_matherr"), || {
        let mut ctx = ctx();
        for (x, e, line) in [(0.0, 5, "ldexp(0,5)"), (1.0, -2000, "ldexp(1,-2000)")] {
            set_errno0(&mut ctx);
            let d = ldexp(&mut ctx, x, e);
            wine(&format!(
                "{line}={:016x} errno={}",
                d.to_bits(),
                errno(&mut ctx)
            ));
        }
        for (x, y, line) in [
            (1.0, 1.0, "_nextafter(1,1)"),
            (-1.0, 1.0, "_nextafter(-1,1)"),
            (1.0, -1.0, "_nextafter(1,-1)"),
            (2.0, 1.0, "_nextafter(2,1)"),
            (-2.0, -3.0, "_nextafter(-2,-3)"),
        ] {
            let d = _nextafter(&mut ctx, x, y);
            wine(&format!("{line}={:016x}", d.to_bits()));
        }

        // struct _exception { int type; char *name; double arg1, arg2, retval; } in 32-bit code.
        let seen = std::rc::Rc::new(std::cell::Cell::new((0i32, 0u64)));
        let arg2 = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let (s, s2) = (seen.clone(), arg2.clone());
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |ctx, addr, args| {
                if addr == CALLBACK_C {
                    let e = args[0];
                    s.set((ctx.memory.read::<i32>(e), ctx.memory.read::<u64>(e + 8)));
                    s2.set(ctx.memory.read::<u64>(e + 16));
                }
                ctx.cpu.regs.eax = 0;
            }))
        });
        __setusermatherr(&mut ctx, CALLBACK_C);
        sqrt(&mut ctx, -1.0);
        let (t, a1) = seen.get();
        wine(&format!("sqrt(-1) matherr type={t} arg1={a1:016x}"));
        seen.set((0, 0));
        exp(&mut ctx, 1000.0);
        let (t, a1) = seen.get();
        wine(&format!("exp(1000) matherr type={t} arg1={a1:016x}"));
        seen.set((0, 0));
        arg2.set(0);
        pow(&mut ctx, -1.0, 0.5);
        let (t, a1) = seen.get();
        wine(&format!(
            "pow(-1,0.5) matherr type={t} arg1={a1:016x} arg2={:016x}",
            arg2.get()
        ));
        for (e, line) in [(5, "ldexp(0,5)"), (-2000, "ldexp(1,-2000)")] {
            seen.set((0, 0));
            ldexp(&mut ctx, if e > 0 { 0.0 } else { 1.0 }, e);
            wine(&format!("{line} matherr type={}", seen.get().0));
        }
        __setusermatherr(&mut ctx, 0);
        // _cabs is sqrt(x * x + y * y), as Wine's: 3e200, 4e200 overflows to an infinity there too.
        let d = _cabs(&mut ctx, 3e200, 4e200);
        wine(&format!("_cabs(3e200,4e200)={:016x}", d.to_bits()));
    });
}

/// printf's I32/I64 size prefixes ("I3" is no prefix: printed as text), and a wide string with a
/// character above 0xff in a narrow printf (-1).
#[test]
fn printf_size_prefixes_and_wide_strings() {
    in_own_process(
        concat!(module_path!(), "::printf_size_prefixes_and_wide_strings"),
        || {
            use Arg::*;
            let mut ctx = ctx();
            let buf = E;
            let f = put(&mut ctx, A, b"%I32d|%I64d|%I32x");
            frame(&mut ctx, &[U(buf), U(600), U(f), U(5), L(7), U(255)]);
            let r = _snprintf(&mut ctx);
            wine(&format!("_snprintf I32/I64={r} [{}]", get(&ctx, buf)));
            let f = put(&mut ctx, A, b"%I3d|");
            frame(&mut ctx, &[U(buf), U(600), U(f), U(5)]);
            let r = _snprintf(&mut ctx);
            wine(&format!("_snprintf I3={r} [{}]", get(&ctx, buf)));

            let f = put(&mut ctx, A, b"[%ls]");
            let ws = putw(&mut ctx, B, &[u16::from(b'a'), 0x100, u16::from(b'b')]);
            frame(&mut ctx, &[U(buf), U(f), U(ws)]);
            wine(&format!("sprintf ls above ff={}", sprintf(&mut ctx)));
            let ws = putw(&mut ctx, B, &[u16::from(b'a'), 0xff, u16::from(b'b')]);
            frame(&mut ctx, &[U(buf), U(f), U(ws)]);
            let r = sprintf(&mut ctx);
            wine(&format!("sprintf ls ff={r} [{}]", get(&ctx, buf)));
        },
    );
}

/// sscanf's I64/I32 size prefixes ("I3" reads as a plain %d).
#[test]
fn sscanf_size_prefixes() {
    in_own_process(concat!(module_path!(), "::sscanf_size_prefixes"), || {
        use Arg::*;
        let mut ctx = ctx();
        let (p64, p32) = (0x5000, 0x5010);
        // All ones first: %I64d must write the whole 64 bits.
        ctx.memory.write::<i64>(p64, -1);
        ctx.memory.write::<i32>(p32, 0);
        let i = put(&mut ctx, A, b"12 34");
        let f = put(&mut ctx, B, b"%I64d %I32d");
        frame(&mut ctx, &[U(i), U(f), U(p64), U(p32)]);
        let n = sscanf(&mut ctx);
        wine(&format!(
            "sscanf I64/I32={n} {} {}",
            ctx.memory.read::<i64>(p64),
            ctx.memory.read::<i32>(p32)
        ));
        ctx.memory.write::<i32>(p32, 0);
        let i = put(&mut ctx, A, b"56");
        let f = put(&mut ctx, B, b"%I3d");
        frame(&mut ctx, &[U(i), U(f), U(p32)]);
        let n = sscanf(&mut ctx);
        wine(&format!("sscanf I3={n} {}", ctx.memory.read::<i32>(p32)));
        // %I32d has no width: all 33 digits are its number, and %d gets the 9.
        let (pa, pb) = (0x5020, 0x5030);
        ctx.memory.write::<i32>(pa, -1);
        ctx.memory.write::<i32>(pb, -1);
        let i = put(&mut ctx, A, b"000000000000000000000000000000007 9");
        let f = put(&mut ctx, B, b"%I32d%d");
        frame(&mut ctx, &[U(i), U(f), U(pa), U(pb)]);
        let n = sscanf(&mut ctx);
        wine(&format!(
            "sscanf I32 33 digits={n} {} {}",
            ctx.memory.read::<i32>(pa),
            ctx.memory.read::<i32>(pb)
        ));
    });
}

/// strtok over empty fields; strtoul/strtol at and one past their limits; wcslen; _memicmp of
/// bytes above 0x7f; wctomb of 0xff and 0x100; _stricmp/_strnicmp.
#[test]
fn string_cases() {
    in_own_process(concat!(module_path!(), "::string_cases"), || {
        let mut ctx = ctx();
        let s = put(&mut ctx, A, b"a,,b,c");
        let delim = put(&mut ctx, B, b",");
        let t = strtok(&mut ctx, s, delim);
        wine(&format!("strtok 1={}", get(&ctx, t)));
        let t = strtok(&mut ctx, 0, delim);
        wine(&format!("strtok 2={}", get(&ctx, t)));
        let t = strtok(&mut ctx, 0, delim);
        wine(&format!("strtok 3={}", get(&ctx, t)));
        let t = strtok(&mut ctx, 0, delim);
        wine(&format!("strtok 4={}", (t == 0) as i32));
        let s = put(&mut ctx, A, b"ab,,cde,f");
        let t = strtok(&mut ctx, s, delim);
        wine(&format!("strtok long 1={}", get(&ctx, t)));
        let t = strtok(&mut ctx, 0, delim);
        wine(&format!("strtok long 2={}", get(&ctx, t)));
        let t = strtok(&mut ctx, 0, delim);
        wine(&format!("strtok long 3={}", get(&ctx, t)));
        for (n, line) in [
            ("9223372036854775807", "_strtoi64(max)"),
            ("9223372036854775808", "_strtoi64(max+1)"),
            ("-9223372036854775809", "_strtoi64(min-1)"),
        ] {
            let s = put(&mut ctx, A, n.as_bytes());
            set_errno0(&mut ctx);
            let r = _strtoi64(&mut ctx, s, 0, 10);
            wine(&format!("{line}={r} errno={}", errno(&mut ctx)));
        }

        for n in ["4294967295", "4294967296"] {
            let s = put(&mut ctx, A, n.as_bytes());
            set_errno0(&mut ctx);
            let r = strtoul(&mut ctx, s, 0, 10);
            wine(&format!("strtoul({n})={r} errno={}", errno(&mut ctx)));
        }
        for n in ["2147483647", "2147483648", "-2147483649"] {
            let s = put(&mut ctx, A, n.as_bytes());
            set_errno0(&mut ctx);
            let r = strtol(&mut ctx, s, 0, 10);
            wine(&format!("strtol({n})={r} errno={}", errno(&mut ctx)));
        }

        let abc = putw(&mut ctx, C, &w("abc"));
        let empty = putw(&mut ctx, D, &[]);
        wine(&format!(
            "wcslen(abc)={} wcslen()={}",
            wcslen(&mut ctx, abc),
            wcslen(&mut ctx, empty)
        ));

        let (e4, c4, a41, e1) = (
            put(&mut ctx, A, b"\xe4"),
            put(&mut ctx, A + 8, b"\xc4"),
            put(&mut ctx, A + 16, b"A"),
            put(&mut ctx, A + 24, b"\xe1"),
        );
        let r1 = _memicmp(&mut ctx, e4, c4, 1);
        let r2 = _memicmp(&mut ctx, a41, e1, 1);
        let r3 = _memicmp(&mut ctx, e1, a41, 1);
        wine(&format!(
            "_memicmp(e4,c4)={r1} _memicmp(41,e1)={r2} _memicmp(e1,41)={r3}"
        ));
        let a61 = put(&mut ctx, A + 32, b"a");
        for (x, y, line) in [
            (a41, e1, "_memicmp(41,e1)"),
            (e1, a41, "_memicmp(e1,41)"),
            (a61, a41, "_memicmp(61,41)"),
        ] {
            set_errno0(&mut ctx);
            _memicmp(&mut ctx, x, y, 1);
            wine(&format!("{line} errno={}", errno(&mut ctx)));
        }

        let n = wctomb(&mut ctx, B, 0xff);
        wine(&format!(
            "wctomb(ff)={n} byte={:02x}",
            ctx.memory.read::<u8>(B)
        ));
        wine(&format!("wctomb(100)={}", wctomb(&mut ctx, B, 0x100)));

        let (abc, abd) = (put(&mut ctx, A, b"abc"), put(&mut ctx, B, b"ABD"));
        let r1 = _stricmp(&mut ctx, abc, abd);
        let r2 = _strnicmp(&mut ctx, abc, abd, 2);
        wine(&format!("_stricmp(abc,ABD)={r1} _strnicmp(abc,ABD,2)={r2}"));
    });
}

/// _wsplitpath: a 256-character file name doesn't fit _MAX_FNAME (every part comes back empty,
/// ERANGE); 255 characters do.
#[test]
fn wsplitpath_fname_limit() {
    in_own_process(concat!(module_path!(), "::wsplitpath_fname_limit"), || {
        let mut ctx = ctx();
        let (drv, dir, fname, ext) = (0x5000, 0x5100, 0x5400, 0x5800);
        let path = 0x6000;
        let mut p = w("c:\\d\\");
        p.extend(std::iter::repeat_n(u16::from(b'f'), 256));
        p.extend(w(".e"));
        putw(&mut ctx, path, &p);
        for at in [drv, dir, fname, ext] {
            ctx.memory.write::<u16>(at, u16::from(b'x'));
        }
        set_errno0(&mut ctx);
        _wsplitpath(&mut ctx, path, drv, dir, fname, ext);
        let len = |ctx: &Context, at: u32| ctx.memory.read_wstr(at).into_vec().len();
        wine(&format!(
            "_wsplitpath(fname 256) fname={} ext={} dir={} drv={} errno={}",
            len(&ctx, fname),
            len(&ctx, ext),
            len(&ctx, dir),
            len(&ctx, drv),
            errno(&mut ctx)
        ));
        let mut p = w("c:\\d\\");
        p.extend(std::iter::repeat_n(u16::from(b'f'), 255));
        p.extend(w(".e"));
        putw(&mut ctx, path, &p);
        _wsplitpath(&mut ctx, path, drv, dir, fname, ext);
        wine(&format!(
            "_wsplitpath(fname 255) fname={} ext={}",
            len(&ctx, fname),
            len(&ctx, ext)
        ));
    });
}

/// The _iob data export is __iob_func's array.
#[test]
fn iob_data_export() {
    in_own_process(concat!(module_path!(), "::iob_data_export"), || {
        let mut ctx = ctx();
        let export = data_export(&mut ctx, "_iob");
        let func = __iob_func(&mut ctx);
        wine(&format!(
            "_iob export==__iob_func={}",
            (export == Some(func)) as i32
        ));
    });
}
