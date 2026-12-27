//! P36: the test comparison harness (`tests_tcexec_fns::compare` / `diff`) must NOT treat
//! integers that happen to look like IEEE-754 NaN bit patterns (e.g. `-2` = `0xffff_fffe` vs
//! `-3` = `0xffff_fffd`) as equal in GPRs or non-FP memory slots. NaN bit-pattern differences
//! are allowed only at memory slots where the function actually stored floating-point values.

use crate::tests_tcexec_fns::{CODE, DATA, DONE, assemble, b, diff, init, interp_until, out};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

#[test]
fn integer_nan_like_values_must_not_match_while_fp_store_nans_still_match() {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );

    // Function with:
    // - [edi + 0]: actual FP store (`fstp dword [edi]`) of NaN
    // - [edi + 4]: integer store (`mov dword [edi + 4], -2`)
    // - [edi + 8]: FP store later overwritten by an integer store (`mov dword [edi + 8], -2`)
    // - eax: integer return value `-2` (0xffff_fffe, which reads as an f32 NaN!)
    let asm = b(|a| {
        a.fld(dword_ptr(esi))?;
        a.fstp(dword_ptr(edi))?;
        a.mov(dword_ptr(edi + 4), 0xffff_fffeu32)?;
        a.fld(dword_ptr(esi))?;
        a.fstp(dword_ptr(edi + 8))?;
        a.mov(dword_ptr(edi + 8), 0xffff_fffeu32)?;
        a.mov(eax, 0xffff_fffeu32)?;
        a.ret()
    });
    let code = assemble(&asm, CODE, "p36_fp_and_int");
    ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);

    init(&mut ctx, 0);
    ctx.cpu.fpu.st_top = 8;
    ctx.memory.write::<u32>(DATA, 0x7fc0_0000); // quiet NaN
    ctx.cpu.regs.esi = DATA;
    ctx.cpu.regs.edi = DATA + 0x100;
    let pc = interp_until(&mut ctx, CODE, 10_000, Some(DONE)).unwrap();
    assert_eq!(pc, DONE);
    let interp_out = out(&ctx, pc);

    // 1. GPR: -2 (0xffff_fffe) vs -3 (0xffff_fffd) MUST fail even with plain_fp = 4!
    {
        let mut c = out(&ctx, pc);
        c.plain_fp = 4;
        c.regs[0] = 0xffff_fffd; // -3 instead of -2
        let bad = diff(&c, &interp_out, 0x8c5);
        assert!(
            !bad.is_empty(),
            "GPR -3 vs -2 must not be masked as f32 NaN (plain_fp=4)"
        );
    }

    // 2. Non-FP memory slot [edi + 4]: -2 vs -3 MUST fail even with plain_fp = 4!
    {
        let mut c = out(&ctx, pc);
        c.plain_fp = 4;
        c.mem[0x104..0x108].copy_from_slice(&0xffff_fffdu32.to_le_bytes());
        let bad = diff(&c, &interp_out, 0x8c5);
        assert!(
            !bad.is_empty(),
            "integer memory store -3 vs -2 at [edi+4] must not be masked as f32 NaN"
        );
    }

    // 3. Overwritten FP memory slot [edi + 8]: FP store overwritten by integer store MUST fail!
    {
        let mut c = out(&ctx, pc);
        c.plain_fp = 4;
        c.mem[0x108..0x10c].copy_from_slice(&0xffff_fffdu32.to_le_bytes());
        let bad = diff(&c, &interp_out, 0x8c5);
        assert!(
            !bad.is_empty(),
            "FP slot overwritten by integer store at [edi+8] must not be masked as f32 NaN"
        );
    }

    // 4. Actual FP memory slot [edi + 0]: two differing f32 NaN bit patterns MUST still pass!
    {
        let mut c = out(&ctx, pc);
        c.plain_fp = 4;
        c.mem[0x100..0x104].copy_from_slice(&0xffc0_1234u32.to_le_bytes());
        let bad = diff(&c, &interp_out, 0x8c5);
        assert!(
            bad.is_empty(),
            "actual FP store slot [edi+0] with differing NaNs should pass, got: {bad:?}"
        );
    }
}
