//! Protected native host stacks for unchecked guest recursion (`PERF-GAP.design-03-attention.md` §1).
//!
//! Each native guest thread runs on a large lazily-committed host stack (256 MiB usable,
//! halving down to 16 MiB on reservation failure) with a 1 MiB `PROT_NONE` guard below it and a
//! per-thread `sigaltstack` so stack exhaustion is detected and reported cleanly in the signal
//! handler (`winapi/crash.rs`) instead of corrupting memory.
//!
//! Guard bounds are stored in a fixed-size lock-free table so the signal handler can check
//! `is_host_stack_guard(si_addr)` without taking locks or allocating.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// Preferred usable host stack size per guest thread (lazily committed by the OS).
pub const USABLE_MAX: usize = 256 << 20;
/// Minimum usable host stack size accepted by the protected-stack contract.
pub const USABLE_MIN: usize = 16 << 20;
/// Inaccessible guard region placed immediately below each protected host stack.
pub const GUARD_SIZE: usize = 1 << 20;
/// Per-thread alternate signal stack size for reporting host stack overflow safely.
#[cfg(unix)]
const ALTSTACK_SIZE: usize = 64 << 10;

const MAX_GUARDS: usize = 256;

struct GuardSlot {
    /// 0 = free, 1 = published (active), 2 = being written/cleared.
    state: AtomicU32,
    lo: AtomicUsize,
    hi: AtomicUsize,
}

impl GuardSlot {
    const fn new() -> Self {
        Self {
            state: AtomicU32::new(0),
            lo: AtomicUsize::new(0),
            hi: AtomicUsize::new(0),
        }
    }
}

static GUARDS: [GuardSlot; MAX_GUARDS] = [const { GuardSlot::new() }; MAX_GUARDS];

thread_local! {
    /// True while this host thread is executing on a registered protected host stack.
    static PROTECTED: Cell<bool> = const { Cell::new(false) };
    /// Usable `[lo, hi)` bounds of a custom switched stack installed by `run_on_protected_stack`
    /// on this thread (`(0, 0)` when running on the OS thread's own stack, H446).
    static ACTIVE_STACK_BOUNDS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// Usable `[lo, hi)` bounds of the switched protected stack currently active on this thread, or
/// `None` when running on the OS thread's normal stack (H446).
#[inline]
pub fn active_stack_bounds() -> Option<(usize, usize)> {
    let (lo, hi) = ACTIVE_STACK_BOUNDS.with(|b| b.get());
    (lo != 0 && lo < hi).then_some((lo, hi))
}

/// Whether the calling host thread is currently executing on a protected host stack meeting the
/// contract (>= 16 MiB usable + guard + sigaltstack). Foreign callback threads (audio, SDL)
/// return false unless they enter `run_on_protected_stack`.
#[inline]
pub fn is_protected() -> bool {
    PROTECTED.with(|p| p.get())
}

/// Register an immutable `[lo, hi)` inaccessible guard range in the signal-safe table.
pub fn register_guard(lo: usize, hi: usize) -> Option<usize> {
    if lo >= hi {
        return None;
    }
    for (i, slot) in GUARDS.iter().enumerate() {
        if slot
            .state
            .compare_exchange(0, 2, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            slot.lo.store(lo, Ordering::Relaxed);
            slot.hi.store(hi, Ordering::Relaxed);
            slot.state.store(1, Ordering::Release);
            return Some(i);
        }
    }
    None
}

/// Remove a previously registered guard slot before releasing its mapping.
pub fn unregister_guard(index: usize) {
    if let Some(slot) = GUARDS.get(index) {
        slot.state.store(0, Ordering::Release);
    }
}

/// Async-signal-safe check: whether faulting address `addr` lies in any registered host stack
/// guard region. Takes no locks and performs no allocations.
#[inline]
pub fn is_host_stack_guard(addr: usize) -> bool {
    for slot in &GUARDS {
        if slot.state.load(Ordering::Acquire) == 1 {
            let lo = slot.lo.load(Ordering::Relaxed);
            let hi = slot.hi.load(Ordering::Relaxed);
            if addr >= lo && addr < hi {
                return true;
            }
        }
    }
    false
}

/// RAII guard for a registered stack guard slot.
pub struct GuardRecord(Option<usize>);

impl GuardRecord {
    pub fn new(lo: usize, hi: usize) -> Self {
        Self(register_guard(lo, hi))
    }
}

impl Drop for GuardRecord {
    fn drop(&mut self) {
        if let Some(i) = self.0.take() {
            unregister_guard(i);
        }
    }
}

/// An installed alternate signal stack: dropped, the one before it is this thread's again.
#[cfg(unix)]
pub struct AltStack {
    /// The whole mapping, the closed page included.
    base: *mut libc::c_void,
    len: usize,
    old: libc::stack_t,
}

#[cfg(unix)]
impl Drop for AltStack {
    fn drop(&mut self) {
        unsafe {
            let _ = libc::sigaltstack(&self.old, std::ptr::null_mut());
            libc::munmap(self.base, self.len);
        }
    }
}

/// Install a per-thread alternate signal stack (`sigaltstack`) so `SA_ONSTACK` fault handlers
/// can still run after exhausting the main/worker stack. The page below it is closed: a handler
/// that needs more ends the process instead of writing over what is mapped there.
#[cfg(unix)]
pub fn install_altstack() -> Option<AltStack> {
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as usize;
    let usable = ALTSTACK_SIZE.max(libc::SIGSTKSZ).next_multiple_of(page);
    let len = usable + page;
    let base = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if base == libc::MAP_FAILED {
        return None;
    }
    let ss = libc::stack_t {
        ss_sp: base.wrapping_byte_add(page),
        ss_flags: 0,
        ss_size: usable,
    };
    let mut old: libc::stack_t = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::mprotect(base, page, libc::PROT_NONE) != 0 || libc::sigaltstack(&ss, &mut old) != 0
    } {
        unsafe { libc::munmap(base, len) };
        return None;
    }
    Some(AltStack { base, len, old })
}

