//! Thread-preserving fork for the test bots (winapi bot.rs; x86-64 Linux with glibc only).
//!
//! fork() copies only the calling thread, and guest threads are host threads (gil.rs). With
//! the bots on (`on`), every guest thread waits through `park`: a futex wait that first saves
//! the thread's callee-saved registers, stack pointer and return address in its `Slot`. `fork`
//! runs once every other registered thread is parked, and in the child each one starts again
//! with a raw clone on its old stack and with its old TLS block (so its thread_locals, and
//! glibc's own view of it, carry over), returning from `park` as if the futex wait had been
//! interrupted (-EINTR): every caller already loops on spurious wake-ups.
//!
//! The fork is the raw system call, not glibc's fork(): glibc's child handler returns the other
//! threads' stacks to its stack cache (free for the next pthread_create) and marks the process
//! single-threaded (malloc then skips its locks); both are wrong once the threads come back.
//! A parked thread holds no libc lock (it parks between calls), so skipping the atfork
//! handlers is safe for it. Threads that never park (not registered: none in a headless run
//! with the bots on) would be lost in the child.
//!
//! Not carried over: rseq registration (only glibc's sched_getcpu reads it) and the robust
//! futex list (Rust's locks aren't robust mutexes).

use std::arch::global_asm;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// Whether the bots run (bot.rs): guest threads register and park, so the process can fork.
static ON: AtomicU32 = AtomicU32::new(0);

pub fn on() -> bool {
    ON.load(Ordering::Relaxed) != 0
}

pub fn enable() {
    ON.store(1, Ordering::Relaxed);
}

/// One parkable thread's saved state. Offsets are used by the assembly below.
#[repr(C)]
pub struct Slot {
    regs: [u64; 6],        // 0: rbx rbp r12 r13 r14 r15
    rsp: u64,              // 48: rsp after `park` returns
    rip: u64,              // 56: return address
    mxcsr: u32,            // 64
    fpucw: u32,            // 68
    pub parked: AtomicU32, // 72: 1 while in the futex wait (state above complete)
    _pad: u32,
    tcb: u64,           // 80: pthread_self() = fs base
    alt: libc::stack_t, // 88: sigaltstack (24 bytes)
    has_alt: u64,       // 112
}

global_asm!(
    ".globl tfork_park",
    // tfork_park(slot rdi, futex rsi, val edx, timeout rcx) -> rax (syscall result)
    "tfork_park:",
    "mov [rdi+0], rbx",
    "mov [rdi+8], rbp",
    "mov [rdi+16], r12",
    "mov [rdi+24], r13",
    "mov [rdi+32], r14",
    "mov [rdi+40], r15",
    "lea rax, [rsp+8]",
    "mov [rdi+48], rax",
    "mov rax, [rsp]",
    "mov [rdi+56], rax",
    "stmxcsr [rdi+64]",
    "fnstcw [rdi+68]",
    "mov dword ptr [rdi+72], 1",
    "mov rbx, rdi",
    "mov rdi, rsi",
    "mov esi, 128", // FUTEX_WAIT | FUTEX_PRIVATE_FLAG
    "mov r10, rcx",
    "mov eax, 202", // SYS_futex
    "syscall",
    "mov dword ptr [rbx+72], 0",
    "mov rbx, [rbx+0]",
    "ret",
    ".globl tfork_clone",
    // tfork_clone(flags rdi, slot rsi, tidptr rdx, tls rcx) -> rax (tid or -errno), in the parent.
    // The child resumes the slot's thread at its `park` return with -EINTR.
    "tfork_clone:",
    "push rbx",
    "mov rbx, rsi",
    "mov rsi, [rbx+48]",
    "mov r10, rdx", // ctid
    "mov r8, rcx",  // tls
    "mov eax, 56",  // SYS_clone(flags, stack, ptid, ctid, tls)
    "syscall",
    "test rax, rax",
    "jz 2f",
    "pop rbx",
    "ret",
    "2:",
    "cmp qword ptr [rbx+112], 0",
    "je 3f",
    "lea rdi, [rbx+88]",
    "xor esi, esi",
    "mov eax, 131", // SYS_sigaltstack
    "syscall",
    "3:",
    "ldmxcsr [rbx+64]",
    "fldcw [rbx+68]",
    "cld",
    "mov dword ptr [rbx+72], 0",
    "mov rbp, [rbx+8]",
    "mov r12, [rbx+16]",
    "mov r13, [rbx+24]",
    "mov r14, [rbx+32]",
    "mov r15, [rbx+40]",
    "mov r11, [rbx+56]",
    "mov rbx, [rbx+0]",
    "mov rax, -4", // -EINTR
    "jmp r11",
);

