//! tc IR's step (step.rs; deusex-web issue 2958): what `tcir_trap` is told after each kind of
//! instruction, and the state it leaves. What the instructions themselves do is checked
//! against the processor in tests_step_rows.rs; the expected values here are the control
//! flow Intel's SDM gives (vol. 2: CALL pushes the next instruction's address, RET pops it;
//! vol. 3A 6.15: #DE and #UD are faults, nothing changed) and the step's own contract.
//!
//! `step_win` and `dos_trap` are called instead of `step_at`, which picks one by whether a
//! DOS program's hooks are installed: another test of this process installs them.

use super::step::{dos_trap, step_win};
use super::tests::serial;
use super::tests_ud::{Handler, stopped};
use crate::tcir::TrapGo;
use crate::{CPU, Cont, ContFn, Context, Flags, FuncFn, Memory};

const CODE: u32 = 0x1_0000;
const DATA: u32 = 0x3_0000;
const STACK: u32 = 0x8_0000;
const DONE: u32 = 0xdead_0000;
const ELSEWHERE: u32 = 0xbeef_0000;
const BACK: u32 = 0x2_0000;
const AWAY: u32 = 0x2_0100;
const TAIL: u32 = 0x2_0200;
const JUMPS: u32 = 0xfafb_fd00;

/// A translated function that returns to its caller: `add eax, 100; ret`.
fn back(ctx: &mut Context, _: u32) -> u32 {
    ctx.cpu.regs.eax += 100;
    ctx.pop32()
}

/// A translated function that doesn't come back (an exception unwound past the caller).
fn away(_: &mut Context, _: u32) -> u32 {
    ELSEWHERE
}

/// The translation of `mov edx, 9; ret`, entered as compiled code is: only with DF clear.
fn tail(ctx: &mut Context, _: u32) -> u32 {
    assert!(!ctx.cpu.flags.contains(Flags::DF), "entered with DF set");
    ctx.cpu.regs.edx = 9;
    ctx.pop32()
}

static FUNCS: &[(u32, FuncFn)] = &[(BACK, back), (AWAY, away), (TAIL, tail)];

/// A builtin that jumps (a longjmp, a handler that resumes the program) to the address after
/// the call, with the registers of the frame it jumps to.
fn jumps(ctx: &mut Context) -> Cont {
    ctx.pop32(); // call_builtin's marker
    ctx.redirect = ctx.cpu.regs.eip_context;
    ctx.cpu.regs.ebp = 0x7777;
    Cont(Context::return_from_x86, 0)
}

static BLOCKS: &[(u32, ContFn)] = &[(JUMPS, jumps)];

fn context(code: &[u8]) -> Context {
    let mut memory = Memory::leak_new(1 << 20);
    memory[CODE..][..code.len()].copy_from_slice(code);
    // mov edx, 9; ret
    memory[TAIL..][..6].copy_from_slice(&[0xba, 9, 0, 0, 0, 0xc3]);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::made(BLOCKS),
        crate::CodeMap::made(FUNCS),
    );
    ctx.cpu.regs.esp = STACK;
    super::add_code_range(CODE, DATA, true);
    ctx
}

fn went(go: TrapGo) -> (&'static str, u32) {
    match go {
        TrapGo::Gap => ("gap", 0),
        TrapGo::Jump(t) => ("jump", t),
        TrapGo::Ret(t) => ("ret", t),
        TrapGo::Unwind(t) => ("unwind", t),
    }
}

#[test]
fn where_the_code_goes_on() {
    let _serial = serial();
    // inc eax: on at the next instruction.
    let mut ctx = context(&[0x40]);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("jump", CODE + 1));
    assert_eq!(ctx.cpu.regs.eax, 1);
    // jmp +0x10 and jne +0x10 (ZF clear): on at the target.
    for code in [&[0xeb, 0x10][..], &[0x75, 0x10]] {
        let mut ctx = context(code);
        assert_eq!(went(step_win(&mut ctx, CODE)), ("jump", CODE + 0x12));
    }
    // ret 8: the function returned.
    let mut ctx = context(&[0xc2, 8, 0]);
    ctx.push32(DONE);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("ret", DONE));
    assert_eq!(ctx.cpu.regs.esp, STACK + 8);
}

