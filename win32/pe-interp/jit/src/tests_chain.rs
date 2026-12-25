//! Chaining (chain.rs, deusex-web issue 2598): a region goes on in the next one without the host.
//!
//! Expected values come from the interpreter: `same` runs a program from the same state through
//! the interpreter's block loop alone and with the JIT as its hook, and compares everything the
//! guest can see, the thread's back-edge count and its spin waits. That alone would pass without
//! any chaining, so each test also says how many region entries a chain must have made. The tests
//! on one chain (`one`) check it by hand from the instructions' definitions (Intel SDM vol. 2:
//! CALL, RET, JMP, ADD).
//!
//! The regions are reached through registers (`call ebx`), which the front end doesn't inline.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering::Relaxed;

use iced_x86::code_asm::*;
use runtime::interp_api::{
    BlockExit, Flow, add_code_range, back_edges, edges_to_spin, resume, set_block_hook, set_enabled,
};
use runtime::{CPU, Cont, ContFn, Context, Flags, Memory};

use crate::tests_codewrite::{ON, compile, e2e_hook, put};
use crate::tests_exec::{DATA, DONE, STACK, serial};
use crate::tests_spin::{ARMED, BASE, SPINS, other_thread};
use crate::{
    CHAIN_MAX, CHAINED, CODE_MAP, EXT_RUNS, Ent, JIT, Jit, MAX_SLOTS, NO_SLOT, SLOTS, chain,
    executions, flow_key, front, ir,
};

type AsmFn = dyn Fn(&mut CodeAssembler) -> Result<(), IcedError> + Sync;

/// The programs' code: SPAN bytes each, `at(0)` the entry.
const CODE: u32 = 0x2800;
const SPAN: u32 = 0x40;
const fn at(k: u32) -> u32 {
    CODE + k * SPAN
}
/// A page of code of its own (chain_next's long program).
const LONG: u32 = 0x5000;
const IAT: u32 = DATA + 0x300;
/// The dword a builtin or a program leaves something in.
const OUT: u32 = DATA + 0x200;
const JUMP: u32 = 1;
const CALL: u32 = 3;
const RET: u32 = 4;

/// Builtins: write `at(7)`'s imm32 (`add eax, imm32`'s) from OUT; request an interrupt; count
/// five back edges, as guest code it calls back would; leave the back edges to the next spin wait
/// in OUT; xmm1 to OUT; return to at(6) (an exception's handler, a longjmp).
const BWRITE: u32 = 0x7200_0000;
const BREQUEST: u32 = 0x7200_0010;
const BEDGES: u32 = 0x7200_0020;
const BCOUNT: u32 = 0x7200_0030;
const BXMM: u32 = 0x7200_0040;
const BUNWIND: u32 = 0x7200_0050;
/// Calls the guest function at at(5).
const BCALLS: u32 = 0x7200_0060;

fn bwrite(ctx: &mut Context) -> Cont {
    ctx.pop32(); // call_builtin's marker return address
    let v = ctx.memory.read::<u32>(OUT);
    ctx.memory.write::<u32>(at(7) + 1, v);
    Cont(Context::return_from_x86, 0)
}
fn brequest(ctx: &mut Context) -> Cont {
    ctx.pop32();
    runtime::interrupt::request();
    Cont(Context::return_from_x86, 0)
}
fn bedges(ctx: &mut Context) -> Cont {
    ctx.pop32();
    back_edges(5);
    Cont(Context::return_from_x86, 0)
}
fn bcount(ctx: &mut Context) -> Cont {
    ctx.pop32();
    let n = ctx.memory.read::<u32>(OUT).rotate_left(5) ^ edges_to_spin();
    ctx.memory.write::<u32>(OUT, n);
    Cont(Context::return_from_x86, 0)
}
fn bxmm(ctx: &mut Context) -> Cont {
    ctx.pop32();
    let v = ctx.cpu64.xmm[1] as u32;
    ctx.memory
        .write::<u32>(OUT, v.wrapping_add(ctx.memory.read::<u32>(OUT)));
    ctx.cpu64.xmm[1] = (v as u128).wrapping_mul(3);
    Cont(Context::return_from_x86, 0)
}
fn bunwind(ctx: &mut Context) -> Cont {
    ctx.pop32();
    // The frames between are gone: esp as the handler's function had it.
    ctx.cpu.regs.esp = ctx.memory.read::<u32>(OUT);
    ctx.redirect = at(6);
    Cont(Context::return_from_x86, 0)
}

fn bcalls(ctx: &mut Context) -> Cont {
    ctx.pop32();
    let f = ctx.indirect32(at(5));
    ctx.call_guest(f, &[]);
    Cont(Context::return_from_x86, 0)
}

static BLOCKS: &[(u32, ContFn)] = &[
    (BWRITE, bwrite),
    (BREQUEST, brequest),
    (BEDGES, bedges),
    (BCOUNT, bcount),
    (BXMM, bxmm),
    (BUNWIND, bunwind),
    (BCALLS, bcalls),
    (runtime::RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

/// A program: its pieces' numbers (`at`) and code, and which pieces are compiled, each a region
/// of its own.
struct Prog<'a> {
    code: Vec<(u32, &'a AsmFn)>,
    heads: Vec<u32>,
}

fn context(p: &Prog) -> Context {
    set_enabled(true);
    add_code_range(CODE, CODE + 0x800, true);
    add_code_range(LONG, LONG + 0x1000, true);
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), BLOCKS, &[]);
    for (k, f) in &p.code {
        put(&mut ctx, at(*k), *f);
    }
    ctx
}

/// The entry state: eax = ebx = 0.., esp at DONE's slot, the pieces' addresses in ebx (1), ebp
/// (0), edi (2), DATA in esi.
fn enter(ctx: &mut Context, count: u32) {
    let r = &mut ctx.cpu.regs;
    (r.eax, r.edx, r.ecx) = (0x100, 0x7, count);
    (r.ebx, r.ebp, r.edi, r.esi) = (at(1), at(0), at(2), DATA);
    r.esp = STACK;
    ctx.cpu.flags = Flags::from_bits_retain(0x2);
    ctx.memory.write::<u32>(STACK, DONE);
    for k in 0..8 {
        ctx.cpu64.xmm[k] = (0x1111_1111u128 * (k as u128 + 1)) | (0x55 << 64);
    }
}

/// Make this thread's Jit with `p`'s heads compiled.
fn install(ctx: &Context, p: &Prog) {
    for &h in &p.heads {
        // Alone: one batch would drop the heads another region holds (issue 2742).
        compile(ctx, &[h]);
    }
}

/// Every region's code checked at the current epoch, as after an entry of each from the host.
fn check_all(j: &mut Jit, ctx: &Context) {
    for i in 0..j.regions.len() {
        if j.regions[i].is_some() {
            assert!(j.entry_code_ok(ctx, i), "unwritten code refused");
        }
    }
}

fn index(j: &Jit, pc: u32) -> usize {
    match j.map.get(&pc) {
        Some(&Ent::Done(i)) => i,
        _ => panic!("{pc:#x} not compiled"),
    }
}

/// One chain.
struct One {
    /// The exit: flow_key, `at` and the instructions run.
    flow: (u32, u32),
    at: u32,
    instrs: u32,
    /// The region it left, and the inline frame.
    last: u32,
    frame: u32,
    /// The calls it left open.
    open: Vec<u32>,
    /// Entries from chains, by head.
    runs: Vec<(u32, u32)>,
    ctx: Context,
}
impl One {
    fn runs(&self, pc: u32) -> u32 {
        self.runs.iter().find(|r| r.0 == pc).map_or(0, |r| r.1)
    }
    fn hops(&self) -> u32 {
        self.runs.iter().map(|r| r.1).sum()
    }
}

