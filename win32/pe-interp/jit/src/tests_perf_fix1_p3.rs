//! P3: `jump` in `llvm_body.rs` must call `hand_flags` before both the primary-target `away`
//! branch (`[esp] != %entry_ret`) and the non-primary `up` branch (`esp > entry_esp`), matching
//! the direct path for both arithmetic flags and direction-flag word clearing.

use crate::llvm::BodyFacts;
use crate::tests_tcexec_body::{Linked, at, link_predicted, link_regions};
use crate::tests_tcexec_chunks::{blocks_of, lower};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, assemble, b, diff, init, install_leaf, interp_until, out,
};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::{BTreeSet, HashMap};

fn run_trampoline(l: &mut Linked, prep: impl Fn(&mut Context)) {
    let reset = |ctx: &mut Context| {
        init(ctx, 2);
        (ctx.depth, ctx.unwinding) = (2, false);
        prep(ctx);
    };
    reset(&mut l.ctx);
    let mut ipc = CODE;
    while ipc != DONE {
        ipc = interp_until(&mut l.ctx, ipc, 10_000, Some(DONE)).unwrap();
    }
    let expected = out(&l.ctx, DONE);
    reset(&mut l.ctx);
    let mut pc = CODE;
    let mut times = 0;
    while pc != DONE {
        assert!(times < 16, "trampoline did not converge at {pc:#x}");
        let idx = ((pc - CODE) / (at(1) - CODE)) as usize;
        l.ctx.unwinding = false;
        if idx < l.m.fns.len() {
            let entry = at(idx as u32);
            pc = runtime::tcir::enter(&mut l.ctx, pc, entry, l.m.fns[idx]);
            assert_eq!(l.ctx.depth, 2);
        } else {
            // Unlowered target (Rust mode / interpreter): run it with the flags handed off in ctx.
            pc = interp_until(&mut l.ctx, pc, 10_000, Some(DONE)).unwrap();
        }
        times += 1;
    }
    let bad = diff(&out(&l.ctx, DONE), &expected, crate::facts::ARITH);
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn jump_away_and_up_branches_hand_flags_to_target() {
    let _serial = crate::tests_exec::serial();
    let empty = HashMap::new();

    // Case 1: Primary-target `away` branch (`[esp] != %entry_ret`).
    // `caller` leaves ZF=0 in S_FLAGS, calls `mid`; `mid` pushes `at(3)` (so [esp] != %entry_ret
    // and `returns_normal` is false), sets ZF=1 via `cmp ecx, edx`, and tail-jumps to lowered
    // primary body `at(2)` which branches on ZF.
    {
        let caller = b(|a| {
            a.cmp(eax, 1)?;
            a.call(at(1) as u64)?;
            a.ret()
        });
        let mid = b(|a| {
            a.push(at(3))?;
            a.cmp(ecx, edx)?;
            a.jmp(at(2) as u64)
        });
        let target = b(|a| {
            let mut eq = a.create_label();
            a.je(eq)?;
            a.mov(eax, 0xbad)?;
            a.ret()?;
            a.set_label(&mut eq)?;
            a.mov(eax, 0x4567)?;
            a.ret()
        });
        let after = b(|a| {
            a.add(eax, 1)?;
            a.ret()
        });
        let Some(mut l) = link_predicted(
            "p3_primary_away_flags",
            vec![caller, mid, target, after],
            vec![],
            &empty,
            BodyFacts::default(),
            None,
            &[],
        ) else {
            return;
        };
        run_trampoline(&mut l, |ctx| {
            ctx.cpu.regs.eax = 0; // caller's `cmp eax, 1` leaves ZF=0
            ctx.cpu.regs.ecx = 5;
            ctx.cpu.regs.edx = 5; // mid's `cmp ecx, edx` sets ZF=1
        });
        assert_eq!(l.ctx.cpu.regs.eax, 0x4568);
    }

    // Case 2: Non-primary `up` branch with `to.is_some()` (target is unlowered / rust-side).
    // `pop eax` raises ESP above entry ESP, taking `up:` -> `EXIT_JUMP`; target reads ZF.
    {
        let caller = b(|a| {
            a.cmp(eax, 1)?;
            a.call(at(1) as u64)?;
            a.ret()
        });
        let pop_jmp = b(|a| {
            a.pop(eax)?;
            a.cmp(ecx, edx)?;
            a.jmp(at(2) as u64)
        });
        let target = b(|a| {
            let mut eq = a.create_label();
            a.je(eq)?;
            a.mov(eax, 0xbad)?;
            a.ret()?;
            a.set_label(&mut eq)?;
            a.mov(eax, 0x1234)?;
            a.ret()
        });
        let Some(mut l) = link_predicted(
            "p3_up_direct_flags",
            vec![caller, pop_jmp],
            vec![target],
            &empty,
            BodyFacts::default(),
            Some(&[at(0)]),
            &[],
        ) else {
            return;
        };
        run_trampoline(&mut l, |ctx| {
            ctx.cpu.regs.eax = 0;
            ctx.cpu.regs.ecx = 7;
            ctx.cpu.regs.edx = 7;
        });
        assert_eq!(l.ctx.cpu.regs.eax, 0x1234);
    }

    // Case 3: Non-primary `up` branch with `to.is_none()` (`away:` arm when `returns_flags` is
    // false): `pop eax; cmp ecx, edx; jmp esi` where `esi == at(2) != %entry_ret`.
    {
        let caller = b(|a| {
            a.cmp(eax, 1)?;
            a.call(at(1) as u64)?;
            a.ret()
        });
        let pop_ind = b(|a| {
            a.pop(eax)?;
            a.cmp(ecx, edx)?;
            a.jmp(esi)
        });
        let target = b(|a| {
            let mut eq = a.create_label();
            a.je(eq)?;
            a.mov(eax, 0xbad)?;
            a.ret()?;
            a.set_label(&mut eq)?;
            a.mov(eax, 0x2468)?;
            a.ret()
        });
        let Some(mut l) = link_predicted(
            "p3_up_indirect_flags",
            vec![caller, pop_ind],
            vec![target],
            &empty,
            BodyFacts::default(),
            // Function 1 does NOT return flags; its `away:` EXIT_JUMP must still hand flags.
            Some(&[at(0)]),
            &[],
        ) else {
            return;
        };
        run_trampoline(&mut l, |ctx| {
            ctx.cpu.regs.eax = 0;
            ctx.cpu.regs.ecx = 9;
            ctx.cpu.regs.edx = 9;
            ctx.cpu.regs.esi = at(2);
        });
        assert_eq!(l.ctx.cpu.regs.eax, 0x2468);
    }

    // Case 4: Direction-flag word clearing on `up` branch when `writes_direction` is true.
    // `pop_df` sets DF (`std`), clears it (`cld`), pops return address, and jumps to `target`
    // (which does not read arithmetic flags, so `hand_flags` clears the stale DF word in S_FLAGS).
    {
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.ret()
        });
        let pop_df = b(|a| {
            a.std()?;
            a.cld()?;
            a.pop(eax)?;
            a.jmp(at(2) as u64)
        });
        let target = b(|a| {
            a.mov(edi, DATA)?;
            a.mov(eax, 0x11223344)?;
            a.stosd()?;
            a.stosd()?;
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
        let mut regions = Vec::new();
        for (k, body) in [(0u32, caller), (1u32, pop_df)] {
            let code = assemble(&body, at(k), "p3_up_direction_clear");
            ctx.memory.bytes[at(k) as usize..][..code.len()].copy_from_slice(&code);
            let blocks = blocks_of(&code, at(k));
            for (r, _) in lower(at(k), &blocks, &[]) {
                regions.push(r);
            }
        }
        install_leaf(&mut ctx, at(2), target);
        let callees = BTreeSet::from([at(2)]);
        let Some(mut l) = link_regions(
            "p3_up_direction_clear",
            ctx,
            &regions,
            &callees,
            |pc| pc,
            |plan| {
                plan.return_flags(BTreeSet::from([at(0)]));
                plan.read_flags(BTreeSet::new());
                plan.direction = BTreeSet::from([at(1)]);
            },
        ) else {
            return;
        };
        run_trampoline(&mut l, |ctx| {
            // Seed stale DF=1 in S_FLAGS so missing DF clear would run `stosd` backwards!
            ctx.cpu.flags = runtime::Flags::from_bits_retain(0x402);
        });
        assert_eq!(l.ctx.memory.read::<u32>(DATA), 0x11223344);
        assert_eq!(l.ctx.memory.read::<u32>(DATA + 4), 0x11223344);
    }
}
