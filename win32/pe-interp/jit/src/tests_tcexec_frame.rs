//! Words of a function's own frame that no pointer reaches (facts_frame.rs, llvm_frame.rs;
//! deusex-web issue 3098): what LLVM gets of it, and the cases that must not get it, each run
//! against the interpreter as tc links it.

use crate::facts::frame::{Around, Frame, Touch};
use crate::facts::{self, Options};
use crate::ir::Region;
use crate::llvm::Addresses;
use crate::tests_exec::Asm;
use crate::tests_facts::{Body, STRICT, region};
use crate::tests_tcexec_body::{Linked, at, link_regions, none};
use crate::tests_tcexec_fns::{CODE, DATA, DONE, install_leaf};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::{BTreeMap, BTreeSet};

const LOCALS: u8 = 1;
const ARGS: u8 = 2;

fn frames(regions: &[Region], open: bool) -> BTreeMap<u32, Frame> {
    let opt = Options {
        pops: true,
        ..STRICT
    };
    let facts = facts::analyze(&regions.iter().collect::<Vec<_>>(), opt, &|_| None);
    facts.frames(
        opt,
        &Around {
            open: &|_| open,
            unseen: &|_| false,
            skip: &|_| false,
        },
    )
}

/// The parts of its frame function `k` of `funs` hides.
fn hidden(k: usize, funs: &[Body]) -> u8 {
    let regions: Vec<Region> = (0..).zip(funs).map(|(k, f)| region(at(k), *f)).collect();
    let all = frames(&regions, false);
    let Some(f) = all.get(&at(k as u32)) else {
        return 0;
    };
    let part = |t, bit| if f.hides(t) { bit } else { 0 };
    part(Touch::Slot(-4, 4), LOCALS) | part(Touch::Slot(4, 4), ARGS)
}

/// The functions linked with their frames' facts, and run from function 0.
fn run(name: &str, funs: &[Body]) -> Option<Linked> {
    let _serial = crate::tests_exec::serial();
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
    let set = frames(&regions, false);
    let mut l = link_regions(
        name,
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |plan| {
            plan.frames = Some(set);
            // The form tc gives a PE image's addresses.
            plan.addresses = Addresses::Flat;
        },
    )?;
    l.run(DONE, none);
    Some(l)
}

/// The body for the start of function `k`, optimized.
fn body(l: &Linked, k: usize) -> String {
    let ll = crate::tests_tcexec_ranges::addr::optimized(&l.text[k]).unwrap();
    let from = ll.find(&format!("@tr_{:x}(", at(k as u32))).unwrap();
    let ll = &ll[from..];
    ll[..ll.find("\n}").unwrap()].to_string()
}

/// Calls function 1 with `n`, x, y and a factor.
const CALLER: Body = |a| {
    a.push(0x4040_0000)?;
    a.push(DATA + 0x100)?;
    a.push(DATA)?;
    a.push(4)?;
    a.call(at(1) as u64)?;
    a.add(esp, 16)?;
    a.ret()
};

/// `y[i] *= a`, four at a time, the factor in the argument area and read for each: linpack's
/// loops (daxpy, dscal). Without the facts the store to y may be to the factor, which is loaded
/// again after every one, and nothing is packed.
#[test]
fn a_factor_on_the_stack() {
    let scale: Body = |a| {
        let mut head = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.mov(ecx, dword_ptr(ebp + 8))?;
        a.mov(edx, dword_ptr(ebp + 16))?;
        a.set_label(&mut head)?;
        for k in 0..4 {
            a.movss(xmm0, dword_ptr(ebp + 20))?;
            a.mulss(xmm0, dword_ptr(edx + 4 * k))?;
            a.movss(dword_ptr(edx + 4 * k), xmm0)?;
        }
        a.add(edx, 16)?;
        a.dec(ecx)?;
        a.jnz(head)?;
        a.pop(ebp)?;
        a.ret()
    };
    assert_eq!(hidden(1, &[CALLER, scale]), LOCALS | ARGS);
    let Some(l) = run("frame_factor", &[CALLER, scale]) else {
        return;
    };
    let ll = body(&l, 1);
    assert!(ll.contains("fmul <4 x float>"), "{ll}");
    let factor = ll.lines().filter(|l| l.contains("load float"));
    assert_eq!(factor.count(), 1, "{ll}");
}

