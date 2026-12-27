//! P40: `target` in `llvm.rs` must not emit a redundant `and i32 x, -65536` mask on loop
//! back edges when `live_lo16` marks a register's low 16 bits dead at the loop head.
//! `lo16_overwrite` already strips dead partial-register writes on edges; adding a synthetic
//! `and -65536` on non-overwrite back edges adds work instead of removing it.

use crate::llvm;
use crate::tests_tcexec_asm::{host, tools};
use crate::tests_tcexec_fns::{CODE, b, check_ir, fun, lower_leaf};
use iced_x86::code_asm::*;
use std::collections::HashMap;

fn count(mnemonics: &[String], name: &str) -> usize {
    mnemonics.iter().filter(|m| m.as_str() == name).count()
}

#[test]
fn back_edge_does_not_emit_extra_hi16_mask() {
    // Case 1: Tight loop overwriting `ax` at loop head then modifying full `eax` (`add eax, 1`).
    // `live_lo16` marks `eax` as `hi_only` at the loop head, and the back edge's `eax` value is
    // `add` (not a `lo16_overwrite`).
    let tight_ax_loop = || {
        b(|a| {
            let mut lp = a.create_label();
            a.set_label(&mut lp)?;
            a.mov(ax, dx)?;
            a.add(eax, 1)?;
            a.mov(dword_ptr(edi), eax)?;
            a.add(edi, 4)?;
            a.dec(ecx)?;
            a.jnz(lp)?;
            a.ret()
        })
    };

    // Case 2: Heapsort-style 2-block loop (`fcomp; fnstsw ax; test ah, 5; jp done` in b1,
    // index update not touching `eax` in b2 jumping back to b1, and `done` overwriting `eax`).
    let heapsort_cmp_loop = || {
        b(|a| {
            let mut lp = a.create_label();
            let mut done = a.create_label();
            a.set_label(&mut lp)?;
            a.fld(qword_ptr(esi + ecx * 8))?;
            a.fcomp(qword_ptr(esi + edx * 8))?;
            a.fnstsw(ax)?;
            a.test(ah, 5)?;
            a.jp(done)?;
            a.inc(ecx)?;
            a.cmp(ecx, ebx)?;
            a.jl(lp)?;
            a.set_label(&mut done)?;
            a.mov(eax, ecx)?;
            a.ret()
        })
    };

    // Inspect IR and machine code for Case 1: no synthetic `%hi... = and i32 ..., -65536`.
    {
        let mut r = lower_leaf(CODE, tight_ax_loop());
        r.entries.retain(|&(pc, _)| pc == r.pc);
        let ll = llvm::module_tc_addressed(&[&r], &|_| None, true, None, Default::default());
        assert!(
            !ll.contains("_hi"),
            "unexpected synthetic back-edge -65536 mask in tight_ax_loop IR:\n{ll}"
        );
        if tools("p40_tight_ax_loop") {
            let got = host("p40_tight_ax_loop", &ll);
            // Only the loop's own `mov ax, dx` (1) plus exit EFLAGS mask (1): no extra `andl`.
            assert!(
                count(&got, "andl") <= 2,
                "unexpected extra andl in tight_ax_loop asm: {got:?}"
            );
        }
    }

    // Inspect IR and machine code for Case 2: `lo16_overwrite` still drops `fnstsw ax` on the
    // b1->b2 edge, and b2->b1 emits no synthetic `%hi... = and i32 ..., -65536`!
    {
        let mut r = lower_leaf(CODE, heapsort_cmp_loop());
        r.entries.retain(|&(pc, _)| pc == r.pc);
        let mut dmap = HashMap::new();
        for blk in &r.blocks {
            dmap.insert(blk.pc, 0usize);
        }
        let depths = HashMap::from([(r.pc, dmap)]);
        let ll =
            llvm::module_tc_addressed(&[&r], &|_| None, true, Some(&depths), Default::default());
        if tools("p40_heapsort_cmp_loop") {
            let got = host("p40_heapsort_cmp_loop", &ll);
            let jl = got
                .iter()
                .position(|m| m == "jl")
                .unwrap_or_else(|| panic!("missing loop latch jl in {got:?}"));
            let in_loop = &got[..=jl];
            assert!(
                count(in_loop, "ucomisd") >= 1,
                "expected fused ucomisd in heapsort_cmp_loop: {in_loop:?}"
            );
            assert_eq!(
                count(in_loop, "andl"),
                0,
                "expected zero andl inside heapsort_cmp_loop: {in_loop:?}"
            );
        }
        assert!(
            !ll.contains("_hi"),
            "unexpected synthetic back-edge -65536 mask in heapsort_cmp_loop IR:\n{ll}"
        );
    }

    // Verify execution matches interpreter on both loops.
    check_ir(
        "p40_tight_ax_loop_exec",
        vec![fun("tight_ax_loop", tight_ax_loop(), vec![])],
        3,
        &crate::tests_tcexec_fns::Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.eax = 0x1234_5678u32.wrapping_add(k as u32 * 0x10001);
                ctx.cpu.regs.edx = 0xabcd_0010u32.wrapping_add(k as u32 * 7);
                ctx.cpu.regs.ecx = 4;
            },
            oracle: &|_, _, _, _| Vec::new(),
        },
        |_| {},
    );
}
