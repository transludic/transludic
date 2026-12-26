//! Writes into compiled code from each path that can make one, each followed by an entry of the
//! region holding that code: the new bytes must run (Intel SDM vol. 3A 11.6, self-modifying code:
//! a write to a code byte takes effect for the instructions fetched after it). The programs run
//! through the interpreter's block loop with the JIT as its block hook, as in a game, so what
//! happens between two region entries (hook_exit, builtins, interpreted blocks, a turn hand-over)
//! is the real path, not a test's stand-in.
//!
//! The target region B is `mov eax, imm32; ret` (B8 imm32 C3); each writer copies the dword at
//! SRC into B's imm32 and then jumps to B through a register (so B is a region of its own, not a
//! block of the writer's). Expected value: by MOV's definition (SDM vol. 2), eax is the dword
//! the writer wrote. Each case writes a sequence of values that changes B's code, leaves it
//! unchanged and restores an earlier value, recompiling B whenever a stale entry retired it, so
//! that every round enters a compiled B.

use std::cell::Cell;
use std::sync::atomic::Ordering::Relaxed;

use iced_x86::code_asm::*;
use runtime::interp_api::{BlockExit, Flow, add_code_range, resume, set_block_hook, set_enabled};
use runtime::{CPU, Cont, ContFn, Context, Memory};

use crate::tests_exec::{DATA, DONE, STACK};
use crate::tests_spin::{ARMED, BASE, BUMP, SPINS, other_thread};
use crate::{ENTRY_CHANGES, EPOCH_CHECKS, EPOCH_MISSES, EPOCH_MODE, Ent, JIT, Jit, install_jit};

const A: u32 = 0x2000;
const B: u32 = 0x2100;
const W: u32 = 0x2200;
const THUNK: u32 = 0x2300;
/// The dword the writers copy into B's imm32.
const SRC: u32 = DATA + 0x200;
const IAT: u32 = DATA + 0x300;
/// B's code for the hand-over case: its imm32 is the dword at DATA, which tests_spin's "other
/// thread" bumps at each hand-over.
const BD: u32 = DATA - 1;
const ORIG: u32 = 0x1111_1111;
const BWRITE: u32 = 0x7100_0000;

/// A builtin that writes B's imm32 from SRC through the guest memory slice (as winapi's
/// memcpy-like builtins and loaders do), not through `Memory::write`.
fn bwrite(ctx: &mut Context) -> Cont {
    ctx.pop32(); // call_builtin's marker return address
    let v = ctx.memory.read::<u32>(SRC).to_le_bytes();
    let at = B as usize + 1;
    ctx.memory.bytes[at..at + 4].copy_from_slice(&v);
    Cont(Context::return_from_x86, 0)
}

/// A builtin that waits for a host thread (not a guest thread) to write B's imm32 from SRC, as
/// a wait for an I/O completion or a loader's worker would: the guest learns of a host thread's
/// write only through such a builtin, which moves the code epoch when it returns.
fn bwait(ctx: &mut Context) -> Cont {
    ctx.pop32(); // call_builtin's marker return address
    let m = ctx.memory.unsafe_clone();
    std::thread::spawn(move || {
        let v = m.read::<u32>(SRC).to_le_bytes();
        let at = B as usize + 1;
        m.bytes[at..at + 4].copy_from_slice(&v);
    })
    .join()
    .unwrap();
    Cont(Context::return_from_x86, 0)
}

const BWAIT: u32 = 0x7100_0010;

static BLOCKS: &[(u32, ContFn)] = &[(BWRITE, bwrite), (BWAIT, bwait)];

thread_local! {
    /// This thread's runs go through the JIT (the block hook is process-wide).
    pub(crate) static ON: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn e2e_hook(ctx: &mut Context, pc: u32) -> Option<BlockExit> {
    if ON.with(Cell::get) {
        crate::hook(ctx, pc)
    } else {
        None
    }
}

pub(crate) fn put(
    ctx: &mut Context,
    at: u32,
    f: &dyn Fn(&mut CodeAssembler) -> Result<(), IcedError>,
) {
    let mut a = CodeAssembler::new(32).unwrap();
    f(&mut a).unwrap();
    for (o, b) in a.assemble(at as u64).unwrap().iter().enumerate() {
        ctx.memory.write::<u8>(at + o as u32, *b);
    }
}

fn new_ctx() -> Context {
    new_ctx_sized(1 << 20)
}

/// A context whose guest memory is `size` bytes (the allocation always covers 4 GiB).
fn new_ctx_sized(size: usize) -> Context {
    set_enabled(true);
    add_code_range(A, THUNK + 0x100, true);
    add_code_range(BD, BD + 0x10, true);
    Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(size),
        runtime::CodeMap::made(BLOCKS),
        runtime::CodeMap::EMPTY,
    )
}

