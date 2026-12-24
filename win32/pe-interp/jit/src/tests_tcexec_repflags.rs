//! `repe`/`repne` `cmps` and `scas` in tc's IR mode, whose flags are built once, where the
//! instruction ends (front.rs End::Rep): what reads them afterwards, where the block is
//! entered, how often its head runs, and what the LLVM side makes of its shape (no loop plan;
//! llvm_leaf.rs split_returns and delay_flags in a called leaf).
//!
//! Every expected value is worked out by hand from the Intel SDM (vol. 2B CMPS, SCAS,
//! REP/REPE/REPNE, CMP, ADD, DEC, OR, XOR), beside its case, and the compiled code and the
//! interpreter are both held to it. Each case comes in with flags that differ from the ones it
//! must leave in every flag it reads, so flags kept from before can't pass for the last
//! compare's. AF is never compared (front.rs has none).

use std::collections::{BTreeSet, HashMap};

use iced_x86::IcedError;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Flags, Memory};

use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, Fun, Hooks, Loaded, Out, SPAN, b, check_hooked, check_ir, check_linked_call,
    diff, fun, init, install_leaf, interp_until, load_modules, out, stubs,
};
use crate::{ir, llvm};

// Indices in `Out::regs`.
const EAX: usize = 0;
const ECX: usize = 1;
const EBX: usize = 3;
const ESI: usize = 4;
const EDI: usize = 5;
/// CF PF ZF SF OF, the flags front.rs tracks.
const ARITH: u32 = 0x8c5;

/// "abcdXfgh".
const S: u32 = DATA + 0x40;
/// "abcdYfgh": S's, but for a 'Y' (0x59) where S has its 'X' (0x58).
const D: u32 = DATA + 0x60;
/// "abcdXfgh" again.
const S2: u32 = DATA + 0x80;
/// "abcd", 0x80, "fgh".
const V: u32 = DATA + 0xa0;
/// "abcd", 0x01, "fgh".
const W: u32 = DATA + 0xc0;
/// "hello", 0, "xy".
const T: u32 = DATA + 0xe0;
/// The words 1 and 0.
const N: u32 = DATA + 0x100;

/// The texts above, in the data window.
fn texts(ctx: &mut Context) {
    let all: [(u32, &[u8]); 7] = [
        (S, b"abcdXfgh"),
        (D, b"abcdYfgh"),
        (S2, b"abcdXfgh"),
        (V, b"abcd\x80fgh"),
        (W, b"abcd\x01fgh"),
        (T, b"hello\0xy"),
        (N, &[1, 0, 0, 0]),
    ];
    for (at, s) in all {
        for (n, &x) in s.iter().enumerate() {
            ctx.memory.write::<u8>(at + n as u32, x);
        }
    }
}

/// What differs from the hand values in either run: `regs` as (index in `Out::regs`, value),
/// and the tracked flags.
fn wrong(c: &Out, i: &Out, regs: &[(usize, u32)], flags: u32) -> Vec<String> {
    let mut bad = Vec::new();
    for (who, o) in [("compiled", c), ("interp", i)] {
        for &(r, v) in regs {
            if o.regs[r] != v {
                bad.push(format!("{who}: reg {r} {:#x}, want {v:#x}", o.regs[r]));
            }
        }
        if o.flags & ARITH != flags {
            bad.push(format!(
                "{who}: flags {:#x}, want {flags:#x}",
                o.flags & ARITH
            ));
        }
    }
    bad
}

type Jcc = fn(&mut CodeAssembler, CodeLabel) -> Result<(), IcedError>;

