//! Locks that live in the program's memory: critical sections, slim reader/writer locks and
//! condition variables, plus the interlocked operations. In parallel mode (the default on
//! x86-64), guest memory fields are updated with atomic operations and contended waits park
//! on per-address queues without holding `WINAPI_GIL`; in Turn mode, threads take turns
//! (`crate::gil`) and contended waits yield via `gil::wait_until`.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::sync::atomic::{AtomicU32, Ordering};

use runtime::Context;

use crate::kernel32::set_last_error;

thread_local! {
    /// Locks this thread holds (critical section entries, mutexes, SRW locks).
    static HELD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub fn lock_taken() {
    HELD.set(HELD.get() + 1);
}

pub fn lock_left() {
    HELD.set(HELD.get().saturating_sub(1));
}

/// Whether this thread holds a lock: code that another thread (e.g. a timer callback run as an
/// interrupt, see winmm) would have to wait for.
pub fn in_critical_section() -> bool {
    HELD.get() != 0
}

/// Threads waiting for a critical section or SRW lock: only then does letting one go wake them.
static LOCK_WAITERS: AtomicU32 = AtomicU32::new(0);

/// A section or lock was let go. SeqCst, against wait_for_lock's count: a lock-free
/// LeaveCriticalSection or ReleaseSRWLock* (parallel mode) frees the lock word, then reads the
/// count; a waiter counts itself, then reads the lock word. One of them sees the other.
fn lock_freed() {
    if LOCK_WAITERS.load(Ordering::SeqCst) != 0 {
        crate::gil::signal();
    }
}

/// Wait (handing over the turn) until `take` succeeds.
fn wait_for_lock(ctx: &mut Context, mut take: impl FnMut(&mut Context) -> bool) {
    LOCK_WAITERS.fetch_add(1, Ordering::SeqCst);
    crate::gil::wait_until(None, || take(ctx).then_some(()), || None);
    LOCK_WAITERS.fetch_sub(1, Ordering::Relaxed);
}

// ---- critical sections
//
// CRITICAL_SECTION: DebugInfo, LockCount, RecursionCount, OwningThread (the owner's thread id
// here), LockSemaphore, SpinCount.

const CS_RECURSION: u32 = 8;
const CS_OWNER: u32 = 12;

/// Enter `cs` if it is free or ours; false if another thread owns it.
fn cs_try(ctx: &mut Context, cs: u32) -> bool {
    let owner_addr = cs.wrapping_add(CS_OWNER);
    let recursion = cs.wrapping_add(CS_RECURSION);
    let owner = ctx.memory.atomic_load::<u32>(owner_addr);
    let tid = ctx.thread_id;
    if owner == tid {
        let n = ctx.memory.read::<u32>(recursion);
        ctx.memory.write::<u32>(recursion, n.wrapping_add(1));
    } else if !crate::gil::threaded() {
        // (Alone, a section held by anyone else was left by a thread that ended, or never
        // initialized: before threads were real, entering always worked.)
        ctx.memory.atomic_store_relaxed::<u32>(owner_addr, tid);
        ctx.memory.write::<u32>(recursion, 1);
    } else if owner == 0 && ctx.memory.atomic_cas::<u32>(owner_addr, 0, tid).is_ok() {
        // An interlocked take, as Wine's RtlEnterCriticalSection's InterlockedIncrement of
        // LockCount: with threads in parallel another may take it in its lock-free
        // EnterCriticalSection at the same moment (issue 2011).
        ctx.memory.write::<u32>(recursion, 1);
    } else {
        return false;
    }
    lock_taken();
    true
}

/// DebugInfo with no debug info: (void*)-1, as Windows 8 and later leave it.
const NO_DEBUG_INFO_MARKER: u32 = u32::MAX;
/// RTL_CRITICAL_SECTION_FLAG_FORCE_DEBUG_INFO (winnt.h).
const FORCE_DEBUG_INFO: u32 = 0x1000_0000;
/// sizeof(RTL_CRITICAL_SECTION_DEBUG), 32-bit.
const DEBUG_INFO_SIZE: u32 = 32;

/// The RTL_CRITICAL_SECTION_DEBUG blocks InitializeCriticalSectionEx made (DeleteCriticalSection
/// frees only these).
static DEBUG_INFOS: std::sync::Mutex<std::collections::BTreeSet<u32>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

// Wine: dlls/ntdll/sync.c RtlInitializeCriticalSectionEx (DebugInfo = no_debug_info_marker, (void*)-1)
#[win32_derive::dllexport]
pub fn InitializeCriticalSection(ctx: &mut Context, lpCriticalSection: u32) {
    let cs = lpCriticalSection;
    for off in [0u32, 4, 8, 12, 16, 20] {
        ctx.memory.write::<u32>(cs.wrapping_add(off), 0);
    }
    ctx.memory.write::<u32>(cs, NO_DEBUG_INFO_MARKER);
    ctx.memory.write::<u32>(cs.wrapping_add(4), u32::MAX); // LockCount -1: free
}

#[win32_derive::dllexport]
pub fn InitializeCriticalSectionAndSpinCount(
    ctx: &mut Context,
    lpCriticalSection: u32,
    _dwSpinCount: u32,
) -> bool {
    // Wine: dlls/ntdll/sync.c RtlInitializeCriticalSectionEx: SpinCount 0 on one processor
    // (GetSystemInfo reports one).
    InitializeCriticalSection(ctx, lpCriticalSection);
    true
}

/// RTL_CRITICAL_SECTION_FLAG_FORCE_DEBUG_INFO gets a real RTL_CRITICAL_SECTION_DEBUG (Type 0,
/// CriticalSection pointing back, an empty ProcessLocksList); without it DebugInfo is (void*)-1.
// Wine: dlls/ntdll/sync.c RtlInitializeCriticalSectionEx
#[win32_derive::dllexport]
pub fn InitializeCriticalSectionEx(
    ctx: &mut Context,
    lpCriticalSection: u32,
    _dwSpinCount: u32,
    Flags: u32,
) -> bool {
    let cs = lpCriticalSection;
    InitializeCriticalSection(ctx, cs);
    if Flags & FORCE_DEBUG_INFO != 0 {
        let d = crate::d3dim::heap_alloc(ctx, DEBUG_INFO_SIZE);
        if d != 0 {
            ctx.memory.write::<u32>(d.wrapping_add(4), cs); // CriticalSection
            let list = d.wrapping_add(8); // ProcessLocksList: empty, pointing at itself
            ctx.memory.write::<u32>(list, list);
            ctx.memory.write::<u32>(list.wrapping_add(4), list);
            ctx.memory.write::<u32>(cs, d);
            DEBUG_INFOS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(d);
        }
    }
    true
}

#[win32_derive::dllexport]
pub fn SetCriticalSectionSpinCount(
    _ctx: &mut Context,
    _lpCriticalSection: u32,
    _dwSpinCount: u32,
) -> u32 {
    0
}

/// DeleteCriticalSection. Wine: dlls/ntdll/sync.c RtlDeleteCriticalSection: LockCount -1,
/// RecursionCount 0, OwningThread 0, DebugInfo NULL (one it made is freed), LockSemaphore 0
/// (the SpinCount stays). A section this thread still held stops counting as held.
#[win32_derive::dllexport]
pub fn DeleteCriticalSection(ctx: &mut Context, lpCriticalSection: u32) {
    let cs = lpCriticalSection;
    if ctx.memory.atomic_load::<u32>(cs.wrapping_add(CS_OWNER)) == ctx.thread_id {
        let n = ctx.memory.read::<u32>(cs.wrapping_add(CS_RECURSION));
        HELD.set(HELD.get().saturating_sub(n));
    }
    let d = ctx.memory.read::<u32>(cs);
    let ours = DEBUG_INFOS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&d);
    if ours {
        crate::d3dim::heap_free(ctx, d);
    }
    ctx.memory.write::<u32>(cs, 0); // DebugInfo
    ctx.memory.write::<u32>(cs.wrapping_add(4), u32::MAX); // LockCount
    ctx.memory.write::<u32>(cs.wrapping_add(CS_RECURSION), 0);
    ctx.memory
        .atomic_store_relaxed::<u32>(cs.wrapping_add(CS_OWNER), 0);
    ctx.memory.write::<u32>(cs.wrapping_add(16), 0); // LockSemaphore
}

