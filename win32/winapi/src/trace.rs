//! winapi call tracing support.
//!
//! dllexport functions generate code to look up their tracing status from here.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

#[derive(Clone, Copy)]
pub enum Trace {
    None,
    Before,
}

struct Rule {
    key: String,
    enabled: bool,
}

struct State {
    rules: Vec<Rule>,
}

impl State {
    fn parse(scheme: &str) -> Self {
        let mut rules = vec![];
        for mut part in scheme.split(',') {
            let mut enabled = true;
            if part.is_empty() {
                continue;
            } else if part.starts_with('-') {
                part = &part[1..];
                enabled = false;
            } else if part.starts_with('+') {
                part = &part[1..];
            }
            rules.push(Rule {
                key: part.into(),
                enabled,
            });
        }
        State { rules }
    }
}

static STATE: OnceLock<State> = OnceLock::new();

pub fn init(scheme: &str) {
    STATE.get_or_init(|| State::parse(scheme));
}

pub fn get_uncached(path: &str) -> Trace {
    let state = STATE.get().unwrap();
    let mut enabled = false;
    for rule in &state.rules {
        if path.contains(&rule.key) {
            enabled = rule.enabled;
            // Don't break, let last match win.
        }
    }
    if enabled { Trace::Before } else { Trace::None }
}

/// A builtin's tracing status, looked up once into its `cache` (0: not yet, 1: none, 2: before).
/// Atomic: a `dllexport(nolock)` builtin runs on several threads at once without the winapi
/// lock (two first calls both look it up, and agree).
#[inline]
pub fn get(cache: &AtomicU8, path: &str) -> Trace {
    match cache.load(Ordering::Relaxed) {
        1 => Trace::None,
        2 => Trace::Before,
        _ => fill(cache, path),
    }
}

#[inline(never)]
#[cold]
fn fill(cache: &AtomicU8, path: &str) -> Trace {
    let trace = get_uncached(path);
    let v = match trace {
        Trace::None => 1,
        Trace::Before => 2,
    };
    cache.store(v, Ordering::Relaxed);
    trace
}

/// Each guest thread's latest winapi call and what it is doing, in memory the page reads for its
/// stall reports (web telemetry): when frames stop, which thread made which call last, from
/// where, and whether it is running, waiting for its turn or blocked in a wait. A thread stuck in
/// its own code shows a call count that no longer moves (and its spin-waits, if it spins in a
/// marked loop).
#[repr(C)]
pub struct LastCall {
    /// The guest thread's id (0: slot unused).
    pub thread: AtomicU32,
    /// The function's name, as address and length of its bytes (in the module's memory).
    pub name: AtomicU32,
    pub len: AtomicU32,
    /// Where the call returns to in guest code.
    pub ret: AtomicU32,
    /// Calls made so far.
    pub calls: AtomicU32,
    /// 0 running, 1 waiting for its turn (or, in parallel mode, the lock), 2 blocked (a wait or
    /// sleep, the turn handed over).
    pub state: AtomicU32,
    /// Translated spin-wait loops gone round (runtime::spin_wait).
    pub spins: AtomicU32,
    /// The host time (ms) of its latest call.
    pub at: AtomicU32,
}

/// Slots for 32 threads (Crysis runs about 20; past that, threads share one by id). Was 8, which
/// left most of Crysis's threads out of a stall report (issue 2186).
pub const LAST_CALL_SLOTS: usize = 32;

#[allow(clippy::declare_interior_mutable_const)]
const EMPTY: LastCall = LastCall {
    thread: AtomicU32::new(0),
    name: AtomicU32::new(0),
    len: AtomicU32::new(0),
    ret: AtomicU32::new(0),
    calls: AtomicU32::new(0),
    state: AtomicU32::new(0),
    spins: AtomicU32::new(0),
    at: AtomicU32::new(0),
};
pub static LAST_CALLS: [LastCall; LAST_CALL_SLOTS] = [EMPTY; LAST_CALL_SLOTS];