/// A branch reads one or two of the compare's flags and both its ways write all of them, so
/// the edges out of the block carry only ZF (jne, memcmp's commonest reader), SF and OF (jl)
/// or PF (jp). eax says which way it went: -1 taken (`or eax,-1`: negative, 0xff's even
/// parity, 0x84), 0 not (`xor eax,eax`: zero, even parity, 0x44). `cmp ecx, imm` before the
/// instruction sets the flag read to the opposite of what the last compare leaves; with a
/// count of 0 nothing is compared and the branch reads that compare's flags.
#[test]
fn tc_rep_compare_branch() {
    // The case, the branch, then esi, edi, ecx and what ecx is compared with first, then
    // the eax, ecx, esi, edi and flags it must leave.
    type Row = (&'static str, Jcc, [u32; 4], [u32; 5]);
    let rows: [Row; 11] = [
        // The fifth pair, 0x58 - 0x59 = 0xff: not zero, 3 left. Before it 8 - 8: zero.
        (
            "jne, the fifth pair differs",
            |a, l| a.jne(l),
            [S, D, 8, 8],
            [!0, 3, S + 5, D + 5, 0x84],
        ),
        // Eight equal pairs, the last one 0x68 - 0x68: zero. Before it 8 - 9: not zero.
        (
            "jne, equal to the end",
            |a, l| a.jne(l),
            [S, S2, 8, 9],
            [0, 0, S + 8, S2 + 8, 0x44],
        ),
        // Nothing compared: the flags of 0 - 0 stay (zero), and those of 0 - 1 (not zero).
        (
            "jne, count 0 after an equal compare",
            |a, l| a.jne(l),
            [S, D, 0, 0],
            [0, 0, S, D, 0x44],
        ),
        (
            "jne, count 0 after an unequal compare",
            |a, l| a.jne(l),
            [S, D, 0, 1],
            [!0, 0, S, D, 0x84],
        ),
        // 0x58 - 0x59 = 0xff: SF = 1, OF = 0, less. Before it 8 - 8: SF = OF = 0.
        (
            "jl, less by the sign",
            |a, l| a.jl(l),
            [S, D, 8, 8],
            [!0, 3, S + 5, D + 5, 0x84],
        ),
        // 0x80 - 0x01 = 0x7f, -128 - 1 on a byte: SF = 0, OF = 1, less.
        (
            "jl, less by overflow",
            |a, l| a.jl(l),
            [V, W, 8, 8],
            [!0, 3, V + 5, W + 5, 0x84],
        ),
        // 0x59 - 0x58 = 1: SF = OF = 0, not less. Before it 8 - 9 = -1: SF = 1, OF = 0.
        (
            "jl, greater",
            |a, l| a.jl(l),
            [D, S, 8, 9],
            [0, 3, D + 5, S + 5, 0x44],
        ),
        (
            "jl, equal to the end",
            |a, l| a.jl(l),
            [S, S2, 8, 9],
            [0, 0, S + 8, S2 + 8, 0x44],
        ),
        // Nothing compared: 0 - 1 = -1 stays, SF = 1, OF = 0.
        (
            "jl, count 0 after a compare below",
            |a, l| a.jl(l),
            [S, D, 0, 1],
            [!0, 0, S, D, 0x84],
        ),
        // 0xff has eight bits set: PF = 1. Before it 8 - 1 = 7, three bits: PF = 0.
        (
            "jp, even",
            |a, l| a.jp(l),
            [S, D, 8, 1],
            [!0, 3, S + 5, D + 5, 0x84],
        ),
        // 0x59 - 0x58 = 1, one bit: PF = 0. Before it 8 - 8 = 0: PF = 1.
        (
            "jp, odd",
            |a, l| a.jp(l),
            [D, S, 8, 8],
            [0, 3, D + 5, S + 5, 0x44],
        ),
    ];
    let cases = rows
        .iter()
        .map(|&(name, jcc, [src, dst, count, with], _)| {
            fun(
                name,
                b(move |a| {
                    let mut taken = a.create_label();
                    a.mov(esi, src as i32)?;
                    a.mov(edi, dst as i32)?;
                    a.mov(ecx, count as i32)?;
                    a.xor(eax, eax)?;
                    a.cmp(ecx, with as i32)?;
                    a.repe().cmpsb()?;
                    jcc(a, taken)?;
                    a.xor(eax, eax)?;
                    a.ret()?;
                    a.set_label(&mut taken)?;
                    a.or(eax, -1)?;
                    a.ret()
                }),
                vec![],
            )
        })
        .collect();
    let oracle = |name: &str, _: usize, c: &Out, i: &Out| {
        let [acc, count, src, dst, flags] = rows.iter().find(|r| r.0 == name).unwrap().3;
        wrong(
            c,
            i,
            &[(EAX, acc), (ECX, count), (ESI, src), (EDI, dst)],
            flags,
        )
    };
    let hooks = Hooks {
        prep: &|_, ctx| texts(ctx),
        oracle: &oracle,
    };
    check_hooked("tc_rep_compare_branch", cases, 2, &hooks);
}

/// The count is all of ecx under the operand-size prefix too (the address size is 32 bits):
/// `repne scasw` with ecx = 0x10000 over the words 1, 0 and ax = 0 makes two compares, the
/// second one 0 - 0 (zero, even parity: 0x44), and leaves edi 4 on and ecx = 0xfffe. A count
/// taken from cx would be 0: nothing compared, and the flags of 0 - 0x10000 (borrow,
/// negative, the low byte's even parity: 0x85) kept. The two prefixes in both orders, as
/// bytes (the assembler writes 66 first), and as assembled.
#[test]
fn tc_rep_scasw_count_above_16_bits() {
    let body = |raw: Option<&'static [u8]>| {
        b(move |a| {
            a.mov(edi, N as i32)?;
            a.mov(ecx, 0x1_0000)?;
            a.xor(eax, eax)?;
            a.cmp(eax, ecx)?;
            match raw {
                Some(bytes) => a.db(bytes)?,
                None => a.repne().scasw()?,
            }
            a.ret()
        })
    };
    let oracle = |_: &str, _: usize, c: &Out, i: &Out| {
        wrong(c, i, &[(EAX, 0), (ECX, 0xfffe), (EDI, N + 4)], 0x44)
    };
    let hooks = Hooks {
        prep: &|_, ctx| texts(ctx),
        oracle: &oracle,
    };
    check_hooked(
        "tc_rep_scasw_count_above_16_bits",
        vec![
            fun("66 f2 af", body(Some(&[0x66, 0xf2, 0xaf])), vec![]),
            fun("f2 66 af", body(Some(&[0xf2, 0x66, 0xaf])), vec![]),
            fun("repne scasw as assembled", body(None), vec![]),
        ],
        2,
        &hooks,
    );
}

