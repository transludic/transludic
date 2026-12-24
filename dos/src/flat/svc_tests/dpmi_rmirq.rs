//! Hardware interrupts while the program's real-mode code runs in the interpreter through DPMI
//! 0301h (issue 1711: Shadow Warrior's sound starved through a long real-mode call). On the CPU
//! an external interrupt is taken at any instruction boundary while IF is set (Intel SDM vol. 3
//! 6.8.1), so a real-mode procedure that spins on memory a handler writes, with no port I/O,
//! still sees the interrupt; DPMI 0.9 ("Interrupts") routes it to the protected-mode handler if
//! one is installed, else to the real-mode handler in the IVT. The code is hand-assembled
//! (`.code16`) and loaded at 1100:0000h.

use super::*;
use crate::flat::dpmi::int31;

/// 1100:0000 IRQ handler: push ax; mov al,20h; out 20h,al; inc byte [cs:101h]; pop ax; iret.
/// 1100:0020 far procedure: spin: cmp byte [cs:101h],0; je spin; mov dl,[cs:101h]; retf.
const CODE: &[u8] = &[
    0x50, 0xb0, 0x20, 0xe6, 0x20, 0x2e, 0xfe, 0x06, 0x01, 0x01, 0x58, 0xcf, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x2e, 0x80, 0x3e, 0x01, 0x01, 0x00, 0x74, 0xf8, 0x2e, 0x8a, 0x16, 0x01, 0x01, 0xcb,
];
const SEG: u16 = 0x1100;
const LIN: u32 = 0x11000;
/// The call structure.
const AT: u32 = 0x2000;

fn setup() -> Context {
    let mut c = ctx_with(&[]);
    runtime::dos::set_hooks(runtime::dos::Hooks {
        int: crate::flat::interrupt,
        port_in: crate::flat::hw::port_in,
        port_out: crate::flat::hw::port_out,
        descriptor: crate::flat::dpmi::descriptor,
    });
    crate::flat::setup_bios(&mut c.memory);
    c.memory.bytes[LIN as usize..LIN as usize + CODE.len()].copy_from_slice(CODE);
    c.memory.bytes[AT as usize..AT as usize + 0x32].fill(0);
    c
}

fn call_0301(c: &mut Context, flags: u16, ip: u16) {
    c.memory.write::<u16>(AT + 0x20, flags);
    c.memory.write::<u16>(AT + 0x2a, ip);
    c.memory.write::<u16>(AT + 0x2c, SEG);
    c.cpu.regs.set_cx(0);
    c.cpu.regs.edi = AT;
    c.cpu.regs.set_ax(0x0301);
    int31(c);
}

/// A key arriving while a 0301h procedure spins on memory (no port I/O, no `int`) runs the
/// real-mode IRQ1 handler in the middle of the procedure, which then sees its count and returns.
/// It used to wait for the procedure's end, which never came: 50M instructions, then 8001h.
#[test]
fn irq_reaches_spinning_real_mode_procedure() {
    run(|| {
        let mut c = setup();
        c.memory.write::<u16>(0x09 * 4, 0);
        c.memory.write::<u16>(0x09 * 4 + 2, SEG);
        runtime::dos::set_if(true);
        crate::flat::hw::port_out(&mut c, 0x21, 8, 0xfd); // IRQ1 only
        state().hw.kbd_queue.push_back(0x1e);

        call_0301(&mut c, 0x0202, 0x20); // flags: IF
        assert!(
            !cf(&c),
            "the procedure returned (ax {:04x})",
            c.cpu.regs.get_ax()
        );
        assert_eq!(
            c.memory.read::<u32>(AT + 0x14) & 0xff,
            1,
            "dl: the handler ran once, during the procedure"
        );
        assert!(!c.cpu.real_mode);
        assert!(!state().in_irq);
    });
}

/// A 0301h call into zeroed memory (issue 1717: Shadow Warrior's call ran 50M `add [bx+si],al`
/// before failing) fails once it has run ZEROED_RUN of them in a row: here 512 lead to a retf at
/// 1100:0600h, which it never reaches.
#[test]
fn rm_call_into_zeroed_memory_fails_early() {
    run(|| {
        let mut c = setup();
        c.memory.bytes[LIN as usize + 0x200..LIN as usize + 0x600].fill(0);
        c.memory.write::<u8>(LIN + 0x600, 0xcb); // retf
        call_0301(&mut c, 0x0002, 0x200);
        assert!(cf(&c), "zeroed memory isn't run to the retf");
        assert_eq!(c.cpu.regs.get_ax(), 0x8001);
        // Code with a few zero words in it (a 00 00 run shorter than ZEROED_RUN) still runs.
        c.memory.bytes[LIN as usize + 0x200..LIN as usize + 0x5f0].fill(0x90); // nop
        call_0301(&mut c, 0x0002, 0x200);
        assert!(!cf(&c), "nops then 8 zero words then retf");
    });
}

/// Issue 1724: FS and GS as the real-mode code leaves them come back in the call structure
/// (DPMI 0.9 0300h-0302h: "ES:(E)DI = selector:offset of modified real mode call structure";
/// FS at 26h, GS at 28h). 1100:0040: mov ax,1234h; mov fs,ax; mov ax,5678h; mov gs,ax; retf.
#[test]
fn rm_call_returns_fs_gs() {
    run(|| {
        let mut c = setup();
        let code = [
            0xb8, 0x34, 0x12, 0x8e, 0xe0, 0xb8, 0x78, 0x56, 0x8e, 0xe8, 0xcb,
        ];
        let at = LIN as usize + 0x40;
        c.memory.bytes[at..at + code.len()].copy_from_slice(&code);
        call_0301(&mut c, 0x0002, 0x40);
        assert!(!cf(&c));
        assert_eq!(
            (
                c.memory.read::<u16>(AT + 0x26),
                c.memory.read::<u16>(AT + 0x28)
            ),
            (0x1234, 0x5678)
        );
    });
}
