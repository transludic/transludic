//! The difftest and other threads (issues 2188, 2189). `diff_run` runs a region, undoes its
//! writes and replays it in the interpreter. A `pause` in it is a spin wait, which in turn mode
//! hands the turn to a waiting thread (winapi gil::yield_now): that thread's writes, made between
//! the JIT run and the replay, read as a mismatch. Crysis' CrySystem allocators (0x365796d0,
//! 0x36505700: a spinlock with `pause`, then pool counters) showed it twice in 50 M compares.
//! Now spin waits are held back for the whole of `diff_run` and the hook runs once after it.
//!
//! Expected values: PAUSE changes no architectural state (Intel SDM vol. 2, PAUSE), so the region's
//! results are those of ADD and MOV alone (SDM vol. 2: ADD, MOV), plus the one hand-over's write.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use iced_x86::code_asm::*;
use runtime::Flags;

use crate::tests_exec::{CODE, DATA, DONE, STACK, case, check, put, test_ctx};
use crate::{Ent, Jit, diff_run};

/// The spin hook acts only while armed (it is process-wide and set once).
pub(crate) static ARMED: AtomicBool = AtomicBool::new(false);
/// Spin waits the hook saw while armed.
pub(crate) static SPINS: AtomicU32 = AtomicU32::new(0);
/// The test Context's guest memory base.
pub(crate) static BASE: AtomicUsize = AtomicUsize::new(0);
/// What "the other thread" adds to the dword at DATA at each hand-over.
pub(crate) const BUMP: u32 = 0x100;

/// Another thread, given the turn: it adds BUMP to the dword at DATA, the one the region updates.
pub(crate) fn other_thread() {
    if !ARMED.load(Relaxed) {
        return;
    }
    SPINS.fetch_add(1, Relaxed);
    let p = (BASE.load(Relaxed) + DATA as usize) as *mut u32;
    // SAFETY: the base is the live test Context's 1 MiB of guest memory and DATA lies inside
    // it; the test's thread is the only one running guest code, as with a turn hand-over.
    unsafe { p.write_unaligned(p.read_unaligned().wrapping_add(BUMP)) };
}

/// A region with a spin wait: `pause; add dword [esi], 1; mov eax, [esi]; ret`, diff_run from
/// several values of the dword. The hand-over runs once, after the comparison, so nothing
/// differs, and the dword ends as the region left it plus one BUMP.
#[test]
fn difftest_holds_spin_waits() {
    let _serial = crate::tests_exec::serial();
    runtime::interrupt::set_spin_hook(other_thread);
    let name = "pause; add [esi], 1; mov eax, [esi]";
    let (_, f) = case(name, |a| {
        a.pause()?;
        a.add(dword_ptr(esi), 1)?;
        a.mov(eax, dword_ptr(esi))?;
        a.ret()
    });
    let mut ctx = test_ctx(1);
    put(&mut ctx, CODE, name, &f);
    BASE.store(ctx.memory.as_ptr() as usize, Relaxed);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.log_stores = true;
    j.sync = true;
    j.pending = vec![CODE];
    while !j.pending.is_empty() {
        j.compile_batch(&ctx);
        j.collect(true);
    }
    let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
        panic!("not compiled");
    };
    for m in [0u32, 1, 0xff, 0xffff_ffff, 0x1234_5678] {
        let r = &mut ctx.cpu.regs;
        (r.eax, r.esi, r.esp) = (0, DATA, STACK);
        ctx.cpu.flags = Flags::from_bits_retain(0x2);
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.memory.write::<u32>(DATA, m);
        SPINS.store(0, Relaxed);
        ARMED.store(true, Relaxed);
        let ((x, _), bad) = diff_run(&mut j, &mut ctx, i);
        // Outside diff_run a spin wait reaches the hook at once (the deferral ended).
        runtime::interrupt::spin_wait();
        assert_eq!(
            SPINS.load(Relaxed),
            2,
            "m {m:#x}: spin waits deferred past diff_run"
        );
        SPINS.store(1, Relaxed);
        ctx.memory
            .write::<u32>(DATA, ctx.memory.read::<u32>(DATA).wrapping_sub(BUMP));
        ARMED.store(false, Relaxed);
        assert!(bad.is_empty(), "m {m:#x}: {}", bad.join("; "));
        assert_eq!(x.instrs, 4, "m {m:#x}: the whole region");
        assert_eq!(SPINS.load(Relaxed), 1, "m {m:#x}: one hand-over, after");
        assert_eq!(ctx.cpu.regs.eax, m.wrapping_add(1), "m {m:#x}: eax");
        assert_eq!(
            ctx.memory.read::<u32>(DATA),
            m.wrapping_add(1).wrapping_add(BUMP),
            "m {m:#x}: the dword"
        );
    }
}

/// The forms of the CrySystem allocator body (0x365796d0) against the interpreter: a spinlock
/// (`pause`, `lock cmpxchg`), moffs loads and stores with one forwarded, `add dword
/// [esi*4+disp], -1` then a load of it, a stack store forwarded into `lock add [edx], eax`.
/// Indexes are masked to stay in the data area. The lock is a dword `check` doesn't seed
/// (DATA + 0x200, 0, which the closing `lock add` restores), so every run takes it and runs the
/// whole body; the size (ebx) comes from every VALS value.
#[test]
fn allocator_forms() {
    check(
        vec![case("CrySystem allocator forms", |a| {
            let mut spin = a.create_label();
            a.mov(edx, 0x10000)?;
            a.mov(ecx, DATA + 0x200)?;
            a.set_label(&mut spin)?;
            a.pause()?;
            a.mov(eax, 0)?;
            a.lock().cmpxchg(dword_ptr(ecx), edx)?;
            a.jne(spin)?;
            a.mov(edi, ebx)?;
            a.lea(esi, ptr(edi - 1))?;
            a.shr(esi, 3)?;
            a.and(esi, 7)?;
            a.mov(ecx, dword_ptr(esi * 4 + DATA + 0x20))?;
            a.mov(dword_ptr(esi * 4 + DATA + 0x20), eax)?;
            a.lea(eax, ptr(esi * 8 + 8))?;
            a.sub(eax, edi)?;
            a.add(eax, dword_ptr(DATA + 8))?;
            a.mov(dword_ptr(esp + 4), DATA + 0x200)?;
            a.mov(dword_ptr(DATA + 8), eax)?;
            a.mov(edx, dword_ptr(DATA + 8))?;
            a.lea(eax, ptr(esi * 8))?;
            a.mov(edx, -8)?;
            a.sub(edx, eax)?;
            a.add(edx, dword_ptr(DATA + 0xc))?;
            a.mov(dword_ptr(DATA + 0xc), edx)?;
            a.mov(eax, dword_ptr(DATA + 0xc))?;
            a.add(dword_ptr(esi * 4 + DATA + 0x40), -1)?;
            a.mov(edx, dword_ptr(esi * 4 + DATA + 0x40))?;
            a.mov(edx, dword_ptr(esp + 4))?;
            a.mov(eax, 0xffff_0000u32)?;
            a.lock().add(dword_ptr(edx), eax)?;
            a.mov(eax, ecx)?;
            a.ret()
        })],
        false,
    );
}