/// `mov eax, imm32; ret` at `at`.
fn put_b(ctx: &mut Context, at: u32, imm: u32) {
    put(ctx, at, &move |a| {
        a.mov(eax, imm)?;
        a.ret()
    });
}

/// Compile every head in `heads` that isn't compiled (a fresh Jit for this thread first).
pub(crate) fn compile(ctx: &Context, heads: &[u32]) {
    JIT.with(|j| {
        let mut j = j.borrow_mut();
        if j.is_none() {
            let mut n = Jit::new(ctx).expect("a state slot");
            n.sync = true;
            install_jit(&mut *j, n);
        }
        let j = j.as_mut().unwrap();
        let want: Vec<u32> = heads
            .iter()
            .copied()
            .filter(|h| !matches!(j.map.get(h), Some(Ent::Done(_))))
            .collect();
        if want.is_empty() {
            return;
        }
        for h in &want {
            j.map.remove(h);
            j.fast[crate::fast_slot(*h)] = (0, 0);
        }
        // One batch (heads reached through a register share a module: `case` checks it), then
        // alone each head another's region runs (issue 2742): these tests enter each head
        // through its own region.
        j.pending = want.clone();
        j.compile_batch(ctx);
        j.collect(true);
        for &h in &want {
            if !matches!(j.map.get(&h), Some(Ent::Done(_))) {
                j.pending = vec![h];
                j.compile_batch(ctx);
                j.collect(true);
            }
        }
        for h in &want {
            assert!(
                matches!(j.map.get(h), Some(Ent::Done(_))),
                "{h:#x} not compiled"
            );
        }
    });
}

/// Executions of the region at `pc` so far (0 if none is compiled there), those entered from a
/// chain too.
fn execs(pc: u32) -> u64 {
    JIT.with(|j| {
        let j = j.borrow();
        let j = j.as_ref().unwrap();
        match j.map.get(&pc) {
            Some(&Ent::Done(i)) => j.regions[i].as_ref().map_or(0, |r| {
                let chained = match (&j.links, r.link) {
                    (Some(l), Some(k)) => l.runs(k),
                    _ => 0,
                };
                r.counts.execs.load(Relaxed) + chained as u64
            }),
            _ => 0,
        }
    })
}

/// Run from `entry` through the block loop until it returns to DONE: eax.
fn run(ctx: &mut Context, entry: u32) -> u32 {
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ecx, r.edx, r.esp) = (0, 0, 0, STACK);
    ctx.cpu.flags = runtime::Flags::from_bits_retain(0x2);
    ctx.memory.write::<u32>(STACK, DONE);
    let x = BlockExit {
        at: entry,
        next: entry,
        flow: Flow::Next,
        instrs: 0,
    };
    assert_eq!(resume(ctx, x), DONE, "returned elsewhere");
    ctx.cpu.regs.eax
}

/// The values each case writes, in order: a change, the same again, another, the original back.
const SEQ: [u32; 6] = [
    ORIG,
    0x2222_2222,
    0x2222_2222,
    0x3333_3333,
    ORIG,
    0x2222_2222,
];

/// Run `setup`'s program from `entry` once per value of SEQ, `jit_heads` compiled before each
/// round and `never` interpreted for good: eax must be the value written. `ran` are the regions
/// that must have run in the JIT in every round (the writer, where the write is the JIT's).
fn case(
    name: &str,
    setup: fn(&mut Context),
    entry: u32,
    heads: &[u32],
    never: &[u32],
    ran: &[u32],
) {
    case_at(name, setup, entry, heads, never, ran, B, 1 << 20);
}

