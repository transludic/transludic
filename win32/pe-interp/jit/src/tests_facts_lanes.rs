//! facts_lanes.rs (deusex-web issue 3097): the vector registers' words across calls, on small
//! functions through tc's front end.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use iced_x86::code_asm::*;

use crate::facts::lanes::{self, EVERY, Func, Kind, Lanes, Site};
use crate::facts::{Callers, analyze};
use crate::front::Formed;
use crate::ir::Region;
use crate::tests_facts::{Body, STRICT, ips, region, region_with};
use crate::tests_tcexec_fns::DATA;

const F: u32 = 0x1000;
const G: u32 = 0x2000;
const H: u32 = 0x3000;
const ZF: u32 = 1 << 6;

/// xmm `r`'s words of `mask`.
pub fn x(r: u32, mask: Lanes) -> Lanes {
    mask << (4 * r)
}

pub fn with(
    regions: &[Region],
    direct: &[u32],
    whole: &dyn Fn(u32) -> Option<u32>,
) -> BTreeMap<u32, Func> {
    with_open(regions, direct, &|_| false, whole)
}

/// `with`, `open` the functions whose address is somewhere.
fn with_open(
    regions: &[Region],
    direct: &[u32],
    open: &dyn Fn(u32) -> bool,
    whole: &dyn Fn(u32) -> Option<u32>,
) -> BTreeMap<u32, Func> {
    let refs: Vec<&Region> = regions.iter().collect();
    let facts = analyze(&refs, STRICT, &|_| None);
    let callers = Callers {
        open,
        direct: &direct.iter().copied().collect::<BTreeSet<_>>(),
        indirect: 0,
        whole,
    };
    lanes::analyze(&refs, &facts, &callers)
}

/// A chunk of a split function whose other chunk is at `sibling`, with the jumps between them
/// as constant returns, or as chunk exits (`chunks`).
pub fn chunk(pc: u32, sibling: u32, chunks: bool, body: Body) -> Region {
    region_with(pc, body, &[], |f: Formed| {
        if chunks {
            f.with_chunks(HashMap::from([(sibling, sibling)]), pc.min(sibling))
        } else {
            f.with_siblings(HashSet::from([sibling]))
        }
    })
}

pub fn of(bodies: &[(u32, Body)]) -> BTreeMap<u32, Func> {
    let r: Vec<Region> = bodies.iter().map(|&(pc, b)| region(pc, b)).collect();
    with(&r, &[], &|_| None)
}

fn call(f: &Func, k: usize) -> Site {
    *f.sites
        .iter()
        .filter(|s| s.kind == Kind::Call)
        .nth(k)
        .unwrap()
}

/// The words of a register count one by one, and only what something comes of is read.
#[test]
fn words_read_and_written() {
    let f = &of(&[(F, |a| {
        a.movaps(xmm1, xmm0)?;
        a.movss(dword_ptr(DATA), xmm1)?;
        a.addsd(xmm2, xmm3)?;
        a.movsd_2(qword_ptr(DATA), xmm2)?;
        // Reads nothing of xmm4, and nobody reads xmm5.
        a.xorps(xmm4, xmm4)?;
        a.movss(xmm5, xmm6)?;
        a.movaps(xmmword_ptr(DATA), xmm4)?;
        a.ret()
    })])[&F];
    assert_eq!(f.reads, x(0, 1) | x(2, 3) | x(3, 3));
    // movaps writes four words, addsd two, movss from a register one.
    assert_eq!(f.may, x(1, 15) | x(2, 3) | x(4, 15) | x(5, 1));
    assert_eq!(f.must, f.may);
    assert_eq!((f.need, f.enter), (0, f.reads));
    let ret = f.sites[0];
    assert_eq!((ret.kind, ret.after, ret.store), (Kind::Return, 0, 0));
}

/// A word written on one path only is read by what follows where the paths meet.
#[test]
fn written_on_one_path() {
    let f = &of(&[(F, |a| {
        let mut l = a.create_label();
        a.test(eax, eax)?;
        a.je(l)?;
        a.movss(xmm0, dword_ptr(DATA))?;
        a.set_label(&mut l)?;
        a.movss(dword_ptr(DATA), xmm0)?;
        a.ret()
    })])[&F];
    assert_eq!((f.reads, f.must, f.may), (x(0, 1), 0, x(0, 15)));
}

