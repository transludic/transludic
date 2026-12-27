//! Processor exceptions delivered to a flat program's DPMI 0.9 exception handlers (int 31h
//! 0203h, dpmi.rs). Only divide errors are raised (translated code and the interpreter detect
//! them: runtime::Context::divide_error, issue 1528); System Shock's handler emulates the
//! faulting division and resumes after it.
//!
//! DPMI 0.9 section 4.5 (Exceptions), the 32-bit handler's frame, from SS:ESP:
//!   00h return EIP, 04h return CS (to the host), 08h error code, 0Ch EIP, 10h CS, 14h EFLAGS,
//!   18h ESP, 1Ch SS.
//! The handler returns with a far return, after which the host restores SS:ESP, CS:EIP and the
//! flags, the interrupt flag included, from the frame (which the handler may have changed to
//! redirect execution); the general registers are as the handler left them. Exceptions run on
//! a locked stack: the host's interrupt stack here, as hardware interrupts.
//!
//! #DE is a fault: the frame's EIP is the faulting instruction's (Intel SDM vol. 3A 6.15,
//! "Interrupt 0—Divide Error Exception (#DE)"), and it has no error code (the slot holds 0; DPMI
//! calls it undefined for exceptions other than 08h and 0Ah-0Eh).

use runtime::{Cont, Context, Flags};

use super::{ISR_STACK, SEL_CODE, SEL_DATA, state};

/// Frame offsets (DPMI 0.9 4.5), from the error code: what the frame holds once the handler's
/// far return has popped the return address.
const ERR: u32 = 0;
const EIP: u32 = 4;
const EFLAGS: u32 = 12;
const ESP: u32 = 16;
const SS: u32 = 20;

/// The interrupt flag in EFLAGS (Intel SDM vol. 1 3.4.3).
const IF: u32 = 0x200;

/// runtime's divide-error hook: the program's exception 00h handler, if it set one; the
/// runtime's default (panic on zero, truncate on overflow) if not, or if the handler chained to
/// the host's default (DEFAULT_EXCEPTION, the handler 0202h gives; issue 1535). What a real
/// DPMI host's default does with an unhandled exception 0 (reflect it as an interrupt to the
/// program's protected-mode int 0 vector, or to real mode, or end the program) isn't modelled:
/// no spec text for it has been checked here yet (issue 1541).
pub fn divide_error(ctx: &mut Context, ip: u32, next: u32, zero: bool) -> Option<u32> {
    let handler = state().exc_handlers.first().copied().flatten();
    if let Some((_, handler)) = handler {
        state().exc_unhandled = false;
        let eip = deliver(ctx, handler, ip, 0);
        if !std::mem::take(&mut state().exc_unhandled) {
            return Some(eip);
        }
    }
    runtime::default_divide_error(ctx, ip, next, zero)
}

/// Run exception handler `handler` for a fault at `ip` with `err` as its error code; returns
/// the EIP to resume at, with the registers, flags and stack the handler left.
pub fn deliver(ctx: &mut Context, handler: u32, ip: u32, err: u32) -> u32 {
    let (ss, esp) = (ctx.cpu.regs.ss, ctx.cpu.regs.esp);
    let eflags = ctx.cpu.flags.bits() & !IF | runtime::dos::if_bit();
    if !(ISR_STACK.0..ISR_STACK.1).contains(&esp) {
        ctx.cpu.regs.esp = ISR_STACK.1;
        ctx.cpu.regs.ss = SEL_DATA;
    }
    ctx.push32(ss as u32);
    ctx.push32(esp);
    ctx.push32(eflags);
    ctx.push32(SEL_CODE as u32);
    ctx.push32(ip);
    ctx.push32(err);
    let frame = ctx.cpu.regs.esp;
    ctx.push32(SEL_CODE as u32);
    ctx.push32(runtime::RETURN_FROM_X86_ADDR32);
    runtime::dos::set_if(false);
    ctx.cpu_loop_on_stack(Cont(Context::enter_func, handler), frame, ISR_STACK.1);
    debug_assert_eq!(frame.wrapping_add(ERR), ctx.cpu.regs.esp);
    let m = &ctx.memory;
    let (eip, eflags) = (
        m.read::<u32>(frame.wrapping_add(EIP)),
        m.read::<u32>(frame.wrapping_add(EFLAGS)),
    );
    let (esp, ss) = (
        m.read::<u32>(frame.wrapping_add(ESP)),
        m.read::<u32>(frame.wrapping_add(SS)),
    );
    ctx.cpu.regs.esp = esp;
    ctx.cpu.regs.ss = ss as u16;
    ctx.cpu.flags = Flags::from_bits_retain(eflags & !IF);
    runtime::dos::set_if(eflags & IF != 0);
    eip
}
