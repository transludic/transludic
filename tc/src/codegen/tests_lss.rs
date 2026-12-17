//! `lss esp` in a flat DOS program (issue 1767): translated code addresses the stack linearly,
//! so esp becomes the loaded offset plus the new ss's base, as after `mov ss; mov esp`.

use super::tests_tcdos::gen32_in;

#[test]
fn flat_lss_esp_adds_the_ss_base() {
    // lss esp,[442400h] (0F B2 /r, ModRM 25h: esp, disp32): m16:32, offset at +0, selector at
    // +4 (Intel SDM LDS/LES/LFS/LGS/LSS).
    let s = gen32_in(&[0x0f, 0xb2, 0x25, 0x00, 0x24, 0x44, 0x00], true);
    assert!(s.contains("ctx.set_sreg(2, fp_sel)"), "{s}");
    assert!(s.contains("fp_off.wrapping_add(ctx.seg_base(2))"), "{s}");
    // Set after ss, whose base it reads.
    let sreg = s.find("ctx.set_sreg(2").unwrap_or(usize::MAX);
    let base = s.find("ctx.seg_base(2)").unwrap_or(0);
    assert!(sreg < base, "{s}");
}

#[test]
fn flat_lss_other_register_is_the_raw_offset() {
    // lss eax,[442400h]: only esp is linear.
    let s = gen32_in(&[0x0f, 0xb2, 0x05, 0x00, 0x24, 0x44, 0x00], true);
    assert!(s.contains("ctx.set_sreg(2, fp_sel)"), "{s}");
    assert!(!s.contains("seg_base"), "{s}");
}
