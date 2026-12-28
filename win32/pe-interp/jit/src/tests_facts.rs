//! facts.rs (deusex-web issue 2972): each fact on a small function, strict and private frame.
//! The functions are x86 through tc's front end (`tcfn::form`, `lower`), as tc makes them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use iced_x86::IcedError;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::facts::*;
use crate::front::{self, Formed};
use crate::ir::{self, Bin, Op, Region, V};
use crate::tests_tcexec_fns::{
    CODE, DATA, DATA_LEN, DONE, STACK, assemble, b, blocks_of, diff, init, interp_until, out,
};

const F: u32 = 0x1000;
const G: u32 = 0x2000;
/// No function is there.
const NOWHERE: u32 = 0x9000;

pub const STRICT: Options = Options {
    mode: Mode::Strict,
    div_side: false,
    table_side: true,
    callee_keeps: false,
    pointer: POINTER_UNKNOWN,
    pointer_flags: true,
    fault_flags: true,
    pointer_tails: false,
    pointer_regs: POINTER_REGS_UNKNOWN,
    pointer_pass: POINTER_PASS_UNKNOWN,
    pops: false,
};
const PRIVATE: Options = Options {
    mode: Mode::Private,
    ..STRICT
};

pub type Body = fn(&mut CodeAssembler) -> Result<(), IcedError>;

/// The function `body` assembles to at `pc`; `extra`: more block starts; `with`: the front
/// end's settings.
pub fn region_with(
    pc: u32,
    body: Body,
    extra: &[u32],
    with: impl FnOnce(Formed) -> Formed,
) -> Region {
    let code = assemble(&b(body), pc, "facts");
    let blocks = blocks_of(&code, pc, extra);
    let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
    let f = with(front::tcfn::form(pc, &refs).unwrap());
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();
    r
}

pub fn region(pc: u32, body: Body) -> Region {
    region_with(pc, body, &[], |f| f)
}

/// The addresses of `body`'s instructions at `pc`, without the int3 that pad the end.
pub fn ips(pc: u32, body: Body) -> Vec<u32> {
    let code = assemble(&b(body), pc, "facts");
    let blocks = blocks_of(&code, pc, &[]);
    blocks.iter().flat_map(|b| &b.1).map(|i| i.ip32()).collect()
}

fn facts(regions: &[Region], opt: Options) -> Facts {
    let facts = analyze(&regions.iter().collect::<Vec<_>>(), opt, &|_| None);
    checked(&facts);
    // The backward pass over registers against the forward one: a use the forward rule finds is
    // a use. The forward rule goes by whole registers and takes a mask for a read (`mov al, 1`
    // keeps the rest of eax by one), so this holds where no function masks a register.
    let masks = regions.iter().flat_map(|r| &r.blocks).any(|b| {
        let reg = |v: V| matches!(b.ops[v as usize], Op::Param(k) if (k as usize) < 8);
        let mask = |v: V| matches!(b.ops[v as usize], Op::Const(_));
        b.ops.iter().any(
            |op| matches!(*op, Op::Bin(Bin::And, x, y) if reg(x) && mask(y) || reg(y) && mask(x)),
        )
    });
    for (pc, f) in facts.funcs.iter().filter(|(_, f)| f.lost().is_none()) {
        if !masks && f.sum.cleanup != Cleanup::NoReturn {
            assert_eq!(f.sum.reads & !f.sum.live, 0, "{pc:x}: read and not live");
        }
    }
    facts
}

/// What holds of any facts: the backward pass over a function's blocks agrees with the forward
/// one, and a call site the front end found the flags dead at has no reader after it.
fn checked(facts: &Facts) {
    for (pc, f) in &facts.funcs {
        let s = f.sum;
        if f.flags_why != Some(Why::Recursion) && f.flags_why != Some(Why::NotTc) {
            assert_eq!(
                f.flags_live,
                [s.flags_read, s.flags_side, s.flags_pass],
                "{pc:x}"
            );
        }
        // The backward pass over registers agrees with the forward facts: a register kept is
        // one that may come back.
        if s.cleanup != Cleanup::NoReturn && f.lost().is_none() {
            assert_eq!(s.kept & s.must_write, 0, "{pc:x}: kept and written");
        }
        assert_eq!(s.live, f.live.regs | f.live.exposed, "{pc:x}");
        assert_eq!(s.live_exposed, f.live.exposed & !f.live.regs, "{pc:x}");
        for (k, bits) in s
            .live_bits
            .iter()
            .enumerate()
            .filter(|(k, _)| ALL & (1 << k) != 0)
        {
            assert_eq!(s.live & (1 << k) != 0, *bits != 0, "{pc:x}: {k}");
        }
        assert_eq!(s.ret_wild & s.must_write, 0, "{pc:x}");
        for x in f.sites.iter().filter(|x| x.kind == SiteKind::Call) {
            let all = (x.after[0] | x.after[1] | x.after[2]) & ARITH;
            assert!(!x.flags_dead || all == 0, "{:x}: {all:x}", x.at);
            assert!(!x.flags_carry_only || all & !1 == 0, "{:x}: {all:x}", x.at);
        }
    }
}

/// One function alone: its facts, strict and private.
fn both(body: Body) -> (FuncFacts, FuncFacts) {
    let r = [region(F, body)];
    (
        facts(&r, STRICT).funcs[&F].clone(),
        facts(&r, PRIVATE).funcs[&F].clone(),
    )
}

fn kept(f: &FuncFacts, k: usize) -> bool {
    f.sum.kept & (1 << k) != 0
}

#[test]
fn save_and_restore_is_private_only() {
    // The pop is in another block than the push: within one block the front end hands the
    // pushed value to the pop itself, and there is no load to trust or not.
    let (s, p) = both(|a| {
        let mut l = a.create_label();
        a.push(ebx)?;
        a.mov(ebx, 1u32)?;
        a.jecxz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.pop(ebx)?;
        a.ret()
    });
    assert_eq!(s.sum.cleanup, Cleanup::Known(0));
    assert_eq!(p.sum.cleanup, Cleanup::Known(0));
    // Strict doesn't trust the load that pops it.
    assert!(!kept(&s, EBX));
    assert_eq!(s.reg_why[EBX], Some(Why::Memory));
    assert!(!s.sum.contract());
    assert!(kept(&p, EBX));
    assert!(p.sum.contract());
    // Untouched registers are kept either way; eax too here.
    assert_eq!(s.sum.kept, ALL & !(1 << EBX));
    assert_eq!(p.sum.kept, ALL);
    // The one a run-time check of the rule compares.
    assert_eq!(p.sum.guarded, 1 << EBX);
    assert_eq!(s.sum.guarded, 0);
    // Saving it isn't reading it (private); strict sees a store of it. ecx is the branch's.
    assert_eq!(p.sum.reads, 1 << 1);
    assert_eq!(s.sum.reads, 1 << EBX | 1 << 1);
    assert_eq!(p.sum.live, 1 << 1);
    assert_eq!(s.sum.live, 1 << EBX | 1 << 1);
    // It comes back (private: shown; strict: out of memory, so it may), the rest untouched.
    assert_eq!(p.sum.must_write, 0);
    assert_eq!(s.sum.must_write, 0);
    // In one block the front end forwards it, and strict keeps it too.
    let (s, _) = both(|a| {
        a.push(ebx)?;
        a.mov(ebx, 1u32)?;
        a.pop(ebx)?;
        a.ret()
    });
    assert!(kept(&s, EBX));
    assert_eq!(s.sum.guarded, 0);
}

#[test]
fn strict_keeps_by_arithmetic() {
    let (s, p) = both(|a| {
        a.add(ebx, 8i32)?;
        a.mov(ecx, ebx)?;
        a.sub(ebx, 8i32)?;
        a.mov(eax, dword_ptr(ecx))?;
        a.ret()
    });
    for f in [&s, &p] {
        assert!(f.sum.contract());
        assert_eq!(f.sum.kept, ALL & !0b11);
        assert_eq!(f.sum.guarded, 0);
        // ebx is used (the load's address); it is the same at every block boundary.
        assert_eq!(f.sum.reads, 1 << EBX);
        assert_eq!(f.sum.may_write, 0b11);
    }
}

#[test]
fn ret_n() {
    let (s, p) = both(|a| a.ret_1(8u32));
    assert_eq!(s.sum.cleanup, Cleanup::Known(8));
    assert_eq!(p.sum.cleanup, Cleanup::Known(8));
    assert!(s.sum.contract());
}

#[test]
fn returns_that_disagree() {
    let (s, p) = both(|a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.ret_1(4u32)?;
        a.set_label(&mut l)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.lost(), Some(Why::ReturnsDisagree));
        assert!(!f.sum.contract());
        // The registers are still what they were at each return.
        assert_eq!(f.sum.kept, ALL);
    }
}

#[test]
fn loop_that_moves_esp() {
    let (s, p) = both(|a| {
        let mut l = a.create_label();
        a.set_label(&mut l)?;
        a.push(eax)?;
        a.dec(ecx)?;
        a.jnz(l)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.lost(), Some(Why::Disagree));
        // The loop's block is the entry: esp differs between the entry and the back edge.
        assert_eq!(f.blocks[0].esp, None);
        assert_eq!(f.esp_lost, Some((F, Why::Disagree)));
    }
}

#[test]
fn dynamic_esp() {
    // Without a frame pointer nothing brings esp back.
    let (s, _) = both(|a| {
        a.sub(esp, eax)?;
        a.ret()
    });
    assert_eq!(s.lost(), Some(Why::EspDynamic));
    // With one, the cleanup is known though the blocks after the `sub` have no esp.
    let (s, p) = both(|a| {
        let mut l = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, eax)?;
        a.test(ecx, ecx)?;
        a.jz(l)?;
        a.mov(dword_ptr(ebp - 8), ecx)?;
        a.set_label(&mut l)?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.sum.cleanup, Cleanup::Known(0));
        assert_eq!(f.blocks[0].esp, Some(0));
        let after: Vec<_> = f.blocks[1..].iter().map(|b| (b.esp, b.ebp)).collect();
        assert_eq!(after, [(None, Some(-4)), (None, Some(-4))]);
        assert_eq!(f.esp_lost.map(|l| l.1), Some(Why::EspDynamic));
        // The cleanup comes from ebp by arithmetic.
        assert_eq!(f.sum.guarded & (1 << ESP), 0);
    }
    assert!(!kept(&s, EBP));
    assert!(kept(&p, EBP));
    assert_eq!(p.sum.guarded, 1 << EBP);
    // A store through the moved esp may land anywhere in the frame: the saved ebp too.
    let (_, p) = both(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, eax)?;
        a.mov(dword_ptr(esp), ecx)?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    });
    assert_eq!(p.sum.cleanup, Cleanup::Known(0));
    assert_eq!(p.reg_why[EBP], Some(Why::Memory));
    assert_eq!(p.counts.stores.stack, 1);
}

#[test]
fn and_esp() {
    let (s, _) = both(|a| {
        a.and(esp, -16i32)?;
        a.ret()
    });
    assert_eq!(s.lost(), Some(Why::AndEsp));
    let (s, p) = both(|a| {
        let mut l = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.and(esp, -16i32)?;
        a.test(ecx, ecx)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    });
    assert_eq!(s.sum.cleanup, Cleanup::Known(0));
    assert_eq!(s.esp_lost.map(|l| l.1), Some(Why::AndEsp));
    assert!(p.sum.contract());
    assert!(!s.sum.contract());
    // Aligning esp isn't exposing the frame.
    assert_eq!(p.escape, None);
}

#[test]
fn unknown_callees() {
    let (s, p) = both(|a| {
        a.call(NOWHERE as u64)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.lost(), Some(Why::CallNotLowered(NOWHERE)));
        assert_eq!(f.sum.kept, 0);
        assert_eq!(f.reg_why[EBX], Some(Why::CallNotLowered(NOWHERE)));
        assert_eq!(f.counts.calls_direct, 1);
        assert_eq!(f.sites.len(), 1);
        assert_eq!(f.sites[0].target, Some(NOWHERE));
        assert!(f.sites[0].esp_known);
    }
    let (s, _) = both(|a| {
        a.call(eax)?;
        a.ret()
    });
    assert_eq!(s.lost(), Some(Why::IndirectCall));
    assert_eq!(s.counts.calls_indirect, 1);
    assert_eq!(s.sites[0].target, None);
    assert_eq!(s.sum.reads, ALL);
}

#[test]
fn callee_summaries_carry() {
    let regions = [
        region(F, |a| {
            a.push(5i32)?;
            a.call(G as u64)?;
            a.ret()
        }),
        region(G, |a| {
            a.mov(ebx, dword_ptr(esp + 4))?;
            a.ret_1(4u32)
        }),
    ];
    for opt in [STRICT, PRIVATE] {
        let facts = facts(&regions, opt);
        let (f, g) = (&facts.funcs[&F], &facts.funcs[&G]);
        assert_eq!(g.sum.cleanup, Cleanup::Known(4));
        // The callee popped the argument.
        assert_eq!(f.sum.cleanup, Cleanup::Known(0));
        let cont = BlockFacts {
            reached: true,
            esp: Some(0),
            ebp: None,
            // It returns with the flags it was entered with.
            flags: [0, 0, FLAGS_IN],
            flags_sibling: 0,
            returns: true,
        };
        assert_eq!(f.blocks[1], cont);
        assert_eq!(f.reg_why[EBX], Some(Why::CalleeWrites(G, EBX as u8)));
        assert_eq!(facts.root(Why::CalleeWrites(G, EBX as u8)), Why::Memory);
        assert_eq!(facts.no_contract(F), Some(Why::Memory));
        assert_eq!(f.sum.kept, ALL & !(1 << EBX));
        assert_eq!(f.sum.may_write, 1 << EBX);
    }
}

#[test]
fn self_recursion() {
    let (s, p) = both(|a| {
        let mut l = a.create_label();
        a.push(esi)?;
        a.dec(eax)?;
        a.jz(l)?;
        a.call(F as u64)?;
        a.set_label(&mut l)?;
        a.pop(esi)?;
        a.ret()
    });
    assert_eq!(s.sum.cleanup, Cleanup::Known(0));
    assert!(p.sum.contract());
    assert_eq!(p.sum.kept, ALL & !1);
    assert!(!kept(&s, ESI));
}

#[test]
fn two_function_cycle() {
    let f: Body = |a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.push(eax)?;
        a.call(G as u64)?;
        a.set_label(&mut l)?;
        a.ret()
    };
    let regions = [
        region(F, f),
        region(G, |a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.dec(eax)?;
            a.call(F as u64)?;
            a.ret_1(4u32)
        }),
    ];
    let facts1 = facts(&regions, STRICT);
    assert_eq!(facts1.funcs[&F].sum.cleanup, Cleanup::Known(0));
    assert_eq!(facts1.funcs[&G].sum.cleanup, Cleanup::Known(4));
    assert_eq!(facts1.funcs[&F].sum.kept, ALL & !1);
    assert_eq!(facts1.funcs[&G].sum.kept, ALL & !1);

    // The same caller with a callee that doesn't pop the argument: the two ways into its
    // `ret` disagree, and the callee has that from its caller.
    let regions = [
        region(F, f),
        region(G, |a| {
            a.call(F as u64)?;
            a.ret()
        }),
    ];
    let facts2 = facts(&regions, STRICT);
    assert_eq!(facts2.funcs[&F].lost(), Some(Why::Disagree));
    assert_eq!(facts2.funcs[&G].lost(), Some(Why::CalleeCleanup(F)));
    assert_eq!(facts2.no_contract(G), Some(Why::Disagree));

    // A cycle with no way out never returns: nothing to disagree about.
    let regions = [
        region(F, |a| {
            a.call(G as u64)?;
            a.ret()
        }),
        region(G, |a| {
            a.call(F as u64)?;
            a.ret_1(4u32)
        }),
    ];
    let facts3 = facts(&regions, STRICT);
    assert_eq!(facts3.funcs[&F].sum.cleanup, Cleanup::NoReturn);
    assert_eq!(facts3.funcs[&G].sum.cleanup, Cleanup::NoReturn);
    assert_eq!(facts3.funcs[&F].counts.reached, 1);
}

#[test]
fn split_region() {
    let body: Body = |a| {
        a.push(ebx)?;
        a.pop(ebx)?;
        a.ret()
    };
    let r = [region_with(F, body, &[], |f| {
        f.with_siblings(HashSet::from([F + 0x100]))
    })];
    assert!(r[0].split);
    for opt in [STRICT, PRIVATE] {
        let f = &facts(&r, opt).funcs[&F];
        assert_eq!(f.lost(), Some(Why::Split));
        assert_eq!(f.sum.kept, 0);
        assert!(f.split);
    }
}

#[test]
fn local_passed_by_address() {
    let regions = [
        region(F, |a| {
            a.push(ebx)?;
            a.push(0i32)?;
            a.lea(eax, dword_ptr(esp))?;
            a.push(eax)?;
            a.call(G as u64)?;
            a.add(esp, 8i32)?;
            a.pop(ebx)?;
            a.ret()
        }),
        region(G, |a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.mov(dword_ptr(eax), 7u32)?;
            a.ret()
        }),
    ];
    // Private frame takes the callee to stay off the caller's saved register (here it writes
    // the local beside it); strict takes nothing.
    let p = &facts(&regions, PRIVATE).funcs[&F];
    assert!(kept(p, EBX));
    assert!(!kept(&facts(&regions, STRICT).funcs[&F], EBX));
    // The frame is exposed: the local's address was stored (pushed).
    assert_eq!(p.escape, Some((F, Escape::Stored)));
    assert_eq!(p.counts.escapes, 1);
}

#[test]
fn frame_accesses_and_escapes() {
    // An argument read, a local written, the return address popped: all at known offsets,
    // and no stack address goes anywhere.
    let (s, p) = both(|a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.mov(dword_ptr(esp - 4), eax)?;
        a.mov(ecx, dword_ptr(eax))?;
        a.ret()
    });
    for f in [&s, &p] {
        let loads = Accesses {
            all: 3,
            frame: 2,
            args: 2,
            stack: 0,
        };
        assert_eq!(f.counts.loads, loads);
        assert_eq!((f.counts.ret_loads, f.counts.ret_loads_frame), (1, 1));
        assert_eq!(f.counts.stores.frame, 1);
        assert_eq!(f.counts.stores.args, 0);
        assert_eq!(f.escape, None);
    }
    // An indexed local: a stack address at an unknown offset, used at once.
    let (s, _) = both(|a| {
        a.lea(eax, dword_ptr(esp + ecx * 4 - 64))?;
        a.mov(eax, dword_ptr(eax))?;
        a.ret()
    });
    assert_eq!(s.counts.loads.stack, 1);
    assert_eq!(s.escape, None);
    // Stored through another pointer.
    let (s, _) = both(|a| {
        a.lea(eax, dword_ptr(esp - 8))?;
        a.mov(dword_ptr(ecx), eax)?;
        a.ret()
    });
    assert_eq!(s.escape, Some((F, Escape::Stored)));
    // In ecx at a call nothing is known of; in ebx it isn't an argument.
    let (s, _) = both(|a| {
        a.lea(ecx, dword_ptr(esp - 8))?;
        a.call(NOWHERE as u64)?;
        a.ret()
    });
    assert_eq!(s.escape, Some((F, Escape::Passed)));
    let (s, _) = both(|a| {
        a.lea(ebx, dword_ptr(esp - 8))?;
        a.call(NOWHERE as u64)?;
        a.ret()
    });
    assert_eq!(s.escape, None);
    // A known callee that doesn't read ecx, and one that does.
    let caller: Body = |a| {
        a.lea(ecx, dword_ptr(esp - 8))?;
        a.call(G as u64)?;
        a.ret()
    };
    let quiet = [region(F, caller), region(G, |a| a.ret())];
    assert_eq!(facts(&quiet, PRIVATE).funcs[&F].escape, None);
    let reader = [
        region(F, caller),
        region(G, |a| {
            a.mov(dword_ptr(ecx), 1u32)?;
            a.ret()
        }),
    ];
    assert_eq!(
        facts(&reader, PRIVATE).funcs[&F].escape,
        Some((F, Escape::Passed))
    );
    // Arithmetic that isn't an offset: still an address for all the analysis knows, exposed
    // once it is stored. A few bits of one are no address.
    let (s, _) = both(|a| {
        a.lea(eax, dword_ptr(esp - 8))?;
        a.shr(eax, 4u32)?;
        a.ret()
    });
    assert_eq!(s.escape, None);
    let (s, _) = both(|a| {
        a.lea(eax, dword_ptr(esp - 8))?;
        a.shr(eax, 4u32)?;
        a.mov(dword_ptr(ebx), eax)?;
        a.ret()
    });
    assert_eq!(s.escape, Some((F, Escape::Stored)));
    let (s, _) = both(|a| {
        a.lea(eax, dword_ptr(esp - 8))?;
        a.shr(eax, 28u32)?;
        a.mov(dword_ptr(ebx), eax)?;
        a.ret()
    });
    assert_eq!(s.escape, None);
    // An op the analysis doesn't follow.
    let (s, _) = both(|a| {
        a.lea(ecx, dword_ptr(esp - 8))?;
        a.xor(edx, edx)?;
        a.div(ecx)?;
        a.ret()
    });
    assert_eq!(s.escape, Some((F, Escape::Computed)));
    // esp after a callee with no cleanup is still a stack address: pushing it exposes.
    let (s, _) = both(|a| {
        a.call(NOWHERE as u64)?;
        a.lea(eax, dword_ptr(esp + 8))?;
        a.mov(dword_ptr(ebx), eax)?;
        a.ret()
    });
    assert_eq!(s.escape.map(|e| e.1), Some(Escape::Stored));
    assert_eq!(s.counts.loads.stack, 1);
}

#[test]
fn stores_between_save_and_restore() {
    // Through a pointer the analysis doesn't know: strict rejects, private accepts.
    let (s, p) = both(|a| {
        a.push(ebx)?;
        a.mov(dword_ptr(eax), ecx)?;
        a.mov(ebx, ecx)?;
        a.pop(ebx)?;
        a.ret()
    });
    assert!(!kept(&s, EBX));
    assert!(kept(&p, EBX));
    // At a known frame address over the slot: private rejects too (a byte of it is enough).
    let (_, p) = both(|a| {
        a.push(ebx)?;
        a.mov(byte_ptr(esp + 3), 5u32)?;
        a.pop(ebx)?;
        a.ret()
    });
    assert!(!kept(&p, EBX));
    assert_eq!(p.reg_why[EBX], Some(Why::Memory));
    let (_, p) = both(|a| {
        a.push(ebx)?;
        a.mov(dword_ptr(esp), 5u32)?;
        a.pop(ebx)?;
        a.ret()
    });
    assert_eq!(p.reg_why[EBX], Some(Why::Written));
    // Beside the slot: kept.
    let (_, p) = both(|a| {
        a.push(ebx)?;
        a.mov(dword_ptr(esp + 8), 5u32)?;
        a.mov(dword_ptr(esp - 4), 5u32)?;
        a.pop(ebx)?;
        a.ret()
    });
    assert!(kept(&p, EBX));
    // rep stos into the frame: any slot may be gone.
    let (_, p) = both(|a| {
        a.push(ebx)?;
        a.push(edi)?;
        a.lea(edi, dword_ptr(esp - 64))?;
        a.rep().stosd()?;
        a.pop(edi)?;
        a.pop(ebx)?;
        a.ret()
    });
    assert!(!kept(&p, EBX));
    assert_eq!(p.escape, None);
    // rep stos somewhere else: taken to miss.
    let (_, p) = both(|a| {
        a.push(ebx)?;
        a.push(edi)?;
        a.mov(edi, eax)?;
        a.rep().stosd()?;
        a.pop(edi)?;
        a.pop(ebx)?;
        a.ret()
    });
    assert!(kept(&p, EBX) && kept(&p, EDI));
    assert_eq!(p.sum.cleanup, Cleanup::Known(0));
}

