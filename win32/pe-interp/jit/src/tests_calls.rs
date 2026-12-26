//! The calling form's table (calls.rs): each target's row is compiled by llc and read as machine
//! code, and the host's is run. What the rows promise: a guest register comes back in the host
//! register it went in, a call saves nothing, its return address is one compare, a jump to
//! another function is a host jump.

use std::process::Command;

use runtime::exit_kind::{EXIT_JUMP, EXIT_RET, EXIT_UNWIND, unpack};
use runtime::{CPU, Context, Memory};

use crate::calls::{ARM64, Args, How, Leave, REGS, ROWS, Row, WASM32, X86_64};
use crate::tests_ir::tool;
use crate::tests_tcexec_fns::{CODE, SPAN, STACK, init, load, stubs};

const NEXT: u32 = CODE + 0x10;
const CALLEE: u32 = CODE + SPAN;
const OTHER: u32 = CALLEE + SPAN;

const EDI: usize = 5;
const ESP: usize = 6;

fn own() -> [String; 8] {
    REGS.map(|r| format!("%{r}"))
}

fn args<'a>(regs: &'a [String; 8], st: &'a str, mem: &'a str, pc: &'a str) -> Args<'a> {
    Args {
        regs: regs.each_ref().map(|r| r.as_str()),
        st,
        mem,
        pc,
    }
}

/// `ret`: normal return (word 0), advancing ESP past the return address without loading it.
fn return_body(row: &Row, name: &str) -> String {
    let mut s = row.define(name);
    s += "  %up = add i32 %esp, 4\n";
    let mut regs = own();
    regs[ESP] = "%up".into();
    s += &row.ret_normal("o", &args(&regs, "%st", "%mem", "0"), "poison");
    s + "}\n"
}

/// call CALLEE; NEXT: add eax, ebx; jmp OTHER. Returned with any non-zero word: pass it up
/// as-is (with the callee's registers and f64).
fn call_body(row: &Row, name: &str, callee: &str, other: &str) -> String {
    let mut s = row.define(name);
    s += &format!(
        "  %down = add i32 %esp, -4\n  %z = zext i32 %down to i64\n  %p = getelementptr i8, ptr %mem, i64 %z\n  store i32 {NEXT}, ptr %p, align 1\n"
    );
    let mut regs = own();
    regs[ESP] = "%down".into();
    let pc = CALLEE.to_string();
    s += &row.call("c", How::Call, callee, &args(&regs, "%st", "%mem", &pc));
    let (text, r) = row.results("c", "%st", "%mem");
    s += &text;
    s += &row.returned("c");
    s += "  br i1 %chere, label %on, label %cold\non:\n";
    s += &format!("  %sum = add i32 {}, {}\n", r.regs[0], r.regs[3]);
    let mut regs = r.regs.clone();
    regs[0] = "%sum".into();
    let pc = OTHER.to_string();
    s += &row.call("t", How::Jump, other, &args(&regs, &r.st, &r.mem, &pc));
    s += "cold:\n";
    s += &row.word("c");
    s += &row.ret_word("x", &args(&r.regs, &r.st, &r.mem, "0"), "%cw64", &r.fp);
    s + "}\n"
}