#[test]
fn a_call_pushes_its_return_address_and_runs_the_callee() {
    let _serial = serial();
    let call = |to: u32| {
        let mut code = vec![0xe8];
        code.extend(to.wrapping_sub(CODE + 5).to_le_bytes());
        context(&code)
    };
    // The callee came back: on after the call, the stack as before it.
    let mut ctx = call(BACK);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("jump", CODE + 5));
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.esp), (100, STACK));
    assert_eq!(ctx.memory.read::<u32>(STACK - 4), CODE + 5);
    // It came back somewhere else: the compiled function leaves with it.
    let mut ctx = call(AWAY);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("unwind", ELSEWHERE));
    assert_eq!(ctx.cpu.regs.esp, STACK - 4);
    assert_eq!(ctx.memory.read::<u32>(STACK - 4), CODE + 5);
    // call ebx, the same.
    let mut ctx = context(&[0xff, 0xd3]);
    ctx.cpu.regs.ebx = BACK;
    assert_eq!(went(step_win(&mut ctx, CODE)), ("jump", CODE + 2));
    assert_eq!(ctx.memory.read::<u32>(STACK - 4), CODE + 2);
}

/// A callee that jumps to the address after the call hasn't returned to it (interp.rs
/// `came_back`): the frame that goes on there is whichever the jump names, so every activation
/// leaves and the trampoline takes the jump. A call after it that returns is a return again.
#[test]
fn a_jump_to_the_return_address_is_no_return() {
    let _serial = serial();
    // call ebx; add eax, 1; call ecx; ret
    let code = [0xff, 0xd3, 0x83, 0xc0, 0x01, 0xff, 0xd1, 0xc3];
    let start = || {
        let mut ctx = context(&code);
        (ctx.cpu.regs.ebx, ctx.cpu.regs.ecx) = (JUMPS, BACK);
        ctx
    };
    // The step.
    let mut ctx = start();
    assert_eq!(went(step_win(&mut ctx, CODE)), ("unwind", CODE + 2));
    assert_eq!((ctx.cpu.regs.esp, ctx.cpu.regs.ebp), (STACK, 0x7777));
    // The trampoline takes the mark (Context::enter_func).
    ctx.unwinding = false;
    assert_eq!(went(step_win(&mut ctx, CODE + 5)), ("jump", CODE + 7));
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.esp), (100, STACK));
    // The interpreter, the same: nothing after the call has run.
    let mut ctx = start();
    ctx.push32(DONE);
    assert_eq!(super::run(&mut ctx, CODE), CODE + 2);
    assert!(ctx.unwinding);
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.esp), (0, STACK - 4));
    ctx.unwinding = false;
    assert_eq!(super::run(&mut ctx, CODE + 2), DONE);
    assert!(!ctx.unwinding);
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.esp), (101, STACK));
}

/// The decoded instruction is kept per address, and checked against memory at each use.
#[test]
fn changed_bytes_are_decoded_again() {
    let _serial = serial();
    let mut ctx = context(&[0x40]);
    step_win(&mut ctx, CODE);
    step_win(&mut ctx, CODE);
    assert_eq!(ctx.cpu.regs.eax, 2);
    ctx.memory.write::<u8>(CODE, 0x48); // dec eax
    step_win(&mut ctx, CODE);
    assert_eq!(ctx.cpu.regs.eax, 1);
    // push 0x1234 (16-bit), longer than what was there.
    ctx.memory[CODE..][..4].copy_from_slice(&[0x66, 0x68, 0x34, 0x12]);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("jump", CODE + 4));
    assert_eq!(ctx.cpu.regs.esp, STACK - 2);
}