/// A convention of link-time code generation: G takes xmm1 and returns in xmm0; F keeps xmm2,
/// which G leaves alone, and xmm3, which G changes.
const CALLER: Body = |a| {
    a.movss(xmm1, dword_ptr(DATA))?;
    a.movss(xmm2, dword_ptr(DATA + 4))?;
    a.movss(xmm3, dword_ptr(DATA + 8))?;
    a.call(G as u64)?;
    a.addss(xmm0, xmm2)?;
    a.addss(xmm0, xmm3)?;
    a.movss(dword_ptr(DATA), xmm0)?;
    a.ret()
};

#[test]
fn floats_in_registers_across_a_call() {
    let all = of(&[
        (F, CALLER),
        (G, |a| {
            let mut l = a.create_label();
            a.movss(xmm0, xmm1)?;
            a.test(eax, eax)?;
            a.je(l)?;
            a.movss(xmm3, dword_ptr(DATA))?;
            a.set_label(&mut l)?;
            a.ret()
        }),
    ]);
    let (f, g) = (&all[&F], &all[&G]);
    // The path that leaves xmm3 as it was returns with what G was entered with.
    assert_eq!((g.reads, g.must), (x(1, 1) | x(3, 1), x(0, 1)));
    assert_eq!(g.may, x(0, 1) | x(3, 15));
    // F reads xmm0's first word, and xmm3's.
    assert_eq!(g.need, x(0, 1) | x(3, 1));
    assert_eq!(g.enter, x(1, 1) | x(3, 1));
    let ret = g.sites.iter().find(|s| s.kind == Kind::Return).unwrap();
    assert_eq!(ret.store, x(0, 1) | x(3, 1));
    let c = call(f, 0);
    assert_eq!(c.after, x(0, 1) | x(2, 1) | x(3, 1));
    assert_eq!(c.store, x(1, 1) | x(3, 1));
    assert_eq!(c.load, x(0, 1) | x(3, 1));
    assert_eq!((f.reads, f.enter), (0, 0));
}

/// A plain call moves nothing: G uses the registers for itself.
#[test]
fn an_ordinary_callee_takes_and_returns_nothing() {
    let all = of(&[
        (F, |a| {
            a.movss(xmm0, dword_ptr(DATA))?;
            a.movss(dword_ptr(DATA + 4), xmm0)?;
            a.call(G as u64)?;
            a.movss(xmm0, dword_ptr(DATA))?;
            a.movss(dword_ptr(DATA + 4), xmm0)?;
            a.ret()
        }),
        (G, |a| {
            a.movaps(xmm0, xmmword_ptr(DATA))?;
            a.movaps(xmmword_ptr(DATA), xmm0)?;
            a.ret()
        }),
    ]);
    for f in all.values() {
        assert_eq!((f.reads, f.need, f.enter), (0, 0, 0));
        assert!(f.sites.iter().all(|s| s.store | s.load == 0));
    }
}

/// What a continuation hands to its own return is read after the callee's too, by who reads it
/// there; code outside the regions reads everything a function may have changed.
#[test]
fn read_after_the_callers_return() {
    let bodies: [(u32, Body); 3] = [
        (F, |a| {
            a.call(G as u64)?;
            a.movss(dword_ptr(DATA), xmm0)?;
            a.ret()
        }),
        (G, |a| {
            a.call(H as u64)?;
            a.add(dword_ptr(DATA), 1)?;
            a.ret()
        }),
        (H, |a| {
            a.movsd_2(xmm0, qword_ptr(DATA))?;
            a.ret()
        }),
    ];
    let all = of(&bodies);
    assert_eq!((all[&H].need, all[&G].need), (x(0, 1), x(0, 1)));
    // G names no word: H's result stays where it is.
    let c = call(&all[&G], 0);
    assert_eq!((c.after, c.store, c.load & all[&G].own), (x(0, 1), 0, 0));
    let regions: Vec<Region> = bodies.iter().map(|&(pc, b)| region(pc, b)).collect();
    let all = with(&regions, &[G], &|_| None);
    assert_eq!((all[&H].need, all[&G].need), (x(0, 15), x(0, 15)));
}

