//! Full `alloca` / host-register and Wasm-local stack frame promotion (facts_frame.rs,
//! llvm_frame.rs; deusex-web ticket 3044): callee-saved registers and uniform non-escaping local
//! slots promoted to LLVM entry-block `alloca`s across proved calls, cold-exit materialization
//! at depth-bound refusals / longjmp / traps, near-misses that must stay in guest `%mem`, and
//! Wasm32 codegen + execution checks (`tcexec_wasm.sh tests_tcexec_alloca`).

use crate::calls::{WASM32, X86_64_CHECKED};
use crate::facts::frame::{Around, Frame};
use crate::facts::{self, Options};
use crate::ir::Region;
use crate::llvm::{self, Addresses, BodyFacts};
use crate::tests_exec::Asm;
use crate::tests_facts::{Body, STRICT};
use crate::tests_tcexec_body::{Linked, at, facts_with_regs, link_regions, none};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, Hooks, b, check_frames, check_linked_rest, extern_index, fun, install_leaf,
};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn analyze_frames(regions: &[Region], skip: &dyn Fn(u32) -> bool) -> BTreeMap<u32, Frame> {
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
            skip,
        },
    )
}

fn build_regions(funs: &[Body]) -> (Context, Vec<Region>) {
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
    (ctx, regions)
}

fn link_alloca_row(
    name: &str,
    funs: &[Body],
    facts: BodyFacts,
    skip: &dyn Fn(u32) -> bool,
    checked: bool,
) -> Option<(Linked, Vec<String>)> {
    let (ctx, regions) = build_regions(funs);
    let set = analyze_frames(&regions, skip);
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.frames = Some(set.clone());
    plan.addresses = Addresses::Flat;
    plan.bodies = facts;
    plan.wasm = true;
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let wasm_text: Vec<String> = regions
        .iter()
        .map(|r| llvm::module_tc_body(r, &by_pc, &resolve, &plan, &WASM32))
        .collect();
    let linked = link_regions(
        name,
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |p| {
            if checked {
                p.registers = Some(&X86_64_CHECKED);
            }
            p.frames = Some(set);
            p.addresses = Addresses::Flat;
            p.bodies = plan.bodies;
        },
    )?;
    Some((linked, wasm_text))
}

fn link_alloca(
    name: &str,
    funs: &[Body],
    facts: BodyFacts,
    skip: &dyn Fn(u32) -> bool,
) -> Option<(Linked, Vec<String>)> {
    link_alloca_row(name, funs, facts, skip, false)
}

fn opt_body(l: &Linked, k: usize) -> String {
    let ll = crate::tests_tcexec_ranges::addr::optimized(&l.text[k]).unwrap();
    let from = ll.find(&format!("@tr_{:x}(", at(k as u32))).unwrap();
    let ll = &ll[from..];
    ll[..ll.find("\n}").unwrap()].to_string()
}

fn wasm_func_lines(wasm_ll: &str, sym: &str) -> Option<Vec<String>> {
    let code = crate::tests_calls::asm(&WASM32, wasm_ll)?;
    let start = code
        .iter()
        .position(|l| l.starts_with(&format!("{sym}:")))?;
    let end = code[start..]
        .iter()
        .position(|l| l.contains("end_function"))
        .map_or(code.len(), |n| start + n);
    Some(code[start..end].to_vec())
}

/// Callee-saved `push ebp/ebx/esi/edi` + local variables `[ebp-16]` / `[ebp-20]` across proved
/// direct calls: promoted to LLVM `alloca`s -> host SSA registers on x86-64 and Wasm SSA locals
/// on Wasm32 (zero guest loads for promoted slots, exact output vs interpreter).
#[test]
fn callee_saves_and_locals_across_calls() {
    let _serial = crate::tests_exec::serial();
    let caller: Body = |a| {
        let mut head = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 16), eax)?; // local 1
        a.mov(dword_ptr(ebp - 20), edx)?; // local 2
        a.mov(ebx, 5)?;
        a.xor(esi, esi)?;
        a.mov(edi, ecx)?;
        a.set_label(&mut head)?;
        // Outgoing arg push (stays in guest %mem!) + proved 1-arg call.
        a.mov(eax, dword_ptr(ebp - 16))?;
        a.add(eax, ebx)?;
        a.push(eax)?;
        a.call(at(1) as u64)?;
        a.add(esp, 4)?;
        a.add(esi, eax)?;
        // Update local 1 and local 2 across the call.
        a.add(dword_ptr(ebp - 16), 3)?;
        a.xor(eax, dword_ptr(ebp - 20))?;
        a.mov(dword_ptr(ebp - 20), eax)?;
        a.dec(ebx)?;
        a.jnz(head)?;
        a.mov(eax, esi)?;
        a.add(eax, dword_ptr(ebp - 20))?;
        a.add(eax, edi)?;
        a.add(esp, 8)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    };
    let callee1: Body = |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.imul_3(eax, eax, 7)?;
        a.add(eax, 13)?;
        a.ret()
    };
    let Some((mut l, wasm)) = link_alloca(
        "alloca_calls",
        &[caller, callee1],
        BodyFacts::default(),
        &|_| false,
    ) else {
        return;
    };
    // On Wasm32 (where locals survive calls natively), ALL 6 slots (ebp, ebx, esi, edi, local1,
    // local2) promote to `%fslot_0..5` -> 0 `i32.load` in compiled Wasm `tr_1000`!
    assert!(wasm[0].contains("%fslot_5 = alloca i32"), "{}", wasm[0]);
    if let Some(lines) = wasm_func_lines(&wasm[0], "tr_1000") {
        let loads: Vec<_> = lines.iter().filter(|l| l.contains("i32.load")).collect();
        assert!(
            loads.is_empty(),
            "unexpected wasm i32.load: {loads:?}\n{lines:#?}"
        );
    }
    // On x86-64 (`no_callee_saved_registers`), both loop locals (`[ebp-16]`, `[ebp-20]`, 4+
    // accesses each) promote to `%fslot_0..1`, and `opt -O2` promotes both allocas into host
    // registers (zero `alloca` in optimized `tr_1000`, zero guest loads inside the loop!).
    assert!(l.text[0].contains("%fslot_1 = alloca i32"), "{}", l.text[0]);
    let ll = opt_body(&l, 0);
    assert!(!ll.contains("alloca i32"), "{ll}");
    // Only the 4 one-shot callee-saved pops in the epilogue read guest `%mem`; neither loop
    // local has any guest load or store in optimized `tr_1000`.
    let mem_loads = ll
        .lines()
        .filter(|line| line.contains(" load ") && line.contains("!tbaa !4"))
        .count();
    assert!(
        mem_loads <= 4,
        "unexpected guest loads ({mem_loads}):\n{ll}"
    );
    l.run(DONE, none);
}

