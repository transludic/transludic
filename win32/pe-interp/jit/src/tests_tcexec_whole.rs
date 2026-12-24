//! A function of more than 500 blocks, whole (tc --target native) and split into tc's chunks, run
//! against the interpreter (deusex-web issue 2970): a loop over all of it, calls, one of which
//! returns elsewhere in the function (what a resume is: the function is left and entered again
//! in its middle), a jump table with targets near and far, and an x87 value held across it all.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use iced_x86::Instruction;
use iced_x86::code_asm::*;
use runtime::{Context, tcir};

use crate::tests_exec::{DATA, STACK, serial, test_ctx};
use crate::tests_tcexec::*;
use crate::{front, ir, llvm};

const AT: u32 = 0x2_0000;
/// Adds to eax and returns.
const PLAIN: u32 = 0x1800;
/// Returns to the function's `elsewhere` instead of its caller, once (ecx 2).
const ELSEWHERE: u32 = 0x1900;
/// The jump table.
const TABLE: u32 = DATA + 0x300;
/// tc's MAX_FUNC_BLOCKS.
const MAX: usize = 500;

/// 130 times: `test eax, bit; jz over; add eax, k`.
fn section(a: &mut CodeAssembler, seed: u32) -> Result<(), IcedError> {
    for k in 0..130u32 {
        let mut over = a.create_label();
        a.test(eax, 1i32 << ((k * 7 + seed) % 31))?;
        a.jz(over)?;
        a.add(eax, (k * 0x1021 + seed) as i32)?;
        a.set_label(&mut over)?;
    }
    Ok(())
}

/// The function; `marks` gets the instruction numbers of `elsewhere`, the table's jump and its
/// four arms.
fn body(a: &mut CodeAssembler, marks: &RefCell<Vec<usize>>) -> Result<(), IcedError> {
    let mark = |a: &CodeAssembler| marks.borrow_mut().push(a.instructions().len());
    let (mut head, mut on, mut join) = (a.create_label(), a.create_label(), a.create_label());
    a.fld(dword_ptr(esi))?;
    a.mov(ecx, 3)?;
    a.set_label(&mut head)?;
    section(a, 1)?;
    a.call(PLAIN as u64)?;
    a.fadd(dword_ptr(esi + 4))?;
    section(a, 5)?;
    a.call(ELSEWHERE as u64)?;
    a.add(ebx, 1)?;
    a.jmp(on)?;
    mark(a); // elsewhere
    a.add(ebx, 0x10)?;
    a.set_label(&mut on)?;
    a.mov(edx, eax)?;
    a.and(edx, 3)?;
    mark(a); // the jump
    a.jmp(dword_ptr(edx * 4 + TABLE))?;
    for k in 0..4 {
        mark(a);
        a.add(ebx, 0x100 << (4 * k))?;
        a.jmp(join)?;
        if k == 1 {
            // No jump comes here (some runs start in it): it puts the last arms far from the jump.
            section(a, 9)?;
            a.jmp(join)?;
        }
    }
    a.set_label(&mut join)?;
    section(a, 13)?;
    a.dec(ecx)?;
    a.jne(head)?;
    a.fstp(dword_ptr(esi + 0x20))?;
    a.ret()
}

/// The function in tc's chunks for blocks up to `max` (func::partition_selected): each lowered
/// with the others' blocks as siblings. One chunk: whole, without any.
fn lower(
    blocks: &[(u32, Vec<Instruction>)],
    jumps: &HashMap<u32, Vec<u32>>,
    max: usize,
) -> Vec<ir::Region> {
    let count = blocks.len().div_ceil(max);
    let chunks = blocks.chunks(blocks.len().div_ceil(count));
    let regions = chunks.map(|c| {
        let refs: Vec<(u32, &[Instruction])> = c.iter().map(|(p, v)| (*p, &v[..])).collect();
        let mut f = front::tcfn::form(c[0].0, &refs)
            .unwrap_or_else(|e| panic!("{:#x}: {e:?}", c[0].0))
            .with_jumps(jumps.clone());
        if count > 1 {
            let mine: HashSet<u32> = c.iter().map(|(p, _)| *p).collect();
            let others = blocks.iter().map(|(p, _)| *p);
            f = f.with_siblings(others.filter(|p| !mine.contains(p)).collect());
        }
        let (r, st) = front::tcfn::lower(&f);
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        assert_eq!(st.fallbacks, 0);
        r
    });
    regions.collect()
}