/// `p`'s region at at(0) entered once from the host, with every region's code just checked, and
/// left to chain at most `left` times.
fn one(p: &Prog, left: u32, init: &(dyn Fn(&mut Context) + Sync)) -> One {
    // The code epoch is process-wide: if another test's thread moved it between the checks and
    // the entry, the chain rightly ended early. Again, then, from the start.
    for _ in 0..1000 {
        let mut ctx = context(p);
        let done = std::thread::scope(|s| {
            s.spawn(|| {
                enter(&mut ctx, 3);
                init(&mut ctx);
                install(&ctx, p);
                let r = JIT.with(|j| {
                    let mut j = j.borrow_mut();
                    let j = j.as_mut().unwrap();
                    assert!(j.chain, "chaining is off");
                    let i = index(j, at(0));
                    let checked = runtime::code_epoch::get();
                    check_all(j, &ctx);
                    let (x, last, frame) = j.exec_chain(&mut ctx, i, left);
                    if j.entered_at != checked {
                        return None;
                    }
                    let l = j.links.as_ref().unwrap();
                    Some((
                        flow_key(x.next, &x.flow),
                        x.at,
                        x.instrs,
                        j.regions[last].as_ref().unwrap().pc,
                        frame,
                        j.open.rets().to_vec(),
                        j.regions
                            .iter()
                            .flatten()
                            .map(|r| (r.pc, l.runs(r.link.expect("a link"))))
                            .collect::<Vec<_>>(),
                    ))
                });
                JIT.with(|j| j.borrow_mut().take());
                r
            })
            .join()
            .expect("the run's thread")
        });
        if let Some((flow, at, instrs, last, frame, open, runs)) = done {
            return One {
                flow,
                at,
                instrs,
                last,
                frame,
                open,
                runs,
                ctx,
            };
        }
    }
    panic!("the code epoch never stood still");
}

/// What a run leaves: where it returned to, the registers, flags and vector registers, the data,
/// the stack and the code, the back edges to the next spin wait, and the spin waits.
#[derive(Clone, PartialEq)]
struct Left {
    to: u32,
    regs: [u32; 8],
    flags: u32,
    xmm: [u128; 8],
    data: Vec<u8>,
    stack: Vec<u8>,
    code: Vec<u8>,
    edges: u32,
    spins: u32,
}

/// Run `p` through the block loop from at(0) until it returns out of it, under the JIT or not,
/// after `pre` back edges: what it leaves, and the entries chains made.
fn run(p: &Prog, jit: bool, pre: u32, init: &(dyn Fn(&mut Context) + Sync)) -> (Left, u64) {
    let mut ctx = context(p);
    let chained = CHAINED.load(Relaxed);
    // The interpreter alone nests a host call for each guest call: in a debug build about 4 KB,
    // more than a test thread's 2 MiB for the deepest recursion here (issue 2878). The JIT's runs
    // keep that size: a chain is to use less.
    let stack = if jit { 2 << 20 } else { 64 << 20 };
    let thread = std::thread::Builder::new().stack_size(stack);
    let (to, edges, spins) = std::thread::scope(|s| {
        let done = thread.spawn_scoped(s, || {
            enter(&mut ctx, 3);
            init(&mut ctx);
            BASE.store(ctx.memory.as_ptr() as usize, Relaxed);
            if jit {
                install(&ctx, p);
                JIT.with(|j| check_all(j.borrow_mut().as_mut().unwrap(), &ctx));
                ON.with(|o| o.set(true));
            }
            back_edges(pre);
            SPINS.store(0, Relaxed);
            ARMED.store(true, Relaxed);
            let x = BlockExit {
                at: at(0),
                next: at(0),
                flow: Flow::Next,
                instrs: 0,
            };
            let to = resume(&mut ctx, x);
            ARMED.store(false, Relaxed);
            ON.with(|o| o.set(false));
            JIT.with(|j| j.borrow_mut().take());
            (to, edges_to_spin(), SPINS.load(Relaxed))
        });
        done.expect("a thread").join().expect("the run's thread")
    });
    let r = &ctx.cpu.regs;
    let bytes = |a: u32, n: usize| ctx.memory.bytes[a as usize..a as usize + n].to_vec();
    let left = Left {
        to,
        regs: [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi],
        flags: ctx.cpu.flags.bits(),
        xmm: ctx.cpu64.xmm[..8].try_into().unwrap(),
        data: bytes(DATA, 0x400),
        stack: bytes(STACK - 0x4000, 0x4100),
        code: bytes(CODE, 0x800),
        edges,
        spins,
    };
    (left, CHAINED.load(Relaxed) - chained)
}

/// `p` interpreted and under the JIT leave the same, at least `chained` region entries made by
/// chains. What the interpreter leaves.
fn same(
    name: &str,
    p: &Prog,
    pre: u32,
    chained: u64,
    init: &(dyn Fn(&mut Context) + Sync),
) -> Left {
    set_block_hook(e2e_hook);
    runtime::interrupt::set_spin_hook(other_thread);
    let (want, _) = run(p, false, pre, init);
    // Again if another test's thread moved the code epoch (as in `one`), which ends chains.
    for _ in 0..100 {
        let (got, n) = run(p, true, pre, init);
        let what = format!("{name}: pre {pre}");
        let fmask = !runtime::Flags::AF.bits();
        assert_eq!(
            (got.to, got.regs.map(Hex), got.flags & fmask),
            (want.to, want.regs.map(Hex), want.flags & fmask),
            "{what}: returned to, eax ecx edx ebx esp ebp esi edi, flags"
        );
        assert_eq!(
            (got.edges, got.spins),
            (want.edges, want.spins),
            "{what}: back edges to the next spin wait, spin waits"
        );
        let mut got_cmp = got.clone();
        got_cmp.flags &= fmask;
        let mut want_cmp = want.clone();
        want_cmp.flags &= fmask;
        assert!(
            got_cmp == want_cmp,
            "{what}: vector registers, data, stack or code"
        );
        if n >= chained {
            return want;
        }
    }
    panic!("{name}: pre {pre}: no run had {chained} region entries from chains");
}

#[derive(PartialEq)]
struct Hex(u32);
impl std::fmt::Debug for Hex {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{:#x}", self.0)
    }
}

/// `call ebx` at at(0), then at(7) = its continuation (a jump there: `call ebx` is 2 bytes).
fn call_ebx(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.call(ebx)?;
    a.jmp(at(7) as u64)
}
/// The continuation's address: `call_ebx`'s jump, compiled as a region itself.
const K: u32 = CODE + 2;

/// A call, its return, and a jump, each to a region: one chain from the entry to the last `ret`,
/// whose return address no call of the chain pushed.
#[test]
fn chain_call_ret_jump() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &call_ebx),
            (1, &|a| {
                a.add(eax, 0x10)?;
                a.ret()
            }),
            (2, &|a| {
                a.add(eax, 0x1000)?;
                a.ret()
            }),
            (7, &|a| {
                a.add(eax, 1)?;
                a.jmp(edi)
            }),
        ],
        heads: vec![at(0), K, at(1), at(2)],
    };
    let r = one(&p, CHAIN_MAX, &|_| {});
    assert_eq!(
        (r.flow, r.at, r.last, r.frame),
        ((RET, DONE), at(2) + 5, at(2), 0)
    );
    assert!(r.open.is_empty());
    assert_eq!([at(1), K, at(2)].map(|h| r.runs(h)), [1, 1, 1]);
    // call; add, ret; jmp, add, jmp; add, ret.
    assert_eq!(r.instrs, 8);
    let g = &r.ctx.cpu.regs;
    assert_eq!((g.eax, g.esp), (0x100 + 0x10 + 1 + 0x1000, STACK + 4));
    assert_eq!(r.ctx.memory.read::<u32>(STACK - 4), K, "the pushed address");
    // One transfer allowed: the callee's `ret` is the host's, the call open.
    let r = one(&p, 1, &|_| {});
    assert_eq!((r.flow, r.at, r.last), ((RET, K), at(1) + 5, at(1)));
    assert_eq!((r.open, r.instrs), (vec![K], 3));
    // None: the call is the host's, which pushes.
    let r = one(&p, 0, &|_| {});
    assert_eq!((r.flow, r.at, r.last), ((CALL, at(1)), at(0), at(0)));
    assert_eq!((r.open, r.ctx.cpu.regs.esp), (vec![], STACK));
    same("call, ret, jump", &p, 0, 3, &|_| {});
}