/// The instruction as the target of a branch back: three passes over S and D, two pairs
/// each time until the fifth pair stops the third pass.
fn looped() -> Asm {
    b(|a| {
        let mut again = a.create_label();
        a.mov(esi, S as i32)?;
        a.mov(edi, D as i32)?;
        a.mov(ecx, 2)?;
        a.mov(ebx, 3)?;
        a.set_label(&mut again)?;
        a.repe().cmpsb()?;
        a.lea(ecx, dword_ptr(ecx + 2))?;
        a.dec(ebx)?;
        a.jnz(again)?;
        a.ret()
    })
}

/// A spin check on the instruction's own block, every time its head runs. Passes one and two
/// compare two equal pairs each (ecx 2 -> 0, then lea makes it 2 again), the third stops at
/// its first pair, 0x58 - 0x59, with ecx = 1: esi and edi 5 on, ecx = 1 + 2, ebx = 0, and
/// the flags are dec's (zero, even parity) with the compare's borrow, which dec keeps: 0x45.
/// The head runs once for each compare, 2 + 2 + 1 times: the block goes back to its head only
/// when another compare follows, and comes in from outside with ecx not 0 each time. (A loop
/// that went back after every compare would run it 3 + 3 + 1 times: once more, for the
/// head's test of ecx, each time the count runs out.)
#[test]
fn tc_rep_compare_branched_back_to() {
    let oracle = |_: &str, _: usize, c: &Out, i: &Out| {
        wrong(
            c,
            i,
            &[(ECX, 3), (EBX, 0), (ESI, S + 5), (EDI, D + 5)],
            0x45,
        )
    };
    let hooks = Hooks {
        prep: &|_, ctx| texts(ctx),
        oracle: &oracle,
    };
    check_hooked(
        "tc_rep_compare_branched_back_to",
        vec![Fun {
            spin: Some((true, 5)),
            ..fun("three passes", looped(), vec![])
        }],
        2,
        &hooks,
    );
}