/// The machine code of `ll`'s functions for `row`, a line each, without directives and
/// comments; None without llvm-tools.
pub(crate) fn asm(row: &Row, ll: &str) -> Option<Vec<String>> {
    let (opt, llc) = (tool("opt")?, tool("llc")?);
    let triple = match row.arch {
        "x86_64" => "x86_64-unknown-linux-gnu",
        "aarch64" => "aarch64-unknown-linux-gnu",
        _ => "wasm32-unknown-unknown",
    };
    let dir = std::env::temp_dir().join(format!(
        "theseus-calls-{}-{}-{:?}",
        std::process::id(),
        row.arch,
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |n: &str| dir.join(n);
    std::fs::write(path("m.ll"), ll).unwrap();
    let triple = format!("-mtriple={triple}");
    let run = |c: &mut Command| {
        let o = c.output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success() && err.is_empty(), "{}: {err}", row.arch);
    };
    run(Command::new(opt)
        .args(["-O2", &triple, "-o"])
        .args([path("m.bc"), path("m.ll")]));
    let mut c = Command::new(llc);
    c.args(["-O2", &triple]);
    if !row.features.is_empty() {
        c.arg(format!("-mattr={}", row.features));
    }
    if let Some(abi) = row.abi {
        c.arg(format!("-target-abi={abi}"));
    }
    run(c.arg("-o").args([path("m.s"), path("m.bc")]));
    let text = std::fs::read_to_string(path("m.s")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let code = text.lines().map(|l| {
        let l = l.split("//").next().unwrap();
        let l = if row.arch == "aarch64" {
            l
        } else {
            l.split('#').next().unwrap()
        };
        l.split_whitespace().collect::<Vec<_>>().join(" ")
    });
    Some(
        code.filter(|l| !l.is_empty() && !l.starts_with('.') && !l.ends_with(':'))
            .collect(),
    )
}

/// A normal return advances ESP and returns word 0 without loading from guest memory: nothing
/// else moves, so the other seven registers, the state pointer and the memory base stay where
/// they were.
#[test]
fn a_return_moves_nothing() {
    for (row, want) in [
        (&X86_64, &["addl $4, %esi", "xorl %r15d, %r15d", "retq"][..]),
        (&ARM64, &["add w4, w4, #4", "mov w7, w7", "ret"]),
    ] {
        let Some(code) = asm(row, &return_body(row, "f")) else {
            return;
        };
        let mut code = code;
        let mut want = want.to_vec();
        code.sort();
        want.sort();
        assert_eq!(code, want, "{}", row.arch);
    }
}

/// The call: no register is saved around it but the return address and what the row says the
/// caller keeps, the word is tested for 0 once, the jump is a jump.
#[test]
fn a_call_is_a_call() {
    for row in ROWS {
        let ll = [
            row.declare("g"),
            row.declare("h"),
            call_body(row, "f", "@g", "@h"),
        ]
        .concat();
        let Some(code) = asm(row, &ll) else { return };
        let count = |s: &str| code.iter().filter(|l| l.contains(s)).count();
        let text = code.join("\n");
        match row.arch {
            "x86_64" => {
                assert_eq!(count("testq %r15, %r15"), 1, "{text}");
                assert_eq!((count("callq g"), count("jmp h")), (1, 1), "{text}");
                // One push aligns the stack.
                assert_eq!((count("pushq"), count("(%rsp)")), (1, 0), "{text}");
            }
            "aarch64" => {
                assert!(
                    count("x4, #32") + count("x4, lsr #32") + count("tst x4,") >= 1,
                    "{text}"
                );
                assert_eq!((count("bl g"), count("b h")), (1, 1), "{text}");
                // x20 and x21 with the link register and frame pointer, and nothing else.
                assert!(count("stp") + count("str x") <= 2, "{text}");
            }
            _ => {
                assert_eq!((count("return_call h"), count("call g")), (1, 1), "{text}");
                assert_eq!(
                    count("i64.eqz") + count("i64.eq") + count("i64.ne"),
                    1,
                    "{text}"
                );
                assert_eq!((count("i32.store"), count("i32.load")), (1, 0), "{text}");
            }
        }
    }
}

/// Every kind a call can come back with, by the row the host runs: the caller takes word 0 as a
/// normal return, and passes any non-zero word up with the callee's registers and f64.
#[test]
fn the_host_runs_its_row() {
    let _serial = crate::tests_exec::serial();
    let Some(row) = Row::of(std::env::consts::ARCH) else {
        return;
    };
    // The callee: edx 0 returns normally (word 0), 1 jumps to ecx, 2 unwinds to ecx, x87 = 2.5.
    let mut g = row.define("g");
    g += "  switch i32 %edx, label %unwound [ i32 0, label %returns i32 1, label %jumps ]\n";
    let mut regs = own();
    regs[0] = "77".into();
    regs[EDI] = "%ebp".into();
    g += "returns:\n";
    g += &row.ret_normal("returns", &args(&regs, "%st", "%mem", "0"), "2.5");
    for (label, kind) in [("jumps", EXIT_JUMP), ("unwound", EXIT_UNWIND)] {
        g += &format!("{label}:\n");
        let to = Leave { kind, pc: "%ecx" };
        g += &row.ret(label, &args(&regs, "%st", "%mem", "0"), &to, "2.5");
    }
    g += "}\n";
    // As the wrapper will be: from the C entry to the body, the f64 at the end of the window.
    let mut w = format!("define i64 @t_{CODE:x}(ptr %st, ptr %mem, i32 %pc_in) {{\n");
    let mut regs = own();
    for (k, r) in regs.iter_mut().enumerate() {
        w += &format!(
            "  %p{k} = getelementptr i32, ptr %st, i32 {k}\n  %v{k} = load i32, ptr %p{k}\n"
        );
        *r = format!("%v{k}");
    }
    w += &row.call("c", How::FromC, "@f", &args(&regs, "%st", "%mem", "%pc_in"));
    let (text, r) = row.results("c", "%st", "%mem");
    w += &text;
    for (k, r) in r.regs.iter().enumerate() {
        w += &format!("  store i32 {r}, ptr %p{k}\n");
    }
    let fp = crate::tests_tcexec_fns::DATA;
    w += &format!(
        "  %fp = getelementptr i8, ptr {}, i64 {fp}\n  store double {}, ptr %fp\n",
        r.mem, r.fp
    );
    w += &row.word("c");
    w += "  ret i64 %cw64\n}\n";
    // g doesn't pop, so h's `ret` advances ESP back to STACK and returns word 0.
    let ll = [call_body(row, "f", "@g", "@h"), g, return_body(row, "h"), w].concat();
    let Some(m) = load(&ll, &stubs(&Default::default()), "calls_row", &[CODE]) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let done = 0x8000_0010;
    for (edx, ecx) in [(0, NEXT), (1, NEXT), (1, 0xfedc_ba98), (2, 0x40)] {
        init(&mut ctx, 1);
        ctx.memory.write::<u32>(STACK, done);
        ctx.cpu.regs.edx = edx;
        ctx.cpu.regs.ecx = ecx;
        ctx.cpu.regs.esp = STACK;
        let r = ctx.cpu.regs;
        let st = (&raw mut ctx.cpu).cast::<u8>();
        let mem = ctx.memory.bytes.as_mut_ptr();
        let left = unpack(unsafe { m.fns[0](st, mem, CODE) });
        let regs = ctx.cpu.regs;
        let what = format!("edx {edx} ecx {ecx:#x}");
        assert_eq!(
            (regs.ecx, regs.edx, regs.ebx, regs.ebp, regs.esi, regs.edi),
            (r.ecx, r.edx, r.ebx, r.ebp, r.esi, r.ebp),
            "{what}"
        );
        if edx == 0 {
            assert_eq!(left, (EXIT_RET, 0), "normal return word 0: {what}");
            assert_eq!(regs.eax, r.ebx.wrapping_add(77), "{what}");
            assert_eq!(regs.esp, STACK, "{what}");
        } else {
            let want_kind = if edx == 1 { EXIT_JUMP } else { EXIT_UNWIND };
            assert_eq!(left, (want_kind, ecx), "{what}");
            assert_eq!((regs.eax, regs.esp), (77, STACK - 4), "{what}");
            assert_eq!(ctx.memory.read::<f64>(fp), 2.5, "{what}");
        }
        assert_eq!(ctx.memory.read::<u32>(STACK - 4), NEXT, "{what}");
    }
}

#[test]
fn rows_by_triple() {
    let arch = |t: &str| Row::of(t).map(|r| r.arch);
    assert_eq!(arch("x86_64-pc-windows-msvc"), Some("x86_64"));
    assert_eq!(arch("aarch64-apple-darwin"), Some("aarch64"));
    assert_eq!(arch("arm64-apple-macosx"), Some("aarch64"));
    assert_eq!(Row::of("wasm32-unknown-unknown"), Some(&WASM32));
    assert_eq!(arch("riscv64gc-unknown-linux-gnu"), None);
}