/// Through a pointer everything written goes in, and what is read again comes back. A caller of
/// a function that calls through one hands over what it wrote too: G passes it on.
#[test]
fn through_a_pointer() {
    const K: u32 = 0x4000;
    let bodies: [(u32, Body); 4] = [
        (F, |a| {
            a.movss(xmm0, dword_ptr(DATA))?;
            a.movss(xmm1, dword_ptr(DATA))?;
            a.call(dword_ptr(DATA + 16))?;
            a.movss(dword_ptr(DATA + 4), xmm1)?;
            a.ret()
        }),
        (G, |a| {
            a.call(dword_ptr(DATA + 16))?;
            a.ret()
        }),
        (H, |a| {
            a.movss(xmm2, dword_ptr(DATA))?;
            a.call(G as u64)?;
            a.ret()
        }),
        (K, |a| {
            a.movss(xmm0, dword_ptr(DATA))?;
            a.movss(xmm1, dword_ptr(DATA))?;
            a.call(dword_ptr(DATA + 16))?;
            a.movss(dword_ptr(DATA + 4), xmm1)?;
            a.call(dword_ptr(DATA + 16))?;
            a.ret()
        }),
    ];
    let all = of(&bodies);
    let single = call(&all[&F], 0);
    assert_eq!((single.store, single.load), (x(0, 15) | x(1, 15), x(1, 1)));
    let (one, two) = (call(&all[&K], 0), call(&all[&K], 1));
    // A second pointer call follows, so every word is live after the first; nothing was written since.
    assert_eq!((one.store, one.load), (x(0, 15) | x(1, 15), EVERY));
    assert_eq!((two.store, two.load), (0, 0));
    assert_eq!((all[&G].reads, all[&G].may), (EVERY, EVERY));
    assert_eq!(call(&all[&H], 0).store, x(2, 15));
}

/// A function whose address is somewhere returns every word it may have changed, and so does
/// what it calls; one that only known calls reach, what those read.
#[test]
fn a_function_a_pointer_can_reach() {
    let bodies: [(u32, Body); 2] = [
        (F, |a| {
            a.movq(mm0, qword_ptr(DATA))?;
            a.call(G as u64)?;
            a.ret()
        }),
        (G, |a| {
            a.movaps(xmm0, xmmword_ptr(DATA))?;
            a.ret()
        }),
    ];
    let regions: Vec<Region> = bodies.iter().map(|&(pc, b)| region(pc, b)).collect();
    let stores = |open: &dyn Fn(u32) -> bool| {
        let all = with_open(&regions, &[], open, &|_| None);
        [F, G].map(|pc| all[&pc].sites.last().unwrap().store)
    };
    assert_eq!(stores(&|pc| pc == F), [x(8, 3), x(0, 15)]);
    assert_eq!(stores(&|pc| pc == G), [0, x(0, 15)]);
    assert_eq!(stores(&|_| false), [0, 0]);
}

/// A direct callee that wasn't lowered reads and changes everything, a jump there too.
#[test]
fn code_that_was_not_lowered() {
    let f = &of(&[(F, |a| {
        let mut l = a.create_label();
        a.movss(xmm0, dword_ptr(DATA))?;
        a.test(eax, eax)?;
        a.je(l)?;
        a.call(G as u64)?;
        a.movss(dword_ptr(DATA), xmm1)?;
        a.ret()?;
        a.set_label(&mut l)?;
        a.jmp(H as u64)
    })])[&F];
    let c = call(f, 0);
    assert_eq!((c.store, c.load), (x(0, 15), x(1, 1)));
    let j = f.sites.iter().find(|s| s.kind == Kind::Jump).unwrap();
    assert_eq!((j.target, j.store), (Some(H), x(0, 15)));
    assert_eq!(
        (f.reads, f.may, f.must),
        (EVERY & !x(0, 15), EVERY, x(0, 15))
    );
}