/// The function entered at the instruction's block (tc's dispatch enters at any block), with
/// the state of the run: esi at S2 and edi at D (not the pointers the function's start
/// sets), ebx = 1 for one pass, and flags in the Context. After the instruction, lea adds 2
/// to ecx and dec makes ebx 0: zero, even parity, and CF as the instruction left it.
#[test]
fn tc_rep_compare_entered_at_its_block() {
    // ecx and the flags in; ecx, esi, edi and the flags out.
    let rows: [(u32, Flags, [u32; 4]); 4] = [
        // Nothing compared: the borrow it came in with is still there after dec (0x45),
        (0, Flags::CF | Flags::PF | Flags::SF, [2, S2, D, 0x45]),
        // and so is no borrow (0x44).
        (0, Flags::PF | Flags::SF, [2, S2, D, 0x44]),
        // Stops at the fifth pair, 0x58 - 0x59: a borrow it didn't come in with, 3 left.
        (8, Flags::PF | Flags::ZF, [5, S2 + 5, D + 5, 0x45]),
        // Four equal pairs, the count runs out on 0x64 - 0x64: the borrow it came in with
        // is gone.
        (
            4,
            Flags::CF | Flags::PF | Flags::SF,
            [2, S2 + 4, D + 4, 0x44],
        ),
    ];
    // Each row with the scheduler's mode both ways (the harness: k & 1).
    let row = |k: usize| rows[k / 2 % 4];
    let prep = |k: usize, ctx: &mut Context| {
        texts(ctx);
        let (count, flags, _) = row(k);
        let r = &mut ctx.cpu.regs;
        (r.esi, r.edi, r.ecx, r.ebx) = (S2, D, count, 1);
        ctx.cpu.flags = flags;
    };
    let oracle = |_: &str, k: usize, c: &Out, i: &Out| {
        let (_, _, [count, src, dst, flags]) = row(k);
        wrong(
            c,
            i,
            &[(ECX, count), (EBX, 0), (ESI, src), (EDI, dst)],
            flags,
        )
    };
    let hooks = Hooks {
        prep: &prep,
        oracle: &oracle,
    };
    check_hooked(
        "tc_rep_compare_entered_at_its_block",
        vec![Fun {
            enter: 1,
            ..fun("entered at the instruction", looped(), vec![])
        }],
        8,
        &hooks,
    );
}

/// How many branches of a function's text go to a label at or above them: its loops.
fn back_edges(f: &str) -> usize {
    let mut seen: Vec<&str> = Vec::new();
    let mut n = 0;
    for line in f.lines() {
        if !line.starts_with(' ')
            && let Some(l) = line.strip_suffix(':')
        {
            seen.push(l);
            continue;
        }
        for t in line.split("label %").skip(1) {
            let t = t
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
                .next()
                .unwrap();
            if seen.contains(&t) {
                n += 1;
            }
        }
    }
    n
}

