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

/// Extract the body text of `define ... @<sym>(` up to its closing `}`.
fn fn_body<'a>(ll: &'a str, sym: &str) -> &'a str {
    let pat = format!("@{sym}(");
    let def = ll
        .lines()
        .scan(0usize, |off, line| {
            let start = *off;
            *off += line.len() + 1;
            Some((start, line))
        })
        .find(|(_, line)| line.starts_with("define ") && line.contains(&pat))
        .unwrap_or_else(|| panic!("missing definition of @{sym} in:\n{ll}"))
        .0;
    let rest = &ll[def..];
    let end = rest.find("\n}").map_or(rest.len(), |i| i + 2);
    &rest[..end]
}

/// Extract block `b<bi>:` from a function's LLVM IR up to the next block label or closing `}`.
fn block_ir(fn_ll: &str, bi: usize) -> &str {
    let hdr = format!("\nb{bi}:\n");
    let start = fn_ll
        .find(&hdr)
        .unwrap_or_else(|| panic!("missing block b{bi} in:\n{fn_ll}"))
        + hdr.len();
    let rest = &fn_ll[start..];
    let mut end = rest.len();
    let mut off = 0;
    for line in rest.lines() {
        if line == "}" || (!line.starts_with(' ') && line.ends_with(':')) {
            end = off;
            break;
        }
        off += line.len() + 1;
    }
    &rest[..end]
}

/// Trace every guest-memory `load` (`!tbaa !4`) in `ir` back through `getelementptr`, `zext`,
/// `add`, and `sub` definitions to its root SSA operand(s) (excluding `%mem`) and constant offsets.
fn trace_load_roots(ir: &str) -> Vec<(String, BTreeSet<String>, Vec<i64>)> {
    let ssa_tokens = |s: &str| -> Vec<String> {
        let mut out = Vec::new();
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let start = i;
                i += 1;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.' | b'-'))
                {
                    i += 1;
                }
                let tok = &s[start..i];
                if !tok.starts_with("%mem") {
                    out.push(tok.to_string());
                }
            } else {
                i += 1;
            }
        }
        out
    };
    let const_offset = |rhs: &str| -> Option<i64> {
        if let Some(rest) = rhs.strip_prefix("add ") {
            let last = rest.rsplit(',').next()?.trim();
            return last.split_whitespace().next()?.parse::<i64>().ok();
        }
        if let Some(rest) = rhs.strip_prefix("sub ") {
            let last = rest.rsplit(',').next()?.trim();
            return last
                .split_whitespace()
                .next()?
                .parse::<i64>()
                .ok()
                .map(|n| -n);
        }
        if rhs.starts_with("getelementptr ") {
            let last = rhs.rsplit(',').next()?.trim();
            if let Some(num) = last
                .strip_prefix("i64 ")
                .or_else(|| last.strip_prefix("i32 "))
            {
                return num.split_whitespace().next()?.parse::<i64>().ok();
            }
        }
        None
    };

    let mut defs: BTreeMap<String, (Vec<String>, Option<i64>)> = BTreeMap::new();
    for line in ir.lines() {
        let trimmed = line.trim();
        let Some((lhs, rhs)) = trimmed.split_once(" = ") else {
            continue;
        };
        if !lhs.starts_with('%') {
            continue;
        }
        if rhs.starts_with("getelementptr ")
            || rhs.starts_with("zext ")
            || rhs.starts_with("add ")
            || rhs.starts_with("sub ")
        {
            defs.insert(lhs.to_string(), (ssa_tokens(rhs), const_offset(rhs)));
        }
    }

    let mut out = Vec::new();
    for line in ir.lines() {
        let trimmed = line.trim();
        if !trimmed.contains("= load ") || !trimmed.contains("!tbaa !4") {
            continue;
        }
        let Some((_, after_ptr)) = trimmed.split_once("ptr %") else {
            continue;
        };
        let ptr_name: String = format!(
            "%{}",
            after_ptr
                .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
                .next()
                .unwrap_or("")
        );
        let mut roots = BTreeSet::new();
        let mut offsets = Vec::new();
        let mut seen = BTreeSet::new();
        let mut work = vec![ptr_name];
        while let Some(cur) = work.pop() {
            if !seen.insert(cur.clone()) {
                continue;
            }
            if let Some((deps, off)) = defs.get(&cur) {
                if let Some(c) = off {
                    offsets.push(*c);
                }
                for d in deps {
                    work.push(d.clone());
                }
            } else if !cur.starts_with("%mem") {
                let norm = if cur == "%ez6" {
                    "%esp".to_string()
                } else if let Some(stem) = cur.strip_suffix('z')
                    && stem.starts_with("%b")
                    && stem.contains("_p")
                {
                    stem.to_string()
                } else {
                    cur
                };
                roots.insert(norm);
            }
        }
        out.push((trimmed.to_string(), roots, offsets));
    }
    out
}

/// Emit register-form LLVM IR for `regions` under an arbitrary target `row` (e.g. `WASM32`).
fn emit_row_ir<'a>(
    regions: &'a [Region],
    row: &'static crate::calls::Row,
    set: impl FnOnce(&mut crate::llvm::Indirect<'a>),
) -> Vec<String> {
    let by_pc: std::collections::HashMap<u32, &Region> =
        regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = crate::llvm::Indirect::new(regions, &[], |_| true);
    plan.registers = Some(row);
    set(&mut plan);
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    regions
        .iter()
        .map(|r| {
            crate::llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                .1
                .expect("register-form IR")
        })
        .collect()
}