/// `case` with the target region at `b` (not B) in a guest memory of `size` bytes.
#[allow(clippy::too_many_arguments)]
fn case_at(
    name: &str,
    setup: fn(&mut Context),
    entry: u32,
    heads: &[u32],
    never: &[u32],
    ran: &[u32],
    b: u32,
    size: usize,
) {
    let _serial = crate::tests_exec::serial();
    set_block_hook(e2e_hook);
    let name = name.to_string();
    let (heads, never, ran) = (heads.to_vec(), never.to_vec(), ran.to_vec());
    modes(&|mode| {
        let changes = ENTRY_CHANGES.load(Relaxed);
        std::thread::scope(|s| {
            s.spawn(|| {
                ON.with(|o| o.set(true));
                let mut ctx = new_ctx_sized(size);
                setup(&mut ctx);
                put_b(&mut ctx, b, ORIG);
                for (k, &v) in SEQ.iter().enumerate() {
                    compile(&ctx, &heads);
                    JIT.with(|j| {
                        let mut j = j.borrow_mut();
                        let j = j.as_mut().unwrap();
                        for h in &never {
                            j.map.insert(*h, Ent::Never);
                            j.fast[crate::fast_slot(*h)] = (0, 0);
                        }
                        // Each live module counts its live regions (`retire` drops a module
                        // with its last one: B retired stale leaves A's module live).
                        let module = |h: &u32| match j.map.get(h) {
                            Some(&Ent::Done(i)) => j.regions[i].as_ref().map(|r| r.module),
                            _ => None,
                        };
                        for h in &heads {
                            let Some(m) = module(h) else { continue };
                            let live = j.regions.iter().flatten().filter(|r| r.module == m);
                            assert_eq!(
                                j.mods.get(&m).map(|m| m.1 as usize),
                                Some(live.count()),
                                "{name}: round {k}: {h:#x}'s module isn't counted live"
                            );
                        }
                        // The first round compiles A and B (reached through a register) in one
                        // module: B retired, A runs on from it.
                        if k == 0 && heads.len() > 1 {
                            let (a, b) = (heads.first(), heads.last());
                            assert!(
                                module(a.unwrap()).is_some()
                                    && module(a.unwrap()) == module(b.unwrap()),
                                "{name}: A and B in different modules"
                            );
                        }
                    });
                    let before: Vec<u64> = ran.iter().map(|&h| execs(h)).collect();
                    ctx.memory.write::<u32>(SRC, v);
                    let got = run(&mut ctx, entry);
                    assert_eq!(got, v, "{name}: round {k}: ran B's old code");
                    assert_eq!(
                        ctx.memory.read::<u32>(b + 1),
                        v,
                        "{name}: round {k}: not written"
                    );
                    for (h, b) in ran.iter().zip(before) {
                        assert!(
                            execs(*h) > b,
                            "{name}: round {k}: {h:#x} didn't run in the JIT"
                        );
                    }
                }
                JIT.with(|j| j.borrow_mut().take());
                ON.with(|o| o.set(false));
            });
        });
        // Each case changes B's code, which a check at entry sees (issue 2721; mode 0's
        // checks are same_code's, not counted).
        if mode != 0 {
            assert!(
                ENTRY_CHANGES.load(Relaxed) > changes,
                "{name}: mode {mode}: no code change counted at entry"
            );
        }
    });
}

/// `f` with each THESEUS_JIT_CODE_EPOCH mode: every entry checked (0), checks the epoch makes
/// needless skipped (1, the default), skipped ones checked anyway (2: none may have changed).
fn modes(f: &dyn Fn(u32)) {
    for mode in [0, 1, 2] {
        EPOCH_MODE.store(mode, Relaxed);
        let missed = EPOCH_MISSES.load(Relaxed);
        f(mode);
        assert_eq!(
            EPOCH_MISSES.load(Relaxed),
            missed,
            "mode {mode}: a change the epoch missed"
        );
    }
    EPOCH_MODE.store(1, Relaxed);
}

