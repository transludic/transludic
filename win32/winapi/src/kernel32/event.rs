//! Kernel objects that can be waited for (threads, events, mutexes, semaphores) and the waits.
//! In parallel mode (the default on x86-64), waits synchronize via `kernel32::lock()` and
//! per-object / per-wait `WaitNotify` queues without holding `WINAPI_GIL`; in Turn mode,
//! threads take turns (`crate::gil`) and unsatisfied waits yield via `gil::wait_until`.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::{Context, interrupt::SAFEPOINT_REQUESTS};

use crate::{
    HANDLE, Ptr,
    kernel32::{last_error, lock, set_last_error},
};

/// Per-object / per-WFMO-waiter notification primitive (Tier 1B, issue 2978).
///
/// Replaces global `SIGNALS` Condvar broadcasts for parallel single-object and multi-object waits:
/// Linux uses `SYS_futex(FUTEX_WAIT_PRIVATE/FUTEX_WAKE_PRIVATE)`, macOS uses Darwin
/// `__ulock_wait`/`__ulock_wake`, Wasm uses `host::word_wait`/`word_wake`, and other native
/// targets use a `Mutex` + `Condvar` pair.
pub struct WaitNotify {
    seq: AtomicU32,
    waiters: AtomicU32,
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
    park: std::sync::Mutex<()>,
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
    cv: std::sync::Condvar,
}

impl WaitNotify {
    pub fn new() -> Self {
        Self {
            seq: AtomicU32::new(0),
            waiters: AtomicU32::new(0),
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
            park: std::sync::Mutex::new(()),
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
            cv: std::sync::Condvar::new(),
        }
    }

    #[inline]
    fn load_seq(&self) -> u32 {
        self.seq.load(Ordering::SeqCst)
    }

    #[inline]
    fn waiter_count(&self) -> u32 {
        self.waiters.load(Ordering::SeqCst)
    }

    /// Increment `seq` (under `kernel32::lock()`) and return a clone if any thread is currently
    /// parked on this `WaitNotify` so the caller can issue the OS wake after dropping the lock.
    #[inline]
    fn bump_if_waiting(self: &Arc<Self>) -> Option<Arc<Self>> {
        self.seq.fetch_add(1, Ordering::SeqCst);
        (self.waiters.load(Ordering::SeqCst) != 0).then(|| Arc::clone(self))
    }

    #[inline]
    pub(crate) fn wake_one_raw(&self) {
        self.wake_raw(1);
    }

    #[inline]
    pub(crate) fn wake_all_raw(&self) {
        self.wake_raw(u32::MAX);
    }