/// CRITICAL_SECTION.LockCount and LockSemaphore offsets.
const CS_LOCK_COUNT: u32 = 4;
const CS_SEMAPHORE: u32 = 16;
/// STATUS_INVALID_HANDLE (ntstatus.h).
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
/// EXCEPTION_NONCONTINUABLE (winnt.h): RtlRaiseStatus's records.
const EXCEPTION_NONCONTINUABLE: u32 = 1;

/// The status Wine's RtlEnterCriticalSection raises for `cs`, if any. Wine counts entries in
/// LockCount (-1: free) and waits on LockSemaphore when the incremented count is nonzero and the
/// section isn't the caller's; a LockSemaphore that isn't a handle fails that wait
/// (STATUS_INVALID_HANDLE, raised by RtlRaiseStatus). Ours keeps LockCount at -1 (OwningThread
/// decides who waits), so only a program that wrote LockCount gets here; it is then incremented,
/// as Wine's is before the wait. A NULL (or 1) LockSemaphore, Wine's wait on the address, and a
/// real handle are left to our wait on OwningThread (faked!).
// provenance: wine-informed dlls/ntdll/sync.c RtlEnterCriticalSection, RtlpWaitForCriticalSection,
// get_semaphore
// Wine: InterlockedIncrement(&crit->LockCount) nonzero, OwningThread not the caller ->
// RtlpWaitForCriticalSection -> NtWaitForSingleObject(LockSemaphore) -> RtlRaiseStatus(status).
fn cs_semaphore_failure(ctx: &mut Context, cs: u32) -> Option<u32> {
    let count = ctx
        .memory
        .atomic_load_relaxed::<u32>(cs.wrapping_add(CS_LOCK_COUNT));
    if count == u32::MAX
        || ctx.memory.atomic_load::<u32>(cs.wrapping_add(CS_OWNER)) == ctx.thread_id
    {
        return None;
    }
    let sem = ctx.memory.read::<u32>(cs.wrapping_add(CS_SEMAPHORE));
    // (Pseudo-handles, -1 to -6, name the process or thread: a wait on them, not a failure.)
    let handle = sem > 1
        && sem < 0xffff_fffa
        && crate::kernel32::lock()
            .objects
            .get(crate::HANDLE::from_raw(sem))
            .is_some();
    if sem <= 1 || sem >= 0xffff_fffa || handle || ctx.cpu.long_mode() {
        crate::faked::faked!(
            "kernel32",
            "EnterCriticalSection: LockCount says held: our OwningThread wait, not Wine's LockSemaphore wait"
        );
        return None;
    }
    ctx.memory
        .write::<u32>(cs.wrapping_add(CS_LOCK_COUNT), count.wrapping_add(1));
    log::warn!(
        "EnterCriticalSection({cs:#x}): LockSemaphore {sem:#x} isn't a handle: raising STATUS_INVALID_HANDLE"
    );
    Some(STATUS_INVALID_HANDLE)
}