/// Compiled code entered anywhere but at a function's own entry keeps the flags, DF excepted
/// (tcir.rs `enter`). So with live flags the code goes on compiled; with DF set the
/// interpreter carries on until the program clears it.
#[test]
fn df_set_keeps_the_interpreter_going() {
    let _serial = serial();
    // cmp ecx, 5; je ...: ZF is live after the step, and still there for the compiled code.
    let mut ctx = context(&[0x83, 0xf9, 0x05, 0x74, 0x10]);
    ctx.cpu.regs.ecx = 5;
    assert_eq!(went(step_win(&mut ctx, CODE)), ("jump", CODE + 3));
    assert!(ctx.cpu.flags.contains(Flags::ZF));
    // std; movsd; cld; jmp TAIL. The step is the std; the interpreter runs the movsd
    // backwards (Intel SDM vol. 2B MOVS: with DF = 1 the index registers are decremented)
    // and the cld, and the translated tail is entered only after that.
    let mut code = vec![0xfd, 0xa5, 0xfc, 0xe9];
    code.extend(TAIL.wrapping_sub(CODE + 8).to_le_bytes());
    let mut ctx = context(&code);
    ctx.push32(DONE);
    (ctx.cpu.regs.esi, ctx.cpu.regs.edi) = (DATA + 0x10, DATA + 0x20);
    ctx.memory.write::<u32>(DATA + 0x10, 0x1234_5678);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("ret", DONE));
    assert_eq!(ctx.memory.read::<u32>(DATA + 0x20), 0x1234_5678);
    assert_eq!(
        (ctx.cpu.regs.esi, ctx.cpu.regs.edi, ctx.cpu.regs.edx),
        (DATA + 0xc, DATA + 0x1c, 9)
    );
    assert_eq!(ctx.cpu.regs.esp, STACK);
    // cld with DF set: clear after it, so on in compiled code.
    let mut ctx = context(&[0xfc]);
    ctx.cpu.flags.insert(Flags::DF);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("jump", CODE + 1));
}

#[test]
fn faults_leave_for_the_handler() {
    let _serial = serial();
    // div ecx by zero (#DE): the handler's address, nothing changed.
    let mut ctx = context(&[0xf7, 0xf1]);
    (ctx.cpu.regs.eax, ctx.cpu.regs.edx) = (7, 1);
    let h = Handler::divide_error(0x5000);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("unwind", 0x5000));
    assert_eq!(h.seen(), [(CODE, 7, STACK)]);
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.edx), (7, 1));
    drop(h);
    // ud2, and bytes that are no instruction (#UD).
    for code in [&[0x0f, 0x0b][..], &[0xff, 0xff]] {
        let mut ctx = context(code);
        ctx.cpu.regs.eax = 7;
        let h = Handler::invalid_opcode(0x6000);
        assert_eq!(went(step_win(&mut ctx, CODE)), ("unwind", 0x6000));
        assert_eq!(h.seen(), [(CODE, 7, STACK)], "{code:02x?}");
    }
}

/// SSE in a program translated without tc --sse, whose cpuid shows none, is an invalid opcode
/// (Intel SDM vol. 2A and 2B, ADDPS, LDMXCSR, STMXCSR, CVTTSS2SI, CVTSD2SI: #UD "If
/// CPUID.01H:EDX.SSE[bit 25] = 0", SSE2 bit 26), also with a runtime that has XMM registers.
#[test]
fn sse_where_cpuid_shows_none_is_an_invalid_opcode() {
    let _serial = serial();
    for code in [
        &[0x0f, 0x58, 0xc1][..],            // addps xmm0, xmm1
        &[0x0f, 0xae, 0x15, 0, 0, 3, 0],    // ldmxcsr [DATA]
        &[0x0f, 0xae, 0x1d, 0, 0, 3, 0],    // stmxcsr [DATA]
        &[0xf3, 0x0f, 0x2c, 5, 0, 0, 3, 0], // cvttss2si eax, [DATA]
        &[0xf2, 0x0f, 0x2d, 5, 0, 0, 3, 0], // cvtsd2si eax, [DATA]
    ] {
        let mut ctx = context(code);
        ctx.cpu.regs.eax = 7;
        let h = Handler::invalid_opcode(0x6000);
        crate::no_sse();
        let go = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            went(step_win(&mut ctx, CODE))
        }));
        crate::exe::NO_SSE.store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(go.ok(), Some(("unwind", 0x6000)), "{code:02x?}");
        assert_eq!(h.seen(), [(CODE, 7, STACK)], "{code:02x?}");
        assert_eq!(ctx.cpu.regs.eax, 7, "{code:02x?}");
        assert_eq!(ctx.memory.read::<u32>(DATA), 0, "{code:02x?}");
    }
    // Code the translator didn't find asks the interpreter: the same answer (cpuid; ret).
    let sse = |noted: bool| {
        let mut ctx = context(&[0x0f, 0xa2, 0xc3]);
        ctx.cpu.regs.eax = 1;
        ctx.push32(DONE);
        crate::exe::NO_SSE.store(noted, std::sync::atomic::Ordering::Relaxed);
        let r = super::run(&mut ctx, CODE);
        crate::exe::NO_SSE.store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(r, DONE);
        ctx.cpu.regs.edx >> 25 & 3
    };
    let has = if cfg!(feature = "x64") { 3 } else { 0 };
    assert_eq!((sse(true), sse(false)), (0, has));
}

