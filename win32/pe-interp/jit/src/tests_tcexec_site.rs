//! tc IR functions the program rewrites the instructions of (tc codegen smc.rs, the "smc
//! sites"): a guard before each compares the code bytes that decide it, and other bytes leave
//! with EXIT_GUARD for the interpreter, as Rust mode's sites do. Run whole against the
//! interpreter (tests_tcexec_fns' harness), which decodes the bytes as they are.

use iced_x86::code_asm::*;

use crate::front::ByteCheck;
use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{CODE, DONE, Fun, Hooks, Out, SPAN, check, check_hooked, fun};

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

/// What `aam 10` leaves for AL (Intel SDM vol. 2A AAM: AH = AL / 10, AL = AL % 10; SF, ZF and
/// PF by the new AL, the others undefined): AX, ZF, SF, PF.
fn aam_10(value: u8) -> (u32, bool, bool, bool) {
    let (tens, units) = (value / 10, value % 10);
    let both = (tens as u32) << 8 | units as u32;
    (both, units == 0, units >= 0x80, units.count_ones() % 2 == 0)
}

/// aam's base is a byte both of tc's generators bake, so a store into it makes the instruction
/// a site (issue 2574; tc tests_smc a_store_into_a_baked_operand_is_a_site has this compare of
/// both its bytes). Of 16 runs (k = 0..15 in ebx) four find `aam 16` and leave at the guard,
/// with EAX as it was: runs 6, 7, 14 and 15, two in each of the scheduler's modes (the harness
/// takes the mode from k's low bit). The others return what `aam 10` gives, by hand.
#[test]
fn tc_rewritten_aam_base() {
    // 255 is 25 tens and 5; 128 is 12 and 8; 100 is 10 and 0; 7 has three bits set.
    assert_eq!(aam_10(255), (0x1905, false, false, true));
    assert_eq!(aam_10(128), (0x0c08, false, false, false));
    assert_eq!(aam_10(100), (0x0a00, true, false, true));
    assert_eq!(aam_10(7), (0x0007, false, false, false));
    // After the 5-byte call, and `cmp eax, edx; jmp +0` (the flags a run leaves with).
    const SITE: u32 = CODE + 9;
    // The four that leave are values that `aam 16` divides otherwise (128 is 8 and 0, not 12 and
    // 8), so a run that went on with the base in the image is told apart.
    const AL: [u8; 16] = [
        0, 9, 10, 47, 99, 100, 128, 255, 7, 55, 60, 160, 200, 255, 129, 26,
    ];
    let (first, third) = (0x1234_5600, 0x7777_7700);
    let body: Asm = Box::new(|a: &mut CodeAssembler| {
        a.call(CODE as u64 + SPAN as u64)?;
        a.db(&[0x39, 0xd0, 0xeb, 0x00])?;
        a.db(&[0xd4, 0x0a])?;
        a.setz(cl)?;
        a.sets(ch)?;
        a.setp(dl)?;
        // The flags aam leaves undefined are defined again before the return.
        a.test(esi, esi)?;
        a.ret()
    });
    let patcher: Asm = Box::new(|a: &mut CodeAssembler| {
        // The base, written in every run: 16 where k & 6 is 6, else 10.
        a.mov(ecx, ebx)?;
        a.and(ecx, 6)?;
        a.cmp(ecx, 6)?;
        a.sete(cl)?;
        a.movzx(ecx, cl)?;
        a.imul_3(ecx, ecx, 6)?;
        a.add(ecx, 10)?;
        a.mov(byte_ptr(SITE as i32 + 1), cl)?;
        a.ret()
    });
    let both_bytes = ByteCheck {
        addr: SITE,
        size: 2,
        mask: 0xffff,
        val: 0x0ad4,
    };
    let f = Fun {
        writable: true,
        site: Some((vec![(SITE, vec![both_bytes])], 4)),
        ..fun("rewritten aam base", body, vec![patcher])
    };
    check_hooked(
        "rewritten aam base",
        vec![f],
        16,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.eax = first | AL[k] as u32;
                ctx.cpu.regs.edx = third;
            },
            oracle: &|_, k, c: &Out, _| {
                // EAX, ECX (the patcher leaves the base there) and EDX.
                let got = (c.ret, c.regs[0], c.regs[1], c.regs[2]);
                let want = if k & 6 == 6 {
                    (SITE, first | AL[k] as u32, 16, third)
                } else {
                    let (both, zf, sf, pf) = aam_10(AL[k]);
                    let second = (sf as u32) << 8 | zf as u32;
                    (DONE, first & !0xffff | both, second, third | pf as u32)
                };
                if got == want {
                    return Vec::new();
                }
                vec![format!("al {:#x}: {got:x?}, by hand {want:x?}", AL[k])]
            },
        },
    );
}