/// Unwritten code: a loop's region entered again at each poll exit (POLL back edges) skips its
/// code check once the epoch has been checked at, and stays right (eax counts the loop).
#[test]
fn codewrite_epoch_skips_unwritten() {
    let _serial = crate::tests_exec::serial();
    set_block_hook(e2e_hook);
    modes(&|mode| {
        std::thread::scope(|s| {
            s.spawn(|| {
                ON.with(|o| o.set(true));
                let mut ctx = new_ctx();
                put(&mut ctx, A, &|a| {
                    let mut l = a.create_label();
                    a.mov(ecx, 64u32 * 20)?;
                    a.xor(eax, eax)?;
                    a.set_label(&mut l)?;
                    a.add(eax, 3)?;
                    a.dec(ecx)?;
                    a.jnz(l)?;
                    a.ret()
                });
                compile(&ctx, &[A, A + 7]);
                assert_eq!(run(&mut ctx, A), 3 * 64 * 20);
                if mode == 1 {
                    // A check that matched records the epoch (valid_at), and an entry at that
                    // epoch skips the check: it makes none (EPOCH_CHECKS; skips are counted
                    // only under THESEUS_JIT_STATS). Other tests' threads may move the
                    // process-wide epoch at any time, so look for two entries that see the same
                    // one.
                    let skipped = JIT.with(|j| {
                        let mut j = j.borrow_mut();
                        let j = j.as_mut().unwrap();
                        let Some(&Ent::Done(i)) = j.map.get(&A) else {
                            panic!("A not compiled");
                        };
                        (0..1000).any(|_| {
                            let g = runtime::code_epoch::get();
                            assert!(j.entry_code_ok(&ctx, i), "unwritten code refused");
                            let at = j.regions[i].as_ref().map(|r| r.valid_at.get());
                            let checks = EPOCH_CHECKS.load(Relaxed);
                            assert!(j.entry_code_ok(&ctx, i), "unwritten code refused");
                            runtime::code_epoch::get() == g
                                && at == Some(g)
                                && EPOCH_CHECKS.load(Relaxed) == checks
                        })
                    });
                    assert!(skipped, "no check skipped at an unmoved epoch");
                }
                JIT.with(|j| j.borrow_mut().take());
                ON.with(|o| o.set(false));
            });
        })
    });
}

/// THESEUS_JIT_CODE_EPOCH=2 makes a skipped check anyway: code changed by a write that moved
/// no epoch (the test's own write into guest memory, standing for a write path the epoch
/// misses) is refused at an entry the epoch would skip, and counted as a miss.
#[test]
fn codewrite_epoch_verify_finds_unmoved_change() {
    let _serial = crate::tests_exec::serial();
    set_block_hook(e2e_hook);
    EPOCH_MODE.store(2, Relaxed);
    std::thread::scope(|s| {
        s.spawn(|| {
            ON.with(|o| o.set(true));
            let mut ctx = new_ctx();
            put_b(&mut ctx, B, ORIG);
            compile(&ctx, &[B]);
            let at = B as usize + 1;
            let found = JIT.with(|j| {
                let mut j = j.borrow_mut();
                let j = j.as_mut().unwrap();
                let Some(&Ent::Done(i)) = j.map.get(&B) else {
                    panic!("B not compiled");
                };
                // Other tests' threads may move the process-wide epoch at any time: look for
                // an entry that saw the epoch its region's last check recorded.
                (0..1000).any(|_| {
                    let g = runtime::code_epoch::get();
                    assert!(j.entry_code_ok(&ctx, i), "unwritten code refused");
                    let recorded = j.regions[i].as_ref().map(|r| r.valid_at.get()) == Some(g);
                    let missed = EPOCH_MISSES.load(Relaxed);
                    let changes = ENTRY_CHANGES.load(Relaxed);
                    ctx.memory.bytes[at..at + 4].copy_from_slice(&0x2222_2222u32.to_le_bytes());
                    let ok = j.entry_code_ok(&ctx, i);
                    ctx.memory.bytes[at..at + 4].copy_from_slice(&ORIG.to_le_bytes());
                    if !recorded || runtime::code_epoch::get() != g {
                        return false;
                    }
                    assert!(!ok, "changed code entered under CODE_EPOCH=2");
                    assert!(
                        EPOCH_MISSES.load(Relaxed) > missed,
                        "the change the epoch missed went uncounted"
                    );
                    assert!(
                        ENTRY_CHANGES.load(Relaxed) > changes,
                        "the missed change isn't counted as a change seen (issue 2721)"
                    );
                    true
                })
            });
            JIT.with(|j| j.borrow_mut().take());
            ON.with(|o| o.set(false));
            assert!(found, "no entry at an unmoved epoch");
        });
    });
    EPOCH_MODE.store(1, Relaxed);
}

