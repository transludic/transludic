//! Coverage builds (tc TC_COVERAGE=1): each translated module has one byte per block, set when
//! the block runs, and registers the array here from its `init` (tc codegen/coverage.rs). The
//! platform layer reads them: winapi writes them to a file natively, and on the web the page
//! reads them straight out of the shared wasm memory.
//!
//! Also the failure the runtime was about to panic over (an unknown address), so the panic
//! hook (winapi crash.rs) can report it with its kind and address rather than parse messages.

use std::cell::Cell;
use std::sync::Mutex;

/// One module's coverage array.
#[derive(Clone, Copy)]
pub struct CoverageModule {
    /// File name, e.g. "Core.dll".
    pub name: &'static str,
    pub base: u32,
    /// Hash of the module's block list (tc), naming the coverage.map that indexes the bytes.
    pub hash: u64,
    /// Translated code stores 1 to byte i when block i runs, without synchronization (every
    /// writer stores the same value, and readers only need to see it eventually).
    pub ptr: *mut u8,
    pub len: usize,
}

// The array is a static of the module crate; see `ptr`.
unsafe impl Send for CoverageModule {}
unsafe impl Sync for CoverageModule {}

impl CoverageModule {
    /// A copy of the bytes as they are now.
    pub fn bytes(&self) -> Vec<u8> {
        (0..self.len)
            .map(|i| unsafe { self.ptr.add(i).read_volatile() })
            .collect()
    }
}

static MODULES: Mutex<Vec<CoverageModule>> = Mutex::new(Vec::new());

/// Called by a coverage build's generated `init` (once per module).
pub fn coverage_register(name: &'static str, base: u32, hash: u64, ptr: *mut u8, len: usize) {
    let mut mods = MODULES.lock().unwrap();
    if !mods.iter().any(|m| m.ptr == ptr) {
        mods.push(CoverageModule {
            name,
            base,
            hash,
            ptr,
            len,
        });
    }
}

/// The registered arrays: empty unless the program is a coverage build.
pub fn coverage_modules() -> Vec<CoverageModule> {
    MODULES.lock().unwrap().clone()
}

/// Coverage builds with counts (tc TC_COVERAGE=counts) also count instructions down from this
/// budget, a block's at its start, run by any thread (they take turns): when it runs out, `cov_budget_out` requests a
/// preemption (interrupt::preempt), so a thread spinning on what another thread or the clock
/// will change hands over at its next call, after a deterministic amount of guest work (the
/// test bots' virtual CPU, winapi bot.rs). Off (i64::MAX, never reached) until set.
pub static mut COV_BUDGET: i64 = i64::MAX;
static COV_QUANTUM: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MAX);

/// Instructions run between preemptions (`COV_BUDGET`); 0 turns them off.
pub fn set_cov_quantum(blocks: i64) {
    let q = if blocks <= 0 { i64::MAX } else { blocks };
    COV_QUANTUM.store(q, std::sync::atomic::Ordering::Relaxed);
    unsafe { *(&raw mut COV_BUDGET) = q };
}

/// A block of `n` instructions ran (TC_COVERAGE=counts code calls this from each block).
#[inline(always)]
pub fn cov_tick(n: i64) {
    unsafe {
        let b = &raw mut COV_BUDGET;
        *b -= n;
        if *b < 0 {
            cov_budget_out();
        }
    }
}

/// C-ABI entry point for IR-mode `TC_COVERAGE=counts` (`Op::Cov`): charges `n` guest
/// instructions to `COV_BUDGET` and triggers `quantum_end` when the budget runs out.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_cov_tick(n: i64) {
    cov_tick(n);
}

#[cold]
#[inline(never)]
fn cov_budget_out() {
    unsafe { *(&raw mut COV_BUDGET) = COV_QUANTUM.load(std::sync::atomic::Ordering::Relaxed) };
    crate::interrupt::quantum_end();
}

thread_local! {
    static PENDING: Cell<Option<(&'static str, u32)>> = const { Cell::new(None) };
}

/// The runtime is about to panic over a failure of this kind at a guest address (e.g.
/// "unknown-addr" and the target): kept for the panic hook (`take_failure`).
#[cold]
pub fn note_failure(kind: &'static str, addr: u32) {
    PENDING.with(|p| p.set(Some((kind, addr))));
}

/// The failure `note_failure` recorded on this thread, if any.
pub fn take_failure() -> Option<(&'static str, u32)> {
    PENDING.with(|p| p.take())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn tcir_cov_tick_matches_cov_tick_quantum() {
        static PREEMPTS: AtomicU32 = AtomicU32::new(0);
        fn count_preempt() {
            PREEMPTS.fetch_add(1, Ordering::Relaxed);
        }
        crate::interrupt::set_preempt_now(count_preempt);
        PREEMPTS.store(0, Ordering::Relaxed);

        set_cov_quantum(10);
        tcir_cov_tick(4);
        assert_eq!(unsafe { *(&raw const COV_BUDGET) }, 6);
        assert_eq!(PREEMPTS.load(Ordering::Relaxed), 0);

        tcir_cov_tick(6);
        assert_eq!(unsafe { *(&raw const COV_BUDGET) }, 0);
        assert_eq!(PREEMPTS.load(Ordering::Relaxed), 0);

        // Crossing below 0 reloads the quantum and triggers quantum_end.
        tcir_cov_tick(1);
        assert_eq!(unsafe { *(&raw const COV_BUDGET) }, 10);
        assert_eq!(PREEMPTS.load(Ordering::Relaxed), 1);

        // Matches cov_tick on the next cycle.
        cov_tick(11);
        assert_eq!(unsafe { *(&raw const COV_BUDGET) }, 10);
        assert_eq!(PREEMPTS.load(Ordering::Relaxed), 2);

        set_cov_quantum(0);
        assert_eq!(unsafe { *(&raw const COV_BUDGET) }, i64::MAX);
    }
}