/// Pure leaf function with 1-, 2-, 4- and 8-byte (x87 double) `[ebp-N]` locals: 0 guest memory
/// loads AND 0 guest memory stores in both native x86-64 opt IR and compiled Wasm32!
#[test]
fn leaf_locals_zero_guest_mem_x64_and_wasm() {
    let _serial = crate::tests_exec::serial();
    let leaf: Body = |a| {
        let mut head = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.push(esi)?;
        a.sub(esp, 20)?;
        a.mov(dword_ptr(ebp - 12), eax)?; // 4-byte local
        a.mov(word_ptr(ebp - 14), dx)?; // 2-byte local
        a.mov(byte_ptr(ebp - 15), cl)?; // 1-byte local
        a.mov(ebx, 6)?;
        a.xor(esi, esi)?;
        a.set_label(&mut head)?;
        a.mov(eax, dword_ptr(ebp - 12))?;
        a.movzx(ecx, word_ptr(ebp - 14))?;
        a.movzx(edx, byte_ptr(ebp - 15))?;
        a.add(eax, ecx)?;
        a.xor(eax, edx)?;
        a.add(esi, eax)?;
        a.add(dword_ptr(ebp - 12), 11)?;
        a.add(word_ptr(ebp - 14), 3)?;
        a.inc(byte_ptr(ebp - 15))?;
        a.dec(ebx)?;
        a.jnz(head)?;
        a.mov(eax, esi)?;
        a.add(esp, 20)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    };
    let Some((mut l, wasm)) = link_alloca("alloca_leaf", &[leaf], BodyFacts::default(), &|_| false)
    else {
        return;
    };
    let ll = opt_body(&l, 0);
    assert!(!ll.contains("alloca "), "{ll}");
    let mem_ops: Vec<_> = ll
        .lines()
        .filter(|line| {
            (line.contains(" load ") || line.contains("store ")) && line.contains("!tbaa !4")
        })
        .collect();
    assert!(
        mem_ops.is_empty(),
        "unexpected guest mem ops: {mem_ops:?}\n{ll}"
    );
    if let Some(lines) = wasm_func_lines(&wasm[0], "tr_1000") {
        let mem: Vec<_> = lines
            .iter()
            .filter(|l| l.contains(".load") || l.contains(".store"))
            .collect();
        assert!(
            mem.is_empty(),
            "unexpected wasm mem ops: {mem:?}\n{lines:#?}"
        );
    }
    l.run(DONE, none);
}

/// A call through a pointer whose target data flow alone knows, and that hands back the address of a
/// slot (`lea eax, [esp + 4]`): the store through it is one to the slot, which so stays in memory.
#[test]
fn a_slot_s_address_from_a_maybe_target() {
    let _serial = crate::tests_exec::serial();
    let caller: Body = |a| {
        a.sub(esp, 8)?;
        a.mov(dword_ptr(esp), eax)?;
        a.mov(dword_ptr(esp + 4), edx)?;
        a.mov(esi, at(1))?;
        a.call(at(2) as u64)?;
        a.add(dword_ptr(esp), ecx)?;
        a.call(esi)?;
        a.mov(dword_ptr(eax), 0x55)?;
        a.mov(ecx, dword_ptr(esp))?;
        a.add(dword_ptr(esp), ecx)?;
        a.mov(eax, dword_ptr(esp))?;
        a.add(esp, 8)?;
        a.ret()
    };
    // Calls the target itself first, whose facts so are there before the caller's.
    let outer: Body = |a| {
        a.call(at(1) as u64)?;
        a.call(at(3) as u64)?;
        a.ret()
    };
    let slot: Body = |a| {
        a.lea(eax, dword_ptr(esp + 4))?;
        a.ret()
    };
    let data: Body = |a| {
        a.mov(eax, DATA + 0x20)?;
        a.ret()
    };
    for (name, target, stays) in [
        ("alloca_maybe_slot", slot, true),
        ("alloca_maybe_data", data, false),
    ] {
        let funs: [Body; 4] = [outer, target, |a| a.ret(), caller];
        let Some((mut l, wasm)) = link_alloca(name, &funs, BodyFacts::default(), &|_| false) else {
            return;
        };
        l.run(DONE, none);
        // (On x86-64 it stays in memory for either target.)
        assert_eq!(!wasm[3].contains("%fslot_"), stays, "{name}: {}", wasm[3]);
    }
}

/// Refused call at depth bound inside a promoted recursive frame: cold-exit materializer writes
/// all live promoted slots back to guest `%mem` so the interpreter finishes with identical state!
#[test]
fn refused_call_depth_bound_materializes_frame() {
    let _serial = crate::tests_exec::serial();
    let rec: Body = |a| {
        let mut base = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.sub(esp, 8)?;
        a.mov(ebx, eax)?; // recursion counter
        a.mov(dword_ptr(ebp - 16), ecx)?; // local 1 (accessed 3x -> promoted on x64 & wasm!)
        a.mov(dword_ptr(ebp - 20), edx)?; // local 2 (accessed 3x -> promoted on x64 & wasm!)
        a.test(ebx, ebx)?;
        a.jz(base)?;
        a.add(dword_ptr(ebp - 16), ebx)?;
        a.xor(dword_ptr(ebp - 20), ebx)?;
        a.lea(eax, dword_ptr(ebx - 1))?;
        a.add(ecx, 5)?;
        a.xor(edx, ebx)?;
        a.call(at(0) as u64)?;
        a.add(eax, dword_ptr(ebp - 16))?;
        a.xor(eax, dword_ptr(ebp - 20))?;
        a.add(eax, ebx)?;
        a.set_label(&mut base)?;
        a.add(esp, 8)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    };
    let Some((mut l, wasm)) = link_alloca_row(
        "alloca_depth",
        &[rec],
        BodyFacts::default(),
        &|_| false,
        true,
    ) else {
        return;
    };
    assert!(l.text[0].contains("%fslot_1 = alloca i32"), "{}", l.text[0]);
    assert!(wasm[0].contains("%fslot_5 = alloca i32"), "{}", wasm[0]);
    // Depth bound 4 with initial depth 2 refuses the 3rd nested call -> EXIT_UNWIND!
    // `check_linked_rest` lets the interpreter finish from the refused PC and checks exact
    // registers, flags, and guest memory against a pure interpreter run.
    unsafe { *l.m.limit = 4 };
    let left = check_linked_rest(&mut l.ctx, &l.m, CODE, |ctx| {
        ctx.cpu.regs.eax = 5;
        ctx.cpu.regs.ecx = 0x1122_3344;
        ctx.cpu.regs.edx = 0x5566_7788;
        ctx.cpu.regs.ebx = 0xaaaa_bbbb;
        ctx.cpu.regs.esi = 0xcccc_dddd;
        ctx.cpu.regs.edi = 0xeeee_ffff;
    });
    assert_eq!(left, CODE, "expected refusal at recursive entry {CODE:#x}");
}