/// H510 (issue 3467): exact `junkshapes.c` `s3467` shape — a block reached normally with
/// `ebx = lea [esp+8]` and entered in the middle with `ebx = DATA` must not rewrite `[ebx]` to
/// `[esp+8]` in either the register-form middle body (`@tm_`) or a `!mid_apart` unsplit shared
/// `@tr_` body (`WASM32` / `X86_64_SHARED`), while the primary register-form body (`@tr_`) keeps
/// its frame facts.
#[test]
fn h510_s3467_middle_entry_non_esp_alias() {
    let _serial = crate::tests_exec::serial();
    let f: Body = |a| {
        let mut mid = a.create_label();
        let mut alt = a.create_label();
        a.push(ebx)?;
        a.mov(edx, dword_ptr(esp + 8))?;
        a.sub(esp, 16)?;
        a.mov(dword_ptr(esp + 8), 0x5151)?;
        a.lea(ebx, dword_ptr(esp + 8))?;
        a.test(edx, edx)?;
        a.jne(alt)?;
        a.set_label(&mut mid)?;
        a.mov(eax, dword_ptr(ebx))?;
        a.add(eax, 3)?;
        a.add(esp, 16)?;
        a.pop(ebx)?;
        a.ret()?;
        a.set_label(&mut alt)?;
        a.mov(ebx, DATA)?;
        a.mov(edx, dword_ptr(DATA + 4))?;
        a.jmp(edx)
    };
    let make_ctx = || {
        Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        )
    };
    let mut ctx = make_ctx();
    let r = install_leaf(&mut ctx, at(0), Box::new(f));
    assert!(r.blocks.len() >= 2);
    let mid_pc = r.blocks[1].pc;
    let set = frames(std::slice::from_ref(&r), false);
    assert!(set.contains_key(&at(0)));

    // 1. Register-form (`@tr_` primary + `@tm_` middle body).
    let mut l = link_regions(
        "h510_s3467_reg",
        ctx,
        std::slice::from_ref(&r),
        &BTreeSet::new(),
        |pc| pc,
        |p| {
            p.frames = Some(set.clone());
            p.addresses = Addresses::Flat;
        },
    )
    .expect("llvm toolchain required");
    let prim_ll = body(&l, 0);
    assert!(
        prim_ll.contains("!alias.scope"),
        "primary body @tr_ should keep frame alias scope:\n{prim_ll}"
    );
    // Ordinary path (arg = 0): reads [esp+8] = 0x5151 -> 0x5154.
    assert!(!crate::tests_tcexec_fns::check_linked_call(
        &mut l.ctx,
        &l.m,
        CODE,
        DONE,
        |c| {
            let cur_sp = c.cpu.regs.esp;
            c.memory.write::<u32>(cur_sp + 4, 0);
            c.memory.write::<u32>(DATA, 0x0bad_f00d);
            c.memory.write::<u32>(DATA + 4, mid_pc);
        }
    ));
    assert_eq!(l.ctx.cpu.regs.eax, 0x5154);
    // Middle entry at `mid_pc` with `ebx = DATA`: must read 0x0badf00d -> 0x0badf010.
    assert!(!crate::tests_tcexec_fns::check_linked_call(
        &mut l.ctx,
        &l.m,
        mid_pc,
        DONE,
        |c| {
            c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(20);
            let cur_sp = c.cpu.regs.esp;
            c.memory.write::<u32>(cur_sp + 8, 0x5151);
            c.memory.write::<u32>(cur_sp + 16, 0xdead_beef);
            c.memory.write::<u32>(cur_sp + 20, DONE);
            c.memory.write::<u32>(DATA, 0x0bad_f00d);
            c.cpu.regs.ebx = DATA;
        }
    ));
    assert_eq!(l.ctx.cpu.regs.eax, 0x0bad_f010);

    // 2. Real unsplit shared `@tr_` body on `WASM32` IR and `X86_64_SHARED` execution.
    //    Use an argument-only `s3467` shape (no local stores -> `will_promote == false`, no loop
    //    -> `worth_wasm_split == false`) so `!mid_apart` emits a single shared `@tr_` with NO
    //    `@tm_`, exercising `MidFrame` directly inside the shared wasm body.
    let f_shared: Body = |a| {
        let mut mid = a.create_label();
        let mut alt = a.create_label();
        a.mov(edx, dword_ptr(esp + 4))?;
        a.lea(ebx, dword_ptr(esp + 8))?;
        a.test(edx, edx)?;
        a.jne(alt)?;
        a.set_label(&mut mid)?;
        a.mov(eax, dword_ptr(ebx))?;
        a.add(eax, 3)?;
        a.ret()?;
        a.set_label(&mut alt)?;
        a.mov(ebx, DATA)?;
        a.mov(edx, dword_ptr(DATA + 4))?;
        a.jmp(edx)
    };
    let mut ctx2 = make_ctx();
    let r2 = install_leaf(&mut ctx2, at(0), Box::new(f_shared));
    assert!(r2.blocks.len() >= 2);
    let mid2_pc = r2.blocks[1].pc;
    let set2 = frames(std::slice::from_ref(&r2), false);
    assert!(set2.contains_key(&at(0)));
    let wasm_ll = emit_row_ir(std::slice::from_ref(&r2), &crate::calls::WASM32, |p| {
        p.frames = Some(set2.clone());
        p.addresses = Addresses::Flat;
    });
    assert!(
        !wasm_ll[0].contains(&format!("@tm_{:x}(", at(0))),
        "unpromoted non-loop s3467 must stay a single unsplit shared @tr_ on WASM32:\n{}",
        wasm_ll[0]
    );
    let wasm_tr = fn_body(&wasm_ll[0], &format!("tr_{:x}", at(0)));
    let wasm_b1 = block_ir(wasm_tr, 1);
    let wasm_loads = trace_load_roots(wasm_b1);
    assert!(
        wasm_loads
            .iter()
            .any(|(_, roots, _)| roots.contains("%b1_p3") && !roots.contains("%b1_p6")),
        "unsplit WASM32 @tr_ b1 must load via ebx (%b1_p3), not esp:\n{wasm_b1}\nloads={wasm_loads:?}"
    );

    // 3. Execute the real unsplit shared `@tr_` form natively via `X86_64_SHARED`.
    if cfg!(target_arch = "x86_64") {
        let mut ls = link_regions(
            "h510_s3467_shared",
            ctx2,
            &[r2],
            &BTreeSet::new(),
            |pc| pc,
            |p| {
                p.registers = Some(&crate::calls::X86_64_SHARED);
                p.frames = Some(set2);
                p.addresses = Addresses::Flat;
            },
        )
        .expect("llvm toolchain required");
        assert!(
            !ls.text[0].contains(&format!("@tm_{:x}(", at(0))),
            "unpromoted non-loop s3467 must stay unsplit under X86_64_SHARED:\n{}",
            ls.text[0]
        );
        assert!(!crate::tests_tcexec_fns::check_linked_call(
            &mut ls.ctx,
            &ls.m,
            CODE,
            DONE,
            |c| {
                let cur_sp = c.cpu.regs.esp;
                c.memory.write::<u32>(cur_sp + 4, 0);
                c.memory.write::<u32>(cur_sp + 8, 0x5151);
                c.memory.write::<u32>(DATA, 0x0bad_f00d);
                c.memory.write::<u32>(DATA + 4, mid2_pc);
            }
        ));
        assert_eq!(ls.ctx.cpu.regs.eax, 0x5154);
        assert!(!crate::tests_tcexec_fns::check_linked_call(
            &mut ls.ctx,
            &ls.m,
            mid2_pc,
            DONE,
            |c| {
                let cur_sp = c.cpu.regs.esp;
                c.memory.write::<u32>(cur_sp, DONE);
                c.memory.write::<u32>(cur_sp + 8, 0x5151);
                c.memory.write::<u32>(DATA, 0x0bad_f00d);
                c.cpu.regs.ebx = DATA;
            }
        ));
        assert_eq!(ls.ctx.cpu.regs.eax, 0x0bad_f010);
    }
}