#[test]
fn slots_below_a_call_are_the_callees() {
    let regions = [
        region(F, |a| {
            a.mov(dword_ptr(esp - 8), ebx)?;
            a.call(G as u64)?;
            a.mov(ebx, dword_ptr(esp - 8))?;
            a.ret()
        }),
        region(G, |a| a.ret()),
    ];
    let f = &facts(&regions, PRIVATE).funcs[&F];
    assert_eq!(f.sum.cleanup, Cleanup::Known(0));
    assert_eq!(f.reg_why[EBX], Some(Why::Memory));
}

#[test]
fn blocks_entered_by_dispatch() {
    // A call's continuation is resumed by dispatch after a call that came back elsewhere; the
    // block after the `ret` has no way in but dispatch.
    let body: Body = |a| {
        a.push(ebx)?;
        a.call(G as u64)?;
        a.pop(ebx)?;
        a.ret()?;
        a.add(esp, 4i32)?;
        a.ret()
    };
    let at = ips(F, body);
    let regions = [region(F, body), region(G, |a| a.ret())];
    let f = &facts(&regions, PRIVATE).funcs[&F];
    assert_eq!(f.counts.blocks, 3);
    assert_eq!(f.counts.cont_blocks, 1);
    assert_eq!(f.counts.unreached, 1);
    // Facts are the primary entry's: the dead block's `ret` doesn't make the returns disagree.
    assert!(f.sum.contract());
    assert_eq!(f.blocks.iter().filter(|b| !b.reached).count(), 1);
    assert_eq!(f.blocks.iter().filter(|b| b.esp == Some(-4)).count(), 1);
    assert_eq!(f.sites.len(), 1);
    assert_eq!(f.sites[0].at, at[1]);
    // Its loads are counted, with no offset: 2 pops of a return address, 1 of ebx.
    assert_eq!(f.counts.loads.all, 3);
    assert_eq!(f.counts.loads.frame, 2);
    assert_eq!(f.counts.loads.stack, 1);
}

#[test]
fn call_site_flags() {
    let regions = [
        region(F, |a| {
            let mut l = a.create_label();
            a.call(G as u64)?;
            a.xor(eax, eax)?;
            a.call(G as u64)?;
            a.jz(l)?;
            a.nop()?;
            a.set_label(&mut l)?;
            a.ret()
        }),
        region(G, |a| a.ret()),
    ];
    let f = &facts(&regions, STRICT).funcs[&F];
    let dead: Vec<bool> = f.sites.iter().map(|s| s.flags_dead).collect();
    assert_eq!(dead, [true, false]);
}

#[test]
fn tail_jumps() {
    // The store between keeps the front end from handing the push to the pop.
    let jump: Body = |a| {
        a.push(ebx)?;
        a.mov(dword_ptr(eax), ecx)?;
        a.pop(ebx)?;
        a.jmp(G as u64)
    };
    let regions = [region(F, jump), region(G, |a| a.ret_1(4u32))];
    let f = &facts(&regions, PRIVATE).funcs[&F];
    assert_eq!(f.sum.cleanup, Cleanup::Known(4));
    assert!(f.sum.contract());
    assert_eq!(f.sum.guarded, 1 << EBX);
    assert_eq!(f.counts.tails, 1);
    // The target writes a register: so does the jumping function.
    let regions = [
        region(F, jump),
        region(G, |a| {
            a.mov(esi, 1u32)?;
            a.ret()
        }),
    ];
    let facts1 = facts(&regions, PRIVATE);
    let f = &facts1.funcs[&F];
    assert_eq!(f.sum.cleanup, Cleanup::Known(0));
    assert_eq!(f.reg_why[ESI], Some(Why::CalleeWrites(G, ESI as u8)));
    assert_eq!(facts1.no_contract(F), Some(Why::Written));
    // With esp not back at the entry's, the target pops another return address's worth.
    let regions = [
        region(F, |a| {
            a.push(eax)?;
            a.jmp(G as u64)
        }),
        region(G, |a| a.ret_1(4u32)),
    ];
    assert_eq!(
        facts(&regions, STRICT).funcs[&F].sum.cleanup,
        Cleanup::Known(0)
    );
    // To no lowered function, and through a register.
    let (s, _) = both(|a| a.jmp(NOWHERE as u64));
    assert_eq!(s.lost(), Some(Why::TailNotLowered(NOWHERE)));
    let (s, _) = both(|a| a.jmp(eax));
    assert_eq!(s.lost(), Some(Why::IndirectJump));
    assert_eq!(s.sum.reads, ALL);
}

#[test]
fn jump_table() {
    let body: Body = |a| {
        a.jmp(dword_ptr(eax * 4 + 0x5000))?;
        a.mov(eax, 1u32)?;
        a.ret()?;
        a.mov(eax, 2u32)?;
        a.ret()
    };
    let at = ips(F, body);
    let arms = [at[1], at[3]];
    let r = [region_with(F, body, &arms, |f| {
        f.with_jumps(HashMap::from([(at[0], arms.to_vec())]))
    })];
    let f = &facts(&r, STRICT).funcs[&F];
    assert_eq!(f.sum.cleanup, Cleanup::Known(0));
    assert_eq!(f.counts.side_table, 1);
    assert_eq!(f.counts.reached, 3);
    assert_eq!(f.sum.kept, ALL & !1);
    // Counted as an indirect jump when the option says so.
    let lost = Options {
        table_side: false,
        ..STRICT
    };
    assert_eq!(facts(&r, lost).funcs[&F].lost(), Some(Why::IndirectJump));
}

/// H181/H182: an incomplete jump table (marked via `with_incomplete_jumps`) preserves flags on
/// its fallback exit and is NOT treated as an unreachable `table_default` by `facts`.
#[test]
fn incomplete_jump_table_is_not_table_default() {
    let body: Body = |a| {
        a.cmp(eax, 1u32)?;
        a.jmp(dword_ptr(eax * 4 + 0x5000))?;
        a.mov(eax, 1u32)?;
        a.ret()?;
        a.mov(eax, 2u32)?;
        a.ret()
    };
    let at = ips(F, body);
    let arms = [at[2], at[4]];
    let r = [region_with(F, body, &arms, |f| {
        f.with_jumps(HashMap::from([(at[1], arms.to_vec())]))
            .with_incomplete_jumps(HashSet::from([at[1]]))
    })];
    let fallback = r[0]
        .blocks
        .iter()
        .flat_map(|b| &b.ops)
        .find_map(|op| match op {
            crate::ir::Op::Br(crate::ir::Target::Out(x)) if x.incomplete => Some(x),
            _ => None,
        })
        .expect("incomplete jump must mark its fallback exit incomplete");
    assert_ne!(
        fallback.flags, 0,
        "incomplete jump fallback must keep arithmetic flags live"
    );
    let f = &facts(&r, STRICT).funcs[&F];
    assert_eq!(
        f.counts.side_table, 0,
        "incomplete jump fallback must not be treated as table_default"
    );
    assert_eq!(f.lost(), Some(Why::IndirectJump));
}

/// The case of a table that nobody found is the function's own code, not a function called at its end
/// (deusex-web issue 3429): it may read ebx and the flags, and change the x87 stack. The registers show
/// only under this mask: tc's own takes any callee behind a pointer to read them all.
#[test]
fn incomplete_jump_table_is_no_tail_call() {
    let body: Body = |a| {
        a.jmp(dword_ptr(eax * 4 + 0x5000))?;
        a.mov(eax, 1u32)?;
        a.ret()?;
        a.mov(eax, 2u32)?;
        a.ret()
    };
    let at = ips(F, body);
    let arms = [at[1], at[3]];
    let r = [region_with(F, body, &arms, |f| {
        f.with_jumps(HashMap::from([(at[0], arms.to_vec())]))
            .with_incomplete_jumps(HashSet::from([at[0]]))
    })];
    let opt = Options {
        pointer_tails: true,
        ..PRIVATE
    };
    let refs: Vec<&Region> = r.iter().collect();
    let regs = POINTER_REGS_OUTSIDE;
    let got = analyze_closed(&refs, opt, &|_| None, &|_| false, [0; 3], regs).0;
    let s = got.funcs[&F].sum;
    assert_eq!(s.flags_read & ARITH, ARITH, "the flags");
    assert_ne!(s.live & (1 << EBX), 0, "the registers");
    assert_ne!(s.x87_st & X87_UNKNOWN, 0, "the x87 stack");
}

/// A table's target that is another function: the jump to it is a tail call of that function,
/// not the way out the table never takes.
#[test]
fn jump_table_into_another_function() {
    let body: Body = |a| {
        a.jmp(dword_ptr(eax * 4 + 0x5000))?;
        a.mov(eax, 1u32)?;
        a.ret()?;
        a.mov(eax, 2u32)?;
        a.ret()
    };
    let at = ips(F, body);
    let arms = [at[1], at[3]];
    let to = vec![at[1], G, at[3]];
    let same: Body = |a| {
        a.mov(ebx, esi)?;
        a.ret()
    };
    let pops_4: Body = |a| a.ret_1(4);
    let of = |g: Body| {
        let f = region_with(F, body, &arms, |f| {
            f.with_jumps(HashMap::from([(at[0], to.clone())]))
        });
        let opt = Options {
            pops: true,
            ..STRICT
        };
        facts(&[f, region(G, g)], opt)
    };
    let f = &of(same).funcs[&F];
    assert_eq!((f.counts.side_table, f.counts.tails), (1, 1));
    assert_eq!(f.sum.cleanup, Cleanup::Known(0));
    assert_eq!(f.returns, pops::Sum::Own(0));
    assert_eq!(f.sum.kept, ALL & !(1 | 1 << EBX));
    assert_ne!(f.sum.reads & 1 << ESI, 0);
    // The arms clean up differently.
    assert_eq!(of(pops_4).funcs[&F].returns, pops::Sum::Unknown);
}

#[test]
fn divide_error() {
    let body: Body = |a| {
        a.div(ecx)?;
        a.ret()
    };
    let r = [region(F, body)];
    let f = &facts(&r, STRICT).funcs[&F];
    assert_eq!(f.lost(), Some(Why::DivideError));
    assert_eq!(f.counts.div_errors, 1);
    assert_eq!(f.reg_why[EBX], Some(Why::DivideError));
    let side = Options {
        div_side: true,
        ..STRICT
    };
    let f = &facts(&r, side).funcs[&F];
    assert_eq!(f.sum.cleanup, Cleanup::Known(0));
    assert_eq!(f.sum.kept, ALL & !0b101);
    assert_eq!(f.sum.reads, 0b111);
}

#[test]
fn traps_are_side_exits() {
    let (s, _) = both(|a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.int3()?;
        a.set_label(&mut l)?;
        a.ret()
    });
    assert_eq!(s.sum.cleanup, Cleanup::Known(0));
    assert_eq!(s.counts.side_trap, 1);
    assert!(s.sum.contract());
}

#[test]
fn return_address_elsewhere() {
    // `push addr; ret`: a jump, not this function's return.
    let (s, _) = both(|a| {
        a.push(NOWHERE as i32)?;
        a.ret()
    });
    assert_eq!(s.lost(), Some(Why::RetElsewhere));
}

#[test]
fn same_facts_in_any_order() {
    let regions = [
        region(G, |a| {
            a.call(F as u64)?;
            a.ret_1(4u32)
        }),
        region(F, |a| {
            let mut l = a.create_label();
            a.test(eax, eax)?;
            a.jz(l)?;
            a.push(eax)?;
            a.call(G as u64)?;
            a.set_label(&mut l)?;
            a.ret()
        }),
    ];
    let a = facts(&regions, PRIVATE);
    let rev: Vec<&Region> = regions.iter().rev().collect();
    let b = analyze(&rev, PRIVATE, &|_| None);
    assert_eq!(a.funcs.len(), 2);
    for (pc, f) in &a.funcs {
        assert_eq!(f.sum, b.funcs[pc].sum);
        assert_eq!(f.blocks, b.funcs[pc].blocks);
        assert_eq!(f.counts, b.funcs[pc].counts);
    }
}

/// The incoming flags one function alone reads, shows a side exit and returns with.
fn flags_of(body: Body) -> (u32, u32, u32) {
    let s = both(body).0.sum;
    (s.flags_read, s.flags_side, s.flags_pass)
}

const CF: u32 = 1;
const ZF: u32 = 1 << 6;

#[test]
fn incoming_flags() {
    // Overwritten before the return: killed.
    let (s, p) = both(|a| {
        a.xor(eax, eax)?;
        a.ret()
    });
    assert!(s.sum.kills_flags() && p.sum.kills_flags());
    assert_eq!(s.sum.flags_used(), DF);
    assert_eq!(s.flags_why, None);
    // Nothing writes them: the return has them all.
    let (s, _) = both(|a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.ret()
    });
    assert_eq!(s.sum.flags_pass, FLAGS_IN);
    assert_eq!(s.sum.flags_read, 0);
    assert!(!s.sum.kills_flags());
    assert_eq!(s.flags_why, Some(Why::FlagReturned));
    // Read by a branch, and by an add with carry.
    let (s, _) = both(|a| {
        let mut l = a.create_label();
        a.jz(l)?;
        a.xor(eax, eax)?;
        a.set_label(&mut l)?;
        a.ret()
    });
    assert_eq!(s.sum.flags_read, ZF);
    assert_eq!(s.sum.flags_pass, FLAGS_IN);
    assert_eq!(s.flags_why, Some(Why::FlagRead));
    // The carry out is the carry in where the sum wraps: read, and still there at the return.
    assert_eq!(
        flags_of(|a| {
            a.adc(eax, 0i32)?;
            a.ret()
        }),
        (CF, 0, CF | DF)
    );
    // A shift by cl of zero leaves the flags as they were: not a read.
    assert_eq!(
        flags_of(|a| {
            a.shr(edx, cl)?;
            a.or(eax, edx)?;
            a.ret()
        }),
        (0, 0, DF)
    );
    // inc leaves the carry.
    assert_eq!(
        flags_of(|a| {
            a.inc(eax)?;
            a.ret()
        }),
        (0, 0, CF | DF)
    );
    // Overwritten on one path only.
    assert_eq!(
        flags_of(|a| {
            let mut l = a.create_label();
            a.jecxz(l)?;
            a.cmp(eax, ebx)?;
            a.set_label(&mut l)?;
            a.ret()
        }),
        (0, 0, FLAGS_IN)
    );
    // Stored.
    assert_eq!(
        flags_of(|a| {
            a.pushfd()?;
            a.pop(eax)?;
            a.test(eax, eax)?;
            a.ret()
        })
        .0 & ARITH,
        ARITH
    );
    // The direction flag: read by a rep, set by cld.
    let (read, _, pass) = flags_of(|a| {
        a.rep().movsd()?;
        a.ret()
    });
    assert_eq!((read, pass), (DF, FLAGS_IN));
    let (read, _, pass) = flags_of(|a| {
        a.cld()?;
        a.rep().movsd()?;
        a.test(eax, eax)?;
        a.ret()
    });
    assert_eq!((read, pass), (0, 0));
    // A trap's context shows them; after a compare they aren't the incoming ones.
    assert_eq!(
        flags_of(|a| {
            let mut l = a.create_label();
            a.jecxz(l)?;
            a.int3()?;
            a.set_label(&mut l)?;
            a.xor(eax, eax)?;
            a.ret()
        }),
        (0, FLAGS_IN, DF)
    );
    assert_eq!(
        flags_of(|a| {
            let mut l = a.create_label();
            a.test(eax, eax)?;
            a.jz(l)?;
            a.int3()?;
            a.set_label(&mut l)?;
            a.ret()
        }),
        (0, DF, DF)
    );
    // A divide error's handler gets them.
    let (read, side, pass) = flags_of(|a| {
        a.div(ecx)?;
        a.test(eax, eax)?;
        a.ret()
    });
    assert_eq!((read, side & ARITH, pass), (0, ARITH, DF));
}

#[test]
fn incoming_flags_through_calls() {
    let calls: Body = |a| {
        a.call(G as u64)?;
        a.ret()
    };
    let with = |g: Body, f: Body| {
        let regions = [region(F, f), region(G, g)];
        let facts = facts(&regions, STRICT);
        let s = facts.funcs[&F].sum;
        (
            (s.flags_read, s.flags_side, s.flags_pass),
            facts.funcs[&F].flags_why,
            facts.funcs[&F].flags_why.map(|w| facts.root(w)),
        )
    };
    // A callee that kills them.
    let kills: Body = |a| {
        a.xor(eax, eax)?;
        a.ret()
    };
    assert_eq!(with(kills, calls), ((0, 0, DF), None, None));
    // One that returns with them, and one that reads one.
    let getter: Body = |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.ret()
    };
    assert_eq!(
        with(getter, calls),
        (
            (0, 0, FLAGS_IN),
            Some(Why::FlagReturned),
            Some(Why::FlagReturned)
        )
    );
    // The caller overwrites what the getter left.
    assert_eq!(
        with(getter, |a| {
            a.call(G as u64)?;
            a.test(eax, eax)?;
            a.ret()
        })
        .0,
        (0, 0, DF)
    );
    let reader: Body = |a| {
        a.sbb(eax, eax)?;
        a.ret()
    };
    assert_eq!(
        with(reader, calls),
        (
            (CF, 0, CF | DF),
            Some(Why::CalleeFlags(G)),
            Some(Why::FlagRead)
        )
    );
    // Dead by the time of the call.
    assert_eq!(
        with(reader, |a| {
            a.cmp(eax, ebx)?;
            a.call(G as u64)?;
            a.ret()
        })
        .0,
        (0, 0, DF)
    );
    // A tail jump takes the target's.
    assert_eq!(with(reader, |a| a.jmp(G as u64)).0, (CF, 0, CF | DF));
    assert_eq!(with(getter, |a| a.jmp(G as u64)).0, (0, 0, FLAGS_IN));
    // Callees nothing is known of read whatever reaches them.
    let (s, _) = both(|a| {
        a.call(NOWHERE as u64)?;
        a.ret()
    });
    assert_eq!(s.sum.flags_read, FLAGS_IN);
    assert_eq!(s.sum.flags_pass, 0);
    assert_eq!(s.flags_why, Some(Why::CallNotLowered(NOWHERE)));
    let (s, _) = both(|a| {
        a.test(eax, eax)?;
        a.call(eax)?;
        a.ret()
    });
    assert_eq!(s.sum.flags_read, DF);
    assert!(s.sum.kills_flags());
    // The flags fact doesn't need the cleanup.
    assert_eq!(s.lost(), Some(Why::IndirectCall));
    // Recursion: from "kills" down.
    let (s, _) = both(|a| {
        let mut l = a.create_label();
        a.dec(eax)?;
        a.jz(l)?;
        a.call(F as u64)?;
        a.set_label(&mut l)?;
        a.ret()
    });
    assert_eq!((s.sum.flags_read, s.sum.flags_pass & ARITH), (0, CF));
    let (s, _) = both(|a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.dec(eax)?;
        a.call(F as u64)?;
        a.set_label(&mut l)?;
        a.ret()
    });
    assert!(s.sum.kills_flags());
}

#[test]
fn callees_that_check_their_own_returns() {
    // ebx is the caller's own across any call; esi is popped (a load); edi is set.
    let body: Body = |a| {
        a.push(esi)?;
        a.mov(esi, 1u32)?;
        a.call(NOWHERE as u64)?;
        a.call(eax)?;
        a.mov(edi, eax)?;
        a.pop(esi)?;
        a.ret()
    };
    let r = [region(F, body)];
    let own = Options {
        callee_keeps: true,
        ..STRICT
    };
    let f = &facts(&r, own).funcs[&F];
    assert_eq!(f.sum.kept & SAVED, 1 << EBX | 1 << EBP);
    assert_eq!(f.reg_why[ESI], Some(Why::Memory));
    assert!(f.reg_why[EDI].is_some());
    // Nothing is known of esp after those callees, so the cleanup stays unknown.
    assert_eq!(f.lost(), Some(Why::CallNotLowered(NOWHERE)));
    // Without the option nothing is kept after them.
    assert_eq!(facts(&r, STRICT).funcs[&F].sum.kept, 0);
    // A known callee that changes ebx: with the option, the caller still counts its own.
    let regions = [
        region(F, |a| {
            a.call(G as u64)?;
            a.ret()
        }),
        region(G, |a| {
            a.mov(ebx, 1u32)?;
            a.ret()
        }),
    ];
    let with = facts(&regions, own);
    assert_eq!(with.funcs[&F].sum.kept & SAVED, SAVED);
    assert_eq!(with.funcs[&G].sum.kept & SAVED, SAVED & !(1 << EBX));
    assert_eq!(
        facts(&regions, STRICT).funcs[&F].sum.kept & SAVED,
        SAVED & !(1 << EBX)
    );
}

#[test]
fn flags_after_a_call() {
    let g: Body = |a| a.ret();
    let after = |f: Body| {
        let regions = [region(F, f), region(G, g)];
        let facts = facts(&regions, STRICT);
        let x = facts.funcs[&F].sites[0];
        (x.after, x.cont.is_some())
    };
    // Overwritten at once.
    let (m, cont) = after(|a| {
        a.call(G as u64)?;
        a.test(eax, eax)?;
        a.ret()
    });
    assert_eq!((m, cont), ([0, 0, DF], true));
    // Read by a branch: the one bit, in whichever block the branch is.
    let (m, _) = after(|a| {
        let mut l = a.create_label();
        a.call(G as u64)?;
        a.jecxz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.jc(l)?;
        a.xor(eax, eax)?;
        a.ret()
    });
    assert_eq!(m, [CF, 0, DF]);
    // Handed to the function's own return.
    let (m, _) = after(|a| {
        a.call(G as u64)?;
        a.ret()
    });
    assert_eq!(m, [0, 0, FLAGS_IN]);
    // A trap shows them.
    let (m, _) = after(|a| {
        a.call(G as u64)?;
        a.int3()?;
        a.ret()
    });
    assert_eq!(m, [0, FLAGS_IN, 0]);
    // A second call takes them to a callee that hands them back; the first site's answer
    // goes through it.
    let (m, _) = after(|a| {
        a.call(G as u64)?;
        a.call(G as u64)?;
        a.setz(al)?;
        a.cmp(eax, ebx)?;
        a.ret()
    });
    assert_eq!(m, [ZF, 0, DF]);
    // No continuation in the function: read, for all anyone knows.
    let regions = [region(F, |a| a.call(G as u64)), region(G, g)];
    let x = facts(&regions, STRICT).funcs[&F].sites[0];
    assert_eq!((x.after, x.cont), ([FLAGS_IN, 0, 0], None));
}

