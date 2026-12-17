//! Selector 0040h: the BIOS data area (linear 400h), as DOS/4GW and Windows' DPMI host give
//! it. The IHNM demo's retrace wait (4299fdh: `mov ax,40h; mov ds,ax; mov eax,[63h]`) reads the
//! CRTC base port from 40h:63h; with base 0 it read the IVT instead and spun on port 19F6h.

use super::*;
use crate::flat::dpmi::int31;
use crate::flat::{SEL_BIOS_DATA, SEL_ENV, SEL_PSP};

#[test]
fn selector_40h_is_the_bios_data_area() {
    run(|| {
        let mut c = ctx();
        crate::flat::setup_bios(&mut c.memory);
        crate::flat::set_fixed_bases();
        assert_eq!(runtime::dos::seg_base_of(SEL_BIOS_DATA), 0x400);
        // The CRTC base port the BIOS data area holds (colour: 3D4h), read through DS=40h.
        c.set_sreg(3, SEL_BIOS_DATA);
        let at = c.seg_base(3) + 0x63;
        assert_eq!(c.memory.read::<u16>(at), 0x3d4);
        // DPMI 0006h (get segment base) agrees.
        c.cpu.regs.set_bx(SEL_BIOS_DATA);
        c.cpu.regs.set_ax(0x0006);
        int31(&mut c);
        assert!(!cf(&c));
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dx()), (0, 0x400));
        // The other fixed selectors keep theirs.
        assert_ne!(runtime::dos::seg_base_of(SEL_PSP), 0);
        assert_ne!(runtime::dos::seg_base_of(SEL_ENV), 0);
        // DPMI 0001h never frees it and 0000h never hands it out.
        let mut s = crate::flat::dpmi::Selectors::new();
        assert!(!s.free(SEL_BIOS_DATA));
        while let Some(sel) = s.alloc(1) {
            assert_ne!(sel >> 3, SEL_BIOS_DATA >> 3);
        }
    });
}