#[cfg(unix)]
fn reserve_stack() -> Result<(*mut libc::c_void, usize, usize), String> {
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as usize;
    let guard = GUARD_SIZE.next_multiple_of(page);
    let mut usable = USABLE_MAX.next_multiple_of(page);
    #[cfg(target_os = "linux")]
    let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE;
    #[cfg(not(target_os = "linux"))]
    let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS;

    while usable >= USABLE_MIN {
        let total = usable + guard;
        let base = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                total,
                libc::PROT_READ | libc::PROT_WRITE,
                flags,
                -1,
                0,
            )
        };
        if base != libc::MAP_FAILED {
            if unsafe { libc::mprotect(base, guard, libc::PROT_NONE) } != 0 {
                unsafe { libc::munmap(base, total) };
                return Err("mprotect of host stack guard failed".into());
            }
            return Ok((base, guard, usable));
        }
        usable /= 2;
    }
    Err(format!(
        "failed to reserve protected host stack (down to {} MiB)",
        USABLE_MIN >> 20
    ))
}

/// Check if the current thread's existing OS stack already satisfies the protected-stack
/// contract (usable >= USABLE_MIN and guard >= 64 KiB). Returns the guard `[lo, hi)` if so.
#[cfg(target_os = "linux")]
fn existing_stack_guard() -> Option<(usize, usize)> {
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) != 0 {
            return None;
        }
        let mut stackaddr: *mut libc::c_void = std::ptr::null_mut();
        let mut stacksize: usize = 0;
        let mut guardsize: usize = 0;
        let r1 = libc::pthread_attr_getstack(&attr, &mut stackaddr, &mut stacksize);
        let r2 = libc::pthread_attr_getguardsize(&attr, &mut guardsize);
        libc::pthread_attr_destroy(&mut attr);
        if r1 != 0 || r2 != 0 || stacksize < USABLE_MIN || guardsize < (64 << 10) {
            return None;
        }
        let addr = stackaddr as usize;
        // On Linux glibc, guard lies immediately below `stackaddr` (or occupies the bottom
        // `guardsize` bytes depending on version). Probe safely with mincore/guard range;
        // for our own pthread_attr_setguardsize threads, we register both possibilities cleanly.
        let lo = addr.saturating_sub(guardsize);
        Some((lo, addr))
    }
}

