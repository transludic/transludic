//! tc IR's smsw into a register (0f 01 /4 with a register operand). Intel SDM vol. 2B SMSW: a
//! 32-bit register gets CR0, a 16-bit one its low word, with the upper half kept; no flag
//! changes. CR0 as Windows runs a program in user mode, by the bits of SDM vol. 3A 2.5: PE (0),
//! MP (1), ET (4), NE (5), WP (16) and PG (31) set. No run on this processor: with UMIP on it
//! refuses the instruction in user mode, and the kernel answers instead.

use std::cell::RefCell;
use std::collections::HashMap;

use iced_x86::code_asm::*;
use iced_x86::{Code, Decoder, DecoderOptions};

use crate::front;
use crate::tests_tcexec_fns::{DONE, Hooks, Out, b, check_both, fun, out};
use crate::tests_tcfn_pushfw::lowered;

const CR0: u32 = 1 << 31 | 1 << 16 | 1 << 5 | 1 << 4 | 1 << 1 | 1;

/// Each register at both sizes is taken, for tc only, and adds no load, store or exit to the
/// bare ret's. The memory form (0f 01 20: smsw [eax]) is not taken.
#[test]
fn tc_smsw_forms() {
    let (_, accesses, exits) = lowered(&[0xc3]);
    for n in 0..8u8 {
        for (bytes, code) in [
            (&[0x0f, 0x01, 0xe0 + n, 0xc3][..], Code::Smsw_r32m16),
            (&[0x66, 0x0f, 0x01, 0xe0 + n, 0xc3], Code::Smsw_rm16),
        ] {
            let (i, a, x) = lowered(bytes);
            assert_eq!((i.code(), i.len()), (code, bytes.len() - 1));
            assert!(
                front::supported(&i) && !front::jit_supported(&i),
                "{bytes:x?}"
            );
            assert_eq!((a, x), (accesses.clone(), exits.clone()), "{bytes:x?}");
        }
    }
    let i = Decoder::with_ip(32, &[0x0f, 0x01, 0x20], 0x1000, DecoderOptions::NONE).decode();
    assert_eq!(i.mnemonic(), iced_x86::Mnemonic::Smsw);
    assert!(!front::supported(&i));
}

/// Executed, compiled and in the interpreter: cmp eax, ecx; smsw eax; smsw cx; smsw dx; smsw
/// ebx; smsw bp; smsw esi; smsw di; ret. The 32-bit registers hold CR0, the 16-bit ones its low
/// word under their own upper half, and the flags are the cmp's.
#[test]
fn tc_smsw_runs() {
    let body = b(|a| {
        a.cmp(eax, ecx)?;
        a.db(&[0x0f, 0x01, 0xe0])?;
        a.db(&[0x66, 0x0f, 0x01, 0xe1])?;
        a.db(&[0x66, 0x0f, 0x01, 0xe2])?;
        a.db(&[0x0f, 0x01, 0xe3])?;
        a.db(&[0x66, 0x0f, 0x01, 0xe5])?;
        a.db(&[0x0f, 0x01, 0xe6])?;
        a.db(&[0x66, 0x0f, 0x01, 0xe7])?;
        a.ret()
    });
    let pre: RefCell<HashMap<usize, [u32; 8]>> = RefCell::new(HashMap::new());
    let prep = |k: usize, ctx: &mut runtime::Context| {
        let g = &mut ctx.cpu.regs;
        (g.ecx, g.edx) = (0x5566_7788, 0x99aa_bbcc);
        // Equal, below and above ecx.
        g.eax = [0x5566_7788, 0x1122_3344, 0x7fff_0000][k % 3];
        pre.borrow_mut().insert(k, out(ctx, 0).regs);
    };
    let oracle = |_: &str, k: usize, c: &Out, i: &Out| {
        // eax, ecx, edx, ebx, esi, edi, esp, ebp.
        let mut regs = pre.borrow()[&k];
        for n in [0, 3, 4] {
            regs[n] = CR0;
        }
        for n in [1, 2, 5, 7] {
            regs[n] = regs[n] & 0xffff_0000 | CR0 & 0xffff;
        }
        regs[6] += 4;
        // cmp (SDM vol. 2A): 0 is ZF PF; 0x11223344 - 0x55667788 = 0xbbbbbbbc is CF SF;
        // 0x7fff0000 - 0x55667788 = 0x2a988878, its low byte with four bits, is PF.
        let flags = [0x44, 0x81, 0x04][k % 3];
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            if o.regs != regs {
                bad.push(format!("{who}: regs {:x?}, not {regs:x?}", o.regs));
            }
            if o.flags & 0x8c5 != flags {
                bad.push(format!("{who}: flags {:#x}, not {flags:#x}", o.flags));
            }
            if o.ret != DONE {
                bad.push(format!("{who}: returned to {:#x}", o.ret));
            }
        }
        bad
    };
    check_both(
        "tc_smsw_runs",
        &[fun("smsw", body, Vec::new())],
        6,
        &Hooks {
            prep: &prep,
            oracle: &oracle,
        },
    );
}
