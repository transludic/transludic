//! Native runs: guest accesses past the DOS layout, logged (issue 1575's gate gap).
//!
//! Natively the guest memory is a 4 GiB (+ SLACK) allocation (runtime memory.rs `leak_new`), so
//! a guest read anywhere past what DOS laid out returns 0 and a write lands in memory nothing
//! else reads. On the web the guest is a static array of the program's guest size (64 MB for
//! the DOS demos, build-wasm.sh), so the same access traps ("memory access out of bounds") or
//! hits the host's own memory. `install` makes everything from the layout's top to 4 GiB
//! inaccessible; the SIGSEGV handler logs the first access to each page (guest address, the
//! translated block the host pc is in, esp and the last call's return address) and then makes
//! that page readable and writable, so the access retries and behaves as before (reads 0). The
//! log is the native counterpart of the web's trap: a silent fake that now says so.
//!
//! Rate limit: each page logs once (it stays accessible afterwards); after `LOG_PAGES` pages
//! only power-of-two counts are logged. `THESEUS_GUARD=0` turns it off. Linux only.

use runtime::{ContFn, Memory, Regs};

/// How many pages log their first access before only counts are logged.
pub const LOG_PAGES: u64 = 32;

/// Pages past the layout's top that a guest access reached (each counted once).
pub fn pages_hit() -> u64 {
    imp::PAGES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Guard `mem` from guest address `from` (rounded up to a page) to 4 GiB. `blocks` (the
/// program's translated code) names the guest block a fault's host pc is in.
pub fn install(mem: &Memory, from: u32, blocks: &[(u32, ContFn)]) {
    if host::env_var("THESEUS_GUARD").as_deref() == Some("0") {
        return;
    }
    imp::install(mem, from, blocks);
}

/// The registers of the context running guest code, for the log's esp and return address.
/// The caller keeps them in place while guest code runs.
pub fn set_regs(regs: &Regs) {
    imp::REGS.store(
        regs as *const Regs as *mut Regs,
        std::sync::atomic::Ordering::Relaxed,
    );
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::fmt::Write;
    use std::sync::atomic::{AtomicPtr, AtomicU64, AtomicUsize, Ordering};

    pub static PAGES: AtomicU64 = AtomicU64::new(0);
    pub static REGS: AtomicPtr<Regs> = AtomicPtr::new(std::ptr::null_mut());
    /// Host addresses of the guarded range: [FROM, TO).
    static BASE: AtomicUsize = AtomicUsize::new(0);
    static FROM: AtomicUsize = AtomicUsize::new(0);
    static TO: AtomicUsize = AtomicUsize::new(0);
    /// (host address of a translated block, its guest address), sorted by host address.
    static CODE: AtomicPtr<(usize, u32)> = AtomicPtr::new(std::ptr::null_mut());
    static CODE_LEN: AtomicUsize = AtomicUsize::new(0);
    static mut OLD_SEGV: Option<libc::sigaction> = None;
    static INSTALLED: std::sync::Once = std::sync::Once::new();

    const PAGE: usize = 0x1000;

    pub fn install(mem: &Memory, from: u32, blocks: &[(u32, ContFn)]) {
        let base = mem.as_ptr() as usize;
        let round = |a: usize| a.checked_add(PAGE - 1).map(|a| a & !(PAGE - 1));
        let from = base.checked_add(from as usize).and_then(round);
        let to = base.checked_add(1usize << 32).map(|a| a & !(PAGE - 1));
        let (Some(from), Some(to)) = (from, to) else {
            return;
        };
        if from >= to {
            return;
        }
        // Safety: whole pages inside the guest memory's own 4 GiB allocation, past the layout.
        let r = unsafe {
            libc::mprotect(
                from as *mut libc::c_void,
                to.saturating_sub(from),
                libc::PROT_NONE,
            )
        };
        if r != 0 {
            log::warn!("dos: guest memory guard: mprotect failed");
            return;
        }
        let mut code: Vec<(usize, u32)> = blocks.iter().map(|&(a, f)| (f as usize, a)).collect();
        code.sort_unstable();
        let code: &'static mut [(usize, u32)] = Box::leak(code.into_boxed_slice());
        CODE_LEN.store(code.len(), Ordering::Relaxed);
        CODE.store(code.as_mut_ptr(), Ordering::Relaxed);
        BASE.store(base, Ordering::Relaxed);
        TO.store(to, Ordering::Relaxed);
        FROM.store(from, Ordering::Release);
        log::info!(
            "dos: guest accesses from {:#x} up are logged (THESEUS_GUARD=0: off)",
            from.saturating_sub(base)
        );
        INSTALLED.call_once(|| unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_segv as *const () as usize;
            sa.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(libc::SIGSEGV, &sa, &mut old);
            OLD_SEGV = Some(old);
        });
    }

    /// The guest address of the translated block whose code is at or below host address `pc`.
    fn guest_block(pc: usize) -> Option<u32> {
        let p = CODE.load(Ordering::Relaxed);
        if p.is_null() {
            return None;
        }
        // Safety: leaked by install, never freed or changed after.
        let code = unsafe { std::slice::from_raw_parts(p, CODE_LEN.load(Ordering::Relaxed)) };
        let i = code.partition_point(|&(h, _)| h <= pc);
        i.checked_sub(1).and_then(|i| code.get(i)).map(|&(_, g)| g)
    }

    fn host_pc(uctx: *mut libc::c_void) -> usize {
        if uctx.is_null() {
            return 0;
        }
        #[cfg(target_arch = "x86_64")]
        // Safety: the kernel passes a ucontext_t to an SA_SIGINFO handler.
        return unsafe {
            (*(uctx as *const libc::ucontext_t))
                .uc_mcontext
                .gregs
                .get(libc::REG_RIP as usize)
                .copied()
                .unwrap_or(0)
        } as usize;
        #[cfg(target_arch = "aarch64")]
        return unsafe { (*(uctx as *const libc::ucontext_t)).uc_mcontext.pc } as usize;
        #[allow(unreachable_code)]
        0
    }

    /// A fixed buffer: the handler formats without allocating.
    struct Buf {
        b: [u8; 256],
        len: usize,
    }
    impl Write for Buf {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            let mut n = 0usize;
            for (d, c) in self.b.iter_mut().skip(self.len).zip(s.bytes()) {
                *d = c;
                n = n.saturating_add(1);
            }
            self.len = self.len.saturating_add(n);
            Ok(())
        }
    }

    extern "C" fn on_segv(sig: i32, info: *mut libc::siginfo_t, uctx: *mut libc::c_void) {
        let at = unsafe { (*info).si_addr() } as usize;
        let (from, to) = (FROM.load(Ordering::Acquire), TO.load(Ordering::Relaxed));
        if from != 0 && (from..to).contains(&at) {
            let page = at & !(PAGE - 1);
            // Safety: a page of the guarded range, inside the guest memory's allocation.
            let r = unsafe {
                libc::mprotect(
                    page as *mut libc::c_void,
                    PAGE,
                    libc::PROT_READ | libc::PROT_WRITE,
                )
            };
            if r == 0 {
                let n = PAGES.fetch_add(1, Ordering::Relaxed).saturating_add(1);
                if n <= LOG_PAGES || n.is_power_of_two() {
                    let base = BASE.load(Ordering::Relaxed);
                    let pc = host_pc(uctx);
                    let mut b = Buf {
                        b: [0; 256],
                        len: 0,
                    };
                    let _ = write!(
                        b,
                        "dos: guest access at {:#x} past the DOS layout (web: a trap; natively 0); in block ",
                        at.wrapping_sub(base)
                    );
                    let _ = match guest_block(pc) {
                        Some(g) => write!(b, "{g:#x}"),
                        None => b.write_str("?"),
                    };
                    let regs = REGS.load(Ordering::Relaxed);
                    if !regs.is_null() {
                        // Safety: set_regs's registers stay put while guest code runs.
                        let r = unsafe { &*regs };
                        let _ = write!(b, ", esp {:#x}, ret {:#x}", r.esp, r.eip_context);
                    }
                    let _ = write!(b, ", host pc {pc:#x}; page {n}\n");
                    // Safety: write(2) is async-signal-safe; the buffer is ours.
                    unsafe { libc::write(2, b.b.as_ptr().cast(), b.len) };
                }
                return;
            }
        }
        // Not ours (e.g. std's stack overflow guard): the previous handler, as if we weren't here.
        unsafe {
            match *(&raw const OLD_SEGV) {
                Some(old)
                    if old.sa_sigaction != libc::SIG_DFL && old.sa_sigaction != libc::SIG_IGN =>
                {
                    if old.sa_flags & libc::SA_SIGINFO != 0 {
                        let f: extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void) =
                            std::mem::transmute(old.sa_sigaction);
                        f(sig, info, uctx);
                    } else {
                        let f: extern "C" fn(i32) = std::mem::transmute(old.sa_sigaction);
                        f(sig);
                    }
                }
                _ => {
                    libc::signal(libc::SIGSEGV, libc::SIG_DFL);
                }
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;
    use std::sync::atomic::{AtomicPtr, AtomicU64};
    pub static PAGES: AtomicU64 = AtomicU64::new(0);
    pub static REGS: AtomicPtr<Regs> = AtomicPtr::new(std::ptr::null_mut());
    pub fn install(_: &Memory, _: u32, _: &[(u32, ContFn)]) {}
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// A guest read past the layout's top reads 0 and is counted once per page (each page logs
    /// its first access); a write there sticks, as before the guard. Issue 1575.
    #[test]
    fn access_past_layout_is_logged_once_per_page() {
        let mut mem = Memory::leak_new(1 << 20);
        install(&mem, 0x10_0000, &[]);
        let before = pages_hit();
        assert_eq!(mem.read::<u32>(0x20_0000), 0);
        assert_eq!(pages_hit(), before + 1);
        assert_eq!(mem.read::<u8>(0x20_0004), 0);
        assert_eq!(pages_hit(), before + 1, "same page: counted once");
        mem.write::<u32>(0xffff_fe00, 0x1234_5678);
        assert_eq!(pages_hit(), before + 2);
        assert_eq!(mem.read::<u32>(0xffff_fe00), 0x1234_5678);
        // Inside the layout: no fault.
        assert_eq!(mem.read::<u32>(0x8_0000), 0);
        assert_eq!(pages_hit(), before + 2);
    }
}