/// Longjmp through a promoted frame (both to a different PC with/without owner facts, AND
/// restoring an outer context at the exact same call continuation PC where `check_esp` catches
/// the activation mismatch!).
#[test]
fn longjmp_through_promoted_frame() {
    let _serial = crate::tests_exec::serial();
    const BUF: u32 = DATA + 0x40;
    const OUT: u32 = DATA + 0x100;

    let outer: Body = |a| {
        let (mut again, mut inner, mut do_jmp, mut back, mut done) = (
            a.create_label(),
            a.create_label(),
            a.create_label(),
            a.create_label(),
            a.create_label(),
        );
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.sub(esp, 4)?;
        a.mov(ebx, dword_ptr(ebp + 8))?; // round count (2..0)
        a.mov(dword_ptr(ebp - 16), 3)?; // promoted local counter!
        a.lea(esi, dword_ptr(ebx * 8 + 0x11))?;
        a.lea(edi, dword_ptr(ebx + ebx * 2 + 0x22))?;
        a.set_label(&mut again)?;
        a.cmp(ebx, 2)?;
        a.jne(inner)?;
        a.mov(edx, BUF)?;
        a.call(at(1) as u64)?; // save context (unknown cleanup -> check_esp!)
        a.test(eax, eax)?;
        a.jnz(back)?;
        a.set_label(&mut inner)?;
        a.test(ebx, ebx)?;
        a.jz(do_jmp)?;
        a.lea(eax, dword_ptr(ebx - 1))?;
        a.push(eax)?;
        a.call(at(0) as u64)?;
        a.add(esp, 4)?;
        a.jmp(done)?;
        a.set_label(&mut do_jmp)?;
        a.mov(edx, BUF)?;
        a.mov(eax, 0x77)?;
        a.call(at(2) as u64)?; // longjmp back to outer!
        a.set_label(&mut back)?;
        // Read promoted local [ebp-16] after longjmp resume!
        a.mov(ecx, dword_ptr(ebp - 16))?;
        a.mov(dword_ptr(OUT + 4), ecx)?;
        a.mov(dword_ptr(OUT + 8), ebx)?;
        a.mov(dword_ptr(OUT + 12), esi)?;
        a.mov(dword_ptr(OUT + 16), edi)?;
        a.dec(dword_ptr(ebp - 16))?;
        a.jnz(again)?;
        a.set_label(&mut done)?;
        a.mov(eax, dword_ptr(ebp - 16))?;
        a.add(esp, 4)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    };
    let save_ctx: Body = |a| {
        a.mov(dword_ptr(edx), ebp)?;
        a.mov(dword_ptr(edx + 4), ebx)?;
        a.mov(dword_ptr(edx + 8), edi)?;
        a.mov(dword_ptr(edx + 12), esi)?;
        a.mov(dword_ptr(edx + 16), esp)?;
        a.mov(ecx, dword_ptr(esp))?;
        a.mov(dword_ptr(edx + 20), ecx)?;
        a.xor(eax, eax)?;
        a.ret()
    };
    let do_longjmp: Body = |a| {
        a.mov(ebp, dword_ptr(edx))?;
        a.mov(ebx, dword_ptr(edx + 4))?;
        a.mov(edi, dword_ptr(edx + 8))?;
        a.mov(esi, dword_ptr(edx + 12))?;
        a.mov(esp, dword_ptr(edx + 16))?;
        a.add(esp, 4)?;
        a.jmp(dword_ptr(edx + 20))
    };
    // Even without `around.skip` marking `outer` as a setjmp owner, our cold-exit materializer
    // and ESP activation check must keep longjmp 100% sound!
    let Some((mut l, _)) = link_alloca(
        "alloca_longjmp",
        &[outer, save_ctx, do_longjmp],
        BodyFacts::default(),
        &|_| false,
    ) else {
        return;
    };
    crate::tests_tcexec_longjmp::run(&mut l, |ctx| {
        let stack_top = ctx.cpu.regs.esp;
        ctx.memory.write::<u32>(stack_top + 4, 2);
    });
}