/// With nothing to deliver them, and for the program's other traps, the report and panic from
/// before steps.
#[test]
fn traps_stop_as_before() {
    let _serial = serial();
    for (code, kind, text) in [
        (&[0x0f, 0x0b][..], "interp-unimplemented", "Ud2 at 0x10000"),
        (&[0xcc][..], "interp-unimplemented", "Int3 at 0x10000"),
        (&[0xf1][..], "interp-unimplemented", "Int1 at 0x10000"),
        (&[0xf4][..], "interp-unimplemented", "Hlt at 0x10000"),
        (&[0xcd, 0x2e][..], "interp-unimplemented", "Int at 0x10000"),
        (
            &[0xff, 0xff][..],
            "interp-invalid",
            "invalid instruction at 0x10000",
        ),
    ] {
        let mut ctx = context(code);
        let (msg, failure) = stopped(|| {
            step_win(&mut ctx, CODE);
        });
        assert!(msg.contains(text), "{code:02x?}: {msg}");
        assert_eq!(failure, Some((kind, CODE)), "{code:02x?}");
    }
}

/// A form with no row is refused where it is reached, loudly, with the interpreter's report.
#[test]
fn an_unlisted_form_is_refused() {
    let _serial = serial();
    // salc; bswap ecx; rep add edx, ecx
    for code in [&[0xd6][..], &[0x0f, 0xc9], &[0xf3, 0x01, 0xca]] {
        let mut ctx = context(code);
        ctx.cpu.regs.ecx = 0x1122_3344;
        let (msg, failure) = stopped(|| {
            step_win(&mut ctx, CODE);
        });
        assert!(
            msg.contains("not implemented") && msg.contains("tc IR may not step this form"),
            "{code:02x?}: {msg}"
        );
        assert_eq!(failure, Some(("interp-unimplemented", CODE)), "{code:02x?}");
        assert_eq!(ctx.cpu.regs.ecx, 0x1122_3344, "{code:02x?}: it ran");
    }
}

/// A flat DOS program's traps are run whatever their form, as before steps: int n is left to
/// a translation gap, and a call is a jump to its target (nothing dispatched).
#[test]
fn a_dos_programs_traps_are_unchanged() {
    let _serial = serial();
    let mut ctx = context(&[0xcd, 0x21]);
    assert_eq!(went(dos_trap(&mut ctx, CODE)), ("gap", 0));
    // bswap ecx: no row, run.
    let mut ctx = context(&[0x0f, 0xc9]);
    ctx.cpu.regs.ecx = 0x1122_3344;
    assert_eq!(went(dos_trap(&mut ctx, CODE)), ("jump", CODE + 2));
    assert_eq!(ctx.cpu.regs.ecx, 0x4433_2211);
}