#[test]
fn windows_functions_are_annotated() {
    let body: Body = |a| {
        let mut l = a.create_label();
        a.call(NOWHERE as u64)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.ret()
    };
    let r = [region(F, body)];
    let regions: Vec<&Region> = r.iter().collect();
    let at = ips(F, body)[0];
    // Nothing said: the callee reads whatever reaches it.
    let plain = analyze(&regions, STRICT, &|_| None);
    assert_eq!(plain.funcs[&F].sum.flags_read, FLAGS_IN);
    assert_eq!(plain.funcs[&F].sites[0].outside, None);
    // Said to read the direction flag only: the caller's incoming flags end there.
    let said = analyze(&regions, STRICT, &|a| (a == at).then_some(DF));
    checked(&said);
    let f = &said.funcs[&F];
    assert_eq!(
        (f.sum.flags_read, f.sum.flags_side, f.sum.flags_pass),
        (DF, 0, 0)
    );
    assert!(f.sum.kills_flags());
    // Registers and the cleanup stay unknown.
    assert_eq!(f.lost(), Some(Why::CallNotLowered(NOWHERE)));
    // The continuation reads a flag the Windows function isn't said to return.
    let x = f.sites[0];
    assert_eq!(x.outside, Some(DF));
    assert_eq!(x.reads_after(), ZF);
    // One that captures the context reads them all.
    let all = analyze(&regions, STRICT, &|_| Some(FLAGS_IN));
    assert_eq!(all.funcs[&F].sum.flags_read, FLAGS_IN);
    // Through a pointer, and at the end of a jump.
    let jumps: [Body; 2] = [|a| a.jmp(eax), |a| a.jmp(NOWHERE as u64)];
    for body in jumps {
        let r = [region(F, body)];
        let regions: Vec<&Region> = r.iter().collect();
        let f = &analyze(&regions, STRICT, &|_| Some(DF)).funcs[&F];
        assert_eq!(f.sum.flags_read, DF);
        assert!(f.sum.kills_flags());
        assert_eq!(f.sites[0].outside, Some(DF));
        assert_eq!(
            analyze(&regions, STRICT, &|_| None).funcs[&F]
                .sum
                .flags_read,
            FLAGS_IN
        );
    }
    let (s, _) = both(|a| {
        a.call(eax)?;
        a.ret()
    });
    assert_eq!(s.sum.flags_read, FLAGS_IN);
}

#[test]
fn flags_needed_at_returns() {
    const H: u32 = 0x3000;
    const K: u32 = 0x4000;
    const T: u32 = 0x5000;
    const K2: u32 = 0x6000;
    const I: u32 = 0x7000;
    const OPEN: u32 = 0x8000;
    const SF: u32 = 1 << 7;
    const OF: u32 = 1 << 11;
    let leaf: Body = |a| a.ret();
    // F reads the carry G left, then hands what H leaves to its own return.
    let f: Body = |a| {
        let mut l = a.create_label();
        a.call(G as u64)?;
        a.jc(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.call(H as u64)?;
        a.ret()
    };
    // Reads the zero flag after `at`, then overwrites them all.
    fn reader(a: &mut CodeAssembler, at: u32, jcc: u8) -> Result<(), IcedError> {
        let mut l = a.create_label();
        a.call(at as u64)?;
        match jcc {
            0 => a.jz(l)?,
            1 => a.js(l)?,
            _ => a.jo(l)?,
        }
        a.nop()?;
        a.set_label(&mut l)?;
        a.xor(eax, eax)?;
        a.ret()
    }
    let mut regions = vec![region(F, f), region(G, leaf), region(H, leaf)];
    let none = BTreeSet::new();
    let nobody = Callers {
        open: &|_| false,
        direct: &none,
        indirect: 0,
        whole: &|_| None,
    };
    let sites = ips(F, f);
    let need = |regions: &[Region], callers: &Callers| {
        let facts = facts(regions, STRICT);
        let r = return_flags(&facts, callers);
        (
            r.need
                .iter()
                .map(|(&pc, n)| (pc, *n))
                .collect::<HashMap<_, _>>(),
            r.indirect,
            r.indirect_at,
        )
    };
    let (n, indirect, _) = need(&regions, &nobody);
    assert_eq!(n[&G], (CF, Some(Reader::Call(sites[0]))));
    assert_eq!(n[&H], (0, None));
    assert_eq!(n[&F], (0, None));
    assert_eq!(indirect, 0);
    // A caller of F that reads the zero flag: H has to leave it, and G, whose carry F hands
    // on with the rest.
    regions.push(region(K, |a| reader(a, F, 0)));
    let (n, ..) = need(&regions, &nobody);
    let k = ips(K, |a| reader(a, F, 0))[0];
    assert_eq!(n[&F], (ZF, Some(Reader::Call(k))));
    assert_eq!(n[&H], (ZF, Some(Reader::Passed(sites[3]))));
    assert_eq!(n[&G], (CF | ZF, Some(Reader::Call(sites[0]))));
    // A function that ends in a jump: its target returns for it.
    regions.push(region(T, |a| a.jmp(H as u64)));
    regions.push(region(K2, |a| reader(a, T, 1)));
    let (n, ..) = need(&regions, &nobody);
    assert_eq!(n[&T].0, SF);
    assert_eq!(n[&H].0, ZF | SF);
    // A call through a pointer whose continuation reads the overflow flag: every function
    // whose address is somewhere may be its callee.
    regions.push(region(I, |a| {
        let mut l = a.create_label();
        a.call(eax)?;
        a.jo(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.xor(eax, eax)?;
        a.ret()
    }));
    regions.push(region(OPEN, leaf));
    let (n, indirect, at) = need(&regions, &nobody);
    assert_eq!((indirect, at), (OF, Some(I)));
    assert_eq!(n[&OPEN], (0, None));
    let open = Callers {
        open: &|pc| pc == OPEN || pc == G,
        ..nobody
    };
    let (n, ..) = need(&regions, &open);
    assert_eq!(n[&OPEN], (OF, Some(Reader::Indirect(I))));
    assert_eq!(n[&G], (CF | ZF | OF, Some(Reader::Call(sites[0]))));
    assert_eq!(n[&H].0, ZF | SF);
    // Code outside the regions: a direct call there, and calls through pointers.
    let direct = BTreeSet::from([H]);
    let outside = Callers {
        open: &|pc| pc == OPEN,
        direct: &direct,
        indirect: ARITH,
        whole: &|_| None,
    };
    let (n, indirect, _) = need(&regions, &outside);
    assert_eq!(n[&H], (FLAGS_IN, Some(Reader::Outside)));
    assert_eq!(n[&OPEN].0, ARITH);
    assert_eq!(indirect, ARITH);
    assert_eq!(n[&K], (0, None));
}

#[test]
fn flags_needed_through_a_jump_into_a_function() {
    const M: u32 = 0x3000;
    const K: u32 = 0x4000;
    // G's second block is jumped to from M, whose caller reads a flag: G's `ret` is the one
    // that runs.
    let g: Body = |a| {
        let mut l = a.create_label();
        a.jecxz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.ret()
    };
    let inside = ips(G, g)[2];
    assert_eq!(inside, G + 3);
    let m = region(M, |a| a.jmp((G + 3) as u64));
    let k: Body = |a| {
        let mut l = a.create_label();
        a.call(M as u64)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.xor(eax, eax)?;
        a.ret()
    };
    let regions = [region(G, g), m, region(K, k)];
    let all = facts(&regions, STRICT);
    assert_eq!(all.func_of(inside), Some(G));
    assert_eq!(all.func_of(G), Some(G));
    assert_eq!(all.func_of(NOWHERE), None);
    assert_eq!(all.funcs[&M].lost(), Some(Why::TailNotLowered(inside)));
    let none = BTreeSet::new();
    let r = return_flags(
        &all,
        &Callers {
            open: &|_| false,
            direct: &none,
            indirect: 0,
            whole: &|_| None,
        },
    );
    assert_eq!(r.need[&M].0, ZF);
    assert_eq!(r.need[&G], (ZF, Some(Reader::Jump(M))));
    // A chunk of a split function leaves them all.
    let split = [region_with(
        F,
        |a| a.ret(),
        &[],
        |f| f.with_siblings(HashSet::from([F + 0x100])),
    )];
    let r = return_flags(
        &facts(&split, STRICT),
        &Callers {
            open: &|_| false,
            direct: &none,
            indirect: 0,
            whole: &|_| None,
        },
    );
    assert_eq!(r.need[&F], (FLAGS_IN, Some(Reader::Split)));
    // What a chunk does with the word it is entered with, by block: a `ret` passes it on, a
    // jump to a sibling chunk is kept apart, and for a caller counts as a read.
    let body: Body = |a| {
        let mut l = a.create_label();
        a.jz(l)?;
        a.xor(eax, eax)?;
        a.jmp(F as u64 + 0x100)?;
        a.set_label(&mut l)?;
        a.ret()
    };
    let chunk = [region_with(F, body, &[], |f| {
        f.with_siblings(HashSet::from([F + 0x100]))
    })];
    let f = &facts(&chunk, STRICT).funcs[&F];
    let at = |pc: u32| {
        let bi = chunk[0].blocks.iter().position(|b| b.pc == pc).unwrap();
        (f.blocks[bi].flags, f.blocks[bi].flags_sibling)
    };
    let ip = ips(F, body);
    assert_eq!(at(ip[0]), ([ZF, 0, FLAGS_IN], DF));
    assert_eq!(at(ip[1]), ([0, 0, 0], DF));
    assert_eq!(at(ip[3]), ([0, 0, FLAGS_IN], 0));
    assert_eq!(f.siblings, BTreeSet::from([F + 0x100]));
    assert_eq!(
        (f.sum.flags_read, f.sum.flags_side, f.sum.flags_pass),
        (ZF | DF, 0, FLAGS_IN)
    );
    assert!(!f.returns_placed());
}

#[test]
fn flags_a_function_is_entered_with() {
    const H: u32 = 0x3000;
    const K: u32 = 0x4000;
    const T: u32 = 0x5000;
    const V: u32 = 0x6000;
    let none = BTreeSet::new();
    let nobody = Callers {
        open: &|_| false,
        direct: &none,
        indirect: 0,
        whole: &|_| None,
    };
    let entered = |facts: &Facts| {
        let need = return_flags(facts, &nobody);
        facts
            .funcs
            .keys()
            .map(|&pc| (pc, facts.flags_in(&need, pc) & ARITH))
            .collect::<BTreeMap<_, _>>()
    };
    // The C library's acos and asin: H compares, G branches on H's compare after a push and an
    // fnstcw. H's own compare kills what it is entered with.
    let f: Body = |a| {
        a.call(H as u64)?;
        a.call(G as u64)?;
        a.add(esp, 0xci32)?;
        a.ret()
    };
    let h: Body = |a| {
        let mut l = a.create_label();
        a.cmp(eax, 0x7ff0_0000i32)?;
        a.je(l)?;
        a.ret()?;
        a.set_label(&mut l)?;
        a.cmp(ecx, 0i32)?;
        a.ret()
    };
    let g: Body = |a| {
        let mut l = a.create_label();
        a.push(edx)?;
        a.fnstcw(word_ptr(esp))?;
        a.je(l)?;
        a.cmp(eax, 1i32)?;
        a.set_label(&mut l)?;
        a.pop(edx)?;
        a.ret()
    };
    let regions = [region(F, f), region(G, g), region(H, h)];
    let all = facts(&regions, STRICT);
    assert_eq!(entered(&all), BTreeMap::from([(F, 0), (G, ZF), (H, 0)]));
    assert_eq!(return_flags(&all, &nobody).need[&H].0 & ARITH, ZF);
    // cmp; call; jc: K only moves registers, so the carry it is entered with is the one read
    // after it. Nobody reads the others it returns with. (An inc leaves the carry alone, an add sets it.)
    let cmp_call: Body = |a| {
        let mut l = a.create_label();
        a.cmp(eax, ecx)?;
        a.call(K as u64)?;
        a.jc(l)?;
        a.xor(eax, eax)?;
        a.set_label(&mut l)?;
        a.xor(edx, edx)?;
        a.ret()
    };
    let moves: Body = |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.lea(eax, dword_ptr(eax + 8))?;
        a.not(eax)?;
        a.ret()
    };
    let by = |k: Body| entered(&facts(&[region(F, cmp_call), region(K, k)], STRICT));
    assert_eq!(by(moves), BTreeMap::from([(F, 0), (K, CF)]));
    let inc: Body = |a| {
        a.inc(eax)?;
        a.ret()
    };
    assert_eq!(by(inc)[&K], CF);
    let add: Body = |a| {
        a.add(eax, 1i32)?;
        a.ret()
    };
    assert_eq!(by(add)[&K], 0);
    // Through a callee that leaves the flags alone, and through a tail call: K calls T, which
    // jumps to G, which only returns.
    let regions = [
        region(F, cmp_call),
        region(K, |a| {
            a.push(esi)?;
            a.call(T as u64)?;
            a.pop(esi)?;
            a.ret()
        }),
        region(T, |a| a.jmp(G as u64)),
        region(G, moves),
    ];
    let all = facts(&regions, STRICT);
    assert_eq!(
        entered(&all),
        BTreeMap::from([(F, 0), (G, CF), (K, CF), (T, CF)])
    );
    // The same, with G reading the zero flag before it overwrites them all: nothing of the
    // caller's comes back.
    let mut read = regions.to_vec();
    read[3] = region(G, |a| {
        let mut l = a.create_label();
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.xor(eax, eax)?;
        a.ret()
    });
    assert_eq!(
        entered(&facts(&read, STRICT)),
        BTreeMap::from([(F, 0), (G, ZF), (K, ZF), (T, ZF)])
    );
    // A function without facts gets everything.
    let need = return_flags(&all, &nobody);
    assert_eq!(all.flags_in(&need, NOWHERE), FLAGS_IN);
    // Through a pointer: V's address is somewhere and it reads the carry. A function that
    // calls through a pointer reads it too, unless no flags go that way; V still does.
    let regions = [
        region(F, |a| {
            a.call(edx)?;
            a.ret()
        }),
        region(V, |a| {
            a.sbb(eax, eax)?;
            a.ret()
        }),
    ];
    let refs = regions.iter().collect::<Vec<_>>();
    for (pointer_flags, f) in [(true, CF), (false, 0)] {
        let opt = Options {
            pointer_flags,
            ..STRICT
        };
        let (all, ..) = analyze_closed(
            &refs,
            opt,
            &|_| None,
            &|pc| pc == V,
            [0; 3],
            POINTER_REGS_OUTSIDE,
        );
        assert_eq!(entered(&all), BTreeMap::from([(F, f), (V, CF)]));
        // Nobody can hand V its carry.
        let need = return_flags(&all, &nobody);
        assert_eq!(all.flags_unfed(&need, &|pc| pc == V), [(V, CF)]);
        assert_eq!(
            all.flags_unfed(&need, &|pc| pc == F).len(),
            pointer_flags as usize
        );
        assert!(all.flags_unfed(&need, &|_| false).is_empty());
    }
    // Once a direct call goes to V too, its caller can.
    let calls = region(F, |a| {
        a.call(V as u64)?;
        a.ret()
    });
    let all = facts(&[calls, regions[1].clone()], STRICT);
    let need = return_flags(&all, &nobody);
    assert_eq!(all.flags_in(&need, V) & ARITH, CF);
    assert!(all.flags_unfed(&need, &|pc| pc == V).is_empty());
}

#[test]
fn recursion_comes_down() {
    // After its call to itself F stores through edi, a frame address before the call. With a
    // private frame that store can hit the saved registers only while the callee is known to
    // keep edi: a round that takes the callee to keep it finds it doesn't, and the next one
    // that it does. The callers in the cycle take what every round allowed, and it settles.
    let f: Body = |a| {
        let (mut again, mut done) = (a.create_label(), a.create_label());
        a.push(ebx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.sub(esp, 0x20i32)?;
        a.mov(ebx, dword_ptr(esp + 0x30))?;
        a.test(ebx, ebx)?;
        a.jz(done)?;
        a.mov(esi, 3i32)?;
        a.lea(edi, dword_ptr(esp + 0x14))?;
        a.set_label(&mut again)?;
        a.push(dword_ptr(ebx))?;
        a.call(F as u64)?;
        a.add(esp, 4i32)?;
        a.mov(dword_ptr(edi), eax)?;
        a.sub(edi, 4i32)?;
        a.dec(esi)?;
        a.jg(again)?;
        a.set_label(&mut done)?;
        a.add(esp, 0x20i32)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.ret()
    };
    let (s, p) = both(f);
    for x in [&s, &p] {
        assert_eq!(x.sum.cleanup, Cleanup::Known(0));
        assert_ne!(x.lost(), Some(Why::Recursion));
        assert_eq!(x.flags_why, None);
    }
    // Strict: the store may hit the saved registers.
    assert!(!kept(&s, 3) && !kept(&s, 4) && !kept(&s, 5));
}

#[test]
fn decimal_adjusts() {
    // aas reads AF alone, which isn't followed, and sets CF; daa reads CF too and sets all
    // but OF (runtime ops/bcd.rs).
    let (s, _) = both(|a| {
        a.aas()?;
        a.ret()
    });
    assert_eq!(
        (s.sum.flags_read, s.sum.flags_side, s.sum.flags_pass),
        (0, 0, FLAGS_IN & !CF)
    );
    let (s, _) = both(|a| {
        a.daa()?;
        a.ret()
    });
    assert_eq!(
        (s.sum.flags_read, s.sum.flags_side, s.sum.flags_pass),
        (CF, 0, 1 << 11 | DF)
    );
}

#[test]
fn tail_jumps_through_pointers() {
    // A virtual thunk's jump goes to a callee as a call through a pointer does, when asked
    // for; a jump through a pointer with something pushed reads everything either way.
    let thunk: Body = |a| {
        a.mov(eax, dword_ptr(ecx))?;
        a.jmp(dword_ptr(eax + 0x30))
    };
    let pushed: Body = |a| {
        a.push(ebx)?;
        a.jmp(dword_ptr(eax))
    };
    let regions = [region(F, thunk), region(G, pushed)];
    let all = facts(&regions, STRICT);
    assert_eq!(all.funcs[&F].sum.flags_read, FLAGS_IN);
    let tails = Options {
        pointer_tails: true,
        pointer: [DF, 0, DF],
        ..STRICT
    };
    let all = facts(&regions, tails);
    let s = all.funcs[&F].sum;
    assert_eq!((s.flags_read, s.flags_side, s.flags_pass), (DF, 0, DF));
    assert_eq!(all.funcs[&G].sum.flags_read, FLAGS_IN);
}

#[test]
fn whose_return() {
    // F's last block is also a function, L: an activation of F resumed there by dispatch
    // returns from L's code, so L's return has to leave what F's caller reads.
    const H: u32 = 0x3000;
    const E: u32 = 0x4000;
    const P: u32 = 0x5000;
    let f: Body = |a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.inc(eax)?;
        a.set_label(&mut l)?;
        a.ret()
    };
    let l = ips(F, f)[3];
    let h: Body = |a| {
        let mut x = a.create_label();
        a.call(F as u64)?;
        a.jc(x)?;
        a.ret()?;
        a.set_label(&mut x)?;
        a.ret()
    };
    // E's `ret` pops the word above its return address; P's esp isn't known at its `ret`.
    let e: Body = |a| {
        a.pop(eax)?;
        a.ret()
    };
    let p: Body = |a| {
        a.call(eax)?;
        a.ret()
    };
    // T's last block is a function too, which only traps: no return of it runs for T. (`ud2`:
    // the test's block splitter takes a last `int3` for padding.)
    const T: u32 = 0x6000;
    let t: Body = |a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.ret()?;
        a.set_label(&mut l)?;
        a.ud2()
    };
    let trap = ips(T, t)[3];
    let regions = [
        region(F, f),
        region(l, |a| a.ret()),
        region(H, h),
        region(E, e),
        region(P, p),
        region(T, t),
        region(trap, |a| a.ud2()),
    ];
    let all = facts(&regions, STRICT);
    assert_eq!(all.shared_pairs(), BTreeSet::from([(l, F), (F, l)]));
    let none = BTreeSet::new();
    let r = return_flags(
        &all,
        &Callers {
            open: &|_| false,
            direct: &none,
            indirect: 0,
            whole: &|_| None,
        },
    );
    assert_eq!(r.need[&F], (CF, Some(Reader::Call(ips(H, h)[0]))));
    assert_eq!(r.need[&l], (CF, Some(Reader::Shared(F))));
    assert_eq!(r.need[&E], (FLAGS_IN, Some(Reader::Elsewhere)));
    assert_eq!(r.need[&P].0, 0);
    let placed = |pc: u32| all.funcs[&pc].returns_placed();
    assert!(placed(F) && placed(l) && placed(H));
    let returns = |pc: u32| {
        let f = &all.funcs[&pc];
        f.blocks.iter().map(|b| b.returns).collect::<Vec<_>>()
    };
    assert_eq!(returns(T), [true, true, false]);
    assert_eq!(returns(trap), [false]);
    assert!(!placed(E) && !placed(P));
    let c = all.funcs[&E].counts;
    assert_eq!((c.rets, c.rets_own, c.rets_elsewhere), (1, 0, 1));
    let c = all.funcs[&P].counts;
    assert_eq!((c.rets, c.rets_own, c.rets_elsewhere), (1, 0, 0));
}

#[test]
fn callees_through_pointers() {
    // G's address is somewhere and it writes the flags first; H's isn't and it reads them.
    const H: u32 = 0x3000;
    let f: Body = |a| {
        let mut l = a.create_label();
        a.call(G as u64)?;
        a.call(eax)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.xor(eax, eax)?;
        a.ret()
    };
    let g: Body = |a| {
        a.xor(eax, eax)?;
        a.ret()
    };
    let h: Body = |a| {
        a.adc(eax, 0)?;
        a.ret()
    };
    let regions = [region(F, f), region(G, g), region(H, h)];
    let refs: Vec<&Region> = regions.iter().collect();
    // Nothing known of the pointer's callee: it may read what G left.
    let open = facts(&regions, PRIVATE);
    assert_eq!(open.funcs[&F].sites[0].after[0] & ARITH, ARITH);
    // Only G can be called through a pointer: nobody reads G's flags (the callee through the
    // pointer overwrites them), and the continuation reads the flags of the call through it.
    let (closed, masks, rounds) = analyze_closed(
        &refs,
        PRIVATE,
        &|_| None,
        &|pc| pc == G,
        [0; 3],
        POINTER_REGS_OUTSIDE,
    );
    assert_eq!(masks, [DF, 0, DF]);
    assert_eq!(rounds, 2);
    let sites = &closed.funcs[&F].sites;
    assert_eq!(sites[0].after.map(|m| m & ARITH), [0, 0, 0]);
    assert_eq!(sites[1].after[0] & ARITH, 1 << 6);
    let nobody = BTreeSet::new();
    let callers = Callers {
        open: &|pc| pc == G,
        direct: &nobody,
        indirect: 0,
        whole: &|_| None,
    };
    let need = return_flags(&closed, &callers);
    assert_eq!(need.need[&G].0 & ARITH, 1 << 6);
    assert_eq!(need.need[&H].0 & ARITH, 0);
    // H too: it reads the carry, so a call through a pointer may.
    let (closed, masks, rounds) = analyze_closed(
        &refs,
        PRIVATE,
        &|_| None,
        &|pc| pc == G || pc == H,
        [0; 3],
        POINTER_REGS_OUTSIDE,
    );
    assert_eq!(masks, [DF | 1, 0, DF | 1]);
    assert_eq!(rounds, 2);
    assert_eq!(
        closed.funcs[&F].sites[0].after.map(|m| m & ARITH),
        [1, 0, 0]
    );
    // A function that hands the flags it got to its return passes them through the pointer.
    let pass: Body = |a| {
        a.mov(eax, 1)?;
        a.ret()
    };
    let regions = [region(F, f), region(G, g), region(H, pass)];
    let refs: Vec<&Region> = regions.iter().collect();
    let (closed, masks, _) = analyze_closed(
        &refs,
        PRIVATE,
        &|_| None,
        &|pc| pc == G || pc == H,
        [0; 3],
        POINTER_REGS_OUTSIDE,
    );
    assert_eq!(masks.map(|m| m & ARITH), [0, 0, ARITH]);
    assert_eq!(closed.funcs[&F].sites[0].after[0] & ARITH, 1 << 6);
}

#[test]
fn divide_error_contexts() {
    // The continuation divides before it writes the flags: a divide error's handler would be
    // shown what G left.
    let f: Body = |a| {
        a.call(G as u64)?;
        a.cdq()?;
        a.idiv(ecx)?;
        a.ret()
    };
    let g: Body = |a| {
        a.xor(eax, eax)?;
        a.ret()
    };
    let regions = [region(F, f), region(G, g)];
    let shown = facts(&regions, PRIVATE);
    assert_eq!(shown.funcs[&F].sites[0].after[1] & ARITH, ARITH);
    let not = Options {
        fault_flags: false,
        ..PRIVATE
    };
    let quiet = facts(&regions, not);
    assert_eq!(quiet.funcs[&F].sites[0].after[1] & ARITH, 0);
}

