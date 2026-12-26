//! The vector registers where compiled code leaves for the interpreter and the function goes on
//! (facts_lanes.rs). A step's instruction (deusex-web issue 3422) can be a call, and the function
//! goes on after it as if entered there. So a function with one reads and may change every word: its
//! callers hand over what they hold and take back what they get, whatever its own code names.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use iced_x86::Mnemonic;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::facts::frame::Around;
use crate::facts::lanes::{self, EVERY, Func};
use crate::facts::{self, Callers};
use crate::ir::{self, Region};
use crate::tests_exec::Asm;
use crate::tests_tcexec_body::{Linked, at, link_regions};
use crate::tests_tcexec_fns::{CODE, assemble, b, blocks_of, check_linked_rest, install_leaf};
use crate::{front, llvm};

/// What the middle function leaves to the interpreter.
enum Left {
    /// Its instructions of this mnemonic, a step each.
    Stepped(Mnemonic),
}

/// `body` at `pc`, with its instructions of mnemonic `stepped` left to the interpreter.
fn install_stepped(ctx: &mut Context, pc: u32, body: &Asm, stepped: Mnemonic) -> Region {
    let code = assemble(body, pc, "stepvec");
    ctx.memory.bytes[pc as usize..][..code.len()].copy_from_slice(&code);
    let steps: Vec<_> = (blocks_of(&code, pc, &[]).iter().flat_map(|b| &b.1))
        .filter(|i| i.mnemonic() == stepped)
        .copied()
        .collect();
    assert!(!steps.is_empty() && steps.iter().all(runtime::interp_api::can_step));
    // As tc's discovery leaves them: a block ends at each step.
    let ends: Vec<u32> = steps.iter().map(|i| i.next_ip32()).collect();
    let blocks = blocks_of(&code, pc, &ends);
    let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let steps: HashSet<u32> = steps.iter().map(|i| i.ip32()).collect();
    let r = front::tcfn::lower(&front::tcfn::form_steps(pc, &refs, steps).unwrap()).0;
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    r
}

/// A caller at `at(0)`, a function at `at(1)` with what `left` says left to the interpreter, and
/// one at `at(2)`: lowered, with the words' facts. Code outside calls the first.
fn regions(bodies: [Asm; 3], left: &Left) -> (Context, Vec<Region>, BTreeMap<u32, Func>) {
    // What a step calls runs in the interpreter.
    let called = [(at(2), runtime::interp_api::dropped as runtime::FuncFn)];
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(&called),
    );
    let [caller, middle, last] = bodies;
    let regions = vec![
        install_leaf(&mut ctx, at(0), caller),
        match left {
            Left::Stepped(was) => install_stepped(&mut ctx, at(1), &middle, *was),
        },
        install_leaf(&mut ctx, at(2), last),
    ];
    let refs: Vec<&Region> = regions.iter().collect();
    let facts = facts::analyze(&refs, crate::tests_facts::STRICT, &|_| None);
    let callers = Callers {
        open: &|_| false,
        direct: &BTreeSet::from([CODE]),
        indirect: 0,
        whole: &|_| None,
    };
    let lanes = lanes::analyze(&refs, &facts, &callers);
    (ctx, regions, lanes)
}

/// The three functions compiled and linked, against the interpreter.
fn check(name: &str, bodies: [Asm; 3], left: Left) {
    let _serial = crate::tests_exec::serial();
    let (ctx, regions, lanes) = regions(bodies, &left);
    let words = lanes.into_iter().map(|(pc, f)| (pc, f.words)).collect();
    let set = |plan: &mut llvm::Indirect<'_>| plan.words = Some(words);
    run(name, ctx, &regions, set);
}

/// The same with the stack slots a function keeps to itself in host registers.
fn check_frames(name: &str, bodies: [Asm; 3], left: Left) {
    let _serial = crate::tests_exec::serial();
    let (ctx, regions, _) = regions(bodies, &left);
    let refs: Vec<&Region> = regions.iter().collect();
    let opt = facts::Options {
        pops: true,
        ..crate::tests_facts::STRICT
    };
    let around = Around {
        open: &|_| false,
        unseen: &|_| false,
        skip: &|_| false,
    };
    let frames = facts::analyze(&refs, opt, &|_| None).frames(opt, &around);
    let set = |plan: &mut llvm::Indirect<'_>| {
        plan.frames = Some(frames);
        plan.addresses = llvm::Addresses::Flat;
    };
    run(name, ctx, &regions, set);
}

fn run<'a>(
    name: &str,
    ctx: Context,
    regions: &'a [Region],
    set: impl FnOnce(&mut llvm::Indirect<'a>),
) {
    let l = link_regions(name, ctx, regions, &BTreeSet::new(), |pc| pc, set);
    let Some(Linked { mut ctx, m, .. }) = l else {
        return;
    };
    check_linked_rest(&mut ctx, &m, CODE, |ctx| {
        for (k, x) in ctx.cpu64.xmm.iter_mut().enumerate() {
            *x = 0x7654_3210_fedc_ba98_8796_a5b4_c3d2_e1f0 >> k ^ (k as u128) << 64;
        }
    });
    let leave = crate::tests_tcexec_fns::EXTERNS
        .iter()
        .position(|x| x.0 == "tcir_leave")
        .unwrap();
    assert_eq!(unsafe { *m.calls[leave] }, 1, "{name}: left");
}

fn ret() -> Asm {
    b(|a| a.ret())
}

/// The caller's xmm0 is read by the function's code after its step.
#[test]
fn a_word_read_after_a_step() {
    let caller = b(|a| {
        a.movss(xmm0, dword_ptr(esi))?;
        a.call(at(1) as u64)?;
        a.movss(xmm0, dword_ptr(esi + 4))?;
        a.ret()
    });
    let middle = b(|a| {
        a.inc(ebx)?;
        a.movss(dword_ptr(edi), xmm0)?;
        a.ret()
    });
    check(
        "stepvec_after",
        [caller, middle, ret()],
        Left::Stepped(Mnemonic::Inc),
    );
}