/// Conditional initialization + trap/refusal materialization: a slot written only on one branch
/// uses `%finit_` and never overwrites guest memory when uninitialized.
#[test]
fn conditional_init_and_trap_materialization() {
    let _serial = crate::tests_exec::serial();
    let f: Body = |a| {
        let (mut skip_init, mut done) = (a.create_label(), a.create_label());
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.sub(esp, 8)?;
        a.mov(ebx, eax)?;
        a.mov(dword_ptr(ebp - 8), ecx)?; // definitely initialized (3+ accesses)
        a.add(dword_ptr(ebp - 8), ebx)?;
        a.test(ebx, 1)?;
        a.jz(skip_init)?;
        a.mov(dword_ptr(ebp - 12), edx)?; // conditionally initialized
        a.set_label(&mut skip_init)?;
        a.call(at(1) as u64)?; // refused at depth bound!
        a.add(eax, dword_ptr(ebp - 8))?;
        a.test(ebx, 1)?;
        a.jz(done)?;
        a.xor(eax, dword_ptr(ebp - 12))?;
        a.set_label(&mut done)?;
        a.add(esp, 8)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    };
    let leaf: Body = |a| {
        a.add(eax, 9)?;
        a.ret()
    };
    let Some((mut l, wasm)) = link_alloca_row(
        "alloca_cond_init",
        &[f, leaf],
        BodyFacts::default(),
        &|_| false,
        true,
    ) else {
        return;
    };
    // Slot for [ebp-12] fails definite-init (only initialized when ebx&1 != 0) so stays in guest
    // memory, while [ebp-8] promotes on x86-64 (and ebp/ebx/[ebp-8] promote on wasm32)!
    assert!(l.text[0].contains("%fslot_0 = alloca i32"), "{}", l.text[0]);
    assert!(wasm[0].contains("%fslot_2 = alloca i32"), "{}", wasm[0]);
    unsafe { *l.m.limit = 2 };
    for parity in [0u32, 1] {
        let left = check_linked_rest(&mut l.ctx, &l.m, CODE, |ctx| {
            ctx.cpu.regs.eax = 0x10 + parity;
            ctx.cpu.regs.ecx = 0x1234_5678;
            ctx.cpu.regs.edx = 0x9abc_def0;
        });
        assert_eq!(left, at(1));
    }
    unsafe { *l.m.limit = 16 };
    l.run(DONE, none);
}

/// Near-miss 1: escaping local (`lea eax, [ebp-4]; push eax; call callee`) stays in guest `%mem`.
#[test]
fn near_miss_escaping_local() {
    let _serial = crate::tests_exec::serial();
    let caller: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.mov(dword_ptr(ebp - 4), edx)?;
        a.lea(eax, dword_ptr(ebp - 4))?;
        a.push(eax)?;
        a.call(at(1) as u64)?;
        a.add(esp, 4)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.add(esp, 4)?;
        a.pop(ebp)?;
        a.ret()
    };
    let bump: Body = |a| {
        a.mov(ecx, dword_ptr(esp + 4))?;
        a.add(dword_ptr(ecx), 19)?;
        a.ret()
    };
    if let Some((mut l, _)) = link_alloca(
        "near_escape",
        &[caller, bump],
        BodyFacts::default(),
        &|_| false,
    ) {
        assert!(!l.text[0].contains("%fslot_"), "{}", l.text[0]);
        l.run(DONE, none);
    }
}

/// Near-miss 2: overlapping partial-width access (`mov [ebp-4], eax; movzx ecx, word [ebp-2]`)
/// keeps the overlapping slot in guest `%mem`.
#[test]
fn near_miss_overlapping_partial_width() {
    let _serial = crate::tests_exec::serial();
    let mixed: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.mov(dword_ptr(ebp - 4), eax)?; // [-8, -4)
        a.movzx(ecx, word_ptr(ebp - 2))?; // [-6, -4) overlaps!
        a.mov(byte_ptr(ebp - 3), dl)?; // [-7, -6) overlaps!
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.add(eax, ecx)?;
        a.add(esp, 4)?;
        a.pop(ebp)?;
        a.ret()
    };
    if let Some((mut l, _)) =
        link_alloca("near_overlap", &[mixed], BodyFacts::default(), &|_| false)
    {
        // Only saved `ebp` (-4) may promote; [-8,-4) must NOT get %fslot_1!
        assert!(!l.text[0].contains("%fslot_1"), "{}", l.text[0]);
        l.run(DONE, none);
    }
}

/// Near-miss 3: outgoing pushed/stored arguments read by callee (including caller reread) stay
/// in guest `%mem`.
#[test]
fn near_miss_outgoing_args_and_cryai_nested_push() {
    let _serial = crate::tests_exec::serial();
    {
        let caller: Body = |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.sub(esp, 8)?;
            a.mov(dword_ptr(esp + 4), edx)?; // outgoing arg 2 AND reread below
            a.mov(dword_ptr(esp), ecx)?; // outgoing arg 1
            a.call(at(1) as u64)?;
            a.add(eax, dword_ptr(esp + 4))?;
            a.add(esp, 8)?;
            a.pop(ebp)?;
            a.ret()
        };
        let add2: Body = |a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.add(eax, dword_ptr(esp + 8))?;
            a.ret()
        };
        if let Some((mut l, _)) = link_alloca(
            "near_outargs",
            &[caller, add2],
            BodyFacts::default(),
            &|_| false,
        ) {
            assert!(!l.text[0].contains("%fslot_1"), "{}", l.text[0]);
            l.run(DONE, none);
        }
    }
    // CryAISystem 3113cb49/54 witness: earlier push needed by an outer call after a nested inner call.
    {
        let caller: Body = |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.push(edx)?; // [E-8]: arg for outer (pushed before inner!)
            a.push(ecx)?; // [E-12]: arg for inner
            a.call(at(1) as u64)?; // inner(ecx)
            a.add(esp, 4)?;
            a.add(dword_ptr(esp), eax)?; // reads & updates [E-8] before outer!
            a.call(at(2) as u64)?; // outer([E-8])
            a.add(esp, 4)?;
            a.pop(ebp)?;
            a.ret()
        };
        let inner: Body = |a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.add(eax, 3)?;
            a.ret()
        };
        let outer: Body = |a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.imul_3(eax, eax, 5)?;
            a.ret()
        };
        if let Some((mut l, _)) = link_alloca(
            "near_cryai",
            &[caller, inner, outer],
            BodyFacts::default(),
            &|_| false,
        ) {
            assert!(!l.text[0].contains("%fslot_1"), "{}", l.text[0]);
            l.run(DONE, none);
        }
    }
}

