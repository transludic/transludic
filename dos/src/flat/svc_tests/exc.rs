//! Processor exception handlers (int 31h 0202h/0203h, exc.rs; issue 1528). Reference: DPMI
//! 0.9 section 4.5 (the 32-bit handler's frame from SS:ESP: 00h return EIP, 04h return CS,
//! 08h error code, 0Ch EIP, 10h CS, 14h EFLAGS, 18h ESP, 1Ch SS; a far return resumes at the
//! frame's CS:EIP, SS:ESP and flags, interrupt flag included) and 0203h (BL 00h-1Fh, else
//! 8021h); Intel SDM vol. 3A 6.15 (#DE is a fault: EIP is the faulting instruction's).

use super::*;
use crate::flat::dpmi::int31;
use crate::flat::exc::divide_error;
use crate::flat::{DEFAULT_EXCEPTION, SEL_CODE, default_exception};
use runtime::{Cont, ContFn, FuncFn, Memory, RETURN_FROM_X86_ADDR32};

const EMULATE: u32 = 0x40_0100;
const REDIRECT: u32 = 0x40_0200;
const CHAIN: u32 = 0x40_0300;
/// Where the handlers record what they saw: esp, then the frame's eight dwords.
const SEEN: u32 = 0x3700;

fn record(ctx: &mut Context) -> u32 {
    let esp = ctx.cpu.regs.esp;
    ctx.memory.write::<u32>(SEEN, esp);
    for i in 0..8 {
        let v = ctx.memory.read::<u32>(esp + 4 * i);
        ctx.memory.write::<u32>(SEEN + 4 + 4 * i, v);
    }
    esp
}

/// As SSHOCK.EXE's for `idiv ebp` by 0: the saturated quotient in the registers, then on past
/// the 2-byte instruction (frame EIP += 2) with a far return.
fn emulate(ctx: &mut Context) -> Cont {
    let esp = record(ctx);
    ctx.cpu.regs.eax = 0x7fff_ffff;
    ctx.cpu.regs.edx = 0xffff_ffff;
    let eip = ctx.memory.read::<u32>(esp + 0x0c);
    ctx.memory.write::<u32>(esp + 0x0c, eip + 2);
    let ret = ctx.pop32();
    ctx.pop32(); // return CS
    ctx.indirect32(ret)
}

/// Resumes elsewhere: EIP 5000h, ESP 8 lower, the flags' IF and CF cleared.
fn redirect(ctx: &mut Context) -> Cont {
    let esp = record(ctx);
    ctx.memory.write::<u32>(esp + 0x0c, 0x5000);
    let fl = ctx.memory.read::<u32>(esp + 0x14);
    ctx.memory.write::<u32>(esp + 0x14, fl & !0x201);
    let sp = ctx.memory.read::<u32>(esp + 0x18);
    ctx.memory.write::<u32>(esp + 0x18, sp - 8);
    let ret = ctx.pop32();
    ctx.pop32();
    ctx.indirect32(ret)
}

/// A translated handler that doesn't handle it: it jumps to the previous handler (0202h's,
/// the host's default) as translated code jumps, through dispatch, the frame still on the stack.
fn chain(ctx: &mut Context, _entry: u32) -> u32 {
    record(ctx);
    ctx.dispatch(DEFAULT_EXCEPTION)
}

static FUNCS: [(u32, FuncFn); 1] = [(CHAIN, chain)];

