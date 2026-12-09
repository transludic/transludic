//! Batch 4: functions winapi had without a test (_initterm, __setusermatherr's handler,
//! signal/raise, _vsnwprintf, wprintf). Expected values are the lines deusex-web's
//! tools/wineprobe/msvcrt_batch4.c printed under Wine (probes/msvcrt_batch4.wine.txt).

use std::cell::RefCell;
use std::rc::Rc;

use runtime::Context;

use super::tests::{A, B, C, ctx, errno, putw, set_errno0, w, wine_in};
use super::*;
use crate::test_util::{CALLBACK_C, ON_CALLBACK, in_own_process};

const BATCH4: &str = include_str!("probes/msvcrt_batch4.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(BATCH4, line)
}

/// Route CALLBACK_C calls to `f` (the probe's cdecl callbacks).
fn on_callback(f: impl FnMut(&mut Context, [u32; 5]) + 'static) {
    let mut f = f;
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, args| f(ctx, args)))
    });
}

/// C's %g for the values the probe prints (integers, -1.#IND, 1.#INF).
fn g(v: f64) -> String {
    if v.is_nan() {
        if v.is_sign_negative() {
            "-1.#IND".into()
        } else {
            "1.#QNAN".into()
        }
    } else if v.is_infinite() {
        if v > 0.0 {
            "1.#INF".into()
        } else {
            "-1.#INF".into()
        }
    } else {
        format!("{v}")
    }
}

#[test]
fn initterm_runs_entries_in_order() {
    in_own_process(
        concat!(module_path!(), "::initterm_runs_entries_in_order"),
        || {
            let mut ctx = ctx();
            let log = Rc::new(RefCell::new(String::new()));
            let l = log.clone();
            // Three distinct entries: CALLBACK_C reached through three table slots, told apart by
            // the order of calls (the probe's init_a, init_b, init_c).
            let names = ["a", "b", "c"];
            let count = Rc::new(RefCell::new(0usize));
            let n = count.clone();
            on_callback(move |_ctx, _args| {
                let i = *n.borrow();
                l.borrow_mut().push_str(&format!(" {}", names[i]));
                *n.borrow_mut() = i + 1;
            });
            for (i, f) in [CALLBACK_C, 0, CALLBACK_C, CALLBACK_C, 0]
                .iter()
                .enumerate()
            {
                ctx.memory.write::<u32>(A + 4 * i as u32, *f);
            }
            _initterm(&mut ctx, A, A + 20);
            wine(&format!("_initterm:{}", log.borrow()));
            log.borrow_mut().clear();
            _initterm(&mut ctx, A + 8, A + 8);
            wine(&format!("_initterm(empty):{}|", log.borrow()));
        },
    );
}

#[test]
fn user_matherr_handler() {
    in_own_process(concat!(module_path!(), "::user_matherr_handler"), || {
        let mut ctx = ctx();
        let ret = Rc::new(RefCell::new(1u32));
        let r = ret.clone();
        let seen = Rc::new(RefCell::new(String::new()));
        let s = seen.clone();
        on_callback(move |ctx, args| {
            // struct _exception { int type; char *name; double arg1, arg2, retval; }
            let e = args[0];
            let kind = ctx.memory.read::<i32>(e);
            let name: String = ctx
                .memory
                .read_cstr(ctx.memory.read::<u32>(e + 4))
                .iter()
                .map(|&b| b as char)
                .collect();
            let arg1 = f64::from_bits(ctx.memory.read::<u64>(e + 8));
            let retval = f64::from_bits(ctx.memory.read::<u64>(e + 24));
            *s.borrow_mut() = format!(
                "matherr type={kind} name={name} arg1={} retval={}",
                g(arg1),
                g(retval)
            );
            ctx.memory.write::<u64>(e + 24, 42f64.to_bits());
            ctx.cpu.regs.eax = *r.borrow();
        });
        __setusermatherr(&mut ctx, CALLBACK_C);
        set_errno0(&mut ctx);
        let d = log(&mut ctx, -1.0);
        wine(&seen.borrow());
        wine(&format!(
            "log(-1) handled={} errno={}",
            g(d),
            errno(&mut ctx)
        ));
        *ret.borrow_mut() = 0;
        set_errno0(&mut ctx);
        let d = log(&mut ctx, -1.0);
        wine(&format!(
            "log(-1) unhandled={} errno={}",
            g(d),
            errno(&mut ctx)
        ));
        *ret.borrow_mut() = 1;
        set_errno0(&mut ctx);
        let d = exp(&mut ctx, 1000.0);
        wine(&seen.borrow());
        wine(&format!(
            "exp(1000) handled={} errno={}",
            g(d),
            errno(&mut ctx)
        ));
    });
}