/// Near-miss 4: dynamic `sub esp, eax` and `setjmp` owner (`around.skip`) stay in guest `%mem`.
#[test]
fn near_miss_dynamic_esp_and_setjmp_owner() {
    let _serial = crate::tests_exec::serial();
    {
        let dyn_sp: Body = |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.mov(ecx, eax)?;
            a.and(ecx, 12)?;
            a.sub(esp, ecx)?;
            a.push(edx)?;
            a.pop(eax)?;
            a.mov(esp, ebp)?;
            a.pop(ebp)?;
            a.ret()
        };
        if let Some((mut l, _)) =
            link_alloca("near_dyn_esp", &[dyn_sp], BodyFacts::default(), &|_| false)
        {
            assert!(!l.text[0].contains("%fslot_"), "{}", l.text[0]);
            l.run(DONE, none);
        }
    }
    {
        let sj: Body = |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.push(ebx)?;
            a.mov(ebx, eax)?;
            a.add(eax, ebx)?;
            a.pop(ebx)?;
            a.pop(ebp)?;
            a.ret()
        };
        if let Some((mut l, _)) =
            link_alloca("near_setjmp_skip", &[sj], BodyFacts::default(), &|pc| {
                pc == CODE
            })
        {
            assert!(!l.text[0].contains("%fslot_"), "{}", l.text[0]);
            l.run(DONE, none);
        }
    }
}

/// Wasm32 end-to-end differential test (`tcexec_wasm.sh tests_tcexec_alloca`): executes promoted
/// callee-saves + locals across direct calls, pure leaf locals, and near-misses under Node.js
/// Wasm32 and compares every run against the interpreter!
#[test]
fn alloca_frames_as_wasm() {
    let caller = b(|a| {
        let mut head = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 16), eax)?;
        a.mov(dword_ptr(ebp - 20), edx)?;
        a.mov(ebx, 4)?;
        a.xor(esi, esi)?;
        a.mov(edi, ecx)?;
        a.set_label(&mut head)?;
        a.mov(eax, dword_ptr(ebp - 16))?;
        a.add(eax, ebx)?;
        a.push(eax)?;
        a.call(at(1) as u64)?;
        a.add(esp, 4)?;
        a.add(esi, eax)?;
        a.add(dword_ptr(ebp - 16), 5)?;
        a.xor(eax, dword_ptr(ebp - 20))?;
        a.mov(dword_ptr(ebp - 20), eax)?;
        a.dec(ebx)?;
        a.jnz(head)?;
        a.mov(eax, esi)?;
        a.add(eax, dword_ptr(ebp - 20))?;
        a.add(eax, edi)?;
        a.add(esp, 8)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    });
    let callee1 = b(|a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.imul_3(eax, eax, 7)?;
        a.add(eax, 13)?;
        a.ret()
    });
    let leaf = b(|a| {
        let mut head = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 8), eax)?;
        a.mov(word_ptr(ebp - 10), dx)?;
        a.mov(ebx, 5)?;
        a.set_label(&mut head)?;
        a.movzx(ecx, word_ptr(ebp - 10))?;
        a.add(dword_ptr(ebp - 8), ecx)?;
        a.add(word_ptr(ebp - 10), 7)?;
        a.dec(ebx)?;
        a.jnz(head)?;
        a.mov(eax, dword_ptr(ebp - 8))?;
        a.add(esp, 8)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    });
    let mixed = b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.mov(dword_ptr(ebp - 4), eax)?;
        a.movzx(ecx, word_ptr(ebp - 2))?;
        a.mov(byte_ptr(ebp - 3), dl)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.add(eax, ecx)?;
        a.add(esp, 4)?;
        a.pop(ebp)?;
        a.ret()
    });
    let cases = [
        fun("caller", caller, vec![]),
        fun("callee1", callee1, vec![]),
        fun("leaf", leaf, vec![]),
        fun("mixed_overlap", mixed, vec![]),
    ];
    check_frames("alloca_wasm", &cases, 16, &Hooks::none());
}

