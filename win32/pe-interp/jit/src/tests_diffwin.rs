//! The difftest's window (diffwin.rs): THESEUS_JIT_DIFF_FROM's forms, when it opens, that the
//! hook interprets (compiles and compares nothing) before it and compares after it, and that
//! THESEUS_JIT_DIFF_UNTIL ends the run with the report. The hook and install are process-wide,
//! so those run in a child process.

use std::sync::atomic::Ordering::Relaxed;

use iced_x86::code_asm::*;

use crate::diffwin::{From, due, parse_from};
use crate::tests_exec::{CODE, DONE, STACK, case, put, test_ctx};
use crate::{COMPILES, DIFF_BAD, DIFF_RUNS, hook};

#[test]
fn from_forms() {
    assert_eq!(parse_from("900"), Some(From::Frame(900)));
    assert_eq!(parse_from(" 0 "), Some(From::Frame(0)));
    assert_eq!(parse_from("m300"), Some(From::AfterMatch(300)));
    assert_eq!(parse_from("m0"), Some(From::AfterMatch(0)));
    for bad in ["", "m", "x12", "-3", "m-1", "12m"] {
        assert_eq!(parse_from(bad), None, "{bad:?}");
    }
}

#[test]
fn opens_when_due() {
    assert!(!due(From::Frame(10), 9, None));
    assert!(due(From::Frame(10), 10, None));
    assert!(due(From::Frame(0), 0, None));
    // After the match: never before one, then n frames on from it.
    assert!(!due(From::AfterMatch(0), 1000, None));
    assert!(!due(From::AfterMatch(5), 14, Some(10)));
    assert!(due(From::AfterMatch(5), 15, Some(10)));
    assert!(due(From::AfterMatch(u64::MAX), u64::MAX, Some(1)));
}

fn child(name: &str, env: &[(&str, &str)]) -> std::process::Output {
    let mut c = std::process::Command::new(std::env::current_exe().expect("test binary"));
    c.args(["--exact", name, "--test-threads=1", "--nocapture"])
        .env("JIT_DIFFWIN_CHILD", "1")
        .env("THESEUS_JIT", "2")
        .env("THESEUS_JIT_SYNC", "1")
        .env("THESEUS_JIT_HOT", "1");
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().expect("child test")
}

/// One loop region, entered through the hook from a fresh state; whether the hook ran it.
fn enter(ctx: &mut runtime::Context) -> bool {
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ebx, r.ecx, r.esp) = (1, 2, 3, STACK);
    ctx.memory.write::<u32>(STACK, DONE);
    hook(ctx, CODE).is_some()
}

fn region(ctx: &mut runtime::Context) {
    let (name, f) = case("loop", |a| {
        let mut l = a.create_label();
        a.set_label(&mut l)?;
        a.add(eax, ebx)?;
        a.dec(ecx)?;
        a.jne(l)?;
        a.ret()
    });
    put(ctx, CODE, &name, &f);
}

/// THESEUS_JIT_DIFF_FROM=m2: before the first pixel match, and for 2 frames after it, the hook
/// declines with nothing compiled or compared; then the region compiles and every run is
/// compared (0 mismatched).
#[test]
fn hook_waits_for_window() {
    if std::env::var_os("JIT_DIFFWIN_CHILD").is_some() {
        let mut ctx = test_ctx(1);
        region(&mut ctx);
        crate::install();
        let f = runtime::interrupt::frame_presented;
        f();
        for _ in 0..50 {
            assert!(!enter(&mut ctx), "ran before any match");
        }
        runtime::interrupt::input_matched();
        f();
        for _ in 0..50 {
            assert!(!enter(&mut ctx), "ran 1 frame after the match");
        }
        assert_eq!(COMPILES.load(Relaxed), 0, "compiled before the window");
        assert_eq!(DIFF_RUNS.load(Relaxed), 0, "compared before the window");
        f();
        assert!((0..10).any(|_| enter(&mut ctx)), "never ran in the window");
        let runs = DIFF_RUNS.load(Relaxed);
        assert!(runs > 0, "ran uncompared in the window");
        for _ in 0..5 {
            assert!(enter(&mut ctx));
        }
        assert_eq!(
            DIFF_RUNS.load(Relaxed),
            runs + 5,
            "a run in the window not compared"
        );
        assert_eq!(DIFF_BAD.load(Relaxed), 0);
        return;
    }
    let out = child(
        "tests_diffwin::hook_waits_for_window",
        &[("THESEUS_JIT_DIFF_FROM", "m2")],
    );
    let so = String::from_utf8_lossy(&out.stdout);
    let se = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && so.contains("1 passed"),
        "child: {so} {se}"
    );
    assert!(
        se.contains("jit difftest: window open at frame 3, ")
            && se.contains("(first input match at frame 1)"),
        "no switch line: {se}"
    );
}

/// THESEUS_JIT_DIFF_UNTIL=1: past one second, the deadline exits 0 and the report names the
/// window ("never opened" here, as no frame reaches it).
#[test]
fn until_exits_with_report() {
    if std::env::var_os("JIT_DIFFWIN_CHILD").is_some() {
        let mut ctx = test_ctx(1);
        region(&mut ctx);
        crate::install();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        // The deadline is looked at every 2^16 hook asks.
        for _ in 0..(1 << 17) {
            assert!(!enter(&mut ctx), "ran before the window");
        }
        panic!("didn't exit at THESEUS_JIT_DIFF_UNTIL");
    }
    let out = child(
        "tests_diffwin::until_exits_with_report",
        &[
            ("THESEUS_JIT_DIFF_FROM", "1000"),
            ("THESEUS_JIT_DIFF_UNTIL", "1"),
        ],
    );
    let se = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "child failed: {se}");
    assert!(
        se.contains("THESEUS_JIT_DIFF_UNTIL 1 s reached at frame 0: exiting")
            && se.contains("jit difftest window: never opened (frame 0, ")
            && se.contains("difftest 0 compared, 0 mismatched in 0 regions"),
        "no exit report: {se}"
    );
}
