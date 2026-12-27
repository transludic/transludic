//! tc IR functions the program rewrites the instructions of (tc codegen smc.rs, the "smc
//! sites"): a guard before each compares the code bytes that decide it, and other bytes leave
//! with EXIT_GUARD for the interpreter, as Rust mode's sites do. Run whole against the
//! interpreter (tests_tcexec_fns' harness), which decodes the bytes as they are.

use iced_x86::code_asm::*;

use iced_x86::{Decoder, DecoderOptions};

use crate::front::{ByteCheck, Patched, Version, Versions};
use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{
    CODE, DONE, Fun, Hooks, Out, SPAN, blocks_of, check, check_hooked, diff, fun, init,
    interp_until, load, out, stubs,
};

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

/// A site that is its block's last instruction: `js` (jns in every 4th run) right after the
/// compare whose flags it reads, and the `ret` both ways lead to (nop in another 4th). 8 of the
/// 16 runs leave at one of the two, with the state the interpreter gets there. With and without
/// the counted build.
#[test]
fn tc_rewritten_block_ends() {
    // After the 5-byte call: cmp eax, edx; js +2; mov ecx, esi; ret; ret.
    const JS: u32 = CODE + 7;
    const RET: u32 = CODE + 11;
    let checks = vec![
        (
            JS,
            vec![ByteCheck {
                addr: JS,
                size: 2,
                mask: 0xffff,
                val: 0x0278,
            }],
        ),
        (
            RET,
            vec![ByteCheck {
                addr: RET,
                size: 1,
                mask: 0xff,
                val: 0xc3,
            }],
        ),
    ];
    for count in [None, Some(0)] {
        let body: Asm = Box::new(|a: &mut CodeAssembler| {
            a.call(CODE as u64 + SPAN as u64)?;
            a.db(&[0x39, 0xd0, 0x78, 0x02, 0x8b, 0xce, 0xc3, 0xc3])
        });
        let patcher: Asm = Box::new(|a: &mut CodeAssembler| {
            // Both bytes are written in every run.
            for (k, to, was, by) in [(1, JS, 0x78, 1), (2, RET, 0xc3, -0x33)] {
                a.mov(ecx, ebx)?;
                a.and(ecx, 3)?;
                a.cmp(ecx, k)?;
                a.sete(cl)?;
                a.movzx(ecx, cl)?;
                a.imul_3(ecx, ecx, by)?;
                a.add(ecx, was)?;
                a.mov(byte_ptr(to as i32), cl)?;
            }
            a.ret()
        });
        let f = Fun {
            writable: true,
            count,
            site: Some((checks.clone(), 8)),
            ..fun("rewritten block ends", body, vec![patcher])
        };
        check("rewritten block ends", vec![f], 16);
    }
}

/// A version of a site at `at`: `bytes`, those of `free` read at run time, not compared.
fn version(at: u32, bytes: &[u8], free: &[usize]) -> Version {
    let mut d = Decoder::with_ip(32, bytes, at as u64, DecoderOptions::NONE);
    let (mut instrs, mut patched) = (Vec::new(), std::collections::HashMap::new());
    while d.can_decode() {
        let i = d.decode();
        patched.insert(i.ip32(), Patched::of(&d.get_constant_offsets(&i)));
        instrs.push(i);
    }
    let checks = bytes
        .chunks(2)
        .enumerate()
        .map(|(n, b)| {
            let (mut mask, mut val) = (0, 0);
            for (k, v) in b.iter().enumerate() {
                if !free.contains(&(2 * n + k)) {
                    mask |= 0xff << (8 * k);
                    val |= (*v as u32) << (8 * k);
                }
            }
            ByteCheck {
                addr: at + 2 * n as u32,
                size: b.len() as u8,
                mask,
                val,
            }
        })
        .collect();
    Version {
        checks,
        instrs,
        patched,
    }
}