    fn wake_raw(&self, count: u32) {
        if count == 0 {
            return;
        }
        #[cfg(target_os = "linux")]
        {
            let n = count.min(i32::MAX as u32) as i32;
            unsafe {
                // FUTEX_WAKE | FUTEX_PRIVATE_FLAG (129)
                libc::syscall(libc::SYS_futex, self.seq.as_ptr(), 129, n);
            }
        }
        #[cfg(target_os = "macos")]
        {
            use std::ffi::c_void;
            const UL_COMPARE_AND_WAIT: u32 = 1;
            const ULF_WAKE_ALL: u32 = 0x0000_0100;
            const ULF_NO_ERRNO: u32 = 0x0100_0000;
            unsafe extern "C" {
                fn __ulock_wake(operation: u32, addr: *mut c_void, wake_value: u64) -> i32;
            }
            let op = if count == 1 {
                UL_COMPARE_AND_WAIT | ULF_NO_ERRNO
            } else {
                UL_COMPARE_AND_WAIT | ULF_WAKE_ALL | ULF_NO_ERRNO
            };
            unsafe {
                while __ulock_wake(op, self.seq.as_ptr().cast::<c_void>(), 0) == -libc::EINTR {}
            }
        }
        #[cfg(target_family = "wasm")]
        {
            host::word_wake(&self.seq, count);
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
        {
            let _guard = self.park.lock().unwrap_or_else(|e| e.into_inner());
            if count == 1 {
                self.cv.notify_one();
            } else {
                self.cv.notify_all();
            }
        }
    }

    fn wait(&self, expected: u32, timeout_ms: Option<u32>) {
        if self.seq.load(Ordering::Acquire) != expected {
            return;
        }
        #[cfg(target_os = "linux")]
        {
            let ts = timeout_ms.map(|ms| libc::timespec {
                tv_sec: (ms / 1000) as libc::time_t,
                tv_nsec: ((ms % 1000) as libc::c_long) * 1_000_000,
            });
            let ts_ptr = ts
                .as_ref()
                .map_or(std::ptr::null(), |t| t as *const libc::timespec);
            unsafe {
                // FUTEX_WAIT | FUTEX_PRIVATE_FLAG (128)
                libc::syscall(libc::SYS_futex, self.seq.as_ptr(), 128, expected, ts_ptr);
            }
        }
        #[cfg(target_os = "macos")]
        {
            use std::ffi::c_void;
            const UL_COMPARE_AND_WAIT: u32 = 1;
            const ULF_NO_ERRNO: u32 = 0x0100_0000;
            unsafe extern "C" {
                fn __ulock_wait(operation: u32, addr: *mut c_void, value: u64, timeout: u32)
                -> i32;
            }
            let timeout_us = match timeout_ms {
                None => 0,
                Some(ms) => ms.min(u32::MAX / 1000).saturating_mul(1000).max(1),
            };
            unsafe {
                let _ = __ulock_wait(
                    UL_COMPARE_AND_WAIT | ULF_NO_ERRNO,
                    self.seq.as_ptr().cast::<c_void>(),
                    u64::from(expected),
                    timeout_us,
                );
            }
        }
        #[cfg(target_family = "wasm")]
        {
            let ns = timeout_ms.map_or(10_000_000i64, |ms| i64::from(ms).saturating_mul(1_000_000));
            host::word_wait(&self.seq, expected, ns);
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
        {
            let guard = self.park.lock().unwrap_or_else(|e| e.into_inner());
            if self.seq.load(Ordering::Acquire) == expected {
                match timeout_ms {
                    None => drop(self.cv.wait(guard).unwrap_or_else(|e| e.into_inner())),
                    Some(ms) => drop(
                        self.cv
                            .wait_timeout(guard, std::time::Duration::from_millis(u64::from(ms)))
                            .unwrap_or_else(|e| e.into_inner()),
                    ),
                }
            }
        }
    }
}

/// Per-object wait queue attachment: direct `notify` for single-object waits plus any active
/// multi-object (`WaitForMultipleObjects`) waiters currently observing this object.
struct WaitSlot {
    notify: Arc<WaitNotify>,
    multi: Vec<Arc<WaitNotify>>,
}

impl WaitSlot {
    fn new() -> Self {
        Self {
            notify: Arc::new(WaitNotify::new()),
            multi: Vec::new(),
        }
    }

    fn prepare_wake(&self, count: u32) -> WakePlan {
        let single = self.notify.bump_if_waiting().map(|n| (n, count));
        let mut multi = Vec::new();
        if !self.multi.is_empty() {
            multi.reserve(self.multi.len());
            for m in &self.multi {
                if let Some(n) = m.bump_if_waiting() {
                    multi.push(n);
                }
            }
        }
        WakePlan { single, multi }
    }
}

#[derive(Default)]
struct WakePlan {
    single: Option<(Arc<WaitNotify>, u32)>,
    multi: Vec<Arc<WaitNotify>>,
}

impl WakePlan {
    fn fire(self) {
        if let Some((n, count)) = self.single {
            n.wake_raw(count);
        }
        for n in self.multi {
            n.wake_all_raw();
        }
    }
}

/// Signal the legacy global `SIGNALS` Condvar only when Turn mode, deterministic mode, or a
/// thread currently blocked inside `gil::wait_until` needs it.
#[inline]
fn maybe_gil_signal() {
    if !crate::gil::parallel() || crate::gil::deterministic() || crate::gil::has_signal_waiters() {
        crate::gil::signal();
    }
}

/// Wake every active parallel wait of thread `tid` (`QueueUserAPC`, `TerminateThread`,
/// `ResumeThread`), including nested waits inside timer/sound callbacks (H28).
pub(super) fn wake_thread_locked(k: &mut super::State, tid: u32) -> Vec<Arc<WaitNotify>> {
    k.parked_waiters
        .iter()
        .filter(|(t, _, _)| *t == tid)
        .filter_map(|(_, notify, _)| notify.bump_if_waiting())
        .collect()
}

/// Wake thread `tid` if parked in a parallel wait (acquires `kernel32::STATE` rank 40 briefly).
pub(crate) fn wake_thread(tid: u32) {
    let wakes = {
        let mut k = lock();
        wake_thread_locked(&mut k, tid)
    };
    for n in wakes {
        n.wake_all_raw();
    }
}

/// Number of threads currently registered in `kernel32::State::parked_waiters`.
/// Lets external timer publishers (`winmm::time::publish`) skip acquiring `kernel32::lock()`
/// when no parallel waiter is parked (including standalone unit tests that never initialize
/// `kernel32::State`).
pub(super) static PARKED_WAITERS_COUNT: AtomicU32 = AtomicU32::new(0);

#[cfg(any(test, feature = "test-util"))]
pub(super) static TEST_AFTER_WAIT_HOOK: std::sync::Mutex<Option<Box<dyn FnMut(u32) + Send>>> =
    std::sync::Mutex::new(None);

#[cfg(any(test, feature = "test-util"))]
pub fn set_after_wait_hook(hook: Option<Box<dyn FnMut(u32) + Send>>) {
    *TEST_AFTER_WAIT_HOOK.lock().unwrap() = hook;
}

#[cfg(any(test, feature = "test-util"))]
pub fn parked_waiters_count() -> u32 {
    PARKED_WAITERS_COUNT.load(Ordering::SeqCst)
}

/// Wake every thread currently parked in a parallel wait that runs timers (skipping waiters inside
/// a critical section or timer callback) so each recomputes its external timer deadline when an
/// earlier winmm timer is published while wait threads are blocked (H31, H83). Must be called with
/// `winmm::STATE` dropped to preserve lock ordering.
pub fn wake_timer_waiters() {
    std::sync::atomic::fence(Ordering::SeqCst);
    // Waits made with the winapi lock held (gil::wait_until) sleep on the global signal.
    if crate::gil::has_signal_waiters() {
        crate::gil::signal();
    }
    if PARKED_WAITERS_COUNT.load(Ordering::SeqCst) == 0 {
        return;
    }
    let wakes = {
        let k = lock();
        let mut out: Vec<Arc<WaitNotify>> = Vec::new();
        for (_, notify, runs_timers) in &k.parked_waiters {
            if !*runs_timers {
                continue;
            }
            if out.iter().any(|seen| Arc::ptr_eq(seen, notify)) {
                continue;
            }
            notify.seq.fetch_add(1, Ordering::SeqCst);
            out.push(Arc::clone(notify));
        }
        out
    };
    for n in wakes {
        n.wake_all_raw();
    }
}

pub enum Object {
    Thread(Thread),
    Event(Event),
    Mutex(Mutex),
    Semaphore(Semaphore),
    Timer(Timer),
    File(SharedFile),
    FindHandle(crate::kernel32::FindHandle),
    FileMapping(crate::kernel32::FileMapping),
    /// An anonymous pipe's end (pipe.rs).
    Pipe(crate::kernel32::PipeEnd),
    /// A child process's process or thread handle (child.rs).
    Process(crate::kernel32::child::Process),
    /// A mailslot or a client of one (mailslot.rs).
    Mailslot(crate::kernel32::mailslot::MailslotEnd),
    /// A CreateToolhelp32Snapshot snapshot (toolhelp.rs).
    Snapshot(crate::kernel32::toolhelp::Snapshot),
    /// The NUL bit-bucket device (file.rs).
    Nul(u32),
    /// A socket on the host's network (ws2_32/net/sock.rs).
    #[cfg(all(unix, not(target_family = "wasm")))]
    Socket(crate::ws2_32::net::sock::SocketRef),
}

impl Object {
    /// Open handles to it (DuplicateHandle adds one, CloseHandle drops one); for objects
    /// handles don't count, None.
    pub(super) fn refs(&mut self) -> Option<&mut u32> {
        match self {
            Object::Thread(t) => Some(&mut t.refs),
            Object::Event(e) => Some(&mut e.refs),
            Object::Mutex(m) => Some(&mut m.refs),
            Object::Semaphore(s) => Some(&mut s.refs),
            Object::Timer(t) => Some(&mut t.refs),
            Object::FileMapping(m) => Some(&mut m.refs),
            Object::Pipe(p) => Some(&mut p.refs),
            Object::Process(p) => Some(&mut p.refs),
            Object::Mailslot(m) => Some(&mut m.refs),
            Object::Nul(r) => Some(r),
            #[cfg(all(unix, not(target_family = "wasm")))]
            Object::Socket(s) => Some(&mut s.refs),
            _ => None,
        }
    }

    fn wait_slot(&mut self) -> Option<&mut WaitSlot> {
        match self {
            Object::Thread(t) => Some(&mut t.wait),
            Object::Event(e) => Some(&mut e.wait),
            Object::Mutex(m) => Some(&mut m.wait),
            Object::Semaphore(s) => Some(&mut s.wait),
            Object::Timer(t) => Some(&mut t.wait),
            _ => None,
        }
    }

    /// A running thread: its creator's handle, and its own until it ends.
    pub fn thread(id: u32, suspended: bool) -> Self {
        Self::thread_counted(id, SuspendCount::new(suspended as u32))
    }

    /// A running thread with this suspend count, a clone of which the thread binds as its own
    /// (thread.rs `bind_own_suspend`).
    pub fn thread_counted(id: u32, suspend: SuspendCount) -> Self {
        if suspend.get() > 0 {
            SUSPENDED_THREADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Object::Thread(Thread {
            id,
            exit_code: None,
            suspend,
            raised: false,
            refs: 2,
            wait: WaitSlot::new(),
        })
    }
}

pub struct Thread {
    pub id: u32,
    /// Set when it ends: signalled.
    pub exit_code: Option<u32>,
    /// ResumeThread count (CREATE_SUSPENDED); it starts running at 0.
    pub suspend: SuspendCount,
    /// This thread is counted in SAFEPOINT_REQUESTS (`Thread::suspend_more`).
    raised: bool,
    refs: u32,
    wait: WaitSlot,
}

/// Threads whose suspend count is above 0, however they came to be. While it is 0, the common
/// case, `self_suspended` and `suspended_threads` need no look at any thread's count.
/// SAFEPOINT_REQUESTS, which every translated loop head tests, counts fewer (`Thread::raise`).
pub(super) static SUSPENDED_THREADS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);

/// The suspend count's changes, all made under the kernel32 lock.
// Wine: server/thread.c suspend_thread, resume_thread: one count per thread. A thread that isn't
// suspended yet is stopped with a signal (stop_thread), the caller itself too; one suspended
// already isn't signalled again. Here the caller needs no such request: it waits in the call.
impl Thread {
    /// SuspendThread: the previous count, or None at the limit (Wine: suspend_thread,
    /// STATUS_SUSPEND_COUNT_EXCEEDED).
    ///
    /// Only a thread that another one suspends has to be stopped where it runs, so only that
    /// raises SAFEPOINT_REQUESTS. A thread that suspends itself (`own`) waits inside
    /// SuspendThread, and one created suspended before its first instruction: each looks at its
    /// own count there and runs no guest code before it is 0, whoever else suspends it
    /// meanwhile (issue 3025: CRI's ADX thread in Crysis sleeps in its own SuspendThread, and
    /// every loop head of every other thread took the slow path for that).
    pub(super) fn suspend_more(&mut self, own: bool) -> Option<u32> {
        let prev = self.suspend.get();
        if prev >= super::child::MAXIMUM_SUSPEND_COUNT {
            return None;
        }
        self.suspend.set(prev.saturating_add(1));
        if prev == 0 {
            SUSPENDED_THREADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if !own {
                self.raise();
            }
        }
        Some(prev)
    }

    /// ResumeThread: the previous count (0 stays 0).
    pub(super) fn resume(&mut self) -> u32 {
        let prev = self.suspend.get();
        if prev == 1 {
            self.unsuspend();
        } else {
            self.suspend.set(prev.saturating_sub(1));
        }
        prev
    }

    /// The count goes to 0 at once (a terminated thread, one whose object goes).
    pub(super) fn unsuspend(&mut self) {
        if self.suspend.get() > 0 {
            self.suspend.set(0);
            SUSPENDED_THREADS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
        self.lower();
    }

    /// Suspended, but it may be running guest code: the loop heads look (gil::safepoint). When
    /// threads take turns no loop head has anything to do (gil::install sets no hook): a
    /// suspended thread stops where it takes the turn back.
    pub(super) fn raise(&mut self) {
        if crate::gil::parallel() && !std::mem::replace(&mut self.raised, true) {
            SAFEPOINT_REQUESTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// It isn't suspended any more, or runs no more guest code (it ended).
    fn lower(&mut self) {
        if std::mem::replace(&mut self.raised, false) {
            SAFEPOINT_REQUESTS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// The last handle to a thread that ended with its count above 0 (the test bots' turns let a
/// suspended thread run on), or one the host couldn't start: it leaves nothing in the counts.
impl Drop for Thread {
    fn drop(&mut self) {
        self.unsuspend();
    }
}

/// A thread's suspend count (SuspendThread/ResumeThread), which the thread itself reads without
/// the kernel32 lock. Its own clone (thread.rs `self_suspended`) is all it checks at each winapi
/// entry while some thread is suspended, and at each translated loop head while another thread
/// suspended one. (Scanning every kernel32 object there under the lock cost Crysis 12% of its
/// main thread: issue 2199.) It changes only under the kernel32 lock. One count per thread, as
/// Wine's server keeps `thread->suspend` and stops only that thread (server/thread.c
/// suspend_thread/resume_thread, 929-950).
#[derive(Clone, Default)]
pub struct SuspendCount(std::sync::Arc<std::sync::atomic::AtomicU32>);

impl SuspendCount {
    pub fn new(n: u32) -> Self {
        Self(std::sync::Arc::new(std::sync::atomic::AtomicU32::new(n)))
    }

    #[inline]
    pub fn get(&self) -> u32 {
        self.0.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn set(&self, n: u32) {
        self.0.store(n, std::sync::atomic::Ordering::Release);
    }
}

pub struct Event {
    manual_reset: bool,
    signaled: bool,
    refs: u32,
    /// Threads blocked in a wait for any of some objects, this one among them, in the order
    /// they blocked: SetEvent of an auto-reset event hands its signal to the first of them.
    waiters: Vec<u32>,
    /// Threads an auto-reset event's signal was handed to, which their wait claims: the event
    /// itself stays unsignaled, so a second SetEvent before they run sets it again. Also the
    /// threads a PulseEvent released (Event::pulse).
    granted: Vec<u32>,
    /// Those of `granted` whose grant came from a PulseEvent: one left unclaimed isn't handed
    /// back, since after a pulse nothing stays signalled (EventWaiter's drop).
    pulsed: Vec<u32>,
    /// PulseEvents so far: a wait for all of some objects isn't registered as a waiter, and
    /// says (faked!) when one of its events was pulsed meanwhile.
    pulses: u32,
    wait: WaitSlot,
}

/// The threads holding a signal an auto-reset event handed them (Event::granted) that their
/// wait hasn't claimed yet: a wait is satisfied once, so such a thread gets no second one from
/// another event it waits for (Wine's server satisfies a wait and takes the thread off every
/// object's queue at once: server/thread.c wake_thread, end_wait).
static GRANTED: std::sync::Mutex<std::collections::BTreeSet<u32>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

fn granted_threads() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<u32>> {
    GRANTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Thread `tid` was terminated mid-wait: it waits no more, and a signal an auto-reset event
/// already handed it is gone with it. A grant is a satisfied wait: SetEvent consumed the signal
/// when it released the thread (Windows KeSetEvent; Wine: server/event.c set_event -> wake_up ->
/// wake_thread -> event_satisfied resets the event then), so terminating the thread afterwards
/// doesn't give it back: the other waiters stay blocked and the event unsignaled.
pub(super) fn thread_terminated(tid: u32) {
    let wakes = {
        let mut k = lock();
        for (_, o) in k.objects.iter_mut() {
            if let Object::Event(e) = o {
                e.waiters.retain(|&t| t != tid);
                e.take_grant(tid);
            }
        }
        wake_thread_locked(&mut k, tid)
    };
    for n in wakes {
        n.wake_all_raw();
    }
    crate::gil::signal();
}

/// The threads with a suspend count above 0 (SuspendThread): Event::set passes over them.
pub(super) fn suspended_threads(k: &super::State) -> Vec<u32> {
    if SUSPENDED_THREADS.load(std::sync::atomic::Ordering::Relaxed) == 0 {
        return Vec::new();
    }
    k.objects
        .iter()
        .filter_map(|(_, o)| match o {
            Object::Thread(t) if t.suspend.get() > 0 => Some(t.id),
            _ => None,
        })
        .collect()
}

impl Event {
    /// SetEvent: an auto-reset event with a blocked waiter releases it and stays unsignaled (as
    /// Wine's server: set_event wakes the waiters, and satisfying the first one's wait resets
    /// the event); otherwise it is signalled. Waiters passed over: one already released by
    /// another event (GRANTED) and a suspended one (`suspended`), which stay registered and
    /// check again when they run; a thread that ended mid-wait is dropped.
    // Wine: server/event.c set_event / event_satisfied, server/thread.c wake_up, check_wait
    // (a suspended thread's wait isn't satisfied: "if (is_thread_suspended( thread )) return -1")
    fn set(&mut self, suspended: &[u32]) {
        if !self.manual_reset && !self.signaled {
            self.waiters.retain(|&t| !super::thread::has_ended(t));
            let mut granted = granted_threads();
            let next = self
                .waiters
                .iter()
                .position(|t| !granted.contains(t) && !suspended.contains(t));
            if let Some(i) = next {
                let tid = self.waiters.remove(i);
                granted.insert(tid);
                self.granted.push(tid);
                return;
            }
        }
        self.signaled = true;
    }

    /// PulseEvent: release the threads waiting on it now, all of them for a manual-reset event,
    /// the first for an auto-reset one, and leave it unsignaled; with no waiter it only ends up
    /// reset. Each released thread gets a grant its wait claims however late it runs (issue
    /// 1738: a waiter woken by a set-then-reset hadn't looked yet when the reset came). Waiters
    /// passed over are those Event::set passes over: one released by another event already
    /// (GRANTED) and a suspended one, which misses the pulse; a thread that ended is dropped.
    // Wine: server/event.c event_op PULSE_EVENT: set_event then reset_event; set_event ->
    // event_sync_signal -> wake_up(obj, !manual): every waiter for a manual-reset event, the
    // first for an auto-reset one (whose event_satisfied resets it); check_wait skips a suspended
    // thread ("if (is_thread_suspended( thread )) return -1").
    fn pulse(&mut self, suspended: &[u32]) {
        self.pulses = self.pulses.wrapping_add(1);
        self.waiters.retain(|&t| !super::thread::has_ended(t));
        let mut granted = granted_threads();
        let mut released = false;
        let manual = self.manual_reset;
        let (grants, pulsed) = (&mut self.granted, &mut self.pulsed);
        self.waiters.retain(|&tid| {
            if (released && !manual) || granted.contains(&tid) || suspended.contains(&tid) {
                return true;
            }
            released = true;
            granted.insert(tid);
            grants.push(tid);
            pulsed.push(tid);
            false
        });
        self.signaled = false;
    }

    /// Take back the signal this event handed thread `tid`, if any: Some(true) if a PulseEvent
    /// handed it.
    fn take_grant(&mut self, tid: u32) -> Option<bool> {
        let i = self.granted.iter().position(|&t| t == tid)?;
        self.granted.remove(i);
        granted_threads().remove(&tid);
        let pulsed = self.pulsed.iter().position(|&t| t == tid);
        if let Some(j) = pulsed {
            self.pulsed.remove(j);
        }
        Some(pulsed.is_some())
    }
}

pub struct Mutex {
    /// Owning thread id, 0 if free; acquisitions by the owner.
    owner: u32,
    count: u32,
    refs: u32,
    /// Its owner ended without releasing it: the next wait to take it says so,
    /// WAIT_ABANDONED_0 + its index for a wait on any, exactly WAIT_ABANDONED_0 for a wait on
    /// all (Wine: server/mutex.c, server/thread.c end_wait; issue 1080).
    abandoned: bool,
    wait: WaitSlot,
}

pub struct Semaphore {
    count: u32,
    max: u32,
    refs: u32,
    wait: WaitSlot,
}

/// A waitable timer (CreateWaitableTimer): signalled from its due time (host ms) on; a periodic
/// one is due again every `period` ms (id Tech 4's async thread waits on a 16 ms one).
pub struct Timer {
    manual_reset: bool,
    signaled: bool,
    due: Option<u32>,
    period: u32,
    refs: u32,
    wait: WaitSlot,
}

impl Timer {
    /// Signal it if its due time has come (and schedule the next period).
    fn check(&mut self, now: u32) {
        if let Some(due) = self.due
            && now.wrapping_sub(due) as i32 >= 0
        {
            self.signaled = true;
            self.due = if self.period == 0 {
                None
            } else {
                // Periods missed while nobody waited don't queue up.
                let late = now.wrapping_sub(due) / self.period;
                Some(due.wrapping_add((late + 1) * self.period))
            };
        }
    }
}

/// Another reference to the object kept under `key` (a wait's or a thread's own, not a
/// handle): it lives until `release`.
pub fn add_ref(key: HANDLE) {
    if let Some(refs) = lock().objects.object_mut(key).and_then(Object::refs) {
        *refs += 1;
    }
}

/// Drop a reference `add_ref` or a wait took on the object kept under `key`.
pub(super) fn release(key: HANDLE) {
    drop_reference(lock(), key, &mut None);
}

/// An open file, shared so I/O runs outside `kernel32::STATE` (rank 40) and `WINAPI_GIL` (rank 20)
/// under its own ranked lock (`lock_audit::FILE = 45`).
#[derive(Clone)]
pub struct SharedFile(Arc<std::sync::Mutex<host::fs::File>>);

/// Guard holding a `SharedFile` mutex audited at `lock_audit::FILE` (rank 45).
pub struct SharedFileGuard<'a> {
    guard: std::sync::MutexGuard<'a, host::fs::File>,
    _audit: crate::gil::lock_audit::Guard,
}

impl std::ops::Deref for SharedFileGuard<'_> {
    type Target = host::fs::File;
    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl std::ops::DerefMut for SharedFileGuard<'_> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.guard
    }
}

impl From<host::fs::File> for SharedFile {
    fn from(file: host::fs::File) -> Self {
        SharedFile(Arc::new(std::sync::Mutex::new(file)))
    }
}

impl SharedFile {
    /// Lock the underlying host file at `lock_audit::FILE` (rank 45).
    pub fn get(&self) -> SharedFileGuard<'_> {
        let _audit = crate::gil::lock_audit::push(crate::gil::lock_audit::FILE, "SharedFile");
        let guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        SharedFileGuard { guard, _audit }
    }

    /// The whole seek-to-end and restore must be atomic with respect to parallel I/O.
    pub(super) fn size(&self) -> u64 {
        use std::io::{Seek, SeekFrom};
        let mut file = self.get();
        let pos = file.stream_position().unwrap_or(0);
        let len = file.seek(SeekFrom::End(0)).unwrap_or(0);
        let _ = file.seek(SeekFrom::Start(pos));
        len
    }

    pub fn set_len(&mut self, len: u64) -> std::io::Result<()> {
        self.get().set_len(len)
    }
}

impl std::io::Read for SharedFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.get().read(buf)
    }
}

impl std::io::Write for SharedFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.get().write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.get().flush()
    }
}

impl std::io::Seek for SharedFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.get().seek(pos)
    }
}

/// CloseHandle: drop the object with its last handle (a running thread keeps its own).
pub fn close(handle: HANDLE) -> bool {
    close_deferred(handle, &mut None)
}

/// Detach a last file reference for `CloseHandle`. The caller finishes removing the handle's
/// metadata before dropping the host file outside `kernel32::STATE` and `WINAPI_GIL`.
pub(super) fn close_deferred(handle: HANDLE, deferred: &mut Option<Object>) -> bool {
    close_deferred_with(lock(), handle, deferred)
}

/// Like `close_deferred`, reusing an already-held `kernel32::State` lock (e.g. from `lock_io`)
/// so no concurrent `DuplicateHandle` can interleave between the look at the object's handles and
/// its removal
/// (H29).
pub(super) fn close_deferred_with(
    mut k: super::Lock,
    handle: HANDLE,
    deferred: &mut Option<Object>,
) -> bool {
    // The handle value goes; its object loses a reference.
    match k.objects.close_value(handle) {
        Some(key) => drop_reference(k, key, deferred),
        None => false,
    }
}