/// EnterCriticalSection, which can raise (cs_semaphore_failure): the exception's dispatch starts
/// through ctx.redirect, as longjmp's jump does.
///
/// Lock-free in parallel mode (issue 2011, #2978): a free section or the caller's own is taken
/// with one interlocked instruction, as Wine's RtlEnterCriticalSection does; contention waits on
/// `gil::wait_until` without acquiring `WINAPI_GIL`.
// Wine: dlls/ntdll/sync.c RtlEnterCriticalSection
#[win32_derive::dllexport(nolock)]
pub fn EnterCriticalSection(ctx: &mut Context, lpCriticalSection: u32) -> u32 {
    // A VOID function: the value is what the wrapper leaves in eax.
    if crate::gil::parallel()
        && !LOCK_YIELD.1
        && ctx
            .memory
            .atomic_load_relaxed::<u32>(lpCriticalSection.wrapping_add(CS_LOCK_COUNT))
            == u32::MAX
        && cs_try(ctx, lpCriticalSection)
    {
        return 0;
    }
    if let Some(status) = cs_semaphore_failure(ctx, lpCriticalSection) {
        // esp is the wrapper's marker return address, the argument above it; the caller's own
        // return address is eip_context. RtlRaiseStatus: no parameters, noncontinuable.
        let esp = ctx.cpu.regs.esp;
        let ret = ctx.cpu.regs.eip_context;
        // RtlRaiseStatus never returns: a vectored handler continuing it gets it again.
        match super::seh::dispatch_status(
            ctx,
            status,
            EXCEPTION_NONCONTINUABLE,
            &[],
            ret,
            esp.wrapping_add(8),
        ) {
            super::seh::DispatchResult::ContinueHere => return 0,
            super::seh::DispatchResult::Transfer(target) => {
                // The wrapper pops 8 bytes (its return address and the argument) when this returns.
                ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(8);
                ctx.redirect = target;
                // eax is the target's: longjmp's value, or a continued CONTEXT's Eax.
                return ctx.cpu.regs.eax;
            }
        }
    }
    enter_critical_section(ctx, lpCriticalSection);
    0
}

/// Enter `cs`, waiting while another thread owns it (winapi's own callers: no exception).
pub fn enter_critical_section(ctx: &mut Context, lpCriticalSection: u32) {
    if LOCK_YIELD.1 {
        crate::gil::yield_now();
    }
    if !cs_try(ctx, lpCriticalSection) {
        wait_for_lock(ctx, |ctx| cs_try(ctx, lpCriticalSection));
    }
}

// Wine: dlls/ntdll/sync.c RtlTryEnterCriticalSection
// Lock-free in parallel mode (nolock, issue 2011): atomic CAS on OwningThread.
#[win32_derive::dllexport(nolock)]
pub fn TryEnterCriticalSection(ctx: &mut Context, lpCriticalSection: u32) -> bool {
    cs_try(ctx, lpCriticalSection)
}

