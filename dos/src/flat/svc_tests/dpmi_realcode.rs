//! DPMI 0300h-0302h into the program's own real-mode code (issue 1522: Miles AIL 3 loads its
//! .DIG/.MDI drivers into DOS memory and calls them through a simulated `int 66h`), and hardware
//! interrupts reflected to a real-mode handler. Reference: DPMI 0.9 spec (0300h simulate
//! real-mode interrupt, 0301h call real-mode procedure with far return frame, CX words copied
//! from the protected-mode stack; "Interrupts": reflection to real mode). The real-mode code is
//! hand-assembled (GNU as, `.code16`) and loaded at 1100:0000h.

use super::*;
use crate::flat::dpmi::{int31, reflect_irq};

/// 1100:0000 int 66h driver: cmp ax,0300h; jne done; mov bp,ds; push 1234h; mov ah,30h;
/// int 21h; mov cx,ax; pop ax; mov byte [cs:100h],1; done: iret.
/// 1100:0040 far procedure: mov dx,5; mov si,sp; mov di,[ss:si+4]; retf.
/// 1100:0060: jmp $ (never returns).
/// 1100:0080 IRQ handler: push ax; mov al,20h; out 20h,al; inc byte [cs:101h]; pop ax; iret.
const CODE: &[u8] = &[
    0x3d, 0x00, 0x03, 0x75, 0x12, 0x8c, 0xdd, 0x68, 0x34, 0x12, 0xb4, 0x30, 0xcd, 0x21, 0x89, 0xc1,
    0x58, 0x2e, 0xc6, 0x06, 0x00, 0x01, 0x01, 0xcf, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xba, 0x05, 0x00, 0x89, 0xe6, 0x36, 0x8b, 0x7c, 0x04, 0xcb, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xeb, 0xfe, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x50, 0xb0, 0x20, 0xe6, 0x20, 0x2e, 0xfe, 0x06, 0x01, 0x01, 0x58, 0xcf,
];
const SEG: u16 = 0x1100;
const LIN: u32 = 0x11000;
/// The call structure.
const AT: u32 = 0x2000;

fn setup() -> Context {
    let mut c = ctx();
    runtime::dos::set_hooks(runtime::dos::Hooks {
        int: crate::flat::interrupt,
        port_in: crate::flat::hw::port_in,
        port_out: crate::flat::hw::port_out,
    });
    crate::flat::setup_bios(&mut c.memory);
    c.memory.bytes[LIN as usize..LIN as usize + CODE.len()].copy_from_slice(CODE);
    c.memory.bytes[AT as usize..AT as usize + 0x32].fill(0);
    c
}

fn rm_call(c: &mut Context, ax: u16, eax: u32, cs_ip: (u16, u16), words: u16) {
    c.memory.write::<u32>(AT + 0x1c, eax);
    c.memory.write::<u16>(AT + 0x24, 0x0777); // ds
    c.memory.write::<u16>(AT + 0x2a, cs_ip.1); // ip
    c.memory.write::<u16>(AT + 0x2c, cs_ip.0); // cs
    c.cpu.regs.set_bl(0x66);
    c.cpu.regs.set_bh(0);
    c.cpu.regs.set_cx(words);
    c.cpu.regs.edi = AT;
    c.cpu.regs.esi = 0xdead_beef;
    c.cpu.regs.set_ax(ax);
    int31(c);
}

/// 0300h int 66h with the IVT pointing at the program's code: that code runs on the
/// structure's registers (a DOS call of its own serviced by the host), its results come back
/// in the structure, the caller's registers stay.
#[test]
fn int31_0300_runs_program_real_mode_handler() {
    run(|| {
        let mut c = setup();
        c.memory.write::<u16>(0x66 * 4, 0);
        c.memory.write::<u16>(0x66 * 4 + 2, SEG);
        rm_call(&mut c, 0x0300, 0x0300, (0, 0), 0);
        assert!(!cf(&c));
        let r = |o: u32| c.memory.read::<u32>(AT + o);
        assert_eq!(r(0x1c) & 0xffff, 0x1234, "eax");
        assert_eq!(r(0x18) & 0xffff, 0x1406, "ecx: int 21h 30h's DOS 6.20");
        assert_eq!(r(0x08) & 0xffff, 0x0777, "ebp: the structure's ds");
        assert_eq!(
            c.memory.read::<u8>(LIN + 0x100),
            1,
            "the handler ran to the end"
        );
        assert_eq!(
            c.cpu.regs.esi, 0xdead_beef,
            "the caller's registers are kept"
        );
        assert_eq!(c.cpu.regs.edi, AT);
        assert!(!c.cpu.real_mode);
    });
}

/// With the vector still the BIOS's, 0300h int 66h runs no code: nothing is resident.
#[test]
fn int31_0300_bios_vector_runs_nothing() {
    run(|| {
        let mut c = setup();
        rm_call(&mut c, 0x0300, 0x0300, (0, 0), 0);
        assert_eq!(c.memory.read::<u8>(LIN + 0x100), 0);
        assert_eq!(c.memory.read::<u32>(AT + 0x1c), 0x0300);
    });
}

/// 0301h: a far call to the program's procedure, CX words of the caller's stack copied above
/// the return address.
#[test]
fn int31_0301_calls_program_far_procedure() {
    run(|| {
        let mut c = setup();
        c.cpu.regs.esp = 0x8000;
        c.memory.write::<u16>(0x8000, 0xbeef);
        c.memory.write::<u16>(0x8002, 0x0102);
        rm_call(&mut c, 0x0301, 0, (SEG, 0x40), 2);
        assert!(!cf(&c));
        assert_eq!(c.memory.read::<u32>(AT + 0x14) & 0xffff, 5, "edx");
        assert_eq!(
            c.memory.read::<u32>(AT),
            0xbeef,
            "edi: the first copied word"
        );
        assert_eq!(c.cpu.regs.esp, 0x8000);
    });
}

/// Code that never returns fails the call (CF, 8001h) instead of hanging the game.
#[test]
fn int31_0301_hung_procedure_fails() {
    run(|| {
        let mut c = setup();
        rm_call(&mut c, 0x0301, 0, (SEG, 0x60), 0);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 0x8001);
    });
}

/// A hardware interrupt with no protected-mode handler goes to the real-mode handler the
/// program put in the IVT; the interrupted registers are kept.
#[test]
fn irq_reflected_to_real_mode_handler() {
    run(|| {
        let mut c = setup();
        assert!(
            !reflect_irq(&mut c, 0x0d),
            "the BIOS's vector: nothing to run"
        );
        c.memory.write::<u16>(0x0d * 4, 0x80);
        c.memory.write::<u16>(0x0d * 4 + 2, SEG);
        c.cpu.regs.eax = 0x1111_2222;
        c.cpu.regs.esp = 0x8000;
        let ds = c.cpu.regs.ds;
        assert!(reflect_irq(&mut c, 0x0d));
        assert_eq!(c.memory.read::<u8>(LIN + 0x101), 1);
        assert_eq!(c.cpu.regs.eax, 0x1111_2222);
        assert_eq!(c.cpu.regs.esp, 0x8000);
        assert_eq!(c.cpu.regs.ds, ds);
    });
}