// Sorted by address (ctx_with): DEFAULT_EXCEPTION is under 1 MB.
static BLOCKS: [(u32, ContFn); 4] = [
    (DEFAULT_EXCEPTION, default_exception),
    (EMULATE, emulate),
    (REDIRECT, redirect),
    (RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

fn set_handler(c: &mut Context, n: u8, sel: u16, ofs: u32) {
    c.cpu.regs.set_ax(0x0203);
    c.cpu.regs.set_bl(n);
    c.cpu.regs.set_cx(sel);
    c.cpu.regs.edx = ofs;
    int31(c);
}

fn get_handler(c: &mut Context, n: u8) -> (u16, u32) {
    c.cpu.regs.set_ax(0x0202);
    c.cpu.regs.set_bl(n);
    int31(c);
    (c.cpu.regs.get_cx(), c.cpu.regs.edx)
}

/// 0202h gives the host's default until 0203h sets one, then that one; setting the default
/// back restores the host's; BL past 1Fh fails with 8021h.
#[test]
fn int31_0202_0203_exception_handlers() {
    run(|| {
        let mut c = ctx();
        assert_eq!(get_handler(&mut c, 0), (SEL_CODE, DEFAULT_EXCEPTION));
        assert!(!cf(&c));
        set_handler(&mut c, 0, SEL_CODE, EMULATE);
        assert!(!cf(&c));
        assert_eq!(get_handler(&mut c, 0), (SEL_CODE, EMULATE));
        set_handler(&mut c, 0x0e, SEL_CODE, REDIRECT);
        assert_eq!(get_handler(&mut c, 0x0e), (SEL_CODE, REDIRECT));
        assert_eq!(state().exc_handlers[0x0e], Some((SEL_CODE, REDIRECT)));
        set_handler(&mut c, 0, SEL_CODE, DEFAULT_EXCEPTION);
        assert_eq!(state().exc_handlers[0], None, "the default again");
        for ax in [0x0202, 0x0203] {
            c.cpu.regs.set_ax(ax);
            c.cpu.regs.set_bl(0x20);
            int31(&mut c);
            assert!(cf(&c), "{ax:04x} BL 20h");
            assert_eq!(c.cpu.regs.get_ax(), 0x8021);
        }
    });
}

/// A divide error with a handler: the DPMI 0.9 frame on the host's stack, interrupts off in
/// the handler; it resumes after the instruction with the registers it set, and the
/// program's stack and flags (IF included) as they were.
#[test]
fn divide_error_runs_the_handler_and_resumes() {
    run(|| {
        let mut c = ctx_with(&BLOCKS);
        set_handler(&mut c, 0, SEL_CODE, EMULATE);
        c.cpu.regs.ss = SEL_DATA;
        c.cpu.regs.esp = 0x0030_0000;
        c.cpu.regs.ebx = 0x1234;
        c.cpu.flags = Flags::CF;
        runtime::dos::set_if(true);
        let r = divide_error(&mut c, 0x49e335, 0x49e337, true);
        assert_eq!(r, Some(0x49e337), "resumes after the 2-byte idiv");
        assert_eq!((c.cpu.regs.eax, c.cpu.regs.edx), (0x7fff_ffff, 0xffff_ffff));
        assert_eq!(c.cpu.regs.ebx, 0x1234);
        assert_eq!(c.cpu.regs.esp, 0x0030_0000);
        assert_eq!(c.cpu.regs.ss, SEL_DATA);
        assert!(cf(&c), "flags from the frame");
        assert!(runtime::dos::interrupts_enabled(), "IF from the frame");
        let m = &c.memory;
        let seen = |i: u32| m.read::<u32>(SEEN + 4 + 4 * i);
        let handler_esp = m.read::<u32>(SEEN);
        assert!(
            handler_esp < 0x0030_0000 && handler_esp > 0x1000,
            "on the host's stack: {handler_esp:#x}"
        );
        assert_eq!(seen(0), RETURN_FROM_X86_ADDR32, "00h return EIP");
        assert_eq!(seen(1) & 0xffff, SEL_CODE as u32, "04h return CS");
        assert_eq!(seen(2), 0, "08h error code");
        assert_eq!(seen(3), 0x49e335, "0Ch EIP: the faulting instruction");
        assert_eq!(seen(4) & 0xffff, SEL_CODE as u32, "10h CS");
        assert_eq!(seen(5) & 0x201, 0x201, "14h EFLAGS: CF, IF");
        assert_eq!(seen(6), 0x0030_0000, "18h ESP");
        assert_eq!(seen(7) & 0xffff, SEL_DATA as u32, "1Ch SS");
    });
}

/// The handler changes the frame: execution resumes at its EIP with its ESP and flags.
#[test]
fn divide_error_resumes_where_the_handler_says() {
    run(|| {
        let mut c = ctx_with(&BLOCKS);
        set_handler(&mut c, 0, SEL_CODE, REDIRECT);
        c.cpu.regs.ss = SEL_DATA;
        c.cpu.regs.esp = 0x0030_0000;
        c.cpu.flags = Flags::CF;
        runtime::dos::set_if(true);
        let r = divide_error(&mut c, 0x1000, 0x1002, false);
        assert_eq!(r, Some(0x5000));
        assert_eq!(c.cpu.regs.esp, 0x0030_0000 - 8);
        assert!(!cf(&c));
        assert!(!runtime::dos::interrupts_enabled());
    });
}

/// No handler: an overflowing quotient completes (None: the caller truncates), a zero divisor
/// panics as before.
#[test]
fn divide_error_without_a_handler() {
    run(|| {
        let mut c = ctx();
        assert_eq!(divide_error(&mut c, 0x1000, 0x1002, false), None);
        let zero = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            divide_error(&mut c, 0x1000, 0x1002, true)
        }));
        assert!(zero.is_err());
    });
}

/// A handler that chains to the host's default (issue 1535): the divide error takes the
/// no-handler path (overflow: None, the caller truncates; zero: a panic) with the program's
/// stack and flags back, instead of resuming at the faulting instruction (which faulted again,
/// forever).
#[test]
fn divide_error_chained_to_the_default() {
    run(|| {
        let mut c = Context::new(
            CPU::default(),
            0,
            1,
            Memory::leak_new(MEM),
            runtime::CodeMap::made(&BLOCKS),
            runtime::CodeMap::made(&FUNCS),
        );
        c.set_sreg(0, SEL_DATA);
        c.set_sreg(3, SEL_DATA);
        let (sel, ofs) = get_handler(&mut c, 0);
        assert_eq!((sel, ofs), (SEL_CODE, DEFAULT_EXCEPTION));
        set_handler(&mut c, 0, SEL_CODE, CHAIN);
        c.cpu.regs.ss = SEL_DATA;
        c.cpu.regs.esp = 0x0030_0000;
        c.cpu.flags = Flags::CF;
        runtime::dos::set_if(true);
        assert_eq!(divide_error(&mut c, 0x1000, 0x1002, false), None);
        assert_eq!(
            c.memory.read::<u32>(SEEN + 4 + 12),
            0x1000,
            "the handler ran"
        );
        assert_eq!(c.cpu.regs.esp, 0x0030_0000);
        assert_eq!(c.cpu.regs.ss, SEL_DATA);
        assert!(cf(&c), "flags from the frame");
        assert!(runtime::dos::interrupts_enabled(), "IF from the frame");
        let zero = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            divide_error(&mut c, 0x1000, 0x1002, true)
        }));
        assert!(zero.is_err(), "a zero divisor nobody handles still panics");
    });
}
