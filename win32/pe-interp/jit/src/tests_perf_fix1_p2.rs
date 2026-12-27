//! P2: `enter_mid` spill masks at `check_loop_bases` and `ByteBases::guard` must be computed from
//! ESP and slot definitions at the guard point, not at block start (`llvm_frame.rs`,
//! `llvm_ranges.rs`, `llvm_body.rs`).

use crate::facts::frame::{Around, Frame};
use crate::facts::{self, Options};
use crate::ir::Region;
use crate::llvm::{Addresses, BodyFacts};
use crate::tests_exec::Asm;
use crate::tests_facts::{Body, STRICT};
use crate::tests_tcexec_body::{Linked, at, link_regions};
use crate::tests_tcexec_fns::{CODE, DATA, DONE, check_linked_call, install_leaf};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::{BTreeMap, BTreeSet};

fn analyze_frames(regions: &[Region]) -> BTreeMap<u32, Frame> {
    let opt = Options {
        pops: true,
        ..STRICT
    };
    let facts = facts::analyze(&regions.iter().collect::<Vec<_>>(), opt, &|_| None);
    facts.frames(
        opt,
        &Around {
            open: &|_| false,
            unseen: &|_| false,
            skip: &|_| false,
        },
    )
}

fn link_promoted(name: &str, funs: &[Body]) -> Option<Linked> {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions: Vec<Region> = (0..)
        .zip(funs)
        .map(|(k, f)| {
            let f: Asm = Box::new(*f);
            install_leaf(&mut ctx, at(k), f)
        })
        .collect();
    let frames = analyze_frames(&regions);
    link_regions(
        name,
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |p| {
            p.frames = Some(frames);
            p.addresses = Addresses::Flat;
            p.bodies = BodyFacts::default();
        },
    )
}

fn run_compare(l: &mut Linked, prep: impl Fn(&mut Context)) {
    assert!(!check_linked_call(&mut l.ctx, &l.m, CODE, DONE, prep));
}

/// Entry block (block 0) is the loop preheader: it allocates a promoted local slot `[ebp - 4]`
/// after block start (`esp` moves from 0 to -12), writes `0x12345678` into it, and branches to
/// a `LoopBases`-guarded loop. When the guard fails (because `esi + edx` wraps in 32-bit
/// arithmetic to valid `DATA`), `enter_mid` must spill `[ebp - 4]` to guest memory before
/// entering the middle body.
#[test]
fn loop_bases_guard_bailout_spills_preheader_promoted_slots() {
    let _serial = crate::tests_exec::serial();

    fn loop_fn(a: &mut CodeAssembler) -> Result<(), IcedError> {
        let mut head = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 4), 0x1234_5678u32)?;
        a.mov(edx, DATA + 0x1_0000)?;
        a.set_label(&mut head)?;
        a.movzx(eax, byte_ptr(esi + edx))?;
        a.add(dword_ptr(ebp - 4), eax)?;
        a.inc(edx)?;
        a.cmp(edx, DATA + 0x1_0004)?;
        a.jb(head)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    }

    let Some(mut l) = link_promoted("p2_loop_bases_bailout", &[loop_fn]) else {
        return;
    };
    assert!(
        l.text[0].contains("%fslot_"),
        "expected [ebp-4] to be promoted to %fslot_:\n{}",
        l.text[0]
    );
    assert!(
        l.text[0].contains("call ") && l.text[0].contains("@tm_"),
        "expected LoopBases guard bailout to @tm_ in tr_:\n{}",
        l.text[0]
    );

    // Case 1: Guard FAILS (`esi = 0xffff_0000`, `edx = DATA + 0x1_0000` -> `esi + edx == DATA`
    // wraps in u32). Must spill `[ebp - 4] = 0x1234_5678` before entering `@tm_`.
    run_compare(&mut l, |ctx| {
        ctx.memory.write::<u32>(DATA, 0x0403_0201);
        ctx.cpu.regs.esi = 0xffff_0000;
        ctx.cpu.regs.edx = DATA + 0x1_0000;
    });
    assert_eq!(l.ctx.cpu.regs.eax, 0x1234_5678 + 1 + 2 + 3 + 4);

    // Case 2: Guard SUCCEEDS (non-wrapping base `esi = 0`, `edx = DATA + 0x1_0000`).
    run_compare(&mut l, |ctx| {
        ctx.memory.write::<u32>(DATA + 0x1_0000, 0x0506_0708);
        ctx.cpu.regs.esi = 0;
        ctx.cpu.regs.edx = DATA + 0x1_0000;
    });
    assert_eq!(l.ctx.cpu.regs.eax, 0x1234_5678 + 5 + 6 + 7 + 8);
}