unsafe extern "C" {
    fn tfork_park(
        slot: *mut Slot,
        futex: *const u32,
        val: u32,
        timeout: *const libc::timespec,
    ) -> i64;
    fn tfork_clone(flags: u64, slot: *mut Slot, tidptr: *mut i32, tls: u64) -> i64;
}

/// Offset of glibc's `struct pthread` tid field from pthread_self(), found by scanning.
static TID_OFF: AtomicUsize = AtomicUsize::new(0);

fn gettid() -> i32 {
    unsafe { libc::syscall(libc::SYS_gettid) as i32 }
}

fn find_tid_offset() -> usize {
    let off = TID_OFF.load(Ordering::Relaxed);
    if off != 0 {
        return off;
    }
    let scan = || {
        let tcb = unsafe { libc::pthread_self() } as *const i32;
        let tid = gettid();
        (16..512)
            .find(|&i| unsafe { tcb.add(i).read() } == tid)
            .map(|i| i * 4)
    };
    let a = scan().expect("tfork: tid not found in struct pthread");
    let b = std::thread::spawn(scan)
        .join()
        .unwrap()
        .expect("tfork: tid not found (thread)");
    assert_eq!(a, b, "tfork: tid offset differs between threads");
    TID_OFF.store(a, Ordering::Relaxed);
    a
}

struct SlotPtr(*mut Slot);
unsafe impl Send for SlotPtr {}

static SLOTS: Mutex<Vec<SlotPtr>> = Mutex::new(Vec::new());

thread_local! {
    static MINE: std::cell::Cell<*mut Slot> = const { std::cell::Cell::new(std::ptr::null_mut()) };
}

/// Make the calling thread parkable (once, at its start; nothing unless `on`).
pub fn register() {
    if !on() {
        return;
    }
    find_tid_offset();
    let mut slot: Box<Slot> = Box::new(unsafe { std::mem::zeroed() });
    slot.tcb = unsafe { libc::pthread_self() } as u64;
    let mut alt: libc::stack_t = unsafe { std::mem::zeroed() };
    if unsafe { libc::sigaltstack(std::ptr::null(), &mut alt) } == 0
        && alt.ss_flags & libc::SS_DISABLE == 0
    {
        slot.alt = alt;
        slot.has_alt = 1;
    }
    let p = Box::into_raw(slot);
    MINE.with(|m| m.set(p));
    SLOTS.lock().unwrap().push(SlotPtr(p));
}

/// The calling thread ends: forget its slot.
pub fn unregister() {
    let p = MINE.with(|m| m.replace(std::ptr::null_mut()));
    if p.is_null() {
        return;
    }
    SLOTS.lock().unwrap().retain(|s| s.0 != p);
    // The slot leaks: a fork in progress may still read it.
}

/// Wait while `*futex == val` (FUTEX_WAIT), at most `timeout`. Spurious returns happen (always
/// in a fork child), as with any futex wait. Unregistered threads wait plainly.
pub fn park(futex: &AtomicU32, val: u32, timeout: Option<std::time::Duration>) {
    let ts = timeout.map(|d| libc::timespec {
        tv_sec: d.as_secs() as _,
        tv_nsec: d.subsec_nanos() as _,
    });
    let tsp = ts.as_ref().map_or(std::ptr::null(), |t| t as *const _);
    let slot = MINE.with(|m| m.get());
    if slot.is_null() {
        unsafe {
            libc::syscall(libc::SYS_futex, futex.as_ptr(), 128, val, tsp);
        }
        return;
    }
    unsafe {
        tfork_park(slot, futex.as_ptr(), val, tsp);
    }
}

