//! Hardware interrupts on the host's locked stack (DPMI 0.9, "Hardware Interrupts": the host
//! switches to a locked protected-mode stack of its own). Issue 1503: X-COM's timer handler
//! ran on that stack with the program's SS, so Watcom's stack check (which skips a foreign
//! SS) printed "Stack Overflow!" and exited.

use super::*;
use crate::flat::{ISR_STACK, SEL_ISR_STACK};
use runtime::{Cont, ContFn, RETURN_FROM_X86_ADDR32};

/// A hardware interrupt handler: records SS at 3800h and ESP at 3804h, irets.
fn pm_record_stack(ctx: &mut Context) -> Cont {
    ctx.memory.write::<u16>(0x3800, ctx.cpu.regs.ss);
    ctx.memory.write::<u32>(0x3804, ctx.cpu.regs.esp);
    ctx.pop32();
    ctx.pop32(); // cs
    ctx.pop32(); // eflags
    Cont(Context::return_from_x86, 0)
}

const PM_RECORD_STACK: u32 = 0x40_0300;

static BLOCKS: [(u32, ContFn); 2] = [
    (PM_RECORD_STACK, pm_record_stack),
    (RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

#[test]
fn hardware_interrupt_runs_on_a_stack_selector_of_its_own() {
    run(|| {
        let mut c = ctx_with(&BLOCKS);
        crate::flat::setup_bios(&mut c.memory);
        c.cpu.regs.ss = SEL_DATA;
        c.cpu.regs.esp = 0x2_0000;
        crate::flat::call_handler(&mut c, PM_RECORD_STACK, true);
        let (ss, esp) = (c.memory.read::<u16>(0x3800), c.memory.read::<u32>(0x3804));
        assert_eq!(ss, SEL_ISR_STACK, "the handler's SS is the host stack's");
        assert_ne!(ss, SEL_DATA);
        assert!((ISR_STACK.0..ISR_STACK.1).contains(&esp), "{esp:#x}");
        assert_eq!(runtime::dos::seg_base_of(ss), 0, "flat: base 0");
        // The program's stack comes back as it was.
        assert_eq!((c.cpu.regs.ss, c.cpu.regs.esp), (SEL_DATA, 0x2_0000));
        // A software interrupt (int 1Ch chained by the program) stays on the program's stack.
        crate::flat::call_handler(&mut c, PM_RECORD_STACK, false);
        assert_eq!(c.memory.read::<u16>(0x3800), SEL_DATA);
        assert!(c.memory.read::<u32>(0x3804) < 0x2_0000);
        // DPMI 0000h never hands the host stack's selector out.
        let mut s = crate::flat::dpmi::Selectors::new();
        assert!(!s.free(SEL_ISR_STACK));
        while let Some(sel) = s.alloc(1) {
            assert_ne!(sel, SEL_ISR_STACK);
        }
    });
}
