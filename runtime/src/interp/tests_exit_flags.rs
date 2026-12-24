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

#[test]
fn rep_cmps_scas_then_jz_needs_the_live_flags() {
    // A rep cmps/scas with ECX = 0 compares nothing and leaves the flags (Intel SDM vol. 2B
    // REP/REPE/REPNE: "if the count register is 0, the instruction is not executed").
    // repe cmpsb; jz +0
    assert!(!exit_ok(&at(&[0xf3, 0xa6, 0x74, 0x00]), PC));
    // repne scasb; jz +0
    assert!(!exit_ok(&at(&[0xf2, 0xae, 0x74, 0x00]), PC));
    // repe cmpsd; jz +0
    assert!(!exit_ok(&at(&[0xf3, 0xa7, 0x74, 0x00]), PC));
}

#[test]
fn a_single_cmps_writes_them() {
    // cmpsb; jz +0
    assert!(exit_ok(&at(&[0xa6, 0x74, 0x00]), PC));
}

/// Direct jumps are followed: at the head of `dec ecx; jnz head; ...` CF is live only if what
/// comes after the loop reads it.
#[test]
fn a_short_loops_head_is_judged_by_what_follows() {
    // dec ecx; jnz head; ret
    assert!(exit_ok(&at(&[0x49, 0x75, 0xfd, 0xc3]), PC));
    // dec ecx; jnz head; jc +0; ret
    assert!(!exit_ok(&at(&[0x49, 0x75, 0xfd, 0x72, 0x00, 0xc3]), PC));
    // The taken side reads it: dec ecx; jnz +1; ret; adc eax, 0; ret
    assert!(!exit_ok(
        &at(&[0x49, 0x75, 0x01, 0xc3, 0x83, 0xd0, 0x00, 0xc3]),
        PC
    ));
    // One block reached with CF written and without. dec ecx; jz a; clc; a: jc +0; ret
    assert!(!exit_ok(
        &at(&[0x49, 0x74, 0x01, 0xf8, 0x72, 0x00, 0xc3]),
        PC
    ));
    // A loop without an end reads nothing; a jump to an unknown address may.
    assert!(exit_ok(&at(&[0xeb, 0xfe]), PC));
    assert!(!exit_ok(&at(&[0x49, 0xff, 0xe0]), PC));
}

/// A jump past the end of memory isn't followed (on wasm the read would trap).
#[test]
fn a_target_past_the_end_of_memory_is_not_read() {
    // jmp far; dec ecx, jz far, ret
    let ctx = at(&[0xe9, 0x00, 0x00, 0x00, 0x70]);
    assert!(PC as usize + 0x7000_0005 > ctx.memory.bytes.len());
    assert!(!exit_ok(&ctx, PC));
    assert!(!exit_ok(
        &at(&[0x49, 0x0f, 0x84, 0x00, 0x00, 0x00, 0x70, 0xc3]),
        PC
    ));
}
