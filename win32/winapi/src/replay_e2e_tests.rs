//! The replay corpus end to end: a small guest function, entered as a TC_HOOK translation enters
//! (runtime::entry_hook first), is captured by the real capture hook (fork, record, verify,
//! write), then replayed from the files in a child per run. The negative runs play a code
//! generator that gets the function wrong in one way each; every one must fail its entry with
//! its own reason (never "crash or timeout": an assert on the reason, not on FAIL).

use super::*;
use runtime::{CPU, Cont, Memory};

/// The guest function and the builtin it calls (program-wide addresses).
const FN: u32 = 0x40_1000;
const BI: u32 = 0x7f00_0010;
/// Where the function returns to (the sentinel run_to_return stops at).
const RET: u32 = 0xdead_0000;
/// Its argument: a pointer to { in, out, spare }.
const DATA: u32 = 0x1_0000;
/// Where the builtin writes.
const OUT: u32 = 0x1_2000;
/// Pages the capture never touches.
const UNREC: u32 = 0x18_0000;
const STRAY: u32 = 0x19_0000;

/// What the guest function does wrong in this run (the tests set it before each fork).
static MODE: AtomicU32 = AtomicU32::new(OK);
/// Runs of the function in this process (forked children inherit it).
static RUNS: AtomicU32 = AtomicU32::new(0);
const OK: u32 = 0;
const READ_UNRECORDED: u32 = 1;
const WRITE_UNRECORDED: u32 = 2;
const WRONG_ARG: u32 = 3;
const EXTRA_CALL: u32 = 4;
const SKIP_CALL: u32 = 5;
const WRONG_ON_LATER_RUN: u32 = 6;
const WRITE_RECORDED_READ_PAGE: u32 = 7;

fn builtin(ctx: &mut Context) -> Cont {
    let _ret = ctx.pop32();
    let a = ctx.pop32();
    ctx.memory.write::<u32>(OUT, a.wrapping_add(7));
    ctx.cpu.regs.eax = a.wrapping_mul(2);
    Cont(builtin, 0)
}

/// stdcall f(p): p[1] = 3 * builtin(p[0]); returns builtin(p[0]) + p[0].
fn guest(ctx: &mut Context, _entry: u32) -> u32 {
    if let Some(r) = runtime::entry_hook(ctx, FN) {
        return r;
    }
    let mode = MODE.load(Relaxed);
    let run = RUNS.fetch_add(1, Relaxed);
    let p = ctx.memory.read::<u32>(ctx.cpu.regs.esp.wrapping_add(4));
    let v = ctx.memory.read::<u32>(p);
    if mode == READ_UNRECORDED {
        let _ = ctx.memory.read::<u32>(UNREC);
    }
    if mode == WRITE_UNRECORDED {
        ctx.memory.write::<u32>(STRAY, 1);
    }
    let arg = if mode == WRONG_ARG { v ^ 1 } else { v };
    let n = match mode {
        EXTRA_CALL => 2,
        SKIP_CALL => 0,
        _ => 1,
    };
    let mut r = 0;
    for _ in 0..n {
        ctx.push32(arg);
        ctx.push32(FN + 0x20);
        let back = ctx.dispatch(BI);
        assert_eq!(back, FN + 0x20);
        r = ctx.cpu.regs.eax;
    }
    let mut out = r.wrapping_mul(3);
    // A JIT that tiers up after the first run and gets the second wrong.
    if mode == WRONG_ON_LATER_RUN && run >= 1 {
        out ^= 0x100;
    }
    ctx.memory.write::<u32>(p.wrapping_add(4), out);
    if mode == WRITE_RECORDED_READ_PAGE {
        // A page the capture only read (the function's data page): caught by the compare.
        ctx.memory.write::<u32>(p.wrapping_add(8), 0x55);
    }
    ctx.cpu.regs.eax = r.wrapping_add(v);
    let ret = ctx.pop32();
    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4);
    ret
}

fn context() -> Context {
    let blocks: &'static [(u32, ContFn)] = Box::leak(Box::new([(BI, builtin as ContFn)]));
    let funcs: &'static [(u32, runtime::FuncFn)] =
        Box::leak(Box::new([(FN, guest as runtime::FuncFn)]));
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x20_0000),
        blocks,
        funcs,
    );
    ctx.memory.write::<u32>(DATA, 5);
    ctx.memory.write::<u32>(UNREC, 0x1234);
    ctx
}

/// Call the function as its caller would: push p, push the return address, enter it.
fn call(ctx: &mut Context) -> u32 {
    ctx.cpu.regs.esp = 0x1f_0000;
    ctx.push32(DATA);
    ctx.push32(RET);
    crate::hookbench::run_to_return(ctx, FN, RET)
}