/// One reference to the object under `handle` (its key) is gone; the object goes with the last.
/// Objects without a count live as long as a handle to them is open.
fn drop_reference(mut k: super::Lock, handle: HANDLE, deferred: &mut Option<Object>) -> bool {
    match k.objects.object_mut(handle) {
        None => false,
        Some(obj) => {
            match obj.refs() {
                Some(refs) => {
                    *refs = refs.saturating_sub(1);
                    if *refs > 0 {
                        return true;
                    }
                }
                None => {
                    if k.objects.has_handle(handle, None) {
                        return true;
                    }
                }
            }
            #[cfg(all(unix, not(target_family = "wasm")))]
            let mut closed_socket = None;
            let (shared, released_file) = match k.objects.remove(handle) {
                #[cfg(all(unix, not(target_family = "wasm")))]
                Some(Object::Socket(s)) => {
                    closed_socket = Some(s.sock);
                    (None, None)
                }
                Some(Object::FileMapping(m)) => {
                    super::k32file3::mapping_closed(handle.to_raw());
                    let (file, shared) = (m.file(), m.shared_memory());
                    let released =
                        super::vista::release_mapped_file(&mut k.objects, file).map(|(h, obj)| {
                            *deferred = Some(obj);
                            h
                        });
                    (shared, released)
                }
                // A file a mapping was made of stays open for the mapping (issue 1084).
                Some(file @ Object::File(_)) => {
                    *deferred = super::vista::keep_mapped_file(&mut k.objects, handle, file);
                    (None, None)
                }
                // A grant it holds goes with it: its thread is released by other events again
                // (Wine: a wait holds its objects, end_wait releases them, so a satisfied wait
                // never outlives its event).
                Some(Object::Event(e)) => {
                    let mut granted = granted_threads();
                    for tid in &e.granted {
                        granted.remove(tid);
                    }
                    (None, None)
                }
                _ => (None, None),
            };
            // Its name goes with it (a later object of that name is a new one).
            k.names.retain(|_, h| *h != handle);
            drop(k);
            #[cfg(all(unix, not(target_family = "wasm")))]
            if let Some(sock) = closed_socket {
                crate::ws2_32::net::sock::teardown(&sock);
            }
            crate::kernel32::drop_file_locks(handle.to_raw());
            if let Some(kept) = released_file {
                super::file::finish_mapped_file_close(kept.to_raw());
            }
            if let Some(addr) = shared {
                crate::kernel32::shared_release(addr);
            }
            true
        }
    }
}

/// A new handle for a socket.
#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) fn add_socket(sock: Arc<crate::ws2_32::net::sock::Socket>) -> HANDLE {
    let entry = crate::ws2_32::net::sock::SocketRef { sock, refs: 1 };
    lock().objects.add(Object::Socket(entry))
}

/// The socket `h` names.
#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) fn socket_of(h: HANDLE) -> Option<Arc<crate::ws2_32::net::sock::Socket>> {
    match lock().objects.get(h) {
        Some(Object::Socket(s)) => Some(s.sock.clone()),
        _ => None,
    }
}

/// closesocket: close `h` if it is a socket's handle.
#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) fn close_socket(h: HANDLE) -> bool {
    let k = lock();
    if !matches!(k.objects.get(h), Some(Object::Socket(_))) {
        return false;
    }
    let closed = close_deferred_with(k, h, &mut None);
    if closed {
        // As CloseHandle does: the next handle of this value starts with no flags.
        super::handleinfo::forget_flags(h.to_raw() & !3);
    }
    closed
}

/// Every socket's own handle.
#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) fn socket_handles() -> Vec<HANDLE> {
    lock()
        .objects
        .iter()
        .filter(|(_, o)| matches!(o, Object::Socket(_)))
        .map(|(h, _)| h)
        .collect()
}

/// HANDLE_FLAG_INHERIT of a handle just made.
#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) fn handle_inherits(raw: u32, inherit: bool) {
    super::handleinfo::set_flags(raw, u32::from(inherit));
}

const WAIT_OBJECT_0: u32 = 0;
pub(crate) const WAIT_TIMEOUT: u32 = 0x102;
pub(crate) const WAIT_FAILED: u32 = 0xffff_ffff;
const INFINITE: u32 = u32::MAX;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_TOO_MANY_POSTS: u32 = 298;
const ERROR_NOT_OWNER: u32 = 288;
const WAIT_ABANDONED_0: u32 = 0x80;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// Take the signal `e` handed thread `tid`.
fn try_claim_granted(e: &mut Event, tid: u32) {
    e.take_grant(tid);
}

/// Whether `obj` is signalled for thread `tid`, and if `claim`, take it (reset an auto-reset
/// event, own a mutex, take a semaphore count). None: not waitable.
fn try_claim(obj: &mut Object, tid: u32, claim: bool) -> Option<bool> {
    Some(match obj {
        Object::Thread(t) => t.exit_code.is_some(),
        // A child process (or its thread): signalled once it has exited.
        Object::Process(p) => p.exit_code().is_some(),
        Object::Event(e) => {
            // The signal a SetEvent or PulseEvent handed this thread (Event::set, Event::pulse).
            if e.granted.contains(&tid) {
                if claim {
                    e.take_grant(tid);
                }
                return Some(true);
            }
            let s = e.signaled;
            if s && claim && !e.manual_reset {
                e.signaled = false;
            }
            s
        }
        Object::Mutex(m) => {
            let s = m.owner == 0 || m.owner == tid;
            if s && claim {
                m.owner = tid;
                m.count += 1;
                crate::kernel32::lock_taken();
            }
            s
        }
        Object::Semaphore(sem) => {
            let s = sem.count > 0;
            if s && claim {
                sem.count -= 1;
            }
            s
        }
        Object::Timer(t) => {
            t.check(host::host().time());
            let s = t.signaled;
            if s && claim && !t.manual_reset {
                t.signaled = false;
            }
            s
        }
        _ => return None,
    })
}

/// What a wait sees of `handle`: whether it is signalled for thread `tid` and, if `claim` took
/// it, whether it was an abandoned mutex. None: nothing that can be waited on. A standard stream
/// has no object and counts as signalled (Wine: kernel32 tests sync.c 1431-1437 takes either).
fn poll(k: &mut super::State, handle: HANDLE, tid: u32, claim: bool) -> Option<(bool, bool)> {
    let Some(obj) = k.objects.object_mut(handle) else {
        return super::file::is_standard_stream(handle.to_raw()).then_some((true, false));
    };
    let signalled = try_claim(obj, tid, claim)?;
    let abandoned = signalled && claim && take_abandoned(obj);
    Some((signalled, abandoned))
}

/// After a claim of `obj`: whether it was a mutex its owner abandoned (cleared: only the first
/// wait to take it is told).
fn take_abandoned(obj: &mut Object) -> bool {
    match obj {
        Object::Mutex(m) => std::mem::take(&mut m.abandoned),
        _ => false,
    }
}

/// A wait as ntdll makes it (NtWaitForSingleObject, NtWaitForMultipleObjects): the NTSTATUS,
/// the last error left as it was. `timeout` is the guest's LARGE_INTEGER, NULL for no limit.
/// The statuses of a satisfied, timed out or APC-ended wait are the WAIT_* values.
pub(crate) fn nt_wait(
    ctx: &mut Context,
    handles: &[HANDLE],
    all: bool,
    alertable: bool,
    timeout: u32,
) -> u32 {
    const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
    const STATUS_ACCESS_DENIED: u32 = 0xc000_0022;
    const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
    let ms = if timeout == 0 {
        INFINITE
    } else {
        let Some(t) = crate::guest::bytes(&ctx.memory, timeout, 8)
            .and_then(|b| b.try_into().ok())
            .map(i64::from_le_bytes)
        else {
            return STATUS_ACCESS_VIOLATION;
        };
        nt_timeout_ms(t, crate::kernel32::file_time_now())
    };
    crate::ddraw::flush_held_presents(&mut ctx.memory, false); // (a held primary write shows)
    let before = crate::last_error::read_last_error(ctx);
    let r = wait_handles_ex(ctx, handles, all, ms, alertable);
    if r != WAIT_FAILED {
        return r;
    }
    let error = last_error();
    set_last_error(before);
    if error == ERROR_ACCESS_DENIED {
        STATUS_ACCESS_DENIED
    } else {
        STATUS_INVALID_HANDLE
    }
}

/// An NT Timeout in milliseconds, rounded up: negative is from now, else the system time `now`
/// is measured by, both in 100 ns units (ZwWaitForSingleObject page). Never INFINITE, and
/// no more than the wait's 32-bit clock holds (24 days).
fn nt_timeout_ms(timeout: i64, now: u64) -> u32 {
    let units = match u64::try_from(timeout) {
        Ok(at) => at.saturating_sub(now),
        Err(_) => timeout.unsigned_abs(),
    };
    u32::try_from(units.div_ceil(10_000))
        .unwrap_or(u32::MAX)
        .min(i32::MAX as u32)
}

/// The deadline for a wait of `ms` (None: infinite).
fn deadline(ms: u32) -> Option<u32> {
    (ms != INFINITE).then(|| host::host().time().wrapping_add(ms))
}

/// Wait for any (or `all`) of `handles`: WAIT_OBJECT_0 + index, WAIT_TIMEOUT, or WAIT_FAILED.
/// While waiting, due timer callbacks run (as in Sleep: their own thread would run them),
/// unless this thread holds a lock: the callback's own thread would wait for it, but here it
/// would enter it recursively (see winmm's on_interrupt).
pub fn wait_handles(ctx: &mut Context, handles: &[HANDLE], all: bool, ms: u32) -> u32 {
    wait_handles_ex(ctx, handles, all, ms, false)
}

/// Check if `handles` can immediately satisfy a wait for `tid` (under an already-held
/// `kernel32::State` lock), claiming on success. Returns `Some(Ok(code))`, `Some(Err(bad_handle))`,
/// or `None` when the wait is not yet satisfied.
fn check_and_claim(
    k: &mut super::State,
    handles: &[HANDLE],
    all: bool,
    tid: u32,
    alertable: bool,
) -> Option<Result<u32, HANDLE>> {
    if all {
        let mut ready = true;
        for &h in handles {
            match poll(k, h, tid, false) {
                None => return Some(Err(h)),
                Some((signalled, _)) => ready &= signalled,
            }
        }
        if !ready {
            return (alertable && crate::kernel32::apc_pending(tid))
                .then_some(Ok(crate::kernel32::WAIT_IO_COMPLETION));
        }
        let mut abandoned = false;
        for &h in handles {
            abandoned |= poll(k, h, tid, true).is_some_and(|(_, a)| a);
        }
        return Some(Ok(if abandoned {
            WAIT_ABANDONED_0
        } else {
            WAIT_OBJECT_0
        }));
    }
    // A signal an event handed this wait satisfied it already: that event is the one it returns,
    // whatever comes before it in the list.
    for (i, &h) in handles.iter().enumerate() {
        if let Some(Object::Event(e)) = k.objects.object_mut(h)
            && e.granted.contains(&tid)
        {
            try_claim_granted(e, tid);
            return Some(Ok(WAIT_OBJECT_0.wrapping_add(i as u32)));
        }
    }
    for (i, &h) in (0u32..).zip(handles) {
        match poll(k, h, tid, true) {
            None => return Some(Err(h)),
            Some((true, true)) => return Some(Ok(WAIT_ABANDONED_0.wrapping_add(i))),
            Some((true, false)) => return Some(Ok(WAIT_OBJECT_0.wrapping_add(i))),
            Some((false, _)) => {}
        }
    }
    if alertable && crate::kernel32::apc_pending(tid) {
        return Some(Ok(crate::kernel32::WAIT_IO_COMPLETION));
    }
    None
}

/// Refcount guard for a single waited handle (avoids heap `Vec` in `WaitForSingleObject`).
struct SingleWaitRef(Option<HANDLE>);

impl Drop for SingleWaitRef {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            release(h);
        }
    }
}

/// RAII cleanup for a parallel per-object / per-WFMO wait so both normal return and
/// `TerminateThread` unwinding remove every waiter registration cleanly.
struct ParallelWaitGuard<'a> {
    tid: u32,
    notify: Arc<WaitNotify>,
    multi_handles: &'a [HANDLE],
    event_waiter: EventWaiter<'a>,
    single_ref: SingleWaitRef,
    multi_refs: Option<WaitRefs>,
}

impl Drop for ParallelWaitGuard<'_> {
    fn drop(&mut self) {
        self.notify.waiters.fetch_sub(1, Ordering::SeqCst);
        {
            let mut k = lock();
            if let Some(i) = k
                .parked_waiters
                .iter()
                .rposition(|(t, n, _)| *t == self.tid && Arc::ptr_eq(n, &self.notify))
            {
                k.parked_waiters.remove(i);
                PARKED_WAITERS_COUNT.fetch_sub(1, Ordering::SeqCst);
            }
            for &h in self.multi_handles {
                if let Some(slot) = k.objects.object_mut(h).and_then(Object::wait_slot) {
                    if let Some(i) = slot.multi.iter().position(|n| Arc::ptr_eq(n, &self.notify)) {
                        slot.multi.remove(i);
                    }
                }
            }
        }
        // Explicitly drop EventWaiter before releasing object references (same order as WaitRegistration).
        self.event_waiter.end(false);
        self.single_ref = SingleWaitRef(None);
        self.multi_refs = None;
    }
}