/// Natively, each slot's function name whole: LastCall::name keeps only the low 32 bits of the
/// name's address, which is the whole address only in wasm32 (the page's reports). For the native
/// stall report (stall.rs); a lock per slot, taken only while the notes are on.
#[cfg(not(target_family = "wasm"))]
#[allow(clippy::declare_interior_mutable_const)]
const NO_NAME: std::sync::Mutex<&'static str> = std::sync::Mutex::new("");
#[cfg(not(target_family = "wasm"))]
static NAMES: [std::sync::Mutex<&'static str>; LAST_CALL_SLOTS] = [NO_NAME; LAST_CALL_SLOTS];

/// A slot's latest function name (native runs; None in wasm, where the page reads it from memory,
/// or for a slot not in LAST_CALLS).
pub fn last_call_name(slot: &LastCall) -> Option<&'static str> {
    #[cfg(not(target_family = "wasm"))]
    {
        let i = LAST_CALLS.iter().position(|s| std::ptr::eq(s, slot))?;
        let name = NAMES.get(i)?.lock().unwrap_or_else(|e| e.into_inner());
        Some(*name)
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = slot;
        None
    }
}

thread_local! {
    /// This host thread's slot in LAST_CALLS (usize::MAX: none yet).
    static SLOT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

fn slot() -> Option<&'static LastCall> {
    let i = SLOT.with(|s| s.get());
    LAST_CALLS.get(i)
}

/// Whether winapi calls are noted (THESEUS_LAST_CALLS: the web page sets it, unless hosted, for
/// the stall reports that show each thread's last call): CALLS_UNKNOWN until the first call reads
/// the env (by then the page's env is in place, whichever entry point started the program).
/// Off, a call costs one relaxed load and a branch; slot() is then None for every thread, so the
/// other notes are off too.
static CALLS: AtomicU8 = AtomicU8::new(CALLS_UNKNOWN);
const CALLS_UNKNOWN: u8 = 0;
const CALLS_OFF: u8 = 1;
const CALLS_ON: u8 = 2;