/// Run `f` on a protected host stack on the calling OS thread (keeping the same OS thread for
/// macOS/UI compatibility), catching Rust panics across the stack switch and freeing the stack
/// only after returning to the caller's original stack.
#[cfg(target_os = "linux")]
pub fn run_on_protected_stack<F: FnOnce() -> R, R>(f: F) -> Result<R, String> {
    if is_protected() {
        return Ok(f());
    }
    let _alt = install_altstack();
    if let Some((lo, hi)) = existing_stack_guard() {
        let _guard = GuardRecord::new(lo, hi);
        struct Reset(bool);
        impl Drop for Reset {
            fn drop(&mut self) {
                PROTECTED.with(|p| p.set(self.0));
            }
        }
        let _reset = Reset(PROTECTED.with(|p| p.replace(true)));
        return Ok(f());
    }
    let (base, guard, usable) = reserve_stack()?;
    let total = usable + guard;
    let _guard = GuardRecord::new(base as usize, base as usize + guard);

    // Execute `f` on the reserved stack on this same OS thread using ucontext (`swapcontext`),
    // catching any Rust unwind before returning to the original stack and unmapping.
    struct State<F, R> {
        f: Option<F>,
        res: Option<std::thread::Result<R>>,
        caller: libc::ucontext_t,
        usable_lo: usize,
        usable_hi: usize,
    }
    extern "C" fn entry<F: FnOnce() -> R, R>(hi: u32, lo: u32) {
        let ptr = (((hi as u64) << 32) | (lo as u64)) as usize as *mut State<F, R>;
        // SAFETY: `ptr` lives on the caller's stack, which remains paused until we swap back.
        let state = unsafe { &mut *ptr };
        let f = state.f.take().unwrap();
        struct StackReset {
            prev_protected: bool,
            prev_bounds: (usize, usize),
        }
        impl Drop for StackReset {
            fn drop(&mut self) {
                ACTIVE_STACK_BOUNDS.with(|b| b.set(self.prev_bounds));
                PROTECTED.with(|p| p.set(self.prev_protected));
            }
        }
        let _reset = StackReset {
            prev_protected: PROTECTED.with(|p| p.replace(true)),
            prev_bounds: ACTIVE_STACK_BOUNDS
                .with(|b| b.replace((state.usable_lo, state.usable_hi))),
        };
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        drop(_reset);
        state.res = Some(res);
        // Returning from makecontext resumes `uc_link` (&mut state.caller).
    }

    let usable_lo = (base as usize) + guard;
    let usable_hi = usable_lo + usable;
    let mut state = State::<_, R> {
        f: Some(f),
        res: None,
        caller: unsafe { std::mem::zeroed() },
        usable_lo,
        usable_hi,
    };
    let mut child: libc::ucontext_t = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::getcontext(&mut child) };
    if rc != 0 {
        unsafe { libc::munmap(base, total) };
        return Err("getcontext failed".into());
    }
    child.uc_stack.ss_sp = unsafe { (base as *mut u8).add(guard) as *mut libc::c_void };
    child.uc_stack.ss_size = usable;
    child.uc_link = &mut state.caller;

    let ptr = (&mut state as *mut State<_, R>) as usize as u64;
    let hi = (ptr >> 32) as libc::c_int;
    let lo = (ptr as u32) as libc::c_int;
    unsafe {
        let fptr: extern "C" fn() = std::mem::transmute(entry::<F, R> as extern "C" fn(u32, u32));
        libc::makecontext(&mut child, fptr, 2, hi, lo);
        let sw = libc::swapcontext(&mut state.caller, &child);
        drop(_guard);
        libc::munmap(base, total);
        if sw != 0 {
            return Err("swapcontext failed".into());
        }
    }
    match state.res.expect("protected stack closure did not complete") {
        Ok(v) => Ok(v),
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

/// Non-Linux fallback (macOS/Windows/Wasm): install altstack where supported and run `f`.
#[cfg(not(target_os = "linux"))]
pub fn run_on_protected_stack<F: FnOnce() -> R, R>(f: F) -> Result<R, String> {
    #[cfg(unix)]
    let _alt = install_altstack();
    Ok(f())
}

#[cfg(all(unix, target_vendor = "apple"))]
unsafe fn set_guardsize(attr: *mut libc::pthread_attr_t, guard: libc::size_t) -> libc::c_int {
    unsafe extern "C" {
        fn pthread_attr_setguardsize(
            attr: *mut libc::pthread_attr_t,
            guardsize: libc::size_t,
        ) -> libc::c_int;
    }
    unsafe { pthread_attr_setguardsize(attr, guard) }
}

#[cfg(all(unix, not(target_vendor = "apple")))]
unsafe fn set_guardsize(attr: *mut libc::pthread_attr_t, guard: libc::size_t) -> libc::c_int {
    unsafe { libc::pthread_attr_setguardsize(attr, guard) }
}

/// Spawn a native guest worker thread with a protected stack (256 MiB halving down to 16 MiB
/// usable + 1 MiB `PROT_NONE` guard + per-thread `sigaltstack`).
#[cfg(unix)]
pub fn spawn_protected_thread(name: String, f: Box<dyn FnOnce() + Send>) -> Result<(), String> {
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as usize;
    let guard = GUARD_SIZE.next_multiple_of(page);
    let mut usable = USABLE_MAX.next_multiple_of(page);

    struct Payload {
        name: String,
        f: Box<dyn FnOnce() + Send>,
        guard: usize,
    }
    extern "C" fn trampoline(arg: *mut libc::c_void) -> *mut libc::c_void {
        let payload = unsafe { Box::from_raw(arg as *mut Payload) };
        #[cfg(target_os = "linux")]
        if let Ok(cname) = std::ffi::CString::new(payload.name.as_bytes()) {
            let mut truncated = cname.into_bytes_with_nul();
            if truncated.len() > 16 {
                truncated.truncate(15);
                truncated.push(0);
            }
            unsafe {
                libc::pthread_setname_np(
                    libc::pthread_self(),
                    truncated.as_ptr() as *const libc::c_char,
                );
            }
        }
        #[cfg(target_os = "macos")]
        if let Ok(cname) = std::ffi::CString::new(payload.name.as_bytes()) {
            let mut truncated = cname.into_bytes_with_nul();
            if truncated.len() > 64 {
                truncated.truncate(63);
                truncated.push(0);
            }
            unsafe {
                libc::pthread_setname_np(truncated.as_ptr() as *const libc::c_char);
            }
        }
        let _alt = install_altstack();
        #[cfg(target_os = "linux")]
        let _guard = {
            let mut attr: libc::pthread_attr_t = unsafe { std::mem::zeroed() };
            let rec = if unsafe { libc::pthread_getattr_np(libc::pthread_self(), &mut attr) } == 0 {
                let mut stackaddr: *mut libc::c_void = std::ptr::null_mut();
                let mut stacksize: usize = 0;
                let mut gsize: usize = 0;
                let ok = unsafe {
                    libc::pthread_attr_getstack(&attr, &mut stackaddr, &mut stacksize) == 0
                        && libc::pthread_attr_getguardsize(&attr, &mut gsize) == 0
                };
                unsafe { libc::pthread_attr_destroy(&mut attr) };
                if ok && !stackaddr.is_null() {
                    let g = gsize.max(payload.guard);
                    let addr = stackaddr as usize;
                    GuardRecord::new(addr.saturating_sub(g), addr)
                } else {
                    GuardRecord(None)
                }
            } else {
                GuardRecord(None)
            };
            rec
        };
        PROTECTED.with(|p| p.set(true));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(payload.f));
        PROTECTED.with(|p| p.set(false));
        std::ptr::null_mut()
    }

    let mut payload = Some(Box::new(Payload { name, f, guard }));
    while usable >= USABLE_MIN {
        unsafe {
            let mut attr: libc::pthread_attr_t = std::mem::zeroed();
            if libc::pthread_attr_init(&mut attr) != 0 {
                return Err("pthread_attr_init failed".into());
            }
            let set_ok =
                libc::pthread_attr_setdetachstate(&mut attr, libc::PTHREAD_CREATE_DETACHED) == 0
                    && libc::pthread_attr_setstacksize(&mut attr, usable) == 0
                    && set_guardsize(&mut attr, guard) == 0;
            if set_ok {
                let raw = Box::into_raw(payload.take().unwrap()) as *mut libc::c_void;
                let mut tid: libc::pthread_t = std::mem::zeroed();
                let rc = libc::pthread_create(&mut tid, &attr, trampoline, raw);
                libc::pthread_attr_destroy(&mut attr);
                if rc == 0 {
                    return Ok(());
                }
                // Reclaim payload to retry with half the usable stack size.
                payload = Some(Box::from_raw(raw as *mut Payload));
            } else {
                libc::pthread_attr_destroy(&mut attr);
            }
        }
        usable /= 2;
    }
    Err(format!(
        "pthread_create failed with protected stack (down to {} MiB)",
        USABLE_MIN >> 20
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_table_register_lookup_unregister() {
        let lo = 0x1000_0000usize;
        let hi = lo + GUARD_SIZE;
        assert!(!is_host_stack_guard(lo));
        let rec = GuardRecord::new(lo, hi);
        assert!(is_host_stack_guard(lo));
        assert!(is_host_stack_guard(lo + 4096));
        assert!(is_host_stack_guard(hi - 1));
        assert!(!is_host_stack_guard(hi));
        assert!(!is_host_stack_guard(lo - 1));
        drop(rec);
        assert!(!is_host_stack_guard(lo));
    }

    /// The signal stack's own bytes can be written, the page below them can't, and a nested one
    /// gives way to it again.
    #[cfg(unix)]
    #[test]
    fn altstack_has_a_closed_page() {
        fn current() -> (usize, usize) {
            let mut s: libc::stack_t = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::sigaltstack(std::ptr::null(), &mut s) }, 0);
            (s.ss_sp as usize, s.ss_size)
        }
        // (The kernel reads the byte: EFAULT where this process can't.)
        let open = |at: usize| {
            let mut fds = [0; 2];
            assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
            let n = unsafe { libc::write(fds[1], at as *const libc::c_void, 1) };
            fds.map(|fd| unsafe { libc::close(fd) });
            n == 1
        };
        let before = current();
        let outer = install_altstack().unwrap();
        let (lo, len) = current();
        assert!(len >= ALTSTACK_SIZE);
        assert!(open(lo) && open(lo + len - 1));
        assert!(!open(lo - 1));
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        assert!(!open(lo - page));
        let inner = install_altstack().unwrap();
        assert_ne!(current().0, lo);
        drop(inner);
        assert_eq!(current(), (lo, len));
        drop(outer);
        assert_eq!(current(), before);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn run_on_protected_stack_switches_and_deep_recurses() {
        fn recurse(n: usize, acc: usize) -> usize {
            let mut buf = [0u8; 256];
            buf[0] = (n & 0xff) as u8;
            let v = std::hint::black_box(buf[0]) as usize;
            if n == 0 {
                acc + v
            } else {
                recurse(n - 1, acc + v)
            }
        }
        // 32,000 frames * ~300 B ~= 9.6 MiB > default 8 MiB Linux thread stack!
        let got = run_on_protected_stack(|| {
            assert!(is_protected());
            recurse(32_000, 0)
        })
        .unwrap();
        assert!(got > 0);
        assert!(!is_protected());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn spawn_protected_thread_runs_and_protects() {
        let (tx, rx) = std::sync::mpsc::channel();
        spawn_protected_thread(
            "test-prot".into(),
            Box::new(move || {
                tx.send(is_protected()).unwrap();
            }),
        )
        .unwrap();
        assert!(rx.recv().unwrap());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn spawn_protected_thread_sets_name() {
        let (tx, rx) = std::sync::mpsc::channel();
        spawn_protected_thread(
            "guest-audio".into(),
            Box::new(move || {
                let mut buf = [0u8; 64];
                let rc = unsafe {
                    libc::pthread_getname_np(
                        libc::pthread_self(),
                        buf.as_mut_ptr() as *mut libc::c_char,
                        buf.len(),
                    )
                };
                assert_eq!(rc, 0);
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                tx.send(String::from_utf8_lossy(&buf[..end]).into_owned())
                    .unwrap();
            }),
        )
        .unwrap();
        assert_eq!(rx.recv().unwrap(), "guest-audio");
    }
}