/// H184 & H204: `ffree st(0); ffree st(1); fincstp; fincstp` followed by `fld` pops exactly two
/// values (on both 2-item and 3-item stacks) without corrupting `st_top` or dropping the later
/// `fld`; standalone `fincstp` on an empty stack keeps `st_top == 8`; and `FFREE_ST0_END` is
/// cleared on every intervening instruction so it never leaks across branches or loops.
#[test]
fn fincstp_stack_depth_and_ffree_mark_clearing() {
    let _serial = serial();
    // 1. Two-item stack: `ffree st(0); ffree st(1); fincstp; fincstp; fld qword [esi]; ret`.
    let seq = [
        0xdd, 0xc0, // ffree st(0)
        0xdd, 0xc1, // ffree st(1)
        0xd9, 0xf7, // fincstp
        0xd9, 0xf7, // fincstp
        0xdd, 0x06, // fld qword [esi]
        0xc3, // ret
    ];
    let mut ctx = context(&seq);
    ctx.cpu.regs.esi = DATA;
    ctx.memory.write::<f64>(DATA, 42.5);
    ctx.cpu.fpu.push(1.0);
    ctx.cpu.fpu.push(2.0);
    ctx.push32(DONE);
    assert_eq!(super::run(&mut ctx, CODE), DONE);
    assert_eq!(
        ctx.cpu.fpu.st_top, 7,
        "2-item stack + 2 pops + 1 fld -> 1 item"
    );
    assert_eq!(ctx.cpu.fpu.get(0), 42.5, "later fld must not be dropped");

    // 2. Three-item stack: same sequence pops top two, leaving 1.0 under the newly loaded 42.5.
    let mut ctx = context(&seq);
    ctx.cpu.regs.esi = DATA;
    ctx.memory.write::<f64>(DATA, 42.5);
    ctx.cpu.fpu.push(1.0);
    ctx.cpu.fpu.push(2.0);
    ctx.cpu.fpu.push(3.0);
    ctx.push32(DONE);
    assert_eq!(super::run(&mut ctx, CODE), DONE);
    assert_eq!(
        ctx.cpu.fpu.st_top, 6,
        "3-item stack + 2 pops + 1 fld -> 2 items"
    );
    assert_eq!(ctx.cpu.fpu.get(0), 42.5);
    assert_eq!(ctx.cpu.fpu.get(1), 1.0);

    // 3. Standalone `fincstp` on an empty stack must stay empty (st_top == 8), allowing 8 flds.
    let mut ctx = context(&[0xd9, 0xf7]);
    assert_eq!(ctx.cpu.fpu.st_top, 8);
    assert_eq!(went(dos_trap(&mut ctx, CODE)), ("jump", CODE + 2));
    assert_eq!(ctx.cpu.fpu.st_top, 8, "fincstp on empty stack must stay 8");
    for k in 0..8 {
        ctx.cpu.fpu.push(k as f64);
    }
    assert_eq!(ctx.cpu.fpu.st_top, 0);
    assert_eq!(ctx.cpu.fpu.get(0), 7.0);

    // 4. `FFREE_ST0_END` must be cleared by any intervening instruction, so executing `fincstp`
    //    at the address right after an earlier `ffree st(0)` after another instruction ran in
    //    between must still execute `fincstp` as a pop (not skip it via stale state).
    let mut ctx = context(&[
        0xdd, 0xc0, // CODE+0: ffree st(0) (next_ip = CODE+2)
        0xd9, 0xf7, // CODE+2: fincstp (ip = CODE+2)
        0x90, // CODE+4: nop
    ]);
    ctx.cpu.fpu.push(10.0);
    ctx.cpu.fpu.push(20.0);
    ctx.cpu.fpu.push(30.0);
    assert_eq!(went(dos_trap(&mut ctx, CODE)), ("jump", CODE + 2));
    assert_eq!(ctx.cpu.fpu.st_top, 6);
    // Intervening nop at CODE+4 clears FFREE_ST0_END.
    assert_eq!(went(dos_trap(&mut ctx, CODE + 4)), ("jump", CODE + 5));
    // Now stepping fincstp at CODE+2 must pop (not treat it as paired with the stale ffree).
    assert_eq!(went(dos_trap(&mut ctx, CODE + 2)), ("jump", CODE + 4));
    assert_eq!(
        ctx.cpu.fpu.st_top, 7,
        "stale FFREE_ST0_END must be cleared by intervening instructions"
    );
    assert_eq!(ctx.cpu.fpu.get(0), 10.0);
}

/// H219: a lone `fincstp` in a 32-bit Windows program is listed in `steppable::ROWS` and
/// steps cleanly through `step_win`, popping one item on a non-empty x87 stack and keeping
/// an empty stack at `st_top == 8`.
#[test]
fn lone_fincstp_steps_in_windows() {
    let _serial = serial();
    let mut ctx = context(&[0xd9, 0xf7]);
    ctx.cpu.fpu.push(1.5);
    ctx.cpu.fpu.push(2.5);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("jump", CODE + 2));
    assert_eq!(ctx.cpu.fpu.st_top, 7);
    assert_eq!(ctx.cpu.fpu.get(0), 1.5);

    let mut ctx = context(&[0xd9, 0xf7]);
    assert_eq!(ctx.cpu.fpu.st_top, 8);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("jump", CODE + 2));
    assert_eq!(ctx.cpu.fpu.st_top, 8);
}
