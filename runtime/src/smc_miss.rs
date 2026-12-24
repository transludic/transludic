//! Code a program rewrote into bytes tc doesn't know (deusex-web issues 2852, 2958): a byte
//! check in IR-compiled code failed (jit ir::EXIT_GUARD) and the interpreter runs on from
//! there, until it reaches a compiled block with the flags dead or the function returns. This
//! is the one place that happens, for Windows and flat DOS programs alike, so a run-time
//! compiler can take the interpreter's place here (issue 3003).
//!
//! The report (a warning naming the address and the bytes, once per address) is the
//! translation gap's (interp.rs). While THESEUS_IRCOUNT is set, `ircount::report` lists each
//! site with its exits and the instructions interpreted from there: a site that runs often is
//! one whose version tc should compile (tc smc.rs).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// How often a site left for the interpreter, and the instructions interpreted then.
#[derive(Default)]
struct Site {
    exits: AtomicU64,
    steps: AtomicU64,
}

/// By address. An entry stays for the program's life: as many as the program has sites.
static SITES: Mutex<BTreeMap<u32, &'static Site>> = Mutex::new(BTreeMap::new());

thread_local! {
    /// The site this thread's interpreter runs from: the innermost one, where code run from one
    /// reaches another.
    static AT: Cell<Option<&'static Site>> = const { Cell::new(None) };
}

/// Puts the outer site back, on a return and on an unwind.
pub(crate) struct Outer(Option<&'static Site>);

impl Drop for Outer {
    fn drop(&mut self) {
        AT.set(self.0);
    }
}

/// A function's run left at `pc`, where the bytes aren't the ones compiled: on from there in
/// the interpreter. Returns where the function returned to, as `tcir::enter` does.
#[cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]
#[cold]
#[inline(never)]
pub(crate) fn run(ctx: &mut crate::Context, pc: u32) -> u32 {
    crate::ircount::guard();
    let _outer = crate::ircount::on().then(|| enter(pc));
    crate::tcir::gap(
        ctx,
        pc,
        "smc: instruction bytes rewritten to ones tc didn't translate",
    )
}

#[cfg_attr(
    any(feature = "guest-fold", feature = "null_page_check"),
    allow(dead_code)
)]
pub(crate) fn enter(pc: u32) -> Outer {
    let mut sites = SITES.lock().unwrap();
    let site: &'static Site = sites.entry(pc).or_insert_with(|| Box::leak(Box::default()));
    drop(sites);
    site.exits.fetch_add(1, Ordering::Relaxed);
    Outer(AT.replace(Some(site)))
}

/// An interpreter step while counting (ircount::step).
pub(crate) fn step() {
    if let Some(site) = AT.get() {
        site.steps.fetch_add(1, Ordering::Relaxed);
    }
}

/// `site <address> <exits> <instructions>` lines, by address.
pub(crate) fn report() -> String {
    let sites = SITES.lock().unwrap();
    sites
        .iter()
        .map(|(pc, s)| {
            let n = |c: &AtomicU64| c.load(Ordering::Relaxed);
            format!("site {pc:#x} {} {}\n", n(&s.exits), n(&s.steps))
        })
        .collect()
}
