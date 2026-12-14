//! exit_ok: a shift or rotate whose count may be 0 (by CL, or an immediate that masks to 0)
//! leaves every flag as it was (Intel SDM vol. 2B SAL/SAR/SHL/SHR, RCL/RCR/ROL/ROR, SHLD/SHRD:
//! "If the count is 0, the flags are not affected"), so it doesn't write the live flags the
//! translation would start without (issue 1744).

use super::exit_ok;

const PC: u32 = 0x1000;

fn at(code: &[u8]) -> crate::Context {
    let mut ctx = crate::test_context();
    for (i, &b) in code.iter().enumerate() {
        ctx.memory.write::<u8>(PC + i as u32, b);
    }
    ctx
}

#[test]
fn shift_by_cl_then_jz_needs_the_live_flags() {
    // shl edx, cl; jz +0
    assert!(!exit_ok(&at(&[0xd3, 0xe2, 0x74, 0x00]), PC));
    // ror eax, cl; jz +0
    assert!(!exit_ok(&at(&[0xd3, 0xc8, 0x74, 0x00]), PC));
    // shld eax, edx, cl; jz +0
    assert!(!exit_ok(&at(&[0x0f, 0xa5, 0xd0, 0x74, 0x00]), PC));
    // shl edx, 0 (imm8 0, count 0); jz +0
    assert!(!exit_ok(&at(&[0xc1, 0xe2, 0x00, 0x74, 0x00]), PC));
    // shl edx, 32 (masks to 0); jz +0
    assert!(!exit_ok(&at(&[0xc1, 0xe2, 0x20, 0x74, 0x00]), PC));
}

#[test]
fn shift_by_a_nonzero_immediate_writes_them() {
    // shl edx, 1; jz +0: the shift sets ZF (and every flag tc keeps).
    assert!(exit_ok(&at(&[0xd1, 0xe2, 0x74, 0x00]), PC));
    // shr edx, 3; jz +0
    assert!(exit_ok(&at(&[0xc1, 0xea, 0x03, 0x74, 0x00]), PC));
}