/// A region cut at its instruction limit (EXIT_NEXT) goes on in the region that starts there.
#[test]
fn chain_next() {
    let _serial = serial();
    let n = front::MAX_INSTRS_PER_BLOCK as u32 + 10;
    // `inc eax` (one byte), from a jump at at(0).
    let code = |stop: Option<u32>| Prog {
        code: vec![(0, &|a| a.jmp(LONG as u64))],
        heads: [Some(at(0)), stop].into_iter().flatten().collect(),
    };
    let init = |ctx: &mut Context| {
        for k in 0..n {
            ctx.memory.write::<u8>(LONG + k, 0x40);
        }
        ctx.memory.write::<u8>(LONG + n, 0xc3);
    };
    let r = one(&code(None), CHAIN_MAX, &init);
    assert_eq!(r.flow.0, 0, "not cut: {:x?}", r.flow);
    let stop = r.flow.1;
    let r = one(&code(Some(stop)), CHAIN_MAX, &init);
    assert_eq!((r.flow, r.runs(stop)), ((RET, DONE), 1));
    assert_eq!((r.ctx.cpu.regs.eax, r.instrs), (0x100 + n, n + 2));
    same("next", &code(Some(stop)), 0, 1, &init);
}

/// The callee changes its return address, on the stack: it returns where that points, and the
/// callers' calls are over (interp.rs: `run` returned elsewhere). Then it returns to its caller's
/// caller, past a call of the chain that never gets its return.
#[test]
fn chain_altered_return() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &call_ebx),
            (1, &|a| {
                a.add(eax, 2)?;
                a.mov(dword_ptr(esp), at(5) as i32)?;
                a.ret()
            }),
            (5, &|a| {
                a.add(eax, 0x5000)?;
                a.ret()
            }),
            (7, &|a| a.ret()),
        ],
        heads: vec![at(0), K, at(1), at(5)],
    };
    let r = one(&p, CHAIN_MAX, &|_| {});
    assert_eq!((r.flow, r.open.clone()), ((RET, at(5)), vec![K]));
    assert_eq!((r.runs(at(1)), r.runs(at(5)), r.runs(K)), (1, 0, 0));
    let w = same("altered return", &p, 0, 1, &|_| {});
    assert_eq!(w.to, at(5));
    // at(0) calls at(1), which calls at(2), which returns to at(0)'s continuation.
    let p = Prog {
        code: vec![
            (0, &call_ebx),
            (1, &|a| {
                a.call(edi)?;
                a.add(eax, 0x7000)?;
                a.ret()
            }),
            (2, &|a| {
                a.add(eax, 2)?;
                a.add(esp, 4)?;
                a.ret()
            }),
            (7, &|a| {
                a.add(eax, 0x10)?;
                a.ret()
            }),
        ],
        heads: vec![at(0), K, at(1), at(1) + 2, at(2)],
    };
    let r = one(&p, CHAIN_MAX, &|_| {});
    assert_eq!((r.flow, r.open.clone()), ((RET, K), vec![K, at(1) + 2]));
    let w = same("return past a call", &p, 0, 2, &|_| {});
    assert_eq!((w.to, w.regs[0]), (DONE, 0x100 + 2 + 0x10));
}

/// The callee rewrites the code it returns to: by a store of its own, by a builtin run in place,
/// by a fallback (`rep stosb`), and by the push of a return address. The new code runs.
#[test]
fn chain_code_written_between_call_and_return() {
    let _serial = serial();
    let k: &AsmFn = &|a| {
        a.add(eax, 0x1111_1111)?;
        a.ret()
    };
    // The immediate of `add eax, imm32` (05 id) at at(7).
    const IMM: i32 = at(7) as i32 + 1;
    let place = |ctx: &mut Context| {
        // at(7) right behind the call: `call ebx` at at(7) - 2, entered by a jump at at(0).
        ctx.memory.write::<[u8; 2]>(at(7) - 2, [0xff, 0xd3]);
        ctx.memory.write::<u32>(OUT, 0x2222_2222);
        ctx.memory.write::<u32>(IAT, BWRITE);
    };
    let enter: &AsmFn = &|a| a.jmp(at(7) as u64 - 2);
    let store: &AsmFn = &|a| {
        a.mov(edx, dword_ptr(OUT))?;
        a.mov(dword_ptr(IMM), edx)?;
        a.ret()
    };
    let thunk: &AsmFn = &|a| {
        a.call(at(3) as u64)?;
        a.ret()
    };
    let stosb: &AsmFn = &|a| {
        a.mov(edi, IMM)?;
        a.mov(edx, eax)?;
        a.mov(eax, 0x22)?;
        a.mov(ecx, 4)?;
        a.rep().stosb()?;
        a.mov(eax, edx)?;
        a.ret()
    };
    let builtins = EXT_RUNS.load(Relaxed);
    for (name, callee) in [("store", store), ("builtin", thunk), ("fallback", stosb)] {
        let p = Prog {
            code: vec![
                (0, enter),
                (1, callee),
                (3, &|a| a.jmp(dword_ptr(IAT))),
                (7, k),
            ],
            heads: vec![at(0), at(1), at(7)],
        };
        let r = one(&p, CHAIN_MAX, &place);
        assert_eq!((r.flow, r.runs(at(1))), ((RET, at(7)), 1), "{name}");
        assert_eq!((r.runs(at(7)), r.open), (0, vec![at(7)]), "{name}");
        let w = same(name, &p, 0, 1, &place);
        assert_eq!(w.regs[0], 0x100 + 0x2222_2222, "{name}");
    }
    assert!(EXT_RUNS.load(Relaxed) > builtins, "no builtin run in place");
    // `call ebx` with esp just above the immediate: the return address is the new immediate.
    let p = Prog {
        code: vec![
            (0, &|a| {
                a.mov(esp, IMM + 4)?;
                a.jmp(at(7) as u64 - 2)
            }),
            (1, &|a| {
                a.add(eax, 1)?;
                a.ret()
            }),
            (7, &|a| {
                a.add(eax, 0x1111_1111)?;
                a.mov(esp, STACK)?;
                a.ret()
            }),
        ],
        heads: vec![at(0), at(1), at(7)],
    };
    let r = one(&p, CHAIN_MAX, &place);
    assert_eq!(
        (r.flow, r.hops()),
        ((CALL, at(1)), 0),
        "the push is the host's"
    );
    let w = same("push", &p, 0, 0, &place);
    assert_eq!(w.regs[0], 0x100 + 1 + at(7));
}

/// Recursion, deeper than the chain keeps return addresses for and deeper than a chain is long:
/// each level returns to the one above.
#[test]
fn chain_recursion() {
    let _serial = serial();
    let p = Prog {
        code: vec![(0, &|a| {
            let mut out = a.create_label();
            a.dec(ecx)?;
            a.jz(out)?;
            a.push(ecx)?;
            a.call(ebp)?;
            a.pop(ecx)?;
            a.imul_3(eax, eax, 3)?;
            a.add(eax, ecx)?;
            a.set_label(&mut out)?;
            a.ret()
        })],
        heads: vec![at(0)],
    };
    // The continuation, after dec (1), jz (2), push (1), call (2).
    let k = at(0) + 6;
    let p = Prog {
        heads: vec![at(0), k],
        ..p
    };
    let r = one(&p, CHAIN_MAX, &|ctx| ctx.cpu.regs.ecx = 1000);
    // RETS calls, the next is the host's.
    assert_eq!(
        (r.flow, r.open),
        ((CALL, at(0)), vec![k; ir::RETS as usize])
    );
    for n in [2, 16, 17, 18, 40, 700] {
        let least = if n > 2 { n as u64 / 2 } else { 1 };
        same("recursion", &p, 0, least, &|ctx| ctx.cpu.regs.ecx = n);
    }
}

thread_local! {
    /// The most nested host calls at a block head (`depth_hook`).
    static DEEPEST: Cell<u32> = const { Cell::new(0) };
}