/// Parallel `nolock` wait path (Tier 1B): never acquires `WINAPI_GIL` or global `SIGNALS`.
/// Fast path checks and claims under one `kernel32::lock()` with zero heap allocations.
/// Blocking path sleeps on the object's own `WaitNotify` (single-object) or the thread's reusable
/// `WaitNotify` registered on each handle's `WaitSlot::multi` (WFMO).
fn wait_handles_parallel(
    ctx: &mut Context,
    handles: &[HANDLE],
    all: bool,
    ms: u32,
    alertable: bool,
    keyed: bool,
) -> u32 {
    runtime::tsc_resync();
    let tid = ctx.thread_id;
    let (mut buf, mut spill) = ([HANDLE::null(); 64], Vec::new());

    // Fast path + blocking registration in a single hold of `kernel32::lock()`.
    let mut k = lock();
    let handles: &[HANDLE] = if keyed {
        handles
    } else {
        let keys = key_room(handles.len(), &mut buf, &mut spill);
        if !keys_into(&k, handles, keys) {
            drop(k);
            set_last_error(ERROR_ACCESS_DENIED);
            return WAIT_FAILED;
        }
        keys
    };
    // A wait for any of several looks at all of them before it takes one's signal: a bad handle
    // fails it, wherever it stands (Wine: kernel32 tests sync.c 1536-1544). The first look is
    // enough: the wait holds its objects from then on.
    let bad = if all || handles.len() < 2 {
        None
    } else {
        handles
            .iter()
            .find(|&&h| poll(&mut k, h, tid, false).is_none())
    };
    let first = match bad {
        Some(&h) => Some(Err(h)),
        None => check_and_claim(&mut k, handles, all, tid, alertable),
    };
    if let Some(res) = first {
        drop(k);
        crate::idle::note_wait(tid, false);
        return match res {
            Ok(crate::kernel32::WAIT_IO_COMPLETION) if alertable => {
                crate::kernel32::run_apcs(ctx);
                crate::kernel32::WAIT_IO_COMPLETION
            }
            Ok(r) => r,
            Err(h) => {
                log::warn!("wait: {h:?} is not a waitable object");
                set_last_error(ERROR_INVALID_HANDLE);
                WAIT_FAILED
            }
        };
    }
    if ms == 0 {
        drop(k);
        crate::idle::note_wait(tid, true);
        return WAIT_TIMEOUT;
    }

    // Must block: take references and register waiter before releasing `kernel32::lock()`.
    let (single_ref, multi_refs) = if handles.len() == 1 {
        let own = handles[0];
        let held = match k.objects.object_mut(own).and_then(Object::refs) {
            Some(refs) => {
                *refs = refs.saturating_add(1);
                Some(own)
            }
            None => None,
        };
        (SingleWaitRef(held), None)
    } else {
        let mut own = Vec::with_capacity(handles.len());
        for &h in handles {
            if let Some(refs) = k.objects.object_mut(h).and_then(Object::refs) {
                *refs = refs.saturating_add(1);
                own.push(h);
            }
        }
        (SingleWaitRef(None), Some(WaitRefs(own)))
    };

    let mut has_timer = false;
    let mut has_child = false;
    let mut has_event = false;
    let mut single_re_wake = false;
    for &h in handles {
        match k.objects.object(h) {
            Some(Object::Timer(_)) => has_timer = true,
            Some(Object::Process(_)) => has_child = true,
            Some(Object::Event(_)) => has_event = true,
            Some(Object::Mutex(_) | Object::Semaphore(_)) if handles.len() == 1 => {
                single_re_wake = true;
            }
            _ => {}
        }
    }

    // H27: give each blocking WFMO its own `WaitNotify` so a nested wait inside a timer or
    // sound callback never removes the enclosing wait's `WaitSlot::multi` registration on drop.
    let (notify, is_multi) = if handles.len() == 1 {
        if let Some(slot) = k.objects.object_mut(handles[0]).and_then(Object::wait_slot) {
            (Arc::clone(&slot.notify), false)
        } else {
            (Arc::new(WaitNotify::new()), true)
        }
    } else {
        let n = Arc::new(WaitNotify::new());
        for &h in handles {
            if let Some(slot) = k.objects.object_mut(h).and_then(Object::wait_slot) {
                slot.multi.push(Arc::clone(&n));
            }
        }
        (n, true)
    };

    let event_waiter = EventWaiter::new(tid, if all { &[] } else { handles });
    if !all && has_event {
        event_waiter.register(&mut k);
    }
    let pulses_before: Vec<Option<u32>> = if all && has_event {
        handles
            .iter()
            .map(|&h| match k.objects.object(h) {
                Some(Object::Event(e)) => Some(e.pulses),
                _ => None,
            })
            .collect()
    } else {
        Vec::new()
    };

    let timers = !crate::kernel32::in_critical_section() && !crate::hooks::in_timer();
    notify.waiters.fetch_add(1, Ordering::SeqCst);
    k.parked_waiters.push((tid, Arc::clone(&notify), timers));
    PARKED_WAITERS_COUNT.fetch_add(1, Ordering::SeqCst);
    let mut seen = notify.load_seq();
    let already_terminated = super::thread::is_terminated(tid);
    drop(k);

    let guard = ParallelWaitGuard {
        tid,
        notify: Arc::clone(&notify),
        multi_handles: if is_multi { handles } else { &[] },
        event_waiter,
        single_ref,
        multi_refs,
    };

    let mut terminated = already_terminated;
    let dl = deadline(ms);
    let r = if terminated {
        None
    } else {
        loop {
            if super::thread::is_terminated(tid) {
                terminated = true;
                break None;
            }
            let now = host::host().time();
            let left = match dl {
                Some(d) => {
                    let left = d.wrapping_sub(now) as i32;
                    if left <= 0 {
                        break None;
                    }
                    Some(left as u32)
                }
                None => None,
            };
            let winmm = timers
                .then(|| crate::hooks::next_timer_in(now))
                .flatten()
                .map(|ms| ms as u32);
            let mix = timers.then(crate::hooks::dsound_next_mix_in).flatten();
            let due = if has_timer {
                let k = lock();
                handles
                    .iter()
                    .filter_map(|&h| match k.objects.object(h) {
                        Some(Object::Timer(t)) => {
                            t.due.map(|d| (d.wrapping_sub(now) as i32).max(0) as u32)
                        }
                        _ => None,
                    })
                    .min()
            } else {
                None
            };
            let child = has_child.then_some(10u32);
            let next = [winmm, mix, due, child].into_iter().flatten().min();
            let cap = match (left, next) {
                (Some(a), Some(b)) => Some(a.min(b.max(1))),
                (a, b) => a.or(b.map(|b| b.max(1))),
            };

            host::waiting_in_guest(|| notify.wait(seen, cap));
            #[cfg(any(test, feature = "test-util"))]
            if let Some(cb) = TEST_AFTER_WAIT_HOOK
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
            {
                cb(tid);
            }
            if super::thread::is_terminated(tid) {
                // H26: if we were woken for a Mutex/Semaphore just as we were terminated, pass
                // the single wake on so another waiter isn't stranded forever.
                if single_re_wake {
                    notify.wake_one_raw();
                }
                terminated = true;
                break None;
            }

            if crate::hooks::self_suspended() {
                // If we were woken for a Mutex/Semaphore while suspended, pass the wake on before
                // parking so another non-suspended waiter isn't starved.
                if single_re_wake {
                    notify.wake_one_raw();
                }
                crate::gil::park_if_suspended();
                if super::thread::is_terminated(tid) {
                    if single_re_wake {
                        notify.wake_one_raw();
                    }
                    terminated = true;
                    break None;
                }
            }

            // H36: attempt to claim the waited object(s) BEFORE running timer callbacks or the
            // sound pump so a thread woken for a Mutex/Semaphore never runs a callback that
            // deadlocks against a sibling waiter still asleep on the same object.
            let mut k = lock();
            if let Some(res) = check_and_claim(&mut k, handles, all, tid, alertable) {
                drop(k);
                break Some(res);
            }
            if !all && has_event {
                guard.event_waiter.register(&mut k);
            }
            seen = notify.load_seq();
            drop(k);

            if timers {
                let mut ran = false;
                let now2 = host::host().time();
                if crate::hooks::next_timer_in(now2).is_some_and(|d| d <= 0) {
                    crate::hooks::run_timers(ctx);
                    ran = true;
                }
                if crate::hooks::dsound_next_mix_in().is_some() {
                    crate::hooks::dsound_wait_pump(ctx);
                    ran = true;
                }
                if ran {
                    if super::thread::is_terminated(tid) {
                        if single_re_wake {
                            notify.wake_one_raw();
                        }
                        terminated = true;
                        break None;
                    }
                    let mut k = lock();
                    if let Some(res) = check_and_claim(&mut k, handles, all, tid, alertable) {
                        drop(k);
                        break Some(res);
                    }
                    if !all && has_event {
                        guard.event_waiter.register(&mut k);
                    }
                    seen = notify.load_seq();
                    drop(k);
                }
            }
        }
    };

    let r = match r {
        None if !all && !terminated => {
            granted_index(handles, tid).map(|i| Ok(WAIT_OBJECT_0.wrapping_add(i)))
        }
        r => r,
    };
    if !terminated && !pulses_before.is_empty() && pulse_counts(handles) != pulses_before {
        crate::faked::faked!(
            "kernel32",
            "PulseEvent during a wait-all (WaitForMultipleObjects bWaitAll): the pulse doesn't release it"
        );
    }
    drop(guard);
    if terminated {
        crate::hooks::stop_if_terminated();
    }
    crate::idle::note_wait(tid, r.is_none());
    match r {
        None => WAIT_TIMEOUT,
        Some(Ok(crate::kernel32::WAIT_IO_COMPLETION)) if alertable => {
            crate::kernel32::run_apcs(ctx);
            crate::kernel32::WAIT_IO_COMPLETION
        }
        Some(Ok(r)) => r,
        Some(Err(h)) => {
            log::warn!("wait: {h:?} is not a waitable object");
            set_last_error(ERROR_INVALID_HANDLE);
            WAIT_FAILED
        }
    }
}

/// wait_handles, and if `alertable`, also until an APC is queued for this thread (by itself
/// before, or by another thread during the wait): its APCs then run and the wait returns
/// WAIT_IO_COMPLETION (SleepEx, WaitFor*ObjectsEx, MsgWaitForMultipleObjectsEx).
// provenance: wine-informed server/thread.c wait_on
pub fn wait_handles_ex(
    ctx: &mut Context,
    handles: &[HANDLE],
    all: bool,
    ms: u32,
    alertable: bool,
) -> u32 {
    let mut console_buf = [HANDLE::null(); 64];
    let handles =
        if handles.len() <= 64 && handles.iter().any(|h| console_input_event(*h).is_some()) {
            for (dst, &h) in console_buf.iter_mut().zip(handles) {
                *dst = console_input_event(h).unwrap_or(h);
            }
            &console_buf[..handles.len()]
        } else {
            handles
        };
    wait_on(ctx, handles, all, ms, alertable, false)
}

/// wait_handles on objects' keys (`keys_for_wait`, or a key the caller holds a reference on).
pub(crate) fn wait_keys(ctx: &mut Context, keys: &[HANDLE], all: bool, ms: u32) -> u32 {
    wait_on(ctx, keys, all, ms, false, true)
}

/// The keys to wait on for `handles`, for a caller that waits on them in several calls (a
/// handle closed between two of them still counts, as one wait holds its objects); None if one
/// lacks SYNCHRONIZE.
pub(crate) fn keys_for_wait(handles: &[HANDLE]) -> Option<Vec<HANDLE>> {
    let mut keys = vec![HANDLE::null(); handles.len()];
    let translated: Vec<HANDLE> = handles
        .iter()
        .map(|&h| console_input_event(h).unwrap_or(h))
        .collect();
    keys_into(&lock(), &translated, &mut keys).then_some(keys)
}

/// Each of `handles`' keys into `keys`; false if one lacks SYNCHRONIZE.
fn keys_into(k: &super::State, handles: &[HANDLE], keys: &mut [HANDLE]) -> bool {
    for (key, &h) in keys.iter_mut().zip(handles) {
        match k.objects.wait_key(h, SYNCHRONIZE) {
            Some(found) => *key = found,
            None => return false,
        }
    }
    true
}

/// Room for `n` keys: `buf`, or `spill` for more than MAXIMUM_WAIT_OBJECTS.
fn key_room<'a>(
    n: usize,
    buf: &'a mut [HANDLE; 64],
    spill: &'a mut Vec<HANDLE>,
) -> &'a mut [HANDLE] {
    if n > buf.len() {
        spill.resize(n, HANDLE::null());
        return spill;
    }
    buf.get_mut(..n).unwrap_or_default()
}

fn wait_on(
    ctx: &mut Context,
    handles: &[HANDLE],
    all: bool,
    ms: u32,
    alertable: bool,
    keyed: bool,
) -> u32 {
    // Parallel `nolock` fast path when caller holds no WINAPI_GIL (rank 0) and we have handles.
    if crate::gil::parallel()
        && !crate::gil::deterministic()
        && crate::gil::threaded()
        && !crate::gil::holding_gil()
        && !handles.is_empty()
    {
        return wait_handles_parallel(ctx, handles, all, ms, alertable, keyed);
    }
    // Single-threaded parallel poll (`ms == 0`) also avoids WaitRefs allocation.
    if ms == 0 && crate::gil::parallel() && !crate::gil::holding_gil() && !handles.is_empty() {
        return wait_handles_parallel(ctx, handles, all, ms, alertable, keyed);
    }
    // Wine: server/thread.c wait_on grab_object()s each object for the wait, so a CloseHandle of
    // the waited handle meanwhile (msvcrt's _endthread closes _beginthread's) doesn't end the
    // object under the waiter (issue 0670); end_wait releases them before user APCs run.
    // Wine: server/thread.c wait_on_handles -> get_handle_obj(handle, SYNCHRONIZE): a handle opened
    // without SYNCHRONIZE (OpenMutex(GENERIC_READ | GENERIC_WRITE)) can't be waited on,
    // STATUS_ACCESS_DENIED (kernel32 sync.c 320-323).
    let (mut buf, mut spill) = ([HANDLE::null(); 64], Vec::new());
    let handles = if keyed {
        handles
    } else {
        let keys = key_room(handles.len(), &mut buf, &mut spill);
        if !keys_into(&lock(), handles, keys) {
            set_last_error(ERROR_ACCESS_DENIED);
            return WAIT_FAILED;
        }
        &*keys
    };
    let held = WaitRefs::take(handles);
    wait_handles_held(ctx, handles, all, ms, alertable, held, None)
}

/// A wait for any of the objects `handles` are the keys of (`keys_for_wait`; `ms` long, by thread `tid`) that its caller makes in several
/// calls (MsgWaitForMultipleObjects' slices), registered as a waiter on their events for the
/// whole of it, also between the calls: a SetEvent or PulseEvent meanwhile releases it (Wine:
/// one server select over the handles and the queue; issue 1738). None for a zero timeout,
/// which never blocks.
pub(crate) fn wait_registration(
    tid: u32,
    handles: &[HANDLE],
    ms: u32,
) -> Option<WaitRegistration<'_>> {
    if ms == 0 || handles.is_empty() {
        return None;
    }
    // Its references first: an event set and closed while the caller pumps stays until the
    // wait has claimed its grant (Wine: server/thread.c wait_on grab_object, end_wait).
    let refs = WaitRefs::take(handles);
    let waiter = EventWaiter::new(tid, handles);
    waiter.register(&mut lock());
    Some(WaitRegistration {
        waiter,
        _refs: refs,
    })
}

/// A wait_registration: the thread registered on the events, and the references it holds on
/// the objects. Dropped, the registration ends first (a SetEvent grant it didn't claim goes
/// back to its event), then the references go.
pub(crate) struct WaitRegistration<'a> {
    waiter: EventWaiter<'a>,
    _refs: WaitRefs,
}