/// Over a cycle of calls: G calls itself with another value and reads what it returns.
#[test]
fn recursion() {
    let g = &of(&[(G, |a| {
        let mut l = a.create_label();
        a.dec(eax)?;
        a.je(l)?;
        a.addss(xmm0, xmm0)?;
        a.call(G as u64)?;
        a.set_label(&mut l)?;
        a.addss(xmm0, dword_ptr(DATA))?;
        a.movss(dword_ptr(DATA + 4), xmm0)?;
        a.ret()
    })])[&G];
    assert_eq!((g.reads, g.need, g.must), (x(0, 1), x(0, 1), x(0, 1)));
    let c = call(g, 0);
    assert_eq!((c.store, c.load), (x(0, 1), x(0, 1)));
}

/// A loop keeps its values: no word moves inside it.
#[test]
fn a_loop() {
    let f = &of(&[(F, |a| {
        let mut l = a.create_label();
        a.xorps(xmm0, xmm0)?;
        a.set_label(&mut l)?;
        a.addss(xmm0, dword_ptr(ecx))?;
        a.add(ecx, 4)?;
        a.dec(eax)?;
        a.jne(l)?;
        a.movss(dword_ptr(DATA), xmm0)?;
        a.ret()
    })])[&F];
    assert_eq!((f.reads, f.must), (0, x(0, 15)));
    assert_eq!(f.sites.len(), 1);
    assert!(f.blocks.contains(&x(0, 1)));
}

/// The chunks of a split function are one: what one leaves for a sibling is stored, and the
/// function reads what a chunk behind the first reads.
#[test]
fn chunks_of_a_split_function() {
    for chunks in [false, true] {
        let regions = [
            chunk(F, F + 0x100, chunks, |a| {
                a.movss(xmm0, dword_ptr(DATA))?;
                a.movss(xmm2, dword_ptr(DATA))?;
                a.jmp((F + 0x100) as u64)
            }),
            chunk(F + 0x100, F, chunks, |a| {
                a.addss(xmm0, xmm1)?;
                a.movss(dword_ptr(DATA), xmm0)?;
                a.ret()
            }),
        ];
        let all = with(&regions, &[], &|_| Some(F));
        let (a, b) = (&all[&F], &all[&(F + 0x100)]);
        assert_eq!((a.reads, b.reads), (x(1, 1), x(1, 1)));
        // xmm1 stays in the runtime CPU on the way; nobody reads xmm2.
        assert_eq!((a.enter, a.sites[0].store), (0, x(0, 1)));
        assert_eq!(b.enter, x(0, 1) | x(1, 1));
    }
}

/// A jump table of a chunk with an arm in a sibling: what that arm reads is stored.
#[test]
fn a_table_arm_in_another_chunk() {
    let body: Body = |a| {
        a.movss(xmm0, dword_ptr(DATA))?;
        a.movss(xmm2, dword_ptr(DATA))?;
        a.jmp(dword_ptr(eax * 4 + 0x5000))?;
        a.nop()?;
        a.ret()
    };
    let arm: Body = |a| {
        a.movss(dword_ptr(DATA), xmm0)?;
        a.ret()
    };
    let at = ips(F, body);
    for chunks in [false, true] {
        let first = region_with(F, body, &[at[3]], |f: Formed| {
            let f = f.with_jumps(HashMap::from([(at[2], vec![at[3], F + 0x100])]));
            if chunks {
                f.with_chunks(HashMap::from([(F + 0x100, F + 0x100)]), F)
            } else {
                f.with_siblings(HashSet::from([F + 0x100]))
            }
        });
        let regions = [first, chunk(F + 0x100, F, chunks, arm)];
        let a = &with(&regions, &[], &|_| Some(F))[&F];
        let stores: Vec<Lanes> = a.sites.iter().map(|s| s.store).collect();
        assert!(stores.contains(&x(0, 1)), "{stores:x?}");
    }
}

/// A jump through a register out of a chunk may go to a sibling: everything it holds is stored,
/// and its flags are read.
#[test]
fn an_indirect_jump_out_of_a_chunk() {
    let jump = chunk(F, F + 0x100, true, |a| {
        a.movss(xmm0, dword_ptr(DATA))?;
        a.jmp(eax)
    });
    let sum = analyze(&[&jump], STRICT, &|_| None).funcs[&F].sum;
    assert_eq!((sum.flags_read & ZF, sum.flags_pass & ZF), (ZF, 0));
    let ret = chunk(F, F + 0x100, true, |a| {
        a.movss(xmm0, dword_ptr(DATA))?;
        a.ret()
    });
    for (r, store) in [(jump, x(0, 15)), (ret, 0)] {
        let sibling = chunk(F + 0x100, F, true, |a| a.ret());
        let a = &with(&[r, sibling], &[], &|_| Some(F))[&F];
        assert_eq!(a.sites[0].store, store);
    }
}