#[test]
fn breakpoint_contexts() {
    // The `int3` after a call that doesn't come back: a breakpoint's handler would be shown
    // what G left, unless it is said to see none of it.
    let f: Body = |a| {
        a.call(G as u64)?;
        a.int3()?;
        a.nop()?;
        a.ret()
    };
    let g: Body = |a| {
        a.xor(eax, eax)?;
        a.ret()
    };
    let regions = [region(F, f), region(G, g)];
    let shown = facts(&regions, PRIVATE);
    assert_eq!(shown.funcs[&F].sites[0].after[1] & ARITH, ARITH);
    let refs: Vec<&Region> = regions.iter().collect();
    let trap = F + 5;
    let quiet = analyze(&refs, PRIVATE, &|at| (at == trap).then_some(0));
    assert_eq!(quiet.funcs[&F].sites[0].after.map(|m| m & ARITH), [0; 3]);
}

// Registers and arguments used (C2 of the plan): live at entry, live after a return, the
// argument words.

const EAX: u8 = 1 << 0;
const ECX: u8 = 1 << 1;
const EDX: u8 = 1 << 2;

#[test]
fn zeroing_is_no_read() {
    let (s, p) = both(|a| {
        a.xor(eax, eax)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.sum.live, 0);
        assert_eq!(f.sum.reads, 0);
        assert_eq!(f.sum.must_write, EAX);
        assert_eq!(f.live.survive, ALL & !EAX);
        assert_eq!(f.sum.args, 0);
    }
    let (s, p) = both(|a| {
        a.or(eax, -1)?;
        a.sub(ecx, ecx)?;
        a.and(edx, 0)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.sum.live, 0);
        assert_eq!(f.sum.must_write, EAX | ECX | EDX);
    }
}

#[test]
fn live_at_entry() {
    // ecx and edx are read before they are written; eax is written first.
    let (s, p) = both(|a| {
        a.mov(eax, ecx)?;
        a.add(eax, edx)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.sum.live, ECX | EDX);
        assert_eq!(f.sum.must_write, EAX);
    }
    // A value that only comes back in another register is used; in its own it isn't.
    let (s, p) = both(|a| {
        a.mov(eax, ecx)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.sum.live, ECX);
        assert_eq!(f.live.survive, ALL & !EAX);
    }
    // Written on one path only: it may come back, and the other path's read counts.
    let (s, p) = both(|a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.mov(ecx, 1u32)?;
        a.set_label(&mut l)?;
        a.add(eax, ecx)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.sum.live, EAX | ECX);
        assert_eq!(f.sum.must_write, EAX);
    }
    // A way out that says nothing shows every register; that is no use.
    let (s, p) = both(|a| {
        a.mov(eax, 1u32)?;
        a.ud2()
    });
    for f in [&s, &p] {
        assert_eq!(f.sum.live, 0);
        assert_eq!(f.sum.live_side, ALL & !EAX);
    }
}

#[test]
fn room_for_a_local_is_no_read() {
    // `push ecx` makes room: the slot is written before it is read. The store of ecx is a
    // use with a strict frame only. (Two blocks: within one the front end forwards.)
    let (s, p) = both(|a| {
        let mut l = a.create_label();
        a.push(ecx)?;
        a.test(eax, eax)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.mov(dword_ptr(esp), 5u32)?;
        a.mov(edx, dword_ptr(esp))?;
        a.pop(ecx)?;
        a.ret()
    });
    assert_eq!(p.sum.live, EAX);
    assert_eq!(p.live.exposed, 0);
    assert_eq!(s.sum.live, EAX | ECX);
    assert_eq!(p.sum.must_write, ECX | EDX);
    assert!(p.live.frame.ranges().is_empty());
    // Read back before anything is stored there: a use, and ecx comes back as it was.
    let (s, p) = both(|a| {
        let mut l = a.create_label();
        a.push(ecx)?;
        a.test(eax, eax)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.mov(edx, dword_ptr(esp))?;
        a.add(edx, 1)?;
        a.pop(ecx)?;
        a.ret()
    });
    assert_eq!(p.sum.live, EAX | ECX);
    assert_eq!(s.sum.live, EAX | ECX);
    assert_eq!(p.sum.must_write, EDX);
    assert_eq!(p.live.survive & ECX, ECX);
    // A local read on a path that didn't store it: bytes of the frame used before set.
    let (_, p) = both(|a| {
        let mut l = a.create_label();
        a.sub(esp, 8)?;
        a.test(eax, eax)?;
        a.jz(l)?;
        a.mov(dword_ptr(esp), 5u32)?;
        a.set_label(&mut l)?;
        a.mov(edx, dword_ptr(esp))?;
        a.add(edx, dword_ptr(esp + 4))?;
        a.add(esp, 8)?;
        a.ret()
    });
    assert_eq!(p.live.frame.ranges(), &[(-8, 0)]);
}

#[test]
fn room_whose_address_goes_out_is_exposed() {
    // An out-parameter in a slot `push ecx` made: G gets its address and may read it.
    let f: Body = |a| {
        a.push(ecx)?;
        a.mov(eax, esp)?;
        a.push(eax)?;
        a.call(G as u64)?;
        a.add(esp, 4)?;
        a.pop(ecx)?;
        a.ret()
    };
    let g: Body = |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.mov(eax, dword_ptr(eax))?;
        a.ret()
    };
    let got = facts(&[region(F, f), region(G, g)], PRIVATE);
    let (ff, gf) = (&got.funcs[&F], &got.funcs[&G]);
    assert_eq!(gf.sum.args, 1);
    assert_eq!(gf.sum.live, 0);
    assert_eq!(ff.live.escaped, 1);
    assert_eq!(ff.live.regs, 0);
    assert_eq!(ff.live.exposed, ECX);
    assert_eq!(ff.sum.live, ECX);
    // Without the address going anywhere the slot is nobody's but F's.
    let f: Body = |a| {
        a.push(ecx)?;
        a.push(1)?;
        a.call(G as u64)?;
        a.add(esp, 4)?;
        a.pop(ecx)?;
        a.ret()
    };
    let g: Body = |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.ret()
    };
    let got = facts(&[region(F, f), region(G, g)], PRIVATE);
    assert_eq!(got.funcs[&F].sum.live, 0);
    assert_eq!(got.funcs[&F].live.escaped, 0);
    // A callee nothing is known of may take any number of arguments: it may read the slot.
    let f: Body = |a| {
        a.push(ecx)?;
        a.push(1)?;
        a.call(eax)?;
        a.pop(ecx)?;
        a.pop(ecx)?;
        a.ret()
    };
    let got = facts(&[region(F, f)], PRIVATE);
    assert_eq!(got.funcs[&F].live.exposed, ECX);
    assert_eq!(got.funcs[&F].live.regs, ALL);
}

#[test]
fn arguments_used() {
    let (s, p) = both(|a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(eax, dword_ptr(esp + 12))?;
        a.mov(dword_ptr(esp + 8), eax)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.sum.args, 0b101);
        assert!(!f.live.args_indexed);
        assert_eq!(f.live.escaped, 0);
    }
    // An argument only handed back is used too; one loaded and dropped isn't (private).
    let (s, p) = both(|a| {
        a.mov(ecx, dword_ptr(esp + 8))?;
        a.mov(eax, dword_ptr(esp + 4))?;
        a.xor(ecx, ecx)?;
        a.ret_1(8)
    });
    assert_eq!(p.sum.args, 0b01);
    assert_eq!(s.sum.args, 0b11);
    // A word stored to before it is read isn't the caller's.
    let (_, p) = both(|a| {
        let mut l = a.create_label();
        a.mov(dword_ptr(ecx), 1u32)?;
        a.mov(dword_ptr(esp + 8), edx)?;
        a.test(eax, eax)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.mov(eax, dword_ptr(esp + 8))?;
        a.add(eax, dword_ptr(esp + 4))?;
        a.ret()
    });
    assert_eq!(p.sum.args, 0b01);
    assert_eq!(p.sum.live, EAX | ECX | EDX);
    // An argument's address that goes somewhere, and an index into the arguments.
    let (_, p) = both(|a| {
        a.lea(eax, dword_ptr(esp + 4))?;
        a.mov(dword_ptr(ecx), eax)?;
        a.ret()
    });
    assert_eq!(p.live.escaped, 2);
    assert_eq!(p.sum.args, 1 << 31);
    let (_, p) = both(|a| {
        a.mov(eax, dword_ptr(esp + ecx * 4 + 4))?;
        a.ret()
    });
    assert!(p.live.args_indexed);
    assert_eq!(p.sum.args, !0);
    assert_eq!(p.live.escaped, 0);
}

#[test]
fn callee_arguments_and_registers() {
    // G uses ecx and its second argument word. F hands it edx in ecx and its own first
    // argument as the second; the first word it pushes is never read.
    let f: Body = |a| {
        a.mov(ecx, edx)?;
        a.push(dword_ptr(esp + 4))?;
        a.push(ebx)?;
        a.call(G as u64)?;
        a.add(esp, 8)?;
        a.ret()
    };
    let g: Body = |a| {
        a.mov(eax, dword_ptr(esp + 8))?;
        a.add(eax, ecx)?;
        a.ret()
    };
    let regions = [region(F, f), region(G, g)];
    for opt in [STRICT, PRIVATE] {
        let got = facts(&regions, opt);
        let (ff, gf) = (&got.funcs[&F], &got.funcs[&G]);
        assert_eq!(gf.sum.live, ECX);
        assert_eq!(gf.sum.args, 0b10);
        assert_eq!(gf.sum.must_write, EAX);
        assert_eq!(ff.sum.args, 0b01);
        assert_eq!(ff.sites[0].esp, Some(-8));
        if opt.mode == Mode::Private {
            // ebx only goes to a word nobody reads; strict sees its store.
            assert_eq!(ff.sum.live, EDX);
            assert_eq!(ff.sum.must_write, EAX | ECX);
            // The continuation reads neither argument word again.
            assert_eq!(ff.sites[0].reread & 0b11, 0);
        } else {
            assert_eq!(ff.sum.live, EDX | 1 << EBX);
        }
    }
}

#[test]
fn live_after_a_return() {
    // F uses eax and edx after G; G sets eax only, so F's own edx is what it adds.
    let f: Body = |a| {
        a.call(G as u64)?;
        a.add(eax, edx)?;
        a.ret()
    };
    let g: Body = |a| {
        a.mov(eax, 1u32)?;
        a.ret()
    };
    let h: Body = |a| {
        a.call(G as u64)?;
        a.ret()
    };
    const H: u32 = 0x3000;
    let regions = [region(F, f), region(G, g), region(H, h)];
    for opt in [STRICT, PRIVATE] {
        let got = facts(&regions, opt);
        let site = &got.funcs[&F].sites[0];
        assert_eq!(site.regs_after[0], EAX | EDX);
        assert_eq!(got.funcs[&G].sum.must_write, EAX);
        assert_eq!(got.funcs[&F].sum.live, EDX);
        // H returns with what G left: its callers' business.
        assert_eq!(got.funcs[&H].sites[0].regs_after, [0, 0, ALL]);
        assert_eq!(got.funcs[&H].sum.must_write, EAX);
        let none = BTreeSet::new();
        let nobody = Callers {
            open: &|_| false,
            direct: &none,
            indirect: 0,
            whole: &|_| None,
        };
        let (need, indirect) = return_regs(&got, &nobody, 0);
        assert_eq!(need[&G], EAX | EDX);
        assert_eq!(need[&F], 0);
        assert_eq!(indirect, 0);
        // H's address is somewhere: a caller outside may use eax after it, and so after G.
        let open = Callers {
            open: &|pc| pc == H,
            ..nobody
        };
        let (need, _) = return_regs(&got, &open, EAX);
        assert_eq!(need[&H], EAX);
        assert_eq!(need[&F], 0);
    }
}

#[test]
fn callees_through_pointers_and_registers() {
    // Nothing known of them: every register is used at the call. With the callees closed
    // over the functions whose address is somewhere, what those use.
    let f: Body = |a| {
        a.mov(ecx, esi)?;
        a.call(eax)?;
        a.ret()
    };
    let g: Body = |a| {
        a.mov(eax, ecx)?;
        a.ret()
    };
    let regions = [region(F, f), region(G, g)];
    let got = facts(&regions, PRIVATE);
    assert_eq!(got.funcs[&F].sum.live, ALL & !ECX);
    let refs = regions.iter().collect::<Vec<_>>();
    let (closed, ..) = analyze_closed(
        &refs,
        PRIVATE,
        &|_| None,
        &|pc| pc == G,
        [0; 3],
        POINTER_REGS_OUTSIDE,
    );
    checked(&closed);
    // eax is the target; esi goes in ecx; edx is what a callee outside may use.
    assert_eq!(closed.funcs[&F].sum.live, EAX | EDX | 1 << ESI);
    // G and a callee outside return with eax their own; G hands ecx and edx back.
    assert_eq!(closed.funcs[&F].sum.must_write, EAX | ECX);
}

#[test]
fn results_of_callees_outside() {
    // eax after a Windows function, and after a callee through a pointer that is no function
    // here, is the callee's: no read of what the caller had in it.
    const W: u32 = F + 2;
    let f: Body = |a| {
        a.push(1)?;
        a.call(NOWHERE as u64)?;
        a.test(eax, eax)?;
        a.mov(eax, ecx)?;
        a.ret()
    };
    let at = ips(F, f)[1];
    assert_eq!(at, W);
    let r = [region(F, f)];
    let refs = r.iter().collect::<Vec<_>>();
    let windows = |x: u32| (x == W).then_some(DF);
    let said = analyze(&refs, PRIVATE, &windows);
    checked(&said);
    // ecx after it is the callee's too: its read asks nothing of F's caller.
    assert_eq!(said.funcs[&F].sum.live, 0);
    assert_eq!(said.funcs[&F].sum.must_write, EAX | ECX | EDX);
    assert_eq!(said.funcs[&F].sites[0].regs_after[0], EAX | ECX);
    // Through a pointer, no function's address anywhere: a callee outside.
    let g: Body = |a| {
        a.call(esi)?;
        a.test(eax, eax)?;
        a.ret()
    };
    let r = [region(F, g)];
    let refs = r.iter().collect::<Vec<_>>();
    let (closed, ..) = analyze_closed(
        &refs,
        PRIVATE,
        &|_| None,
        &|_| false,
        [0; 3],
        POINTER_REGS_OUTSIDE,
    );
    // It may take register arguments in eax, ecx and edx.
    assert_eq!(closed.funcs[&F].sum.live, EAX | ECX | EDX | 1 << ESI);
    assert_eq!(closed.funcs[&F].sum.must_write, EAX | ECX | EDX);
}

#[test]
fn exposed_stays_apart_through_callers() {
    // G leaves ecx in a slot a callee nothing is known of may read; F only calls G.
    let g: Body = |a| {
        a.push(ecx)?;
        a.push(1)?;
        a.call(esi)?;
        a.pop(ecx)?;
        a.pop(ecx)?;
        a.ret()
    };
    let f: Body = |a| {
        a.call(G as u64)?;
        a.ret()
    };
    let r = [region(F, f), region(G, g)];
    let refs = r.iter().collect::<Vec<_>>();
    let (closed, ..) = analyze_closed(
        &refs,
        PRIVATE,
        &|_| None,
        &|_| false,
        [0; 3],
        POINTER_REGS_OUTSIDE,
    );
    checked(&closed);
    for pc in [F, G] {
        let s = closed.funcs[&pc].sum;
        assert_eq!(
            s.live_exposed, 0,
            "{pc:x}: ecx is a register argument's too"
        );
        assert_eq!(s.live & ECX, ECX);
    }
    // With ecx set before the call, only the slot shows it.
    let g: Body = |a| {
        a.push(ecx)?;
        a.push(1)?;
        a.xor(ecx, ecx)?;
        a.xor(eax, eax)?;
        a.xor(edx, edx)?;
        a.call(esi)?;
        a.pop(ecx)?;
        a.pop(ecx)?;
        a.ret()
    };
    let r = [region(F, f), region(G, g)];
    let refs = r.iter().collect::<Vec<_>>();
    let (closed, ..) = analyze_closed(
        &refs,
        PRIVATE,
        &|_| None,
        &|_| false,
        [0; 3],
        POINTER_REGS_OUTSIDE,
    );
    checked(&closed);
    for pc in [F, G] {
        let s = closed.funcs[&pc].sum;
        assert_eq!(s.live_exposed, ECX, "{pc:x}");
        assert_eq!(s.live & !s.live_exposed, 1 << ESI, "{pc:x}");
    }
}

#[test]
fn back_by_arithmetic_is_kept() {
    let (s, p) = both(|a| {
        let mut l = a.create_label();
        a.inc(ecx)?;
        a.test(eax, eax)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.dec(ecx)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert!(kept(f, 1));
        assert_eq!(f.sum.must_write, 0);
        assert_eq!(f.sum.live, EAX | ECX);
    }
}

#[test]
fn recursion_and_registers() {
    // F calls itself: what it uses holds through the cycle.
    let f: Body = |a| {
        let mut l = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(l)?;
        a.dec(ecx)?;
        a.call(F as u64)?;
        a.set_label(&mut l)?;
        a.mov(eax, dword_ptr(esp + 4))?;
        a.ret()
    };
    // With a private frame eax comes back as the argument word; without one a load may bring
    // back anything, the eax the function was entered with too.
    for (opt, written) in [(STRICT, 0), (PRIVATE, EAX)] {
        let got = facts(&[region(F, f)], opt);
        let s = got.funcs[&F].sum;
        assert_eq!(s.live, ECX);
        assert_eq!(s.args, 0b1);
        assert_eq!(s.must_write, written);
        assert_eq!(s.ret_wild, EAX & !written);
        // Either way eax never comes back as it was by the function's own doing.
        assert_eq!(got.funcs[&F].live.survive & EAX, 0);
    }
}

#[test]
fn x87_depth() {
    let x87 = |body: Body| {
        let (s, p) = both(body);
        let of = |f: &FuncFacts| (f.sum.x87_st, f.sum.x87_net);
        assert_eq!(of(&s), of(&p));
        of(&s)
    };
    // A load and a store with a pop: as it was.
    let kept = x87(|a| {
        a.fld(qword_ptr(esp + 4))?;
        a.fadd_2(st0, st0)?;
        a.fstp(qword_ptr(esp + 4))?;
        a.ret()
    });
    assert_eq!(kept, (0, 0));
    // A result.
    let result = x87(|a| {
        a.fld(qword_ptr(esp + 4))?;
        a.ret()
    });
    assert_eq!(result, (0, 1));
    // An argument taken off the stack.
    let pops = x87(|a| {
        a.fistp(dword_ptr(esp + 4))?;
        a.mov(eax, dword_ptr(esp + 4))?;
        a.ret()
    });
    assert_eq!(pops, (0, -1));
    // fninit sets the top.
    let init = x87(|a| {
        a.fninit()?;
        a.ret()
    });
    assert_eq!(init, (X87_OWN, 0));
    let truncates = x87(|a| {
        a.fisttp(dword_ptr(esp + 4))?;
        a.ret()
    });
    assert_eq!(truncates, (0, -1));
    // One path pushes, one doesn't.
    let apart = x87(|a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.fld1()?;
        a.set_label(&mut l)?;
        a.ret()
    });
    assert_eq!(apart, (X87_PATHS, 0));
    // A loop that pushes each time round.
    let grows = x87(|a| {
        let mut l = a.create_label();
        a.set_label(&mut l)?;
        a.fld1()?;
        a.dec(eax)?;
        a.jnz(l)?;
        a.ret()
    });
    assert_eq!(grows, (X87_PATHS, 0));
    // A divide: its error's handler.
    let divides = x87(|a| {
        a.fld1()?;
        a.xor(edx, edx)?;
        a.div(ecx)?;
        a.ret()
    });
    assert_eq!(divides, (X87_DIV, 1));
    // Through a pointer, and a callee the regions don't hold.
    let pointer = x87(|a| {
        a.call(esi)?;
        a.ret()
    });
    assert_eq!(pointer, (X87_POINTER, 0));
    let nowhere = x87(|a| {
        a.call(NOWHERE as u64)?;
        a.ret()
    });
    assert_eq!(nowhere, (X87_UNKNOWN, 0));
    let jumps = x87(|a| a.jmp(esi));
    assert_eq!(jumps, (X87_POINTER, 0));
}

#[test]
fn x87_through_callees() {
    // G returns a double; F drops it. H calls itself and G.
    const H: u32 = 0x3000;
    let g: Body = |a| {
        a.fld(qword_ptr(esp + 4))?;
        a.fsqrt()?;
        a.ret()
    };
    let f: Body = |a| {
        a.call(G as u64)?;
        a.fstp(st0)?;
        a.ret()
    };
    let h: Body = |a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.dec(eax)?;
        a.call(H as u64)?;
        a.fstp(st0)?;
        a.set_label(&mut l)?;
        a.jmp(G as u64)
    };
    let r = [region(F, f), region(G, g), region(H, h)];
    let said = facts(&r, PRIVATE);
    let of = |pc: u32| {
        let s = said.funcs[&pc].sum;
        (s.x87_st, s.x87_net)
    };
    assert_eq!(of(G), (0, 1));
    assert_eq!(of(F), (0, 0));
    assert_eq!(of(H), (0, 1));
}

#[test]
fn x87_of_windows_functions() {
    // What is said of a Windows function: it returns a double, or nothing.
    const W: u32 = F;
    let f: Body = |a| {
        a.call(NOWHERE as u64)?;
        a.fstp(st0)?;
        a.ret()
    };
    let r = [region(F, f)];
    let refs = r.iter().collect::<Vec<_>>();
    let of = |said: Facts| {
        let s = said.funcs[&F].sum;
        (s.x87_st, s.x87_net)
    };
    let math = analyze(&refs, PRIVATE, &|x| (x == W).then_some(DF | OUT_ST_PUSH));
    checked(&math);
    assert_eq!(of(math), (0, 0));
    // Nothing said of the x87: taken to leave the depth as it was, and that marked.
    let other = analyze(&refs, PRIVATE, &|x| (x == W).then_some(DF));
    assert_eq!(of(other), (X87_WINDOWS, -1));
    // The flags it is said to read are the same with the x87 bits there.
    let plain = analyze(&refs, PRIVATE, &|x| (x == W).then_some(DF | OUT_ST_SAME));
    let s = plain.funcs[&F].sum;
    let o = analyze(&refs, PRIVATE, &|x| (x == W).then_some(DF)).funcs[&F].sum;
    assert_eq!(
        (s.flags_read, s.flags_side, s.flags_pass, s.live, s.kept),
        (o.flags_read, o.flags_side, o.flags_pass, o.live, o.kept)
    );
    assert_eq!(plain.funcs[&F].sites[0].outside, Some(DF));
}