/// Threads turned to parallel after regions exist (only tests do: gil.rs `install` sets
/// atomic_locked at load, before any Jit). A write then moves no epoch (its bump is a no-op), so
/// a region checked before parallel is checked again once threads take turns (the change moved
/// the epoch), and a region entered while they run in parallel is checked at every entry
/// (`entry_code_ok`), none of them recorded.
#[test]
fn codewrite_parallel_mode_turned_on_late() {
    let _serial = crate::tests_exec::serial();
    set_block_hook(e2e_hook);
    EPOCH_MODE.store(1, Relaxed);
    struct Turns;
    impl Drop for Turns {
        fn drop(&mut self) {
            runtime::interrupt::set_atomic_locked(false);
        }
    }
    std::thread::scope(|s| {
        s.spawn(|| {
            ON.with(|o| o.set(true));
            let mut ctx = new_ctx();
            put_b(&mut ctx, B, ORIG);
            // B's imm32 written as an interpreted block would: the bump is a no-op in parallel.
            let write = |ctx: &mut Context, v: u32| {
                ctx.memory.write::<u32>(B + 1, v);
                runtime::code_epoch::bump(runtime::code_epoch::Site::Interp);
            };
            // Two entries in the JIT: the second runs B as checked at the first.
            let in_jit = |ctx: &mut Context, v: u32, when: &str| {
                compile(ctx, &[B]);
                assert_eq!(run(ctx, B), v, "{when}: first entry");
                let n = execs(B);
                assert_eq!(run(ctx, B), v, "{when}: second entry");
                assert!(execs(B) > n, "{when}: B didn't run in the JIT");
            };
            in_jit(&mut ctx, ORIG, "turns");
            {
                let _turns = Turns;
                runtime::interrupt::set_atomic_locked(true);
                write(&mut ctx, 0x2222_2222);
            }
            assert_eq!(
                run(&mut ctx, B),
                0x2222_2222,
                "back to turns: ran B's old code"
            );
            {
                let _turns = Turns;
                runtime::interrupt::set_atomic_locked(true);
                in_jit(&mut ctx, 0x2222_2222, "parallel");
                write(&mut ctx, 0x3333_3333);
                assert_eq!(run(&mut ctx, B), 0x3333_3333, "parallel: ran B's old code");
            }
            JIT.with(|j| j.borrow_mut().take());
            ON.with(|o| o.set(false));
        });
    });
}

/// `mov edx, B; jmp edx`: on to B as a region exit (an indirect jump ends the region).
fn to_b(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.mov(edx, B)?;
    a.jmp(edx)
}

/// A JIT store (a compiled region's `mov [mem], reg`) into another region's code, entered
/// straight after the writer's exit.
#[test]
fn codewrite_jit_store() {
    case(
        "jit store",
        |ctx| {
            put(ctx, A, &|a| {
                a.mov(ecx, dword_ptr(SRC))?;
                a.mov(dword_ptr(B + 1), ecx)?;
                to_b(a)
            })
        },
        A,
        &[A, B],
        &[],
        &[A],
    );
}

/// A JIT store a byte at a time, the last byte of B's imm32 first (the page check must see
/// each store, wherever in the word it lands).
#[test]
fn codewrite_jit_store_bytes() {
    case(
        "jit store bytes",
        |ctx| {
            put(ctx, A, &|a| {
                for k in (0..4).rev() {
                    a.mov(cl, byte_ptr(SRC + k))?;
                    a.mov(byte_ptr(B + 1 + k), cl)?;
                }
                to_b(a)
            })
        },
        A,
        &[A, B],
        &[],
        &[A],
    );
}

/// The target region in the top page of guest memory (GUEST_SIZE - 4 KiB), the highest
/// code-page map index a guest page has (every low bit of it set): a JIT store into its code is
/// caught as one low down (wasm.rs ORs the page number into the map's address).
#[test]
fn codewrite_jit_store_top_page() {
    const TB: u32 = (runtime::GUEST_SIZE - 0x100) as u32;
    case_at(
        "jit store top page",
        |ctx| {
            add_code_range(TB, TB + 0x10, true);
            put(ctx, A, &|a| {
                a.mov(ecx, dword_ptr(SRC))?;
                a.mov(dword_ptr(TB + 1), ecx)?;
                a.mov(edx, TB)?;
                a.jmp(edx)
            })
        },
        A,
        &[A, TB],
        &[],
        &[A],
        TB,
        runtime::GUEST_SIZE,
    );
}