/// Entry block (block 0) is the straight-line preheader of a `ByteBases`-guarded descending
/// byte-lookup self-loop: it allocates a promoted local slot `[ebp - 4]` after block start,
/// writes `0x1234_5678` into it, and enters the loop. When `ByteBases::guard` fails (because a
/// stream pointer `< 8` wraps below 0), `enter_mid` must spill `[ebp - 4]` to guest memory
/// before entering `@tm_`.
#[test]
fn byte_bases_guard_bailout_spills_preheader_promoted_slots() {
    let _serial = crate::tests_exec::serial();

    fn byte_lookup_fn(a: &mut CodeAssembler) -> Result<(), IcedError> {
        let mut top = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 4), 0x1234_5678u32)?;
        a.mov(ecx, edi)?;
        a.sub(esi, edi)?;
        a.mov(edx, 8)?;
        a.set_label(&mut top)?;
        a.movzx(eax, byte_ptr(esi + ecx))?;
        a.mov(al, byte_ptr(ebx + eax))?;
        a.mov(byte_ptr(ecx), al)?;
        a.dec(ecx)?;
        a.dec(edx)?;
        a.jnz(top)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    }

    let Some(mut l) = link_promoted("p2_byte_bases_bailout", &[byte_lookup_fn]) else {
        return;
    };
    assert!(
        l.text[0].contains("%fslot_"),
        "expected [ebp-4] to be promoted to %fslot_:\n{}",
        l.text[0]
    );
    assert!(
        l.text[0].contains("label %lookup_wrap"),
        "expected ByteBases::guard in tr_:\n{}",
        l.text[0]
    );
    assert!(
        l.text[0].contains("@tm_"),
        "expected ByteBases::guard bailout to @tm_ in tr_:\n{}",
        l.text[0]
    );

    // Case 1: Guard FAILS (`esi = 7 < 8`, so `%lookup0fits` is false -> `lookup_wrap` ->
    // `enter_mid` -> `@tm_`). Must spill `[ebp - 4] = 0x1234_5678` before entering `@tm_`.
    run_compare(&mut l, |ctx| {
        for i in 0..96 {
            ctx.memory.write::<u8>(i, (i & 15) as u8);
            ctx.memory.write::<u8>(DATA + i, ((i ^ 3) & 15) as u8);
        }
        ctx.cpu.regs.esi = 7;
        ctx.cpu.regs.edi = DATA + 64;
        ctx.cpu.regs.ebx = DATA;
    });
    assert_eq!(l.ctx.cpu.regs.eax, 0x1234_5678);

    // Case 2: Guard SUCCEEDS (`esi = DATA + 32`, `edi = DATA + 64`).
    run_compare(&mut l, |ctx| {
        for i in 0..96 {
            ctx.memory.write::<u8>(DATA + i, ((i ^ 5) & 15) as u8);
        }
        ctx.cpu.regs.esi = DATA + 32;
        ctx.cpu.regs.edi = DATA + 64;
        ctx.cpu.regs.ebx = DATA;
    });
    assert_eq!(l.ctx.cpu.regs.eax, 0x1234_5678);
}