#[test]
fn x87_return_depth_in_rust_modes_terms() {
    let depth = |body: Body| {
        let (s, p) = both(body);
        assert_eq!(s.sum.x87_ret_depth(), p.sum.x87_ret_depth());
        s.sum.x87_ret_depth()
    };
    assert_eq!(depth(|a| a.ret()), Some(0));
    let result: Body = |a| {
        a.fld(qword_ptr(esp + 4))?;
        a.ret()
    };
    assert_eq!(depth(result), Some(1));
    // Less than at the entry, and not the same at every return: no depth.
    let pops: Body = |a| {
        a.fstp(qword_ptr(esp + 4))?;
        a.ret()
    };
    assert_eq!(depth(pops), None);
    let either: Body = |a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.fld1()?;
        a.set_label(&mut l)?;
        a.ret()
    };
    assert_eq!(depth(either), None);
    // Unknown callee: none.
    let calls: Body = |a| {
        a.call(eax)?;
        a.ret()
    };
    assert_eq!(depth(calls), None);
    // The same depth as at the entry, but it reads what its caller left on the stack: none.
    let peeks: Body = |a| {
        a.fld(st0)?;
        a.fstp(qword_ptr(esp + 4))?;
        a.ret()
    };
    let (s, _) = both(peeks);
    assert_eq!((s.sum.x87_st, s.sum.x87_net, s.sum.x87_low), (0, 0, -1));
    assert_eq!(depth(peeks), None);
    let adds: Body = |a| {
        a.fld1()?;
        a.faddp(st1, st0)?;
        a.ret()
    };
    assert_eq!(both(adds).0.sum.x87_low, -1);
    assert_eq!(depth(adds), None);
    // Its own values are its own: two pushed, added, one left.
    let own: Body = |a| {
        a.fld1()?;
        a.fld(qword_ptr(esp + 4))?;
        a.faddp(st1, st0)?;
        a.ret()
    };
    assert_eq!(both(own).0.sum.x87_low, 0);
    assert_eq!(depth(own), Some(1));
    // A callee that pops its caller's value (`_ftol`'s shape) has no depth; a caller that
    // pushed that value has one, and one that hands on its own caller's has none.
    const H: u32 = 0x3000;
    let g: Body = |a| {
        a.fistp(dword_ptr(esp + 4))?;
        a.mov(eax, dword_ptr(esp + 4))?;
        a.ret()
    };
    let f: Body = |a| {
        a.fld(qword_ptr(esp + 4))?;
        a.call(G as u64)?;
        a.ret()
    };
    let h: Body = |a| {
        a.call(G as u64)?;
        a.ret()
    };
    let got = facts(&[region(F, f), region(G, g), region(H, h)], PRIVATE);
    let of = |pc: u32| {
        let s = got.funcs[&pc].sum;
        (s.x87_net, s.x87_low, s.x87_ret_depth())
    };
    assert_eq!(of(G), (-1, -1, None));
    assert_eq!(of(F), (0, 0, Some(0)));
    assert_eq!(of(H), (-1, -1, None));
    // The same with a Windows function said to take one operand off the x87 stack.
    let r = [region(F, f), region(H, h)];
    let refs = r.iter().collect::<Vec<_>>();
    let said = analyze(&refs, PRIVATE, &|x| {
        (x == ips(F, f)[1] || x == H).then_some(DF | OUT_ST_POP | OUT_ST_TAKES_1)
    });
    let of = |pc: u32| {
        let s = said.funcs[&pc].sum;
        (s.x87_net, s.x87_low, s.x87_ret_depth())
    };
    assert_eq!(of(F), (0, 0, Some(0)));
    assert_eq!(of(H), (-1, -1, None));
}

#[test]
fn a_stored_return_address_is_not_placed() {
    // The `ret` pops the word at the entry esp, but the function put another address there.
    // The front end forwards the store to the `ret`'s load: the address popped is the
    // constant, no load at all.
    let (s, p) = both(|a| {
        a.mov(dword_ptr(esp), 0x1234)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!((f.counts.rets, f.counts.rets_own), (1, 0));
        assert_eq!(f.counts.rets_elsewhere, 1);
        assert_eq!(f.counts.ret_slot_stores, 1);
        assert!(!f.returns_placed());
    }
    // One byte of it is enough; so is the address popped and pushed back.
    let (s, p) = both(|a| {
        a.mov(byte_ptr(esp + 3), 1)?;
        a.ret()
    });
    assert!(!s.returns_placed() && !p.returns_placed());
    let (s, p) = both(|a| {
        a.pop(eax)?;
        a.push(eax)?;
        a.ret()
    });
    assert!(!s.returns_placed() && !p.returns_placed());
    // A call made with the return address popped pushes its own over it.
    let f: Body = |a| {
        a.pop(edx)?;
        a.call(G as u64)?;
        a.jmp(edx)
    };
    for opt in [STRICT, PRIVATE] {
        let got = facts(&[region(F, f), region(G, |a| a.ret())], opt);
        assert_eq!(got.funcs[&F].counts.ret_slot_stores, 1);
        assert!(!got.funcs[&F].returns_placed());
        assert!(got.funcs[&G].returns_placed());
    }
    // The first argument word isn't the slot, and a store through a pointer is taken to miss
    // it.
    let (s, p) = both(|a| {
        a.mov(dword_ptr(esp + 4), 1)?;
        a.mov(dword_ptr(ecx), 1)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.counts.ret_slot_stores, 0);
        assert!(f.returns_placed());
    }
    // So is an indexed store, into the arguments or a local array: only a store shown to hit
    // the word clears the fact.
    let (s, p) = both(|a| {
        a.mov(dword_ptr(esp + ecx * 4 + 8), 1)?;
        a.sub(esp, 0x40)?;
        a.mov(dword_ptr(esp + ecx * 4), 1)?;
        a.add(esp, 0x40)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert_eq!(f.counts.ret_slot_stores, 0);
        assert!(f.returns_placed());
    }
}

#[test]
fn x87_ways_out_that_say_nothing() {
    // A trap that is no breakpoint on one path: the interpreter goes on from there for the
    // function, and where that returns the caller carries on. The depth is the lowered
    // returns', marked.
    let f: Body = |a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.ud2()?;
        a.set_label(&mut l)?;
        a.fld1()?;
        a.ret()
    };
    let g: Body = |a| {
        a.call(F as u64)?;
        a.fstp(st0)?;
        a.ret()
    };
    let said = facts(&[region(F, f), region(G, g)], PRIVATE);
    let of = |pc: u32| {
        let s = said.funcs[&pc].sum;
        (s.x87_st, s.x87_net)
    };
    assert_eq!(of(F), (X87_SIDE, 1));
    assert_eq!(of(G), (X87_SIDE, 0));
    // Nothing but the trap: no lowered return.
    let only: Body = |a| a.ud2();
    let s = facts(&[region(F, only)], PRIVATE).funcs[&F].sum;
    assert_eq!((s.x87_st, s.x87_net), (X87_SIDE, 0));
}

#[test]
fn x87_after_a_resumed_block() {
    // A block only entered from outside (a handler's continuation) that returns: like every
    // fact, the depth is that of an activation that came in at the
    // entry and stayed in the region. The block is counted as not reached.
    let f: Body = |a| {
        a.fld1()?;
        a.fstp(st0)?;
        a.ret()?;
        a.fld1()?;
        a.ret()
    };
    let at = ips(F, f)[3];
    let r = [region_with(F, f, &[at], |f| f)];
    let got = facts(&r, PRIVATE);
    let s = got.funcs[&F].sum;
    assert_eq!((s.x87_st, s.x87_net), (0, 0));
    assert_eq!(got.funcs[&F].counts.unreached, 1);
}

#[test]
fn a_frame_pointer_the_callee_isnt_shown_to_keep() {
    // G writes ebp. F goes on as if it hadn't: its load is of its first argument if G kept
    // ebp, which the facts can't rule out.
    let f: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.call(G as u64)?;
        a.mov(eax, dword_ptr(ebp + 8))?;
        a.pop(ebp)?;
        a.ret()
    };
    let writes: Body = |a| {
        a.xor(ebp, ebp)?;
        a.ret()
    };
    // Saved and put back through the stack: kept with a private frame, not shown with a
    // strict one.
    let saves: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.pop(ebp)?;
        a.ret()
    };
    let keeps: Body = |a| a.ret();
    for g in [writes, saves, keeps] {
        let regions = [region(F, f), region(G, g)];
        for opt in [STRICT, PRIVATE] {
            let got = facts(&regions, opt);
            let ff = &got.funcs[&F];
            assert_eq!(ff.sum.args, 0b1, "{:?}", opt.mode);
            assert!(!ff.live.args_indexed);
        }
    }
    // What it stored before the call and loads after it is used: ecx, which the push only
    // made room with otherwise.
    let f: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ecx)?;
        a.call(G as u64)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.pop(ecx)?;
        a.pop(ebp)?;
        a.ret()
    };
    let got = facts(&[region(F, f), region(G, writes)], PRIVATE);
    let ff = &got.funcs[&F];
    assert_eq!(ff.sum.live & ECX, ECX);
    assert_eq!(ff.sum.cleanup, Cleanup::Known(0));
    // A store through it is one to the slot it would address, and to no other: esi comes
    // back from where it was saved, and the argument word is written.
    let f: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(esi)?;
        a.call(G as u64)?;
        a.mov(esi, eax)?;
        a.mov(dword_ptr(ebp + 8), esi)?;
        a.pop(esi)?;
        a.pop(ebp)?;
        a.ret()
    };
    let got = facts(&[region(F, f), region(G, writes)], PRIVATE);
    let ff = &got.funcs[&F];
    assert!(kept(ff, 4), "esi");
    assert_eq!(ff.sum.args >> 31, 0);
}

#[test]
fn a_callee_that_hands_back_a_frame_pointer() {
    // As `__SEH_prolog` does: ebp comes back pointing into the caller's frame, and what the
    // caller loads through it may be an argument.
    let f: Body = |a| {
        a.call(G as u64)?;
        a.mov(eax, dword_ptr(ebp + 4))?;
        a.ret()
    };
    let g: Body = |a| {
        a.lea(ebp, dword_ptr(esp + 8))?;
        a.ret()
    };
    let regions = [region(F, f), region(G, g)];
    for opt in [STRICT, PRIVATE] {
        let got = facts(&regions, opt);
        assert_eq!(got.funcs[&G].sum.ret_stack, 1 << 7);
        let ff = &got.funcs[&F];
        assert!(ff.live.args_indexed, "{:?}", opt.mode);
        assert_eq!(ff.sum.args >> 31, 1, "{:?}", opt.mode);
    }
}

#[test]
fn esp_after_a_cleanup_that_isnt_known() {
    // A load at an offset from it may be of an argument.
    let (s, p) = both(|a| {
        a.push(ecx)?;
        a.call(eax)?;
        a.mov(eax, dword_ptr(esp + 8))?;
        a.pop(ecx)?;
        a.ret()
    });
    for f in [&s, &p] {
        assert!(f.live.args_indexed);
        assert_eq!(f.sum.args >> 31, 1);
    }
    // A push through it stays in the function's own frame: the argument read through ebp is
    // the only one.
    let f: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.call(eax)?;
        a.push(1)?;
        a.mov(eax, dword_ptr(ebp + 8))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    let opt = Options {
        callee_keeps: true,
        ..PRIVATE
    };
    let got = facts(&[region(F, f)], opt);
    let ff = &got.funcs[&F];
    assert!(!ff.live.args_indexed);
    assert_eq!(ff.sum.args, 0b1);
}