/// Sites with other versions compiled in, in a loop: whichever version the code bytes are
/// runs, and the code after the site goes on from it, flags included. In the 16 runs (k in
/// ebx) the first site takes its four byte patterns by k & 3; the last of them is no compiled
/// version, so those 4 runs leave at its guard. The other two sites take two each, by k & 4 and
/// k & 8. The interpreter runs the bytes as they are. With and without the counted build.
#[test]
fn tc_site_versions() {
    // After the 5-byte call:
    //   +5  mov ecx, 3
    //   +10 cmp eax, edx                                 the loop's head
    //   +12 add eax, esi | sub eax, esi | mov eax, esi (no flags) | xor eax, esi (not known)
    //   +14 movzx edx, byte [esi+4]; adc ebx, edx | movzx edx, word [esi+8]; sbb ebx, edx
    //   +20 cmp eax, edx
    //   +22 jb +26 | jb +27
    //   +24 je +27
    //   +26 inc edi
    //   +27 dec ecx; jnz +10; ret
    const S1: u32 = CODE + 12;
    const S2: u32 = CODE + 14;
    const S3: u32 = CODE + 22;
    let (add, sub, mov) = ([0x01, 0xf0], [0x29, 0xf0], [0x89, 0xf0]);
    let zero_ext = [0x0f, 0xb6, 0x56, 0x04, 0x11, 0xd3];
    let other_ext = [0x0f, 0xb7, 0x56, 0x08, 0x19, 0xd3];
    let checks = vec![
        (S1, version(S1, &add, &[]).checks),
        (S2, version(S2, &zero_ext, &[3]).checks),
        (S3, version(S3, &[0x72, 0x02], &[]).checks),
    ];
    let versions = vec![
        (
            S1,
            Versions {
                len: 1,
                other: vec![version(S1, &sub, &[]), version(S1, &mov, &[])],
            },
        ),
        (
            S2,
            Versions {
                len: 2,
                other: vec![version(S2, &other_ext, &[3])],
            },
        ),
        (
            S3,
            Versions {
                len: 1,
                other: vec![version(S3, &[0x72, 0x03], &[])],
            },
        ),
    ];
    for count in [None, Some(0)] {
        let body: Asm = Box::new(move |a: &mut CodeAssembler| {
            a.call(CODE as u64 + SPAN as u64)?;
            a.db(&[0xb9, 3, 0, 0, 0, 0x39, 0xd0])?;
            a.db(&add)?;
            a.db(&zero_ext)?;
            a.db(&[0x39, 0xd0, 0x72, 0x02, 0x74, 0x01, 0x47])?;
            a.db(&[0x49, 0x75, 0xec, 0xc3])
        });
        let patcher: Asm = Box::new(|a: &mut CodeAssembler| {
            a.push(eax)?;
            a.push(edx)?;
            // Every site is written in every run: ecx takes the value whose number the masked k
            // is, 16 bits of it are stored.
            for (to, mask, values) in [
                (S1, 3, &[0xf001, 0xf029, 0xf089, 0xf031][..]),
                (S2, 4, &[0xb60f, 0, 0, 0, 0xb70f]),
                (S2 + 2, 4, &[0x0456, 0, 0, 0, 0x0856]),
                (S2 + 4, 4, &[0xd311, 0, 0, 0, 0xd319]),
                (S3, 8, &[0x0272, 0, 0, 0, 0, 0, 0, 0, 0x0372]),
            ] {
                a.mov(edx, ebx)?;
                a.and(edx, mask)?;
                for (n, v) in values.iter().enumerate() {
                    a.mov(eax, *v)?;
                    a.cmp(edx, n as i32)?;
                    a.cmove(ecx, eax)?;
                }
                a.mov(word_ptr(to as i32), cx)?;
            }
            a.pop(edx)?;
            a.pop(eax)?;
            a.ret()
        });
        let f = Fun {
            writable: true,
            count,
            site: Some((checks.clone(), 4)),
            versions: versions.clone(),
            ..fun("site versions", body, vec![patcher])
        };
        check("site versions", vec![f], 16);
    }
}