/// A jump through a pointer out of a chunk may go to a sibling chunk (a table's arm in it), a
/// `ret` can't.
#[test]
fn a_jump_through_a_pointer_out_of_a_chunk() {
    let bodies: [(Body, Kind, Lanes); 2] = [
        (
            |a| {
                a.movss(xmm0, dword_ptr(DATA))?;
                a.jmp(ecx)
            },
            Kind::Jump,
            x(0, 15),
        ),
        (
            |a| {
                a.movss(xmm0, dword_ptr(DATA))?;
                a.add(esp, 16)?;
                a.ret_1(8)
            },
            Kind::Return,
            0,
        ),
    ];
    for (body, kind, store) in bodies {
        let regions = [
            chunk(F, F + 0x100, false, body),
            chunk(F + 0x100, F, false, |a| {
                a.movss(dword_ptr(DATA), xmm0)?;
                a.ret()
            }),
        ];
        let all = with(&regions, &[], &|_| Some(F));
        let s = all[&F].sites[0];
        assert_eq!((s.kind, s.store), (kind, store));
    }
}

/// The same word read before and after something wrote it is two values.
#[test]
fn a_word_read_again_after_a_write() {
    let f = &of(&[(F, |a| {
        a.movd(eax, xmm0)?;
        a.fxrstor(ptr(DATA))?;
        a.movd(edx, xmm0)?;
        a.xor(eax, edx)?;
        a.mov(dword_ptr(DATA), eax)?;
        a.ret()
    })])[&F];
    assert_eq!(f.reads, x(0, 1));
}

/// The mm registers, two words each.
#[test]
fn mmx_words() {
    let f = &of(&[(F, |a| {
        a.movq(mm1, mm0)?;
        a.movd(dword_ptr(DATA), mm1)?;
        a.emms()?;
        a.ret()
    })])[&F];
    assert_eq!((f.reads, f.may), (1 << 32, 3 << 36));
}

/// H273: at a `ret` flagged intra-frame (`push target; ret`), every vector lane is live so a
/// target reading xmm or mm lanes sees the updated values instead of stale CPU-state lanes. A
/// normal `ret` with no reading caller still stores nothing.
#[test]
fn h273_intra_frame_push_ret_keeps_vector_lanes_live() {
    let intra = &of(&[(F, |a| {
        a.movss(xmm0, dword_ptr(DATA))?;
        a.movq(mm0, qword_ptr(DATA))?;
        a.push(G as u32)?;
        a.ret()
    })])[&F];
    let expected = x(0, 15) | (3 << 32); // exit-kind-lint: ok
    assert_eq!(
        intra.sites[0].store, expected,
        "H273: intra-frame push; ret must store updated xmm0 and mm0 lanes"
    );
    assert_eq!(intra.sites[0].kind, Kind::Jump);

    let normal = &of(&[(F, |a| {
        a.movss(xmm0, dword_ptr(DATA))?;
        a.movq(mm0, qword_ptr(DATA))?;
        a.ret()
    })])[&F];
    assert_eq!(
        normal.sites[0].store, 0,
        "normal ret with no reading caller must not be forced to store vector lanes"
    );
    assert_eq!(normal.sites[0].kind, Kind::Return);
}

