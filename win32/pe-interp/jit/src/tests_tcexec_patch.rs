//! tc IR functions whose operands the program patches (code in a writable section, or one
//! detect_smc found patched): Rust mode reads their displacements and immediates from the code
//! bytes at run time (tc codegen smc_offsets, get_op), and so must the IR
//! (front::Formed::with_patched); run whole against the interpreter, which decodes the bytes
//! as they are (tests_tcexec_fns' harness). Quake's asm build patches its span loops' operands
//! (R_Surf8Patch) from other functions, as the callee here does.

use iced_x86::code_asm::*;
use iced_x86::{Decoder, DecoderOptions};

use crate::tests_exec::{Asm, DATA};
use crate::tests_tcexec_fns::{CODE, Fun, Hooks, Out, SPAN, WVALS, check_hooked, fun};

/// The patched instructions, after the 5-byte call at CODE: (bytes, the offset of the constant
/// the callee patches, which is a displacement (else the immediate), its size).
const SECTION: [(&[u8], u32, bool, usize); 21] = [
    // mov eax, [DATA+0x80] (moffs): DATA + (8k & 0x78).
    (&[0xa1, 0x80, 0x00, 0x0c, 0x00], 1, true, 4),
    // add eax, 0x12345678: edx.
    (&[0x81, 0xc0, 0x78, 0x56, 0x34, 0x12], 2, false, 4),
    // add eax, 0x7f (imm8, sign-extended): dl.
    (&[0x83, 0xc0, 0x7f], 2, false, 1),
    // mov ecx, 0x11223344: eax.
    (&[0xb9, 0x44, 0x33, 0x22, 0x11], 1, false, 4),
    // mov ebx, [edi+0x80] (disp32): 4k & 0x7c.
    (&[0x8b, 0x9f, 0x80, 0x00, 0x00, 0x00], 2, true, 4),
    // lea ebp, [edi+0x10] (disp8, sign-extended): -4k (lea: the address itself, so zero
    // extension shows whatever memory holds).
    (&[0x8d, 0x6f, 0x10], 2, true, 1),
    // sub ax, 0x1234: dx.
    (&[0x66, 0x2d, 0x34, 0x12], 2, false, 2),
    // shld edx, eax, 1: k + 3.
    (&[0x0f, 0xa4, 0xc2, 0x01], 3, false, 1),
    // mov cl, 5: dh.
    (&[0xb1, 0x05], 1, false, 1),
    // push 0x12345678 (then pop esi): eax + edx.
    (&[0x68, 0x78, 0x56, 0x34, 0x12], 1, false, 4),
    // rol ecx, 3: dl.
    (&[0xc1, 0xc1, 0x03], 2, false, 1),
    // rcr ebx, 1 (the imm8 form): al.
    (&[0xc1, 0xdb, 0x01], 2, false, 1),
    // rcr cl, 2: k + 1 (9 and 18 turn it whole: nothing changes).
    (&[0xc0, 0xd9, 0x02], 2, false, 1),
    // rcr dx, 2: 2k + 3 (17: a whole turn).
    (&[0x66, 0xc1, 0xda, 0x02], 3, false, 1),
    // enter 0x10, 0: dx.
    (&[0xc8, 0x10, 0x00, 0x00], 1, false, 2),
    // mov edi, esp; leave
    (&[0x89, 0xe7, 0xc9], 0, false, 0),
    // jmp +0: the shl heads a block, so the flags it keeps at count 0 come in from the block
    // before (live across the edge: a patched count defines no flags).
    (&[0xeb, 0x00], 0, false, 0),
    // shl eax, 1: k, so 0 (no flag changes: shld's and rcr's stay) in the first run. The last
    // to set flags.
    (&[0xc1, 0xe0, 0x01], 2, false, 1),
    // lea ebp, [edx+ebp]: the next row loads edx, which until here is all that shows what
    // shld and rcr dx left.
    (&[0x8d, 0x2c, 0x2a], 0, false, 0),
    // mov edx, [DATA+0x80] (modrm 00/101, Quake's `mov edx, [12345678h]` at 432a18, issue
    // 2481): DATA + (8k & 0x78). Neither sets flags, so the shl above stays the last.
    (&[0x8b, 0x15, 0x80, 0x00, 0x0c, 0x00], 2, true, 4),
    // pop esi; ret
    (&[0x5e, 0xc3], 0, false, 0),
];

/// The address of `SECTION[n]`'s patched constant.
fn at(n: usize) -> i32 {
    let o: usize = SECTION[..n].iter().map(|s| s.0.len()).sum();
    (CODE + 5 + (o + SECTION[n].1 as usize) as u32) as i32
}