/// The caller's xmm0 is read by what the stepped instruction calls.
#[test]
fn a_word_read_in_a_step() {
    let caller = b(|a| {
        a.movss(xmm0, dword_ptr(esi))?;
        a.call(at(1) as u64)?;
        a.movss(xmm0, dword_ptr(esi + 4))?;
        a.ret()
    });
    let middle = b(|a| {
        a.call(at(2) as u64)?;
        a.ret()
    });
    let last = b(|a| {
        a.movss(dword_ptr(edi), xmm0)?;
        a.ret()
    });
    check(
        "stepvec_in",
        [caller, middle, last],
        Left::Stepped(Mnemonic::Call),
    );
}

/// What the stepped instruction calls changes xmm1, which the caller has set before and reads
/// after.
#[test]
fn a_word_written_in_a_step() {
    let caller = b(|a| {
        a.movss(xmm1, dword_ptr(esi))?;
        a.call(at(1) as u64)?;
        a.movss(dword_ptr(edi), xmm1)?;
        a.ret()
    });
    let middle = b(|a| {
        a.call(at(2) as u64)?;
        a.ret()
    });
    let last = b(|a| {
        a.movss(xmm1, dword_ptr(esi + 4))?;
        a.ret()
    });
    check(
        "stepvec_written",
        [caller, middle, last],
        Left::Stepped(Mnemonic::Call),
    );
}

/// The function returns by a way that changes xmm1 and, through its step, by one that doesn't:
/// the caller's xmm1 comes back by the second.
#[test]
fn a_word_left_alone_after_a_step() {
    let caller = b(|a| {
        a.movss(xmm1, dword_ptr(esi))?;
        a.xor(eax, eax)?;
        a.call(at(1) as u64)?;
        a.movss(dword_ptr(edi), xmm1)?;
        a.ret()
    });
    let middle = b(|a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.je(l)?;
        a.movaps(xmm1, xmmword_ptr(esi + 16))?;
        a.ret()?;
        a.set_label(&mut l)?;
        a.inc(ebx)?;
        a.ret()
    });
    check(
        "stepvec_left",
        [caller, middle, ret()],
        Left::Stepped(Mnemonic::Inc),
    );
}

/// Within one function: what it holds over a step, and what the step changes of that.
#[test]
fn words_of_the_function_with_the_step() {
    let caller = || {
        b(|a| {
            a.call(at(1) as u64)?;
            a.ret()
        })
    };
    let middle = b(|a| {
        a.movss(xmm1, dword_ptr(esi))?;
        a.movss(xmm2, dword_ptr(esi + 4))?;
        a.inc(ebx)?;
        a.movss(dword_ptr(edi), xmm1)?;
        a.movss(dword_ptr(edi + 4), xmm2)?;
        a.ret()
    });
    check(
        "stepvec_held",
        [caller(), middle, ret()],
        Left::Stepped(Mnemonic::Inc),
    );
    let middle = b(|a| {
        a.movss(xmm1, dword_ptr(esi))?;
        a.movss(xmm2, dword_ptr(esi + 4))?;
        a.call(at(2) as u64)?;
        a.movss(dword_ptr(edi), xmm1)?;
        a.movss(dword_ptr(edi + 4), xmm2)?;
        a.ret()
    });
    let last = b(|a| {
        a.addss(xmm1, xmm2)?;
        a.ret()
    });
    check(
        "stepvec_held_call",
        [caller(), middle, last],
        Left::Stepped(Mnemonic::Call),
    );
}

/// An argument read by the function after a step. The caller changes it in place, so that it is
/// worth a host register there. This only guards what holds without the rule in facts_lanes.rs:
/// of a function with a step, no argument is known to be unread (facts.rs gives it
/// `Own::default()`).
#[test]
fn an_argument_read_after_a_step() {
    let caller = b(|a| {
        a.push(edx)?;
        a.add(dword_ptr(esp), 5)?;
        a.call(at(1) as u64)?;
        a.pop(ecx)?;
        a.mov(dword_ptr(edi + 4), ecx)?;
        a.ret()
    });
    let middle = b(|a| {
        a.inc(ebx)?;
        a.mov(eax, dword_ptr(esp + 4))?;
        a.mov(dword_ptr(edi), eax)?;
        a.ret()
    });
    let left = Left::Stepped(Mnemonic::Inc);
    check_frames("stepvec_arg", [caller, middle, ret()], left);
}

/// A step reads and may change every word and always writes none. A breakpoint, which leaves as a
/// step does and doesn't come back, does neither.
#[test]
fn a_step_is_every_word() {
    let inc = b(|a| {
        a.inc(ebx)?;
        a.ret()
    });
    let left = Left::Stepped(Mnemonic::Inc);
    let f = &regions([ret(), inc, ret()], &left).2[&at(1)];
    assert_eq!((f.reads, f.may, f.must), (EVERY, EVERY, 0));
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let r = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut l = a.create_label();
            a.test(eax, eax)?;
            a.je(l)?;
            a.int3()?;
            a.set_label(&mut l)?;
            a.ret()
        }),
    );
    let facts = facts::analyze(&[&r], crate::tests_facts::STRICT, &|_| None);
    let callers = Callers {
        open: &|_| false,
        direct: &BTreeSet::new(),
        indirect: 0,
        whole: &|_| None,
    };
    let f = &lanes::analyze(&[&r], &facts, &callers)[&CODE];
    assert_eq!((f.reads, f.may), (0, 0));
}