impl WaitRegistration<'_> {
    /// End the wait here (an APC is about to run, or the timeout has come): the index of the
    /// event whose grant satisfied it already, claimed, or None, with the thread off every
    /// event's waiters, so a set or pulse from now on goes to another waiter (Wine:
    /// server/thread.c check_wait looks at the objects before the user APCs and the timeout,
    /// and end_wait takes the thread off every queue).
    pub(crate) fn end(mut self) -> Option<u32> {
        self.waiter.end(true)
    }
}

/// wait_keys (a wait for any of them) under `outer`, a registration from
/// `wait_registration` over the same handles, rather than one of its own. It also ends, as
/// timed out, once `ended` says so (asked at each gil::signal, when no handle is ready).
pub(crate) fn wait_handles_registered(
    ctx: &mut Context,
    handles: &[HANDLE],
    ms: u32,
    outer: &WaitRegistration,
    ended: &dyn Fn() -> bool,
) -> u32 {
    let held = WaitRefs::take(handles);
    wait_handles_until(
        ctx,
        handles,
        false,
        ms,
        false,
        held,
        Some(&outer.waiter),
        ended,
    )
}

/// The references a wait holds on its objects, released when the wait ends (before its APCs
/// run) or when dropped. Handles here are the objects' keys, each with a reference of the
/// wait's own (issue 0697).
struct WaitRefs(Vec<HANDLE>);

impl WaitRefs {
    fn take(handles: &[HANDLE]) -> Self {
        let mut k = lock();
        WaitRefs(
            handles
                .iter()
                .copied()
                .filter(|&h| match k.objects.object_mut(h).and_then(Object::refs) {
                    Some(refs) => {
                        *refs = refs.saturating_add(1);
                        true
                    }
                    None => false,
                })
                .collect(),
        )
    }
}

impl Drop for WaitRefs {
    fn drop(&mut self) {
        for h in std::mem::take(&mut self.0) {
            release(h);
        }
    }
}

/// A blocked wait's registration with the events it waits for (Event::waiters). Dropped when
/// the wait ends: a SetEvent signal handed to it that it didn't claim (MsgWaitForMultipleObjects
/// returned for its queue) goes back to its event, to the next waiter or set; a PulseEvent's is
/// dropped, as nothing stays signalled after a pulse.
pub(crate) struct EventWaiter<'a> {
    tid: u32,
    handles: &'a [HANDLE],
    /// The events this registration put the thread on. One it was on already belongs to an
    /// enclosing wait of the same thread (a wait in a callback MsgWaitForMultipleObjects' pump
    /// ran): ending this one leaves it there, with any signal it was handed.
    added: std::cell::Cell<Vec<HANDLE>>,
}

impl<'a> EventWaiter<'a> {
    fn new(tid: u32, handles: &'a [HANDLE]) -> Self {
        EventWaiter {
            tid,
            handles,
            added: Default::default(),
        }
    }

    fn register(&self, k: &mut super::State) {
        let mut added = self.added.take();
        for &h in self.handles {
            if let Some(Object::Event(e)) = k.objects.object_mut(h)
                && !e.waiters.contains(&self.tid)
            {
                e.waiters.push(self.tid);
                if !added.contains(&h) {
                    added.push(h);
                }
            }
        }
        self.added.set(added);
    }

    /// End the registration: off the events it put the thread on. A signal one of them handed
    /// the thread is claimed if `claim` (its index returned), else a SetEvent's goes back to
    /// its event (to the next waiter, or set) and a PulseEvent's is dropped. A signal handed to
    /// the enclosing wait is left to it unless claimed. All under one lock: a host thread's
    /// set can't fall between the look and the end.
    fn end(&mut self, claim: bool) -> Option<u32> {
        let handles = std::mem::take(&mut self.handles);
        let added = self.added.take();
        if handles.is_empty() {
            return None;
        }
        let mut k = lock();
        let suspended = suspended_threads(&k);
        let (mut claimed, mut handed_back) = (None, false);
        let mut wakes: Vec<WakePlan> = Vec::new();
        for (i, &h) in (0u32..).zip(handles) {
            let ours = added.contains(&h);
            let Some(Object::Event(e)) = k.objects.object_mut(h) else {
                continue;
            };
            if ours {
                e.waiters.retain(|&t| t != self.tid);
            }
            if !e.granted.contains(&self.tid) {
                continue;
            }
            if claim && claimed.is_none() {
                try_claim_granted(e, self.tid);
                claimed = Some(i);
            } else if ours && e.take_grant(self.tid) == Some(false) {
                e.set(&suspended);
                let count = if !e.manual_reset && e.wait.notify.waiter_count() <= 1 {
                    1
                } else {
                    u32::MAX
                };
                wakes.push(e.wait.prepare_wake(count));
                handed_back = true;
            }
        }
        drop(k);
        for w in wakes {
            w.fire();
        }
        if handed_back {
            maybe_gil_signal();
        }
        claimed
    }
}

impl Drop for EventWaiter<'_> {
    fn drop(&mut self) {
        self.end(false);
    }
}

/// The index among `handles` of an event that handed thread `tid` a signal, which it claims.
fn granted_index(handles: &[HANDLE], tid: u32) -> Option<u32> {
    let mut k = lock();
    for (i, &h) in (0u32..).zip(handles) {
        if let Some(Object::Event(e)) = k.objects.object_mut(h)
            && e.granted.contains(&tid)
        {
            try_claim_granted(e, tid);
            return Some(i);
        }
    }
    None
}

/// Each handle's PulseEvent count (None: not an event).
fn pulse_counts(handles: &[HANDLE]) -> Vec<Option<u32>> {
    let mut k = lock();
    handles
        .iter()
        .map(|&h| match k.objects.object_mut(h) {
            Some(Object::Event(e)) => Some(e.pulses),
            _ => None,
        })
        .collect()
}

fn wait_handles_held(
    ctx: &mut Context,
    handles: &[HANDLE],
    all: bool,
    ms: u32,
    alertable: bool,
    held: WaitRefs,
    outer: Option<&EventWaiter>,
) -> u32 {
    wait_handles_until(ctx, handles, all, ms, alertable, held, outer, &|| false)
}

/// wait_handles_held, which `ended` can end early (wait_handles_registered; a wait for any).
#[allow(clippy::too_many_arguments)]
fn wait_handles_until(
    ctx: &mut Context,
    handles: &[HANDLE],
    all: bool,
    ms: u32,
    alertable: bool,
    held: WaitRefs,
    outer: Option<&EventWaiter>,
    ended: &dyn Fn() -> bool,
) -> u32 {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    let tid = ctx.thread_id;
    // Whether `ended` ended the wait.
    let mut stopped = false;
    let mut first = true;
    let timers = !crate::kernel32::in_critical_section();
    // A wait for any of several looks at all of them before it takes one's signal: a bad handle
    // fails it, wherever it stands (Wine: kernel32 tests sync.c 1536-1544). The first look is
    // enough: the wait holds its objects from then on.
    let mut unchecked = !all && handles.len() > 1;
    // A wait for any of them that blocks registers with its events (Event::set hands an
    // auto-reset one's signal to it); the registration ends with the wait. Under an `outer`
    // registration (the caller's, for several waits) it registers nothing of its own: dropping
    // its own would end the outer one too.
    let registered = EventWaiter::new(
        tid,
        if all || ms == 0 || outer.is_some() {
            &[]
        } else {
            handles
        },
    );
    // A wait for all of them isn't registered, so a pulse doesn't release it (on Windows it
    // does if the other objects are signalled at that moment): seen at the end, faked! then.
    let pulses_before = if all && ms != 0 {
        pulse_counts(handles)
    } else {
        Vec::new()
    };
    let r = crate::gil::wait_until(
        deadline(ms),
        || {
            if timers && ms != 0 && !std::mem::take(&mut first) {
                crate::hooks::run_timers(ctx);
                crate::hooks::dsound_wait_pump(ctx);
            }
            // The objects first, then the user APCs (Wine: server/thread.c check_wait): a
            // signalled object, or a grant a SetEvent or PulseEvent made, satisfies the wait
            // even with an APC queued, which then waits for the next alertable wait.
            let mut k = lock();
            if all {
                let mut ready = true;
                for &h in handles {
                    match poll(&mut k, h, tid, false) {
                        None => return Some(Err(h)),
                        Some((signalled, _)) => ready &= signalled,
                    }
                }
                if !ready {
                    return (alertable && crate::kernel32::apc_pending(tid))
                        .then_some(Ok(crate::kernel32::WAIT_IO_COMPLETION));
                }
                // An abandoned mutex among them: exactly WAIT_ABANDONED_0, whichever it was (Wine:
                // server/thread.c check_wait gives a wait-all STATUS_WAIT_0 and end_wait adds
                // STATUS_ABANDONED_WAIT_0 if any was abandoned).
                let mut abandoned = false;
                for &h in handles {
                    // (All of them were found just above.)
                    abandoned |= poll(&mut k, h, tid, true).is_some_and(|(_, a)| a);
                }
                return Some(Ok(if abandoned {
                    WAIT_ABANDONED_0
                } else {
                    WAIT_OBJECT_0
                }));
            }
            if std::mem::take(&mut unchecked)
                && let Some(&bad) = handles
                    .iter()
                    .find(|&&h| poll(&mut k, h, tid, false).is_none())
            {
                return Some(Err(bad));
            }
            // A signal an event handed this wait satisfied it already: that event is the one
            // it returns, whatever comes before it in the list.
            for (i, &h) in handles.iter().enumerate() {
                if let Some(Object::Event(e)) = k.objects.object_mut(h)
                    && e.granted.contains(&tid)
                {
                    try_claim_granted(e, tid);
                    return Some(Ok(WAIT_OBJECT_0.wrapping_add(i as u32)));
                }
            }
            for (i, &h) in (0u32..).zip(handles) {
                match poll(&mut k, h, tid, true) {
                    None => return Some(Err(h)),
                    Some((true, true)) => return Some(Ok(WAIT_ABANDONED_0.wrapping_add(i))),
                    Some((true, false)) => return Some(Ok(WAIT_OBJECT_0.wrapping_add(i))),
                    Some((false, _)) => {}
                }
            }
            if alertable && crate::kernel32::apc_pending(tid) {
                return Some(Ok(crate::kernel32::WAIT_IO_COMPLETION));
            }
            if ended() {
                stopped = true;
                return Some(Ok(WAIT_TIMEOUT));
            }
            outer.unwrap_or(&registered).register(&mut k);
            None
        },
        || {
            let now = host::host().time();
            let winmm = timers
                .then(|| crate::hooks::next_timer_in(now))
                .flatten()
                .map(|ms| ms as u32);
            // And when dsound has a buffer to mix for its position notifications (issue 1341).
            let winmm = [
                winmm,
                timers.then(crate::hooks::dsound_next_mix_in).flatten(),
            ]
            .into_iter()
            .flatten()
            .min();
            // Waitable timers among the handles: wake when the first is due.
            let k = lock();
            let due = handles
                .iter()
                .filter_map(|&h| match k.objects.object(h) {
                    Some(Object::Timer(t)) => {
                        t.due.map(|d| (d.wrapping_sub(now) as i32).max(0) as u32)
                    }
                    _ => None,
                })
                .min();
            // A child process among them: polled every 10 ms (its exit wakes nothing here).
            let child = crate::kernel32::child::any_child(&k, handles).then_some(10);
            [winmm, due, child].into_iter().flatten().min()
        },
    );
    // From here on the same as a wait whose time ran out.
    let r = if stopped { None } else { r };
    // A grant made after the last look at the handles, as the deadline passed, still satisfied
    // the wait (it was made while the thread was registered, which ends only here). Only a host
    // thread can make one then (signal_event: dsound's mixer), between wait_until's `ready` and
    // its deadline check; guest threads set events only with the turn, which this thread holds
    // from its look to here (issue 1973).
    let r = match r {
        None if !all && ms != 0 => {
            granted_index(handles, tid).map(|i| Ok(WAIT_OBJECT_0.wrapping_add(i)))
        }
        r => r,
    };
    if !pulses_before.is_empty() && pulse_counts(handles) != pulses_before {
        crate::faked::faked!(
            "kernel32",
            "PulseEvent during a wait-all (WaitForMultipleObjects bWaitAll): the pulse doesn't release it"
        );
    }
    // The wait is over: give back its references before any APC runs (one may never return).
    drop(registered);
    drop(held);
    if !handles.is_empty() {
        crate::idle::note_wait(tid, r.is_none());
    }
    match r {
        None => {
            // A poll (a zero timeout) that finds nothing hands the turn to a thread ready to run,
            // as Sleep(0) does: on Windows the thread that will signal runs meanwhile on another
            // CPU. Without this, a loop polling an event (Hitman: Blood Money's main thread
            // waits for its loader thread with WaitForSingleObject(event, 0)) never lets the
            // signalling thread run.
            if ms == 0 {
                crate::gil::yield_now();
            }
            WAIT_TIMEOUT
        }
        Some(Ok(crate::kernel32::WAIT_IO_COMPLETION)) if alertable => {
            crate::kernel32::run_apcs(ctx);
            crate::kernel32::WAIT_IO_COMPLETION
        }
        Some(Ok(r)) => r,
        Some(Err(h)) => {
            log::warn!("wait: {h:?} is not a waitable object");
            set_last_error(ERROR_INVALID_HANDLE);
            WAIT_FAILED
        }
    }
}

// Wine: dlls/kernelbase/sync.c WaitForSingleObject
#[win32_derive::dllexport(nolock)]
pub fn WaitForSingleObject(ctx: &mut Context, hHandle: HANDLE, dwMilliseconds: u32) -> u32 /* WAIT_EVENT */
{
    crate::ddraw::flush_held_presents(&mut ctx.memory, false); // (a held primary write shows)
    let hHandle = super::file::standard_handle(hHandle);
    wait_handles(ctx, single_wait(&hHandle), false, dwMilliseconds)
}

/// The handles a wait for the one object `handle` waits on. GetCurrentProcess() and
/// GetCurrentThread()'s pseudo-handles are never signalled while the caller waits: a wait for
/// nothing (Wine: kernel32 tests sync.c 1404-1412; a wait for several takes no pseudo-handle).
pub(crate) fn single_wait(handle: &HANDLE) -> &[HANDLE] {
    const CURRENT_PROCESS: u32 = 0xffff_ffff;
    match handle.to_raw() {
        CURRENT_PROCESS | super::thread::CURRENT_THREAD => &[],
        _ => std::slice::from_ref(handle),
    }
}