#[test]
fn tc_whole_large_function() {
    let _serial = serial();
    let mut ctx = test_ctx(6);
    let marks = RefCell::new(Vec::new());
    let mut a = CodeAssembler::new(32).unwrap();
    body(&mut a, &marks).unwrap();
    let bytes = a.assemble(AT as u64).unwrap();
    let ins = decode(AT, &bytes);
    let marks: Vec<u32> = marks.borrow().iter().map(|&k| ins[k].ip32()).collect();
    let [elsewhere, jump, arms @ ..] = &marks[..] else {
        unreachable!()
    };
    let write = |ctx: &mut Context, at: u32, bytes: &[u8]| {
        for (o, b) in bytes.iter().enumerate() {
            ctx.memory.write::<u8>(at + o as u32, *b);
        }
    };
    write(&mut ctx, AT, &bytes);
    let plain: Code = Box::new(|a: &mut CodeAssembler| {
        a.add(eax, 0x1235)?;
        a.ret()
    });
    write(&mut ctx, PLAIN, &assemble(PLAIN, &plain));
    let to = *elsewhere;
    let elsewhere: Code = Box::new(move |a: &mut CodeAssembler| {
        let mut back = a.create_label();
        a.cmp(ecx, 2)?;
        a.jne(back)?;
        a.mov(dword_ptr(esp), to)?;
        a.set_label(&mut back)?;
        a.ret()
    });
    write(&mut ctx, ELSEWHERE, &assemble(ELSEWHERE, &elsewhere));
    for (k, &t) in arms.iter().enumerate() {
        ctx.memory.write::<u32>(TABLE + 4 * k as u32, t);
    }
    let blocks = split_blocks(AT, &ins);
    assert!(blocks.len() > 2 * MAX, "{} blocks", blocks.len());
    for t in &marks[2..] {
        assert!(blocks.iter().any(|(p, _)| p == t), "{t:#x} is no block");
    }
    let jumps = HashMap::from([(*jump, arms.to_vec())]);

    // Where the function is entered: at its start, and at blocks all over it, as the
    // trampoline enters it to resume (the return addresses among them).
    let mut starts = vec![AT, to];
    starts.extend(blocks.iter().map(|(p, _)| *p).skip(1).step_by(97));
    starts.extend(
        ins.iter()
            .filter(|i| i.is_call_near())
            .map(|i| i.next_ip32()),
    );
    let prep = |ctx: &mut Context, at: u32| {
        reset(ctx);
        ctx.cpu.regs.ecx = 3;
        ctx.cpu.regs.eax = at;
    };
    let mut trips = Vec::new();
    for (name, max) in [("whole", usize::MAX), ("split", MAX)] {
        let regions = lower(&blocks, &jumps, max);
        assert_eq!(regions.len() == 1, name == "whole");
        let refs: Vec<&ir::Region> = regions.iter().collect();
        let ll = llvm::module_tc(&refs, &|_| None);
        let h = load(&ll, name, tcc as *const () as usize);
        let fns: Vec<_> = regions.iter().map(|r| (r.pc, sym(h, r.pc))).collect();
        for (k, &start) in starts.iter().enumerate() {
            prep(&mut ctx, start);
            assert_eq!(interp(&mut ctx, start), DONE);
            let want = snap(&ctx, DONE);
            assert_eq!(ctx.cpu.regs.esp, STACK + 4);

            prep(&mut ctx, start);
            let (mut pc, mut n) = (start, 0);
            while pc != DONE {
                assert!(n < 100, "trampoline: no end ({pc:#x})");
                let t = fns.iter().rev().find(|(p, _)| *p <= pc).unwrap().1;
                ctx.unwinding = false;
                pc = tcir::enter(&mut ctx, pc, AT, t);
                n += 1;
            }
            assert_eq!(snap(&ctx, pc), want, "{name} from {start:#x}");
            assert_eq!(ctx.depth, 0);
            if k == 0 {
                trips.push(n);
            }
        }
    }
    // Whole: in at the start, out at the call that returned elsewhere, in there. In three chunks:
    // three times round the loop, each through all three, and in at `elsewhere`.
    assert_eq!(trips, [2, 10]);
}