/// `e2e_hook`, noting the depth at each block head, interpreted or not.
fn depth_hook(ctx: &mut Context, pc: u32) -> Option<BlockExit> {
    DEEPEST.with(|d| d.set(d.get().max(ctx.depth)));
    e2e_hook(ctx, pc)
}

/// The bound on nested host calls (Context::depth) holds all through a recursion whose every
/// level leaves its chain with its call open: a loop in it takes the 64 back edges of the
/// countdown.
#[test]
fn chain_keeps_the_depth_bound() {
    let _serial = serial();
    let p = Prog {
        code: vec![(0, &|a| {
            let mut out = a.create_label();
            let mut spin = a.create_label();
            a.dec(ecx)?;
            a.jz(out)?;
            a.mov(edx, 70)?;
            a.set_label(&mut spin)?;
            a.dec(edx)?;
            a.jnz(spin)?;
            a.push(ecx)?;
            a.call(ebp)?;
            a.pop(ecx)?;
            a.lea(eax, ptr(eax + eax * 2))?;
            a.add(eax, ecx)?;
            a.set_label(&mut out)?;
            a.ret()
        })],
        heads: vec![at(0)],
    };
    const BOUND: u32 = 60;
    set_block_hook(depth_hook);
    let run = |jit: bool| {
        let mut ctx = context(&p);
        let chained = CHAINED.load(Relaxed);
        let deepest = std::thread::scope(|s| {
            s.spawn(|| {
                enter(&mut ctx, 500);
                if jit {
                    install(&ctx, &p);
                    ON.with(|o| o.set(true));
                }
                runtime::interrupt::set_max_depth(BOUND);
                let f = ctx.indirect32(at(0));
                ctx.call_guest(f, &[]);
                runtime::interrupt::set_max_depth(u32::MAX);
                ON.with(|o| o.set(false));
                JIT.with(|j| j.borrow_mut().take());
                DEEPEST.with(Cell::get)
            })
            .join()
            .expect("the run's thread")
        });
        let r = &ctx.cpu.regs;
        ((r.eax, r.esp), deepest, CHAINED.load(Relaxed) - chained)
    };
    let (want, deepest, _) = run(false);
    // A call is refused at the bound (interp.rs `run`), so the last one made runs at it.
    assert_eq!(deepest, BOUND, "interpreted");
    let (got, deepest, chained) = run(true);
    set_block_hook(e2e_hook);
    assert_eq!(got, want);
    assert!(deepest <= BOUND, "{deepest} nested host calls");
    assert!(chained > 0, "no chain");
}

/// `p` run from at(0) until its thread panics: the message, the registers and the stack it left,
/// and the entries chains made. The failure is the host's, noted as an unknown address (runtime
/// machine.rs dispatch_slow), not a region's.
fn run_to_panic(
    p: &Prog,
    jit: bool,
    init: &(dyn Fn(&mut Context) + Sync),
) -> (String, [u32; 8], Vec<u8>, u64) {
    let mut ctx = context(p);
    let chained = CHAINED.load(Relaxed);
    let msg = std::thread::scope(|s| {
        s.spawn(|| {
            enter(&mut ctx, 3);
            init(&mut ctx);
            if jit {
                install(&ctx, p);
                ON.with(|o| o.set(true));
            }
            let x = BlockExit {
                at: at(0),
                next: at(0),
                flow: Flow::Next,
                instrs: 0,
            };
            let r = catch_unwind(AssertUnwindSafe(|| resume(&mut ctx, x)));
            assert_eq!(runtime::take_failure(), Some(("unknown-addr", 0)));
            ON.with(|o| o.set(false));
            JIT.with(|j| j.borrow_mut().take());
            let e = r.expect_err("it returned");
            let text = e.downcast_ref::<String>().cloned();
            text.unwrap_or_else(|| "a panic without a message".to_string())
        })
        .join()
        .expect("the run's thread")
    });
    let r = &ctx.cpu.regs;
    (
        msg,
        [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi],
        ctx.memory.bytes[STACK as usize - 0x100..STACK as usize + 0x100].to_vec(),
        CHAINED.load(Relaxed) - chained,
    )
}

/// at(0) goes on at at(2), by a jump the chain takes; `last` is at(2)'s end, with ebx = 0.
fn to_null(name: &str, last: &AsmFn) {
    let p = Prog {
        code: vec![
            (0, &|a| {
                a.add(eax, 3)?;
                a.jmp(edi)
            }),
            (2, last),
        ],
        heads: vec![at(0), at(2)],
    };
    set_block_hook(e2e_hook);
    let null = |ctx: &mut Context| ctx.cpu.regs.ebx = 0;
    let want = run_to_panic(&p, false, &null);
    assert!(want.0.starts_with("jmp to unknown addr 0;"), "{}", want.0);
    let got = run_to_panic(&p, true, &null);
    assert_eq!(got.0, want.0, "{name}: the failure");
    assert_eq!(got.1.map(Hex), want.1.map(Hex), "{name}: the registers");
    assert!(got.2 == want.2, "{name}: the stack");
    assert!(got.3 > 0, "{name}: no chain");
}

/// A null pointer called in a chain: address 0, which marks a free link, is no region's. It
/// fails as the interpreter's call does, with the return address pushed.
#[test]
fn chain_call_to_null() {
    let _serial = serial();
    to_null("call", &|a| {
        a.add(eax, 5)?;
        a.call(ebx)
    });
}

/// A jump to a null pointer in a chain.
#[test]
fn chain_jump_to_null() {
    let _serial = serial();
    to_null("jmp", &|a| {
        a.add(eax, 5)?;
        a.jmp(ebx)
    });
}

/// Returns to address 0 in a chain: out of its first region's function, with no call of the
/// chain open (the word below S_RETS, which holds 0, is no return address), and out of a call,
/// whose callee changed its return address to 0.
#[test]
fn chain_return_to_null() {
    let _serial = serial();
    let none_open = Prog {
        code: vec![(0, &|a| a.jmp(edi)), (2, &|a| a.ret())],
        heads: vec![at(0), at(2)],
    };
    let left = same("no call open", &none_open, 0, 1, &|ctx| {
        ctx.memory.write::<u32>(STACK, 0)
    });
    assert_eq!((left.to, left.regs[4]), (0, STACK + 4));
    let out_of_a_call = Prog {
        code: vec![
            (0, &call_ebx),
            (1, &|a| {
                a.mov(dword_ptr(esp), 0)?;
                a.ret()
            }),
            (7, &|a| a.ret()),
        ],
        heads: vec![at(0), K, at(1)],
    };
    let left = same("out of a call", &out_of_a_call, 0, 1, &|_| ());
    assert_eq!((left.to, left.regs[4]), (0, STACK));
}

/// A `ret` with no call of the chain open is the host's whatever the word below S_RETS holds:
/// here the address of a region.
#[test]
fn chain_return_with_no_call_open() {
    let _serial = serial();
    let p = Prog {
        code: vec![(0, &|a| a.ret()), (2, &|a| a.ret())],
        heads: vec![at(0), at(2)],
    };
    let mut ctx = context(&p);
    enter(&mut ctx, 0);
    ctx.memory.write::<u32>(STACK, at(2));
    install(&ctx, &p);
    JIT.with(|j| {
        let mut j = j.borrow_mut();
        let j = j.as_mut().unwrap();
        let slot = j.store.data().slot;
        // SAFETY: in the state slot, between S_FCW and S_RETS.
        unsafe { (slot.add(ir::S_RETS as usize - 4) as *mut u32).write(at(2)) };
        let i = index(j, at(0));
        let (x, last, _) = j.exec_chain(&mut ctx, i, CHAIN_MAX);
        // SAFETY: as above; the next thread's slot is as a new one.
        unsafe { (slot.add(ir::S_RETS as usize - 4) as *mut u32).write(0) };
        assert_eq!((flow_key(x.next, &x.flow), last), ((RET, at(2)), i));
        assert_eq!(j.open.n, 0);
    });
    JIT.with(|j| j.borrow_mut().take());
}