/// H524 + H525 + H548: a `!mid_apart` function (`WASM32` / `X86_64_SHARED`) with promoted locals
/// (`will_promote == true`) splits into `@tr_` (full frame facts on the start path, `%fslot_`,
/// `!alias.scope`/`!noalias`, `%esp` slot root) and `internal @tm_` (sound `MidFrame`, no alias
/// marks, `mid_start: false` dropping dead `b0`), and omits `internal @tm_` when `links.narrow`
/// keeps no middle entries. An argument-only loop without promoted locals (`will_promote == false`)
/// stays unsplit in `@tr_` without false alias marks and executes soundly from both start and
/// aliasing middle entry.
#[test]
fn h524_wasm_promoted_split_and_unsplit_loop() {
    let _serial = crate::tests_exec::serial();
    let make_ctx = || {
        Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        )
    };

    // 1. Promoted-locals split (`push ebp; push ebx`): `will_promote == true`.
    let callee: Body = |a| {
        let mut lp = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.mov(edx, dword_ptr(ebp + 8))?;
        a.mov(ecx, dword_ptr(ebp + 12))?;
        a.lea(esi, dword_ptr(ebp + 16))?;
        a.set_label(&mut lp)?;
        a.mov(eax, dword_ptr(esi))?;
        a.add(dword_ptr(edx), eax)?;
        a.add(edx, 4)?;
        a.dec(ecx)?;
        a.jnz(lp)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    };
    let caller: Body = |a| {
        a.push(7)?;
        a.push(4)?;
        a.push(DATA + 0x100)?;
        a.call(at(0) as u64)?;
        a.add(esp, 12)?;
        a.ret()
    };
    let mut ctx = make_ctx();
    let r0 = install_leaf(&mut ctx, at(0), Box::new(callee));
    let r1 = install_leaf(&mut ctx, at(1), Box::new(caller));
    let regions = [r0, r1];
    assert!(regions[0].blocks.len() >= 2);
    let lp_pc = regions[0].blocks[1].pc;
    let set = frames(&regions, false);
    assert!(set.contains_key(&at(0)));

    // 1a. WASM32 IR: splits into `@tr_` (`%fslot_`, `!alias.scope`/`!noalias`, `%esp` slot root)
    //     and `internal @tm_` (`mid_start: false`, no alias marks, `%b1_p4` root).
    let wasm_ll = emit_row_ir(&regions, &crate::calls::WASM32, |p| {
        p.frames = Some(set.clone());
        p.addresses = Addresses::Flat;
    });
    assert!(
        wasm_ll[0].contains("%fslot_"),
        "promoted fixture must trigger local promotion:\n{}",
        wasm_ll[0]
    );
    assert!(
        wasm_ll[0].contains("define internal") && wasm_ll[0].contains(&format!("@tm_{:x}(", at(0))),
        "promoted WASM32 body with kept middle entry must split into internal @tm_:\n{}",
        wasm_ll[0]
    );
    let tr_ll = fn_body(&wasm_ll[0], &format!("tr_{:x}", at(0)));
    let tm_ll = fn_body(&wasm_ll[0], &format!("tm_{:x}", at(0)));
    assert!(
        tr_ll.contains("!alias.scope") && tr_ll.contains("!noalias"),
        "split WASM32 @tr_ must retain !alias.scope and !noalias:\n{tr_ll}"
    );
    assert!(
        !tm_ll.contains("!alias.scope") && !tm_ll.contains("!noalias"),
        "split internal @tm_ must not carry frame alias marks:\n{tm_ll}"
    );
    assert!(
        !tm_ll.contains("\nb0:\n"),
        "internal @tm_ with mid_start=false must drop dead prologue block b0:\n{tm_ll}"
    );
    let tr_lp_loads = trace_load_roots(block_ir(tr_ll, 1));
    assert!(
        tr_lp_loads
            .iter()
            .any(|(_, roots, _)| roots.contains("%esp") && !roots.contains("%b1_p4")),
        "split @tr_ loop must rewrite [esi] to %esp slot:\n{tr_ll}\nloads={tr_lp_loads:?}"
    );
    let tm_lp_loads = trace_load_roots(block_ir(tm_ll, 1));
    assert!(
        tm_lp_loads
            .iter()
            .any(|(_, roots, _)| roots.contains("%b1_p4") && !roots.contains("%b1_p6")),
        "split internal @tm_ loop must keep [esi] on %b1_p4:\n{tm_ll}\nloads={tm_lp_loads:?}"
    );

    // 1b. Narrow filter: when `links.narrow` keeps only `at(0)` (no middle entries), promoted
    //     WASM32 `@tr_` does not emit a dead `internal @tm_`.
    let wasm_narrow = emit_row_ir(&regions, &crate::calls::WASM32, |p| {
        p.frames = Some(set.clone());
        p.addresses = Addresses::Flat;
        p.kept = Some(std::collections::HashMap::from([(
            at(0),
            BTreeSet::from([at(0)]),
        )]));
    });
    assert!(
        wasm_narrow[0].contains("%fslot_") && !wasm_narrow[0].contains("define internal"),
        "promoted WASM32 body with no kept middle entries must omit internal @tm_:\n{}",
        wasm_narrow[0]
    );

    // 1c. Native execution of the promoted split `!mid_apart` layout via `X86_64_SHARED`.
    if cfg!(target_arch = "x86_64") {
        let mut l = link_regions(
            "h524_wasm_promoted_split",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |p| {
                p.registers = Some(&crate::calls::X86_64_SHARED);
                p.frames = Some(set);
                p.addresses = Addresses::Flat;
            },
        )
        .expect("llvm toolchain required");
        assert!(
            l.text[0].contains("%fslot_")
                && l.text[0].contains("define internal")
                && l.text[0].contains(&format!("@tm_{:x}(", at(0))),
            "X86_64_SHARED promoted loop must emit internal @tm_ with %fslot_:\n{}",
            l.text[0]
        );
        assert!(!crate::tests_tcexec_fns::check_linked_call(
            &mut l.ctx,
            &l.m,
            CODE,
            DONE,
            |c| {
                let cur_sp = c.cpu.regs.esp;
                c.memory.write::<u32>(cur_sp + 4, DATA + 0x100);
                c.memory.write::<u32>(cur_sp + 8, 4);
                c.memory.write::<u32>(cur_sp + 12, 7);
                for i in 0..4u32 {
                    c.memory.write::<u32>(DATA + 0x100 + i * 4, 10 + i);
                }
            }
        ));
        for i in 0..4u32 {
            assert_eq!(l.ctx.memory.read::<u32>(DATA + 0x100 + i * 4), 17 + i);
        }
        assert!(!crate::tests_tcexec_fns::check_linked_call(
            &mut l.ctx,
            &l.m,
            lp_pc,
            DONE,
            |c| {
                c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(8);
                let cur_sp = c.cpu.regs.esp;
                c.memory.write::<u32>(cur_sp, 0x1111); // saved ebx
                c.memory.write::<u32>(cur_sp + 4, 0x2222); // saved ebp
                c.memory.write::<u32>(cur_sp + 8, DONE);
                c.memory.write::<u32>(cur_sp + 20, 7);
                c.memory.write::<u32>(DATA + 0x200, 100);
                for i in 0..4u32 {
                    c.memory.write::<u32>(DATA + 0x100 + i * 4, 10 + i);
                }
                c.cpu.regs.edx = DATA + 0x100;
                c.cpu.regs.ecx = 4;
                c.cpu.regs.esi = DATA + 0x200;
            }
        ));
        for i in 0..4u32 {
            assert_eq!(l.ctx.memory.read::<u32>(DATA + 0x100 + i * 4), 110 + i);
        }
    }

    // 2. Non-promoted loop (`will_promote == false`, zero `%fslot_`): stays unsplit in shared
    //    `@tr_`, omits alias marks on middle-reached blocks, and executes soundly from both start
    //    and aliasing middle entry (checking all 4 elements: 6, 16, 26, 36).
    let unsplit_loop: Body = |a| {
        let mut lp = a.create_label();
        a.mov(edx, dword_ptr(esp + 8))?;
        a.mov(ecx, 4)?;
        a.set_label(&mut lp)?;
        a.mov(eax, dword_ptr(esp + 12))?;
        a.add(dword_ptr(edx), eax)?;
        a.add(edx, 4)?;
        a.dec(ecx)?;
        a.jnz(lp)?;
        a.ret()
    };
    let mut ctx_u = make_ctx();
    let ru = install_leaf(&mut ctx_u, at(0), Box::new(unsplit_loop));
    let lp_u_pc = ru.blocks[1].pc;
    let set_u = frames(std::slice::from_ref(&ru), false);
    let wasm_u = emit_row_ir(std::slice::from_ref(&ru), &crate::calls::WASM32, |p| {
        p.frames = Some(set_u.clone());
        p.addresses = Addresses::Flat;
    });
    assert!(
        !wasm_u[0].contains("%fslot_") && !wasm_u[0].contains("define internal"),
        "non-promoted loop must stay unsplit in shared @tr_:\n{}",
        wasm_u[0]
    );
    let tr_u = fn_body(&wasm_u[0], &format!("tr_{:x}", at(0)));
    assert!(
        !block_ir(tr_u, 1).contains("!alias.scope") && !block_ir(tr_u, 1).contains("!noalias"),
        "shared @tr_ middle-reached loop block must omit alias marks:\n{tr_u}"
    );
    if cfg!(target_arch = "x86_64") {
        let mut lu = link_regions(
            "h524_wasm_unsplit_loop",
            ctx_u,
            std::slice::from_ref(&ru),
            &BTreeSet::new(),
            |pc| pc,
            |p| {
                p.registers = Some(&crate::calls::X86_64_SHARED);
                p.frames = Some(set_u);
                p.addresses = Addresses::Flat;
            },
        )
        .expect("llvm toolchain required");
        assert!(!lu.text[0].contains("%fslot_") && !lu.text[0].contains("define internal"));
        assert!(!crate::tests_tcexec_fns::check_linked_call(
            &mut lu.ctx,
            &lu.m,
            CODE,
            DONE,
            |c| {
                let cur_sp = c.cpu.regs.esp;
                c.memory.write::<u32>(cur_sp + 8, DATA + 0x100);
                c.memory.write::<u32>(cur_sp + 12, 7);
                for i in 0..4u32 {
                    c.memory.write::<u32>(DATA + 0x100 + i * 4, 10 + i);
                }
            }
        ));
        for i in 0..4u32 {
            assert_eq!(lu.ctx.memory.read::<u32>(DATA + 0x100 + i * 4), 17 + i);
        }
        assert!(!crate::tests_tcexec_fns::check_linked_call(
            &mut lu.ctx,
            &lu.m,
            lp_u_pc,
            DONE,
            |c| {
                let cur_sp = c.cpu.regs.esp;
                c.memory.write::<u32>(cur_sp, DONE);
                c.memory.write::<u32>(cur_sp + 12, 3);
                c.memory.write::<u32>(cur_sp + 16, 10);
                c.memory.write::<u32>(cur_sp + 20, 20);
                c.memory.write::<u32>(cur_sp + 24, 30);
                c.cpu.regs.edx = cur_sp + 12;
                c.cpu.regs.ecx = 4;
            }
        ));
        let base = lu.ctx.cpu.regs.esp + 8;
        assert_eq!(lu.ctx.memory.read::<u32>(base), 6);
        assert_eq!(lu.ctx.memory.read::<u32>(base + 4), 16);
        assert_eq!(lu.ctx.memory.read::<u32>(base + 8), 26);
        assert_eq!(lu.ctx.memory.read::<u32>(base + 12), 36);
    }
}