// Wine: dlls/kernelbase/sync.c WaitForSingleObjectEx
#[win32_derive::dllexport(nolock)]
pub fn WaitForSingleObjectEx(
    ctx: &mut Context,
    hHandle: HANDLE,
    dwMilliseconds: u32,
    bAlertable: bool,
) -> u32 /* WAIT_EVENT */ {
    crate::ddraw::flush_held_presents(&mut ctx.memory, false); // (a held primary write shows)
    let hHandle = super::file::standard_handle(hHandle);
    wait_handles_ex(
        ctx,
        single_wait(&hHandle),
        false,
        dwMilliseconds,
        bAlertable,
    )
}

/// The console's input handle waits on the event console.rs sets while input is queued (Wine:
/// conhost signals the input object then; kernel32 tests console.c testWaitForConsoleInput).
fn console_input_event(h: HANDLE) -> Option<HANDLE> {
    super::console::input_wait_handle(h.to_raw()).map(HANDLE::from_raw)
}

/// Whether `h` is an object wait_handles can wait on (an event, mutex, semaphore, waitable
/// timer or thread); anything else makes the wait fail with WAIT_FAILED.
pub(crate) fn waitable(h: HANDLE) -> bool {
    let h = console_input_event(h).unwrap_or(h);
    lock()
        .objects
        .get_mut(h)
        .is_some_and(|o| try_claim(o, 0, false).is_some())
}

pub(crate) fn read_handles(ctx: &Context, count: u32, handles: Ptr<u32>) -> Vec<HANDLE> {
    // A HANDLE is a pointer: 8 bytes in a 64-bit program, of which the low 32 name it.
    let size = if ctx.cpu.long_mode() { 8 } else { 4 };
    (0..count.min(64))
        .map(|i| {
            HANDLE::from_raw(
                ctx.memory
                    .read::<u32>(handles.addr.wrapping_add(i.wrapping_mul(size))),
            )
        })
        .collect()
}

/// WaitForMultipleObjects(Ex)'s handles, a standard handle for STD_INPUT_HANDLE and its like.
fn waited_handles(ctx: &Context, count: u32, handles: Ptr<u32>) -> [HANDLE; 64] {
    let size = if ctx.cpu.long_mode() { 8 } else { 4 };
    let mut out = [HANDLE::null(); 64];
    for (i, dst) in (0..count).zip(out.iter_mut()) {
        let at = handles.addr.wrapping_add(i.wrapping_mul(size));
        *dst = super::file::standard_handle(HANDLE::from_raw(ctx.memory.read::<u32>(at)));
    }
    out
}

/// WaitForMultipleObjects(Ex)'s count: 1 to MAXIMUM_WAIT_OBJECTS (64), else WAIT_FAILED with
/// ERROR_INVALID_PARAMETER (issue 1075). Wine: dlls/kernelbase/sync.c WaitForMultipleObjectsEx
/// refuses more than 64; ntdll NtWaitForMultipleObjects refuses 0 (STATUS_INVALID_PARAMETER_1).
// provenance: wine-informed dlls/kernelbase/sync.c WaitForMultipleObjectsEx, dlls/ntdll/unix/sync.c NtWaitForMultipleObjects
fn wait_count_ok(count: u32) -> bool {
    if count == 0 || count > 64 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/sync.c WaitForMultipleObjects
#[win32_derive::dllexport(nolock)]
pub fn WaitForMultipleObjects(
    ctx: &mut Context,
    nCount: u32,
    lpHandles: Ptr<u32>,
    bWaitAll: bool,
    dwMilliseconds: u32,
) -> u32 /* WAIT_EVENT */ {
    crate::ddraw::flush_held_presents(&mut ctx.memory, false); // (a held primary write shows)
    if !wait_count_ok(nCount) {
        return WAIT_FAILED;
    }
    let handles = waited_handles(ctx, nCount, lpHandles);
    let handles = handles.get(..nCount as usize).unwrap_or(&handles);
    wait_handles(ctx, handles, bWaitAll, dwMilliseconds)
}

// Wine: dlls/kernelbase/sync.c WaitForMultipleObjectsEx
#[win32_derive::dllexport(nolock)]
pub fn WaitForMultipleObjectsEx(
    ctx: &mut Context,
    nCount: u32,
    lpHandles: Ptr<u32>,
    bWaitAll: bool,
    dwMilliseconds: u32,
    bAlertable: bool,
) -> u32 /* WAIT_EVENT */ {
    crate::ddraw::flush_held_presents(&mut ctx.memory, false); // (a held primary write shows)
    if !wait_count_ok(nCount) {
        return WAIT_FAILED;
    }
    let handles = waited_handles(ctx, nCount, lpHandles);
    let handles = handles.get(..nCount as usize).unwrap_or(&handles);
    wait_handles_ex(ctx, handles, bWaitAll, dwMilliseconds, bAlertable)
}

/// A named object: the existing one (ERROR_ALREADY_EXISTS), or a new one, made by `make`.
/// Create a named object, or open the existing one of that name (case-sensitive), with
/// ERROR_ALREADY_EXISTS. Wine: dlls/kernelbase/sync.c CreateEventExW/CreateMutexExW/
/// CreateSemaphoreExW (NtCreate*: an object of that name of another type is
/// STATUS_OBJECT_TYPE_MISMATCH, ERROR_INVALID_HANDLE and NULL).
fn named(
    name: Option<String>,
    same_kind: fn(&Object) -> bool,
    make: impl FnOnce() -> Object,
) -> HANDLE {
    let mut k = lock();
    if let Some(name) = &name {
        if let Some(&h) = k.names.get(name) {
            match k.objects.object_mut(h) {
                Some(obj) if !same_kind(obj) => {
                    drop(k);
                    set_last_error(ERROR_INVALID_HANDLE);
                    return HANDLE::null();
                }
                Some(obj) => {
                    if let Some(refs) = obj.refs() {
                        *refs += 1;
                        let opened = k.objects.open(h, crate::handle::FULL_ACCESS);
                        drop(k);
                        set_last_error(ERROR_ALREADY_EXISTS);
                        return opened.unwrap_or(h); // (found just above)
                    }
                }
                None => {}
            }
        }
    }
    let h = k.objects.add(make());
    if let Some(name) = name {
        k.names.insert(name, h);
    }
    drop(k);
    set_last_error(0);
    h
}

// Object-type access masks (winnt.h: MUTANT_ALL_ACCESS, SEMAPHORE_ALL_ACCESS, TIMER_ALL_ACCESS).
const MUTANT_ALL_ACCESS: u32 = 0x001f_0001;
const SEMAPHORE_ALL_ACCESS: u32 = 0x001f_0003;
const TIMER_ALL_ACCESS: u32 = 0x001f_0003;
const SYNCHRONIZE: u32 = 0x0010_0000;
// STANDARD_RIGHTS_READ, _WRITE and _EXECUTE are all READ_CONTROL (winnt.h).
const READ_CONTROL: u32 = 0x0002_0000;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;

/// An object type's generic mapping: what GENERIC_READ, _WRITE, _EXECUTE and _ALL grant.
// Wine: server/mutex.c, semaphore.c, timer.c (each type's GENERIC_MAPPING)
type GenericMapping = [u32; 4];
const SECTION_MAPPING: GenericMapping = [
    READ_CONTROL | 0x0001 | 0x0004, // SECTION_QUERY | SECTION_MAP_READ
    READ_CONTROL | 0x0002,          // SECTION_MAP_WRITE
    READ_CONTROL | 0x0008,          // SECTION_MAP_EXECUTE
    0x000f_001f,                    // SECTION_ALL_ACCESS
];

const MUTANT_MAPPING: GenericMapping = [
    READ_CONTROL | 0x0001, // MUTANT_QUERY_STATE
    READ_CONTROL,
    READ_CONTROL | SYNCHRONIZE,
    MUTANT_ALL_ACCESS,
];
const SEMAPHORE_MAPPING: GenericMapping = [
    READ_CONTROL | 0x0001, // SEMAPHORE_QUERY_STATE
    READ_CONTROL | 0x0002, // SEMAPHORE_MODIFY_STATE
    READ_CONTROL | SYNCHRONIZE,
    SEMAPHORE_ALL_ACCESS,
];
const TIMER_MAPPING: GenericMapping = [
    READ_CONTROL | 0x0001, // TIMER_QUERY_STATE
    READ_CONTROL | 0x0002, // TIMER_MODIFY_STATE
    READ_CONTROL | SYNCHRONIZE,
    TIMER_ALL_ACCESS,
];

/// The access an Open* call is granted: its specific bits, plus the mapping of its GENERIC_*
/// bits, and all access for MAXIMUM_ALLOWED.
// Wine: server/object.h map_access (generic bits through the type's mapping); server/handle.c
// alloc_handle: MAXIMUM_ALLOWED is all access
fn granted_access(access: u32, map: &GenericMapping) -> u32 {
    let [read, write, execute, all] = *map;
    let mut granted = access & !(GENERIC_ALL_BITS | MAXIMUM_ALLOWED);
    for (bit, grant) in [
        (GENERIC_READ, read),
        (GENERIC_WRITE, write),
        (GENERIC_EXECUTE, execute),
        (GENERIC_ALL, all),
        (MAXIMUM_ALLOWED, all),
    ] {
        if access & bit != 0 {
            granted |= grant;
        }
    }
    granted
}
const ACCESS_SYSTEM_SECURITY: u32 = 0x0100_0000;
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
const GENERIC_ALL_BITS: u32 = 0xf000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_PRIVILEGE_NOT_HELD: u32 = 1314;

/// Open*'s access check (Windows' behaviour, sync.c test_mutex 324-349: of the 32 single bits
/// Windows refuses 0x0de0fffe for a mutex): no access, or a bit the object type doesn't define
/// (not its ALL_ACCESS bits, GENERIC_* or MAXIMUM_ALLOWED), is ERROR_ACCESS_DENIED;
/// ACCESS_SYSTEM_SECURITY needs a privilege a process doesn't hold by default,
/// ERROR_PRIVILEGE_NOT_HELD. Wine (server/handle.c) accepts more of these bits (todo_wine).
fn open_access_error(access: u32, all_access: u32) -> Option<u32> {
    if access & ACCESS_SYSTEM_SECURITY != 0 {
        return Some(ERROR_PRIVILEGE_NOT_HELD);
    }
    if access == 0 || access & !(all_access | GENERIC_ALL_BITS | MAXIMUM_ALLOWED) != 0 {
        return Some(ERROR_ACCESS_DENIED);
    }
    None
}

/// OpenMutex/OpenSemaphore/OpenWaitableTimer: the named object this process made (names are
/// case-sensitive) with one more reference. NULL is ERROR_INVALID_PARAMETER, an unknown name
/// ERROR_FILE_NOT_FOUND, an object of another type ERROR_INVALID_HANDLE, a refused access
/// `open_access_error`. There are no other processes, so no objects of theirs.
// Wine: dlls/kernelbase/sync.c OpenMutexW, OpenSemaphoreW, OpenWaitableTimerW
// (get_open_object_attributes: NULL name is ERROR_INVALID_PARAMETER; NtOpen*: STATUS_OBJECT_
// NAME_NOT_FOUND is ERROR_FILE_NOT_FOUND, STATUS_OBJECT_TYPE_MISMATCH ERROR_INVALID_HANDLE)
fn open_named(
    name: Option<String>,
    access: u32,
    map: &GenericMapping,
    same_kind: fn(&Object) -> bool,
) -> HANDLE {
    let all_access = map[3];
    let Some(name) = name else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return HANDLE::null();
    };
    let mut k = lock();
    let Some(&h) = k.names.get(&name) else {
        drop(k);
        set_last_error(ERROR_FILE_NOT_FOUND);
        return HANDLE::null();
    };
    let err = match k.objects.object_mut(h) {
        Some(obj) if same_kind(obj) => match open_access_error(access, all_access) {
            Some(e) => e,
            None => {
                if let Some(refs) = obj.refs() {
                    *refs = refs.wrapping_add(1);
                }
                // A handle of its own with the access granted (Windows and Wine: each open is
                // a new handle; sync.c 318-323: GENERIC_READ | GENERIC_WRITE can't wait on a
                // mutex).
                let granted = granted_access(access, map);
                let granted = if granted & all_access == all_access {
                    crate::handle::FULL_ACCESS
                } else {
                    granted
                };
                return match k.objects.open(h, granted) {
                    Some(alias) => alias,
                    None => h, // (found just above)
                };
            }
        },
        _ => ERROR_INVALID_HANDLE,
    };
    drop(k);
    set_last_error(err);
    HANDLE::null()
}

/// A name argument of an Open* function: NULL is None; "" is a name (no object has it).
fn open_name_a(ctx: &Context, name: Ptr<u8>) -> Option<String> {
    (name.addr != 0).then(|| ctx.memory.read_str(name.addr).to_string())
}

fn open_name_w(ctx: &Context, name: Ptr<u16>) -> Option<String> {
    (name.addr != 0).then(|| ctx.memory.read_wstr(name.addr).to_string_lossy())
}

// Wine: dlls/kernelbase/sync.c OpenMutexA (OpenMutexW)
#[win32_derive::dllexport(nolock)]
pub fn OpenMutexA(
    ctx: &mut Context,
    dwDesiredAccess: u32,
    _bInheritHandle: bool,
    lpName: Ptr<u8>,
) -> HANDLE {
    open_named(
        open_name_a(ctx, lpName),
        dwDesiredAccess,
        &MUTANT_MAPPING,
        is_mutex,
    )
}

// Wine: dlls/kernelbase/sync.c OpenMutexW
#[win32_derive::dllexport(nolock)]
pub fn OpenMutexW(
    ctx: &mut Context,
    dwDesiredAccess: u32,
    _bInheritHandle: bool,
    lpName: Ptr<u16>,
) -> HANDLE {
    open_named(
        open_name_w(ctx, lpName),
        dwDesiredAccess,
        &MUTANT_MAPPING,
        is_mutex,
    )
}

// Wine: dlls/kernelbase/sync.c OpenSemaphoreA (OpenSemaphoreW)
#[win32_derive::dllexport(nolock)]
pub fn OpenSemaphoreA(
    ctx: &mut Context,
    dwDesiredAccess: u32,
    _bInheritHandle: bool,
    lpName: Ptr<u8>,
) -> HANDLE {
    open_named(
        open_name_a(ctx, lpName),
        dwDesiredAccess,
        &SEMAPHORE_MAPPING,
        is_semaphore,
    )
}

// Wine: dlls/kernelbase/sync.c OpenSemaphoreW
#[win32_derive::dllexport(nolock)]
pub fn OpenSemaphoreW(
    ctx: &mut Context,
    dwDesiredAccess: u32,
    _bInheritHandle: bool,
    lpName: Ptr<u16>,
) -> HANDLE {
    open_named(
        open_name_w(ctx, lpName),
        dwDesiredAccess,
        &SEMAPHORE_MAPPING,
        is_semaphore,
    )
}