/// A thread with no state slot left is interpreted: the slots grew with the chain's part of them
/// (ir::S_RETS), so fewer threads have one.
#[test]
fn chain_thread_without_a_slot() {
    let _serial = serial();
    let p = Prog {
        code: vec![(0, &call_ebx), (1, &|a| a.ret()), (7, &|a| a.ret())],
        heads: vec![],
    };
    set_block_hook(e2e_hook);
    let slots = || SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    let go = |jit: bool| {
        let mut ctx = context(&p);
        std::thread::scope(|s| {
            s.spawn(|| {
                enter(&mut ctx, 3);
                ON.with(|o| o.set(jit));
                let x = BlockExit {
                    at: at(0),
                    next: at(0),
                    flow: Flow::Next,
                    instrs: 0,
                };
                let to = resume(&mut ctx, x);
                let interpreted = JIT.with(|j| j.borrow_mut().take().is_none());
                ((to, ctx.cpu.regs.esp), interpreted)
            })
            .join()
            .expect("the run's thread")
        })
    };
    let (want, _) = go(false);
    assert_eq!(want, (DONE, STACK + 4));
    let refused = NO_SLOT.load(Relaxed);
    let mut taken = Vec::new();
    // Again if a slot came back meanwhile: an earlier test's thread gives its own back when it
    // ends, after that test.
    let refusals = (0..1000).find_map(|_| {
        taken.extend(std::iter::from_fn(|| slots().alloc(MAX_SLOTS)));
        let (got, interpreted) = go(true);
        assert_eq!(got, want);
        interpreted.then(|| NO_SLOT.load(Relaxed) - refused)
    });
    for &k in &taken {
        slots().release(k);
    }
    assert_eq!(refusals, Some(1));
}

/// The report's region entries: each from the host and each from a chain once, those before a
/// builtin that ends the chain too; the same with the regions live, retired, and their thread
/// gone.
#[test]
fn chain_entries_are_counted_once() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &call_ebx),
            (1, &|a| {
                a.call(at(3) as u64)?;
                a.ret()
            }),
            (3, &|a| a.jmp(dword_ptr(IAT))),
            (7, &|a| a.ret()),
        ],
        heads: vec![at(0), K, at(1)],
    };
    // From the host at at(0); by the chain at at(1), and at K unless the builtin counted back
    // edges, which ends the chain in at(1).
    for (b, hops) in [(BEDGES, 1), (BCOUNT, 2)] {
        let mut ctx = context(&p);
        enter(&mut ctx, 3);
        ctx.memory.write::<u32>(IAT, b);
        install(&ctx, &p);
        let before = executions();
        let since = || {
            let now = executions();
            (now.0 - before.0, now.1 - before.1)
        };
        JIT.with(|j| {
            let mut j = j.borrow_mut();
            let j = j.as_mut().unwrap();
            let i = index(j, at(0));
            let (x, _, _) = j.exec_chain(&mut ctx, i, CHAIN_MAX);
            let want = (1 + hops, x.instrs as u64);
            assert_eq!(since(), want, "{b:#x}: live");
            j.retire(i);
            assert_eq!(since(), want, "{b:#x}: one retired");
        });
        let live = since();
        JIT.with(|j| j.borrow_mut().take());
        assert_eq!(since(), live, "{b:#x}: the thread gone");
    }
}

/// Recursion out of an inline call: each level opens two calls at once, the inline one and the
/// one it makes, until the chain has no room for both.
#[test]
fn chain_recursion_from_inline_calls() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &|a| {
                a.call(at(4) as u64)?;
                a.lea(eax, ptr(eax + eax * 2 + 1))?;
                a.ret()
            }),
            (4, &|a| {
                let mut out = a.create_label();
                a.dec(ecx)?;
                a.jz(out)?;
                a.call(ebp)?;
                a.lea(eax, ptr(eax + eax * 4 + 2))?;
                a.set_label(&mut out)?;
                a.ret()
            }),
        ],
        heads: vec![at(0), at(0) + 5, at(4) + 5],
    };
    let r = one(&p, CHAIN_MAX, &|ctx| ctx.cpu.regs.ecx = 1000);
    assert_eq!(r.flow, (CALL, at(0)));
    // Two a level: 14, then the inline call would leave no room for PUSH_MAX.
    assert_eq!(r.open, [at(0) + 5, at(4) + 5].repeat(7));
    assert_ne!(r.frame, 0, "the 8th level's inline call stays the region's");
    for n in [2, 7, 8, 9, 10, 40, 700] {
        same("inline recursion", &p, 0, n as u64 / 2, &|ctx| {
            ctx.cpu.regs.ecx = n
        });
    }
}

/// A chain ends after as many transfers as it is given, whatever the regions do: here two that
/// jump to each other for good (the countdown is kept from ending it).
#[test]
fn chain_length_is_bounded() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &|a| {
                a.add(eax, 1)?;
                a.jmp(ebx)
            }),
            (1, &|a| {
                a.add(eax, 0x10)?;
                a.jmp(ebp)
            }),
        ],
        heads: vec![at(0), at(1)],
    };
    for left in [1, 2, 5, 60] {
        let r = one(&p, left, &|_| {});
        assert_eq!(r.hops(), left);
        assert_eq!(r.instrs, 2 * (left + 1));
        assert_eq!(r.flow.0, JUMP);
    }
    // A jump to itself is a back edge: the countdown's 64th ends the chain.
    let p = Prog {
        code: vec![(0, &|a| a.jmp(ebp))],
        heads: vec![at(0)],
    };
    let r = one(&p, CHAIN_MAX, &|_| {});
    assert_eq!((r.flow, r.hops()), ((JUMP, at(0)), 63));
}

/// A chain is one wasm frame however long it is: 18,000 calls and returns, for which a frame each
/// would overflow wasm's stack (wasmtime's max_wasm_stack, 512 KiB).
#[test]
fn chain_does_not_grow_the_stack() {
    let _serial = serial();
    // `call ebx` 150 times, 60 times over (under the countdown's 64).
    const CALLS: u32 = 150;
    let p = Prog {
        code: vec![(0, &|a| a.jmp(LONG as u64)), (1, &|a| a.ret())],
        heads: [at(0), at(1)]
            .into_iter()
            .chain((1..=CALLS).map(|k| LONG + 2 * k))
            .collect(),
    };
    let r = one(&p, u32::MAX, &|ctx| {
        put(ctx, LONG, &|a| {
            let mut top = a.create_label();
            a.set_label(&mut top)?;
            for _ in 0..CALLS {
                a.call(ebx)?;
            }
            a.dec(ecx)?;
            a.jnz(top)?;
            a.ret()
        });
        ctx.cpu.regs.ecx = 60;
    });
    assert_eq!((r.flow, r.hops()), ((RET, DONE), 60 * CALLS * 2));
    assert_eq!(r.ctx.cpu.regs.esp, STACK + 4);
}

/// The poll countdown across chained back edges: a loop over three regions whose spin waits (each
/// adds to the dword the loop sums) come at the interpreter's iterations, wherever the thread's
/// count stood at the start; with a builtin in the loop that sees the count, and one that adds to
/// it, too.
#[test]
fn chain_counts_back_edges() {
    let _serial = serial();
    // Two back edges an iteration: `jmp ebp` from at(2), and the backward `jmp edi` into it.
    let code = |iat: bool| {
        let call: &AsmFn = if iat {
            &|a| {
                a.add(edx, dword_ptr(esi))?;
                a.call(at(3) as u64)?;
                a.ret()
            }
        } else {
            &|a| {
                a.add(edx, dword_ptr(esi))?;
                a.ret()
            }
        };
        Prog {
            code: vec![
                (0, &call_ebx),
                (1, call),
                (2, &|a| {
                    let mut out = a.create_label();
                    a.add(eax, dword_ptr(esi))?;
                    a.dec(ecx)?;
                    a.jz(out)?;
                    a.jmp(ebp)?;
                    a.set_label(&mut out)?;
                    a.ret()
                }),
                (3, &|a| a.jmp(dword_ptr(IAT))),
                (7, &|a| a.jmp(edi)),
            ],
            heads: vec![at(0), K, at(1), at(2)],
        }
    };
    const ITERS: u32 = 2200;
    // One chain: POLL's 64th back edge is the host's.
    let r = one(&code(false), CHAIN_MAX, &|ctx| ctx.cpu.regs.ecx = ITERS);
    assert_eq!((r.flow, r.last), ((JUMP, at(0)), at(2)), "the 64th");
    assert_eq!(r.runs(at(2)), 32);
    for pre in [0, 1, 37, 100, 4095] {
        let w = same("back edges", &code(false), pre, 1000, &|ctx| {
            ctx.cpu.regs.ecx = ITERS
        });
        assert_eq!(w.spins, (pre + 2 * ITERS - 1) / 4096, "the interpreter's");
        for b in [BCOUNT, BEDGES] {
            // BEDGES ends its chain: one transfer in four.
            same("back edges, builtin", &code(true), pre, 1000, &|ctx| {
                ctx.cpu.regs.ecx = ITERS;
                ctx.memory.write::<u32>(IAT, b);
            });
        }
    }
}