/// H510 + H525(b): `ebp` from the prologue must not be trusted when entering a middle block
/// directly (`b3` load rooted at `%b3_p7`), while a downstream block whose every way in
/// re-establishes `ebp = esp + 8` keeps its `%b4_p6` + 4 slot form.
#[test]
fn h510_middle_entry_ebp_and_reestablished_block() {
    let _serial = crate::tests_exec::serial();
    let f: Body = |a| {
        let mut mid_bad = a.create_label();
        let mut mid_redef = a.create_label();
        let mut join_blk = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 4), 0x1111)?;
        a.test(eax, eax)?;
        a.jz(mid_bad)?;
        a.cmp(eax, 1)?;
        a.je(join_blk)?;
        a.set_label(&mut mid_redef)?;
        a.lea(ebp, dword_ptr(esp + 8))?;
        a.jmp(join_blk)?;
        a.set_label(&mut mid_bad)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.add(esp, 8)?;
        a.pop(ebp)?;
        a.ret()?;
        a.set_label(&mut join_blk)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.add(esp, 8)?;
        a.pop(ebp)?;
        a.ret()
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let mut r = install_leaf(&mut ctx, at(0), Box::new(f));
    let set = frames(std::slice::from_ref(&r), false);
    assert!(set.contains_key(&at(0)));
    // Locate `mid_redef` (the block containing `lea ebp, [esp+8]`), `mid_bad`, and `join_blk`.
    assert_eq!(r.blocks.len(), 5, "expected 5 blocks: {:?}", r.blocks.len());
    let mid_redef_pc = r.blocks[2].pc;
    let mid_bad_pc = r.blocks[3].pc;
    let bad_bi = 3usize;
    let join_bi = 4usize;
    r.entries
        .retain(|&(pc, _)| pc == at(0) || pc == mid_redef_pc || pc == mid_bad_pc);
    let mut l = link_regions(
        "h510_ebp_redef",
        ctx,
        std::slice::from_ref(&r),
        &BTreeSet::new(),
        |pc| pc,
        |p| {
            p.frames = Some(set);
            p.addresses = Addresses::Flat;
        },
    )
    .expect("llvm toolchain required");
    // 1. Entering `mid_bad` directly with `ebp = DATA + 4` must read `[DATA] = 0x2222`, not 0x1111.
    assert!(!crate::tests_tcexec_fns::check_linked_call(
        &mut l.ctx,
        &l.m,
        mid_bad_pc,
        DONE,
        |c| {
            c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(12);
            let cur_sp = c.cpu.regs.esp;
            c.memory.write::<u32>(cur_sp + 4, 0x1111);
            c.memory.write::<u32>(cur_sp + 8, 0x3333);
            c.memory.write::<u32>(cur_sp + 12, DONE);
            c.memory.write::<u32>(DATA, 0x2222);
            c.cpu.regs.ebp = DATA + 4;
        }
    ));
    assert_eq!(l.ctx.cpu.regs.eax, 0x2222);
    // 2. Entering `mid_redef` with an arbitrary `ebp` re-establishes `ebp = esp + 8` before
    //    jumping to `join_blk`, so `join_blk` reads `[esp+4] = 0x4444` and keeps `%b4_p6` + 4.
    assert!(!crate::tests_tcexec_fns::check_linked_call(
        &mut l.ctx,
        &l.m,
        mid_redef_pc,
        DONE,
        |c| {
            c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(12);
            let cur_sp = c.cpu.regs.esp;
            c.memory.write::<u32>(cur_sp + 4, 0x4444);
            c.memory.write::<u32>(cur_sp + 8, 0x5555);
            c.memory.write::<u32>(cur_sp + 12, DONE);
            c.cpu.regs.ebp = DATA + 4;
        }
    ));
    assert_eq!(l.ctx.cpu.regs.eax, 0x4444);
    let mid_ll = fn_body(&l.text[0], &format!("tm_{:x}", at(0)));
    let bad_block = block_ir(mid_ll, bad_bi);
    let bad_loads = trace_load_roots(bad_block);
    assert!(
        bad_loads.iter().any(|(_, roots, _)| {
            roots.contains(&format!("%b{bad_bi}_p7")) && !roots.contains(&format!("%b{bad_bi}_p6"))
        }),
        "mid_bad block must load via untrusted ebp (%b{bad_bi}_p7), not esp:\n{bad_block}\nloads={bad_loads:?}"
    );
    let join_block = block_ir(mid_ll, join_bi);
    let join_loads = trace_load_roots(join_block);
    assert!(
        join_loads.iter().any(|(_, roots, offsets)| {
            roots.contains(&format!("%b{join_bi}_p6"))
                && !roots.contains(&format!("%b{join_bi}_p7"))
                && offsets.contains(&4)
        }),
        "join block reached only via ebp=esp+8 must load via %b{join_bi}_p6 + 4:\n{join_block}\nloads={join_loads:?}"
    );
}

