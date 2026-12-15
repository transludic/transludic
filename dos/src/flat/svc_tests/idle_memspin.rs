//! Memory spins (flat/idle.rs memory_spin, issue 1867): a real-mode loop that only reads memory
//! an interrupt handler writes (Fate of Atlantis and Sam & Max wait on their timer handler's
//! count) waits for the next interrupt; a loop that counts in memory, moves a register or does
//! I/O runs on.

use super::*;
use crate::flat::idle;
use runtime::Cont;

const VAR: u32 = 0x500;

/// A real-mode program's context: the BIOS's IVT, so the wait's timer tick is the BIOS's.
fn rm_ctx() -> Context {
    super::real::real_with("memspin", &[], &[])
}

fn done(_: &mut Context) -> Cont {
    Cont(done, 0)
}

/// `l: mov ax,[500h]; or ax,ax; jz l`: waits on memory only an interrupt changes.
fn poll(c: &mut Context) -> Cont {
    let v = c.memory.read::<u16>(VAR);
    c.cpu.regs.set_ax(v);
    if v == 0 {
        Cont(poll2, 0)
    } else {
        Cont(done, 0)
    }
}

/// The poll's second block (a cycle of two).
fn poll2(_: &mut Context) -> Cont {
    Cont(poll, 0)
}

/// `l: inc word [502h]; jmp l`: a delay loop counting in memory, registers unchanged.
fn count(c: &mut Context) -> Cont {
    let v = c.memory.read::<u16>(VAR + 2);
    c.memory.write::<u16>(VAR + 2, v.wrapping_add(1));
    Cont(count, 0)
}

/// `l: dec cx; jnz l`: a register loop.
fn regs(c: &mut Context) -> Cont {
    let cx = c.cpu.regs.get_cx().wrapping_sub(1);
    c.cpu.regs.set_cx(cx);
    Cont(regs, 0)
}

/// `l: in al,40h; jmp l`: polls a port (idle::poll's business, not a memory spin).
fn port(c: &mut Context) -> Cont {
    let v = crate::flat::hw::port_in(c, 0x40, 8);
    c.cpu.regs.set_al(0);
    let _ = v;
    Cont(port, 0)
}

/// Two checks of the run loop with `f` running between them: whether the second found a spin.
fn check(c: &mut Context, f: runtime::ContFn) -> u32 {
    let mut cont = Cont(f, 0);
    idle::memory_spin(c, &mut cont);
    for _ in 0..100 {
        cont = cont.0(c);
    }
    idle::take_waits();
    idle::memory_spin(c, &mut cont);
    idle::take_waits()
}

#[test]
fn memory_poll_waits_for_an_interrupt() {
    run(|| {
        let mut c = rm_ctx();
        runtime::dos::set_if(true);
        let tick = c.memory.read::<u32>(0x46c);
        assert_eq!(check(&mut c, poll), 1);
        // The wait ended with an interrupt: the BIOS's timer counted its tick.
        assert_ne!(c.memory.read::<u32>(0x46c), tick);
        // With interrupts off nothing would end the wait.
        runtime::dos::set_if(false);
        assert_eq!(check(&mut c, poll), 0);
        runtime::dos::set_if(true);
    });
}

#[test]
fn loops_that_count_move_or_do_io_run_on() {
    run(|| {
        let mut c = rm_ctx();
        runtime::dos::set_if(true);
        assert_eq!(check(&mut c, count), 0, "a delay loop counting in memory");
        let mut c = rm_ctx();
        assert_eq!(check(&mut c, regs), 0, "a register loop");
        let mut c = rm_ctx();
        assert_eq!(check(&mut c, port), 0, "a port poll");
    });
}