/// The back edges a chain took before a builtin run in place are counted when it runs.
#[test]
fn chain_counts_back_edges_before_a_builtin() {
    let _serial = serial();
    // at(2), then backward to at(1), whose builtin sees the count.
    let p = Prog {
        code: vec![
            (0, &|a| a.jmp(edi)),
            (1, &|a| {
                a.call(at(3) as u64)?;
                a.ret()
            }),
            (2, &|a| {
                a.add(eax, 1)?;
                a.jmp(ebx)
            }),
            (3, &|a| a.jmp(dword_ptr(IAT))),
        ],
        heads: vec![at(0), at(1), at(2)],
    };
    // The 4096th back edge, a spin wait's, is the host's: one transfer before it.
    for (pre, least) in [(0, 2), (1, 2), (4094, 2), (4095, 1)] {
        same("counted before", &p, pre, least, &|ctx| {
            ctx.memory.write::<u32>(IAT, BCOUNT)
        });
    }
}

/// A builtin run in place that leaves an interrupt pending, or that counted back edges: no
/// transfer after it, so the interpreter's block loop sees either as soon as it did before.
#[test]
fn chain_ends_after_the_builtin_that_needs_the_host() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &call_ebx),
            (1, &|a| {
                a.call(at(3) as u64)?;
                a.ret()
            }),
            (3, &|a| a.jmp(dword_ptr(IAT))),
            (7, &|a| a.ret()),
        ],
        heads: vec![at(0), K, at(1)],
    };
    // K's return follows a builtin that only looked.
    for (b, k) in [(BREQUEST, 0), (BEDGES, 0), (BCOUNT, 1)] {
        let r = one(&p, CHAIN_MAX, &|ctx| {
            // As after another thread's request was served.
            runtime::interrupt::set_max_depth(u32::MAX);
            ctx.memory.write::<u32>(IAT, b)
        });
        runtime::interrupt::set_max_depth(u32::MAX);
        assert_eq!(r.runs(at(1)), 1);
        let to = if k == 0 { K } else { DONE };
        assert_eq!((r.flow, r.runs(K)), ((RET, to), k), "{b:#x}");
    }
}

/// The host's calls serve the region that makes them, not the chain's first: its instruction, its
/// code, its inline frames.
#[test]
fn chain_host_calls_are_the_running_regions() {
    let _serial = serial();
    // Both regions' second instruction falls back, to different steps (div has no lowering).
    let p = Prog {
        code: vec![
            (0, &|a| {
                a.mov(ecx, 7)?;
                a.div(ecx)?;
                a.jmp(ebx)
            }),
            (1, &|a| {
                a.mov(edx, 1)?;
                a.idiv(edi)?;
                a.add(eax, edx)?;
                a.ret()
            }),
        ],
        heads: vec![at(0), at(1)],
    };
    let init = |ctx: &mut Context| ctx.cpu.regs.edx = 0;
    let fallbacks = crate::FALLBACK_CALLS.load(Relaxed);
    let r = one(&p, CHAIN_MAX, &init);
    assert_eq!((r.flow, r.runs(at(1))), ((RET, DONE), 1));
    assert!(crate::FALLBACK_CALLS.load(Relaxed) >= fallbacks + 2);
    same("fallbacks", &p, 0, 1, &init);
    // A division by zero in the second: its handler is told that instruction, and the crash
    // report the second region would name (jit_region) is gone while the host runs.
    thread_local! {
        static SAID: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    }
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|i| {
        let s = i.payload().downcast_ref::<String>().cloned();
        SAID.with(|c| *c.borrow_mut() = s.unwrap_or_default());
    }));
    let mut ctx = context(&p);
    let failed = {
        enter(&mut ctx, 3);
        ctx.cpu.regs.edx = 0;
        ctx.cpu.regs.edi = 0;
        install(&ctx, &p);
        JIT.with(|j| {
            let mut j = j.borrow_mut();
            let j = j.as_mut().unwrap();
            let i = index(j, at(0));
            check_all(j, &ctx);
            catch_unwind(AssertUnwindSafe(|| j.exec_chain(&mut ctx, i, CHAIN_MAX))).is_err()
        })
    };
    std::panic::set_hook(prev);
    JIT.with(|j| j.borrow_mut().take());
    let said = SAID.with(|c| c.borrow().clone());
    assert!(failed, "no failure");
    let ip = format!("{:#x}", at(1) + 5);
    assert!(said.contains(&ip), "{ip} not in {said}");
}

/// A fault in a region a chain entered is that region's: the report names it and has the
/// registers it was entered with.
#[test]
fn chain_fault_names_the_running_region() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &|a| {
                a.add(eax, 0x23)?;
                a.jmp(ebx)
            }),
            (1, &|a| {
                a.add(edx, 1)?;
                a.mov(ecx, dword_ptr(edi))?;
                a.ret()
            }),
        ],
        heads: vec![at(0), at(1)],
    };
    unsafe extern "C" {
        fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
    }
    thread_local! {
        static SEEN: std::cell::RefCell<(u32, String)> = const { std::cell::RefCell::new((0, String::new())) };
    }
    let mut ctx = context(&p);
    // A page of guest memory with no access, past the allocation's own data.
    let base = ctx.memory.as_ptr() as usize;
    let page = (base + 0x8_0000 + 0xfff) & !0xfff;
    assert_eq!(unsafe { mprotect(page as *mut u8, 0x1000, 0) }, 0);
    enter(&mut ctx, 3);
    ctx.cpu.regs.edi = (page - base) as u32 + 0x10;
    install(&ctx, &p);
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|i| {
        let s = i.payload().downcast_ref::<String>().cloned();
        SEEN.with(|c| *c.borrow_mut() = (runtime::jit_region::get(), s.unwrap_or_default()));
    }));
    let failed = JIT.with(|j| {
        let mut j = j.borrow_mut();
        let j = j.as_mut().unwrap();
        let i = index(j, at(0));
        check_all(j, &ctx);
        catch_unwind(AssertUnwindSafe(|| j.exec_chain(&mut ctx, i, CHAIN_MAX))).is_err()
    });
    std::panic::set_hook(prev);
    unsafe { mprotect(page as *mut u8, 0x1000, 3) };
    JIT.with(|j| j.borrow_mut().take());
    assert!(failed, "no fault");
    let (region, said) = SEEN.with(|c| c.borrow().clone());
    assert_eq!(region, at(1), "{said}");
    assert!(said.contains(&format!("{:#x}", at(1))), "{said}");
    let g = &ctx.cpu.regs;
    assert_eq!((g.eax, g.edx), (0x123, 7), "as at(1) was entered");
    assert_eq!(runtime::jit_region::get(), 0);
}