/// H525(c)(i) + H538: a call to a `keeps_ebp` leaf after a middle entry that establishes
/// `lea ebp, [esp+8]` before the call must:
/// 1. re-anchor `ESP` in the continuation block (`MidFrame::esp(cont_bi) == Some(-12)` so
///    `[esp+4]` keeps its `%b_p6 + 4` slot form even when `cont_bi` is NOT itself an entry), and
/// 2. drop `ebp` across the call (`callee_keeps: false`), so `[ebp-4]` loads through `%b_p7`
///    even though `Frame` on the ordinary path knows `at(1)` preserves `ebp`.
#[test]
fn h510_middle_entry_call_reanchors_esp() {
    let _serial = crate::tests_exec::serial();
    let leaf: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        // `ecx` is `EAv::Other`, so ordinary-path analysis still proves `keeps_ebp`. On the
        // middle-entry run we compile `at(1)` without frame-alias/promotion marks and point `ecx`
        // at `leaf`'s saved-`ebp` stack slot (`cur_sp - 8`) so `pop ebp` returns `DATA + 4`
        // instead of `esp + 8`, distinguishing untrusted `%b_p7` from `[esp+4]` at runtime.
        a.mov(dword_ptr(ecx), DATA + 4)?;
        a.mov(eax, 7)?;
        a.pop(ebp)?;
        a.ret()
    };
    let caller: Body = |a| {
        let mut mid = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 4), 0x1111)?;
        a.test(edx, edx)?;
        a.jnz(mid)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.add(esp, 8)?;
        a.pop(ebp)?;
        a.ret()?;
        a.set_label(&mut mid)?;
        // Establish `ebp = esp + 8` inside `mid` BEFORE the call so `callee_keeps: false` is
        // what clears `ebp` across `keeps_ebp` leaf `at(1)` (not `ebp` already being unknown).
        a.lea(ebp, dword_ptr(esp + 8))?;
        a.call(at(1) as u64)?;
        // Continuation block (not an entry itself): `[esp+4]` re-anchored on `ESP`, `[ebp-4]`
        // untrusted on `%b_p7`.
        a.add(eax, dword_ptr(esp + 4))?;
        a.add(eax, dword_ptr(ebp - 4))?;
        a.add(esp, 8)?;
        a.pop(ebp)?;
        a.ret()
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let mut r0 = install_leaf(&mut ctx, at(0), Box::new(caller));
    let r1 = install_leaf(&mut ctx, at(1), Box::new(leaf));
    // Find the call block (`mid`) and its continuation block (`cont_bi`).
    let (mid_bi, cont_bi) = r0
        .blocks
        .iter()
        .enumerate()
        .find_map(|(bi, b)| match b.ops.last() {
            Some(crate::ir::Op::Call(c)) => Some((bi, c.cont? as usize)),
            _ => None,
        })
        .expect("call block with continuation");
    let mid_pc = r0.blocks[mid_bi].pc;
    // Keep ONLY the start and `mid_pc` as entries so `cont_bi` is reached purely through the call.
    r0.entries.retain(|&(pc, _)| pc == at(0) || pc == mid_pc);
    let regions = [r0, r1];
    let set = frames(&regions, false);
    let fr0 = set.get(&at(0)).expect("frame for caller");
    let mid = fr0
        .mid_frame(&regions[0], &[0, mid_bi])
        .expect("mid_frame for caller");
    assert_eq!(
        mid.esp(cont_bi),
        Some(-12),
        "facts_frame must re-anchor ESP in continuation block after unmodeled call"
    );
    // Ordinary Frame knows `at(1)` preserves `ebp`, so both `[esp+4]` and `[ebp-4]` are slots;
    // MidFrame (`callee_keeps: false`) must drop `[ebp-4]` while keeping `[esp+4]`.
    let orig_slot_cnt = fr0
        .accesses(&regions[0], cont_bi)
        .into_iter()
        .filter(|&(_, _, t)| matches!(t, Touch::Slot(-8, 4)))
        .count();
    let mid_slot_cnt = mid
        .accesses(&regions[0], cont_bi)
        .into_iter()
        .filter(|&(_, _, t)| matches!(t, Touch::Slot(-8, 4)))
        .count();
    assert_eq!(
        orig_slot_cnt, 2,
        "ordinary path should prove both [esp+4] and [ebp-4]"
    );
    assert_eq!(
        mid_slot_cnt, 1,
        "MidFrame must drop [ebp-4] across call and keep only [esp+4]"
    );

    // Pass `at(0)`'s full Frame (which saw `leaf`'s `keeps_ebp`) while omitting `at(1)` from
    // `p.frames` so `leaf` executes its stack write/pop directly on guest memory without local
    // promotion or alias-mark forwarding hiding the clobbered saved `ebp`.
    let mut caller_set = set;
    caller_set.remove(&at(1));
    let mut l = link_regions(
        "h510_call_reanchor",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |p| {
            p.frames = Some(caller_set);
            p.addresses = Addresses::Flat;
        },
    )
    .expect("llvm toolchain required");
    // Enter at `mid_pc` (`lea ebp, [esp+8]; call leaf; add eax, [esp+4]; add eax, [ebp-4]`):
    // point `ecx` at `leaf`'s saved-`ebp` slot (`cur_sp - 8`) so `leaf` returns with `ebp = DATA+4`
    // while `[esp+4] = 0x100` and `[DATA] = 0x200`. Right answer: `7 + 0x100 + 0x200 = 0x307`
    // (a wrongly trusted `ebp` reads `[esp+4]` twice and returns `0x207`).
    assert!(!crate::tests_tcexec_fns::check_linked_call(
        &mut l.ctx,
        &l.m,
        mid_pc,
        DONE,
        |c| {
            c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(12);
            let cur_sp = c.cpu.regs.esp;
            c.memory.write::<u32>(cur_sp + 4, 0x100);
            c.memory.write::<u32>(cur_sp + 8, 0x5555);
            c.memory.write::<u32>(cur_sp + 12, DONE);
            c.memory.write::<u32>(DATA, 0x200);
            c.cpu.regs.ecx = cur_sp - 8;
            c.cpu.regs.ebp = DATA + 4;
        }
    ));
    assert_eq!(l.ctx.cpu.regs.eax, 0x307);
    let mid_ll = fn_body(&l.text[0], &format!("tm_{:x}", at(0)));
    let cont_block = block_ir(mid_ll, cont_bi);
    let cont_loads = trace_load_roots(cont_block);
    let esp_param = format!("%b{cont_bi}_p6");
    let ebp_param = format!("%b{cont_bi}_p7");
    assert!(
        cont_loads
            .iter()
            .any(|(_, roots, offsets)| roots.contains(&esp_param) && offsets.contains(&4)),
        "continuation block must re-anchor [esp+4] on {esp_param}:\n{cont_block}\nloads={cont_loads:?}"
    );
    assert!(
        cont_loads
            .iter()
            .any(|(_, roots, _)| roots.contains(&ebp_param) && !roots.contains(&esp_param)),
        "continuation block must NOT trust ebp across keeps_ebp call after middle entry:\n{cont_block}\nloads={cont_loads:?}"
    );
}

