//! tc functions whose blocks overlap (deusex-web issue 2968). A scan hit in the middle of an
//! instruction gives tc a false entry; the code decoded from there falls back into step with
//! the real code, so two of the function's blocks hold the same instructions from some address
//! on. `front::tcfn::form` splits each block after its calls, and the pieces after a call the
//! two share start at one address: the function keeps one of them (they are the same bytes)
//! instead of being refused ("block twice"). Expected values here are the x86 encodings of the
//! bytes in each test.

use iced_x86::code_asm::*;

use crate::tests_ir::{llc, tc_blocks};
use crate::tests_tcexec_fns::{Fun, Hooks, b, check_ir, fun};
use crate::{front, ir, llvm};

/// (start address, instruction addresses) of each of the region's entries' blocks, in the
/// region's order: `r.entries` is every block of the function (front::tcfn::lower).
fn pieces(blocks: &[(u32, Vec<iced_x86::Instruction>)], entry: u32) -> (Vec<u32>, Vec<u32>) {
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form(entry, &refs).unwrap_or_else(|e| panic!("not formed: {e:?}"));
    let instrs = f.instrs.iter().map(|i| i.ip32()).collect();
    let (r, st) = front::tcfn::lower(&f);
    assert_eq!(st.fallbacks, 0);
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let starts = r.entries.iter().map(|&(pc, _)| pc).collect();
    // Both LLVM flavours compile with an instruction in two blocks.
    let resolve = |_: u32| None;
    llc(&llvm::module_tc(&[&r], &resolve), "tcfn_overlap");
    (starts, instrs)
}

/// The block entered one byte late is back in step at the call, so both blocks hold the call
/// and the code after it:
///   0x1000: b8 40 90 90 90   mov eax, 0x90909040   (0x1001: inc eax; 0x1002..: nop, nop, nop)
///   0x1005: e8 f6 0f 00 00   call 0x2000           (0x100a + 0xff6)
///   0x100a: 85 c0            test eax, eax
///   0x100c: 75 f2            jne 0x1000            (0x100e - 14)
///   0x100e: c3               ret
#[test]
fn tc_overlap_shared_tail() {
    let code: &[u8] = &[
        0xb8, 0x40, 0x90, 0x90, 0x90, 0xe8, 0xf6, 0x0f, 0, 0, 0x85, 0xc0, 0x75, 0xf2, 0xc3,
    ];
    let blocks = tc_blocks(&[
        (0x1000, &code[..14]),
        (0x1001, &code[1..14]),
        (0x100e, &code[14..]),
    ]);
    let (starts, instrs) = pieces(&blocks, 0x1000);
    // One piece at 0x100a, not two; the late block keeps its own code up to the call.
    assert_eq!(starts, [0x1000, 0x100a, 0x1001, 0x100e]);
    assert_eq!(
        instrs,
        [
            0x1000, 0x1005, 0x100a, 0x100c, 0x1001, 0x1002, 0x1003, 0x1004, 0x1005, 0x100e
        ]
    );
}

/// The same function from the late block's side: whichever copy comes first is kept.
#[test]
fn tc_overlap_entered_late() {
    let code: &[u8] = &[
        0xb8, 0x40, 0x90, 0x90, 0x90, 0xe8, 0xf6, 0x0f, 0, 0, 0x85, 0xc0, 0x75, 0xf2, 0xc3,
    ];
    let blocks = tc_blocks(&[
        (0x1000, &code[..14]),
        (0x1001, &code[1..14]),
        (0x100e, &code[14..]),
    ]);
    let (starts, instrs) = pieces(&blocks, 0x1001);
    assert_eq!(starts, [0x1001, 0x100a, 0x1000, 0x100e]);
    assert_eq!(
        instrs,
        [
            0x1001, 0x1002, 0x1003, 0x1004, 0x1005, 0x100a, 0x100c, 0x1000, 0x1005, 0x100e
        ]
    );
}