// Stores that share one code-page map check (wasm.rs `store_groups`, issue 2590 (c): several
// stores with one root value in a block are checked once, at the pages of the group's lowest and
// highest byte, before the first of them). Each writer below is a group whose store into B's
// imm32 is not its first; B is on the stack (a trampoline's code) unless said otherwise.
// run() starts A with esp = STACK (0xF_0000, page-aligned).

/// `case_at` for a B at `sb` on the stack (A's stores reach it from esp).
fn stack_case(name: &str, setup: fn(&mut Context), sb: u32) {
    case_at(name, setup, A, &[A, sb], &[], &[A], sb, 1 << 20);
}

/// A displacement `n` bytes down, as iced's i32.
fn below(n: u32) -> i32 {
    -(n as i32)
}

/// B in the group's upper page (its lowest store is a page below): the check must read the
/// page of the group's last byte. B's store is the group's third.
#[test]
fn codewrite_group_stack_upper_page() {
    const SB: u32 = STACK - 0x100;
    stack_case(
        "group: stack, B in the upper page",
        |ctx| {
            add_code_range(SB, SB + 0x10, true);
            put(ctx, A, &|a| {
                a.mov(ecx, dword_ptr(SRC))?;
                a.mov(dword_ptr(esp + below(0x1004)), ecx)?;
                a.mov(dword_ptr(esp + below(0x800)), ecx)?;
                a.mov(dword_ptr(esp + below(STACK - SB - 1)), ecx)?;
                a.mov(edx, SB)?;
                a.jmp(edx)
            })
        },
        SB,
    );
}

/// B in the group's lower page (its highest store is a page above): the check must read the
/// page of the group's first byte. B's store is the group's second.
#[test]
fn codewrite_group_stack_lower_page() {
    const SB: u32 = STACK - 0x1010;
    stack_case(
        "group: stack, B in the lower page",
        |ctx| {
            add_code_range(SB, SB + 0x10, true);
            put(ctx, A, &|a| {
                a.mov(ecx, dword_ptr(SRC))?;
                a.mov(dword_ptr(esp + below(0x20)), ecx)?;
                a.mov(dword_ptr(esp + below(STACK - SB - 1)), ecx)?;
                a.mov(dword_ptr(esp + below(0x40)), ecx)?;
                a.mov(edx, SB)?;
                a.jmp(edx)
            })
        },
        SB,
    );
}

/// A store two pages from the first (past a group's span) keeps its own check, and B's page
/// lies between the two: a group of all three, checked at its ends, would miss B.
#[test]
fn codewrite_group_stack_middle_page() {
    const SB: u32 = STACK - 0x1100;
    stack_case(
        "group: stack, B between the far stores",
        |ctx| {
            add_code_range(SB, SB + 0x10, true);
            put(ctx, A, &|a| {
                a.mov(ecx, dword_ptr(SRC))?;
                a.mov(dword_ptr(esp + below(0x2004)), ecx)?;
                a.mov(dword_ptr(esp + below(0x20)), ecx)?;
                a.mov(dword_ptr(esp + below(STACK - SB - 1)), ecx)?;
                a.mov(edx, SB)?;
                a.jmp(edx)
            })
        },
        SB,
    );
}

/// Pushes writing B (a trampoline built on the stack): the first push's slot holds B's `ret`
/// (eax = 0xC3), the second's B's imm32.
#[test]
fn codewrite_group_stack_pushes() {
    const SB: u32 = STACK - 9;
    stack_case(
        "group: pushes",
        |ctx| {
            add_code_range(SB, SB + 0x10, true);
            put(ctx, A, &|a| {
                a.mov(ecx, dword_ptr(SRC))?;
                a.mov(eax, 0xC3)?;
                a.push(eax)?;
                a.push(ecx)?;
                a.add(esp, 8)?;
                a.mov(edx, SB)?;
                a.jmp(edx)
            })
        },
        SB,
    );
}

/// ebp as the root (a frame pointer the region didn't set: a block parameter of its own).
#[test]
fn codewrite_group_stack_ebp() {
    const SB: u32 = STACK - 0x100;
    stack_case(
        "group: ebp",
        |ctx| {
            add_code_range(SB, SB + 0x10, true);
            ctx.cpu.regs.ebp = STACK - 0x10;
            put(ctx, A, &|a| {
                a.mov(ecx, dword_ptr(SRC))?;
                a.mov(dword_ptr(ebp + below(0x80)), ecx)?;
                a.mov(dword_ptr(ebp + below(STACK - 0x10 - SB - 1)), ecx)?;
                a.mov(edx, SB)?;
                a.jmp(edx)
            })
        },
        SB,
    );
}