// Wine: dlls/kernel32/sync.c OpenWaitableTimerA (kernelbase OpenWaitableTimerW)
#[win32_derive::dllexport(nolock)]
pub fn OpenWaitableTimerA(
    ctx: &mut Context,
    dwDesiredAccess: u32,
    _bInheritHandle: bool,
    lpTimerName: Ptr<u8>,
) -> HANDLE {
    open_named(
        open_name_a(ctx, lpTimerName),
        dwDesiredAccess,
        &TIMER_MAPPING,
        is_timer,
    )
}

// Wine: dlls/kernelbase/sync.c OpenWaitableTimerW
#[win32_derive::dllexport(nolock)]
pub fn OpenWaitableTimerW(
    ctx: &mut Context,
    dwDesiredAccess: u32,
    _bInheritHandle: bool,
    lpTimerName: Ptr<u16>,
) -> HANDLE {
    open_named(
        open_name_w(ctx, lpTimerName),
        dwDesiredAccess,
        &TIMER_MAPPING,
        is_timer,
    )
}

/// DuplicateHandle of the object `src` names (`same`: DUPLICATE_SAME_ACCESS, else with
/// `desired`): a new handle for it, or the error: ERROR_INVALID_HANDLE if `src` names nothing that
/// can be duplicated (a FindFirstFile handle isn't a kernel object on Windows),
/// ERROR_ACCESS_DENIED for a file's access its source hasn't.
///
/// Mutexes, semaphores, timers and mappings carry their access on the handle: `desired` with
/// generic rights mapped through the type's mapping (issue 1654). A file's is in file.rs's table,
/// by handle value. Other objects' duplicates keep the source's access.
// Wine: dlls/kernelbase/process.c DuplicateHandle -> NtDuplicateObject (server/handle.c
// duplicate_handle: the access is map_access(access, type mapping) unless DUPLICATE_SAME_ACCESS)
pub(super) fn duplicate(src: HANDLE, desired: u32, same: bool) -> Result<HANDLE, u32> {
    let mut k = lock();
    let key = k.objects.resolve(src);
    let source = k
        .objects
        .alias_access(src)
        .unwrap_or(crate::handle::FULL_ACCESS);
    let Some(obj) = k.objects.get(src) else {
        return Err(ERROR_INVALID_HANDLE);
    };
    let map: Option<&GenericMapping> = if is_mutex(obj) {
        Some(&MUTANT_MAPPING)
    } else if is_semaphore(obj) {
        Some(&SEMAPHORE_MAPPING)
    } else if is_timer(obj) {
        Some(&TIMER_MAPPING)
    } else if matches!(obj, Object::FileMapping(_)) {
        Some(&SECTION_MAPPING)
    } else {
        None
    };
    if matches!(obj, Object::FindHandle(_)) {
        return Err(ERROR_INVALID_HANDLE);
    }
    let is_file = matches!(obj, Object::File(_));
    if is_file && !same && !super::file::may_copy_access(src.to_raw(), desired) {
        return Err(5); // ERROR_ACCESS_DENIED
    }
    let access = match map {
        Some(map) if !same => {
            let granted = granted_access(desired, map);
            if granted & map[3] == map[3] {
                crate::handle::FULL_ACCESS
            } else {
                granted
            }
        }
        _ => source,
    };
    if !same && map.is_none() && !is_file {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "DuplicateHandle without DUPLICATE_SAME_ACCESS: a duplicate of an object other than a file, mutex, semaphore, timer or mapping keeps the source's access, not dwDesiredAccess"
        );
    }
    let Some(dup) = k.objects.open(key, access) else {
        return Err(ERROR_INVALID_HANDLE);
    };
    if let Some(refs) = k.objects.object_mut(key).and_then(Object::refs) {
        *refs = refs.wrapping_add(1);
    }
    if is_file {
        super::file::copy_access(src.to_raw(), dup.to_raw(), (!same).then_some(desired));
    }
    Ok(dup)
}

/// DuplicateHandle of GetCurrentThread(): a new handle for the thread kept under `key`.
pub(super) fn duplicate_thread(key: HANDLE) -> Option<HANDLE> {
    let mut k = lock();
    let dup = k.objects.open(key, crate::handle::FULL_ACCESS)?;
    if let Some(refs) = k.objects.object_mut(key).and_then(Object::refs) {
        *refs = refs.wrapping_add(1);
    }
    Some(dup)
}

fn is_event(o: &Object) -> bool {
    matches!(o, Object::Event(_))
}
fn is_mutex(o: &Object) -> bool {
    matches!(o, Object::Mutex(_))
}
fn is_semaphore(o: &Object) -> bool {
    matches!(o, Object::Semaphore(_))
}
fn is_timer(o: &Object) -> bool {
    matches!(o, Object::Timer(_))
}

/// An object's name: NULL and "" are unnamed (Wine: server/object.c create_object_with_name
/// makes an unnamed object for a zero-length name, issue 1079).
fn name_a(ctx: &Context, name: Ptr<u8>) -> Option<String> {
    (name.addr != 0)
        .then(|| ctx.memory.read_str(name.addr).to_string())
        .filter(|n| !n.is_empty())
}

fn name_w(ctx: &Context, name: Ptr<u16>) -> Option<String> {
    (name.addr != 0)
        .then(|| ctx.memory.read_wstr(name.addr).to_string_lossy())
        .filter(|n| !n.is_empty())
}

fn new_event(manual_reset: bool, signaled: bool) -> Object {
    Object::Event(Event {
        manual_reset,
        signaled,
        refs: 1,
        waiters: Vec::new(),
        granted: Vec::new(),
        pulsed: Vec::new(),
        pulses: 0,
        wait: WaitSlot::new(),
    })
}

/// Log once when a named event could have been shared with another linked process.
pub(super) fn note_xproc_named_event() {
    crate::faked::faked!(
        "kernel32",
        "named events are local to each process (not shared across linked processes)"
    );
}

/// Whether this process has created any named Event object (checked without taking `kernel32::lock()`
/// when spawning a child, since `ResumeThread` starts suspended children while holding the lock).
static HAS_NAMED_EVENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this process currently holds any named Event object (checked when spawning a child).
#[cfg(unix)]
pub(super) fn has_named_event() -> bool {
    HAS_NAMED_EVENT.load(std::sync::atomic::Ordering::Relaxed)
}

fn create_event(name: Option<String>, manual_reset: bool, initial_state: bool) -> HANDLE {
    if name.is_some() {
        HAS_NAMED_EVENT.store(true, std::sync::atomic::Ordering::Relaxed);
        if super::xproc::linked() {
            note_xproc_named_event();
        }
    }
    named(name, is_event, || new_event(manual_reset, initial_state))
}

// Wine: dlls/kernelbase/sync.c CreateEventA (named(): a named object, as NtCreate* opens it)
#[win32_derive::dllexport(nolock)]
pub fn CreateEventA(
    ctx: &mut Context,
    _lpEventAttributes: Ptr<()>,
    bManualReset: bool,
    bInitialState: bool,
    lpName: Ptr<u8>,
) -> HANDLE {
    create_event(name_a(ctx, lpName), bManualReset, bInitialState)
}

// Wine: dlls/kernelbase/sync.c CreateEventW (named(): a named object, as NtCreate* opens it)
#[win32_derive::dllexport(nolock)]
pub fn CreateEventW(
    ctx: &mut Context,
    _lpEventAttributes: Ptr<()>,
    bManualReset: bool,
    bInitialState: bool,
    lpName: Ptr<u16>,
) -> HANDLE {
    create_event(name_w(ctx, lpName), bManualReset, bInitialState)
}

/// Change an event's state; false if `h` isn't one. If `wake`, prepare a per-object `WakePlan`
/// while holding `kernel32::lock()` and return it to fire after the lock drops.
fn set_event_wake(h: HANDLE, wake: bool, f: impl FnOnce(&mut Event, &[u32])) -> (bool, WakePlan) {
    let k = lock();
    let key = k.objects.resolve(h);
    wake_event(k, key, wake, f)
}

/// set_event_wake of the event kept under `key`, under the lock `k`.
fn wake_event(
    mut k: super::state::Lock,
    key: HANDLE,
    wake: bool,
    f: impl FnOnce(&mut Event, &[u32]),
) -> (bool, WakePlan) {
    let suspended = suspended_threads(&k);
    let (ok, plan) = match k.objects.object_mut(key) {
        Some(Object::Event(e)) => {
            f(e, &suspended);
            let plan = if wake {
                // For an auto-reset event with a single direct waiter, wake just that one; with
                // multiple waiters, wake all on THIS event so the specifically granted tid is
                // guaranteed to wake (still isolated from unrelated events).
                let count = if !e.manual_reset && e.wait.notify.waiter_count() <= 1 {
                    1
                } else {
                    u32::MAX
                };
                e.wait.prepare_wake(count)
            } else {
                WakePlan::default()
            };
            (true, plan)
        }
        _ => (false, WakePlan::default()),
    };
    drop(k);
    if !ok {
        set_last_error(ERROR_INVALID_HANDLE);
    }
    (ok, plan)
}

/// SetEvent from winapi's own code (DirectInput's SetEventNotification): false if `h` isn't an
/// event.
pub fn signal_event(h: HANDLE) -> bool {
    let (ok, plan) = set_event_wake(h, true, Event::set);
    if ok {
        plan.fire();
        maybe_gil_signal();
    }
    ok
}

/// What a pending request keeps of its event `h` (0: none): the number of the event's object, for
/// `signal_event_object`. The event is then set also when `h` itself was closed and a duplicate
/// is left, as Windows' requests hold the object.
pub(super) fn event_object(h: u32) -> u32 {
    if h == 0 {
        return 0;
    }
    lock().objects.resolve(HANDLE::from_raw(h)).to_raw()
}

/// signal_event of the event object `key` (`event_object`), if any handle of it is still open.
pub(super) fn signal_event_object(key: u32) -> bool {
    let (ok, plan) = wake_event(lock(), HANDLE::from_raw(key), true, Event::set);
    if ok {
        plan.fire();
        maybe_gil_signal();
    }
    ok
}

// Wine: dlls/kernelbase/sync.c SetEvent (NtSetEvent), server/event.c set_event (wake_up: an
// auto-reset event's signal goes to one waiter, which consumes it)
#[win32_derive::dllexport(nolock)]
pub fn SetEvent(_ctx: &mut Context, hEvent: HANDLE) -> bool {
    let (ok, plan) = set_event_wake(hEvent, true, Event::set);
    if ok {
        plan.fire();
        maybe_gil_signal();
    }
    ok
}

/// Whether `h` is an auto-reset event that is set (None: not an auto-reset event): for winmm's
/// WOM_DONE hand-over (issue 1648), which waits only on auto-reset events, since only there do
/// two sets before the waiter runs merge into one wake-up.
pub fn auto_event_is_set(h: HANDLE) -> Option<bool> {
    match lock().objects.get_mut(h) {
        Some(Object::Event(e)) if !e.manual_reset => Some(e.signaled),
        _ => None,
    }
}

// Wine: dlls/kernelbase/sync.c ResetEvent (NtResetEvent), server/event.c reset_event
#[win32_derive::dllexport(nolock)]
pub fn ResetEvent(_ctx: &mut Context, hEvent: HANDLE) -> bool {
    set_event_wake(hEvent, false, |e, _| e.signaled = false).0
}

/// Let the threads waiting now go (all of them, or one for an auto-reset event) and leave it
/// reset: Event::pulse hands each a grant, which its wait claims however late it runs.
// Wine: dlls/kernelbase/sync.c PulseEvent (NtPulseEvent), server/event.c event_op PULSE_EVENT
// (set_event then reset_event)
#[win32_derive::dllexport(nolock)]
pub fn PulseEvent(_ctx: &mut Context, hEvent: HANDLE) -> bool {
    let (ok, plan) = set_event_wake(hEvent, true, Event::pulse);
    if ok {
        plan.fire();
        maybe_gil_signal();
    }
    crate::gil::yield_now();
    ok
}

fn new_mutex(owner: u32) -> Object {
    if owner != 0 {
        crate::kernel32::lock_taken();
    }
    Object::Mutex(Mutex {
        owner,
        count: (owner != 0) as u32,
        refs: 1,
        abandoned: false,
        wait: WaitSlot::new(),
    })
}

// Wine: dlls/kernelbase/sync.c CreateMutexA (named(): a named object, as NtCreate* opens it)
#[win32_derive::dllexport(nolock)]
pub fn CreateMutexA(
    ctx: &mut Context,
    _lpMutexAttributes: Ptr<()>,
    bInitialOwner: bool,
    lpName: Ptr<u8>,
) -> HANDLE {
    let owner = if bInitialOwner { ctx.thread_id } else { 0 };
    named(name_a(ctx, lpName), is_mutex, || new_mutex(owner))
}

// Wine: dlls/kernelbase/sync.c CreateMutexW (named(): a named object, as NtCreate* opens it)
#[win32_derive::dllexport(nolock)]
pub fn CreateMutexW(
    ctx: &mut Context,
    _lpMutexAttributes: Ptr<()>,
    bInitialOwner: bool,
    lpName: Ptr<u16>,
) -> HANDLE {
    let owner = if bInitialOwner { ctx.thread_id } else { 0 };
    named(name_w(ctx, lpName), is_mutex, || new_mutex(owner))
}

#[win32_derive::dllexport(nolock)]
pub fn ReleaseMutex(ctx: &mut Context, hMutex: HANDLE) -> bool {
    // Wine: dlls/kernelbase/sync.c ReleaseMutex (NtReleaseMutant): a mutex this thread
    // doesn't own is STATUS_MUTANT_NOT_OWNED (ERROR_NOT_OWNER); a handle that isn't a mutex
    // is ERROR_INVALID_HANDLE.
    let res = {
        let mut k = lock();
        match k.objects.get_mut(hMutex) {
            Some(Object::Mutex(m)) if m.owner == ctx.thread_id && m.count > 0 => {
                m.count -= 1;
                if m.count == 0 {
                    m.owner = 0;
                    Ok(Some(m.wait.prepare_wake(1)))
                } else {
                    Ok(None)
                }
            }
            Some(Object::Mutex(_)) => Err(ERROR_NOT_OWNER),
            _ => Err(ERROR_INVALID_HANDLE),
        }
    };
    match res {
        Err(e) => {
            set_last_error(e);
            false
        }
        Ok(wake) => {
            crate::kernel32::lock_left();
            if let Some(plan) = wake {
                plan.fire();
                maybe_gil_signal();
            }
            true
        }
    }
}

