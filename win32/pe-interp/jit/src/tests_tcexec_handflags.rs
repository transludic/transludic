//! The flags word at a call or jump between bodies (llvm_body.rs `hand_flags`): a part of a
//! split function always gets the flags of who enters it, and nobody finds the direction flag
//! that such a jump left in the state. Compared with the interpreter (deusex-web issue 3023).

use crate::ir::S_FLAGS;
use crate::tests_exec::Asm;
use crate::tests_tcexec_body::{Linked, at, link_regions, none};
use crate::tests_tcexec_chunks::{blocks_of, lower};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, Hooks, assemble, b, check_bodies, fun, install_leaf,
};
use iced_x86::Mnemonic::{Cld, Std};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::{BTreeSet, HashMap};

/// Where a pointer to a function is.
const POINTER: u32 = DATA + 0x40;

/// Function k of `funs` at `at(k)`, those with a number as two parts, the first of so many
/// blocks, and `rust` more that stayed in Rust mode, with tc's marks: every part returns its
/// flags (and function 0, whose flags are compared at the end), those that write the direction
/// flag are known, and no function reads the flags it is entered with. The parts' texts are
/// where the function would be, in order.
fn link(name: &str, funs: Vec<(Asm, Option<usize>)>, rust: Vec<Asm>) -> Option<Linked> {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let n = funs.len() as u32;
    let (mut regions, mut owner) = (Vec::new(), HashMap::new());
    let (mut parts, mut direction) = (BTreeSet::new(), BTreeSet::new());
    for (k, (body, first)) in (0..).zip(&funs) {
        let code = assemble(body, at(k), name);
        ctx.memory.bytes[at(k) as usize..][..code.len()].copy_from_slice(&code);
        let blocks = blocks_of(&code, at(k));
        let cut: Vec<usize> = first.iter().copied().collect();
        for (r, starts) in lower(at(k), &blocks, &cut) {
            let own = |b: &&(u32, Vec<iced_x86::Instruction>)| starts.contains(&b.0);
            let mut code = blocks.iter().filter(own).flat_map(|b| &b.1);
            if code.any(|i| matches!(i.mnemonic(), Cld | Std)) {
                direction.insert(r.pc);
            }
            if first.is_some() {
                parts.insert(r.pc);
            }
            owner.extend(starts.into_iter().map(|b| (b, r.pc)));
            regions.push(r);
        }
    }
    let mut callees = BTreeSet::new();
    for (k, f) in (n..).zip(rust) {
        install_leaf(&mut ctx, at(k), f);
        callees.insert(at(k));
    }
    let owner = |pc| owner.get(&pc).copied().unwrap_or(pc);
    link_regions(name, ctx, &regions, &callees, owner, |plan| {
        parts.insert(CODE);
        plan.return_flags(&parts | &direction);
        plan.read_flags(BTreeSet::new());
        plan.direction = direction;
    })
}

/// The stores into the flags word in a module.
fn stores(text: &str) -> usize {
    let to = format!(", i64 {S_FLAGS}");
    let lines: Vec<&str> = text.lines().collect();
    (lines.windows(2))
        .filter(|w| w[0].ends_with(&to) && w[1].starts_with("  store "))
        .count()
}

/// The carry goes from the caller into the first part, from that into the second, and from
/// that one's return back to the caller. No fact says that any of them reads flags.
#[test]
fn parts_get_the_flags_they_are_entered_with() {
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        a.add(eax, ecx)?;
        a.call(at(1) as u64)?;
        a.adc(ebx, 7)?;
        a.ret()
    });
    let split = b(|a| {
        let mut on = a.create_label();
        a.adc(edx, ebp)?;
        a.cmp(edx, eax)?;
        a.jmp(on)?;
        a.set_label(&mut on)?;
        a.sbb(edi, 5)?;
        a.rol(edx, 3)?;
        a.ret()
    });
    let funs = vec![(caller, None), (split, Some(1))];
    let Some(mut l) = link("flags_into_parts", funs, vec![]) else {
        return;
    };
    l.run(DONE, none);
}

/// Part one ends with the direction flag set, and that is in the state when the second starts,
/// clears it and calls: a function in Rust mode through a pointer, and one that makes such a
/// call itself, by a call and by a jump. Code the runtime runs must find the flag clear, and
/// the last function, which never writes it, pays nothing for that.
#[test]
fn the_direction_flag_is_clear_at_calls() {
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        a.call(at(1) as u64)?;
        a.add(eax, esi)?;
        a.ret()
    });
    let split = b(|a| {
        let mut on = a.create_label();
        a.std()?;
        a.movsb()?;
        a.jmp(on)?;
        a.set_label(&mut on)?;
        a.movsb()?;
        a.cld()?;
        a.call(dword_ptr(POINTER))?;
        a.call(at(2) as u64)?;
        a.jmp(at(2) as u64)
    });
    let calls_on = b(|a| {
        a.push(ecx)?;
        a.call(dword_ptr(POINTER))?;
        a.pop(ecx)?;
        a.ret()
    });
    let copies = b(|a| {
        a.movsb()?;
        a.movsw()?;
        a.ret()
    });
    let funs = vec![(caller, None), (split, Some(1)), (calls_on, None)];
    let Some(mut l) = link("direction_at_calls", funs, vec![copies]) else {
        return;
    };
    assert!(stores(&l.text[2]) != 0, "{}", l.text[2]);
    assert_eq!(stores(&l.text[3]), 0, "{}", l.text[3]);
    l.run(DONE, |ctx| ctx.memory.write::<u32>(POINTER, at(3)));
}

/// A function that reads the flags it is entered with gets its caller's: by a call, from every
/// level of a recursion and by a jump. Here, and as wasm (tcexec_wasm.sh with this test's name).
#[test]
fn a_body_gets_the_flags_it_reads() {
    let calls = b(|a| {
        a.cmp(ecx, 3)?;
        a.call(at(1) as u64)?;
        a.mov(dword_ptr(edi), eax)?;
        a.ret()
    });
    let borrow = b(|a| {
        a.sbb(eax, eax)?;
        a.ret()
    });
    let starts = b(|a| {
        a.mov(eax, 3)?;
        a.cmp(ecx, 3)?;
        a.call(at(3) as u64)?;
        a.mov(dword_ptr(edi), edx)?;
        a.ret()
    });
    let recurses = b(|a| {
        let mut done = a.create_label();
        a.adc(edx, 0x10)?;
        a.and(eax, 3)?;
        a.jz(done)?;
        a.sub(eax, 1)?;
        a.cmp(eax, 2)?;
        a.call(at(3) as u64)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let jumps = b(|a| {
        a.cmp(ecx, 3)?;
        a.jmp(at(1) as u64)
    });
    let cases = [
        ("a call", calls),
        ("the borrow it is entered with", borrow),
        ("a recursion from outside", starts),
        ("a recursion", recurses),
        ("a jump", jumps),
    ];
    let cases = cases.map(|(name, body)| fun(name, body, Vec::new()));
    let reads = [at(1), at(3)];
    check_bodies("flags_into_bodies", &cases, &reads, 16, &Hooks::none());
}