fn replay(ctx: &mut Context, dir: &str, file: &str, mode: u32) -> String {
    MODE.store(mode, Relaxed);
    RUNS.store(0, Relaxed);
    let out = crate::hookbench::in_child(|fd| {
        let line = replay_child(ctx, fd, dir, file, 3, true);
        crate::hookbench::write_all(fd, line.as_bytes());
    });
    MODE.store(OK, Relaxed);
    match out.map(|o| String::from_utf8_lossy(&o).to_string()) {
        Err(why) => why,
        Ok(s) if s.is_empty() => "crash or timeout".into(),
        Ok(s) => s,
    }
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// In a test process of its own: the capture forks, and in the full test process (2780
/// tests' threads and memory) fork fails with ENOMEM (issue 2364).
#[test]
fn capture_then_replay() {
    crate::test_util::in_own_process(concat!(module_path!(), "::capture_then_replay"), || {
        let dir = std::env::temp_dir()
            .join(format!("theseus-replay-e2e-{}", std::process::id()))
            .to_string_lossy()
            .to_string();
        let _ = std::fs::remove_dir_all(&dir);
        install_cfg(CaptureCfg {
            dir: dir.clone(),
            k: 100,
            after: 0,
            gap: 0,
            site: 100,
            fns: vec![FN],
        });
        TEST_PURE.store(builtin as ContFn as usize, Relaxed);
        let mut ctx = context();

        // Capture: the hook forks at the entry; the parent then runs the call for real.
        assert_eq!(call(&mut ctx), RET);
        assert_eq!(ctx.memory.read::<u32>(DATA + 4), 30);
        assert_eq!(ctx.memory.read::<u32>(OUT), 12);
        assert_eq!(ctx.cpu.regs.eax, 15);
        let log = read(&format!("{dir}/capture.log"));
        assert!(
            log.contains("401000 ret dead0000 ok 0: "),
            "capture.log: {log}"
        );
        let file = format!("{dir}/entries/00401000-0.txt");
        let (e, _) = load(&dir, &file).expect("the entry");
        assert_eq!(e.calls.len(), 1);
        assert_eq!(e.calls.first().map(|c| c.args[0]), Some(5));
        // The sampled call isn't nested in itself.
        assert!(e.nested.is_empty(), "nested {:x?}", e.nested);
        // Only the pages it touched: not the one it never read.
        assert!(
            e.pages
                .iter()
                .all(|(a, l, _)| !(*a..a + l).contains(&UNREC))
        );

        // A second capture into the same dir (its sample numbers start at 0 again) adds an entry
        // rather than overwriting the first.
        if let Some((_, st)) = CAPTURE.get() {
            st.iter().for_each(|s| s.taken.store(0, Relaxed));
        }
        ctx.memory.write::<u32>(DATA, 5);
        assert_eq!(call(&mut ctx), RET);
        let log = read(&format!("{dir}/capture.log"));
        assert!(log.contains("ok 1: "), "capture.log: {log}");

        // Replay matches, every run.
        let r = replay(&mut ctx, &dir, &file, OK);
        assert!(r.contains("00401000-0 ok "), "{r}");

        // Each wrong generator fails, for its own reason.
        let cases = [
            (READ_UNRECORDED, "FAIL unrecorded page at 180000"),
            (
                WRITE_UNRECORDED,
                "FAIL stray write to unrecorded page at 190000",
            ),
            (
                WRONG_ARG,
                "FAIL builtin call 0: 7f000010 from 401020 stack argument 0 4, recorded 5",
            ),
            (
                EXTRA_CALL,
                "FAIL extra builtin call 1: 7f000010 from 401020",
            ),
            (SKIP_CALL, "FAIL made 0 of 1 builtin calls (run 0)"),
            (WRONG_ON_LATER_RUN, "FAIL mismatch (run 1): memory 10005"),
            (
                WRITE_RECORDED_READ_PAGE,
                "FAIL mismatch (run 0): memory 10008",
            ),
        ];
        for (mode, want) in cases {
            let r = replay(&mut ctx, &dir, &file, mode);
            assert!(r.contains(want), "mode {mode}: {r} (want {want})");
        }

        // Capture refuses a builtin not known to be I/O-free, without running it.
        TEST_PURE.store(0, Relaxed);
        ctx.memory.write::<u32>(DATA, 5);
        ctx.memory.write::<u32>(OUT, 0);
        assert_eq!(call(&mut ctx), RET);
        let log = read(&format!("{dir}/capture.log"));
        assert!(
            log.contains("drop impure builtin 7f000010 from 401020"),
            "capture.log: {log}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    });
}