/// H525(c)(ii): two middle entries arriving at a join block with different `esp` depths must
/// produce `MidFrame::esp == None` (no slot rewrite at `join`), whereas two middle entries that
/// start at different `esp` depths and re-converge to the same `esp` depth at `join` must
/// produce `MidFrame::esp == Some(...)` and keep the slot form at `join`.
#[test]
fn h510_two_middle_entries_different_esp_join() {
    let _serial = crate::tests_exec::serial();
    let make_ctx = || {
        Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        )
    };

    // Case 1: disagreeing `esp` at join (`m1` at -8, `m2` at -16 -> both jump directly to `join`).
    let f_disagree: Body = |a| {
        let mut m1 = a.create_label();
        let mut m2 = a.create_label();
        let mut join = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.mov(dword_ptr(ebp - 4), 0x1111)?;
        a.test(edx, edx)?;
        a.jz(m1)?;
        a.sub(esp, 8)?;
        a.test(ecx, ecx)?;
        a.jnz(m2)?;
        a.set_label(&mut m2)?;
        a.lea(ebp, dword_ptr(esp + 12))?;
        a.jmp(join)?;
        a.set_label(&mut m1)?;
        a.lea(ebp, dword_ptr(esp + 4))?;
        a.jmp(join)?;
        a.set_label(&mut join)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    let mut ctx1 = make_ctx();
    let mut r1 = install_leaf(&mut ctx1, at(0), Box::new(f_disagree));
    let set1 = frames(std::slice::from_ref(&r1), false);
    let fr1 = set1.get(&at(0)).expect("frame for f_disagree");
    assert_eq!(r1.blocks.len(), 5, "expected 5 blocks in f_disagree");
    // b0: prologue+branch, b1: sub esp 8, b2: m2 (esp=-16), b3: m1 (esp=-8), b4: join.
    let (m2_bi, m1_bi, join1_bi) = (2usize, 3usize, 4usize);
    let m2_pc = r1.blocks[m2_bi].pc;
    let m1_pc = r1.blocks[m1_bi].pc;
    r1.entries
        .retain(|&(pc, _)| pc == at(0) || pc == m1_pc || pc == m2_pc);
    let mid1 = fr1
        .mid_frame(&r1, &[0, m1_bi, m2_bi])
        .expect("mid_frame for disagree");
    assert_ne!(mid1.esp(m1_bi), mid1.esp(m2_bi));
    assert!(mid1.esp(m1_bi).is_some() && mid1.esp(m2_bi).is_some());
    assert_eq!(
        mid1.esp(join1_bi),
        None,
        "disagreeing middle-entry esp depths must join to None"
    );
    let mut l1 = link_regions(
        "h510_two_mid_disagree",
        ctx1,
        std::slice::from_ref(&r1),
        &BTreeSet::new(),
        |pc| pc,
        |p| {
            p.frames = Some(set1);
            p.addresses = Addresses::Flat;
        },
    )
    .expect("llvm toolchain required");
    // Enter at m1 (`esp = entry - 8`, `ebp = esp + 4`, `[ebp-4] = [esp] = 0xaaaa`).
    assert!(!crate::tests_tcexec_fns::check_linked_call(
        &mut l1.ctx,
        &l1.m,
        m1_pc,
        DONE,
        |c| {
            c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(8);
            let cur_sp = c.cpu.regs.esp;
            c.memory.write::<u32>(cur_sp, 0xaaaa);
            c.memory.write::<u32>(cur_sp + 4, 0x7777); // saved ebp
            c.memory.write::<u32>(cur_sp + 8, DONE);
        }
    ));
    assert_eq!(l1.ctx.cpu.regs.eax, 0xaaaa);
    // Enter at m2 (`esp = entry - 16`, `ebp = esp + 12`, `[ebp-4] = [esp+8] = 0xbbbb`).
    assert!(!crate::tests_tcexec_fns::check_linked_call(
        &mut l1.ctx,
        &l1.m,
        m2_pc,
        DONE,
        |c| {
            c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(16);
            let cur_sp = c.cpu.regs.esp;
            c.memory.write::<u32>(cur_sp + 8, 0xbbbb);
            c.memory.write::<u32>(cur_sp + 12, 0x7777); // saved ebp
            c.memory.write::<u32>(cur_sp + 16, DONE);
        }
    ));
    assert_eq!(l1.ctx.cpu.regs.eax, 0xbbbb);
    let mid1_ll = fn_body(&l1.text[0], &format!("tm_{:x}", at(0)));
    let join1_loads = trace_load_roots(block_ir(mid1_ll, join1_bi));
    assert!(
        join1_loads.iter().any(|(_, roots, _)| {
            roots.contains(&format!("%b{join1_bi}_p7"))
                && !roots.contains(&format!("%b{join1_bi}_p6"))
        }),
        "disagreeing-esp join must load via %b{join1_bi}_p7 (not %b{join1_bi}_p6):\n{mid1_ll}"
    );

    // Case 2: re-converging `esp` at join (`m1` starts at -8 and does `sub esp, 8`, `m2` starts
    // at -16; both arrive at `join` with `esp = -16` and `ebp = esp + 12`).
    let f_reconverge: Body = |a| {
        let mut m1 = a.create_label();
        let mut m2 = a.create_label();
        let mut join = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.mov(dword_ptr(ebp - 4), 0x1111)?;
        a.test(edx, edx)?;
        a.jz(m1)?;
        a.sub(esp, 8)?;
        a.test(ecx, ecx)?;
        a.jnz(m2)?;
        a.set_label(&mut m2)?;
        a.lea(ebp, dword_ptr(esp + 12))?;
        a.jmp(join)?;
        a.set_label(&mut m1)?;
        a.sub(esp, 8)?;
        a.lea(ebp, dword_ptr(esp + 12))?;
        a.jmp(join)?;
        a.set_label(&mut join)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.add(esp, 12)?;
        a.pop(ebp)?;
        a.ret()
    };
    let mut ctx2 = make_ctx();
    let mut r2 = install_leaf(&mut ctx2, at(0), Box::new(f_reconverge));
    let set2 = frames(std::slice::from_ref(&r2), false);
    let fr2 = set2.get(&at(0)).expect("frame for f_reconverge");
    assert_eq!(r2.blocks.len(), 5, "expected 5 blocks in f_reconverge");
    let (m2_bi2, m1_bi2, join2_bi) = (2usize, 3usize, 4usize);
    let m2_pc2 = r2.blocks[m2_bi2].pc;
    let m1_pc2 = r2.blocks[m1_bi2].pc;
    r2.entries
        .retain(|&(pc, _)| pc == at(0) || pc == m1_pc2 || pc == m2_pc2);
    let mid2 = fr2
        .mid_frame(&r2, &[0, m1_bi2, m2_bi2])
        .expect("mid_frame for reconverge");
    assert_ne!(mid2.esp(m1_bi2), mid2.esp(m2_bi2));
    assert_eq!(
        mid2.esp(join2_bi),
        mid2.esp(m2_bi2),
        "re-converging middle-entry esp depths must join to Some(common)"
    );
    let mut l2 = link_regions(
        "h510_two_mid_reconverge",
        ctx2,
        std::slice::from_ref(&r2),
        &BTreeSet::new(),
        |pc| pc,
        |p| {
            p.frames = Some(set2);
            p.addresses = Addresses::Flat;
        },
    )
    .expect("llvm toolchain required");
    assert!(!crate::tests_tcexec_fns::check_linked_call(
        &mut l2.ctx,
        &l2.m,
        m1_pc2,
        DONE,
        |c| {
            c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(8);
            let cur_sp = c.cpu.regs.esp;
            c.memory.write::<u32>(cur_sp, 0xcccc);
            c.memory.write::<u32>(cur_sp + 4, 0x7777);
            c.memory.write::<u32>(cur_sp + 8, DONE);
        }
    ));
    assert_eq!(l2.ctx.cpu.regs.eax, 0xcccc);
    assert!(!crate::tests_tcexec_fns::check_linked_call(
        &mut l2.ctx,
        &l2.m,
        m2_pc2,
        DONE,
        |c| {
            c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(16);
            let cur_sp = c.cpu.regs.esp;
            c.memory.write::<u32>(cur_sp + 8, 0xdddd);
            c.memory.write::<u32>(cur_sp + 12, 0x7777);
            c.memory.write::<u32>(cur_sp + 16, DONE);
        }
    ));
    assert_eq!(l2.ctx.cpu.regs.eax, 0xdddd);
    let mid2_ll = fn_body(&l2.text[0], &format!("tm_{:x}", at(0)));
    let join2_loads = trace_load_roots(block_ir(mid2_ll, join2_bi));
    assert!(
        join2_loads.iter().any(|(_, roots, offsets)| {
            roots.contains(&format!("%b{join2_bi}_p6"))
                && !roots.contains(&format!("%b{join2_bi}_p7"))
                && offsets.contains(&8)
        }),
        "re-converging-esp join must rewrite [ebp-4] to %b{join2_bi}_p6 + 8:\n{mid2_ll}\nloads={join2_loads:?}"
    );
}