/// Vector registers: those a region uses and the state struct doesn't hold are loaded before a
/// chain enters it; and the host's calls of one that uses fewer see all of them.
#[test]
fn chain_vector_registers() {
    let _serial = serial();
    let two: &AsmFn = &|a| {
        a.addps(xmm0, xmm1)?;
        a.movd(xmm1, eax)?;
        a.jmp(ebx)
    };
    let none: &AsmFn = &|a| {
        a.add(eax, 1)?;
        a.jmp(ebx)
    };
    let uses: &AsmFn = &|a| {
        a.pxor(xmm0, xmm0)?;
        a.movd(xmm0, edx)?;
        a.call(at(3) as u64)?;
        a.ret()
    };
    let iat: &AsmFn = &|a| a.jmp(dword_ptr(IAT));
    let init = |ctx: &mut Context| ctx.memory.write::<u32>(IAT, BXMM);
    let p = |first| Prog {
        code: vec![(0, first), (1, uses), (3, iat)],
        heads: vec![at(0), at(1)],
    };
    let r = one(&p(none), CHAIN_MAX, &init);
    assert_eq!((r.flow, r.runs(at(1))), ((RET, DONE), 1));
    assert_eq!(
        r.ctx.memory.read::<u32>(OUT),
        0x2222_2222,
        "xmm1 as entered"
    );
    assert_eq!(r.ctx.cpu64.xmm[0], 7);
    same("none held", &p(none), 0, 1, &init);
    let r = one(&p(two), CHAIN_MAX, &init);
    assert_eq!((r.flow, r.runs(at(1))), ((RET, DONE), 1));
    assert_eq!(
        r.ctx.memory.read::<u32>(OUT),
        0x100,
        "xmm1 as at(0) left it"
    );
    assert_eq!(r.ctx.cpu64.xmm[..2], [7, 0x300]);
    same("both held", &p(two), 0, 1, &init);
}

/// Vector registers, MMX and the x87 stack across a chain whose regions use different ones, each
/// changed on the way and used again after the others came in.
#[test]
fn chain_loads_registers_on_the_way() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &|a| {
                a.add(eax, 1)?;
                a.call(ebx)?;
                a.call(edi)?;
                a.call(ebx)?;
                a.call(edi)?;
                a.ret()
            }),
            // xmm2 and the x87 stack.
            (1, &|a| {
                a.paddd(xmm2, xmm2)?;
                a.movd(dword_ptr(OUT), xmm2)?;
                a.fld(dword_ptr(OUT + 4))?;
                a.fadd(dword_ptr(OUT + 4))?;
                a.fstp(dword_ptr(OUT + 4))?;
                a.ret()
            }),
            // xmm3, xmm2 of it, and mm1.
            (2, &|a| {
                a.paddd(xmm3, xmm2)?;
                a.paddd(xmm2, xmm3)?;
                a.movd(dword_ptr(OUT + 8), xmm3)?;
                a.paddd(mm1, mm1)?;
                a.movd(dword_ptr(OUT + 12), mm1)?;
                // Clear x87 MMX tags before caller invokes the x87 helper again (Intel SDM 9.6).
                a.emms()?;
                a.ret()
            }),
        ],
        heads: vec![
            at(0),
            at(0) + 7,
            at(0) + 9,
            at(0) + 11,
            at(0) + 13,
            at(1),
            at(2),
        ],
    };
    let init = |ctx: &mut Context| {
        ctx.memory.write::<u32>(OUT + 4, 1.5f32.to_bits());
        ctx.cpu.fpu.control = 0x27f;
    };
    let r = one(&p, CHAIN_MAX, &init);
    assert_eq!((r.flow, r.hops()), ((RET, DONE), 8));
    // By hand: xmm2 = 3k, xmm3 = 4k (k = 0x11111111), mod 2^32: 2 * 3k = 6k; 4k + 6k = 10k,
    // 6k + 10k = 16k; 32k; 10k + 32k = 42k.
    let k = 0x1111_1111u32;
    assert_eq!(r.ctx.memory.read::<u32>(OUT), k.wrapping_mul(32));
    assert_eq!(r.ctx.memory.read::<u32>(OUT + 8), k.wrapping_mul(42));
    assert_eq!(r.ctx.memory.read::<u32>(OUT + 4), 6f32.to_bits());
    same("loads", &p, 0, 8, &init);
}

/// Targets whose code wasn't checked since the code epoch moved: checked on the way, and entered
/// only if it is as compiled and no interrupt waits.
#[test]
fn chain_checks_code_on_the_way() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &call_ebx),
            (1, &|a| a.ret()),
            (2, &|a| {
                a.add(eax, 0x1000)?;
                a.ret()
            }),
            (7, &|a| a.jmp(edi)),
        ],
        heads: vec![at(0), K, at(1), at(2)],
    };
    let mut ctx = context(&p);
    install(&ctx, &p);
    JIT.with(|j| {
        let mut j = j.borrow_mut();
        let j = std::cell::RefCell::new(j.as_mut().unwrap());
        let go = |ctx: &mut Context| {
            let mut j = j.borrow_mut();
            enter(ctx, 3);
            // Whatever moved it (runtime code_epoch): every region's last check is too old.
            runtime::code_epoch::bump(runtime::code_epoch::Site::Enter);
            let i = index(&j, at(0));
            let before = CHAINED.load(Relaxed);
            let (x, ..) = j.exec_chain(ctx, i, CHAIN_MAX);
            (flow_key(x.next, &x.flow), CHAINED.load(Relaxed) - before)
        };
        assert_eq!(go(&mut ctx), ((RET, DONE), 3));
        assert_eq!(ctx.cpu.regs.eax, 0x1100);
        ctx.memory.write::<u32>(at(2) + 1, 0x2000);
        assert_eq!(go(&mut ctx), ((JUMP, at(2)), 2), "at(2) changed");
        ctx.memory.write::<u32>(at(2) + 1, 0x1000);
        assert_eq!(go(&mut ctx), ((RET, DONE), 3), "and changed back");
        j.borrow_mut().flush();
        assert_eq!(go(&mut ctx), ((RET, DONE), 3), "in a new store");
        runtime::interrupt::request();
        let r = go(&mut ctx);
        runtime::interrupt::set_max_depth(u32::MAX);
        assert_eq!(r, ((CALL, at(1)), 0), "an interrupt waits");
    });
    JIT.with(|j| j.borrow_mut().take());
}

/// A call out of inline calls: they become the chain's open calls, so their continuations' returns
/// chain too, in order; without room for them the exit stays the inline frame's.
#[test]
fn chain_from_inline_calls() {
    let _serial = serial();
    // at(0) calls at(4), which calls at(5), both inline; at(5) calls at(1) through ebx.
    let p = Prog {
        code: vec![
            (0, &|a| {
                a.call(at(4) as u64)?;
                a.lea(eax, ptr(eax + eax * 2 + 1))?;
                a.ret()
            }),
            (4, &|a| {
                a.call(at(5) as u64)?;
                a.lea(eax, ptr(eax + eax * 4 + 2))?;
                a.ret()
            }),
            (5, &|a| {
                a.call(ebx)?;
                a.lea(eax, ptr(eax + eax * 8 + 3))?;
                a.ret()
            }),
            (1, &|a| {
                a.add(eax, 0x10)?;
                a.ret()
            }),
        ],
        heads: vec![at(0), at(1), at(0) + 5, at(4) + 5, at(5) + 2],
    };
    let r = one(&p, CHAIN_MAX, &|_| {});
    assert_eq!((r.flow, r.open.clone()), ((RET, DONE), vec![]));
    assert_eq!(r.hops(), 4);
    assert_eq!(r.ctx.cpu.regs.eax, (((0x110 * 9 + 3) * 5) + 2) * 3 + 1);
    let r = one(&p, 1, &|_| {});
    assert_eq!(r.open, [at(0) + 5, at(4) + 5, at(5) + 2]);
    let r = one(&p, 0, &|_| {});
    assert_eq!((r.flow, r.open.clone()), ((CALL, at(1)), vec![]));
    assert_ne!(r.frame, 0);
    same("inline calls", &p, 0, 4, &|_| {});
}