// Wine: dlls/ntdll/sync.c RtlLeaveCriticalSection
// Lock-free in parallel mode (nolock, issue 2011): atomic release of OwningThread and
// SeqCst check of LOCK_WAITERS.
#[win32_derive::dllexport(nolock)]
pub fn LeaveCriticalSection(ctx: &mut Context, lpCriticalSection: u32) {
    let cs = lpCriticalSection;
    let owner_addr = cs.wrapping_add(CS_OWNER);
    if ctx.memory.atomic_load::<u32>(owner_addr) != ctx.thread_id {
        // Not ours (a program bug, or a section memset after entering): as before threads were
        // real, leaving does nothing to it.
        lock_left();
        return;
    }
    let recursion = cs.wrapping_add(CS_RECURSION);
    let n = ctx.memory.read::<u32>(recursion).saturating_sub(1);
    ctx.memory.write::<u32>(recursion, n);
    lock_left();
    if n == 0 {
        if crate::gil::threaded() {
            ctx.memory.atomic_swap::<u32>(owner_addr, 0);
            lock_freed();
        } else {
            ctx.memory.atomic_store_relaxed::<u32>(owner_addr, 0);
        }
    }
}

/// Leave `cs` completely (for a condition variable wait): its recursion count, to restore.
fn cs_release_all(ctx: &mut Context, cs: u32) -> u32 {
    let owner_addr = cs.wrapping_add(CS_OWNER);
    if ctx.memory.atomic_load::<u32>(owner_addr) != ctx.thread_id {
        return 0;
    }
    let recursion = cs.wrapping_add(CS_RECURSION);
    let n = ctx.memory.read::<u32>(recursion);
    ctx.memory.write::<u32>(recursion, 0);
    ctx.memory.atomic_swap::<u32>(owner_addr, 0);
    HELD.set(HELD.get().saturating_sub(n));
    lock_freed();
    n
}

fn cs_reacquire(ctx: &mut Context, cs: u32, n: u32) {
    if n == 0 {
        return;
    }
    enter_critical_section(ctx, cs);
    ctx.memory.write::<u32>(cs.wrapping_add(CS_RECURSION), n);
    HELD.set(HELD.get() + n - 1);
}

// ---- slim reader/writer locks: one word, bit 0 held exclusively, the shared holders counted
// from bit 1.

fn srw_try(ctx: &mut Context, srw: u32, exclusive: bool) -> bool {
    if exclusive {
        if ctx.memory.atomic_cas::<u32>(srw, 0, 1).is_ok() {
            lock_taken();
            return true;
        }
        return false;
    }
    loop {
        let v = ctx.memory.atomic_load::<u32>(srw);
        if v & 1 != 0 || srw_exclusive_waiting(srw) {
            return false;
        }
        let next = v.wrapping_add(2);
        if next == 0 {
            return false;
        }
        if ctx.memory.atomic_cas::<u32>(srw, v, next).is_ok() {
            lock_taken();
            return true;
        }
    }
}

/// THESEUS_LOCK_YIELD = comma list of "srw","cs","clock" (or "all"/"1" for every kind; "0"/unset =
/// off): which builtins hand over the turn when a thread waits. A program that polls a lock-guarded
/// work queue, or spins reading the clock, from one thread while a worker fills it busy-waits
/// (uncontended lock never blocks, clock read never sleeps), so under the cooperative GIL it never
/// hands over and the worker is starved. `(srw, cs, clock)`; yield_now() is a no-op (one atomic
/// load) when nobody waits. Split because CS is pervasive/nested (regressed) while SRW and clock
/// reads are safe (clock holds no lock). Env-gated while evaluating cross-lane impact.
pub(crate) static LOCK_YIELD: std::sync::LazyLock<(bool, bool, bool)> =
    std::sync::LazyLock::new(|| {
        let spec = host::env_var("THESEUS_LOCK_YIELD").unwrap_or_default();
        let has = |k: &str| spec.split(',').any(|p| p == k || p == "all" || p == "1");
        (has("srw"), has("cs"), has("clock"))
    });

fn srw_acquire(ctx: &mut Context, srw: u32, exclusive: bool) {
    if crate::gil::parallel() && !LOCK_YIELD.0 && srw_try(ctx, srw, exclusive) {
        return;
    }
    if LOCK_YIELD.0 {
        crate::gil::yield_now();
    }
    if !srw_try(ctx, srw, exclusive) {
        let _queued = exclusive.then(|| SrwExclusiveWaiter::new(srw));
        wait_for_lock(ctx, |ctx| srw_try(ctx, srw, exclusive));
    }
}