/// W2-A (`llvm_frame.rs` `alloca` promotion) under `Addresses::Folded` (`#2855`):
/// non-escaping stack locals promote to LLVM `alloca`s -> Wasm locals with ZERO fold masks and
/// ZERO `%mem` loads on promoted slots, while escaped accesses and cold-exit materializations
/// (`emit_transfer`) fold `%esp + offset` with `0x1fff_ffff` (`536870911`) so high folded `ESP`
/// aliases `[0, 512 MiB)` identically.
#[test]
fn folded_alloca_promotes_locals_and_folds_spills() {
    let _serial = crate::tests_exec::serial();
    let caller: Body = |a| {
        let mut head = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.push(esi)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 12), eax)?; // promoted local
        a.mov(dword_ptr(ebp - 16), edx)?; // promoted local
        a.mov(ebx, 4)?;
        a.xor(esi, esi)?;
        a.set_label(&mut head)?;
        a.mov(eax, dword_ptr(ebp - 12))?;
        a.add(eax, ebx)?;
        a.push(eax)?; // outgoing arg in guest %mem (folded!)
        a.call(at(1) as u64)?;
        a.add(esp, 4)?;
        a.add(esi, eax)?;
        a.add(dword_ptr(ebp - 12), 5)?;
        a.xor(eax, dword_ptr(ebp - 16))?;
        a.mov(dword_ptr(ebp - 16), eax)?;
        a.dec(ebx)?;
        a.jnz(head)?;
        a.mov(eax, esi)?;
        a.add(eax, dword_ptr(ebp - 16))?;
        a.add(esp, 8)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    };
    let callee: Body = |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.imul_3(eax, eax, 3)?;
        a.add(eax, 9)?;
        a.ret()
    };
    let funs = [caller, callee];
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x2000_0040),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.null_page = false;
    let regions: Vec<Region> = (0..)
        .zip(&funs)
        .map(|(k, f)| {
            let f: Asm = Box::new(*f);
            install_leaf(&mut ctx, at(k), f)
        })
        .collect();
    let set = analyze_frames(&regions, &|_| false);
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.frames = Some(set.clone());
    plan.addresses = Addresses::Folded;
    plan.wasm = true;
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let wasm_ll = llvm::module_tc_body(&regions[0], &by_pc, &resolve, &plan, &WASM32);
    // Wasm32 promotes all 5 slots (ebp, ebx, esi, local1, local2) to `%fslot_0..4` -> zero
    // `i32.load` in compiled Wasm `tr_1000`!
    assert!(wasm_ll.contains("%fslot_4 = alloca i32"), "{wasm_ll}");
    if let Some(lines) = wasm_func_lines(&wasm_ll, "tr_1000") {
        let loads: Vec<_> = lines.iter().filter(|l| l.contains("i32.load")).collect();
        assert!(
            loads.is_empty(),
            "unexpected wasm i32.load in folded promoted body: {loads:?}\n{lines:#?}"
        );
    }
    let Some(mut l) = link_regions(
        "folded_alloca",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |p| {
            p.registers = Some(&X86_64_CHECKED);
            p.frames = Some(set);
            p.addresses = Addresses::Folded;
        },
    ) else {
        return;
    };
    // Cold spill materialization (`emit_transfer`) must fold `%esp + offset` with 536870911.
    assert!(l.text[0].contains("%fslot_1 = alloca i32"), "{}", l.text[0]);
    assert!(l.text[0].contains("and i32 "), "{}", l.text[0]);
    // 1. Low ESP: matches interpreter oracle across WVALS.
    l.run(DONE, none);
    // 2. High folded ESP (`0x4000_0000 | STACK`): executes identically and leaves unfolded shadow
    //    stack untouched!
    let sp_lo = crate::tests_tcexec_fns::STACK;
    let sp_hi = 0x4000_0000u32 | sp_lo;
    l.ctx.memory.write::<u32>(sp_lo, DONE);
    unsafe {
        let base = l.ctx.memory.base_ptr();
        for off in (-32i32..=0).step_by(4) {
            (base.add(sp_hi.wrapping_add(off as u32) as usize) as *mut u32)
                .write_unaligned(0xA5A5_A5A5);
        }
    }
    l.ctx.cpu.regs.eax = 10;
    l.ctx.cpu.regs.edx = 7;
    l.ctx.cpu.regs.ebx = 0x1234;
    l.ctx.cpu.regs.esi = 0x5678;
    l.ctx.cpu.regs.ebp = 0x9abc;
    l.ctx.cpu.regs.esp = sp_hi;
    let st = (&raw mut l.ctx.cpu) as *mut u8;
    let mem = l.ctx.memory.base_ptr();
    let word = unsafe { (l.m.fns[0])(st, mem, CODE) };
    assert_eq!(((word >> 32) as u32, word as u32), (0, DONE));
    // Compute expected result in Rust:
    let (mut loc1, mut loc2, mut acc) = (10u32, 7u32, 0u32);
    for b in (1..=4u32).rev() {
        let res = loc1.wrapping_add(b).wrapping_mul(3).wrapping_add(9);
        acc = acc.wrapping_add(res);
        loc1 = loc1.wrapping_add(5);
        loc2 = res ^ loc2;
    }
    assert_eq!(l.ctx.cpu.regs.eax, acc.wrapping_add(loc2));
    assert_eq!(l.ctx.cpu.regs.ebx, 0x1234);
    assert_eq!(l.ctx.cpu.regs.esi, 0x5678);
    assert_eq!(l.ctx.cpu.regs.ebp, 0x9abc);
    assert_eq!(l.ctx.cpu.regs.esp, sp_hi.wrapping_add(4));
    // Unfolded shadow stack must remain untouched!
    unsafe {
        let base = l.ctx.memory.base_ptr();
        for off in (-32i32..=0).step_by(4) {
            assert_eq!(
                (base.add(sp_hi.wrapping_add(off as u32) as usize) as *const u32).read_unaligned(),
                0xA5A5_A5A5,
                "unfolded shadow stack at {off} overwritten!"
            );
        }
    }
    // 3. Depth-bound refusal (`limit = 0`) with high folded ESP: executes the folded cold
    //    materialization (`emit_transfer`) and writes promoted locals to `[sp_lo - offset]`,
    //    never touching `[sp_hi - offset]`.
    unsafe { *l.m.limit = 0 };
    l.ctx.memory.write::<u32>(sp_lo, DONE);
    l.ctx.memory.write::<u32>(sp_lo - 16, 0);
    l.ctx.memory.write::<u32>(sp_lo - 20, 0);
    l.ctx.cpu.regs.eax = 0x1111_2222;
    l.ctx.cpu.regs.edx = 0x3333_4444;
    l.ctx.cpu.regs.ebx = 0x1234;
    l.ctx.cpu.regs.esi = 0x5678;
    l.ctx.cpu.regs.ebp = 0x9abc;
    l.ctx.cpu.regs.esp = sp_hi;
    let word = unsafe { (l.m.fns[0])(st, mem, CODE) };
    unsafe { *l.m.limit = 500 };
    assert_eq!(
        ((word >> 32) as u32, word as u32),
        (runtime::exit_kind::EXIT_UNWIND, at(1)),
        "expected EXIT_UNWIND to callee on depth-bound refusal"
    );
    // Materialized locals `[ebp - 12]` (`sp_lo - 16`) and `[ebp - 16]` (`sp_lo - 20`) must be
    // written to folded low guest memory while unfolded shadow stays `0xA5A5_A5A5`.
    assert_eq!(l.ctx.memory.read::<u32>(sp_lo - 16), 0x1111_2222);
    assert_eq!(l.ctx.memory.read::<u32>(sp_lo - 20), 0x3333_4444);
    unsafe {
        let base = l.ctx.memory.base_ptr();
        for off in (-32i32..=0).step_by(4) {
            assert_eq!(
                (base.add(sp_hi.wrapping_add(off as u32) as usize) as *const u32).read_unaligned(),
                0xA5A5_A5A5,
                "cold spill overwrote unfolded shadow stack at {off}!"
            );
        }
    }
}

/// How many bytes the callers below ask `PROBE` for.
const SIZE: u32 = DATA + 0x60;

/// `_chkstk` as storm.dll has it (150278a0): touches each page of the EAX bytes it takes off esp, and
/// goes back to its caller by `jmp eax`, with esp below what it was entered with (issue 3465).
const PROBE: Body = |a| {
    let (mut page, mut last) = (a.create_label(), a.create_label());
    a.push(ecx)?;
    a.mov(ecx, esp)?;
    a.add(ecx, 8)?;
    a.set_label(&mut page)?;
    a.cmp(eax, 0x1000)?;
    a.jb(last)?;
    a.sub(ecx, 0x1000)?;
    a.or(dword_ptr(ecx), 0)?;
    a.sub(eax, 0x1000)?;
    a.jmp(page)?;
    a.set_label(&mut last)?;
    a.sub(ecx, eax)?;
    a.or(dword_ptr(ecx), 0)?;
    a.mov(eax, esp)?;
    a.mov(esp, ecx)?;
    a.mov(ecx, dword_ptr(eax))?;
    a.mov(eax, dword_ptr(eax + 4))?;
    a.jmp(eax)
};

