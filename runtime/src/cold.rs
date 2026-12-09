//! Prune to profile (deusex-web plans/MODULE_USAGE.md, option 3b): translated functions that a
//! program's coverage runs never reached, nor any reached function names directly (tc
//! TC_KEEP_FUNCS), are "cold". On the web their code is a wasm module of its own, fetched in the
//! background after the first frame; until a worker has instantiated it, their code-map entries
//! lead to empty table slots. So dispatch treats a cold function as untranslated until it is
//! ready in this thread (`find_func`), and the interpreter fallback runs it from the x86 bytes
//! already in guest memory; once ready, the interpreter hands its cold entries back to dispatch
//! (`interp::run`), which then enters the translation.
//!
//! Natively there is no cold module: `set_cold` with a `ready` that stays false measures what the
//! interpreter costs a build pruned to that list (THESEUS_COLD, winapi interp.rs).
//!
//! Every interpreted entry at a cold address is counted (`hit`, `hits`): the next build's keep
//! list adds what a run needed.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::FuncFn;

struct Cold {
    /// Entry addresses of the cold functions.
    entries: HashSet<u32>,
    /// Their translations (code-map pointers), resolved at first use.
    fns: OnceLock<HashSet<usize>>,
    /// Whether the cold code is callable in this thread (making it so if it can, without
    /// waiting on the network).
    ready: fn() -> bool,
}

static COLD: OnceLock<Cold> = OnceLock::new();
static ON: AtomicBool = AtomicBool::new(false);

/// The program's cold functions (their entry addresses) and how to tell they're callable in a
/// thread. Set once, before the program runs.
pub fn set_cold(entries: Vec<u32>, ready: fn() -> bool) {
    if entries.is_empty() {
        return;
    }
    let _ = COLD.set(Cold {
        entries: entries.into_iter().collect(),
        fns: OnceLock::new(),
        ready,
    });
    ON.store(true, Ordering::Relaxed);
}

/// Whether the program has cold code (set_cold).
#[inline(always)]
pub fn active() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Whether `f` (from the code map `funcs`) is a cold function's translation.
#[cold]
pub(crate) fn is_cold(funcs: &[(u32, FuncFn)], f: FuncFn) -> bool {
    let Some(cold) = COLD.get() else {
        return false;
    };
    cold.fns
        .get_or_init(|| {
            cold.entries
                .iter()
                .filter_map(|e| {
                    let i = funcs.binary_search_by_key(e, |(a, _)| *a).ok()?;
                    Some(funcs[i].1 as usize)
                })
                .collect()
        })
        .contains(&(f as usize))
}

/// Whether the cold code is callable in this thread now.
#[cold]
pub(crate) fn ready() -> bool {
    COLD.get().is_some_and(|c| (c.ready)())
}

/// `f` is cold and not callable in this thread yet: dispatch must not enter it.
#[cold]
pub(crate) fn unready(funcs: &[(u32, FuncFn)], f: FuncFn) -> bool {
    is_cold(funcs, f) && !ready()
}

/// Whether `addr` is a cold function's entry (not a block inside one).
pub(crate) fn is_entry(addr: u32) -> bool {
    COLD.get().is_some_and(|c| c.entries.contains(&addr))
}

// ---- Hits: interpreted entries at cold addresses, by address.

/// A thread's counts reach the process's every FLUSH_EVERY hits, and when it asks (`hits`).
const FLUSH_EVERY: u32 = 256;

static TOTAL: Mutex<Option<HashMap<u32, u64>>> = Mutex::new(None);

thread_local! {
    static LOCAL: RefCell<(HashMap<u32, u64>, u32)> = RefCell::new((HashMap::new(), 0));
}

fn flush(local: &mut (HashMap<u32, u64>, u32)) {
    let mut total = TOTAL.lock().unwrap_or_else(|e| e.into_inner());
    let total = total.get_or_insert_with(HashMap::new);
    for (a, n) in local.0.drain() {
        *total.entry(a).or_default() += n;
    }
    local.1 = 0;
}

/// The interpreter entered cold code at `addr`.
pub(crate) fn hit(addr: u32) {
    LOCAL.with(|l| {
        let mut l = l.borrow_mut();
        *l.0.entry(addr).or_default() += 1;
        l.1 += 1;
        if l.1 >= FLUSH_EVERY {
            flush(&mut l);
        }
    });
}

/// Interpreted entries at cold addresses so far, by address, sorted by count (most first):
/// this thread's all, other threads' up to their last flush (FLUSH_EVERY).
pub fn hits() -> Vec<(u32, u64)> {
    LOCAL.with(|l| flush(&mut l.borrow_mut()));
    let total = TOTAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<(u32, u64)> = total
        .as_ref()
        .map(|t| t.iter().map(|(&a, &n)| (a, n)).collect())
        .unwrap_or_default();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_counted_and_sorted() {
        hit(0x20);
        hit(0x10);
        hit(0x10);
        let h = hits();
        let get = |a| h.iter().find(|(x, _)| *x == a).map(|(_, n)| *n);
        assert_eq!(get(0x10), Some(2));
        assert_eq!(get(0x20), Some(1));
        let i10 = h.iter().position(|(a, _)| *a == 0x10).unwrap();
        let i20 = h.iter().position(|(a, _)| *a == 0x20).unwrap();
        assert!(i10 < i20);
    }
}
