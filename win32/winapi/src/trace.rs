//! winapi call tracing support.
//!
//! dllexport functions generate code to look up their tracing status from here.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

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

pub fn get(cache: &mut Option<Trace>, path: &str) -> Trace {
    if let Some(trace) = *cache {
        return trace;
    }
    let trace = get_uncached(path);
    *cache = Some(trace);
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
    /// 0 running, 1 waiting for its turn, 2 blocked (a wait or sleep, the turn handed over).
    pub state: AtomicU32,
    /// Translated spin-wait loops gone round (runtime::spin_wait).
    pub spins: AtomicU32,
    /// The host time (ms) of its latest call.
    pub at: AtomicU32,
}

pub const LAST_CALL_SLOTS: usize = 8;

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

thread_local! {
    /// This host thread's slot in LAST_CALLS (usize::MAX: none yet).
    static SLOT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

fn slot() -> Option<&'static LastCall> {
    let i = SLOT.with(|s| s.get());
    LAST_CALLS.get(i)
}

/// Whether winapi calls are noted (THESEUS_LAST_CALLS, read at startup: the page sets it for
/// ?telemetry, whose stall reports show each thread's last call). Off, a call costs one relaxed
/// load and a branch; slot() is then None for every thread, so the other notes are off too.
static CALLS_ON: AtomicBool = AtomicBool::new(false);

/// Turn the call notes on if THESEUS_LAST_CALLS asks (crash::install, once the env is set).
pub fn init_from_env() {
    if host::env_var("THESEUS_LAST_CALLS").is_some_and(|v| !v.is_empty() && v != "0") {
        CALLS_ON.store(true, Ordering::Relaxed);
    }
}

/// A winapi call (every dllexport wrapper): this thread's slot notes it.
#[inline]
pub fn note_call(thread_id: u32, name: &'static str, ret: u32) {
    if !CALLS_ON.load(Ordering::Relaxed) {
        return;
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