/// H510 alias-mark soundness: if `f` hides only `LOCALS` (`ARGS` escaped into `[DATA]`) and a
/// middle entry is entered with `esp` shifted so `[esp+8]` hits the escaped `ARG`, emitting
/// `!alias.scope` on `[esp+8]` and `!noalias` on `[ecx]` lets LLVM reorder the load past the
/// store. Middle-reachable blocks must omit frame alias marks.
#[test]
fn h510_middle_entry_shifted_esp_no_false_alias_marks() {
    let _serial = crate::tests_exec::serial();
    let caller: Body = |a| {
        a.push(0x1111)?;
        a.mov(dword_ptr(DATA), esp)?;
        a.call(at(0) as u64)?;
        a.add(esp, 4)?;
        a.ret()
    };
    let callee: Body = |a| {
        let mut mid = a.create_label();
        a.sub(esp, 16)?;
        a.mov(dword_ptr(esp + 8), 0x5555)?;
        a.test(edx, edx)?;
        a.jnz(mid)?;
        a.mov(eax, dword_ptr(esp + 20))?;
        a.add(eax, dword_ptr(esp + 8))?;
        a.add(esp, 16)?;
        a.ret()?;
        a.set_label(&mut mid)?;
        // On ordinary path `esp = entry_esp - 16`, so `[esp+8]` is `LOCALS` (`d = -8`).
        // Entered in the middle with `esp = &arg - 8`, `[esp+8]` aliases `[DATA]`!
        a.mov(eax, dword_ptr(esp + 8))?;
        a.mov(ecx, dword_ptr(DATA))?;
        a.mov(dword_ptr(ecx), 0x2222)?;
        a.add(eax, dword_ptr(esp + 8))?;
        a.add(esp, 16)?;
        a.ret()
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let r0 = install_leaf(&mut ctx, at(0), Box::new(callee));
    let r1 = install_leaf(&mut ctx, at(1), Box::new(caller));
    let regions = [r0, r1];
    let set = frames(&regions, false);
    assert_eq!(hidden(0, &[callee, caller]), LOCALS);
    let mid_pc = regions[0].blocks[2].pc;
    let mut l = link_regions(
        "h510_shifted_alias",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |p| {
            p.frames = Some(set);
            p.addresses = Addresses::Flat;
        },
    )
    .expect("llvm toolchain required");
    // Enter `at(0)`'s middle body at `mid_pc` with `[DATA] == esp + 8` holding 0x1111.
    // Must compute 0x1111 + 0x2222 = 0x3333 (not 0x2222 from !alias.scope/!noalias forwarding!).
    assert!(!crate::tests_tcexec_fns::check_linked_call(
        &mut l.ctx,
        &l.m,
        mid_pc,
        DONE,
        |c| {
            c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(16);
            let cur_sp = c.cpu.regs.esp;
            c.memory.write::<u32>(cur_sp + 8, 0x1111);
            c.memory.write::<u32>(cur_sp + 16, DONE);
            c.memory.write::<u32>(DATA, cur_sp + 8);
        }
    ));
    assert_eq!(
        l.ctx.cpu.regs.eax, 0x3333,
        "middle entry reordered [esp+8] past aliasing store via false !alias.scope/!noalias!\n{}",
        l.text[0]
    );
    let mid_from = l.text[0]
        .find(&format!("@tm_{:x}(", at(0)))
        .expect("expected @tm_ body");
    let mid_ll = &l.text[0][mid_from..];
    let mid_end = mid_ll.find("\n}").unwrap_or(mid_ll.len());
    assert!(
        !mid_ll[..mid_end].contains("!alias.scope") && !mid_ll[..mid_end].contains("!noalias"),
        "@tm_ middle-reachable block must not carry frame alias marks:\n{}",
        &mid_ll[..mid_end]
    );
}

/// H535 + H548: `needs_mid_start` (`mid_start: true` keeping `b0` in `internal @tm_`) must hold
/// and execute cleanly on `!mid_apart` (`WASM32` IR + `X86_64_SHARED` native execution) for:
/// 1. Owner exception (`facts.owner(r.pc)`), and
/// 2. Start-reentry exception (`first` calling `@tm_X` with `r.pc as i32` via a `stack_frame`
///    displacement wrap guard in `b0` under `Addresses::Wrapping`).
#[test]
fn h535_wasm_split_owner_and_start_reentry_mid_start() {
    let _serial = crate::tests_exec::serial();
    let make_ctx = || {
        Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        )
    };

    // 1. Owner exception: promoted-locals function (`push ebx`) with `facts.owner(r.pc)`.
    let owner_fn: Body = |a| {
        let mut lp = a.create_label();
        a.push(ebx)?;
        a.lea(edx, dword_ptr(esp + 16))?;
        a.xor(eax, eax)?;
        a.mov(ecx, 4)?;
        a.set_label(&mut lp)?;
        a.add(eax, dword_ptr(edx))?;
        a.dec(ecx)?;
        a.jnz(lp)?;
        a.pop(ebx)?;
        a.ret()
    };
    let mut ctx_own = make_ctx();
    let r_own = install_leaf(&mut ctx_own, at(0), Box::new(owner_fn));
    let lp_own_pc = r_own.blocks[1].pc;
    let set_own = frames(std::slice::from_ref(&r_own), false);
    assert!(set_own.contains_key(&at(0)));
    let wasm_owner = emit_row_ir(std::slice::from_ref(&r_own), &crate::calls::WASM32, |p| {
        p.frames = Some(set_own.clone());
        p.addresses = Addresses::Flat;
        p.bodies
            .owners
            .insert(at(0), BTreeMap::from([(lp_own_pc, (false, 0))]));
    });
    assert!(
        wasm_owner[0].contains("%fslot_")
            && wasm_owner[0].contains("define internal")
            && wasm_owner[0].contains(&format!("@tm_{:x}(", at(0))),
        "promoted owner WASM32 body must split into internal @tm_:\n{}",
        wasm_owner[0]
    );
    let tm_owner = fn_body(&wasm_owner[0], &format!("tm_{:x}", at(0)));
    assert!(
        tm_owner.contains("\nb0:\n"),
        "owner internal @tm_ must keep b0 (mid_start=true):\n{tm_owner}"
    );
    if cfg!(target_arch = "x86_64") {
        let mut l_own = link_regions(
            "h535_owner_mid_start",
            ctx_own,
            std::slice::from_ref(&r_own),
            &BTreeSet::new(),
            |pc| pc,
            |p| {
                p.registers = Some(&crate::calls::X86_64_SHARED);
                p.frames = Some(set_own);
                p.addresses = Addresses::Flat;
                p.bodies
                    .owners
                    .insert(at(0), BTreeMap::from([(lp_own_pc, (false, 0))]));
            },
        )
        .expect("llvm toolchain required");
        assert!(
            l_own.text[0].contains("define internal")
                && fn_body(&l_own.text[0], &format!("tm_{:x}", at(0))).contains("\nb0:\n"),
            "X86_64_SHARED owner internal @tm_ must keep b0:\n{}",
            l_own.text[0]
        );
        assert!(!crate::tests_tcexec_fns::check_linked_call(
            &mut l_own.ctx,
            &l_own.m,
            CODE,
            DONE,
            |c| {
                let cur_sp = c.cpu.regs.esp;
                c.memory.write::<u32>(cur_sp + 12, 11);
            }
        ));
        assert_eq!(l_own.ctx.cpu.regs.eax, 44);
        assert!(!crate::tests_tcexec_fns::check_linked_call(
            &mut l_own.ctx,
            &l_own.m,
            lp_own_pc,
            DONE,
            |c| {
                c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(4);
                let cur_sp = c.cpu.regs.esp;
                c.memory.write::<u32>(cur_sp, 0x3333); // saved ebx
                c.memory.write::<u32>(cur_sp + 4, DONE);
                c.memory.write::<u32>(cur_sp + 16, 11);
                c.memory.write::<u32>(DATA, 25);
                c.cpu.regs.eax = 0;
                c.cpu.regs.ecx = 4;
                c.cpu.regs.edx = DATA;
            }
        ));
        assert_eq!(l_own.ctx.cpu.regs.eax, 100);
    }

    // 2. Start-reentry exception: when `first` calls `@tm_X` with `r.pc as i32` (here via a
    //    `stack_frame` displacement wrap guard in `b0` under `Addresses::Wrapping`),
    //    `internal @tm_` keeps `b0` (`mid_start: true`) even without `owner(r.pc)`.
    let wrap_callee: Body = |a| {
        a.mov(eax, 1)?;
        a.ret()
    };
    let wrap_caller: Body = |a| {
        a.push(ebx)?;
        a.mov(ebx, dword_ptr(esp + 8))?;
        a.add(ebx, dword_ptr(esp + 12))?;
        a.add(ebx, dword_ptr(esp + 16))?;
        a.add(ebx, dword_ptr(esp + 20))?;
        a.add(ebx, dword_ptr(esp + 24))?;
        a.add(ebx, dword_ptr(esp + 28))?;
        a.add(ebx, dword_ptr(esp + 32))?;
        a.call(at(1) as u64)?;
        // Second load of the saved-`ebx` slot `[esp]` in `b1` gives 3 accesses (push + add +
        // pop), so `will_promote` is true on both `WASM32` and `X86_64_SHARED` (`caller_saved_abi`).
        a.add(eax, ebx)?;
        a.add(eax, dword_ptr(esp))?;
        a.pop(ebx)?;
        a.ret()
    };
    let mut ctx_wrap = make_ctx();
    let r_wrap0 = install_leaf(&mut ctx_wrap, at(0), Box::new(wrap_caller));
    let r_wrap1 = install_leaf(&mut ctx_wrap, at(1), Box::new(wrap_callee));
    let cont_wrap_pc = r_wrap0.blocks[1].pc;
    let wrap_regions = [r_wrap0, r_wrap1];
    let set_wrap = frames(&wrap_regions, false);
    let wasm_start_reentry = emit_row_ir(&wrap_regions, &crate::calls::WASM32, |p| {
        p.frames = Some(set_wrap.clone());
        p.addresses = Addresses::Wrapping;
    });
    let tr_wrap = fn_body(&wasm_start_reentry[0], &format!("tr_{:x}", at(0)));
    assert!(
        tr_wrap.contains(&format!("@tm_{:x}(", at(0)))
            && tr_wrap.contains(&format!(", i32 {})", at(0) as i32)),
        "stack_frame wrap guard in b0 should emit a start-pc call to @tm_:\n{tr_wrap}"
    );
    let tm_wrap = fn_body(&wasm_start_reentry[0], &format!("tm_{:x}", at(0)));
    assert!(
        tm_wrap.contains("\nb0:\n"),
        "start-reentry internal @tm_ must keep b0 (mid_start=true):\n{tm_wrap}"
    );
    if cfg!(target_arch = "x86_64") {
        let mut l_wrap = link_regions(
            "h535_start_reentry_mid_start",
            ctx_wrap,
            &wrap_regions,
            &BTreeSet::new(),
            |pc| pc,
            |p| {
                p.registers = Some(&crate::calls::X86_64_SHARED);
                p.frames = Some(set_wrap);
                p.addresses = Addresses::Wrapping;
            },
        )
        .expect("llvm toolchain required");
        let tr_n = fn_body(&l_wrap.text[0], &format!("tr_{:x}", at(0)));
        let tm_n = fn_body(&l_wrap.text[0], &format!("tm_{:x}", at(0)));
        assert!(
            tr_n.contains(&format!("@tm_{:x}(", at(0)))
                && tr_n.contains(&format!(", i32 {})", at(0) as i32))
                && tm_n.contains("\nb0:\n"),
            "X86_64_SHARED start-reentry internal @tm_ must keep b0:\n{}",
            l_wrap.text[0]
        );
        assert!(!crate::tests_tcexec_fns::check_linked_call(
            &mut l_wrap.ctx,
            &l_wrap.m,
            CODE,
            DONE,
            |c| {
                c.cpu.regs.ebx = 16;
                let cur_sp = c.cpu.regs.esp;
                for i in 0..7u32 {
                    c.memory.write::<u32>(cur_sp + 4 + i * 4, 10 + i);
                }
            }
        ));
        // 1 + (10+11+12+13+14+15+16) + saved_ebx(16) = 1 + 91 + 16 = 108.
        assert_eq!(l_wrap.ctx.cpu.regs.eax, 108);
        assert!(!crate::tests_tcexec_fns::check_linked_call(
            &mut l_wrap.ctx,
            &l_wrap.m,
            cont_wrap_pc,
            DONE,
            |c| {
                c.cpu.regs.esp = c.cpu.regs.esp.wrapping_sub(4);
                let cur_sp = c.cpu.regs.esp;
                c.memory.write::<u32>(cur_sp, 7); // saved ebx
                c.memory.write::<u32>(cur_sp + 4, DONE);
                c.cpu.regs.eax = 5;
                c.cpu.regs.ebx = 40;
            }
        ));
        assert_eq!(l_wrap.ctx.cpu.regs.eax, 52);
        assert_eq!(l_wrap.ctx.cpu.regs.ebx, 7);
    }
}