/// Wine: dlls/ntdll/unix/sync.c NtCreateSemaphore: a maximum below 1, or an initial count
/// below 0 or above the maximum, is STATUS_INVALID_PARAMETER (counts are LONGs).
fn semaphore_counts_valid(initial: u32, max: u32) -> bool {
    let (initial, max) = (initial as i32, max as i32);
    max > 0 && initial >= 0 && initial <= max
}

fn new_semaphore(initial: u32, max: u32) -> Object {
    Object::Semaphore(Semaphore {
        count: initial,
        max,
        refs: 1,
        wait: WaitSlot::new(),
    })
}

// Wine: dlls/kernel32/sync.c CreateSemaphoreA (named(): a named object, as NtCreate* opens it)
#[win32_derive::dllexport(nolock)]
pub fn CreateSemaphoreA(
    ctx: &mut Context,
    _lpSemaphoreAttributes: Ptr<()>,
    lInitialCount: u32,
    lMaximumCount: u32,
    lpName: Ptr<u8>,
) -> HANDLE {
    if !semaphore_counts_valid(lInitialCount, lMaximumCount) {
        set_last_error(ERROR_INVALID_PARAMETER);
        return HANDLE::null();
    }
    named(name_a(ctx, lpName), is_semaphore, || {
        new_semaphore(lInitialCount, lMaximumCount)
    })
}

// Wine: dlls/kernelbase/sync.c CreateSemaphoreW (named(): a named object, as NtCreate* opens it)
#[win32_derive::dllexport(nolock)]
pub fn CreateSemaphoreW(
    ctx: &mut Context,
    _lpSemaphoreAttributes: Ptr<()>,
    lInitialCount: u32,
    lMaximumCount: u32,
    lpName: Ptr<u16>,
) -> HANDLE {
    if !semaphore_counts_valid(lInitialCount, lMaximumCount) {
        set_last_error(ERROR_INVALID_PARAMETER);
        return HANDLE::null();
    }
    named(name_w(ctx, lpName), is_semaphore, || {
        new_semaphore(lInitialCount, lMaximumCount)
    })
}

/// Whether `h` is an alias (an Open* handle with less than all access) without `right`: the
/// call fails with ERROR_ACCESS_DENIED, as Wine's server get_handle_obj(handle, right) does.
fn alias_denies(h: HANDLE, right: u32) -> bool {
    let denied = lock()
        .objects
        .alias_access(h)
        .is_some_and(|a| a & right == 0);
    if denied {
        set_last_error(ERROR_ACCESS_DENIED);
    }
    denied
}

const SEMAPHORE_MODIFY_STATE: u32 = 0x0002;
const TIMER_MODIFY_STATE: u32 = 0x0002;

// Wine: dlls/kernelbase/sync.c ReleaseSemaphore (server/semaphore.c release_semaphore needs
// SEMAPHORE_MODIFY_STATE)
#[win32_derive::dllexport(nolock)]
pub fn ReleaseSemaphore(
    ctx: &mut Context,
    hSemaphore: HANDLE,
    lReleaseCount: u32,
    lpPreviousCount: Ptr<u32>,
) -> bool {
    if alias_denies(hSemaphore, SEMAPHORE_MODIFY_STATE) {
        return false;
    }
    let res = {
        let mut k = lock();
        match k.objects.get_mut(hSemaphore) {
            Some(Object::Semaphore(s)) => {
                if s.count as u64 + lReleaseCount as u64 > s.max as u64 {
                    Err(ERROR_TOO_MANY_POSTS)
                } else {
                    let prev = s.count;
                    s.count += lReleaseCount;
                    Ok((prev, s.wait.prepare_wake(lReleaseCount)))
                }
            }
            _ => Err(ERROR_INVALID_HANDLE),
        }
    };
    match res {
        Err(e) => {
            set_last_error(e);
            false
        }
        Ok((prev, plan)) => {
            if lpPreviousCount.addr != 0 {
                ctx.memory.write::<u32>(lpPreviousCount.addr, prev);
            }
            plan.fire();
            maybe_gil_signal();
            true
        }
    }
}

/// Thread `handle` (id `tid`) ended with `code`: signal it, let go of the mutexes it owned
/// (abandoned), and drop the thread's own handle to it.
pub fn thread_ended(handle: HANDLE, tid: u32, code: u32) {
    crate::bot::note_exit(tid, code);
    let mut wakes: Vec<WakePlan> = Vec::new();
    let mut k = lock();
    for (_, obj) in k.objects.iter_mut() {
        if let Object::Mutex(m) = obj {
            if m.owner == tid {
                m.owner = 0;
                m.count = 0;
                m.abandoned = true;
                wakes.push(m.wait.prepare_wake(1));
            }
        }
    }
    let last = match k.objects.object_mut(handle) {
        Some(Object::Thread(t)) => {
            t.exit_code = Some(code);
            t.lower();
            wakes.push(t.wait.prepare_wake(u32::MAX));
            t.refs -= 1;
            t.refs == 0
        }
        _ => false,
    };
    if last {
        k.objects.remove(handle);
    }
    drop(k);
    for w in wakes {
        w.fire();
    }
    maybe_gil_signal();
}

// ---- Waitable timers

// Wine: dlls/kernel32/sync.c CreateWaitableTimerA (named(): a named object, as NtCreate* opens it)
#[win32_derive::dllexport(nolock)]
pub fn CreateWaitableTimerA(
    ctx: &mut Context,
    _lpTimerAttributes: u32,
    bManualReset: bool,
    lpTimerName: u32,
) -> HANDLE {
    let name = name_a(ctx, Ptr::new(lpTimerName));
    named(name, is_timer, || {
        Object::Timer(Timer {
            manual_reset: bManualReset,
            signaled: false,
            due: None,
            period: 0,
            refs: 1,
            wait: WaitSlot::new(),
        })
    })
}

/// SetWaitableTimer: the due time is FILETIME units, negative for relative ones, positive an
/// absolute UTC time (against GetSystemTimeAsFileTime's clock); `lPeriod` in ms. Completion
/// routines aren't supported (none was seen).
// Wine: dlls/kernelbase/sync.c SetWaitableTimer (NtSetTimer; its completion routine, an APC,
// isn't queued here: faked)
#[win32_derive::dllexport(nolock)]
pub fn SetWaitableTimer(
    ctx: &mut Context,
    hTimer: HANDLE,
    lpDueTime: u32,
    lPeriod: i32,
    pfnCompletionRoutine: u32,
    _lpArgToCompletionRoutine: u32,
    _fResume: bool,
) -> bool {
    let due = ctx.memory.read::<i64>(lpDueTime);
    if pfnCompletionRoutine != 0 {
        crate::faked::faked!(
            "kernel32",
            "SetWaitableTimer: the completion routine (an APC) isn't queued"
        );
    }
    // Wine: dlls/kernelbase/sync.c SetWaitableTimer -> NtSetTimer: a negative due time is
    // relative (100 ns units), a positive one an absolute FILETIME (UTC); one already past
    // fires at once. In ms from now: at most i32::MAX (the timer's due is compared as a signed
    // difference), so even i64::MIN doesn't overflow.
    let ticks = if due < 0 {
        due.unsigned_abs()
    } else {
        // Now as a FILETIME (GetSystemTimeAsFileTime's clock: host wall clock).
        let (ms_1970, _) = host::wall_clock();
        let now = ((ms_1970 / 1000.0 + 11_644_473_600.0) * 1e7) as u64;
        (due as u64).saturating_sub(now)
    };
    let ms = ticks.checked_div(10_000).unwrap_or(0).min(i32::MAX as u64) as u32;
    // (server/timer.c set_timer needs TIMER_MODIFY_STATE)
    if alias_denies(hTimer, TIMER_MODIFY_STATE) {
        return false;
    }
    let mut k = lock();
    match k.objects.get_mut(hTimer) {
        Some(Object::Timer(t)) => {
            t.signaled = false;
            t.due = Some(host::host().time().wrapping_add(ms));
            t.period = lPeriod.max(0) as u32;
            let plan = t.wait.prepare_wake(u32::MAX);
            drop(k);
            // A thread already waiting on the timer computed its wake time from the old due
            // time (none, for a timer never set): wake it to recompute (issue 1076).
            plan.fire();
            maybe_gil_signal();
            true
        }
        _ => {
            set_last_error(ERROR_INVALID_HANDLE);
            false
        }
    }
}

/// CancelWaitableTimer: the timer stops (its state stays). Wine: dlls/kernelbase/sync.c
/// CancelWaitableTimer -> NtCancelTimer: a handle that isn't a timer is ERROR_INVALID_HANDLE
/// (issue 1076).
// Wine: dlls/kernelbase/sync.c CancelWaitableTimer
#[win32_derive::dllexport(nolock)]
pub fn CancelWaitableTimer(_ctx: &mut Context, hTimer: HANDLE) -> bool {
    // (server/timer.c cancel_timer needs TIMER_MODIFY_STATE)
    if alias_denies(hTimer, TIMER_MODIFY_STATE) {
        return false;
    }
    let mut k = lock();
    match k.objects.get_mut(hTimer) {
        Some(Object::Timer(t)) => {
            t.due = None;
            let plan = t.wait.prepare_wake(u32::MAX);
            drop(k);
            plan.fire();
            maybe_gil_signal(); // waiters recompute their wake time (see SetWaitableTimer)
            true
        }
        _ => {
            drop(k);
            set_last_error(ERROR_INVALID_HANDLE);
            false
        }
    }
}

#[cfg(test)]
mod edge_tests {
    use super::*;

    /// SetWaitableTimer with the most negative due time (i64::MIN, whose negation overflows)
    /// or any other: no panic, the timer is set.
    #[test]
    fn waitable_timer_extreme_due_times() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::waitable_timer_extreme_due_times"),
            || {
                let mut ctx = crate::test_util::context();
                crate::kernel32::init_state(0, 0..0);
                let t = CreateWaitableTimerA(&mut ctx, 0, false, 0);
                for due in [i64::MIN, -1, 0, i64::MAX] {
                    ctx.memory.write::<i64>(0x2000, due);
                    assert!(
                        SetWaitableTimer(&mut ctx, t, 0x2000, -5, 0, 0, false),
                        "{due}"
                    );
                }
            },
        );
    }
}

#[cfg(test)]
mod wait_ref_tests {
    use super::*;
    use crate::test_util::context;

    /// A wait holds a reference on each object it waits on and gives it back (issue 0670): the
    /// object outlives a CloseHandle made during the wait and is gone after the last one.
    #[test]
    fn wait_holds_and_returns_a_reference() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::wait_holds_and_returns_a_reference"),
            || {
                let mut ctx = context();
                crate::kernel32::init_state(0x40_0000, 0..0);
                let h = CreateEventA(&mut ctx, crate::Ptr::new(0), true, true, crate::Ptr::new(0));
                let refs = |h| lock().objects.get_mut(h).and_then(Object::refs).copied();
                let before = refs(h);
                assert_eq!(WaitForSingleObject(&mut ctx, h, 0), WAIT_OBJECT_0);
                assert_eq!(refs(h), before);
                // During a wait the waiter's reference keeps the object through a close.
                add_ref(h); // as wait_handles_ex does
                close(h);
                assert!(lock().objects.object(h).is_some());
                release(h);
                assert!(lock().objects.object(h).is_none());
            },
        );
    }

    /// Issue 0670 as msvcrt's _beginthread meets it: another thread closes the waited handle
    /// (as _endthread does) and then signals the object through a duplicate, which it closes
    /// too, all during a wait. The waiter's own
    /// reference keeps the object, so the wait sees the signal (WAIT_OBJECT_0); without it the
    /// object would be gone and the wait would fail (Wine 12: msvcrt_batch7's "wait on running
    /// _beginthread handle=0").
    #[test]
    fn close_during_a_wait_keeps_the_object() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::close_during_a_wait_keeps_the_object"),
            || {
                let mut ctx = context();
                crate::kernel32::init_state(0x40_0000, 0..0);
                let h = CreateEventA(
                    &mut ctx,
                    crate::Ptr::new(0),
                    true,
                    false,
                    crate::Ptr::new(0),
                );
                let me = u32::MAX; // GetCurrentProcess()
                assert!(crate::kernel32::DuplicateHandle(
                    &mut ctx,
                    me,
                    h.to_raw(),
                    me,
                    0x2000,
                    0,
                    false,
                    2 // DUPLICATE_SAME_ACCESS
                ));
                let dup = HANDLE::from_raw(ctx.memory.read::<u32>(0x2000));
                let tid = ctx.thread_id;
                let (closer, _) =
                    lock().create_thread(&mut ctx, "closer".into(), false, move |ctx| {
                        // Not before the other thread waits: it may start first.
                        while !test_event_waiters(h).contains(&tid) {
                            crate::kernel32::Sleep(ctx, 1);
                        }
                        assert!(crate::kernel32::CloseHandle(ctx, h));
                        assert!(SetEvent(ctx, dup));
                        assert!(crate::kernel32::CloseHandle(ctx, dup));
                    });
                assert_eq!(WaitForSingleObject(&mut ctx, h, INFINITE), WAIT_OBJECT_0);
                // The other thread may still hold its duplicate: it closes that after SetEvent.
                assert_eq!(
                    WaitForSingleObject(&mut ctx, closer, INFINITE),
                    WAIT_OBJECT_0
                );
                // No handle and no waiter is left: the event is gone now.
                assert!(lock().objects.object(h).is_none());
            },
        );
    }
}

#[cfg(test)]
#[path = "tests_pulse_event.rs"]
mod tests_pulse_event;

/// Tests: thread `tid` registered as a waiter on event `h`, as another thread's blocked wait
/// is.
#[cfg(test)]
pub(crate) fn test_register_waiter(tid: u32, h: HANDLE) {
    if let Some(Object::Event(e)) = lock().objects.get_mut(h)
        && !e.waiters.contains(&tid)
    {
        e.waiters.push(tid);
    }
}

/// Tests: the threads registered as blocked waiters on event `h` (Event::waiters), in the order
/// they blocked. A test orders its threads by this instead of a Sleep (issue 2133).
#[cfg(test)]
pub(crate) fn test_event_waiters(h: HANDLE) -> Vec<u32> {
    match lock().objects.get(h) {
        Some(Object::Event(e)) => e.waiters.clone(),
        _ => Vec::new(),
    }
}

/// Tests: whether event `h` handed thread `tid` a grant (taken).
#[cfg(test)]
pub(crate) fn test_take_grant(tid: u32, h: HANDLE) -> bool {
    match lock().objects.get_mut(h) {
        Some(Object::Event(e)) => e.take_grant(tid).is_some(),
        _ => false,
    }
}

#[cfg(test)]
#[path = "tests_wait_review.rs"]
mod tests_wait_review;
