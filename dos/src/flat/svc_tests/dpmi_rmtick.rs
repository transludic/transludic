//! The timer in a flat program whose real-mode code hooks it (issues 1719, 1720, 1721). DPMI 0.9
//! ("Interrupts"): a hardware interrupt with no protected-mode handler is reflected to the
//! real-mode vector; RBIL INT 08: the BIOS's handler counts the tick at 0040:006Ch and calls
//! int 1Ch; a hook chains to the vector it found with `pushf; call far`. The code is
//! hand-assembled (`.code16`) at 1100:0000h.

use super::*;

/// 1100:0000 IRQ0 hook: inc byte [cs:100h]; pushf; call far [cs:104h]; iret.
/// 1100:0020 int 1Ch hook: inc byte [cs:101h]; iret.
const CODE: &[u8] = &[
    0x2e, 0xfe, 0x06, 0x00, 0x01, 0x9c, 0x2e, 0xff, 0x1e, 0x04, 0x01, 0xcf, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x2e, 0xfe, 0x06, 0x01, 0x01, 0xcf,
];
const SEG: u16 = 0x1100;
const LIN: u32 = 0x11000;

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
    c.memory.bytes[LIN as usize + 0x100..LIN as usize + 0x108].fill(0);
    // The old IRQ0 vector, for the hook's chain: the BIOS's.
    let (cs, ip) = crate::flat::bios_vector(8);
    c.memory.write::<u16>(LIN + 0x104, ip);
    c.memory.write::<u16>(LIN + 0x106, cs);
    c
}

/// Fast timer ticks, IRQ0 alone unmasked, interrupts on: deliver what came due.
fn ticks(c: &mut Context) {
    crate::out(c, 0x43, 0x34);
    crate::out(c, 0x40, 0x00);
    crate::out(c, 0x40, 0x01); // 256: ~4.7 kHz
    crate::out(c, 0x21, 0xfe);
    runtime::dos::set_if(true);
    std::thread::sleep(std::time::Duration::from_millis(5));
    crate::flat::deliver_pending(c);
}

/// A real-mode IRQ0 hook and no protected-mode one: each tick runs the hook (1720), its chain to
/// the BIOS's vector counts the tick (1719: the stub ran the program's own hook's vector, which
/// did nothing), and the BIOS's tick calls the real-mode int 1Ch hook (1721).
#[test]
fn real_mode_irq0_hook_runs_and_chains() {
    run(|| {
        let mut c = setup();
        c.memory.write::<u16>(0x08 * 4, 0);
        c.memory.write::<u16>(0x08 * 4 + 2, SEG);
        c.memory.write::<u16>(0x1c * 4, 0x20);
        c.memory.write::<u16>(0x1c * 4 + 2, SEG);
        let t = c.memory.read::<u32>(0x46c);
        ticks(&mut c);
        let hook = c.memory.read::<u8>(LIN + 0x100) as u32;
        assert!(hook > 0, "the real-mode IRQ0 hook ran");
        assert_eq!(
            c.memory.read::<u32>(0x46c) - t,
            hook,
            "each chain to the BIOS counted the tick"
        );
        assert_eq!(
            c.memory.read::<u8>(LIN + 0x101) as u32,
            hook,
            "each tick ran the real-mode 1Ch hook"
        );
        assert!(!c.cpu.real_mode);
    });
}

/// The BIOS's IRQ0 handler and a real-mode int 1Ch hook (no protected-mode one): the hook runs
/// at each tick (1721; it was logged as not run).
#[test]
fn real_mode_user_tick_hook_runs() {
    run(|| {
        let mut c = setup();
        c.memory.write::<u16>(0x1c * 4, 0x20);
        c.memory.write::<u16>(0x1c * 4 + 2, SEG);
        let t = c.memory.read::<u32>(0x46c);
        ticks(&mut c);
        let n = c.memory.read::<u32>(0x46c) - t;
        assert!(n > 0, "ticks counted");
        assert_eq!(
            c.memory.read::<u8>(LIN + 0x101) as u32,
            n,
            "the 1Ch hook ran each tick"
        );
        assert!(!c.cpu.real_mode);
    });
}

/// Review round 1: a host service for interpreted real-mode code (its registers in the context,
/// protected mode on) delivers IRQ0 at the BIOS's default: the tick's 1Ch reflection must not
/// take the interrupt handler's SEL_ISR_STACK:ESP as a real-mode stack. It is refused (logged).
#[test]
fn tick_from_rm_service_doesnt_reflect_on_isr_stack() {
    run(|| {
        let mut c = setup();
        c.memory.write::<u16>(0x1c * 4, 0x20);
        c.memory.write::<u16>(0x1c * 4 + 2, SEG);
        // Real-mode code's registers, as rm_host_service leaves them for the service.
        c.cpu.regs.ss = 0x2000;
        c.cpu.regs.esp = 0x0100;
        c.cpu.real_mode = false;
        crate::flat::dpmi::set_rm_depth(1, 1);
        let t = c.memory.read::<u32>(0x46c);
        ticks(&mut c);
        crate::flat::dpmi::set_rm_depth(0, 0);
        assert!(c.memory.read::<u32>(0x46c) > t, "ticks counted");
        assert_eq!(
            c.memory.read::<u8>(LIN + 0x101),
            0,
            "the 1Ch hook didn't run on the ISR stack"
        );
    });
}

/// Issue 1722: protected-mode code inside a real-mode run (a 0303h callback's procedure, its
/// own SS:ESP) gets no reflection to a real-mode IRQ hook: refused, the hook not run, and
/// nothing pushed at selector*16+ESP.
#[test]
fn reflect_refused_from_pm_inside_rm_run() {
    run(|| {
        let mut c = setup();
        c.memory.write::<u16>(0x08 * 4, 0);
        c.memory.write::<u16>(0x08 * 4 + 2, SEG);
        c.cpu.real_mode = false;
        c.cpu.regs.ss = 0x0010;
        c.cpu.regs.esp = 0x0400;
        let below = 0x100 + 0x400 - 6;
        c.memory.bytes[below..below + 6].fill(0xaa);
        crate::flat::dpmi::set_rm_depth(1, 0);
        let ran = crate::flat::dpmi::reflect_irq(&mut c, 8);
        crate::flat::dpmi::set_rm_depth(0, 0);
        assert!(!ran, "refused");
        assert_eq!(c.memory.read::<u8>(LIN + 0x100), 0, "the hook didn't run");
        assert!(c.memory.bytes[below..below + 6].iter().all(|&b| b == 0xaa));
    });
}