/// A loop walking esp down a page and more, a group per pass (two stores 8 bytes apart); the
/// last pass's lower store writes B's imm32, the earlier passes write 256 bytes apart above it.
#[test]
fn codewrite_group_stack_loop() {
    const N: u32 = 20;
    const SB: u32 = STACK - 0x100 * N + 0x10 - 1;
    stack_case(
        "group: loop",
        |ctx| {
            add_code_range(SB, SB + 0x10, true);
            put(ctx, A, &|a| {
                let mut l = a.create_label();
                a.mov(ecx, dword_ptr(SRC))?;
                a.mov(ebx, N)?;
                a.set_label(&mut l)?;
                a.sub(esp, 0x100)?;
                a.mov(dword_ptr(esp + 0x18), ecx)?;
                a.mov(dword_ptr(esp + 0x10), ecx)?;
                a.dec(ebx)?;
                a.jnz(l)?;
                a.add(esp, (0x100 * N) as i32)?;
                a.mov(edx, SB)?;
                a.jmp(edx)
            })
        },
        SB,
    );
}

/// A root whose offsets wrap the address space (ebx = 0xFFFF_F000, ebx + B + 0x1001 = B + 1):
/// the check's addresses wrap as the stores' do. (A group can't straddle 2^32 with both ends
/// written: the top guest page holds the JIT's state slots.)
#[test]
fn codewrite_group_wrapping_root() {
    case(
        "group: wrapping root",
        |ctx| {
            ctx.cpu.regs.ebx = 0xFFFF_F000;
            put(ctx, A, &|a| {
                a.mov(ecx, dword_ptr(SRC))?;
                a.mov(dword_ptr(ebx + (B + 0x1000 - 0x40) as i32), ecx)?;
                a.mov(dword_ptr(ebx + (B + 0x1000 + 1) as i32), ecx)?;
                to_b(a)
            })
        },
        A,
        &[A, B],
        &[],
        &[A],
    );
}

/// An interpreted store (W is never compiled) into a compiled region's code.
#[test]
fn codewrite_interp_store() {
    case(
        "interpreted store",
        |ctx| {
            put(ctx, W, &|a| {
                a.mov(ecx, dword_ptr(SRC))?;
                a.mov(dword_ptr(B + 1), ecx)?;
                to_b(a)
            })
        },
        W,
        &[B],
        &[W],
        &[],
    );
}

/// A builtin, called from a region (`call [IAT]` leaves it), writes the code through the
/// memory slice; the call's return point is a region too, so nothing is interpreted between
/// the builtin and B's entry.
#[test]
fn codewrite_builtin_from_region_exit() {
    case(
        "builtin after a region's call exit",
        |ctx| {
            ctx.memory.write::<u32>(IAT, BWRITE);
            put(ctx, A, &|a| {
                a.call(dword_ptr(IAT))?; // FF 15 imm32: 6 bytes
                to_b(a)
            })
        },
        A,
        &[A, A + 6, B],
        &[],
        &[A],
    );
}

/// A host thread writes the code while a builtin called from a region waits for it.
#[test]
fn codewrite_host_thread_under_builtin() {
    case(
        "host thread under a builtin",
        |ctx| {
            ctx.memory.write::<u32>(IAT, BWAIT);
            put(ctx, A, &|a| {
                a.call(dword_ptr(IAT))?;
                to_b(a)
            })
        },
        A,
        &[A, A + 6, B],
        &[],
        &[A],
    );
}

/// The same builtin run in place from a region (`call THUNK`, `THUNK: jmp [IAT]`: lib.rs `ext`).
#[test]
fn codewrite_builtin_ext() {
    case(
        "builtin run in place (ext)",
        |ctx| {
            ctx.memory.write::<u32>(IAT, BWRITE);
            put(ctx, THUNK, &|a| a.jmp(dword_ptr(IAT)));
            put(ctx, A, &|a| {
                a.call(THUNK as u64)?;
                to_b(a)
            })
        },
        A,
        &[A, B],
        &[],
        &[A],
    );
}