/// The hard set's kernels.exe, 0x410020 to its ret (the program's own bytes), with the two
/// blocks its false entry at 0x410000 adds: `loopne 0x410046` lands in the middle of
/// `0x410044: mov edx, [esi+4]` and `loopne 0x410052` in the middle of `0x41004d: call
/// [0x42000c]`. From 0x410046 the bytes read `add al, 0x6a; pushad` and are in step again at
/// 0x410049; from 0x410052, `add [ebx-0x7fcf81d], al`, in step at 0x410058. All three blocks
/// run through the call at 0x410063 to the jne at 0x41006b.
#[test]
fn tc_overlap_kernels() {
    #[rustfmt::skip]
    let code: &[u8] = &[
        0x53, 0x55, 0x8b, 0xd8, 0xa1, 0xb0, 0xe0, 0x50, 0x00, 0x57, 0x50,       // 410020
        0xff, 0x15, 0x18, 0x00, 0x42, 0x00,                                     // 41002b call
        0x56, 0x8b, 0xe8,                                                       // 410031
        0xff, 0x15, 0x14, 0x00, 0x42, 0x00,                                     // 410034 call
        0x8d, 0x4e, 0x08, 0x51,                                                 // 41003a
        0xff, 0x15, 0x10, 0x00, 0x42, 0x00,                                     // 41003e call
        0x8b, 0x56, 0x04, 0x6a, 0x60, 0x53, 0x52, 0x8b, 0xf8,                   // 410044
        0xff, 0x15, 0x0c, 0x00, 0x42, 0x00,                                     // 41004d call
        0x83, 0xe3, 0x07, 0x03, 0xf8, 0x8d, 0x44, 0x9d, 0x00, 0x8b, 0x18,       // 410053
        0x03, 0xdf, 0x56, 0x89, 0x18,                                           // 41005e
        0xff, 0x15, 0x08, 0x00, 0x42, 0x00,                                     // 410063 call
        0x85, 0xc0, 0x75, 0x03,                                                 // 410069 test, jne
        0xff, 0x46, 0x04,                                                       // 41006d inc
        0x8b, 0xc7, 0x5f, 0x5d, 0x5b, 0xc3,                                     // 410070
    ];
    assert_eq!(code.len(), 0x76 - 0x20);
    let at = |a: u32| (a - 0x410020) as usize;
    let blocks = tc_blocks(&[
        (0x410020, &code[..at(0x41006d)]),
        (0x410046, &code[at(0x410046)..at(0x41006d)]),
        (0x410052, &code[at(0x410052)..at(0x41006d)]),
        (0x41006d, &code[at(0x41006d)..at(0x410070)]),
        (0x410070, &code[at(0x410070)..]),
    ]);
    let (starts, instrs) = pieces(&blocks, 0x410020);
    // The real block's pieces (after each call), then each late block's own start only: their
    // pieces at 0x410053 and 0x410069 are the real block's.
    assert_eq!(
        starts,
        [
            0x410020, 0x410031, 0x41003a, 0x410044, 0x410053, 0x410069, 0x410046, 0x410052,
            0x41006d, 0x410070
        ]
    );
    let count = |a: u32| instrs.iter().filter(|&&i| i == a).count();
    // test eax, eax and the jne once; the call at 0x41004d in the real block and the one
    // entered at 0x410046; the call at 0x410063 in the real block and the one entered at
    // 0x410052 (the 0x410046 block's piece from 0x410053 is the real block's).
    assert_eq!((count(0x410069), count(0x41006b)), (1, 1));
    assert_eq!((count(0x41004d), count(0x410063)), (2, 2));
    assert_eq!(
        (count(0x410046), count(0x410048), count(0x410052)),
        (1, 1, 1)
    );
}

/// Run: the function of `tc_overlap_shared_tail` with a callee that counts ecx down and a loop
/// on ecx, entered at its start and one byte late, against the interpreter from the same
/// address (the harness's `Fun::overlap` gives the function the late block).
///   mov eax, 0x90909040 / call callee / test ecx, ecx / jne start / ret
///   callee: add edx, eax / dec ecx / ret
#[test]
fn tc_overlap_runs() {
    use crate::tests_tcexec_fns::{CODE, SPAN};
    let cases: Vec<Fun> = (0..2u32)
        .map(|enter| {
            // The harness places the function at one slot and its callee at the next.
            let callee = CODE + (2 * enter + 1) * SPAN;
            Fun {
                enter: enter as usize,
                overlap: vec![1],
                ..fun(
                    &format!("overlapping blocks entered at byte {enter}"),
                    b(move |a| {
                        let mut top = a.create_label();
                        a.set_label(&mut top)?;
                        a.db(&[0xb8, 0x40, 0x90, 0x90, 0x90])?;
                        a.call(u64::from(callee))?;
                        a.test(ecx, ecx)?;
                        a.jne(top)?;
                        a.ret()
                    }),
                    vec![b(|a| {
                        a.add(edx, eax)?;
                        a.dec(ecx)?;
                        a.ret()
                    })],
                )
            }
        })
        .collect();
    check_ir("tc_overlap_runs", cases, 16, &Hooks::none(), false, |_| {});
}