/// Read THESEUS_LAST_CALLS now (crash::install; the first call does it otherwise). Unset, it
/// leaves notes that enable_last_calls turned on as they are: THESEUS_STALL_SECS turns them on
/// before crash::install runs (program::run).
pub fn init_from_env() {
    let on = host::env_var("THESEUS_LAST_CALLS").is_some_and(|v| !v.is_empty() && v != "0");
    if on {
        CALLS.store(CALLS_ON, Ordering::Relaxed);
    } else {
        let _ = CALLS.compare_exchange(
            CALLS_UNKNOWN,
            CALLS_OFF,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }
}

/// Turn the call notes on whatever THESEUS_LAST_CALLS says (THESEUS_STALL_SECS natively).
pub fn enable_last_calls() {
    CALLS.store(CALLS_ON, Ordering::Relaxed);
}

/// A winapi call (every dllexport wrapper): this thread's slot notes it.
#[inline]
pub fn note_call(thread_id: u32, name: &'static str, ret: u32) {
    // `gil::held` only watches turn-mode holds (`acquire_turn`); skipping the shared global store
    // in parallel mode avoids cross-core cache-line bouncing on concurrent `nolock` calls.
    if !crate::gil::parallel() {
        crate::gil::held::note_ret(ret);
    }
    let calls = CALLS.load(Ordering::Relaxed);
    if calls != CALLS_ON {
        if calls == CALLS_OFF {
            return;
        }
        init_from_env();
        if CALLS.load(Ordering::Relaxed) != CALLS_ON {
            return;
        }
    }
    note_call_on(thread_id, name, ret);
}

fn note_call_on(thread_id: u32, name: &'static str, ret: u32) {
    let mut i = SLOT.with(|s| s.get());
    if i == usize::MAX {
        // The first free slot (threads claim them as they make their first call); with all
        // taken, one by thread id, shared.
        i = (0..LAST_CALL_SLOTS)
            .find(|&j| {
                LAST_CALLS[j]
                    .thread
                    .compare_exchange(0, thread_id, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            })
            .unwrap_or((thread_id as usize).wrapping_sub(1) % LAST_CALL_SLOTS);
        SLOT.with(|s| s.set(i));
        LAST_CALLS[i].thread.store(thread_id, Ordering::Relaxed);
        static SHOWN: std::sync::Once = std::sync::Once::new();
        SHOWN.call_once(|| host::last_calls(LAST_CALLS.as_ptr() as usize, LAST_CALL_SLOTS));
    }
    let s = &LAST_CALLS[i];
    s.name
        .store(name.as_ptr() as usize as u32, Ordering::Relaxed);
    s.len.store(name.len() as u32, Ordering::Relaxed);
    s.ret.store(ret, Ordering::Relaxed);
    s.calls.fetch_add(1, Ordering::Relaxed);
    #[cfg(not(target_family = "wasm"))]
    if let Some(n) = NAMES.get(i) {
        *n.lock().unwrap_or_else(|e| e.into_inner()) = name;
    }
}

/// The last window messages delivered to the program's window procedures (user32 send_message),
/// for the page's telemetry (host::last_messages): word 0 counts them, then MSG_SLOTS records of
/// (message, wParam, time) in a ring at index count % MSG_SLOTS. Mouse motion, timers, paint,
/// hit-testing and cursor messages are left out, so the ring keeps what changes a program's state
/// (focus, activation, size, keys).
pub const MSG_SLOTS: usize = 16;
#[allow(clippy::declare_interior_mutable_const)]
const ZERO: AtomicU32 = AtomicU32::new(0);
pub static LAST_MESSAGES: [AtomicU32; 1 + 3 * MSG_SLOTS] = [ZERO; 1 + 3 * MSG_SLOTS];

pub fn note_message(msg: u32, wparam: u32) {
    // WM_MOUSEMOVE, WM_TIMER, WM_PAINT, WM_NCHITTEST, WM_SETCURSOR, WM_NCMOUSEMOVE.
    if matches!(msg, 0x200 | 0x113 | 0xf | 0x84 | 0x20 | 0xa0) {
        return;
    }
    static SHOWN: std::sync::Once = std::sync::Once::new();
    SHOWN.call_once(|| host::last_messages(LAST_MESSAGES.as_ptr() as usize, MSG_SLOTS));
    let n = LAST_MESSAGES[0].fetch_add(1, Ordering::Relaxed) as usize % MSG_SLOTS;
    LAST_MESSAGES[1 + 3 * n].store(msg, Ordering::Relaxed);
    LAST_MESSAGES[2 + 3 * n].store(wparam, Ordering::Relaxed);
    LAST_MESSAGES[3 + 3 * n].store(host::host().time(), Ordering::Relaxed);
}

/// This thread's state (LastCall::state) changes: gil.rs.
pub fn note_state(state: u32) {
    if let Some(s) = slot() {
        s.state.store(state, Ordering::Relaxed);
        s.at.store(host::host().time(), Ordering::Relaxed);
    }
}

/// A translated spin-wait loop went round once more on this thread.
pub fn note_spin() {
    if let Some(s) = slot() {
        s.spins.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_trace_honors_the_last_matching_rule() {
        crate::test_util::in_own_process(
            concat!(
                module_path!(),
                "::cached_trace_honors_the_last_matching_rule"
            ),
            || {
                init("+kernel32,-heap,+HeapAlloc");
                let alloc = AtomicU8::new(0);
                let free = AtomicU8::new(0);
                for _ in 0..2 {
                    assert!(matches!(
                        get(&alloc, "kernel32/heap/HeapAlloc"),
                        Trace::Before
                    ));
                    assert!(matches!(get(&free, "kernel32/heap/HeapFree"), Trace::None));
                }
                assert_eq!(alloc.load(Ordering::Relaxed), 2);
                assert_eq!(free.load(Ordering::Relaxed), 1);
            },
        );
    }

    /// THESEUS_LAST_CALLS set before the first call (as the page sets it) turns the notes on
    /// without anything reading it first: the first call claims a slot and notes itself.
    #[test]
    fn calls_noted_when_env_set() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::calls_noted_when_env_set"),
            || {
                // SAFETY: in its own process, before any thread reads the environment.
                unsafe { envvar::set_var("THESEUS_LAST_CALLS", "1") };
                note_call(5, "Sleep", 0x401000);
                note_call(5, "Sleep", 0x401000);
                let s = LAST_CALLS
                    .iter()
                    .find(|s| s.thread.load(Ordering::Relaxed) == 5)
                    .expect("a slot");
                assert_eq!(s.calls.load(Ordering::Relaxed), 2);
                assert_eq!(s.len.load(Ordering::Relaxed), 5);
                assert_eq!(s.ret.load(Ordering::Relaxed), 0x401000);
            },
        );
    }

    /// Without it, nothing is noted.
    #[test]
    fn calls_not_noted_without_env() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::calls_not_noted_without_env"),
            || {
                // SAFETY: in its own process, before any thread reads the environment.
                unsafe { envvar::remove_var("THESEUS_LAST_CALLS") };
                note_call(6, "Sleep", 0);
                assert!(
                    LAST_CALLS
                        .iter()
                        .all(|s| s.thread.load(Ordering::Relaxed) == 0)
                );
            },
        );
    }
}