/// A store the region leaves to the interpreter (movsd: a string op, a fallback).
#[test]
fn codewrite_fallback_movsd() {
    case(
        "fallback movsd",
        |ctx| {
            put(ctx, A, &|a| {
                a.mov(esi, SRC)?;
                a.mov(edi, B + 1)?;
                a.movsd()?;
                to_b(a)
            })
        },
        A,
        &[A, B],
        &[],
        &[A],
    );
}

/// A rep stosb fallback that writes B's imm32 one byte value at a time (all four bytes the
/// low byte of SRC's dword, so SEQ's values, whose bytes repeat, come out whole).
#[test]
fn codewrite_fallback_rep_stosb() {
    case(
        "fallback rep stosb",
        |ctx| {
            put(ctx, A, &|a| {
                a.mov(eax, dword_ptr(SRC))?;
                a.mov(edi, B + 1)?;
                a.mov(ecx, 4u32)?;
                a.rep().stosb()?;
                to_b(a)
            })
        },
        A,
        &[A, B],
        &[],
        &[A],
    );
}

/// Another guest thread writes the code while this one hands the turn over (a `pause` in the
/// region: the spin hook, tests_spin's other thread, adds BUMP to the dword at DATA, B's imm32
/// here). B must run with each hand-over's write.
#[test]
fn codewrite_other_thread_at_hand_over() {
    let _serial = crate::tests_exec::serial();
    runtime::interrupt::set_spin_hook(other_thread);
    set_block_hook(e2e_hook);
    modes(&|_| {
        std::thread::scope(|s| {
            s.spawn(|| {
                ON.with(|o| o.set(true));
                let mut ctx = new_ctx();
                put_b(&mut ctx, BD, ORIG);
                put(&mut ctx, A, &|a| {
                    a.pause()?;
                    a.mov(edx, BD)?;
                    a.jmp(edx)
                });
                BASE.store(ctx.memory.as_ptr() as usize, Relaxed);
                for k in 0..4 {
                    compile(&ctx, &[A, BD]);
                    let want = ctx.memory.read::<u32>(DATA);
                    let a0 = execs(A);
                    SPINS.store(0, Relaxed);
                    ARMED.store(true, Relaxed);
                    let got = run(&mut ctx, A);
                    ARMED.store(false, Relaxed);
                    let spins = SPINS.load(Relaxed);
                    assert!(spins >= 1, "round {k}: no hand-over");
                    assert!(execs(A) > a0, "round {k}: A didn't run in the JIT");
                    assert_eq!(
                        got,
                        want.wrapping_add(spins * BUMP),
                        "round {k}: ran B's code from before the other thread's write"
                    );
                }
                JIT.with(|j| j.borrow_mut().take());
                ON.with(|o| o.set(false));
            });
        })
    });
}

/// The hand-over at a loop's back edge (every SPIN_EVERY back edges: runtime interp.rs), with
/// the loop in a region: the other thread's write lands between the loop's polls.
#[test]
fn codewrite_other_thread_at_back_edge() {
    let _serial = crate::tests_exec::serial();
    runtime::interrupt::set_spin_hook(other_thread);
    set_block_hook(e2e_hook);
    modes(&|_| {
        std::thread::scope(|s| {
            s.spawn(|| {
                ON.with(|o| o.set(true));
                let mut ctx = new_ctx();
                put_b(&mut ctx, BD, ORIG);
                put(&mut ctx, A, &|a| {
                    let mut l = a.create_label();
                    a.mov(ecx, 4096u32 + 64)?;
                    a.set_label(&mut l)?;
                    a.dec(ecx)?;
                    a.jnz(l)?;
                    a.mov(edx, BD)?;
                    a.jmp(edx)
                });
                BASE.store(ctx.memory.as_ptr() as usize, Relaxed);
                for k in 0..4 {
                    compile(&ctx, &[A, A + 5, BD]);
                    let want = ctx.memory.read::<u32>(DATA);
                    SPINS.store(0, Relaxed);
                    ARMED.store(true, Relaxed);
                    let got = run(&mut ctx, A);
                    ARMED.store(false, Relaxed);
                    let spins = SPINS.load(Relaxed);
                    assert!(spins >= 1, "round {k}: no hand-over");
                    assert_eq!(
                        got,
                        want.wrapping_add(spins * BUMP),
                        "round {k}: ran B's code from before the other thread's write"
                    );
                }
                JIT.with(|j| j.borrow_mut().take());
                ON.with(|o| o.set(false));
            });
        })
    });
}