/// Exclusive waiters per SRW lock (its address). A thread waiting for exclusive access is
/// preferred: while one waits, shared acquires (and TryAcquireSRWLockShared) wait too, as Wine's
/// srw_lock.exclusive_waiters makes them (dlls/ntdll/sync.c RtlAcquireSRWLockShared,
/// RtlTryAcquireSRWLockShared; kernel32 tests sync.c 2610/2630 "thread waiting for exclusive
/// access to the SHMLock was not preferred", which pass on Windows).
// provenance: wine-informed dlls/ntdll/sync.c RtlAcquireSRWLockShared (exclusive waiters block shared owners)
static SRW_EXCLUSIVE_WAITERS: std::sync::Mutex<std::collections::BTreeMap<u32, u32>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
/// Total queued exclusive SRW waiters process-wide: lets lock-free `srw_try` (shared) skip
/// locking `SRW_EXCLUSIVE_WAITERS` on the uncontended fast path.
static SRW_EXCLUSIVE_WAITING_TOTAL: AtomicU32 = AtomicU32::new(0);

fn srw_exclusive_waiters() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<u32, u32>> {
    SRW_EXCLUSIVE_WAITERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

#[inline]
fn srw_exclusive_waiting(srw: u32) -> bool {
    if SRW_EXCLUSIVE_WAITING_TOTAL.load(Ordering::SeqCst) == 0 {
        return false;
    }
    srw_exclusive_waiters().contains_key(&srw)
}

/// A thread queued for exclusive access, until it has the lock (or is terminated waiting).
struct SrwExclusiveWaiter(u32);

impl SrwExclusiveWaiter {
    fn new(srw: u32) -> Self {
        let mut w = srw_exclusive_waiters();
        let n = w.entry(srw).or_insert(0);
        *n = n.saturating_add(1);
        SRW_EXCLUSIVE_WAITING_TOTAL.fetch_add(1, Ordering::SeqCst);
        SrwExclusiveWaiter(srw)
    }
}

impl Drop for SrwExclusiveWaiter {
    fn drop(&mut self) {
        let mut w = srw_exclusive_waiters();
        if let Some(n) = w.get_mut(&self.0) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                w.remove(&self.0);
            }
            SRW_EXCLUSIVE_WAITING_TOTAL.fetch_sub(1, Ordering::SeqCst);
        }
        drop(w);
        // Shared waiters held back by it look again.
        lock_freed();
    }
}

fn srw_release(ctx: &mut Context, srw: u32, exclusive: bool) {
    if exclusive {
        ctx.memory.atomic_swap::<u32>(srw, 0);
        lock_left();
        lock_freed();
        return;
    }
    loop {
        let v = ctx.memory.atomic_load::<u32>(srw);
        let next = v.saturating_sub(2);
        if ctx.memory.atomic_cas::<u32>(srw, v, next).is_ok() {
            lock_left();
            if next == 0 {
                lock_freed();
            }
            return;
        }
    }
}

// Wine: dlls/ntdll/sync.c RtlInitializeSRWLock
#[win32_derive::dllexport]
pub fn InitializeSRWLock(ctx: &mut Context, SRWLock: u32) {
    ctx.memory.atomic_store_relaxed::<u32>(SRWLock, 0);
}

// Wine: dlls/ntdll/sync.c RtlAcquireSRWLockExclusive
// Lock-free uncontended fast path in parallel mode (nolock, issue 2011); parks on per-lock
// WaitNotify when contended.
#[win32_derive::dllexport(nolock)]
pub fn AcquireSRWLockExclusive(ctx: &mut Context, SRWLock: u32) {
    srw_acquire(ctx, SRWLock, true);
}

// Wine: dlls/ntdll/sync.c RtlAcquireSRWLockShared
// Lock-free uncontended fast path in parallel mode (nolock, issue 2011); parks on per-lock
// WaitNotify when contended.
#[win32_derive::dllexport(nolock)]
pub fn AcquireSRWLockShared(ctx: &mut Context, SRWLock: u32) {
    srw_acquire(ctx, SRWLock, false);
}

// Wine: dlls/ntdll/sync.c RtlTryAcquireSRWLockExclusive
// Lock-free in parallel mode (nolock, issue 2011): atomic CAS on guest lock word.
#[win32_derive::dllexport(nolock)]
pub fn TryAcquireSRWLockExclusive(ctx: &mut Context, SRWLock: u32) -> bool {
    srw_try(ctx, SRWLock, true)
}

// Wine: dlls/ntdll/sync.c RtlTryAcquireSRWLockShared
// Lock-free in parallel mode (nolock, issue 2011): atomic CAS on guest lock word.
#[win32_derive::dllexport(nolock)]
pub fn TryAcquireSRWLockShared(ctx: &mut Context, SRWLock: u32) -> bool {
    srw_try(ctx, SRWLock, false)
}

// Wine: dlls/ntdll/sync.c RtlReleaseSRWLockExclusive
// Lock-free in parallel mode (nolock, issue 2011): atomic release and SeqCst LOCK_WAITERS check.
#[win32_derive::dllexport(nolock)]
pub fn ReleaseSRWLockExclusive(ctx: &mut Context, SRWLock: u32) {
    srw_release(ctx, SRWLock, true);
}