/// `tcir_jump` for these tests: the program goes on at `pc`, out of every function in progress.
extern "C-unwind" fn away(_: *mut u8, pc: u32) -> u64 {
    runtime::exit_kind::pack(crate::ir::EXIT_JUMP, pc)
}

/// `funs` linked with their own facts, as tc links them.
fn link_probe(name: &str, funs: &[Body]) -> Option<(Linked, Vec<String>)> {
    let facts = facts_with_regs(&build_regions(funs).1);
    let mut linked = link_alloca(name, funs, facts, &|_| false)?;
    let jump = extern_index("tcir_jump");
    unsafe { *linked.0.m.ptrs[jump] = away as *const () as usize };
    Some(linked)
}

/// Function 0 against the interpreter with stacks of no page, one and several: every call comes back
/// where it was made, none through the runtime.
fn run_probe(l: &mut Linked) {
    for size in [0, 1, 3, 4, 0x64, 0xfff, 0x1000, 0x1004, 0x3210] {
        l.run(DONE, |ctx| ctx.memory.write::<u32>(SIZE, size));
    }
    for name in ["tcir_jump", "tcir_call", "tcir_leave", "tcir_left"] {
        assert_eq!(l.m.extern_calls(name), 0, "{name}");
    }
}

/// A caller with a frame pointer, called itself by one that keeps a value on the stack.
#[test]
fn a_stack_probe_returns_to_its_caller() {
    let _serial = crate::tests_exec::serial();
    let outer: Body = |a| {
        a.push(ebx)?;
        a.push(edx)?;
        a.call(at(1) as u64)?;
        a.pop(edx)?;
        a.add(eax, edx)?;
        a.xor(ebx, eax)?;
        a.mov(dword_ptr(DATA + 0x40), ebx)?;
        a.pop(ebx)?;
        a.ret()
    };
    let caller: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(esi)?;
        a.push(edi)?;
        a.mov(esi, ecx)?;
        a.mov(eax, dword_ptr(SIZE))?;
        a.call(at(2) as u64)?;
        // The new end of the stack, the register the probe gives back, and the caller's own.
        a.mov(dword_ptr(esp), esi)?;
        a.add(ecx, dword_ptr(esp))?;
        a.lea(edi, dword_ptr(eax + ecx * 2))?;
        a.sub(eax, esp)?;
        a.add(eax, edi)?;
        a.lea(esp, dword_ptr(ebp - 8))?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebp)?;
        a.ret()
    };
    let Some((mut l, _)) = link_probe("probe_ebp", &[outer, caller, PROBE]) else {
        return;
    };
    run_probe(&mut l);
}

/// As storm.dll's 150064e7: the return address stays on the stack, for the caller to take off.
#[test]
fn a_jump_back_that_leaves_the_return_address() {
    let _serial = crate::tests_exec::serial();
    let caller: Body = |a| {
        a.push(ebx)?;
        a.call(at(1) as u64)?;
        a.pop(edx)?;
        a.xor(edx, ecx)?;
        a.pop(ebx)?;
        a.ret()
    };
    let stays: Body = |a| {
        a.add(ecx, 5)?;
        a.mov(eax, dword_ptr(esp))?;
        a.jmp(eax)
    };
    let Some((mut l, _)) = link_probe("probe_stays", &[caller, stays]) else {
        return;
    };
    run_probe(&mut l);
}

/// A probe that finds another address where it was called from goes there, and not back.
#[test]
fn a_stack_probe_with_another_return_address() {
    let _serial = crate::tests_exec::serial();
    let caller: Body = |a| {
        a.mov(edx, 1)?;
        a.mov(eax, 0x20)?;
        a.call(at(1) as u64)?;
        a.mov(eax, 0xbad)?;
        a.ret()
    };
    let probe: Body = |a| {
        a.push(ecx)?;
        a.lea(ecx, dword_ptr(esp + 8))?;
        a.sub(ecx, eax)?;
        a.mov(eax, esp)?;
        // Which word this writes isn't known here, so the jump stays one to the return address.
        a.mov(dword_ptr(eax + edx * 4), DATA)?;
        a.mov(esp, ecx)?;
        a.mov(ecx, dword_ptr(eax))?;
        a.mov(eax, dword_ptr(eax + 4))?;
        a.jmp(eax)
    };
    let funs = [caller, probe];
    assert_eq!(facts_with_regs(&build_regions(&funs).1).to_ret.len(), 1);
    let Some((mut l, _)) = link_probe("probe_elsewhere", &funs) else {
        return;
    };
    l.run(DATA, none);
    assert_ne!(l.m.extern_calls("tcir_jump"), 0);
}

/// wasm's one body for every entry: `%entry_ret` is the return address at the function's start only.
#[test]
fn a_stack_probe_entered_in_the_middle() {
    let (_, regions) = build_regions(&[PROBE]);
    let r = &regions[0];
    let by_pc: HashMap<u32, &Region> = [(r.pc, r)].into_iter().collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.bodies = facts_with_regs(&regions);
    plan.wasm = true;
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let text = llvm::module_tc_body(r, &by_pc, &resolve, &plan, &WASM32);
    let lines: Vec<&str> = text.lines().collect();
    let guarded = lines
        .windows(2)
        .any(|w| w[0].ends_with(", %entry_ret") && w[1].contains(" = and i1 %at_start, "));
    assert!(guarded, "{text}");
}

/// H518 helpers: exact shape of `probe.c`'s `cond_alloca` / `cond_jmp_probe` / `cond_sub`.
/// Without the fix, `facts_pops` falsely places `esp` at join block `J`, so `llvm_frame`
/// rewrites `push [ebp+12]` relative to `%esp` and reads `n` bytes below the real argument
/// whenever `n > 0`.
fn run_h518_cond_case(name: &str, funs: &[Body]) {
    let _serial = crate::tests_exec::serial();
    let Some((mut l, _)) = link_probe(name, funs) else {
        panic!("{name}: link_probe failed (missing llvm tools?)");
    };
    for size in [0u32, 0x20, 0x40, 0x1040] {
        l.run(DONE, |ctx| {
            ctx.memory.write::<u32>(SIZE, size);
        });
    }
}

