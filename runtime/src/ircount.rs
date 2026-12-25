//! Executed guest instructions by how they ran, for tc IR's dynamic share (issue 2693): exact
//! counts instead of perf samples. A counted build (tc with TC_IR_COUNT=1) adds each straight
//! run of IR code to `INLINE`/`HELPER` (jit Op::Count) and each Rust-mode block to `RUST`; the
//! interpreter counts its steps (`STEP`: translation gaps, traps) while THESEUS_IRCOUNT is set,
//! and the totals go to that file at exit. Counting changes no guest state.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Instructions run in compiled IR code, inline.
pub const INLINE: usize = 0;
/// Instructions IR code runs through a runtime helper (Rust mode's, as tcir_rdtsc, tcir_x87).
pub const HELPER: usize = 1;
/// Instructions the interpreter stepped.
pub const STEP: usize = 2;
/// Instructions run in Rust-mode code (functions not lowered), counted per block.
pub const RUST: usize = 3;
/// Instructions the interpreter stepped in code the guest made at run time (Quake III's VM
/// compiler), outside every module's image: tc has no such code to translate.
pub const HEAP: usize = 4;

/// The counters, by class. IR code adds to the first two directly (`@tcir_count`).
#[allow(non_upper_case_globals)]
#[unsafe(no_mangle)]
pub static tcir_count: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Times a self-modified code guard found rewritten bytes and left for the interpreter (jit
/// ir::EXIT_GUARD): exits, not instructions (those are `STEP`s).
static GUARDS: AtomicU64 = AtomicU64::new(0);

/// A self-modified code guard left for the interpreter.
pub(crate) fn guard() {
    GUARDS.fetch_add(1, Ordering::Relaxed);
}

/// How often a self-modified code guard left for the interpreter so far.
pub fn guards() -> u64 {
    GUARDS.load(Ordering::Relaxed)
}

/// The interpreter counts its steps: THESEUS_IRCOUNT is set.
static ON: AtomicBool = AtomicBool::new(false);
static PATH: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Whether the interpreter counts its steps.
#[cfg_attr(
    any(feature = "guest-fold", feature = "null_page_check"),
    allow(dead_code)
)]
pub(crate) fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Adds `n` instructions to `class`.
#[inline]
pub fn add(class: usize, n: u64) {
    if let Some(c) = tcir_count.get(class) {
        c.fetch_add(n, Ordering::Relaxed);
    }
}

/// One interpreter step (the loop's `step_hinted`, the JIT's `step_instr`, real mode's), counted
/// while THESEUS_IRCOUNT is set: `HEAP` for a `pc` in run-time code, else `STEP`. So does an
/// instruction tc IR leaves to a step (interp/step.rs); the trap forms it ran before steps count
/// as a helper's instead.
#[cfg_attr(not(feature = "interp"), allow(dead_code))]
#[inline]
pub(crate) fn step(pc: Option<u32>) {
    if ON.load(Ordering::Relaxed) {
        step_on(pc);
    }
}

#[cfg_attr(not(feature = "interp"), allow(dead_code))]
#[cold]
fn step_on(pc: Option<u32>) {
    crate::smc_miss::step();
    #[cfg(feature = "interp")]
    if pc.is_some_and(crate::interp::run_time_code) {
        return add(HEAP, 1);
    }
    let _ = pc;
    add(STEP, 1);
}

#[cfg(all(test, feature = "interp"))]
pub(crate) fn get(class: usize) -> u64 {
    tcir_count[class].load(Ordering::Relaxed)
}

#[cfg(all(test, feature = "interp"))]
pub(crate) fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// The totals, as written at exit: one `<class> <count>` line each, then the guards' exits, in
/// all and by site, and the entries to untranslated code by address (smc_miss::report).
pub fn report() -> String {
    let names = ["inline", "helper", "step", "rust", "heap"];
    names
        .iter()
        .zip(&tcir_count)
        .map(|(n, c)| format!("{n} {}\n", c.load(Ordering::Relaxed)))
        .chain([format!("guard {}\n", guards()), crate::smc_miss::report()])
        .collect()
}

/// THESEUS_IRCOUNT=<path>: count interpreter steps from now on and write `report()` to `path`
/// when the process exits (std::process::exit, a return from main).
pub fn init(path: &str) {
    if PATH.set(path.to_string()).is_err() {
        return;
    }
    ON.store(true, Ordering::Relaxed);
    #[cfg(not(target_family = "wasm"))]
    {
        unsafe extern "C" {
            fn atexit(f: extern "C" fn()) -> i32;
        }
        extern "C" fn write() {
            if let Some(p) = PATH.get()
                && let Err(e) = std::fs::write(p, report())
            {
                eprintln!("THESEUS_IRCOUNT {p}: {e}");
            }
        }
        // SAFETY: registers a plain function with the C runtime.
        unsafe { atexit(write) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_lists_every_class() {
        add(RUST, 0);
        let r = report();
        let names: Vec<&str> = r.lines().filter_map(|l| l.split(' ').next()).collect();
        // Then the sites other tests' code left at.
        let (classes, sites) = names.split_at(6);
        assert_eq!(
            classes,
            ["inline", "helper", "step", "rust", "heap", "guard"]
        );
        assert!(
            sites
                .iter()
                .all(|n| ["site", "entry", "dropped"].contains(n))
        );
        assert!(r.lines().take(6).all(|l| {
            l.split(' ')
                .nth(1)
                .is_some_and(|n| n.parse::<u64>().is_ok())
        }));
    }
}