// Wine: dlls/ntdll/sync.c RtlReleaseSRWLockShared
// Lock-free in parallel mode (nolock, issue 2011): atomic CAS release and SeqCst LOCK_WAITERS check.
#[win32_derive::dllexport(nolock)]
pub fn ReleaseSRWLockShared(ctx: &mut Context, SRWLock: u32) {
    srw_release(ctx, SRWLock, false);
}

// ---- condition variables: one word, counting wakes. A sleeper waits for it to change, so a
// wake wakes every sleeper (Windows allows spurious wake-ups).

const ERROR_TIMEOUT: u32 = 1460;

/// Wait for a wake of `cv` (or `ms`), the caller's lock let go meanwhile by `release` and
/// taken back by `reacquire`.
fn cv_sleep(
    ctx: &mut Context,
    cv: u32,
    ms: u32,
    release: impl FnOnce(&mut Context) -> u32,
    reacquire: impl FnOnce(&mut Context, u32),
) -> bool {
    let seen = ctx.memory.atomic_load::<u32>(cv);
    let held = release(ctx);
    let deadline = (ms != u32::MAX).then(|| host::host().time().wrapping_add(ms));
    let woke = crate::gil::wait_until(
        deadline,
        || (ctx.memory.atomic_load::<u32>(cv) != seen).then_some(()),
        || None,
    )
    .is_some();
    reacquire(ctx, held);
    if !woke {
        set_last_error(ERROR_TIMEOUT);
    }
    woke
}

// Wine: dlls/ntdll/sync.c RtlInitializeConditionVariable
#[win32_derive::dllexport]
pub fn InitializeConditionVariable(ctx: &mut Context, ConditionVariable: u32) {
    ctx.memory.atomic_store_relaxed::<u32>(ConditionVariable, 0);
}

#[win32_derive::dllexport]
pub fn SleepConditionVariableCS(
    ctx: &mut Context,
    ConditionVariable: u32,
    CriticalSection: u32,
    dwMilliseconds: u32,
) -> bool {
    cv_sleep(
        ctx,
        ConditionVariable,
        dwMilliseconds,
        |ctx| cs_release_all(ctx, CriticalSection),
        |ctx, n| cs_reacquire(ctx, CriticalSection, n),
    )
}

/// CONDITION_VARIABLE_LOCKMODE_SHARED
const LOCKMODE_SHARED: u32 = 1;

#[win32_derive::dllexport]
pub fn SleepConditionVariableSRW(
    ctx: &mut Context,
    ConditionVariable: u32,
    SRWLock: u32,
    dwMilliseconds: u32,
    Flags: u32,
) -> bool {
    let exclusive = Flags & LOCKMODE_SHARED == 0;
    cv_sleep(
        ctx,
        ConditionVariable,
        dwMilliseconds,
        |ctx| {
            srw_release(ctx, SRWLock, exclusive);
            1
        },
        |ctx, _| srw_acquire(ctx, SRWLock, exclusive),
    )
}

#[win32_derive::dllexport]
pub fn WakeConditionVariable(ctx: &mut Context, ConditionVariable: u32) {
    WakeAllConditionVariable(ctx, ConditionVariable);
}

// Wine: dlls/ntdll/sync.c RtlWakeAllConditionVariable
#[win32_derive::dllexport]
pub fn WakeAllConditionVariable(ctx: &mut Context, ConditionVariable: u32) {
    ctx.memory.atomic_fetch_add::<u32>(ConditionVariable, 1);
    crate::gil::signal();
}

// ---- interlocked operations: atomic, so they hold against guest threads running in parallel
// and against translated lock-prefixed instructions (tc TC_ATOMICS=1; threads/PARALLEL.md).
// Under turns they cost a locked instruction where a plain one would do.

// Wine: dlls/kernel32/sync.c InterlockedIncrement (lock xadd 1, returns the new value).
// Lock-free in parallel mode (nolock, issue 2011): an atomic on guest memory.
#[win32_derive::dllexport(nolock)]
pub fn InterlockedIncrement(ctx: &mut Context, lpAddend: u32) -> u32 {
    ctx.memory
        .atomic_fetch_add::<u32>(lpAddend, 1)
        .wrapping_add(1)
}

// Wine: dlls/kernel32/sync.c InterlockedDecrement (lock xadd -1, returns the new value).
// Lock-free in parallel mode (nolock, issue 2011): an atomic on guest memory.
#[win32_derive::dllexport(nolock)]
pub fn InterlockedDecrement(ctx: &mut Context, lpAddend: u32) -> u32 {
    ctx.memory
        .atomic_fetch_add::<u32>(lpAddend, u32::MAX)
        .wrapping_sub(1)
}

// Wine: dlls/kernel32/sync.c InterlockedExchange (lock xchg, returns the old value).
// Lock-free in parallel mode (nolock, issue 2011): an atomic on guest memory.
#[win32_derive::dllexport(nolock)]
pub fn InterlockedExchange(ctx: &mut Context, Target: u32, Value: u32) -> u32 {
    ctx.memory.atomic_swap::<u32>(Target, Value)
}

