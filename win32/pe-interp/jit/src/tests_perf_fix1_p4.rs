//! P4: non-tail-call cross-form jumps (`call_tail_as_ret` and primary->mid/split `jump` in
//! `llvm_body.rs`) must count call depth and unwind at the limit instead of nesting unboundedly
//! on the host stack, while same-form primary->primary tail jumps remain real `musttail` calls
//! with zero stack growth. Primary `enter_mid` goes on in its own middle body even at the limit:
//! the block it goes on at is internal, so the runtime's table has no body for it (qbench's
//! `0x4243f0`). It runs once per activation, and what follows it is bounded.

use crate::calls::X86_64_CHECKED;
use crate::llvm::Addresses;
use crate::tests_tcexec_body::{at, link_regions};
use crate::tests_tcexec_chunks::{blocks_of, lower};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, assemble, b, diff, init, install_leaf, interp_until, out,
};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::{BTreeSet, HashMap};

#[test]
fn cross_form_jumps_respect_depth_limit_while_primary_tail_jumps_stay_musttail() {
    let _serial = crate::tests_exec::serial();

    // Case 1: Mutual jump loop between primary body A (at(0)) and middle entry B_mid (in at(1)).
    // A -> B_mid exercises primary->mid `jump`; B_mid -> A exercises `call_tail_as_ret`.
    {
        let b_asm = b(|a| {
            let mut mid = a.create_label();
            let mut done = a.create_label();
            a.jmp(mid)?;
            a.nop()?;
            a.set_label(&mut mid)?;
            a.add(eax, 1)?;
            a.dec(ecx)?;
            a.jz(done)?;
            a.jmp(at(0) as u64)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let b_code = assemble(&b_asm, at(1), "p4_b");
        let b_blocks = blocks_of(&b_code, at(1));
        assert!(b_blocks.len() >= 2);
        let b_mid = b_blocks[1].0;

        let a_asm = b(move |a| {
            let mut done = a.create_label();
            a.add(eax, 2)?;
            a.dec(ecx)?;
            a.jz(done)?;
            a.jmp(b_mid as u64)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let a_code = assemble(&a_asm, at(0), "p4_a");
        let a_blocks = blocks_of(&a_code, at(0));

        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        ctx.memory.bytes[at(0) as usize..][..a_code.len()].copy_from_slice(&a_code);
        ctx.memory.bytes[at(1) as usize..][..b_code.len()].copy_from_slice(&b_code);

        let mut regions = Vec::new();
        let mut owner = HashMap::new();
        for (pc, blocks) in [(at(0), &a_blocks), (at(1), &b_blocks)] {
            for (r, starts) in lower(pc, blocks, &[]) {
                for s in starts {
                    owner.insert(s, r.pc);
                }
                regions.push(r);
            }
        }
        let Some(mut l) = link_regions(
            "p4_pingpong_mid",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| owner.get(&pc).copied().unwrap_or(pc),
            |plan| {
                plan.registers = Some(&X86_64_CHECKED);
                plan.return_flags(BTreeSet::from([at(0), at(1)]));
            },
        ) else {
            return;
        };

        // Oracle run (200 hops).
        init(&mut l.ctx, 2);
        l.ctx.cpu.regs.eax = 0;
        l.ctx.cpu.regs.ecx = 200;
        interp_until(&mut l.ctx, CODE, 10_000, Some(DONE)).unwrap();
        let expected = out(&l.ctx, DONE);

        // At limit == 2 (starting depth == 2), A -> B_mid must immediately unwind to B_mid!
        unsafe { *l.m.limit = 2 };
        init(&mut l.ctx, 2);
        (l.ctx.depth, l.ctx.unwinding) = (2, false);
        l.ctx.cpu.regs.eax = 0;
        l.ctx.cpu.regs.ecx = 200;
        let pc1 = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
        assert!(
            l.ctx.unwinding,
            "primary->mid jump at depth == limit must unwind"
        );
        assert_eq!(pc1, b_mid);
        assert_eq!(l.ctx.depth, 2);

        // At limit == 3, A -> B_mid enters B_mid (depth 3), and B_mid -> A (call_tail_as_ret)
        // must unwind at depth == 3 back to A!
        unsafe { *l.m.limit = 3 };
        init(&mut l.ctx, 2);
        (l.ctx.depth, l.ctx.unwinding) = (2, false);
        l.ctx.cpu.regs.eax = 0;
        l.ctx.cpu.regs.ecx = 200;
        let pc2 = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
        assert!(
            l.ctx.unwinding,
            "call_tail_as_ret at depth == limit must unwind"
        );
        assert_eq!(pc2, at(0));
        assert_eq!(l.ctx.depth, 2);

        // With limit == 5 (odd), every unwind lands back on A (`at(0)`), exercising both
        // primary->mid and `call_tail_as_ret` repeatedly until matching the interpreter.
        unsafe { *l.m.limit = 5 };
        init(&mut l.ctx, 2);
        (l.ctx.depth, l.ctx.unwinding) = (2, false);
        l.ctx.cpu.regs.eax = 0;
        l.ctx.cpu.regs.ecx = 200;
        let mut pc = CODE;
        let mut unwinds = 0usize;
        while pc != DONE {
            assert!(unwinds < 200, "too many unwinds at {pc:#x}");
            assert_eq!(pc, CODE, "expected odd limit=5 to unwind back to A");
            l.ctx.unwinding = false;
            pc = runtime::tcir::enter(&mut l.ctx, pc, CODE, l.m.fns[0]);
            assert_eq!(l.ctx.depth, 2);
            if l.ctx.unwinding {
                unwinds += 1;
            }
        }
        assert!(
            unwinds >= 20,
            "expected periodic unwinds across 200 cross-form hops with limit=5, got {unwinds}"
        );
        let bad = diff(&out(&l.ctx, DONE), &expected, crate::facts::ARITH);
        assert!(bad.is_empty(), "{bad:?}");
    }

    // Case 2: Primary `enter_mid` (LoopBases guard bailout) at the limit goes on, never out at an
    // internal block.
    {
        let loop_asm = b(|a| {
            let mut head = a.create_label();
            a.mov(edx, DATA + 0x1_0000)?;
            a.set_label(&mut head)?;
            a.movzx(eax, byte_ptr(esi + edx))?;
            a.add(ebx, eax)?;
            a.inc(edx)?;
            a.cmp(edx, DATA + 0x1_0004)?;
            a.jb(head)?;
            a.mov(eax, ebx)?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let r = install_leaf(&mut ctx, at(0), loop_asm);
        let Some(mut l) = link_regions(
            "p4_enter_mid_depth",
            ctx,
            &[r],
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.registers = Some(&X86_64_CHECKED);
                plan.addresses = Addresses::Flat;
                plan.return_flags(BTreeSet::from([at(0)]));
            },
        ) else {
            return;
        };
        assert!(
            l.text[0].contains("@tm_"),
            "expected enter_mid bailout in tr_:\n{}",
            l.text[0]
        );

        unsafe { *l.m.limit = 2 };
        init(&mut l.ctx, 2);
        (l.ctx.depth, l.ctx.unwinding) = (2, false);
        l.ctx.memory.write::<u32>(DATA, 0x0403_0201);
        l.ctx.cpu.regs.esi = 0xffff_0000;
        l.ctx.cpu.regs.ebx = 0;
        let pc = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
        assert!(
            !l.ctx.unwinding,
            "enter_mid must not leave at an internal block"
        );
        assert_eq!(pc, DONE);
        assert_eq!(l.ctx.cpu.regs.eax, 10);
        assert_eq!(l.ctx.depth, 2);
    }

    // Case 2b: A's guard fails, A's middle body jumps to B, B jumps back to A: the cycle through
    // `enter_mid` is bounded by the jump out of the middle body.
    {
        let a_asm = b(|a| {
            let mut head = a.create_label();
            let mut done = a.create_label();
            a.mov(edx, DATA + 0x1_0000)?;
            a.set_label(&mut head)?;
            a.movzx(eax, byte_ptr(esi + edx))?;
            a.add(ebx, eax)?;
            a.inc(edx)?;
            a.cmp(edx, DATA + 0x1_0004)?;
            a.jb(head)?;
            a.dec(ecx)?;
            a.jz(done)?;
            a.jmp(at(1) as u64)?;
            a.set_label(&mut done)?;
            a.mov(eax, ebx)?;
            a.ret()
        });
        let b_asm = b(|a| {
            a.add(ebx, 3)?;
            a.jmp(at(0) as u64)
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let regions = [
            install_leaf(&mut ctx, at(0), a_asm),
            install_leaf(&mut ctx, at(1), b_asm),
        ];
        let Some(mut l) = link_regions(
            "p4_enter_mid_cycle",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.registers = Some(&X86_64_CHECKED);
                plan.addresses = Addresses::Flat;
                plan.return_flags(BTreeSet::from([at(0), at(1)]));
            },
        ) else {
            return;
        };
        unsafe { *l.m.limit = 5 };
        init(&mut l.ctx, 2);
        (l.ctx.depth, l.ctx.unwinding) = (2, false);
        l.ctx.memory.write::<u32>(DATA, 0x0403_0201);
        l.ctx.cpu.regs.esi = 0xffff_0000;
        l.ctx.cpu.regs.ebx = 0;
        l.ctx.cpu.regs.ecx = 200;
        let (mut pc, mut unwinds) = (CODE, 0);
        while pc != DONE {
            assert!(unwinds < 200, "too many unwinds at {pc:#x}");
            assert!(
                [at(0), at(1)].contains(&pc),
                "left at the internal block {pc:#x}"
            );
            l.ctx.unwinding = false;
            if pc == at(1) {
                // Only the first function has an entry here: the interpreter runs B's jump to it.
                pc = interp_until(&mut l.ctx, pc, 100, Some(CODE)).unwrap();
            }
            pc = runtime::tcir::enter(&mut l.ctx, pc, CODE, l.m.fns[0]);
            assert_eq!(l.ctx.depth, 2);
            unwinds += usize::from(l.ctx.unwinding);
        }
        assert!(
            unwinds >= 20,
            "the cycle must unwind at the limit, got {unwinds}"
        );
        assert_eq!(l.ctx.cpu.regs.eax, 200 * 10 + 199 * 3);
    }

    // Case 3 (near-miss / zero overhead): primary->primary mutual tail jumps stay real musttail
    // and complete 200 hops in a single enter call even with limit == 2 (zero unwinds).
    {
        let a_asm = b(|a| {
            let mut done = a.create_label();
            a.add(eax, 2)?;
            a.dec(ecx)?;
            a.jz(done)?;
            a.jmp(at(1) as u64)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let b_asm = b(|a| {
            let mut done = a.create_label();
            a.add(eax, 1)?;
            a.dec(ecx)?;
            a.jz(done)?;
            a.jmp(at(0) as u64)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let r0 = install_leaf(&mut ctx, at(0), a_asm);
        let r1 = install_leaf(&mut ctx, at(1), b_asm);
        let Some(mut l) = link_regions(
            "p4_primary_musttail",
            ctx,
            &[r0, r1],
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.return_flags(BTreeSet::from([at(0), at(1)]));
            },
        ) else {
            return;
        };
        assert!(
            l.text[0].contains("musttail call"),
            "primary->primary tail jump must stay musttail:\n{}",
            l.text[0]
        );
        unsafe { *l.m.limit = 2 };
        init(&mut l.ctx, 2);
        (l.ctx.depth, l.ctx.unwinding) = (2, false);
        l.ctx.cpu.regs.eax = 0;
        l.ctx.cpu.regs.ecx = 200;
        let ret = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
        assert_eq!(ret, DONE);
        assert!(
            !l.ctx.unwinding,
            "primary->primary musttail should not unwind"
        );
        assert_eq!(l.ctx.cpu.regs.eax, 300);
        assert_eq!(l.ctx.depth, 2);
    }
}