/// A version tc doesn't know, whole, through the runtime (tcir::enter): the site's guard leaves,
/// the interpreter runs the bytes there and on to the function's return, and the caller gets
/// what an interpreter-only run gives: the return address, registers, memory and flags. The
/// known versions run compiled: only the unknown one counts as a guard's exit.
#[test]
fn tc_site_unknown_version() {
    use crate::{front, ir, llvm};
    let _serial = crate::tests_exec::serial();
    // cmp eax, edx; add eax, esi (the site); adc ebx, edx; mov [edi], eax; ret
    let code = [
        0x39, 0xd0, 0x01, 0xf0, 0x11, 0xd3, 0x89, 0x07, 0x39, 0xd8, 0xc3,
    ];
    const SITE: u32 = CODE + 2;
    let blocks = blocks_of(&code, CODE, &[]);
    let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let formed = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_checks([(SITE, version(SITE, &[0x01, 0xf0], &[]).checks)].into())
        .with_versions(
            [(
                SITE,
                Versions {
                    len: 1,
                    other: vec![version(SITE, &[0x29, 0xf0], &[])],
                },
            )]
            .into(),
        );
    let r = front::tcfn::lower(&formed).0;
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let ll = llvm::module_tc_target(&[&r], &|_| None, false);
    let Some(m) = load(&ll, &stubs(&Default::default()), "site_unknown", &[CODE]) else {
        return;
    };
    let mut ctx = crate::tests_exec::test_ctx(1);
    ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
    // The two known ones, then: xor eax, esi; mov eax, esi (which leaves cmp's flags to the
    // adc); and jmp +4 over the adc and the store.
    let known = [[0x01, 0xf0], [0x29, 0xf0]];
    let unknown = [[0x31, 0xf0], [0x89, 0xf0], [0xeb, 0x04]];
    for (n, bytes) in known.iter().chain(&unknown).enumerate() {
        for k in 0..16 {
            let start = |ctx: &mut runtime::Context| {
                ctx.memory.bytes[SITE as usize..][..2].copy_from_slice(bytes);
                init(ctx, k);
            };
            start(&mut ctx);
            let ret = interp_until(&mut ctx, CODE, 100, None).unwrap();
            let want = out(&ctx, ret);
            start(&mut ctx);
            let before = runtime::ircount::guards();
            let ret = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            let left = runtime::ircount::guards() - before;
            let bad = diff(&out(&ctx, ret), &want, 0x8c5);
            assert!(bad.is_empty(), "{bytes:02x?}, run {k}: {}", bad.join("; "));
            assert_eq!(left, (n >= known.len()) as u64, "{bytes:02x?}, run {k}");
        }
    }
}