#[test]
fn a_chunk_exit_is_a_sibling_edge() {
    // The same chunk with its jumps to sibling chunks as constant returns (`with_siblings`) and
    // as chunk exits (`with_chunks`): the same facts, and the sibling blocks are noted. CF goes
    // on to them from the entry (dec leaves it).
    const B: u32 = F + 0x100;
    const C: u32 = F + 0x200;
    let body: Body = |a| {
        a.push(ebx)?;
        a.fld1()?;
        a.mov(dword_ptr(esp - 8), eax)?;
        a.dec(eax)?;
        a.jz(B as u64)?;
        a.jmp(C as u64)
    };
    let returns = region_with(F, body, &[], |f| f.with_siblings(HashSet::from([B, C])));
    let jumps = region_with(F, body, &[], |f| {
        f.with_chunks(HashMap::from([(B, B), (C, C)]), F)
    });
    let kinds = |r: &Region| {
        let ops = r.blocks.iter().flat_map(|b| &b.ops);
        ops.filter_map(|op| match op {
            Op::Br(ir::Target::Out(x)) | Op::BrIf(_, ir::Target::Out(x)) => Some(x.kind),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    assert_eq!(kinds(&returns), [ir::EXIT_RET; 2]);
    assert_eq!(kinds(&jumps), [ir::EXIT_CHUNK; 2]);
    for opt in [STRICT, PRIVATE] {
        let (want, got) = (
            facts(std::slice::from_ref(&returns), opt),
            facts(std::slice::from_ref(&jumps), opt),
        );
        let (want, got) = (&want.funcs[&F], &got.funcs[&F]);
        assert_eq!(got.siblings, BTreeSet::from([B, C]));
        assert_eq!(got.flags_why, Some(Why::Split));
        assert!(got.sites.is_empty());
        assert_eq!(format!("{got:?}"), format!("{want:?}"));
    }
}

#[test]
fn a_jump_out_of_a_split_function_is_a_tail_call() {
    // F is two chunks: its entry's goes to the sibling B, which jumps to G. K reads ZF and eax
    // after its call to F, and G is what returns there.
    const B: u32 = F + 0x100;
    const K: u32 = 0x3000;
    let k: Body = |a| {
        let mut l = a.create_label();
        a.call(F as u64)?;
        a.jz(l)?;
        a.mov(ecx, eax)?;
        a.set_label(&mut l)?;
        a.xor(eax, eax)?;
        a.ret()
    };
    let chunk = |pc, body, sibling| {
        region_with(pc, body, &[], |f| f.with_siblings(HashSet::from([sibling])))
    };
    let whole = |pc| [F, B].contains(&pc).then_some(F);
    let need = |regions: &[Region], open: u32, whole: &dyn Fn(u32) -> Option<u32>| {
        let all = facts(regions, STRICT);
        let callers = Callers {
            open: &|pc| pc == open,
            direct: &BTreeSet::new(),
            indirect: 0,
            whole,
        };
        let flags = return_flags(&all, &callers);
        assert_eq!(flags.need[&F], (FLAGS_IN, Some(Reader::Split)));
        assert_eq!(flags.need[&B], (FLAGS_IN, Some(Reader::Split)));
        let regs = return_regs(&all, &callers, 0).0;
        assert_eq!((regs[&F], regs[&B]), (ALL, ALL));
        (flags.need[&G], regs[&G])
    };
    let tail: Body = |a| a.jmp(G as u64);
    let through: Body = |a| a.jmp(edx);
    let memory: Body = |a| a.jmp(dword_ptr(edx + 8));
    let returns: Body = |a| a.ret_1(8);
    for (jump, open) in [(tail, NOWHERE), (through, G), (memory, G)] {
        let regions = [
            chunk(F, |a| a.jmp(B as u64), B),
            chunk(B, jump, F),
            region(G, |a| a.ret()),
            region(K, k),
        ];
        let (flags, regs) = need(&regions, open, &whole);
        assert_eq!((flags.0, regs & EAX), (ZF, EAX));
        // Without knowing whose chunk it is: everything.
        assert_eq!(need(&regions, open, &|_| None).0.0, FLAGS_IN);
        // Nobody calls F: nobody reads.
        assert_eq!(need(&regions[..3], open, &whole), ((0, None), 0));
    }
    // A chunk that returns jumps to nothing.
    let regions = [
        chunk(F, |a| a.jmp(B as u64), B),
        chunk(B, returns, F),
        region(G, |a| a.ret()),
        region(K, k),
    ];
    assert_eq!(need(&regions, G, &whole), ((0, None), 0));
    let all = facts(&regions, STRICT);
    assert!(all.funcs[&B].sites.is_empty() && all.funcs[&F].sites.is_empty());
}

#[test]
fn a_byte_written_is_no_use_of_the_register() {
    // A character loaded into al, tested and widened (trie's hot function): nothing of the
    // eax the function was entered with is used, in one block or across them.
    let f: Body = |a| {
        let mut done = a.create_label();
        a.mov(edx, dword_ptr(esp + 4))?;
        a.mov(al, byte_ptr(edx))?;
        a.test(al, al)?;
        a.jz(done)?;
        a.movzx(eax, al)?;
        a.add(eax, 1)?;
        a.set_label(&mut done)?;
        a.movzx(eax, al)?;
        a.ret()
    };
    for s in [both(f).0, both(f).1] {
        assert_eq!(s.sum.live & (EAX | ECX | EDX), 0, "{:x?}", s.sum);
        assert_eq!(s.sum.must_write & EAX, EAX);
    }
    // The low byte read: that much of ecx is used, and none of eax.
    let reads: Body = |a| {
        a.movzx(eax, cl)?;
        a.ret()
    };
    let s = both(reads).1.sum;
    assert_eq!((s.live, s.live_bits[1]), (ECX, 0xff));
    // The low byte written and all of the register used after: the rest is the entry value.
    let mixes: Body = |a| {
        a.mov(al, 1)?;
        a.add(eax, 1)?;
        a.ret()
    };
    let s = both(mixes).1.sum;
    assert_eq!((s.live, s.live_bits[0]), (EAX, 0xffff_ff00));
    // The low word, and the second byte.
    let word: Body = |a| {
        a.mov(ax, 1)?;
        a.mov(ch, 2)?;
        a.add(eax, ecx)?;
        a.ret()
    };
    let s = both(word).1.sum;
    assert_eq!(s.live, EAX | ECX);
    assert_eq!((s.live_bits[0], s.live_bits[1]), (0xffff_0000, 0xffff_00ff));
    // One register's byte into another's: the byte is used, the other register isn't.
    let moves: Body = |a| {
        a.mov(al, cl)?;
        a.movzx(eax, al)?;
        a.ret()
    };
    let s = both(moves).1.sum;
    assert_eq!((s.live, s.live_bits[1]), (ECX, 0xff));
    // A byte stored: the byte.
    let stores: Body = |a| {
        a.mov(edx, dword_ptr(esp + 4))?;
        a.mov(byte_ptr(edx), cl)?;
        a.ret()
    };
    let s = both(stores).1.sum;
    assert_eq!((s.live, s.live_bits[1]), (ECX, 0xff));
}

#[test]
fn a_bool_in_al_doesnt_pass_eax_through() {
    // G returns a bool in al: the rest of eax comes back as it was, and its caller, which
    // tests al only, uses nothing of the eax it was entered with.
    const H: u32 = 0x3000;
    const I: u32 = 0x4000;
    let g: Body = |a| {
        a.cmp(dword_ptr(esp + 4), 0)?;
        a.setne(al)?;
        a.ret()
    };
    let f: Body = |a| {
        let mut done = a.create_label();
        a.push(dword_ptr(esp + 4))?;
        a.call(G as u64)?;
        a.add(esp, 4)?;
        a.test(al, al)?;
        a.jz(done)?;
        a.mov(eax, 1u32)?;
        a.ret()?;
        a.set_label(&mut done)?;
        a.xor(eax, eax)?;
        a.ret()
    };
    // H uses all of eax after G: the upper bits are those it was entered with.
    let h: Body = |a| {
        a.push(dword_ptr(esp + 4))?;
        a.call(G as u64)?;
        a.add(esp, 4)?;
        a.add(eax, 1)?;
        a.ret()
    };
    // I hands G's al on: its own eax passes in the same bits G's does.
    let i: Body = |a| a.jmp(G as u64);
    let regions = [region(F, f), region(G, g), region(H, h), region(I, i)];
    for opt in [STRICT, PRIVATE] {
        let got = facts(&regions, opt);
        let sum = |pc: u32| got.funcs[&pc].sum;
        assert_eq!(sum(G).live & EAX, 0);
        assert_eq!(sum(G).must_write & EAX, 0);
        assert_eq!(sum(G).pass_bits[0], 0xffff_ff00);
        assert_eq!(sum(G).through(0)[0], 0xffff_ff00);
        assert_eq!(sum(F).live & EAX, 0, "{:?}", opt.mode);
        assert_eq!(sum(F).must_write & EAX, EAX);
        let site = &got.funcs[&F].sites[0];
        assert_eq!(site.regs_after[0] & EAX, EAX);
        assert_eq!(site.bits_after[0], 0xff);
        assert_eq!(sum(H).live & EAX, EAX);
        assert_eq!(sum(H).live_bits[0], 0xffff_ff00);
        assert_eq!(got.funcs[&H].sites[0].bits_after[0], !0);
        assert_eq!(sum(I).live & EAX, 0);
        assert_eq!(sum(I).pass_bits[0], 0xffff_ff00);
    }
}

#[test]
fn a_callee_that_reads_cl_uses_the_low_byte() {
    // G reads cl; F sets cl and calls it: nothing of F's own ecx is used. H calls it with the
    // ecx it was entered with: the low byte.
    const H: u32 = 0x3000;
    let g: Body = |a| {
        a.movzx(eax, cl)?;
        a.ret()
    };
    let f: Body = |a| {
        a.mov(cl, 1)?;
        a.call(G as u64)?;
        a.ret()
    };
    let h: Body = |a| {
        a.call(G as u64)?;
        a.ret()
    };
    let regions = [region(F, f), region(G, g), region(H, h)];
    for opt in [STRICT, PRIVATE] {
        let got = facts(&regions, opt);
        let sum = |pc: u32| got.funcs[&pc].sum;
        assert_eq!((sum(G).live, sum(G).live_bits[1]), (ECX, 0xff));
        assert_eq!(sum(F).live & ECX, 0);
        assert_eq!((sum(H).live, sum(H).live_bits[1]), (ECX, 0xff));
    }
}

#[test]
fn a_partial_value_pushed_counts_as_used() {
    // `mov al, [ecx]` then `push eax`: the word pushed has the upper bits eax was entered
    // with, and the store isn't followed by bits. Counted, so that it can be told apart.
    let f: Body = |a| {
        a.mov(al, byte_ptr(ecx))?;
        a.push(eax)?;
        a.call(G as u64)?;
        a.add(esp, 4)?;
        a.ret()
    };
    let g: Body = |a| {
        a.movzx(eax, byte_ptr(esp + 4))?;
        a.ret()
    };
    let got = facts(&[region(F, f), region(G, g)], PRIVATE);
    let ff = &got.funcs[&F];
    assert_eq!(ff.counts.partial_stores, 1);
    assert_eq!(ff.sum.live & EAX, EAX);
    assert_eq!(ff.sum.live_bits[0], 0xffff_ff00);
}

/// The facts on `live_bits` and `pass_bits` against the interpreter: `regions[0]`'s function, run
/// with each register's unused bits flipped, does the same to memory and to every other register,
/// and returns with that register different in no bit but those said to pass.
fn unused_bits_do_nothing(regions: &[(u32, Body)]) {
    assert_eq!(regions[0].0, CODE);
    let lowered: Vec<Region> = regions.iter().map(|&(pc, f)| region(pc, f)).collect();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for &(pc, f) in regions {
        for (k, byte) in assemble(&b(f), pc, "facts").into_iter().enumerate() {
            ctx.memory.write::<u8>(pc + k as u32, byte);
        }
    }
    for opt in [STRICT, PRIVATE] {
        let sum = facts(&lowered, opt).funcs[&CODE].sum;
        let through = sum.through(0);
        for start in 0..4 {
            let mut run = |k: usize, flip: u32| {
                init(&mut ctx, start);
                for (word, at) in [(1, DATA), (2, DATA + 0x40)] {
                    ctx.memory.write::<u32>(STACK + 4 * word, at);
                }
                let r = &mut ctx.cpu.regs;
                (r.ecx, r.edx) = (DATA + 0x20, DATA + 0x30 + start as u32);
                let regs = [
                    &mut r.eax, &mut r.ecx, &mut r.edx, &mut r.ebx, &mut r.esi, &mut r.edi,
                    &mut r.esp, &mut r.ebp,
                ];
                *regs.into_iter().nth(k).unwrap() ^= flip;
                let ret = interp_until(&mut ctx, CODE, 1000, None).unwrap();
                assert_eq!(ret, DONE);
                out(&ctx, ret)
            };
            let want = run(0, 0);
            for k in (0..8).filter(|&k| k != ESP) {
                let flip = !sum.live_bits[k];
                let mut got = run(k, flip);
                let changed = got.regs[k] ^ want.regs[k];
                assert_eq!(
                    changed & !(flip & through[k]),
                    0,
                    "{:?}: {k}: {changed:x}",
                    opt.mode
                );
                got.regs[k] = want.regs[k];
                // Below the stack pointer nothing is left to compare.
                let stack = got.mem.len() - 4;
                got.mem[DATA_LEN as usize..stack]
                    .copy_from_slice(&want.mem[DATA_LEN as usize..stack]);
                let bad = diff(&got, &want, !0);
                assert!(
                    bad.is_empty(),
                    "{:?}: register {k}, start {start}: {bad:?}",
                    opt.mode
                );
            }
        }
    }
}

#[test]
fn bits_not_used_change_nothing() {
    let g: Body = |a| {
        a.cmp(dword_ptr(esp + 4), DATA + 1)?;
        a.setne(al)?;
        a.ret()
    };
    let bodies: [Body; 9] = [
        |a| {
            let mut done = a.create_label();
            a.mov(edx, dword_ptr(esp + 4))?;
            a.mov(al, byte_ptr(edx))?;
            a.test(al, al)?;
            a.jz(done)?;
            a.movzx(eax, al)?;
            a.add(eax, 1)?;
            a.set_label(&mut done)?;
            a.movzx(eax, al)?;
            a.ret()
        },
        // Bytes and words from and to each half, and a mix used whole.
        |a| {
            a.mov(ah, cl)?;
            a.mov(cl, dh)?;
            a.mov(dx, ax)?;
            a.ret()
        },
        |a| {
            a.mov(ax, 1)?;
            a.mov(ch, 2)?;
            a.add(eax, ecx)?;
            a.ret()
        },
        |a| {
            a.add(al, cl)?;
            a.adc(ah, 0)?;
            a.xor(bl, bl)?;
            a.or(edx, 0xff)?;
            a.ret()
        },
        |a| {
            a.shl(cl, 2)?;
            a.shl(eax, 8)?;
            a.mov(al, cl)?;
            a.ret()
        },
        |a| {
            a.and(eax, 0xff00)?;
            a.xor(eax, ecx)?;
            a.movzx(eax, ax)?;
            a.movsx(ecx, cl)?;
            a.ret()
        },
        // Through the stack: a mixed value pushed, a byte of it read back.
        |a| {
            a.mov(al, byte_ptr(ecx))?;
            a.push(eax)?;
            a.movzx(edx, byte_ptr(esp))?;
            a.pop(eax)?;
            a.movzx(eax, al)?;
            a.ret()
        },
        // The callee's bool in al: tested, and used whole.
        |a| {
            a.push(dword_ptr(esp + 4))?;
            a.call(G as u64)?;
            a.add(esp, 4)?;
            a.movzx(eax, al)?;
            a.ret()
        },
        |a| {
            a.push(dword_ptr(esp + 4))?;
            a.call(G as u64)?;
            a.add(esp, 4)?;
            a.mov(ecx, eax)?;
            a.jmp(G as u64)
        },
    ];
    for body in bodies {
        unused_bits_do_nothing(&[(CODE, body), (G, g)]);
    }
}

/// Build a minimal two-block region with a direct call from block 0 to `G` continuing at block 1,
/// where block 0 loads constants into registers and block 1 executes `cont_ops` on its `Op::Param`s.
fn synthetic_call_region(
    init_regs: [(usize, u32); 3],
    cont_ops: impl FnOnce(&mut Vec<Op>, [V; 9]) -> ([V; 9], Option<V>),
) -> (Region, Region) {
    use crate::ir::{Block, Call, Conv, EXIT_CALL, EXIT_NEXT, EXIT_RET, Exit, NP, P_ESP, P_FLAGS};

    // Block 0: set constant registers and call G, continuing at block 1.
    let mut b0 = Vec::new();
    let mut p0 = [0 as V; NP];
    for k in 0..NP {
        p0[k] = b0.len() as V;
        b0.push(Op::Param(k as u32));
    }
    let mut call_state = p0;
    for (k, val) in init_regs {
        let cv = b0.len() as V;
        b0.push(Op::Const(val));
        call_state[k] = cv;
    }
    let target = b0.len() as V;
    b0.push(Op::Const(G));
    b0.push(Op::Call(Box::new(Call {
        conv: Conv::Unknown,
        stack_adj: None,
        exit: Exit {
            kind: EXIT_CALL,
            at: F + 0x10,
            count: 1,
            pc: target,
            frame: 0,
            next: F + 0x20,
            flags: 0,
            state: call_state,
            incomplete: false,
        },
        cont: Some(1),
        flags_dead: false,
        flags_carry_only: false,
        after: EXIT_NEXT,
    })));

    // Block 1: continuation after call to G.
    let mut b1 = Vec::new();
    let mut p1 = [0 as V; NP];
    for k in 0..NP {
        p1[k] = b1.len() as V;
        b1.push(Op::Param(k as u32));
    }
    let (mut ret_state, branch_cond) = cont_ops(&mut b1, p1);
    let ret_pc = b1.len() as V;
    b1.push(Op::Load {
        size: 4,
        signed: false,
        addr: p1[P_ESP as usize],
    });
    let four = b1.len() as V;
    b1.push(Op::Const(4));
    let next_esp = b1.len() as V;
    b1.push(Op::Bin(Bin::Add, p1[P_ESP as usize], four));
    ret_state[P_ESP as usize] = next_esp;
    if let Some(cond) = branch_cond {
        let zero = b1.len() as V;
        b1.push(Op::Const(0));
        let mut alt = ret_state;
        alt[0] = zero;
        b1.push(Op::BrIf(
            cond,
            ir::Target::Out(Exit {
                kind: EXIT_RET,
                at: F + 0x28,
                count: 1,
                pc: ret_pc,
                frame: 0,
                next: 0,
                flags: 0,
                state: alt,
                incomplete: false,
            }),
        ));
    }
    b1.push(Op::Br(ir::Target::Out(Exit {
        kind: EXIT_RET,
        at: F + 0x30,
        count: 1,
        pc: ret_pc,
        frame: 0,
        next: 0,
        flags: 0,
        state: ret_state,
        incomplete: false,
    })));

    let caller = Region {
        pc: F,
        blocks: vec![
            Block { pc: F, ops: b0 },
            Block {
                pc: F + 0x20,
                ops: b1,
            },
        ],
        entries: vec![(F, 0), (F + 0x20, 1)],
        ..Region::default()
    };
    ir::verify(&caller).unwrap();
    // Callee G preserves all registers (plain `ret`).
    let callee = region(G, |a| a.ret());
    let _ = P_FLAGS;
    (caller, callee)
}

#[test]
fn h501_dataflow_const_in_and_keeps_operand_live() {
    // UT99 MSVCRT.dll!__mtold12 shape: ebx = 0x8000 across a call, then `test ebx, eax`.
    let f: Body = |a| {
        let mut loop_top = a.create_label();
        let mut done = a.create_label();
        a.mov(ebx, 0x8000u32)?;
        a.mov(ecx, 4u32)?;
        a.set_label(&mut loop_top)?;
        a.call(G as u64)?;
        a.test(ebx, eax)?;
        a.jnz(done)?;
        a.dec(ecx)?;
        a.jnz(loop_top)?;
        a.set_label(&mut done)?;
        a.mov(eax, ecx)?;
        a.ret()
    };
    let g: Body = |a| {
        a.shl(eax, 1)?;
        a.ret()
    };
    let regions = [region(F, f), region(G, g)];
    for opt in [STRICT, PRIVATE] {
        let got = facts(&regions, opt);
        let site = &got.funcs[&F].sites[0];
        assert_ne!(
            site.regs_after[0] & (1 << EBX),
            0,
            "{:?}: EBX holding dataflow Av::Const(0x8000) dropped by And",
            opt.mode
        );
        assert_eq!(site.bits_after[EBX], !0, "{:?}", opt.mode);
    }
}

#[test]
fn h501_dataflow_const_in_bin_shortcut_keeps_operands_live() {
    let g: Body = |a| {
        a.add(eax, 1)?;
        a.ret()
    };
    // 1. Two dataflow Av::Const Params added after a call (`lea ebx, [ebx + esi]`, no flags).
    let f_add: Body = |a| {
        a.mov(ebx, 13u32)?;
        a.mov(esi, 29u32)?;
        a.call(G as u64)?;
        a.lea(ebx, ebx + esi)?;
        a.mov(eax, ebx)?;
        a.ret()
    };
    // 2. `and eax, ebx` where ebx is dataflow Av::Const(0).
    let f_and0: Body = |a| {
        a.xor(ebx, ebx)?;
        a.call(G as u64)?;
        a.and(eax, ebx)?;
        a.ret()
    };
    // 3. `or eax, ebx` where ebx is dataflow Av::Const(!0).
    let f_or1: Body = |a| {
        a.mov(ebx, !0u32)?;
        a.call(G as u64)?;
        a.or(eax, ebx)?;
        a.ret()
    };
    // 4. Private-frame slot holding a constant loaded back into `and eax, ebx`.
    let f_slot: Body = |a| {
        a.push(0x8000u32 as i32)?;
        a.call(G as u64)?;
        a.pop(ebx)?;
        a.and(eax, ebx)?;
        a.ret()
    };
    let gr = region(G, g);
    for opt in [STRICT, PRIVATE] {
        let got_add = facts(&[region(F, f_add), gr.clone()], opt);
        let need_add = (1 << EBX) | (1 << ESI);
        assert_eq!(
            got_add.funcs[&F].sites[0].regs_after[0] & need_add,
            need_add,
            "{:?}: add of two dataflow Av::Const Params dropped inputs",
            opt.mode
        );

        let got_and0 = facts(&[region(F, f_and0), gr.clone()], opt);
        let need_and0 = EAX | (1 << EBX);
        assert_eq!(
            got_and0.funcs[&F].sites[0].regs_after[0] & need_and0,
            need_and0,
            "{:?}: and with dataflow Av::Const(0) Param dropped inputs",
            opt.mode
        );

        let got_or1 = facts(&[region(F, f_or1), gr.clone()], opt);
        let need_or1 = EAX | (1 << EBX);
        assert_eq!(
            got_or1.funcs[&F].sites[0].regs_after[0] & need_or1,
            need_or1,
            "{:?}: or with dataflow Av::Const(!0) Param dropped inputs",
            opt.mode
        );

        let got_slot = facts(&[region(F, f_slot), gr.clone()], opt);
        assert_ne!(
            got_slot.funcs[&F].sites[0].regs_after[0] & EAX,
            0,
            "{:?}: and with private-frame constant slot dropped EAX",
            opt.mode
        );
        assert_eq!(
            got_slot.funcs[&F].sites[0].bits_after[0], !0,
            "{:?}: and with private-frame constant slot narrowed EAX bits",
            opt.mode
        );
    }
}

#[test]
fn h501_zeros_both_sides_from_params_stay_live() {
    // Both operands have zero bits only from dataflow Av::Const Params (wrapped in `or _, 0` so
    // `val` is Av::Unknown and `And` hits the `!vals.zeros(*y)` / `!vals.zeros(*x)` fallback).
    let (caller_and, callee) = synthetic_call_region([(EBX, 0), (ESI, 0), (EDI, 0)], |ops, p| {
        let z = ops.len() as V;
        ops.push(Op::Const(0));
        let x = ops.len() as V;
        ops.push(Op::Bin(Bin::Or, p[EBX], z));
        let y = ops.len() as V;
        ops.push(Op::Bin(Bin::Or, p[ESI], z));
        let res = ops.len() as V;
        ops.push(Op::Bin(Bin::And, x, y));
        let mut out = p;
        out[0] = res;
        (out, None)
    });
    // Also test `Or` of two dataflow-zero Params fed into `And` with unknown EDI: before H501,
    // `zeros(Or(p[EBX], p[ESI]))` was `!0 & !0 = !0`, so `And(or_res, p[EDI])` dropped EDI.
    let (caller_or, _) = synthetic_call_region([(EBX, 0), (ESI, 0), (EBP, 0)], |ops, p| {
        let or_res = ops.len() as V;
        ops.push(Op::Bin(Bin::Or, p[EBX], p[ESI]));
        let res = ops.len() as V;
        ops.push(Op::Bin(Bin::And, or_res, p[EDI]));
        let mut out = p;
        out[0] = res;
        (out, None)
    });
    for opt in [STRICT, PRIVATE] {
        let got_and = facts(&[caller_and.clone(), callee.clone()], opt);
        let site = &got_and.funcs[&F].sites[0];
        let need = (1 << EBX) | (1 << ESI);
        assert_eq!(
            site.regs_after[0] & need,
            need,
            "{:?}: both-sides-zero Params dropped in And (undef & undef)",
            opt.mode
        );
        assert_eq!(site.bits_after[EBX], !0);
        assert_eq!(site.bits_after[ESI], !0);

        let got_or = facts(&[caller_or.clone(), callee.clone()], opt);
        let site_or = &got_or.funcs[&F].sites[0];
        let need_or = need | (1 << EDI);
        assert_eq!(
            site_or.regs_after[0] & need_or,
            need_or,
            "{:?}: Or of two dataflow-zero Params dropped EDI in consumer And",
            opt.mode
        );
        assert_eq!(site_or.bits_after[EBX], !0);
        assert_eq!(site_or.bits_after[ESI], !0);
        assert_eq!(site_or.bits_after[EDI], !0);
    }
}

#[test]
fn h501_shl_by_dataflow_const_does_not_drop_bits() {
    // ECX holds 16 only via dataflow; `shl(eax, ecx)` must not grant `zeros = 0xffff` to narrow
    // EDX's live bits in `and(edx, shl(eax, ecx))`.
    let (caller, callee) = synthetic_call_region([(1, 16), (EBX, 0), (ESI, 0)], |ops, p| {
        let shifted = ops.len() as V;
        ops.push(Op::Bin(Bin::Shl, p[0], p[1]));
        let res = ops.len() as V;
        ops.push(Op::Bin(Bin::And, p[2], shifted));
        let mut out = p;
        out[0] = res;
        (out, None)
    });
    for opt in [STRICT, PRIVATE] {
        let got = facts(&[caller.clone(), callee.clone()], opt);
        let site = &got.funcs[&F].sites[0];
        assert_eq!(
            site.bits_after[2], !0,
            "{:?}: Shl by dataflow Av::Const Param narrowed EDX bits in And",
            opt.mode
        );
    }
}

#[test]
fn h501_select_with_equal_dataflow_consts_keeps_condition_live() {
    // EBX and ESI both hold dataflow Av::Const(5), so `Select(ecx, ebx, esi)` sets `forwards`.
    // The condition ECX must still be marked live in `uses`.
    let (caller, callee) = synthetic_call_region([(EBX, 5), (ESI, 5), (EDI, 0)], |ops, p| {
        let res = ops.len() as V;
        ops.push(Op::Select(p[1], p[EBX], p[ESI]));
        let mut out = p;
        out[0] = res;
        (out, None)
    });
    for opt in [STRICT, PRIVATE] {
        let got = facts(&[caller.clone(), callee.clone()], opt);
        let site = &got.funcs[&F].sites[0];
        assert_ne!(
            site.regs_after[0] & ECX,
            0,
            "{:?}: Select with equal dataflow Av::Const arms dropped condition ECX",
            opt.mode
        );
    }
}

#[test]
fn h501_flags_taint_does_not_trust_dataflow_const_mask_or_shift() {
    use crate::ir::P_FLAGS;
    // Masking incoming flags by a dataflow-only Av::Const Param (EBX = DF) must not drop ARITH
    // flags from `Site::after[0]`.
    let (caller_and, callee) = synthetic_call_region([(EBX, DF), (1, 6), (ESI, 0)], |ops, p| {
        let masked = ops.len() as V;
        ops.push(Op::Bin(Bin::And, p[P_FLAGS as usize], p[EBX]));
        (p, Some(masked))
    });
    // Shifting incoming flags by a dataflow-only Av::Const Param (ECX = 12) must not drop ARITH.
    let (caller_shl, _) = synthetic_call_region([(EBX, DF), (1, 12), (ESI, 0)], |ops, p| {
        let shifted = ops.len() as V;
        ops.push(Op::Bin(Bin::ShrU, p[P_FLAGS as usize], p[1]));
        let one = ops.len() as V;
        ops.push(Op::Const(1));
        let bit = ops.len() as V;
        ops.push(Op::Bin(Bin::And, shifted, one));
        (p, Some(bit))
    });
    for opt in [STRICT, PRIVATE] {
        let got_and = facts(&[caller_and.clone(), callee.clone()], opt);
        assert_eq!(
            got_and.funcs[&F].sites[0].after[0] & ARITH,
            ARITH,
            "{:?}: flags And with dataflow Av::Const Param dropped ARITH flags",
            opt.mode
        );

        let got_shl = facts(&[caller_shl.clone(), callee.clone()], opt);
        assert_eq!(
            got_shl.funcs[&F].sites[0].after[0] & ARITH,
            ARITH,
            "{:?}: flags ShrU with dataflow Av::Const Param dropped ARITH flags",
            opt.mode
        );
    }
}

#[test]
fn h505_fill_regs_merges_all_and_cont_none() {
    use crate::llvm::BodyFacts;
    // Build a caller calling a dispatcher that shares `at` across multiple sites in `f.sites`:
    // (a) narrow + ALL (both orders), (b) narrow + outside, (c) narrow + unlowered,
    // (d) narrow + split, (e) narrow + unknown target, (f) cont_regs narrow + ALL / cont=None.
    const DISP: u32 = 0x1800;
    const NARROW: u32 = 0x2000;
    const FULL: u32 = 0x3000;
    const UNLOWERED: u32 = 0x4000;
    let caller: Body = |a| {
        a.push(ebx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.push(ebp)?;
        a.call(DISP as u64)?;
        a.pop(ebp)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.ret()
    };
    let narrow: Body = |a| {
        a.mov(eax, ecx)?;
        a.ret()
    };
    let full: Body = |a| {
        a.add(eax, ecx)?;
        a.add(eax, edx)?;
        a.add(eax, ebx)?;
        a.add(eax, esi)?;
        a.add(eax, edi)?;
        a.add(eax, ebp)?;
        a.ret()
    };
    let disp_body: Body = |a| a.jmp(dword_ptr(eax * 4 + 0x5000));
    let jmp_at = ips(DISP, disp_body)[0];
    let make = |arms: Vec<u32>| {
        let disp = region_with(DISP, disp_body, &[], |f| {
            f.with_jumps(HashMap::from([(jmp_at, arms.clone())]))
        });
        let regions = [
            region(F, caller),
            disp,
            region(NARROW, narrow),
            region(FULL, full),
        ];
        let mut analyzed = facts(&regions, STRICT);
        let direct: BTreeSet<u32> = [F].into_iter().collect();
        let callers = Callers {
            open: &|_| false,
            direct: &direct,
            indirect: 0,
            whole: &|_| None,
        };
        let mut bodies = BodyFacts::default();
        bodies.fill_regs(&analyzed, &callers, SAVED | 0b101);
        (analyzed.funcs.remove(&DISP).unwrap(), bodies)
    };
    // Both orders: narrow then full, and full then narrow.
    for arms in [vec![NARROW, FULL], vec![FULL, NARROW]] {
        let (_, bodies) = make(arms.clone());
        assert_eq!(
            bodies.call_regs.get(&(DISP, jmp_at)),
            None,
            "mixed narrow+ALL jump table {arms:x?} must widen to ALL"
        );
    }
    // Narrow + unlowered (both orders).
    for arms in [vec![NARROW, UNLOWERED], vec![UNLOWERED, NARROW]] {
        let (_, bodies) = make(arms.clone());
        assert_eq!(
            bodies.call_regs.get(&(DISP, jmp_at)),
            None,
            "mixed narrow+unlowered jump table {arms:x?} must widen to ALL"
        );
    }
    // Synthetic multi-site check for outside, split, unknown target, and cont_regs (ALL & cont=None).
    let base_regions = [
        region(F, caller),
        region(NARROW, narrow),
        region(FULL, full),
    ];
    let base = facts(&base_regions, STRICT);
    let make_site = |at: u32,
                     kind: SiteKind,
                     target: Option<u32>,
                     outside: Option<u32>,
                     cont: Option<u32>,
                     regs_after: [u8; 3]| Site {
        at,
        kind,
        target,
        maybe: None,
        reached: true,
        esp_known: true,
        flags_dead: false,
        flags_carry_only: false,
        cont,
        after: [0; 3],
        outside,
        regs_after,
        bits_after: [!0; 8],
        esp: Some(0),
        reread: 0,
        pushed: 0,
        popped: pops::Popped::Unknown,
        to_ret: false,
    };
    let mut f_all = base.clone();
    f_all.funcs.get_mut(&FULL).unwrap().split = true;
    let disp_sites = vec![
        // at 0x10: narrow + outside
        make_site(0x10, SiteKind::Jump, Some(NARROW), None, None, [0; 3]),
        make_site(0x10, SiteKind::Jump, Some(NARROW), Some(0), None, [0; 3]),
        // at 0x20: narrow + split callee (FULL marked split above)
        make_site(0x20, SiteKind::Jump, Some(NARROW), None, None, [0; 3]),
        make_site(0x20, SiteKind::Jump, Some(FULL), None, None, [0; 3]),
        // at 0x30: narrow + unknown target (None)
        make_site(0x30, SiteKind::Jump, Some(NARROW), None, None, [0; 3]),
        make_site(0x30, SiteKind::Jump, None, None, None, [0; 3]),
        // at 0x40: call cont_regs narrow + cont_mask == ALL
        make_site(
            0x40,
            SiteKind::Call,
            Some(NARROW),
            None,
            Some(0x45),
            [EAX, 0, 0],
        ),
        make_site(
            0x40,
            SiteKind::Call,
            Some(NARROW),
            None,
            Some(0x45),
            [ALL, 0, 0],
        ),
        // at 0x50: call cont_regs narrow + cont == None (and call_regs narrow + cont == None)
        make_site(
            0x50,
            SiteKind::Call,
            Some(NARROW),
            None,
            Some(0x55),
            [EAX, 0, 0],
        ),
        make_site(0x50, SiteKind::Call, Some(NARROW), None, None, [0; 3]),
    ];
    f_all.funcs.get_mut(&F).unwrap().sites = disp_sites;
    let direct: BTreeSet<u32> = [F].into_iter().collect();
    let callers = Callers {
        open: &|_| false,
        direct: &direct,
        indirect: 0,
        whole: &|_| None,
    };
    let mut bodies = BodyFacts::default();
    bodies.fill_regs(&f_all, &callers, SAVED | 0b101);
    for at in [0x10, 0x20, 0x30, 0x50] {
        assert_eq!(
            bodies.call_regs.get(&(F, at)),
            None,
            "call_regs at {at:#x} must widen to ALL"
        );
    }
    for at in [0x40, 0x50] {
        assert_eq!(
            bodies.cont_regs.get(&(F, at)),
            None,
            "cont_regs at {at:#x} must widen to ALL"
        );
    }
}

#[test]
fn h506_dataflow_indirect_target_uses_pointer_rule() {
    // `mov esi, G; call A; call esi` (and `jmp esi`): in the block after `call A`, `esi` is a
    // dataflow-only Av::Const(G), not a syntactic constant. A middle entry can enter with another
    // `esi`, so `Site.target` must be `None` and liveness must use the pointer rule.
    const A: u32 = 0x3000;
    let f_call: Body = |a| {
        a.mov(esi, G)?;
        a.call(A as u64)?;
        a.call(esi)?;
        a.ret()
    };
    let f_jmp: Body = |a| {
        a.mov(esi, G)?;
        a.call(A as u64)?;
        a.jmp(esi)
    };
    let a_fn: Body = |a| {
        a.add(eax, 1)?;
        a.ret()
    };
    let g_fn: Body = |a| {
        a.mov(eax, 7u32)?;
        a.ret()
    };
    for (label, body) in [("call esi", f_call), ("jmp esi", f_jmp)] {
        let regions = [region(F, body), region(A, a_fn), region(G, g_fn)];
        for opt in [STRICT, PRIVATE] {
            let got = facts(&regions, opt);
            let f = &got.funcs[&F];
            assert_eq!(
                f.sites.len(),
                2,
                "{label} ({:?}): expected call A + indirect site",
                opt.mode
            );
            assert_eq!(
                f.sites[1].target, None,
                "{label} ({:?}): dataflow Av::Const(G) in esi must not populate Site.target",
                opt.mode
            );
            // Under POINTER_REGS_UNKNOWN, an indirect call/tail jump keeps ECX and EDX live.
            let need = ECX | EDX;
            assert_eq!(
                f.sum.live & need,
                need,
                "{label} ({:?}): indirect call/jmp via dataflow const must use pointer liveness",
                opt.mode
            );
        }
    }
}

#[test]
fn h507_div_select_preserves_wild() {
    // Loading from memory sets `wild = true`; `div` emits `Select(div_bad, LoadState, old)` for
    // surviving registers. That `Select` must preserve `wild` so `ret_wild` stays set.
    let f: Body = |a| {
        a.mov(ebx, dword_ptr(ecx))?;
        a.xor(edx, edx)?;
        a.div(esi)?;
        a.mov(eax, ebx)?;
        a.ret()
    };
    let got = facts(&[region(F, f)], STRICT);
    assert_ne!(
        got.funcs[&F].sum.ret_wild & EAX,
        0,
        "div-Select must propagate wild from memory load into returned EAX"
    );
    assert_ne!(
        got.funcs[&F].sum.ret_wild & (1 << EBX),
        0,
        "div-Select must propagate wild from memory load into EBX"
    );
}

#[test]
fn h509_unlowered_maybe_target_reads_everything() {
    // `mov esi, UNLOWERED; call A; call esi` (and `jmp esi`): `esi` holds a dataflow-only
    // Av::Const(UNLOWERED) across `call A`. Under `analyze_closed`, even though `Site.target` is
    // None (pointer rule applies), the site must ALSO join with `UNLOWERED` (unlowered => reads
    // everything, including EBX and all arithmetic flags).
    const A: u32 = 0x3000;
    const UNLOWERED: u32 = 0x9000;
    let a_fn: Body = |a| a.ret();
    let open_fn: Body = |a| {
        a.add(eax, 1)?;
        a.ret()
    };
    let f_call: Body = |a| {
        a.mov(esi, UNLOWERED)?;
        a.call(A as u64)?;
        a.call(esi)?;
        a.ret()
    };
    let f_jmp: Body = |a| {
        a.mov(esi, UNLOWERED)?;
        a.call(A as u64)?;
        a.jmp(esi)
    };
    for (label, body) in [("call esi", f_call), ("jmp esi", f_jmp)] {
        let regions = [region(F, body), region(A, a_fn), region(G, open_fn)];
        let refs: Vec<&Region> = regions.iter().collect();
        for mut opt in [STRICT, PRIVATE] {
            opt.pointer_tails = true;
            let (got, _, _) = analyze_closed(
                &refs,
                opt,
                &|_| None,
                &|pc| pc == G,
                [0; 3],
                POINTER_REGS_OUTSIDE,
            );
            let f = &got.funcs[&F];
            assert_eq!(f.sites[1].target, None, "{label} ({:?})", opt.mode);
            assert_eq!(
                f.sites[1].maybe,
                Some(UNLOWERED),
                "{label} ({:?}): dataflow target must be recorded in Site.maybe",
                opt.mode
            );
            assert_ne!(
                f.sum.live & (1 << EBX),
                0,
                "{label} ({:?}): unlowered dataflow target must keep EBX live (got live={:#x})",
                opt.mode,
                f.sum.live
            );
            assert_eq!(
                f.sum.flags_read & ARITH,
                ARITH,
                "{label} ({:?}): unlowered dataflow target must read all arithmetic flags",
                opt.mode
            );
        }
    }
}

#[test]
fn h509_maybe_target_triggers_eh_prolog_guard() {
    // Calling a lowered EH prologue helper (`links_handler == true`) via a dataflow constant in
    // `esi` must still trigger the `links_handler` guard in `facts.frames`.
    const A: u32 = 0x3000;
    const EH: u32 = 0x4000;
    let a_fn: Body = |a| a.ret();
    let eh_fn: Body = |a| {
        a.mov(dword_ptr(0).fs(), esp)?;
        a.mov(ebp, esp)?;
        a.ret()
    };
    let f_fn: Body = |a| {
        a.sub(esp, 8)?;
        a.mov(dword_ptr(esp), eax)?;
        a.mov(esi, EH)?;
        a.call(A as u64)?;
        a.call(esi)?;
        a.mov(eax, dword_ptr(esp))?;
        a.add(esp, 8)?;
        a.ret()
    };
    let regions = [region(F, f_fn), region(A, a_fn), region(EH, eh_fn)];
    let refs: Vec<&Region> = regions.iter().collect();
    let (got, _, _) = analyze_closed(
        &refs,
        PRIVATE,
        &|_| None,
        &|_| false,
        [0; 3],
        POINTER_REGS_OUTSIDE,
    );
    assert!(
        got.links_handler(EH),
        "EH helper must satisfy links_handler"
    );
    assert_eq!(got.funcs[&F].sites[1].target, None);
    assert_eq!(got.funcs[&F].sites[1].maybe, Some(EH));
    assert_eq!(got.funcs[&F].sites[1].any_target(), Some(EH));
    let around = frame::Around {
        open: &|_| false,
        unseen: &|_| false,
        skip: &|_| false,
    };
    let frames = got.frames(PRIVATE, &around);
    assert!(
        !frames.contains_key(&F),
        "caller of links_handler via dataflow call esi must be excluded from frames"
    );
}

#[test]
fn h509_return_regs_and_flags_reach_non_open_maybe_target() {
    // Non-open callee `T` reached via `mov esi, T; call A; call esi`, where the continuation reads
    // returned `EBX` and `CF`. Both `T` (via `maybe`) and `OPEN` (via the pointer rule) must
    // receive `EBX` in `return_regs` and `CF` in `return_flags`.
    const A: u32 = 0x3000;
    const T: u32 = 0x4000;
    const OPEN: u32 = 0x5000;
    let a_fn: Body = |a| a.ret();
    let t_fn: Body = |a| {
        a.mov(ebx, 7u32)?;
        a.add(eax, 1)?;
        a.ret()
    };
    let open_fn: Body = |a| {
        a.mov(ebx, 9u32)?;
        a.add(eax, 2)?;
        a.ret()
    };
    let f_fn: Body = |a| {
        a.mov(esi, T)?;
        a.call(A as u64)?;
        a.call(esi)?;
        a.mov(eax, ebx)?;
        a.adc(eax, 0)?;
        a.ret()
    };
    let regions = [
        region(F, f_fn),
        region(A, a_fn),
        region(T, t_fn),
        region(OPEN, open_fn),
    ];
    let refs: Vec<&Region> = regions.iter().collect();
    let open = |pc: u32| pc == OPEN;
    let (got, _, _) = analyze_closed(
        &refs,
        STRICT,
        &|_| None,
        &open,
        [0; 3],
        POINTER_REGS_OUTSIDE,
    );
    let direct = BTreeSet::new();
    let callers = Callers {
        open: &open,
        direct: &direct,
        indirect: 0,
        whole: &|_| None,
    };
    let (rregs, _) = return_regs(&got, &callers, 0);
    let rflags = return_flags(&got, &callers);
    assert_ne!(
        rregs[&T] & (1 << EBX),
        0,
        "return_regs must reach non-open maybe target T (got {:#x})",
        rregs[&T]
    );
    assert_ne!(
        rregs[&OPEN] & (1 << EBX),
        0,
        "return_regs must still reach open target via pointer rule (got {:#x})",
        rregs[&OPEN]
    );
    assert_ne!(
        rflags.need[&T].0 & CF,
        0,
        "return_flags must reach non-open maybe target T (got {:#x})",
        rflags.need[&T].0
    );
    assert_ne!(
        rflags.need[&OPEN].0 & CF,
        0,
        "return_flags must still reach open target via pointer rule (got {:#x})",
        rflags.need[&OPEN].0
    );
}

#[test]
fn h509_frame_escape_in_callee_saved_reg_through_maybe_target() {
    // A frame address passed in `ebx` (callee-saved, outside `SCRATCH`) across a dataflow
    // `call esi` must still escape when the maybe target reads `ebx` (lowered) or is unlowered.
    const A: u32 = 0x3000;
    const T_LOW: u32 = 0x4000;
    const T_UNLOW: u32 = 0x9000;
    let a_fn: Body = |a| a.ret();
    let t_fn: Body = |a| {
        a.mov(eax, dword_ptr(ebx))?;
        a.ret()
    };
    let make_f = |target: u32| -> Region {
        let mut ca = CodeAssembler::new(32).unwrap();
        ca.sub(esp, 8).unwrap();
        ca.mov(dword_ptr(esp), 1u32).unwrap();
        ca.lea(ebx, dword_ptr(esp)).unwrap();
        ca.mov(esi, target).unwrap();
        ca.call(A as u64).unwrap();
        ca.call(esi).unwrap();
        ca.mov(eax, dword_ptr(esp)).unwrap();
        ca.add(esp, 8).unwrap();
        ca.ret().unwrap();
        let bytes = ca.assemble(F as u64).unwrap();
        let insns: Vec<iced_x86::Instruction> = iced_x86::Decoder::with_ip(32, &bytes, F as u64, 0)
            .into_iter()
            .collect();
        let form = front::tcfn::form(F, &[(F, &insns)]).unwrap();
        front::tcfn::lower(&form).0
    };
    for (label, target, include_t) in [
        ("lowered_reads_ebx", T_LOW, true),
        ("unlowered", T_UNLOW, false),
    ] {
        let mut regions = vec![make_f(target), region(A, a_fn)];
        if include_t {
            regions.push(region(T_LOW, t_fn));
        }
        let refs: Vec<&Region> = regions.iter().collect();
        for opt in [STRICT, PRIVATE] {
            let (got, _, _) = analyze_closed(
                &refs,
                opt,
                &|_| None,
                &|_| false,
                [0; 3],
                POINTER_REGS_OUTSIDE,
            );
            let f = &got.funcs[&F];
            assert!(
                !f.live.escaped_at.is_empty(),
                "{label} ({:?}): frame address in EBX passed to maybe target must escape",
                opt.mode
            );
        }
    }
}

/// `Site::to_ret`: a jump to the word at the entry esp, wherever esp is by then, and no other.
#[test]
fn jumps_to_the_return_address() {
    let cases: [(&str, bool, Body); 6] = [
        ("a stack probe", true, |a| {
            a.push(ecx)?;
            a.lea(ecx, dword_ptr(esp + 8))?;
            a.sub(ecx, eax)?;
            a.mov(eax, esp)?;
            a.mov(esp, ecx)?;
            a.mov(ecx, dword_ptr(eax))?;
            a.mov(eax, dword_ptr(eax + 4))?;
            a.jmp(eax)
        }),
        ("the address left on the stack", true, |a| {
            a.mov(eax, dword_ptr(esp))?;
            a.jmp(eax)
        }),
        ("popped", true, |a| {
            a.pop(ecx)?;
            a.jmp(ecx)
        }),
        ("a register", false, |a| a.jmp(eax)),
        ("an argument", false, |a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.jmp(eax)
        }),
        ("a pointer in memory", false, |a| a.jmp(dword_ptr(DATA))),
    ];
    for (name, to_ret, body) in cases {
        for opt in [STRICT, PRIVATE] {
            let got = facts(&[region(F, body)], opt);
            let sites = &got.funcs[&F].sites;
            assert_eq!(sites.len(), 1, "{name}");
            assert_eq!(sites[0].kind, SiteKind::Jump, "{name}");
            assert_eq!(sites[0].to_ret, to_ret, "{name}, {:?}", opt.mode);
        }
    }
}

/// A target that data flow alone knows may hand a stack address back, as one the call names may
/// (`a_callee_that_hands_back_a_frame_pointer`): a load through it may be of an argument.
#[test]
fn a_maybe_target_that_hands_back_a_frame_pointer() {
    const A: u32 = 0x3000;
    // The target is below its caller, so its facts are there first.
    let g: Body = |a| {
        a.mov(esi, F)?;
        a.call(A as u64)?;
        a.call(esi)?;
        a.mov(eax, dword_ptr(eax + 4))?;
        a.ret()
    };
    let stack: Body = |a| {
        a.lea(eax, dword_ptr(esp + 4))?;
        a.ret()
    };
    let data: Body = |a| {
        a.mov(eax, DATA)?;
        a.ret()
    };
    for mode in [Mode::Strict, Mode::Private] {
        // The function's own return says where esp is after the call.
        let opt = Options {
            mode,
            pops: true,
            ..STRICT
        };
        for (f, hands) in [(stack, true), (data, false)] {
            let got = facts(&[region(F, f), region(G, g), region(A, |a| a.ret())], opt);
            assert_eq!(got.funcs[&F].sum.ret_stack != 0, hands);
            let gf = &got.funcs[&G];
            assert_eq!((gf.sites[1].target, gf.sites[1].maybe), (None, Some(F)));
            assert_eq!(gf.live.args_indexed, hands, "{mode:?}");
        }
    }
}

/// A target that data flow alone knows and that never returns doesn't say the call never does: the
/// pointer may hold another function. What that does to the x87 stack isn't known.
#[test]
fn x87_after_a_maybe_target_that_never_returns() {
    // Below F: its facts are there when F is looked at.
    const T: u32 = 0x800;
    const A: u32 = 0x3000;
    let t: Body = |a| a.ud2();
    let f: Body = |a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.jz(l)?;
        a.mov(esi, T)?;
        a.call(A as u64)?;
        a.call(esi)?;
        a.ret()?;
        a.set_label(&mut l)?;
        a.fld1()?;
        a.ret()
    };
    let r = [region(T, t), region(F, f), region(A, |a| a.ret())];
    let refs: Vec<&Region> = r.iter().collect();
    // T's trap is said to be a breakpoint: nothing goes on for T.
    let outside = |at: u32| (at == T).then_some(0);
    let regs = POINTER_REGS_OUTSIDE;
    let got = analyze_closed(&refs, PRIVATE, &outside, &|_| false, [0; 3], regs).0;
    let of = |pc: u32| got.funcs[&pc].sum.x87_st;
    assert_eq!(of(T), X87_NONE);
    assert_ne!(of(F) & X87_POINTER, 0);
}

/// H273: an intra-frame `push target; ret` leaves x87 return depth unknown (both for the function
/// itself and for any caller calling it), while a normal `ret` keeps its proven x87 return depth.
#[test]
fn h273_intra_frame_push_ret_loses_x87_depth() {
    let intra: Body = |a| {
        a.fld1()?;
        a.push(G as u32)?;
        a.ret()
    };
    let normal: Body = |a| {
        a.fld1()?;
        a.ret()
    };
    let (s, p) = both(intra);
    for f in [&s, &p] {
        assert_eq!(
            f.sum.x87_ret_depth(),
            None,
            "H273: intra-frame push; ret must not claim a static x87 return depth"
        );
        assert_ne!(f.sum.x87_st & X87_UNKNOWN, 0);
    }
    let (ns, np) = both(normal);
    for f in [&ns, &np] {
        assert_eq!(
            f.sum.x87_ret_depth(),
            Some(1),
            "normal ret must still prove its x87 return depth"
        );
        assert_eq!(f.sum.x87_st, 0);
    }

    // Caller calling `intra` must also treat post-call x87 depth as unknown.
    let caller: Body = |a| {
        a.call(G as u64)?;
        a.ret()
    };
    let got = facts(&[region(F, caller), region(G, intra)], PRIVATE);
    assert_eq!(got.funcs[&G].sum.x87_ret_depth(), None);
    assert_eq!(got.funcs[&F].sum.x87_ret_depth(), None);
    assert_ne!(got.funcs[&F].sum.x87_st & X87_UNKNOWN, 0);
}

/// H273 (`front.rs:603`): even when `returns_flags` is false, an intra-frame `push target; ret`
/// must keep arithmetic flags live into `EXIT_RET` so a target reading flags sees the newly
/// computed ones, while a normal `ret` still drops dead arithmetic flags.
#[test]
fn h273_intra_frame_push_ret_keeps_flags_live_in_front() {
    use crate::ir::{EXIT_RET, P_FLAGS, Target};
    let lower =
        |body: Body| region_with(F, body, &[], |f| f.with_call_reads(HashSet::new(), false));
    let intra = lower(|a| {
        a.cmp(eax, 1)?;
        a.push(G as u32)?;
        a.ret()
    });
    let normal = lower(|a| {
        a.cmp(eax, 1)?;
        a.ret()
    });
    let ret_flags_op = |r: &Region| {
        r.blocks
            .iter()
            .flat_map(|b| b.ops.iter().map(move |op| (b, op)))
            .find_map(|(b, op)| match op {
                Op::Br(Target::Out(x)) if x.kind == EXIT_RET => {
                    Some(&b.ops[x.state[P_FLAGS as usize] as usize])
                }
                _ => None,
            })
            .unwrap()
            .clone()
    };
    assert!(
        !matches!(ret_flags_op(&intra), Op::Param(P_FLAGS)),
        "H273: intra-frame push; ret must compute updated flags into EXIT_RET (got {:?})",
        ret_flags_op(&intra)
    );
    assert!(
        matches!(ret_flags_op(&normal), Op::Param(P_FLAGS)),
        "normal ret with returns_flags=false must still elide dead cmp flags (got {:?})",
        ret_flags_op(&normal)
    );
}

/// H277, H280, H283: `intra_frame_ret_blocks` must track `esp` saved in callee-saved `ebx`/`esi`
/// across a `call`, must preserve `esp` across `div`/`idiv`'s `Select(LoadState(param_off(k)))`,
/// must NOT flag a normal epilogue restoring `esp` from `ebx`, and `tc_return_leaf` must reject
/// intra-frame `push; ret` while keeping normal return leaves eligible.
#[test]
fn h277_h280_h283_intra_frame_ret_ebx_esi_div_and_leaf() {
    let via_ebx = region(F, |a| {
        a.mov(ebx, esp)?;
        a.sub(esp, 16)?;
        a.call(G as u64)?;
        a.mov(esp, ebx)?;
        a.push(G as u32)?;
        a.ret()
    });
    assert!(
        crate::llvm::intra_frame_ret_blocks_with(&via_ebx, &|_| None)
            .into_iter()
            .any(|b| b),
        "H277: push; ret after restoring esp from ebx across call must be flagged"
    );

    let via_esi = region(F, |a| {
        a.mov(esi, esp)?;
        a.sub(esp, 16)?;
        a.call(G as u64)?;
        a.mov(esp, esi)?;
        a.push(G as u32)?;
        a.ret()
    });
    assert!(
        crate::llvm::intra_frame_ret_blocks_with(&via_esi, &|_| None)
            .into_iter()
            .any(|b| b),
        "H277: push; ret after restoring esp from esi across call must be flagged"
    );

    let normal_ebx = region(F, |a| {
        a.mov(ebx, esp)?;
        a.sub(esp, 16)?;
        a.call(G as u64)?;
        a.mov(esp, ebx)?;
        a.ret()
    });
    assert!(
        !crate::llvm::intra_frame_ret_blocks_with(&normal_ebx, &|_| None)
            .into_iter()
            .any(|b| b),
        "H277 negative: normal ret after restoring esp from ebx must NOT be flagged"
    );

    let after_div = region(F, |a| {
        a.cdq()?;
        a.idiv(ecx)?;
        a.push(G as u32)?;
        a.ret()
    });
    assert!(
        crate::llvm::intra_frame_ret_blocks_with(&after_div, &|_| None)
            .into_iter()
            .any(|b| b),
        "H283: push; ret after idiv must still track ESP through LoadState(param_off(6))"
    );

    // The same with esp kept in ebx, esi or edi over the divide: every register is reloaded after a
    // divide error, not only esp and ebp.
    let kept_over_div: [(&str, fn(&mut CodeAssembler) -> Result<(), IcedError>); 3] = [
        ("ebx", |a| {
            a.mov(ebx, esp)?;
            a.sub(esp, 16)?;
            a.cdq()?;
            a.idiv(ecx)?;
            a.mov(esp, ebx)?;
            a.push(G as u32)?;
            a.ret()
        }),
        ("esi", |a| {
            a.mov(esi, esp)?;
            a.sub(esp, 16)?;
            a.cdq()?;
            a.idiv(ecx)?;
            a.mov(esp, esi)?;
            a.push(G as u32)?;
            a.ret()
        }),
        ("edi", |a| {
            a.mov(edi, esp)?;
            a.sub(esp, 16)?;
            a.cdq()?;
            a.idiv(ecx)?;
            a.mov(esp, edi)?;
            a.push(G as u32)?;
            a.ret()
        }),
    ];
    for (keep, body) in kept_over_div {
        assert!(
            crate::llvm::intra_frame_ret_blocks_with(&region(F, body), &|_| None)
                .into_iter()
                .any(|b| b),
            "push; ret with esp kept in {keep} over an idiv"
        );
    }

    // H280: return_body / tc_return_leaf rejects intra-frame push; ret and accepts normal leaf.
    let intra_leaf = region(F, |a| {
        a.push(G as u32)?;
        a.ret()
    });
    let normal_leaf = region(F, |a| {
        a.add(eax, 1)?;
        a.ret()
    });
    assert!(!crate::llvm::tc_return_leaf(&intra_leaf));
    assert!(crate::llvm::tc_return_leaf(&normal_leaf));
}

/// H299: `front.rs::exit_flags` must forget tracked registers (`ebx`/`esi`/`edi`) when written
/// implicitly (e.g. `lodsd`, `rep movsd`, `cpuid`), so `mov esi, esp; lodsd; mov esp, esi; jmp eax`
/// does not falsely treat `esp` as unchanged (`Exact(0)`) and drop arithmetic flags as a tail jump.
#[test]
fn h299_step_esp_clears_implicit_register_writes() {
    use crate::ir::{EXIT_JUMP, P_FLAGS, Target};
    let lower =
        |body: Body| region_with(F, body, &[], |f| f.with_call_reads(HashSet::new(), false));
    let jump_flags_op = |r: &Region| {
        r.blocks
            .iter()
            .flat_map(|b| b.ops.iter().map(move |op| (b, op)))
            .find_map(|(b, op)| match op {
                Op::Br(Target::Out(x)) if x.kind == EXIT_JUMP => {
                    Some(&b.ops[x.state[P_FLAGS as usize] as usize])
                }
                _ => None,
            })
            .unwrap()
            .clone()
    };

    // 1. `lodsd` implicitly modifies `esi`.
    let with_lodsd = lower(|a| {
        a.mov(esi, esp)?;
        a.lodsd()?;
        a.mov(esp, esi)?;
        a.cmp(edx, 1)?;
        a.jmp(eax)
    });
    assert!(
        !matches!(jump_flags_op(&with_lodsd), Op::Param(P_FLAGS)),
        "H299: lodsd modifies esi so mov esp, esi; jmp eax must keep flags live (got {:?})",
        jump_flags_op(&with_lodsd)
    );

    // 2. `rep movsd` (block-ending End::Rep*) implicitly modifies `esi` and `edi`.
    let with_rep_movsd = lower(|a| {
        a.mov(esi, esp)?;
        a.rep().movsd()?;
        a.mov(esp, esi)?;
        a.cmp(edx, 1)?;
        a.jmp(eax)
    });
    assert!(
        !matches!(jump_flags_op(&with_rep_movsd), Op::Param(P_FLAGS)),
        "H299: rep movsd modifies esi so mov esp, esi; jmp eax must keep flags live (got {:?})",
        jump_flags_op(&with_rep_movsd)
    );

    // 3. `cpuid` implicitly writes `ebx`.
    let with_cpuid = lower(|a| {
        a.mov(ebx, esp)?;
        a.cpuid()?;
        a.mov(esp, ebx)?;
        a.cmp(edx, 1)?;
        a.jmp(eax)
    });
    assert!(
        !matches!(jump_flags_op(&with_cpuid), Op::Param(P_FLAGS)),
        "H299: cpuid modifies ebx so mov esp, ebx; jmp eax must keep flags live (got {:?})",
        jump_flags_op(&with_cpuid)
    );

    // 4. Negative control: unmodified `mov esi, esp; mov esp, esi; cmp edx, 1; jmp eax` keeps
    //    `esp == Exact(0)` (tail jump) and elides dead flags.
    let unchanged = lower(|a| {
        a.mov(esi, esp)?;
        a.mov(esp, esi)?;
        a.cmp(edx, 1)?;
        a.jmp(eax)
    });
    assert!(
        matches!(jump_flags_op(&unchanged), Op::Param(P_FLAGS)),
        "H299 control: unchanged esi copy tail jump must still elide dead flags (got {:?})",
        jump_flags_op(&unchanged)
    );
}

/// H303: `__SEH_epilog` (`pop ecx; pop edi; pop esi; pop ebx; leave; push ecx; ret`) is proved by
/// `facts_pops` to return its caller's own return address (`Sum::Moved`), so it must keep its x87
/// depth (`0`) and let `__try` callers returning float/double in `ST(0)` preserve `x87_ret_depth()
/// == Some(1)`, while a real `push target; ret` still loses x87 depth.
#[test]
fn h303_seh_epilog_keeps_x87_return_depth() {
    const H: u32 = 0x3000;
    let seh_epilog: Body = |a| {
        a.mov(ecx, dword_ptr(ebp - 0x10))?;
        a.mov(dword_ptr(DATA), ecx)?;
        a.pop(ecx)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.leave()?;
        a.push(ecx)?;
        a.ret()
    };
    let try_float: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 0x10)?;
        a.push(ebx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.fld(dword_ptr(DATA + 4))?;
        a.call(G as u64)?;
        a.ret()
    };
    let real_push_ret: Body = |a| {
        a.fld1()?;
        a.push(G as u32)?;
        a.ret()
    };
    let opt = Options {
        pops: true,
        ..PRIVATE
    };
    let got = facts(
        &[
            region(F, try_float),
            region(G, seh_epilog),
            region(H, real_push_ret),
        ],
        opt,
    );
    assert_eq!(
        got.funcs[&G].sum.x87_ret_depth(),
        Some(0),
        "H303: __SEH_epilog (Sum::Moved) must keep x87_ret_depth == Some(0)"
    );
    assert_eq!(
        got.funcs[&F].sum.x87_ret_depth(),
        Some(1),
        "H303: __try caller of __SEH_epilog returning float must keep x87_ret_depth == Some(1)"
    );
    assert_eq!(
        got.funcs[&H].sum.x87_ret_depth(),
        None,
        "H273: real push target; ret must still lose x87 depth"
    );
}

/// H388: `facts_pops` discards `sum`/`own` uniformly for every consumer when the solver fails
/// (`bounds` contradiction / non-convergence), while benign `apart` joins whose returning paths
/// are proved (e.g. a non-returning unknown-callee branch set aside before `mov esp, ebp; pop ebp;
/// ret`) keep their proved cleanup consistently across `facts_pops::solve` and `facts.rs`.
#[test]
fn h388_pops_sum_uniform_on_doubt_and_contradiction() {
    // 1. Contradictory open-call stack bounds: `call eax` followed by `add esp, 4` joining back
    //    to `entry` implies a negative callee pop (`y = -4 < x = 0`), failing `bounds()` and
    //    discarding `sum`/`own` uniformly.
    let bad_bounds: Body = |a| {
        let mut join = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(join)?;
        a.call(eax)?;
        a.add(esp, 4)?;
        a.set_label(&mut join)?;
        a.ret()
    };
    // 2. Benign `apart` join: one branch has an unbalanced unknown call, set aside into `apart`
    //    (`doubt = true`), while `mov esp, ebp; pop ebp; ret` proves `Sum::Own(0)` on all
    //    returning paths.
    let benign_frame: Body = |a| {
        let mut join = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.test(ecx, ecx)?;
        a.jz(join)?;
        a.push(1)?;
        a.call(eax)?;
        a.set_label(&mut join)?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    let opt = Options {
        pops: true,
        ..PRIVATE
    };
    let got_bad = facts(&[region(F, bad_bounds)], opt);
    assert!(
        !matches!(got_bad.funcs[&F].sum.cleanup, Cleanup::Known(_)),
        "H388: contradictory open-call bounds must not produce Cleanup::Known"
    );
    assert_eq!(got_bad.funcs[&F].returns, pops::Sum::Unknown);

    let got_ok = facts(&[region(F, benign_frame)], opt);
    assert_eq!(
        got_ok.funcs[&F].sum.cleanup,
        Cleanup::Known(0),
        "H388: benign `apart` join with EBP epilogue must keep Cleanup::Known(0)"
    );
    assert_eq!(got_ok.funcs[&F].returns, pops::Sum::Own(0));
}

/// H366 negative test: an ordinary frameless function that calls an unknown indirect callee and
/// tears down its stack (`add esp, 4; pop ebx; test eax, eax; ret`) must NOT mark `ret` as
/// intra-frame (keeping dead-flag elimination intact so code size does not regress), whereas
/// `push T; ret` or `mov [esp], T; ret` after the same call MUST keep flags live.
#[test]
fn h366_normal_import_caller_keeps_flags_dead_while_push_ret_keeps_live() {
    let lower_ret_flags = |body: Body, name: &str| -> u32 {
        let bytes = crate::tests_tcexec_fns::assemble(&crate::tests_tcexec_fns::b(body), F, name);
        let blocks = crate::tests_tcexec_fns::blocks_of(&bytes, F, &[]);
        let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed = crate::front::tcfn::form(F, &refs)
            .unwrap()
            .with_call_reads(HashSet::new(), false);
        let (r, _) = crate::front::tcfn::lower(&formed);
        r.blocks
            .iter()
            .find_map(|b| match b.ops.last() {
                Some(crate::ir::Op::Br(crate::ir::Target::Out(x)))
                    if x.kind == crate::ir::EXIT_RET =>
                {
                    Some(x.flags)
                }
                _ => None,
            })
            .expect("ret exit")
    };
    let normal_flags = lower_ret_flags(
        |a| {
            a.push(ebx)?;
            a.push(1)?;
            a.call(eax)?;
            a.add(esp, 4)?;
            a.pop(ebx)?;
            a.test(eax, eax)?;
            a.ret()
        },
        "h366_normal_import",
    );
    assert_eq!(
        normal_flags, 0,
        "normal frameless indirect-call epilogue must keep flags dead at ret"
    );
    let push_ret_flags = lower_ret_flags(
        |a| {
            a.push(1)?;
            a.call(eax)?;
            a.add(esp, 4)?;
            a.cmp(eax, 5)?;
            a.push(G as i32)?;
            a.ret()
        },
        "h366_push_ret_import",
    );
    assert_ne!(
        push_ret_flags, 0,
        "push T; ret after unknown-pop call must keep flags live at ret"
    );
    let store_tos_flags = lower_ret_flags(
        |a| {
            a.call(eax)?;
            a.cmp(eax, 5)?;
            a.mov(dword_ptr(esp), G as u32)?;
            a.ret()
        },
        "h366_store_tos_import",
    );
    assert_ne!(
        store_tos_flags, 0,
        "mov [esp], T; ret after unknown-pop call must keep flags live at ret"
    );
}

/// H401, H403, H404:
/// - H401: `mov [ebp-4], 0; push eax; ret` sets `ret_unknown = true` so `return_regs` preserves
///   `ecx` in an open target `T` (an unrelated constant store must NOT clear `ret_unknown`).
/// - H403: `pop ecx; cmp eax, 5; push G; ret` and `cmp eax, 5; mov [esp], G; ret` overwrite
///   `[entry_esp + 0]` (`ESP == 0`), so both `front.rs` (flags live) and `facts.rs`
///   (`ret_targets` includes `G`, NOT `rets_own`) must treat them as intra-frame `ret`s.
/// - H404: split chunks do not skip `intra_rets` (`cmp eax, 5; push G; ret` keeps flags live;
///   normal split-chunk epilogue keeps flags dead).
#[test]
fn h401_h403_h404_push_reg_slot0_and_split_chunk() {
    // 1. H401: `mov [ebp-4], 0; push eax; ret` must still set `ret_unknown = true` and preserve
    //    `ecx` in open function `T`.
    const CALLER: u32 = 0x1000;
    const MID: u32 = 0x1100;
    const TARGET: u32 = 0x1200;
    let r_caller = region(CALLER, |a| {
        a.call(MID as u64)?;
        a.add(eax, ecx)?;
        a.ret()
    });
    let r_mid = region(MID, |a| {
        a.mov(dword_ptr(ebp - 4), 0)?;
        a.push(eax)?;
        a.ret()
    });
    let r_target = region(TARGET, |a| {
        a.mov(ecx, 1)?;
        a.mov(eax, 2)?;
        a.ret()
    });
    let opt = Options {
        pops: true,
        ..PRIVATE
    };
    let got = facts(&[r_caller, r_mid, r_target], opt);
    assert!(
        got.funcs[&MID].ret_unknown,
        "H401: mov [ebp-4], 0; push eax; ret must set ret_unknown = true"
    );
    let empty = BTreeSet::new();
    let (need, _) = return_regs(
        &got,
        &Callers {
            open: &|pc| pc == TARGET,
            direct: &empty,
            indirect: 0,
            whole: &|_| None,
        },
        0,
    );
    assert_ne!(
        need[&TARGET] & (1 << ECX),
        0,
        "H401: TARGET reached by push eax; ret must keep ECX live"
    );

    // 2. H403: `pop edx; cmp eax, 5; push G; ret` and `cmp eax, 5; mov [esp], G; ret`.
    let check_h403 = |body: Body, name: &str| {
        let bytes = crate::tests_tcexec_fns::assemble(&crate::tests_tcexec_fns::b(body), F, name);
        let blocks = crate::tests_tcexec_fns::blocks_of(&bytes, F, &[]);
        let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed = crate::front::tcfn::form(F, &refs)
            .unwrap()
            .with_call_reads(HashSet::new(), false);
        let (r, _) = crate::front::tcfn::lower(&formed);
        let ret_flags = r
            .blocks
            .iter()
            .find_map(|b| match b.ops.last() {
                Some(crate::ir::Op::Br(crate::ir::Target::Out(x)))
                    if x.kind == crate::ir::EXIT_RET =>
                {
                    Some(x.flags)
                }
                _ => None,
            })
            .expect("ret exit");
        assert_ne!(ret_flags, 0, "H403 ({name}): flags must stay live at ret");
        let f_facts = facts(&[r], opt);
        assert!(
            f_facts.funcs[&F].ret_targets.contains(&G),
            "H403 ({name}): ret_targets must contain G, got {:?}",
            f_facts.funcs[&F].ret_targets
        );
        assert_eq!(
            f_facts.funcs[&F].counts.rets_own, 0,
            "H403 ({name}): overwritten [entry_esp] must not count as rets_own"
        );
    };
    check_h403(
        |a| {
            a.pop(edx)?;
            a.cmp(eax, 5)?;
            a.push(G as i32)?;
            a.ret()
        },
        "h403_pop_push_ret",
    );
    check_h403(
        |a| {
            a.cmp(eax, 5)?;
            a.mov(dword_ptr(esp), G as u32)?;
            a.ret()
        },
        "h403_mov_esp_ret",
    );

    // 3. H404: split chunk with `cmp eax, 5; push G; ret` keeps flags live; normal split chunk
    //    epilogue keeps flags dead.
    let lower_split_ret_flags = |body: Body, name: &str| -> u32 {
        let bytes = crate::tests_tcexec_fns::assemble(&crate::tests_tcexec_fns::b(body), F, name);
        let blocks = crate::tests_tcexec_fns::blocks_of(&bytes, F, &[]);
        let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed = crate::front::tcfn::form(F, &refs)
            .unwrap()
            .with_call_reads(HashSet::new(), false)
            .with_chunks(HashMap::from([(0x1500, 0x1500)]), 0x0f00);
        let (r, _) = crate::front::tcfn::lower(&formed);
        r.blocks
            .iter()
            .find_map(|b| match b.ops.last() {
                Some(crate::ir::Op::Br(crate::ir::Target::Out(x)))
                    if x.kind == crate::ir::EXIT_RET =>
                {
                    Some(x.flags)
                }
                _ => None,
            })
            .expect("ret exit")
    };
    assert_ne!(
        lower_split_ret_flags(
            |a| {
                a.cmp(eax, 5)?;
                a.push(G as i32)?;
                a.ret()
            },
            "h404_split_push_ret",
        ),
        0,
        "H404: split chunk with cmp; push G; ret must keep flags live"
    );
    assert_eq!(
        lower_split_ret_flags(
            |a| {
                a.pop(ebx)?;
                a.test(eax, eax)?;
                a.ret()
            },
            "h404_split_normal_ret",
        ),
        0,
        "H404: normal split chunk epilogue must keep flags dead"
    );
}

/// H365: `add esp, -4` uses `OpKind::Immediate8to32`, whose signed delta is `-4` (not `+252` from
/// `immediate32()`). `front.rs` must track the signed delta so `add esp, -4; mov [esp], G;
/// cmp eax, 5; ret` keeps `cmp` flags live into `EXIT_RET` even when `returns_flags == false`.
#[test]
fn h365_negative_imm8_add_esp_tracks_sign() {
    let bytes = crate::tests_tcexec_fns::assemble(
        &crate::tests_tcexec_fns::b(|a| {
            // 83 C4 FC = add esp, -4 (OpKind::Immediate8to32)
            a.add(esp, -4)?;
            a.mov(dword_ptr(esp), G as u32)?;
            a.cmp(eax, 5)?;
            a.ret()
        }),
        F,
        "h365_neg_imm8",
    );
    let blocks = crate::tests_tcexec_fns::blocks_of(&bytes, F, &[]);
    let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let formed = crate::front::tcfn::form(F, &refs)
        .unwrap()
        .with_call_reads(HashSet::new(), false);
    let (r, _) = crate::front::tcfn::lower(&formed);
    let ret_exit = r
        .blocks
        .iter()
        .find_map(|b| match b.ops.last() {
            Some(crate::ir::Op::Br(crate::ir::Target::Out(x))) if x.kind == crate::ir::EXIT_RET => {
                Some(x)
            }
            _ => None,
        })
        .expect("ret exit");
    assert_ne!(
        ret_exit.flags, 0,
        "H365: add esp, -4 (Immediate8to32) must keep cmp flags live at intra-frame ret"
    );
}

/// H367 + H368: `return_regs` propagates caller-live return registers (such as `ecx`) across
/// `push T; ret` directly to the pushed target `T` (including after unknown-ESP calls) without
/// adding `ecx` to unrelated address-taken / open functions (such as virtual methods).
#[test]
fn h367_h368_return_regs_targets_pushed_function_only() {
    const CALLER: u32 = 0x1000;
    const MID: u32 = 0x2000;
    const TARGET: u32 = 0x3000;
    const VIRTUAL: u32 = 0x4000;
    const MID_UNK: u32 = 0x5000;
    const TARGET_UNK: u32 = 0x6000;

    let caller: Body = |a| {
        a.call(MID as u64)?;
        a.mov(eax, ecx)?;
        a.call(MID_UNK as u64)?;
        a.add(eax, ecx)?;
        a.ret()
    };
    let mid: Body = |a| {
        a.push(TARGET as i32)?;
        a.ret()
    };
    // Unknown-ESP `push TARGET_UNK; ret` (`sub esp, edx` leaves ESP unknown before `push TARGET_UNK`).
    let mid_unk: Body = |a| {
        a.sub(esp, edx)?;
        a.push(TARGET_UNK as i32)?;
        a.xor(ecx, ecx)?;
        a.ret()
    };
    let target: Body = |a| {
        a.mov(ecx, 0x1234)?;
        a.ret()
    };
    let target_unk: Body = |a| {
        a.mov(ecx, 0x5678)?;
        a.ret()
    };
    let vmethod: Body = |a| {
        a.mov(eax, 1)?;
        a.ret()
    };

    let all = facts(
        &[
            region(CALLER, caller),
            region(MID, mid),
            region(TARGET, target),
            region(VIRTUAL, vmethod),
            region(MID_UNK, mid_unk),
            region(TARGET_UNK, target_unk),
        ],
        Options {
            pops: true,
            ..STRICT
        },
    );
    let none = BTreeSet::new();
    let callers = Callers {
        open: &|pc| pc == VIRTUAL || pc == TARGET || pc == TARGET_UNK,
        direct: &none,
        indirect: 0,
        whole: &|_| None,
    };
    let (need, indirect) = return_regs(&all, &callers, EAX);
    assert_ne!(
        need[&TARGET] & ECX,
        0,
        "H367: pushed target of push T; ret must preserve ECX"
    );
    assert_ne!(
        need[&TARGET_UNK] & ECX,
        0,
        "H367: pushed target of unknown-ESP ret must preserve ECX"
    );
    assert_eq!(
        need[&VIRTUAL] & ECX,
        0,
        "H368: unrelated open/virtual function must NOT gain ECX from push T; ret"
    );
    assert_eq!(
        indirect & ECX,
        0,
        "H368: constant push T; ret must NOT pollute indirect return_regs with ECX"
    );
}

/// H430 + H434 + H468 + H470: cross-block `mov [esp], T; ...; L: ret` marks `rets_elsewhere`
/// (not `rets_own`) even under `Mode::Strict` (where `State::mem` is not tracked, H468), a store
/// above the return slot (`mov [esp + 4], eax`) after an unknown-pop call does NOT flag
/// `intra_rets` in `front.rs`, and `leave; ret` in a split chunk is excluded from
/// `unknown_esp_rets` (H470).
#[test]
fn h430_cross_block_ret_slot_and_h434_store_above_slot0() {
    // 1. H430 / H468: `mov [esp], G; cmp eax, 5; jne L; inc edx; L: ret` under `Mode::Strict`
    //    (same mode `tc` uses in `RULE`: `vals.through` is false, so only function-wide
    //    `State::ret_slot_written` catches the overwrite in block L).
    let r = region(F, |a| {
        let mut l = a.create_label();
        a.mov(dword_ptr(esp), G as u32)?;
        a.cmp(eax, 5)?;
        a.jne(l)?;
        a.inc(edx)?;
        a.set_label(&mut l)?;
        a.ret()
    });
    let got_strict = facts(
        std::slice::from_ref(&r),
        Options {
            pops: true,
            ..STRICT
        },
    );
    assert_eq!(
        got_strict.funcs[&F].counts.rets_own, 0,
        "H430/H468: cross-block mov [esp], G must not count ret in block L as rets_own under Strict"
    );
    assert_eq!(
        got_strict.funcs[&F].counts.rets_elsewhere, 1,
        "H430/H468: cross-block mov [esp], G must count ret in block L as rets_elsewhere under Strict"
    );
    assert!(
        got_strict.funcs[&F].ret_unknown,
        "H430/H468: cross-block mov [esp], G under Strict must set ret_unknown so T keeps ECX"
    );
    let got_priv = facts(
        &[r],
        Options {
            pops: true,
            ..PRIVATE
        },
    );
    assert!(
        got_priv.funcs[&F].ret_targets.contains(&G),
        "H430: cross-block mov [esp], G must record G in ret_targets under Private"
    );

    // 2. H479 + H480: split chunks are omitted from `unknown_esp_rets` (whereas a non-split
    //    `sub esp, eax; ret` IS counted), and `leave; cmp eax, 5; push G; ret` inside a split
    //    chunk keeps flags live (`x.flags != 0`) because `leave` resets ESP to a clean baseline.
    let lower_chunk_or_fn = |body: Body, name: &str, split: bool| -> crate::ir::Region {
        let bytes = crate::tests_tcexec_fns::assemble(&crate::tests_tcexec_fns::b(body), F, name);
        let blocks = crate::tests_tcexec_fns::blocks_of(&bytes, F, &[]);
        let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let mut formed = crate::front::tcfn::form(F, &refs)
            .unwrap()
            .with_call_reads(HashSet::new(), false);
        if split {
            formed = formed.with_chunks(HashMap::from([(0x1500, 0x1500)]), 0x0f00);
        }
        crate::front::tcfn::lower(&formed).0
    };
    assert_eq!(
        lower_chunk_or_fn(
            |a| {
                a.sub(esp, eax)?;
                a.ret()
            },
            "h479_split_dynamic_esp_ret",
            true,
        )
        .unknown_esp_rets,
        0,
        "H479: split chunks must be omitted from unknown_esp_rets"
    );
    assert_eq!(
        lower_chunk_or_fn(
            |a| {
                a.sub(esp, eax)?;
                a.ret()
            },
            "h479_whole_dynamic_esp_ret",
            false,
        )
        .unknown_esp_rets,
        1,
        "H479: non-split dynamic sub esp, eax; ret must still be counted in unknown_esp_rets"
    );
    let chunk_leave_push_ret = lower_chunk_or_fn(
        |a| {
            a.leave()?;
            a.cmp(eax, 5)?;
            a.push(G)?;
            a.ret()
        },
        "h480_split_leave_cmp_push_ret",
        true,
    );
    let chunk_leave_flags = chunk_leave_push_ret
        .blocks
        .iter()
        .find_map(|b| match b.ops.last() {
            Some(crate::ir::Op::Br(crate::ir::Target::Out(x))) if x.kind == crate::ir::EXIT_RET => {
                Some(x.flags)
            }
            _ => None,
        })
        .expect("ret exit");
    assert_ne!(
        chunk_leave_flags, 0,
        "H480: leave; cmp; push T; ret in a split chunk must keep flags live"
    );

    // 2. H434: after an unknown-pop call, `mov [esp + 4], eax; cmp eax, 5; ret` writes above
    //    slot 0 and must keep flags dead (`x.flags == 0`), whereas `mov [esp], G` keeps them live.
    let lower_ret_flags = |body: Body, name: &str| -> u32 {
        let bytes = crate::tests_tcexec_fns::assemble(&crate::tests_tcexec_fns::b(body), F, name);
        let blocks = crate::tests_tcexec_fns::blocks_of(&bytes, F, &[]);
        let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed = crate::front::tcfn::form(F, &refs)
            .unwrap()
            .with_call_reads(HashSet::new(), false);
        let (r, _) = crate::front::tcfn::lower(&formed);
        r.blocks
            .iter()
            .find_map(|b| match b.ops.last() {
                Some(crate::ir::Op::Br(crate::ir::Target::Out(x)))
                    if x.kind == crate::ir::EXIT_RET =>
                {
                    Some(x.flags)
                }
                _ => None,
            })
            .expect("ret exit")
    };
    assert_eq!(
        lower_ret_flags(
            |a| {
                a.call(edx)?;
                a.mov(dword_ptr(esp + 4), eax)?;
                a.cmp(eax, 5)?;
                a.ret()
            },
            "h434_store_above_slot0",
        ),
        0,
        "H434: store to [esp + 4] after call must not trigger intra_rets"
    );
    assert_ne!(
        lower_ret_flags(
            |a| {
                a.call(edx)?;
                a.mov(dword_ptr(esp), G as u32)?;
                a.cmp(eax, 5)?;
                a.ret()
            },
            "h434_store_at_slot0",
        ),
        0,
        "H434: store to [esp] after call must still trigger intra_rets"
    );
}