/// Shared-block propagation across multiple groups, non-returning sharers, and call edges is
/// exact and deterministic regardless of input region order (bug 3532).
#[test]
fn shared_blocks_propagate_need_deterministically() {
    const TAIL_AB: u32 = 0x5000;
    const TAIL_BC: u32 = 0x6000;
    const TRAP_BD: u32 = 0x7000;
    const D: u32 = 0x4000;

    // Helper: make a 2-block region that writes `xmm_reg` then branches to `shared_pc` (ret).
    let make_ret_sharer = |pc: u32, tail_pc: u32, body: Body| {
        let mut r = region(pc, body);
        assert!(r.blocks.len() >= 2);
        let last = r.blocks.len() - 1;
        r.blocks[last].pc = tail_pc;
        if let Some(e) = r.entries.last_mut() {
            e.0 = tail_pc;
        }
        r
    };

    // F calls A and reads xmm0[0] after return -> A.need gets xmm0[0].
    // A shares TAIL_AB with B (both returning) -> B.need gets xmm0[0] (B writes xmm0).
    // B also shares TAIL_BC with C (both returning) -> C.need gets xmm0[0] (C writes xmm0).
    // D shares TRAP_BD with B, where D only traps from TRAP_BD -> D.need stays 0.
    let f_reg = region(F, |a| {
        a.call(G as u64)?;
        a.movss(dword_ptr(DATA), xmm0)?;
        a.ret()
    });
    let g_reg = make_ret_sharer(G, TAIL_AB, |a| {
        let mut l = a.create_label();
        a.movss(xmm0, dword_ptr(DATA))?;
        a.test(eax, eax)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.ret()
    });
    // B (at H) shares both TAIL_AB (block 1) and TAIL_BC (block 2) plus TRAP_BD (block 3).
    let mut h_reg = region(H, |a| {
        let mut l1 = a.create_label();
        let mut l2 = a.create_label();
        let mut l3 = a.create_label();
        a.movss(xmm0, dword_ptr(DATA + 4))?;
        a.test(eax, eax)?;
        a.jz(l1)?;
        a.test(ecx, ecx)?;
        a.jz(l2)?;
        a.test(edx, edx)?;
        a.jz(l3)?;
        a.set_label(&mut l1)?;
        a.ret()?;
        a.set_label(&mut l2)?;
        a.ret()?;
        a.set_label(&mut l3)?;
        a.ud2()
    });
    let n = h_reg.blocks.len();
    assert!(n >= 4, "expected 4+ blocks in H, got {n}");
    h_reg.blocks[n - 3].pc = TAIL_AB;
    h_reg.blocks[n - 2].pc = TAIL_BC;
    h_reg.blocks[n - 1].pc = TRAP_BD;

    const C_PC: u32 = 0x3800;
    let c_reg = make_ret_sharer(C_PC, TAIL_BC, |a| {
        let mut l = a.create_label();
        a.movss(xmm0, dword_ptr(DATA + 8))?;
        a.test(eax, eax)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.ret()
    });
    let mut d_reg = region(D, |a| {
        let mut l = a.create_label();
        a.movss(xmm0, dword_ptr(DATA + 12))?;
        a.test(eax, eax)?;
        a.jz(l)?;
        a.ret()?;
        a.set_label(&mut l)?;
        a.ud2()
    });
    let dn = d_reg.blocks.len();
    d_reg.blocks[dn - 1].pc = TRAP_BD;

    let forward = [f_reg, g_reg, h_reg, c_reg, d_reg];
    let mut reversed = forward.clone();
    reversed.reverse();

    let res_fwd = with(&forward, &[], &|_| None);
    let res_rev = with(&reversed, &[], &|_| None);
    assert_eq!(format!("{res_fwd:?}"), format!("{res_rev:?}"));

    assert_eq!(res_fwd[&G].need, x(0, 1));
    assert_eq!(res_fwd[&H].need, x(0, 1));
    assert_eq!(res_fwd[&C_PC].need, x(0, 1));
    // D only shares the trapping block TRAP_BD with H (no return reachable from TRAP_BD in D),
    // so H's need must NOT propagate to D.
    assert_eq!(res_fwd[&D].need, 0);
}