/// Compiled code that writes a routine and calls it through a pointer, as a flat DOS program
/// does: the runtime's dispatch finds no translation there and gives it to the interpreter, and
/// the caller gets what an interpreter-only run gives (registers, memory, and the flags, which
/// flat DOS calls pass both ways). The routine's bytes change from run to run.
#[test]
fn tc_calls_a_routine_it_wrote() {
    use crate::{front, ir, llvm};
    let _serial = crate::tests_exec::serial();
    const ROUTINE: u32 = CODE + 0x80;
    // xor esi, eax; stc; sbb (adc) eax, ebx; nop; ret; nop.
    let routines: [[u8; 8]; 2] = [
        [0x31, 0xc6, 0xf9, 0x19, 0xd8, 0x90, 0xc3, 0x90],
        [0x31, 0xc6, 0xf9, 0x11, 0xd8, 0x90, 0xc3, 0x90],
    ];
    let mut a = CodeAssembler::new(32).unwrap();
    a.mov(ecx, ROUTINE).unwrap();
    // The routine's two halves come from the data (its bytes differ by run).
    a.mov(edx, dword_ptr(edi)).unwrap();
    a.mov(dword_ptr(ecx), edx).unwrap();
    a.mov(edx, dword_ptr(edi + 4)).unwrap();
    a.mov(dword_ptr(ecx + 4), edx).unwrap();
    a.call(ecx).unwrap();
    // The routine's carry.
    a.adc(edx, 0).unwrap();
    a.mov(dword_ptr(edi + 8), eax).unwrap();
    a.ret().unwrap();
    let code = a.assemble(CODE as u64).unwrap();
    assert!(code.len() < 0x80);
    let blocks = blocks_of(&code, CODE, &[]);
    let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let r = front::tcfn::lower(&front::tcfn::form_dos(CODE, &refs, false).unwrap()).0;
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let ll = llvm::module_tc_target(&[&r], &|_| None, false);
    assert!(ll.contains("call i32 @tcir_dispatch("), "{ll}");
    let Some(m) = load(&ll, &stubs(&Default::default()), "wrote_routine", &[CODE]) else {
        return;
    };
    // A program with a function table: the stubs' calls go through its dispatch. The table has
    // nothing at ROUTINE.
    fn never(_: &mut runtime::Context, pc: u32) -> u32 {
        panic!("dispatched to the caller, {pc:#x}")
    }
    static FUNCS: &[(u32, runtime::FuncFn)] = &[(CODE, never)];
    runtime::interp_api::set_enabled(true);
    runtime::interp_api::add_code_range(CODE, CODE + 0x100, true);
    let memory = runtime::Memory::leak_new(1 << 20);
    let mut ctx = runtime::Context::new(
        runtime::CPU::default(),
        0,
        0,
        memory,
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(FUNCS),
    );
    ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
    for k in 0..16 {
        let start = |ctx: &mut runtime::Context| {
            init(ctx, k);
            ctx.memory.bytes[ROUTINE as usize..][..8].fill(0xcc);
            let from = ctx.cpu.regs.edi as usize;
            ctx.memory.bytes[from..][..8].copy_from_slice(&routines[k / 2 % 2]);
        };
        start(&mut ctx);
        let ret = interp_until(&mut ctx, CODE, 100, None).unwrap();
        let want = out(&ctx, ret);
        start(&mut ctx);
        let ret = runtime::tcir::enter_with_flags(&mut ctx, CODE, CODE, m.fns[0]);
        let bad = diff(&out(&ctx, ret), &want, 0x8c5);
        assert!(bad.is_empty(), "run {k}: {}", bad.join("; "));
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

/// H184 & H185: `ffree st(0); fincstp` inside an SMC version must check the version's own
/// preceding instruction (not the instruction before the site) and emit a single pop with zero
/// fallbacks, matching the interpreter; while `ffree st(0); ffree st(1); fincstp; fincstp`
/// (and standalone `fincstp`) must be refused by `tcfn::form` / `lowers` / `lowers_dos`.
#[test]
fn tc_smc_version_ffree_fincstp_and_non_pair_refused() {
    // 1. H184: `ffree st(0); ffree st(1); fincstp; fincstp; fld qword [esi]; ret` is refused
    //    (not lowered as an unsound standalone fincstp) in both Windows and flat-DOS modes.
    let bytes = [
        0xdd, 0xc0, // ffree st(0)
        0xdd, 0xc1, // ffree st(1)
        0xd9, 0xf7, // fincstp
        0xd9, 0xf7, // fincstp
        0xdd, 0x06, // fld qword [esi]
        0xc3, // ret
    ];
    let mut dec = Decoder::with_ip(32, &bytes, CODE as u64, DecoderOptions::NONE);
    let mut instrs = Vec::new();
    while dec.can_decode() {
        instrs.push(dec.decode());
    }
    assert!(crate::front::tcfn::lowers(&instrs[0], None));
    assert!(crate::front::tcfn::lowers(&instrs[1], Some(&instrs[0])));
    assert!(!crate::front::tcfn::lowers(&instrs[2], Some(&instrs[1])));
    assert!(!crate::front::tcfn::lowers(&instrs[3], Some(&instrs[2])));
    assert!(!crate::front::tcfn::lowers_dos(
        &instrs[2],
        Some(&instrs[1])
    ));
    assert!(!crate::front::tcfn::lowers_dos(
        &instrs[3],
        Some(&instrs[2])
    ));
    assert!(crate::front::tcfn::form(CODE, &[(CODE, &instrs)]).is_err());
    assert!(crate::front::tcfn::form_dos(CODE, &[(CODE, &instrs)], false).is_err());
    assert!(
        crate::front::tcfn::blockers(&[(CODE, &instrs)])
            .iter()
            .any(|(_, m)| *m == iced_x86::Mnemonic::Fincstp)
    );
    assert!(
        crate::front::tcfn::blockers_dos(&[(CODE, &instrs)])
            .iter()
            .any(|r| r.mnemonic == iced_x86::Mnemonic::Fincstp)
    );

    // 2. H185: An SMC site whose original is `fstp st(0); nop; nop` (DD D8 90 90) and whose
    //    alternate version is `ffree st(0); fincstp` (DD C0 D9 F7) must lower both versions
    //    cleanly (1 pop, 0 fallbacks) and match the interpreter on every run.
    //    Layout after 5-byte call to patcher:
    //      +5  fninit (DB E3)
    //      +7  fld dword [esi] (D9 06)
    //      +9  fld dword [esi+4] (D9 46 04)
    //      +12 fld dword [esi+8] (D9 46 08)
    //      +15 SITE (4 bytes): orig = fstp st(0); nop; nop, alt = ffree st(0); fincstp
    //      +19 fstp dword [esi+12] (D9 5E 0C)   -- reads old st(1), fails if double-popped
    //      +22 fld dword [esi] (D9 06)
    //      +24 fstp dword [esi+16] (D9 5E 10)   -- fails if stack wrapped nearly full
    //      +27 fstp dword [esi+20] (D9 5E 14)   -- reads old st(2)
    //      +30 ret (C3)
    const SITE: u32 = CODE + 15;
    let orig = [0xdd, 0xd8, 0x90, 0x90];
    let alt = [0xdd, 0xc0, 0xd9, 0xf7];
    let checks = vec![(SITE, version(SITE, &orig, &[]).checks)];
    let versions = vec![(
        SITE,
        Versions {
            len: 3,
            other: vec![version(SITE, &alt, &[])],
        },
    )];
    let body: Asm = Box::new(move |a: &mut CodeAssembler| {
        a.call(CODE as u64 + SPAN as u64)?;
        a.db(&[0xdb, 0xe3, 0xd9, 0x06, 0xd9, 0x46, 0x04, 0xd9, 0x46, 0x08])?;
        a.db(&orig)?;
        a.db(&[
            0xd9, 0x5e, 0x0c, 0xd9, 0x06, 0xd9, 0x5e, 0x10, 0xd9, 0x5e, 0x14, 0xc3,
        ])
    });
    let patcher: Asm = Box::new(move |a: &mut CodeAssembler| {
        let mut use_alt = a.create_label();
        let mut done = a.create_label();
        a.test(ebx, 1)?;
        a.jnz(use_alt)?;
        a.mov(dword_ptr(SITE as i32), u32::from_le_bytes(orig))?;
        a.jmp(done)?;
        a.set_label(&mut use_alt)?;
        a.mov(dword_ptr(SITE as i32), u32::from_le_bytes(alt))?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let f = Fun {
        writable: true,
        site: Some((checks, 0)),
        versions,
        ..fun("smc ffree fincstp", body, vec![patcher])
    };
    check("smc ffree fincstp", vec![f], 4);
}
