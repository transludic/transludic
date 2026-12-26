//! The far returns tc writes for a flat DOS program (retfw_tc.txt, which tc's
//! codegen/tests_retfw.rs keeps current), run: issues 2889 and 2936. Expected values are the Intel
//! SDM's (vol. 2B RET, far return to the same privilege level), as tests_retfw.rs has them for the
//! interpreter.

use crate::{CPU, Context, Memory};

/// tc's output, as a program's crate has it.
#[allow(warnings, clippy::all)]
mod tc {
    use crate as runtime;
    use crate::*;
    include!("retfw_tc.txt");
}

/// A nonzero code selector, so a return to (cs << 16) | ip differs from ip.
const CS: u16 = 0x1b;

/// Runs `f`, entered at 0x1000 with esp 0x8000 and the stack words `stack` from there: (eip, esp)
/// after it.
fn far_return(f: fn(&mut Context, u32) -> u32, stack: [u16; 4]) -> (u32, u32) {
    let mut c = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x1_0000),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    c.cpu.regs.cs = CS;
    c.cpu.regs.esp = 0x8000;
    for (at, w) in (0x8000..).step_by(2).zip(stack) {
        c.memory.write::<u16>(at, w);
    }
    let to = f(&mut c, 0x1000);
    (to, c.cpu.regs.esp)
}

#[test]
fn a_flat_dos_retfw_pops_ip16_and_cs16() {
    // [esp] IP, [esp+2] CS: the 16:16 pointer. A 32-bit read of [esp] has CS in its upper half.
    let (retfw, retfw_8) = (tc::retfw::f_1000, tc::retfw_8::f_1000);
    assert_eq!(far_return(retfw, [0x1234, CS, CS, 0]), (0x1234, 0x8004));
    // retfw 8: 4 bytes of pops, then 8 more.
    assert_eq!(far_return(retfw_8, [0xbeef, CS, CS, 0]), (0xbeef, 0x800c));
}

#[test]
fn a_flat_dos_retfd_pops_eip32_and_cs32() {
    // EIP 0x0040_1234, then the selector's dword (CS, 0).
    let (retfd, retfd_8) = (tc::retfd::f_1000, tc::retfd_8::f_1000);
    let stack = [0x1234, 0x0040, CS, 0];
    assert_eq!(far_return(retfd, stack), (0x0040_1234, 0x8008));
    assert_eq!(far_return(retfd_8, stack), (0x0040_1234, 0x8010));
}