/// 20,000 functions sharing one common returning tail run through facts + return_flags +
/// return_regs + lanes::analyze in linear time (bug 3532).
#[test]
fn many_functions_sharing_one_tail_scales_linearly() {
    const N: u32 = 20_000;
    const BASE: u32 = 0x0010_0000;
    const TAIL: u32 = 0x0080_0000;

    let template = region(BASE, |a| {
        let mut l = a.create_label();
        a.movss(xmm0, dword_ptr(DATA))?;
        a.test(eax, eax)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.ret()
    });
    let last = template.blocks.len() - 1;

    let mut regions: Vec<Region> = Vec::with_capacity(N as usize);
    for i in 0..N {
        let pc = BASE + i * 0x40;
        let mut r = template.clone();
        r.pc = pc;
        for (bi, b) in r.blocks.iter_mut().enumerate() {
            b.pc = if bi == last {
                TAIL
            } else {
                pc + (bi as u32) * 0x10
            };
        }
        for (epc, b) in &mut r.entries {
            *epc = r.blocks[*b as usize].pc;
        }
        regions.push(r);
    }

    let refs: Vec<&Region> = regions.iter().collect();
    let facts = analyze(&refs, STRICT, &|_| None);
    assert_eq!(facts.shared.len(), 1);
    assert_eq!(facts.shared[0].all.len(), N as usize);
    assert_eq!(facts.shared[0].returning.len(), N as usize);

    // Seed function 0 as called from outside so `need` propagates across all 20,000 sharers.
    let direct = BTreeSet::from([BASE]);
    let callers = Callers {
        open: &|_| false,
        direct: &direct,
        indirect: 0,
        whole: &|_| None,
    };
    let rflags = crate::facts::return_flags(&facts, &callers);
    let (rregs, _) = crate::facts::return_regs(&facts, &callers, 0);
    let lanes = lanes::analyze(&refs, &facts, &callers);

    assert_eq!(lanes.len(), N as usize);
    // Function 0 is directly called from outside (EVERY & may = xmm0[0..4]); every sharer of TAIL
    // inherits that need through the shared block group.
    for i in 0..N {
        let pc = BASE + i * 0x40;
        assert_eq!(lanes[&pc].need, x(0, 15), "func {i} ({pc:#x})");
        assert_ne!(rflags.need[&pc].0, 0, "return_flags func {i}");
        assert_ne!(rregs[&pc], 0, "return_regs func {i}");
    }
}

/// Many independent shared-tail pairs (10,000 pairs = 20,000 functions) stay linear in
/// `lanes::analyze` without scanning all pairs per function (bug 3532).
#[test]
fn many_independent_shared_pairs_scales_linearly() {
    const PAIRS: u32 = 10_000;
    const BASE: u32 = 0x0010_0000;
    const TAIL_BASE: u32 = 0x0080_0000;

    let template = region(BASE, |a| {
        let mut l = a.create_label();
        a.movss(xmm0, dword_ptr(DATA))?;
        a.test(eax, eax)?;
        a.jz(l)?;
        a.nop()?;
        a.set_label(&mut l)?;
        a.ret()
    });
    let last = template.blocks.len() - 1;

    let mut regions: Vec<Region> = Vec::with_capacity((PAIRS * 2) as usize);
    for p in 0..PAIRS {
        let tail = TAIL_BASE + p * 0x10;
        for side in 0..2u32 {
            let pc = BASE + (p * 2 + side) * 0x40;
            let mut r = template.clone();
            r.pc = pc;
            for (bi, b) in r.blocks.iter_mut().enumerate() {
                b.pc = if bi == last {
                    tail
                } else {
                    pc + (bi as u32) * 0x10
                };
            }
            for (epc, b) in &mut r.entries {
                *epc = r.blocks[*b as usize].pc;
            }
            regions.push(r);
        }
    }

    let refs: Vec<&Region> = regions.iter().collect();
    let facts = analyze(&refs, STRICT, &|_| None);
    assert_eq!(facts.shared.len(), PAIRS as usize);

    // Only pair 0's side 0 is externally called: pair 0's side 1 must inherit need, while all
    // other 9,999 pairs stay at 0.
    let direct = BTreeSet::from([BASE]);
    let callers = Callers {
        open: &|_| false,
        direct: &direct,
        indirect: 0,
        whole: &|_| None,
    };
    let lanes = lanes::analyze(&refs, &facts, &callers);
    assert_eq!(lanes[&BASE].need, x(0, 15));
    assert_eq!(lanes[&(BASE + 0x40)].need, x(0, 15));
    assert_eq!(lanes[&(BASE + 0x80)].need, 0);
    assert_eq!(lanes[&(BASE + (PAIRS * 2 - 1) * 0x40)].need, 0);
}