/// `[ebp-4]` and `[esp+4]` are told apart: a push in the loop doesn't have the local loaded
/// again, though both are in the function's own scope.
#[test]
fn own_words_are_told_apart() {
    let body: Body = |a| {
        let mut head = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(esi)?;
        a.push(edi)?;
        a.sub(esp, 16)?;
        a.mov(dword_ptr(ebp - 12), edx)?;
        a.mov(ecx, 9)?;
        a.set_label(&mut head)?;
        a.push(eax)?;
        a.add(eax, dword_ptr(ebp - 12))?;
        a.mov(dword_ptr(esp + 4), eax)?;
        a.pop(edi)?;
        a.lea(eax, dword_ptr(eax + edi * 2))?;
        a.dec(ecx)?;
        a.jnz(head)?;
        a.add(esp, 16)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebp)?;
        a.ret()
    };
    assert_eq!(hidden(0, &[body]), LOCALS | ARGS);
    let Some(l) = run("frame_apart", &[body]) else {
        return;
    };
    let ll = self::body(&l, 0);
    // Not even the return address is read: normal return hands back word 0, and every other
    // word was stored here.
    let loads = ll
        .lines()
        .filter(|l| l.contains("!alias.scope") && l.contains(" load "));
    assert_eq!(loads.count(), 0, "{ll}");
}

/// An argument whose address is stored is written through the pointer.
#[test]
fn an_argument_written_through_a_pointer() {
    let body: Body = |a| {
        a.lea(eax, dword_ptr(esp + 4))?;
        a.mov(dword_ptr(DATA + 0x40), eax)?;
        a.mov(ecx, dword_ptr(DATA + 0x40))?;
        a.mov(edx, dword_ptr(esp + 4))?;
        a.add(dword_ptr(ecx), 7)?;
        a.add(edx, dword_ptr(esp + 4))?;
        a.mov(eax, edx)?;
        a.ret()
    };
    assert_eq!(hidden(1, &[CALLER, body]), LOCALS);
    run("frame_exposed", &[CALLER, body]);
}

/// `f(&param)`: the callee writes the parameter, inlined or not.
#[test]
fn a_parameters_address_goes_to_a_callee() {
    let body: Body = |a| {
        a.push(esi)?;
        a.mov(esi, dword_ptr(esp + 8))?;
        a.lea(eax, dword_ptr(esp + 8))?;
        a.push(eax)?;
        a.call(at(2) as u64)?;
        a.add(esp, 4)?;
        a.imul_3(eax, dword_ptr(esp + 8), 5)?;
        a.add(eax, esi)?;
        a.pop(esi)?;
        a.ret()
    };
    let bump: Body = |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(dword_ptr(eax), 3)?;
        a.ret()
    };
    let funs = [CALLER, body, bump];
    assert_eq!(hidden(1, &funs), LOCALS);
    // The callee's own argument, the pointer, is nobody else's.
    assert_eq!(hidden(2, &funs), LOCALS | ARGS);
    run("frame_param", &funs);
}

/// A variable index into the frame may be any word of it: nothing is said of the access, and it
/// changes a word that is read before and after.
#[test]
fn a_variable_index_into_the_frame() {
    let body: Body = |a| {
        a.sub(esp, 16)?;
        a.mov(dword_ptr(esp + 8), edx)?;
        a.and(ecx, 3)?;
        a.mov(eax, dword_ptr(esp + 8))?;
        a.mov(dword_ptr(esp + ecx * 4), 77)?;
        a.add(eax, dword_ptr(esp + 8))?;
        a.add(esp, 16)?;
        a.ret()
    };
    let r = region(CODE, body);
    let f = &frames(std::slice::from_ref(&r), false)[&CODE];
    let any = f
        .accesses(&r, 0)
        .iter()
        .filter(|t| t.2 == Touch::Any)
        .count();
    assert_eq!(any, 1);
    run("frame_index", &[body]);
}