// Wine: dlls/kernel32/sync.c InterlockedExchangeAdd (lock xadd, returns the old value).
// Lock-free in parallel mode (nolock, issue 2011): an atomic on guest memory.
#[win32_derive::dllexport(nolock)]
pub fn InterlockedExchangeAdd(ctx: &mut Context, Addend: u32, Value: u32) -> u32 {
    ctx.memory.atomic_fetch_add::<u32>(Addend, Value)
}

// Wine: dlls/kernel32/sync.c InterlockedCompareExchange(dest, xchg, compare): lock cmpxchg,
// stores xchg if *dest == compare, returns the old value.
// Lock-free in parallel mode (nolock, issue 2011): an atomic on guest memory.
#[win32_derive::dllexport(nolock)]
pub fn InterlockedCompareExchange(
    ctx: &mut Context,
    Destination: u32,
    Exchange: u32,
    Comperand: u32,
) -> u32 {
    ctx.memory
        .atomic_cmpxchg::<u32>(Destination, Comperand, Exchange)
}

#[cfg(test)]
mod interlocked_tests {
    use super::*;

    /// The Interlocked builtins' results (Windows': Increment and Decrement return the new
    /// value, Exchange, ExchangeAdd and CompareExchange the old one), on an aligned and a
    /// misaligned (split-lock) address.
    #[test]
    fn interlocked_results() {
        let mut ctx = crate::test_util::context();
        for a in [0x3000u32, 0x3102] {
            ctx.memory.write::<u32>(a, 41);
            assert_eq!(InterlockedIncrement(&mut ctx, a), 42);
            assert_eq!(InterlockedDecrement(&mut ctx, a), 41);
            assert_eq!(InterlockedExchange(&mut ctx, a, 100), 41);
            assert_eq!(InterlockedExchangeAdd(&mut ctx, a, 5), 100);
            assert_eq!(InterlockedCompareExchange(&mut ctx, a, 7, 1), 105);
            assert_eq!(ctx.memory.read::<u32>(a), 105);
            assert_eq!(InterlockedCompareExchange(&mut ctx, a, 7, 105), 105);
            assert_eq!(ctx.memory.read::<u32>(a), 7);
            ctx.memory.write::<u32>(a, 0);
            assert_eq!(InterlockedDecrement(&mut ctx, a), u32::MAX);
        }
    }
}

// ---- synchronization barriers (Windows 8): SYNCHRONIZATION_BARRIER in the program's memory, laid
// out as Wine's barrier_impl (dlls/ntdll/sync.c): spin count, thread count, threads reached,
// structure lock count (threads in the barrier that DeleteSynchronizationBarrier waits for),
// threads still in the wait, wait complete. Waiting hands the turn over (gil::wait_until), so
// the spin count and the SPIN_ONLY/BLOCK_ONLY hints change nothing here (Wine: FIXME, the same).

const BARRIER_TOTAL: u32 = 4;
const BARRIER_REACHED: u32 = 8;
const BARRIER_LOCKS: u32 = 12;
const BARRIER_WAITING: u32 = 16;
const BARRIER_COMPLETE: u32 = 20;
const ERROR_INVALID_PARAMETER: u32 = 87;
const SYNCHRONIZATION_BARRIER_FLAGS_SPIN_ONLY: u32 = 1;
const SYNCHRONIZATION_BARRIER_FLAGS_BLOCK_ONLY: u32 = 2;
const SYNCHRONIZATION_BARRIER_FLAGS_NO_DELETE: u32 = 4;

/// The barrier's thread count, as the signed LONG it is.
fn barrier_total(ctx: &Context, barrier: u32) -> i32 {
    ctx.memory.read::<i32>(barrier.wrapping_add(BARRIER_TOTAL))
}

// Wine: dlls/kernelbase/sync.c InitializeSynchronizationBarrier (a thread count <= 0 or a spin
// count below -1 is ERROR_INVALID_PARAMETER) and dlls/ntdll/sync.c RtlInitBarrier (NULL is
// STATUS_INVALID_PARAMETER; every count zeroed). Expected values: kernel32 tests sync.c 3194-3245.
// provenance: wine-port dlls/kernelbase/sync.c InitializeSynchronizationBarrier; dlls/ntdll/sync.c RtlInitBarrier (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn InitializeSynchronizationBarrier(
    ctx: &mut Context,
    lpBarrier: u32,
    lTotalThreads: i32,
    lSpinCount: i32,
) -> bool {
    if lTotalThreads <= 0 || lSpinCount < -1 || lpBarrier == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    for (offset, value) in [
        (0, lSpinCount as u32),
        (BARRIER_TOTAL, lTotalThreads as u32),
        (BARRIER_REACHED, 0),
        (BARRIER_LOCKS, 0),
        (BARRIER_WAITING, 0),
        (BARRIER_COMPLETE, 0),
    ] {
        ctx.memory
            .write::<u32>(lpBarrier.wrapping_add(offset), value);
    }
    true
}