/// The instruction's block is a loop that can leave early (its back edge needs both the
/// compare's word and the count): no counted-loop plan of the LLVM side may take it for a
/// plain countdown. In each function the only loop is the block itself, with no second copy
/// and no vector load, and with nothing a plan would add: no range test before it
/// (llvm_ranges.rs: `%range`), no counted guard (llvm_counted.rs: `b<n>_stream`), no rows
/// check (llvm_rows.rs: `b<n>_rows`).
///
/// Those plans are made only for a function with a fixed x87 window (llvm.rs: `ranges::loops`
/// under EntryMode::Fixed), which the four integer functions don't have: the planner never
/// reads them. The fifth case is the one it does read, the instruction's block entered from
/// one block before it, after x87 code, and it must find no plan there either.
#[test]
fn tc_rep_compare_has_no_loop_plan() {
    // The case, then the ecx, esi, edi and flags it must leave.
    type Row = (&'static str, Asm, [u32; 4]);
    let rows: [Row; 4] = [
        // The fifth pair differs, 0x58 - 0x59 = 0xff: borrow, negative, even parity.
        (
            "repe cmpsb",
            b(|a| {
                a.mov(esi, S as i32)?;
                a.mov(edi, D as i32)?;
                a.mov(ecx, 8)?;
                a.repe().cmpsb()?;
                a.ret()
            }),
            [3, S + 5, D + 5, 0x85],
        ),
        // 'o' is the fifth byte of "hello": 0x6f - 0x6f, zero.
        (
            "repne scasb",
            b(|a| {
                a.mov(esi, S as i32)?;
                a.mov(edi, T as i32)?;
                a.mov(ecx, 8)?;
                a.mov(eax, 0x6f)?;
                a.repne().scasb()?;
                a.ret()
            }),
            [3, S, T + 5, 0x44],
        ),
        // "abcd" equals eax, then "Xfgh": 0x64636261 - 0x68676658 = 0xfbfbfc09: borrow,
        // negative, the low byte 0x09 has two bits (even parity), no overflow.
        (
            "repe scasd",
            b(|a| {
                a.mov(esi, S as i32)?;
                a.mov(edi, S as i32)?;
                a.mov(ecx, 2)?;
                a.mov(eax, 0x6463_6261)?;
                a.repe().scasd()?;
                a.ret()
            }),
            [0, S, S + 8, 0x85],
        ),
        // The first dwords are equal ("abcd"): stops there, 1 left.
        (
            "repne cmpsd",
            b(|a| {
                a.mov(esi, S as i32)?;
                a.mov(edi, D as i32)?;
                a.mov(ecx, 2)?;
                a.cmp(ecx, 9)?;
                a.repne().cmpsd()?;
                a.ret()
            }),
            [1, S + 4, D + 4, 0x44],
        ),
    ];
    let want: Vec<(&str, [u32; 4])> = rows.iter().map(|r| (r.0, r.2)).collect();
    let cases: Vec<Fun> = rows
        .into_iter()
        .map(|(name, body, _)| fun(name, body, vec![]))
        .collect();
    let oracle = |name: &str, _: usize, c: &Out, i: &Out| {
        let [count, src, dst, flags] = want.iter().find(|r| r.0 == name).unwrap().1;
        wrong(c, i, &[(ECX, count), (ESI, src), (EDI, dst)], flags)
    };
    let hooks = Hooks {
        prep: &|_, ctx| texts(ctx),
        oracle: &oracle,
    };
    check_ir(
        "tc_rep_compare_has_no_loop_plan",
        cases,
        2,
        &hooks,
        false,
        plain_loops,
    );
    // As the first row, after `fld1; fstp st(0)`: x87 code that leaves the stack's depth as
    // it came in.
    let windowed = b(|a| {
        a.fld1()?;
        a.fstp(st0)?;
        a.mov(esi, S as i32)?;
        a.mov(edi, D as i32)?;
        a.mov(ecx, 8)?;
        a.repe().cmpsb()?;
        a.ret()
    });
    let oracle = |_: &str, _: usize, c: &Out, i: &Out| {
        wrong(c, i, &[(ECX, 3), (ESI, S + 5), (EDI, D + 5)], 0x85)
    };
    let hooks = Hooks {
        prep: &|_, ctx| texts(ctx),
        oracle: &oracle,
    };
    check_ir(
        "tc_rep_compare_has_no_loop_plan_x87",
        vec![fun("repe cmpsb after x87 code", windowed, vec![])],
        2,
        &hooks,
        false,
        windowed_loop,
    );
}

/// What a loop plan adds to a module, by name: none of it.
fn no_plan(ll: &str) {
    assert!(!ll.contains("%range"), "a range plan:\n{ll}");
    for n in 0..16 {
        for plan in ["stream", "rows"] {
            assert!(
                !ll.contains(&format!("b{n}_{plan}")),
                "a plan's b{n}_{plan}:\n{ll}"
            );
        }
    }
}

/// `tc_rep_compare_has_no_loop_plan`'s module: four functions, one loop each.
fn plain_loops(ll: &str) {
    no_plan(ll);
    assert!(!ll.contains("load <"), "a vector compare:\n{ll}");
    let loops: Vec<usize> = ll.split("\ndefine ").skip(1).map(back_edges).collect();
    assert_eq!(loops, [1; 4], "loops in each function:\n{ll}");
}

/// The fifth case's module: its function has a fixed x87 window (the entry test `%fixed`), so
/// the planner read it, and each copy of it has the block's own loop and no other.
fn windowed_loop(ll: &str) {
    assert!(
        ll.contains("br i1 %fixed, "),
        "no fixed x87 window, so no planner:\n{ll}"
    );
    no_plan(ll);
    let loops: Vec<usize> = ll.split("\ndefine ").skip(1).map(back_edges).collect();
    assert!(
        loops.contains(&1) && loops.iter().all(|&n| n <= 1),
        "loops in each function, {loops:?}:\n{ll}"
    );
}

/// Where the called leaf of the two tests below is.
const LEAF: u32 = CODE + SPAN;

/// A function that calls the leaf at LEAF, then `add ebx, 1`, which writes every flag: the
/// leaf's flags are dead on that return (llvm_indirect.rs dead_returns), so the leaf's code
/// may leave them out there and must build them for any other return. Both lowered and
/// installed in a new Context's memory: the Context, the leaf's blocks, the caller's module
/// and the leaf's own.
fn linked(leaf: Asm) -> (Context, usize, String, String) {
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let regions = [
        install_leaf(
            &mut ctx,
            CODE,
            b(|a| {
                a.call(LEAF as u64)?;
                a.add(ebx, 1)?;
                a.ret()
            }),
        ),
        install_leaf(&mut ctx, LEAF, leaf),
    ];
    let by_pc: HashMap<u32, &ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let emit = |r| llvm::module_tc_linked(r, &by_pc, &resolve, false, &plan).0;
    let (calling, called) = (emit(&regions[0]), emit(&regions[1]));
    (ctx, regions[1].blocks.len(), calling, called)
}

/// The leaf from its own entry (so its return is no dead one and it must hand back every
/// flag), compiled and interpreted from the same start: both ends, which agree.
fn run_leaf(ctx: &mut Context, m: &Loaded, prep: &dyn Fn(&mut Context)) -> [Out; 2] {
    let reset = |ctx: &mut Context| {
        init(ctx, 2);
        ctx.depth = 2;
        ctx.unwinding = false;
        prep(ctx);
    };
    reset(ctx);
    let pc = interp_until(ctx, LEAF, 10_000, Some(DONE)).unwrap();
    let i = out(ctx, pc);
    reset(ctx);
    let pc = runtime::tcir::enter(ctx, LEAF, LEAF, m.fns[1]);
    let c = out(ctx, pc);
    assert_eq!(c.ret, DONE, "the leaf returns");
    let bad = diff(&c, &i, ARITH);
    assert!(bad.is_empty(), "the leaf alone: {bad:?}");
    [c, i]
}

/// The leaf through its caller, against the interpreter, in both scheduler modes: the
/// Context's ecx, esi, edi are the leaf's, and ebx and the flags the caller's add:
/// 0x7fff_ffff + 1 = 0x8000_0000, negative, overflow, a low byte of 0 (even parity): 0x884.
fn run_caller(ctx: &mut Context, m: &Loaded, prep: &dyn Fn(&mut Context), want: [u32; 3]) {
    for parallel in [0, 1] {
        unsafe { *m.parallel = parallel };
        let interpreted = check_linked_call(ctx, m, CODE, DONE, |ctx| {
            prep(ctx);
            ctx.cpu.regs.ebx = 0x7fff_ffff;
        });
        assert!(
            !interpreted,
            "parallel {parallel}: the leaf was interpreted"
        );
        let r = &ctx.cpu.regs;
        assert_eq!(
            ([r.ecx, r.esi, r.edi], r.ebx, ctx.cpu.flags.bits() & ARITH),
            (want, 0x8000_0000, 0x884),
            "through the caller, parallel {parallel}"
        );
    }
}

/// A leaf with x87 code, the compare and a bare ret: llvm_leaf.rs split_returns gives the edge
/// that carries the last compare's flags a ret block of its own (the block after the leaf's
/// three: `b3`), and the edge from the head's test of ecx keeps the first one. The x87 stack
/// is as it came in but for the register `fstp st(0)` popped.
#[test]
fn tc_rep_compare_in_an_x87_leaf() {
    let _serial = crate::tests_exec::serial();
    let (mut ctx, blocks, calling, called) = linked(b(|a| {
        a.fld1()?;
        a.fstp(st0)?;
        a.cmp(edx, 2)?;
        a.repe().cmpsb()?;
        a.ret()
    }));
    assert_eq!(blocks, 3);
    assert!(
        called.contains("\nb3:\n") && !called.contains("\nb4:\n"),
        "one more ret block:\n{called}"
    );
    let support = stubs(&BTreeSet::from([LEAF]));
    let name = "tc_rep_compare_in_an_x87_leaf";
    let Some(m) = load_modules(&[&calling, &called, &support], name, &[CODE, LEAF]) else {
        return;
    };
    // esi, edi, ecx and edx (compared with 2 first) in; ecx, esi, edi and the flags out.
    let rows: [([u32; 4], [u32; 4]); 4] = [
        // The fifth pair, 0x58 - 0x59 = 0xff: borrow, negative, even parity. Before it
        // 5 - 2 = 3: even parity alone.
        ([S, D, 8, 5], [3, S + 5, D + 5, 0x85]),
        // Equal to the end: zero, even parity. Before it 1 - 2 = -1: 0x85.
        ([S, S2, 8, 1], [0, S + 8, S2 + 8, 0x44]),
        // Nothing compared: the flags of 1 - 2 stay, and those of 2 - 2.
        ([S, D, 0, 1], [0, S, D, 0x85]),
        ([S, D, 0, 2], [0, S, D, 0x44]),
    ];
    for ([src, dst, count, d], [count_out, src_out, dst_out, flags]) in rows {
        let prep = |ctx: &mut Context| {
            texts(ctx);
            let r = &mut ctx.cpu.regs;
            (r.esi, r.edi, r.ecx, r.edx) = (src, dst, count, d);
        };
        init(&mut ctx, 2);
        prep(&mut ctx);
        let start = out(&ctx, 0);
        for parallel in [0, 1] {
            unsafe { *m.parallel = parallel };
            let [c, i] = run_leaf(&mut ctx, &m, &prep);
            let bad = wrong(
                &c,
                &i,
                &[(ECX, count_out), (ESI, src_out), (EDI, dst_out)],
                flags,
            );
            assert!(bad.is_empty(), "count {count}, edx {d}: {bad:?}");
            // TOP, the live registers and the control word.
            let top = start.fpu.0;
            assert_eq!(
                (c.fpu.0, &c.fpu.1[top..], c.fpu.2),
                (top, &start.fpu.1[top..], start.fpu.2),
                "count {count}, edx {d}: the x87 stack"
            );
        }
        run_caller(&mut ctx, &m, &prep, [count_out, src_out, dst_out]);
    }
}

/// An integer leaf that ends in a scan and a bare ret (strlen's shape): on its ret block,
/// llvm_leaf.rs delay_flags builds the scan's flags again from the byte it carries there
/// (`%b2_saved`), eax and the word it came in with (`%b2_raw`), and only for a return that
/// isn't the dead one. The edge from the head's test of ecx hands on the flags it has.
#[test]
fn tc_rep_scan_in_an_integer_leaf() {
    let _serial = crate::tests_exec::serial();
    let (mut ctx, blocks, calling, called) = linked(b(|a| {
        a.cmp(edx, 2)?;
        a.repne().scasb()?;
        a.ret()
    }));
    assert_eq!(blocks, 3);
    for phi in [
        "%b2_saved = phi i32",
        "%b2_raw = phi i32",
        "%b2_back = phi i1",
    ] {
        assert!(called.contains(phi), "no {phi}:\n{called}");
    }
    let support = stubs(&BTreeSet::from([LEAF]));
    let name = "tc_rep_scan_in_an_integer_leaf";
    let Some(m) = load_modules(&[&calling, &called, &support], name, &[CODE, LEAF]) else {
        return;
    };
    // ecx, eax and edx (compared with 2 first) in, edi at T; ecx, edi and the flags out.
    let rows: [([u32; 3], [u32; 3]); 4] = [
        // strlen("hello"): six bytes scanned from a count of -1, the last one al's 0:
        // zero, even parity. Before it 1 - 2 = -1: borrow, negative, even parity.
        ([!0, 0xffff_ff00, 1], [0xffff_fff9, T + 6, 0x44]),
        // 'z' isn't in "hel": the count runs out on 0x7a - 0x6c = 0x0e, three bits: no
        // flag at all.
        ([3, 0x7a, 1], [0, T + 3, 0]),
        // Nothing scanned: the flags of 1 - 2 stay, and those of 2 - 2.
        ([0, 0, 1], [0, T, 0x85]),
        ([0, 0, 2], [0, T, 0x44]),
    ];
    for ([count, acc, d], [count_out, dst_out, flags]) in rows {
        let prep = |ctx: &mut Context| {
            texts(ctx);
            let r = &mut ctx.cpu.regs;
            (r.esi, r.edi, r.ecx, r.eax, r.edx) = (S, T, count, acc, d);
        };
        for parallel in [0, 1] {
            unsafe { *m.parallel = parallel };
            let [c, i] = run_leaf(&mut ctx, &m, &prep);
            let bad = wrong(
                &c,
                &i,
                &[(EAX, acc), (ECX, count_out), (ESI, S), (EDI, dst_out)],
                flags,
            );
            assert!(bad.is_empty(), "count {count}, edx {d}: {bad:?}");
        }
        run_caller(&mut ctx, &m, &prep, [count_out, S, dst_out]);
    }
}