/// The address of an element at a variable index that goes somewhere is one into any part.
#[test]
fn an_elements_address_goes_away() {
    let body: Body = |a| {
        a.sub(esp, 16)?;
        a.mov(dword_ptr(esp + 8), edx)?;
        a.and(ecx, 3)?;
        a.lea(eax, dword_ptr(esp + ecx * 4))?;
        a.mov(dword_ptr(DATA + 0x40), eax)?;
        a.mov(ecx, dword_ptr(DATA + 0x40))?;
        a.mov(eax, dword_ptr(esp + 8))?;
        a.mov(dword_ptr(ecx), 77)?;
        a.add(eax, dword_ptr(esp + 8))?;
        a.add(esp, 16)?;
        a.ret()
    };
    assert_eq!(hidden(0, &[body]), 0);
    run("frame_element", &[body]);
}

/// `scanf("%d", &x)`: a callee writes its caller's local.
#[test]
fn a_callee_writes_a_local_of_its_caller() {
    let body: Body = |a| {
        a.sub(esp, 8)?;
        a.mov(dword_ptr(esp + 4), edx)?;
        a.lea(eax, dword_ptr(esp + 4))?;
        a.push(eax)?;
        a.push(ecx)?;
        a.call(at(1) as u64)?;
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(esp, 8)?;
        a.ret()
    };
    let write: Body = |a| {
        a.mov(ecx, dword_ptr(esp + 8))?;
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(dword_ptr(ecx), eax)?;
        a.ret_1(8)
    };
    let funs = [body, write];
    assert_eq!(hidden(0, &funs), ARGS);
    assert_eq!(hidden(1, &funs), LOCALS | ARGS);
    run("frame_out", &funs);
}

/// A callee whose own frame escapes reads its arguments, the words its caller pushed, through
/// a pointer. The caller's are hidden there, and its pushes stay before the reads also when the
/// callee is inlined: one type or scope for every function's frame would let them pass.
#[test]
fn an_inlined_callee_reads_its_arguments_through_a_pointer() {
    let body: Body = |a| {
        a.sub(esp, 8)?;
        a.mov(dword_ptr(esp + 4), edx)?;
        a.mov(dword_ptr(esp), ecx)?;
        a.call(at(1) as u64)?;
        // The same words again: the second call reads what is stored here.
        a.mov(dword_ptr(esp + 4), ebx)?;
        a.mov(dword_ptr(esp), eax)?;
        a.call(at(1) as u64)?;
        a.add(esp, 8)?;
        a.ret()
    };
    let sum: Body = |a| {
        a.lea(eax, dword_ptr(esp + 4))?;
        a.mov(dword_ptr(DATA + 0x40), eax)?;
        a.mov(ecx, dword_ptr(DATA + 0x40))?;
        a.mov(eax, dword_ptr(ecx))?;
        a.sub(eax, dword_ptr(ecx + 4))?;
        a.mov(dword_ptr(ecx + 4), eax)?;
        a.ret()
    };
    let funs = [body, sum];
    assert_eq!(hidden(0, &funs), LOCALS | ARGS);
    assert_eq!(hidden(1, &funs), LOCALS);
    run("frame_inlined", &funs);
}