/// Fork with every registered thread but the caller parked (waits for them, up to `wait`).
/// Guest threads that were created but haven't registered yet (a new host thread on its way to
/// its first turn) are waited for too: the child would lose them, and with them their turn.
/// In the child the parked threads run again; returns the child's pid / 0 / Err.
pub fn fork(wait: std::time::Duration) -> Result<i32, String> {
    let me = MINE.with(|m| m.get());
    let start = std::time::Instant::now();
    let slots = loop {
        // Not held while waiting: a thread registers under it.
        let slots = SLOTS.lock().unwrap();
        let busy = slots
            .iter()
            .filter(|s| s.0 != me && unsafe { &*s.0 }.parked.load(Ordering::Acquire) == 0)
            .count();
        let missing = (crate::gil::thread_count() as usize).saturating_sub(slots.len());
        if busy == 0 && missing == 0 {
            break slots;
        }
        drop(slots);
        if start.elapsed() > wait {
            return Err(format!(
                "{busy} thread(s) not parked, {missing} not registered"
            ));
        }
        std::thread::yield_now();
    };
    let pid = unsafe { libc::syscall(libc::SYS_fork) } as i32;
    if pid < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if pid > 0 {
        return Ok(pid);
    }
    // Child: only this thread runs. Fix its tid in glibc's thread descriptor, then bring the
    // parked threads back.
    let off = TID_OFF.load(Ordering::Relaxed);
    unsafe {
        let tcb = libc::pthread_self() as *mut u8;
        (tcb.add(off) as *mut i32).write(gettid());
    }
    for s in slots.iter().filter(|s| s.0 != me) {
        unsafe { restart(s.0, off) };
    }
    Ok(0)
}

/// Like `fork`, but the child doesn't restart the other threads (a frozen copy that only forks
/// again later, with `fork_frozen`).
pub fn fork_frozen_copy(wait: std::time::Duration) -> Result<i32, String> {
    FROZEN.store(1, Ordering::Relaxed);
    let r = fork(wait);
    FROZEN.store(0, Ordering::Relaxed);
    r
}

static FROZEN: AtomicU32 = AtomicU32::new(0);

unsafe fn restart(slot: *mut Slot, off: usize) {
    if FROZEN.load(Ordering::Relaxed) != 0 {
        return;
    }
    let s = unsafe { &mut *slot };
    let tidp = (s.tcb as usize + off) as *mut i32;
    let flags = (libc::CLONE_VM
        | libc::CLONE_FS
        | libc::CLONE_FILES
        | libc::CLONE_SIGHAND
        | libc::CLONE_THREAD
        | libc::CLONE_SYSVSEM
        | libc::CLONE_SETTLS
        | libc::CLONE_PARENT_SETTID
        | libc::CLONE_CHILD_CLEARTID) as u64;
    s.parked.store(1, Ordering::Relaxed);
    let r = unsafe { tfork_clone(flags, slot, tidp, s.tcb) };
    assert!(r > 0, "tfork: clone failed: {r}");
}

/// In a frozen copy (fork_frozen_copy's child): fork a running copy, whose threads restart.
pub fn fork_frozen() -> Result<i32, String> {
    let me = MINE.with(|m| m.get());
    let slots = SLOTS.lock().unwrap();
    let pid = unsafe { libc::syscall(libc::SYS_fork) } as i32;
    if pid != 0 {
        return if pid < 0 {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            Ok(pid)
        };
    }
    let off = TID_OFF.load(Ordering::Relaxed);
    unsafe {
        let tcb = libc::pthread_self() as *mut u8;
        (tcb.add(off) as *mut i32).write(gettid());
    }
    for s in slots.iter().filter(|s| s.0 != me) {
        unsafe { restart(s.0, off) };
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use crate::test_util::in_own_process;

    /// A guest thread that was created but hasn't registered yet is waited for: the child
    /// would lose it.
    #[test]
    fn fork_waits_for_a_new_thread() {
        in_own_process("tfork::tests::fork_waits_for_a_new_thread", || {
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(20));
                eprintln!("the test timed out");
                std::process::exit(3);
            });
            super::enable();
            crate::gil::first_thread();
            let ticket = crate::gil::thread_created();
            let t = std::thread::spawn(move || {
                // A host thread slow to start.
                std::thread::sleep(std::time::Duration::from_millis(300));
                crate::gil::thread_body(ticket, || {});
            });
            let pid = super::fork(std::time::Duration::from_secs(5)).unwrap();
            if pid == 0 {
                unsafe { libc::_exit(0) };
            }
            let registered = super::SLOTS.lock().unwrap().len();
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
            // Let the thread have its turn and end.
            while !t.is_finished() {
                crate::gil::yield_now();
            }
            t.join().unwrap();
            assert_eq!(registered, 2, "forked before the new thread registered");
        });
    }
}