// Wine: dlls/kernelbase/sync.c EnterSynchronizationBarrier (a flag other than SPIN_ONLY,
// BLOCK_ONLY and NO_DELETE raises STATUS_INVALID_PARAMETER; without NO_DELETE the thread counts
// as in the barrier for DeleteSynchronizationBarrier) and dlls/ntdll/sync.c RtlBarrier: wait
// for the previous round to finish, count in, the last thread of the round completes it and
// returns TRUE (the others FALSE), and the last one out starts the next round.
// provenance: wine-port dlls/kernelbase/sync.c EnterSynchronizationBarrier; dlls/ntdll/sync.c RtlBarrier (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn EnterSynchronizationBarrier(ctx: &mut Context, lpBarrier: u32, dwFlags: u32) -> bool {
    const VALID: u32 = SYNCHRONIZATION_BARRIER_FLAGS_SPIN_ONLY
        | SYNCHRONIZATION_BARRIER_FLAGS_BLOCK_ONLY
        | SYNCHRONIZATION_BARRIER_FLAGS_NO_DELETE;
    if dwFlags & !VALID != 0 {
        // Windows raises STATUS_INVALID_PARAMETER here; a builtin can't raise yet (issue 1898).
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "EnterSynchronizationBarrier with an invalid flag: FALSE, not the STATUS_INVALID_PARAMETER exception (issue 1898)"
        );
        return false;
    }
    if lpBarrier == 0 {
        return false;
    }
    let locked = dwFlags & SYNCHRONIZATION_BARRIER_FLAGS_NO_DELETE == 0;
    if locked {
        ctx.memory
            .atomic_fetch_add::<u32>(lpBarrier.wrapping_add(BARRIER_LOCKS), 1);
    }
    // The previous round's threads haven't all left yet.
    let reached = |ctx: &Context| {
        ctx.memory
            .read::<i32>(lpBarrier.wrapping_add(BARRIER_REACHED))
    };
    if reached(ctx) >= barrier_total(ctx, lpBarrier) {
        crate::gil::wait_until(
            None,
            || (reached(ctx) < barrier_total(ctx, lpBarrier)).then_some(()),
            || None,
        );
    }
    ctx.memory
        .atomic_fetch_add::<u32>(lpBarrier.wrapping_add(BARRIER_WAITING), 1);
    let n = ctx
        .memory
        .atomic_fetch_add::<u32>(lpBarrier.wrapping_add(BARRIER_REACHED), 1)
        .wrapping_add(1) as i32;
    let last = n >= barrier_total(ctx, lpBarrier);
    if last {
        ctx.memory
            .write::<u32>(lpBarrier.wrapping_add(BARRIER_COMPLETE), 1);
        crate::gil::signal();
    } else {
        crate::gil::wait_until(
            None,
            || (reached(ctx) >= barrier_total(ctx, lpBarrier)).then_some(()),
            || None,
        );
    }
    let waiting = ctx
        .memory
        .atomic_fetch_add::<u32>(lpBarrier.wrapping_add(BARRIER_WAITING), u32::MAX)
        .wrapping_sub(1);
    if waiting == 0 {
        ctx.memory
            .write::<u32>(lpBarrier.wrapping_add(BARRIER_COMPLETE), 0);
        ctx.memory
            .write::<u32>(lpBarrier.wrapping_add(BARRIER_REACHED), 0);
        crate::gil::signal();
    }
    if locked {
        let left = ctx
            .memory
            .atomic_fetch_add::<u32>(lpBarrier.wrapping_add(BARRIER_LOCKS), u32::MAX)
            .wrapping_sub(1);
        if left == 0 {
            crate::gil::signal();
        }
    }
    last
}

// Wine: dlls/kernelbase/sync.c DeleteSynchronizationBarrier (always TRUE) and dlls/ntdll/sync.c
// RtlDeleteBarrier: it waits until no thread that entered without NO_DELETE is still in the
// barrier (kernel32 tests sync.c 3324-3331, 3352-3362).
// provenance: wine-port dlls/kernelbase/sync.c DeleteSynchronizationBarrier; dlls/ntdll/sync.c RtlDeleteBarrier (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn DeleteSynchronizationBarrier(ctx: &mut Context, lpBarrier: u32) -> bool {
    if lpBarrier == 0 {
        return true;
    }
    let locks = |ctx: &Context| {
        ctx.memory
            .read::<u32>(lpBarrier.wrapping_add(BARRIER_LOCKS))
    };
    if locks(ctx) != 0 {
        crate::gil::wait_until(None, || (locks(ctx) == 0).then_some(()), || None);
    }
    true
}