/// An object passed by value and built in place: its constructor got its address, or it holds
/// it. The callee does nothing with its argument's address, and yet a pointer reaches it.
#[test]
fn an_object_built_in_the_argument_area() {
    let body: Body = |a| {
        a.push(edx)?;
        a.mov(dword_ptr(DATA + 0x40), esp)?;
        a.push(ecx)?;
        a.call(at(1) as u64)?;
        a.add(esp, 8)?;
        a.ret()
    };
    let callee: Body = |a| {
        a.mov(ecx, dword_ptr(DATA + 0x40))?;
        a.mov(eax, dword_ptr(esp + 8))?;
        a.add(dword_ptr(ecx), 5)?;
        a.add(eax, dword_ptr(esp + 8))?;
        a.ret()
    };
    assert_eq!(hidden(1, &[body, callee]), LOCALS);
    run("frame_object", &[body, callee]);
    // The same by a jump: it leaves the arguments it got to the function it goes on in.
    let jump: Body = |a| a.jmp(at(2) as u64);
    assert_eq!(hidden(2, &[body, jump, callee]), LOCALS);
    run("frame_jumped", &[body, jump, callee]);
    // A local of the caller above what it passes is no argument of the callee.
    let local: Body = |a| {
        a.push(edx)?;
        a.mov(dword_ptr(DATA + 0x40), esp)?;
        a.push(ecx)?;
        a.push(ecx)?;
        a.call(at(1) as u64)?;
        a.add(esp, 12)?;
        a.ret()
    };
    let two: Body = |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(eax, dword_ptr(esp + 8))?;
        a.ret()
    };
    assert_eq!(hidden(1, &[local, two]), LOCALS | ARGS);
}

/// Through a pointer the callee isn't known: any function whose address is somewhere.
#[test]
fn an_object_passed_through_a_pointer() {
    let body: Body = |a| {
        a.push(edx)?;
        a.mov(dword_ptr(DATA + 0x40), esp)?;
        a.call(dword_ptr(DATA + 0x44))?;
        a.add(esp, 4)?;
        a.ret()
    };
    let callee: Body = |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.ret()
    };
    let regions = [region(at(0), body), region(at(1), callee)];
    let args = |open| frames(&regions, open)[&at(1)].hides(Touch::Slot(4, 4));
    assert!(!args(true));
    assert!(args(false));
}

/// A tail call of itself, which LLVM may make a loop: what is an argument to one activation the
/// one before wrote as its own.
#[test]
fn a_function_that_calls_itself() {
    let body: Body = |a| {
        a.and(ecx, 7)?;
        a.push(edx)?;
        a.push(ecx)?;
        a.call(at(1) as u64)?;
        a.add(esp, 8)?;
        a.ret()
    };
    let rec: Body = |a| {
        let mut out = a.create_label();
        a.mov(ecx, dword_ptr(esp + 4))?;
        a.mov(eax, dword_ptr(esp + 8))?;
        a.mov(edx, DATA)?;
        a.add(dword_ptr(edx + ecx * 4), eax)?;
        a.test(ecx, ecx)?;
        a.je(out)?;
        a.dec(ecx)?;
        a.add(eax, dword_ptr(esp + 8))?;
        a.push(eax)?;
        a.push(ecx)?;
        a.call(at(1) as u64)?;
        a.add(esp, 8)?;
        a.set_label(&mut out)?;
        a.ret()
    };
    assert_eq!(hidden(1, &[body, rec]), LOCALS | ARGS);
    run("frame_recursive", &[body, rec]);
}

/// A function that links an exception handler, or an address got back by subtracting twice.
#[test]
fn frames_left_alone() {
    let seh: Body = |a| {
        a.push(ecx)?;
        a.push(dword_ptr(0).fs())?;
        a.mov(dword_ptr(0).fs(), esp)?;
        a.mov(eax, dword_ptr(esp + 12))?;
        a.pop(dword_ptr(0).fs())?;
        a.pop(ecx)?;
        a.ret()
    };
    assert_eq!(hidden(0, &[seh]), 0);
    let twice: Body = |a| {
        a.xor(eax, eax)?;
        a.sub(eax, esp)?;
        a.neg(eax)?;
        a.mov(dword_ptr(DATA), eax)?;
        a.mov(eax, dword_ptr(esp + 4))?;
        a.ret()
    };
    assert_eq!(hidden(0, &[twice]), 0);
}
