//! The default protected-mode vectors point at code inside the guest that isn't a bare IRET
//! (issue 1575: I Have No Mouth's mouse check reads vector 33h's first byte; at 0xFFFFFE00 the
//! read trapped on the web, past the guest).

use super::*;
use crate::flat::dpmi::int31;
use crate::flat::int21::int21;
use crate::flat::{DEFAULT_CODE, SEL_CODE, setup_bios};

/// The handler at `ofs` is inside the guest (below the first megabyte's end, as the BIOS's
/// code) and its first byte is not an IRET (CFh).
fn check_handler(c: &Context, what: &str, sel: u16, ofs: u32) {
    assert_eq!(sel, SEL_CODE, "{what}: selector");
    assert!(
        ofs < 0x10_0000,
        "{what}: {ofs:#x} is past the first megabyte"
    );
    let byte = c.memory.bytes[ofs as usize];
    assert_ne!(
        byte, 0xcf,
        "{what}: a bare IRET reads as 'no handler' (no mouse driver)"
    );
    assert_eq!(c.memory.bytes[ofs as usize..][..2], DEFAULT_CODE, "{what}");
}

#[test]
fn default_pm_vectors_are_readable_and_not_iret() {
    run(|| {
        let saved = std::mem::replace(&mut *state(), State::new());
        let mut c = ctx();
        setup_bios(&mut c.memory);
        for n in [0x08u8, 0x1c, 0x33] {
            // int 21h 35h: es:ebx.
            c.cpu.regs.eax = 0x3500 | u32::from(n);
            int21(&mut c);
            let (sel, ofs) = (c.get_sreg(0), c.cpu.regs.ebx);
            check_handler(&c, &format!("int 21h 35{n:02x}h"), sel, ofs);
            // DPMI 0204h: cx:edx.
            c.cpu.regs.set_bl(n);
            c.cpu.regs.set_ax(0x0204);
            int31(&mut c);
            let (sel, ofs) = (c.cpu.regs.get_cx(), c.cpu.regs.edx);
            check_handler(&c, &format!("DPMI 0204h vector {n:02x}h"), sel, ofs);
        }
        // DPMI 0202h: the default exception handler, cx:edx.
        c.cpu.regs.set_bl(0x0d);
        c.cpu.regs.set_ax(0x0202);
        int31(&mut c);
        let (sel, ofs) = (c.cpu.regs.get_cx(), c.cpu.regs.edx);
        check_handler(&c, "DPMI 0202h exception 0Dh", sel, ofs);
        *state() = saved;
    });
}
