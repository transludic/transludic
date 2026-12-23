//! tc IR functions the program rewrites the instructions of (tc codegen smc.rs, the "smc
//! sites"): a guard before each compares the code bytes that decide it, and other bytes leave
//! with EXIT_GUARD for the interpreter, as Rust mode's sites do. Run whole against the
//! interpreter (tests_tcexec_fns' harness), which decodes the bytes as they are.

use iced_x86::code_asm::*;

use crate::front::ByteCheck;
use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{CODE, Fun, SPAN, check, fun};

/// The function, after a 5-byte call to the patcher.
const BODY: [&[u8]; 9] = [
    // cmp eax, edx; jmp +0: the flags the first guard leaves with come from another block.
    &[0x39, 0xd0, 0xeb, 0x00],
    // mov ecx, esi
    &[0x8b, 0xce],
    // fld dword [esi]; fld dword [esi+4]
    &[0xd9, 0x06, 0xd9, 0x46, 0x04],
    // Site: add eax, ecx (29h, sub, in every 4th run).
    &[0x01, 0xc8],
    // Site: add ebx, 12345678h (ModRM EBh, sub, in every 4th run; the operand is edx in all).
    &[0x81, 0xc3, 0x78, 0x56, 0x34, 0x12],
    // Site: fld st(0); fmul st, st(1), qbench_asm's (its fmul is fadd in every 4th run).
    &[0xd9, 0xc0, 0xd8, 0xc9],
    // fstp dword [esi+8]; fstp dword [esi+0Ch]
    &[0xd9, 0x5e, 0x08, 0xd9, 0x5e, 0x0c],
    // fstp dword [esi+10h]
    &[0xd9, 0x5e, 0x10],
    &[0xc3],
];

/// The address of `BODY[n]`.
fn at(n: usize) -> u32 {
    CODE + 5 + BODY[..n].iter().map(|b| b.len() as u32).sum::<u32>()
}

/// Of 16 runs (k = 0..15 in ebx), each of the three sites is rewritten in 4: those leave at its
/// guard with the state the interpreter gets there (registers, flags, x87 stack); the other 4
/// return, the operand patched in all of them being read, not compared. With and without the
/// counted build, whose count ends before the guard.
#[test]
fn tc_rewritten_sites() {
    let (s1, s2, s3) = (at(3), at(4), at(5));
    let bytes = |addr: u32, size: u8, mask: u32, val: u32| ByteCheck {
        addr,
        size,
        mask,
        val,
    };
    let checks = vec![
        (s1, vec![bytes(s1, 2, 0xffff, 0xc801)]),
        (s2, vec![bytes(s2, 4, 0xffff, 0xc381)]),
        // Two compares: either one that differs leaves (here the second).
        (
            s3,
            vec![
                bytes(s3, 2, 0xffff, 0xc0d9),
                bytes(s3 + 2, 2, 0xffff, 0xc9d8),
            ],
        ),
    ];
    for count in [None, Some(0)] {
        let body: Asm = Box::new(|a: &mut CodeAssembler| {
            a.call(CODE as u64 + SPAN as u64)?;
            for b in BODY {
                a.db(b)?;
            }
            Ok(())
        });
        let patcher: Asm = Box::new(move |a: &mut CodeAssembler| {
            // Every byte is written in every run (memory stays patched between runs).
            for (k, to, was, by) in [
                (1, s1, 0x01, 0x28),
                (2, s2 + 1, 0xc3, 0x28),
                (3, s3 + 3, 0xc9, -8),
            ] {
                a.mov(ecx, ebx)?;
                a.and(ecx, 3)?;
                a.cmp(ecx, k)?;
                a.sete(cl)?;
                a.movzx(ecx, cl)?;
                a.imul_3(ecx, ecx, by)?;
                a.add(ecx, was)?;
                a.mov(byte_ptr(to as i32), cl)?;
            }
            a.mov(dword_ptr(s2 as i32 + 2), edx)?;
            a.ret()
        });
        let f = Fun {
            writable: true,
            count,
            site: Some((checks.clone(), 12)),
            ..fun("rewritten sites", body, vec![patcher])
        };
        check("rewritten sites", vec![f], 16);
    }
}