#[test]
fn signal_and_raise() {
    in_own_process(concat!(module_path!(), "::signal_and_raise"), || {
        let mut ctx = ctx();
        let got = Rc::new(RefCell::new(0u32));
        let gg = got.clone();
        on_callback(move |_ctx, args| *gg.borrow_mut() = args[0]);
        let h = CALLBACK_C;
        let prev = signal(&mut ctx, 2, h);
        wine(&format!("signal(SIGINT) prev={prev:08X}"));
        let prev = signal(&mut ctx, 2, h);
        wine(&format!(
            "signal(SIGINT) again prev==on_sig {}",
            (prev == h) as i32
        ));
        set_errno0(&mut ctx);
        let prev = signal(&mut ctx, 99, h);
        wine(&format!("signal(99)={prev:08X} errno={}", errno(&mut ctx)));
        *got.borrow_mut() = 0;
        let r = raise(&mut ctx, 2);
        wine(&format!("raise(SIGINT)={r} got={}", got.borrow()));
        let prev = signal(&mut ctx, 2, 1);
        wine(&format!("after raise handler={prev:08X}"));
        wine(&format!("raise(SIGINT ignored)={}", raise(&mut ctx, 2)));
        wine(&format!("raise(99)={}", raise(&mut ctx, 99)));
        signal(&mut ctx, 15, h);
        *got.borrow_mut() = 0;
        let r = raise(&mut ctx, 15);
        wine(&format!("raise(SIGTERM)={r} got={}", got.borrow()));
    });
}

/// The probe's showw(): the result, then `n` UTF-16 units as %04x followed by '.'.
fn showw(ctx: &Context, tag: &str, r: i32, buf: u32, n: u32) -> String {
    let units: String = (0..n)
        .map(|i| format!("{:04x}.", ctx.memory.read::<u16>(buf + 2 * i)))
        .collect();
    format!("{tag}={r} [{units}]")
}

/// A va_list at C (arguments in 4-byte slots).
fn va(ctx: &mut Context, args: &[u32]) -> u32 {
    for (i, a) in args.iter().enumerate() {
        ctx.memory.write::<u32>(C + 4 * i as u32, *a);
    }
    C
}

#[test]
fn wide_printf() {
    in_own_process(concat!(module_path!(), "::wide_printf"), || {
        let mut ctx = ctx();
        let buf = 0x5000;
        let fill = |ctx: &mut Context| {
            for i in 0..32 {
                ctx.memory.write::<u16>(buf + 2 * i, 0xcccc);
            }
        };
        fill(&mut ctx);
        let fmt = putw(&mut ctx, A, &w("%d|%5s|%-3c|%x"));
        let ab = putw(&mut ctx, B, &w("ab"));
        let list = va(&mut ctx, &[-12i32 as u32, ab, 'z' as u32, 255]);
        let r = _vsnwprintf(&mut ctx, buf, 32, fmt, list);
        wine(&showw(&ctx, "_vsnwprintf", r, buf, r as u32 + 1));
        fill(&mut ctx);
        let fmt = putw(&mut ctx, A, &w("%s"));
        let abcdef = putw(&mut ctx, B, &w("abcdef"));
        let list = va(&mut ctx, &[abcdef]);
        let r = _vsnwprintf(&mut ctx, buf, 4, fmt, list);
        wine(&showw(&ctx, "_vsnwprintf(trunc)", r, buf, 5));
        fill(&mut ctx);
        let r = _vsnwprintf(&mut ctx, buf, 6, fmt, list);
        wine(&showw(&ctx, "_vsnwprintf(exact)", r, buf, 7));
        fill(&mut ctx);
        let fmt = putw(&mut ctx, A, &w("%hs %ls %S"));
        let nar = super::tests::put(&mut ctx, B, b"nar");
        let wid = putw(&mut ctx, B + 0x10, &w("wid"));
        let big = super::tests::put(&mut ctx, B + 0x20, b"big");
        let list = va(&mut ctx, &[nar, wid, big]);
        let r = _vsnwprintf(&mut ctx, buf, 32, fmt, list);
        wine(&showw(&ctx, "_vsnwprintf(hs ls S)", r, buf, r as u32 + 1));
        // wprintf(L"w%d\n", 7): a cdecl frame at esp (RET, then the arguments).
        let fmt = putw(&mut ctx, A, &w("w%d\n"));
        let esp = 0x7000;
        ctx.cpu.regs.esp = esp;
        ctx.memory.write::<u32>(esp, crate::test_util::RET);
        ctx.memory.write::<u32>(esp + 4, fmt);
        ctx.memory.write::<u32>(esp + 8, 7);
        wine(&format!("wprintf={}", wprintf(&mut ctx)));
    });
}

/// A process variable with characters inside and outside code page 1252: getenv gives its ANSI
/// bytes ('?' for what 1252 lacks), _wgetenv its own UTF-16 text.
#[test]
fn process_environment_code_page() {
    in_own_process(
        concat!(module_path!(), "::process_environment_code_page"),
        || {
            let mut ctx = ctx();
            crate::kernel32::env_set("CRTCOV_U", Some("h\u{e9}\u{4e2d}\u{20ac}".into()));
            let name = super::tests::put(&mut ctx, A, b"CRTCOV_U");
            let v = getenv(&mut ctx, name);
            let bytes: String = ctx
                .memory
                .read_cstr(v)
                .iter()
                .map(|b| format!("{b:02x}."))
                .collect();
            wine(&format!("getenv(CRTCOV_U)={bytes}"));
            let wname = putw(&mut ctx, B, &w("CRTCOV_U"));
            let wv = _wgetenv(&mut ctx, wname);
            let units: String = (0..)
                .map(|i| ctx.memory.read::<u16>(wv + 2 * i))
                .take_while(|&u| u != 0)
                .map(|u| format!("{u:04x}."))
                .collect();
            wine(&format!("_wgetenv(CRTCOV_U)={units}"));
        },
    );
}