const H518_OUTER: Body = |a| {
    a.push(0x3333_0000)?;
    a.push(dword_ptr(SIZE))?;
    a.call(at(1) as u64)?;
    a.add(esp, 8)?;
    a.ret()
};

const H518_HELPER: Body = |a| {
    a.mov(eax, dword_ptr(esp + 4))?;
    a.add(eax, 10)?;
    a.ret()
};

const H518_CALLER_CALL: Body = |a| {
    let mut j = a.create_label();
    let mut k = a.create_label();
    a.push(ebp)?;
    a.mov(ebp, esp)?;
    a.sub(esp, 8)?;
    a.mov(dword_ptr(ebp - 4), 0)?;
    a.mov(eax, dword_ptr(ebp + 8))?;
    a.test(eax, eax)?;
    a.je(j)?;
    a.call(at(3) as u64)?;
    a.mov(eax, esp)?;
    a.mov(dword_ptr(ebp - 4), eax)?;
    a.mov(dword_ptr(eax + 12), 5)?;
    a.set_label(&mut j)?;
    a.push(dword_ptr(ebp + 12))?;
    a.call(at(2) as u64)?;
    a.add(esp, 4)?;
    a.mov(ecx, dword_ptr(ebp - 4))?;
    a.test(ecx, ecx)?;
    a.je(k)?;
    a.add(eax, dword_ptr(ecx + 12))?;
    a.set_label(&mut k)?;
    a.mov(esp, ebp)?;
    a.pop(ebp)?;
    a.ret()
};

#[test]
fn h518_cond_moved_none_matches_interpreter() {
    let alloca_ret: Body = |a| {
        a.pop(ecx)?;
        a.sub(esp, eax)?;
        a.push(ecx)?;
        a.ret()
    };
    run_h518_cond_case(
        "h518_moved_none",
        &[H518_OUTER, H518_CALLER_CALL, H518_HELPER, alloca_ret],
    );
}

#[test]
fn h518_cond_computed_exit_matches_interpreter() {
    // Form 2: `PROBE` (`jmp eax`-based Storm `_chkstk`, `Sum::Unknown` with computed exit).
    // Without H518, `facts_pops` falsely places `esp` after `call PROBE` via the join at `J`,
    // so `esp + 12` looks like `entry_esp + 4` (arg 0 -> `!alias.scope`), while reloading `esp`
    // from `[ebp - 4]` after an opaque call gives `!noalias` on `[ecx + 12]`, letting LLVM
    // forward `0x1234` past `mov [esp + 12], 5` instead of returning `5`.
    let caller_computed: Body = |a| {
        let mut j = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.mov(dword_ptr(ebp - 4), 0)?;
        a.mov(eax, dword_ptr(ebp + 8))?;
        a.test(eax, eax)?;
        a.je(j)?;
        a.call(at(3) as u64)?;
        a.mov(dword_ptr(ebp - 4), esp)?;
        a.call(at(2) as u64)?;
        a.mov(ecx, dword_ptr(ebp - 4))?;
        a.mov(dword_ptr(ecx + 12), 0x1234)?;
        a.mov(dword_ptr(esp + 12), 5)?;
        a.mov(eax, dword_ptr(ecx + 12))?;
        a.set_label(&mut j)?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    run_h518_cond_case(
        "h518_computed_exit",
        &[H518_OUTER, caller_computed, H518_HELPER, PROBE],
    );
}

#[test]
fn h518_cond_key_moved_matches_interpreter() {
    let caller_inline: Body = |a| {
        let mut j = a.create_label();
        let mut k = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 4), 0)?;
        a.mov(eax, dword_ptr(ebp + 8))?;
        a.test(eax, eax)?;
        a.je(j)?;
        a.sub(esp, eax)?;
        a.mov(eax, esp)?;
        a.mov(dword_ptr(ebp - 4), eax)?;
        a.mov(dword_ptr(eax + 12), 5)?;
        a.set_label(&mut j)?;
        a.push(dword_ptr(ebp + 12))?;
        a.call(at(2) as u64)?;
        a.add(esp, 4)?;
        a.mov(ecx, dword_ptr(ebp - 4))?;
        a.test(ecx, ecx)?;
        a.je(k)?;
        a.add(eax, dword_ptr(ecx + 12))?;
        a.set_label(&mut k)?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    run_h518_cond_case("h518_key_moved", &[H518_OUTER, caller_inline, H518_HELPER]);
}

#[test]
fn h518_cond_pointer_call_keeps_join_and_frame() {
    let _serial = crate::tests_exec::serial();
    let ptr_target: Body = |a| {
        a.mov(eax, 7)?;
        a.ret()
    };
    let caller_ptr: Body = |a| {
        let mut j = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 4), 0x123)?;
        a.mov(eax, dword_ptr(ebp + 8))?;
        a.test(eax, eax)?;
        a.je(j)?;
        a.call(dword_ptr(DATA + 0x20))?;
        a.mov(dword_ptr(ebp - 4), eax)?;
        a.set_label(&mut j)?;
        a.push(dword_ptr(ebp + 12))?;
        a.call(at(2) as u64)?;
        a.add(esp, 4)?;
        a.add(eax, dword_ptr(ebp - 4))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    let (mut ctx, regions) = build_regions(&[H518_OUTER, caller_ptr, H518_HELPER]);
    install_leaf(&mut ctx, at(3), Box::new(ptr_target));
    let ctrl_frames = analyze_frames(&regions, &|_| false);
    assert!(
        ctrl_frames.get(&at(1)).is_some_and(|fr| fr.hides_locals()),
        "ordinary conditional pointer call must keep promoted local slots"
    );
    let bodies = facts_with_regs(&regions);
    let callees: BTreeSet<u32> = [at(3)].into_iter().collect();
    let Some(mut l) = link_regions(
        "h518_ptr_control",
        ctx,
        &regions,
        &callees,
        |pc| pc,
        |p| {
            p.frames = Some(ctrl_frames);
            p.addresses = Addresses::Flat;
            p.bodies = bodies;
        },
    ) else {
        panic!("h518_ptr_control: link_regions failed");
    };
    for flag in [0u32, 1u32] {
        l.run(DONE, |ctx| {
            ctx.memory.write::<u32>(SIZE, flag);
            ctx.memory.write::<u32>(DATA + 0x20, at(3));
        });
    }
}
