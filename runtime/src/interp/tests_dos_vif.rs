//! A flat DOS program's interrupt flag in the interpreter (issue 1743).

use super::tests::{context, run_code, serial};

/// cli; pushfd; pop eax; sti; pushfd; pop ebx; pushf; pop cx; pushw 0; popfw; pushfd; pop edx;
/// pushw 0x200; popfw; pushfd; pop esi; push 0; popfd; ret
const DOS_IF: &[u8] = &[
    0xfa, 0x9c, 0x58, 0xfb, 0x9c, 0x5b, 0x66, 0x9c, 0x66, 0x59, 0x66, 0x6a, 0x00, 0x66, 0x9d, 0x9c,
    0x5a, 0x66, 0x68, 0x00, 0x02, 0x66, 0x9d, 0x9c, 0x5e, 0x6a, 0x00, 0x9d, 0xc3,
];

/// A flat DOS program's interrupt flag is runtime::dos's IF, in interpreted code as in
/// translated code (tc codegen/misc.rs, issue 497): cli/sti set it, pushf(d) pushes it as bit 9
/// and popf(d) restores it from there (Intel SDM vol. 2A/2B CLI, STI, PUSHF, POPF: IF is
/// eflags bit 9). Issue 1743: the interpreter's cli/sti did nothing and pushf(d)/popf(d) used
/// the context's flags. The context's own IF is set first, so a pass shows the virtual one.
#[test]
fn flat_dos_interrupt_flag() {
    // In a process of its own: the hooks stay, and the tests of a Windows program need none.
    let name = concat!(module_path!(), "::flat_dos_interrupt_flag");
    if !super::tests_epoch::in_child("THESEUS_DOS_VIF_TEST_CHILD", name) {
        return;
    }
    let _serial = serial();
    crate::dos::set_hooks(crate::dos::Hooks {
        int: super::tests_real::hook_int,
        port_in: super::tests_real::hook_in,
        port_out: super::tests_real::hook_out,
        descriptor: |_| None,
    });
    crate::dos::set_if(true);
    let mut ctx = context(DOS_IF);
    ctx.cpu.flags = crate::Flags::from_bits_retain(ctx.cpu.flags.bits() | 0x200);
    run_code(&mut ctx);
    let enabled = crate::dos::interrupts_enabled();
    crate::dos::set_if(true);
    let r = &ctx.cpu.regs;
    assert_eq!(r.eax & 0x200, 0, "pushfd after cli, real IF set");
    assert_eq!(r.ebx & 0x200, 0x200, "pushfd after sti");
    assert_eq!(r.ecx & 0x200, 0x200, "pushf after sti");
    assert_eq!(r.edx & 0x200, 0, "popfw of 0 clears IF");
    assert_eq!(r.esi & 0x200, 0x200, "popfw of 0x200 sets IF");
    assert!(!enabled, "popfd of 0 clears IF");
}