/// A builtin in a region a chain entered calls guest code back, which counts back edges, writes
/// memory and makes calls of its own to a region of the chain (the JIT is busy, so it is all
/// interpreted). The chain ends there, and the caller's return is the host's; later the builtin
/// is the host's from the start, and the callback chains.
#[test]
fn chain_callback() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &call_ebx),
            (1, &|a| {
                a.add(edx, dword_ptr(esi))?;
                a.call(at(3) as u64)?;
                a.add(edx, eax)?;
                a.ret()
            }),
            (2, &|a| {
                let mut out = a.create_label();
                a.dec(ecx)?;
                a.jz(out)?;
                a.jmp(ebp)?;
                a.set_label(&mut out)?;
                a.ret()
            }),
            (3, &|a| a.jmp(dword_ptr(IAT))),
            (4, &|a| {
                a.add(dword_ptr(OUT), ecx)?;
                a.ret()
            }),
            (5, &|a| {
                let mut top = a.create_label();
                a.push(ecx)?;
                a.mov(ecx, 5)?;
                a.set_label(&mut top)?;
                a.mov(eax, at(4) as i32)?;
                a.call(eax)?;
                a.dec(ecx)?;
                a.jnz(top)?;
                a.pop(ecx)?;
                a.mov(eax, dword_ptr(OUT))?;
                a.ret()
            }),
            (7, &|a| a.jmp(edi)),
        ],
        heads: vec![at(0), K, at(1), at(2), at(4), at(5)],
    };
    let init = |ctx: &mut Context| {
        ctx.cpu.regs.ecx = 1000;
        ctx.memory.write::<u32>(IAT, BCALLS);
    };
    let r = one(&p, CHAIN_MAX, &init);
    assert_eq!((r.flow, r.runs(at(1)), r.runs(K)), ((RET, K), 1, 0));
    assert_eq!(r.open, [K]);
    assert_eq!(r.ctx.memory.read::<u32>(OUT), 5 + 4 + 3 + 2 + 1);
    for pre in [0, 37, 4090] {
        let w = same("callback", &p, pre, 2000, &init);
        assert_eq!(w.regs[1], 0);
    }
}

/// An exception in a region a chain entered, handled two calls up (a builtin run in place, as
/// RaiseException, that goes on at the handler): the calls between are over, the handler runs,
/// and its function returns to its own caller.
#[test]
fn chain_unwinds_to_a_handler() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &|a| {
                a.mov(dword_ptr(OUT), esp)?;
                a.call(ebx)?;
                a.add(eax, 0x7000)?;
                a.ret()
            }),
            (1, &|a| {
                a.add(eax, 1)?;
                a.call(edi)?;
                a.add(eax, 0x7_0000)?;
                a.ret()
            }),
            (2, &|a| {
                a.add(eax, 2)?;
                a.call(at(3) as u64)?;
                a.add(eax, 0x70_0000)?;
                a.ret()
            }),
            (3, &|a| a.jmp(dword_ptr(IAT))),
            (6, &|a| {
                a.add(eax, 0x40)?;
                a.ret()
            }),
        ],
        heads: vec![at(0), at(1), at(2), at(6)],
    };
    let init = |ctx: &mut Context| ctx.memory.write::<u32>(IAT, BUNWIND);
    let r = one(&p, CHAIN_MAX, &init);
    assert_eq!((r.flow, r.hops(), r.last), ((RET, at(6)), 2, at(2)));
    assert_eq!(r.open.len(), 2);
    // Every level's call came back elsewhere, so the run ends at the handler's address, which
    // the trampoline runs next (interp.rs note_resume).
    let w = same("exception", &p, 0, 2, &init);
    assert_eq!((w.to, w.regs[0], w.regs[4]), (at(6), 0x103, STACK));
}

/// A retired region has no link: a chain leaves its address to the host. After a flush (a new
/// store) the live regions chain again.
#[test]
fn chain_retire_and_flush() {
    let _serial = serial();
    let p = Prog {
        code: vec![
            (0, &call_ebx),
            (1, &|a| a.ret()),
            (7, &|a| {
                a.add(eax, 1)?;
                a.ret()
            }),
        ],
        heads: vec![at(0), K, at(1)],
    };
    let mut ctx = context(&p);
    install(&ctx, &p);
    let mut go = |j: &mut Jit| {
        assert!(j.links.is_some(), "chaining is off");
        for _ in 0..1000 {
            enter(&mut ctx, 3);
            let g = runtime::code_epoch::get();
            check_all(j, &ctx);
            let i = index(j, at(0));
            let (x, ..) = j.exec_chain(&mut ctx, i, CHAIN_MAX);
            if j.entered_at == g {
                return flow_key(x.next, &x.flow);
            }
        }
        panic!("the code epoch never stood still");
    };
    JIT.with(|j| {
        let mut j = j.borrow_mut();
        let j = j.as_mut().unwrap();
        assert_eq!(go(j), (RET, DONE));
        j.flush();
        assert_eq!(go(j), (RET, DONE), "after a flush");
        let i = index(j, K);
        j.retire(i);
        j.map.remove(&K);
        assert_eq!(go(j), (RET, K), "K is retired");
        j.flush();
        assert_eq!(go(j), (RET, K), "and stays so");
    });
    JIT.with(|j| j.borrow_mut().take());
}

/// The link table: two places for an address, the third region that hashes there has none; a
/// second region at the same address doesn't share the first's; and it lies outside the guest's
/// memory and all it can address.
#[test]
fn chain_links() {
    let _serial = serial();
    let p = Prog {
        code: vec![(0, &|a| a.ret())],
        heads: vec![at(0)],
    };
    let ctx = context(&p);
    install(&ctx, &p);
    JIT.with(|j| {
        let mut j = j.borrow_mut();
        let j = j.as_mut().unwrap();
        let func = *j.regions[index(j, at(0))].as_ref().unwrap().func.func();
        let l = j.links.as_ref().unwrap();
        let pcs: Vec<u32> = (0x10_0000..)
            .filter(|&pc| chain::home(pc) >> 1 == chain::home(0x10_0000) >> 1)
            .take(3)
            .collect();
        let s = &mut j.store;
        let a = l.insert(s, pcs[0], 0, 0, func).expect("free");
        let b = l
            .insert(s, pcs[1], 0, 0, func)
            .expect("the place beside it");
        assert_eq!(a ^ 1, b);
        assert_eq!(l.insert(s, pcs[2], 0, 0, func), None);
        assert_eq!(
            (l.index(a), l.index(a ^ 2)),
            (1, 0),
            "region 0's, and a free link's"
        );
        l.remove(s, a);
        assert_eq!(l.index(a), 0, "a removed link names no region");
        assert_eq!(l.insert(s, pcs[1], 0, 0, func), None, "linked already");
        assert_eq!(l.insert(s, pcs[2], 0, 0, func), Some(a));
        assert_eq!(l.insert(s, 0, 0, 0, func), None, "0 marks a free link");
        let (links, guest) = (l.mem() as usize, ctx.memory.as_ptr() as usize);
        assert!(links + chain::LINK_BYTES <= guest || links >= guest + (1 << 32) + 0x1_0000);
    });
    JIT.with(|j| j.borrow_mut().take());
}

/// THESEUS_JIT_CHAIN=2 compiles for a chain and starts none; the difftest and the code epoch's
/// other modes don't compile for one.
#[test]
fn chain_modes() {
    let _serial = serial();
    let ctx = context(&Prog {
        code: vec![],
        heads: vec![],
    });
    let modes = |mode: &AtomicU32, v: u32| {
        let old = mode.swap(v, Relaxed);
        let j = Jit::new(&ctx).expect("a state slot");
        mode.store(old, Relaxed);
        (j.links.is_some(), j.chain)
    };
    assert_eq!(modes(&crate::CHAIN, 1), (true, true));
    assert_eq!(modes(&crate::CHAIN, 2), (true, false));
    assert_eq!(modes(&crate::CHAIN, 0), (false, false));
    assert_eq!(modes(&crate::EPOCH_MODE, 0), (false, false));
    assert_eq!(modes(&crate::EPOCH_MODE, 2), (false, false));
    assert_eq!(modes(&crate::MODE, 2), (false, false));
}

/// The helper module is valid. (That its call helper reads the code map:
/// chain_code_written_between_call_and_return.)
#[test]
fn chain_module_is_valid() {
    let engine = wasmtime::Engine::default();
    wasmtime::Module::validate(&engine, &chain::emit(CODE_MAP)).unwrap();
}