/// Every patched constant, as the callee writes it, changes the function's results in some
/// run (16 runs: k = 0..15): a displacement (with a base register and alone), a moffs, imm8
/// (sign-extended or not), imm16, imm32, and the counts of shl (0 in the first run), shld, rol
/// and rcr.
///
/// The absolute load's result is also worked out by hand. It is the last write of EDX, and no
/// store of the function or of the patcher goes to the data: EDX at the end is the dword that
/// the harness's `init` left at DATA + 8k (k < 16, so 8k & 0x78 is 8k). `init` fills word w of
/// the data with WVALS[(k + 7w) % 16], and this is word 2k: WVALS[15k % 16], which is
/// WVALS[(16 - k) % 16]. (Its doubles start at DATA + 0x80, above every address read here; a
/// displacement left as the image has it reads the first of them.)
#[test]
fn tc_patched_operands() {
    // Run 0 reads word 0 (WVALS[0]) and run 1 word 2 (WVALS[(1 + 14) % 16]).
    let loaded = |k: usize| WVALS[(16 - k) % 16];
    assert_eq!((loaded(0), loaded(1)), (0x3f80_0000, 0x3eaa_aaab));
    assert_eq!(loaded(5), WVALS[(5 + 7 * 10) % 16]);
    // The table's offsets are where iced (as tc's smc_offsets) puts the constants.
    let mut ip = CODE as u64 + 5;
    for (n, (b, o, disp, size)) in SECTION.iter().enumerate() {
        let mut d = Decoder::with_ip(32, b, ip, DecoderOptions::NONE);
        let i = d.decode();
        let co = d.get_constant_offsets(&i);
        if *size != 0 {
            assert_eq!(i.len(), b.len(), "section {n}: {i:?}");
            let got = if *disp {
                (co.displacement_offset(), co.displacement_size())
            } else {
                (co.immediate_offset(), co.immediate_size())
            };
            assert_eq!(got, (*o as usize, *size), "section {n}: {i:?}");
        }
        ip += b.len() as u64;
    }
    let body: Asm = Box::new(|a: &mut CodeAssembler| {
        // The patcher: the slot after this one.
        a.call(CODE as u64 + SPAN as u64)?;
        for (b, ..) in SECTION {
            a.db(b)?;
        }
        Ok(())
    });
    let patcher: Asm = Box::new(|a: &mut CodeAssembler| {
        a.mov(ecx, ebx)?;
        a.shl(ecx, 3)?;
        a.and(ecx, 0x78)?;
        a.add(ecx, DATA as i32)?;
        a.mov(dword_ptr(at(0)), ecx)?;
        a.mov(dword_ptr(at(1)), edx)?;
        a.mov(byte_ptr(at(2)), dl)?;
        a.mov(dword_ptr(at(3)), eax)?;
        a.mov(ecx, ebx)?;
        a.shl(ecx, 2)?;
        a.and(ecx, 0x7c)?;
        a.mov(dword_ptr(at(4)), ecx)?;
        a.mov(ecx, ebx)?;
        a.shl(ecx, 2)?;
        a.neg(ecx)?;
        a.mov(byte_ptr(at(5)), cl)?;
        a.mov(word_ptr(at(6)), dx)?;
        a.lea(ecx, ptr(ebx + 3))?;
        a.mov(byte_ptr(at(7)), cl)?;
        a.mov(byte_ptr(at(8)), dh)?;
        a.lea(ecx, ptr(eax + edx))?;
        a.mov(dword_ptr(at(9)), ecx)?;
        a.mov(byte_ptr(at(10)), dl)?;
        a.mov(byte_ptr(at(11)), al)?;
        a.lea(ecx, ptr(ebx + 1))?;
        a.mov(byte_ptr(at(12)), cl)?;
        a.lea(ecx, ptr(ebx * 2 + 3))?;
        a.mov(byte_ptr(at(13)), cl)?;
        a.mov(word_ptr(at(14)), dx)?;
        a.mov(ecx, ebx)?;
        a.shl(ecx, 3)?;
        a.and(ecx, 0x78)?;
        a.add(ecx, DATA as i32)?;
        a.mov(dword_ptr(at(19)), ecx)?;
        a.mov(byte_ptr(at(17)), bl)?;
        a.ret()
    });
    let f = Fun {
        writable: true,
        ..fun("patched operands", body, vec![patcher])
    };
    check_hooked(
        "patched operands",
        vec![f],
        16,
        &Hooks {
            prep: &|_, _| {},
            oracle: &|_, k, c: &Out, _| {
                if c.regs[2] == loaded(k) {
                    return Vec::new();
                }
                vec![format!("edx {:x}, by hand {:x}", c.regs[2], loaded(k))]
            },
        },
    );
}
