//! Interface for the host environment, for APIs like "create window" or "play sound".
//! Implemented using SDL or web technologies.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![cfg_attr(
    all(target_family = "wasm", feature = "wasm_worker"),
    feature(stdarch_wasm_atomic_wait, alloc_error_hook)
)]

use std::sync::LazyLock;

mod frameclock;
pub mod fs;
mod gamma;
#[cfg(not(target_family = "wasm"))]
pub mod refresh;
#[cfg(any(target_family = "wasm", test))]
mod ringpool;
#[cfg(not(target_family = "wasm"))]
mod sdl;
mod single_thread;
pub mod stack;
pub mod vclock;
#[cfg(not(target_family = "wasm"))]
pub use sdl::*;
pub use single_thread::SingleThreader;

#[cfg(target_family = "wasm")]
mod wasm;
pub use frameclock::{FrameTimes, frame_busy_ms, frame_times};
pub use gamma::{Lut, Ramp};
#[cfg(target_family = "wasm")]
pub use wasm::*;

static HOST: LazyLock<Host> = LazyLock::new(Host::new);

/// `std::thread::sleep`, counted as time the program waited rather than worked: on the web, the
/// page's telemetry reports the program's own work per frame (see frameclock.rs `frame_busy_ms`).
pub fn sleep(duration: std::time::Duration) {
    if vclock::on() {
        return vclock::advance(duration);
    }
    #[cfg(target_family = "wasm")]
    let start = wasm::now_ms();
    std::thread::sleep(duration);
    #[cfg(target_family = "wasm")]
    frameclock::note_wait(wasm::now_ms() - start);
}

/// Blocks so far through `waiting` and `waiting_in_guest` (on every target; the web also counts their time).
static WAITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Run `f`, a block until another thread does something (a condvar wait), counted as time the
/// program waited rather than worked, as `sleep` is.
pub fn waiting<R>(f: impl FnOnce() -> R) -> R {
    timed_wait(f, frameclock::note_wait)
}

/// `waiting`, for a block inside the guest program (winapi's wait_until with other threads, the
/// winapi lock), whatever ends it: also counted apart (`FrameTimes::guest_wait`; issue 2739).
pub fn waiting_in_guest<R>(f: impl FnOnce() -> R) -> R {
    timed_wait(f, frameclock::note_guest_wait)
}

/// Run `f`, a block, and count its time with `note`.
fn timed_wait<R>(f: impl FnOnce() -> R, note: fn(f64)) -> R {
    // On every target (natively for the tests: issue 2641).
    let start = frameclock::now_ms();
    let r = f();
    note(frameclock::now_ms() - start);
    WAITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    r
}

/// How many blocks `waiting` and `waiting_in_guest` have counted (for tests: a wait that blocks is counted as one).
pub fn waits_counted() -> u64 {
    WAITS.load(std::sync::atomic::Ordering::Relaxed)
}

/// `sleep`, but on the web it ends early when the page has input for the program (natively,
/// input waits for the sleep to end). Counted as waiting, as `sleep` is.
pub fn sleep_or_input(duration: std::time::Duration) {
    if vclock::on() {
        return vclock::advance(duration);
    }
    #[cfg(target_family = "wasm")]
    {
        let start = wasm::now_ms();
        wasm::wait_input(duration.as_secs_f64() * 1e3);
        frameclock::note_wait(wasm::now_ms() - start);
    }
    #[cfg(not(target_family = "wasm"))]
    std::thread::sleep(duration);
}

/// The display's refreshes so far, where the host can count them (on the web, the page's
/// animation frames, at most about 90 a second: at 120 Hz every other one), else None (natively,
/// or before the page has started counting). For a program that shows frames as fast as it can
/// draw them, waiting for the next one (wait_refresh) shows each frame once.
pub fn refresh_count() -> Option<u32> {
    if vclock::on() {
        return None;
    }
    #[cfg(target_family = "wasm")]
    return wasm::refresh_count();
    #[cfg(not(target_family = "wasm"))]
    None
}

/// The display's refreshes for pacing a program that draws flat out (winapi pace.rs): on the web
/// the page's count (refresh_count), natively a clock at the display's refresh rate (refresh.rs:
/// no vblank to count there). None under the virtual clock, or on the web before the page counts.
pub fn pace_refresh_count() -> Option<u32> {
    if vclock::on() {
        return None;
    }
    #[cfg(target_family = "wasm")]
    return wasm::refresh_count();
    #[cfg(not(target_family = "wasm"))]
    Some(refresh::count())
}

/// Wait until pace_refresh_count is past `seen`, or for `max`, whichever comes first: on the web
/// wait_refresh; natively a sleep to the refresh's absolute deadline (one wakeup, no spin).
/// Counted as waiting, as `sleep` is.
pub fn pace_wait_refresh(seen: u32, max: std::time::Duration) {
    #[cfg(target_family = "wasm")]
    wait_refresh(seen, max);
    #[cfg(not(target_family = "wasm"))]
    {
        if vclock::on() {
            return vclock::advance(max);
        }
        refresh::wait(seen, max);
    }
}

/// Set a runtime-interrupt ticker's due time (Host::start_ticker's `due`: host time + 1, or 0
/// for none), waking the native ticker thread when it moves earlier so that it never sleeps past
/// it. On the web the page reads `due` itself.
pub fn set_ticker_due(due: &std::sync::atomic::AtomicU32, value: u32) {
    let old = due.swap(value, std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(target_family = "wasm"))]
    if value != 0 && (old == 0 || (value.wrapping_sub(old) as i32) < 0) {
        refresh::wake_word(due);
    }
    #[cfg(target_family = "wasm")]
    let _ = old;
}

/// The program's signs of life besides the frames it sends: a count in memory the page reads
/// (its telemetry's stall check). A program on a static screen sends no frames: it presents the
/// frame already shown, which isn't sent (winapi pace.rs, THESEUS_PACE_2D), or presents nothing
/// while its main thread goes round its message loop (an intro text waiting out its time). A
/// program stuck in its own code does neither, and still reads as stalled.
static HEARTBEAT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A sign of life (see HEARTBEAT): winapi calls it for a frame presented unchanged and from the
/// main thread's message loop and sleeps.
pub fn heartbeat() {
    if HEARTBEAT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
        host().heartbeat_counter(&HEARTBEAT);
    }
}

/// The table of each guest thread's latest call and state (winapi trace::LAST_CALLS: `slots`
/// records of 8 words): the page's telemetry reports it when frames stop.
pub fn last_calls(addr: usize, slots: usize) {
    host().last_calls(addr as u32, slots as u32);
}

/// The ring of the last window messages delivered (winapi trace::LAST_MESSAGES: a count, then
/// `slots` records of 3 words): the page's telemetry reports it when frames stop.
pub fn last_messages(addr: usize, slots: usize) {
    host().last_messages(addr as u32, slots as u32);
}

/// The cursor as the program last saw it (a mouse message it took, or GetCursorPos), in window
/// pixels: x in the high half, y in the low, each a signed 16-bit value (u32::MAX: none yet).
/// For test harnesses on the page (globalThis.guestWords.cursor): a bot driving the game under
/// pointer lock, where the page sends only motion, steers by it. A program that reads only
/// DirectInput's relative motion never sets it.
static CURSOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// The cursor is at (x, y) (see CURSOR).
pub fn note_cursor(x: i32, y: i32) {
    let v = ((x.clamp(-0x8000, 0x7ffe) as i16 as u16 as u32) << 16)
        | y.clamp(-0x8000, 0x7fff) as i16 as u16 as u32;
    if CURSOR.swap(v, std::sync::atomic::Ordering::Relaxed) == u32::MAX {
        host().word("cursor", &CURSOR);
    }
}

/// Where the guest memory is in wasm memory, and its size, for test harnesses on the page
/// (globalThis.guestWords.guest and guestSize; web/remote.ts's `mem` reads a guest address
/// there). Natively nothing: a native harness reads memory through the bot protocol.
static GUEST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static GUEST_SIZE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The program's guest memory is `len` bytes at `base` (see GUEST).
pub fn note_guest_memory(base: *const u8, len: usize) {
    if cfg!(target_family = "wasm") {
        GUEST.store(base as usize as u32, std::sync::atomic::Ordering::Relaxed);
        GUEST_SIZE.store(
            len.min(u32::MAX as usize) as u32,
            std::sync::atomic::Ordering::Relaxed,
        );
        host().word("guest", &GUEST);
        host().word("guestSize", &GUEST_SIZE);
    }
}

/// Wait until the refresh count (refresh_count) is past `seen`, or for `max`, whichever comes
/// first; without a count, for `max`. Counted as waiting, as `sleep` is.
pub fn wait_refresh(seen: u32, max: std::time::Duration) {
    if vclock::on() {
        return vclock::advance(max);
    }
    #[cfg(target_family = "wasm")]
    {
        let start = wasm::now_ms();
        wasm::wait_refresh(seen, max.as_secs_f64() * 1e3);
        frameclock::note_wait(wasm::now_ms() - start);
    }
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = seen;
        std::thread::sleep(max);
    }
}

#[derive(Clone, Copy)]
pub struct AudioSpec {
    pub sample_rate: u32,
    pub channels: u32,
}

/// Paces an audio stream that nothing plays (no device, or a web page the user hasn't touched
/// yet): its queue drains at the real-time rate. A program that waits for its sounds to end,
/// or refills a buffer as playback advances, then keeps going as if they were heard.
pub struct Drain {
    bytes_per_ms: f64,
    queued: f64,
    last_ms: Option<u32>,
}

impl Drain {
    pub fn new(spec: AudioSpec) -> Self {
        let bytes_per_ms = (spec.sample_rate * spec.channels * 2) as f64 / 1000.0; // 16-bit
        Drain {
            bytes_per_ms,
            queued: 0.0,
            last_ms: None,
        }
    }

    /// Bytes still queued at `now_ms`.
    pub fn queued(&mut self, now_ms: u32) -> u32 {
        if let Some(last) = self.last_ms {
            let elapsed = now_ms.wrapping_sub(last) as f64;
            self.queued = (self.queued - elapsed * self.bytes_per_ms).max(0.0);
        }
        self.last_ms = Some(now_ms);
        self.queued as u32
    }

    pub fn put(&mut self, now_ms: u32, len: usize) {
        self.queued(now_ms);
        self.queued += len as f64;
    }
}

/// The queue a program sees of a ring that a page plays (the web's AudioWorklet), switched by the
/// page's own flag: the ring's queue while the page's AudioContext runs, a wall-clock `Drain`
/// while it doesn't. "Doesn't" covers not yet started (no tap yet), suspended (a hidden page) and
/// iOS's "interrupted" (a call, another app's audio); web/audiostate.ts publishes the flag from
/// AudioContext.state. The program's sound then keeps time as on Windows, where the device always
/// plays: cursors advance and sounds end, so a game that waits on them carries on.
///
/// This deliberately differs from Wine: dlls/dsound/mixer.c DSOUND_PerformMix mixes only what the
/// device consumed, so Wine's cursors stop with a stalled device. Windows' devices don't stall;
/// a browser's do.
///
/// No double counting at a switch. When the page stops, what the ring held won't play and the
/// drain starts empty. When it plays again, the page has skipped the ring's reader to its writer
/// (audiostate.ts), and what was put meanwhile went to the drain only.
pub struct RingQueue {
    spec: AudioSpec,
    drain: Drain,
    /// Whether the page played at the last look (None before the first).
    playing: Option<bool>,
}

impl RingQueue {
    pub fn new(spec: AudioSpec) -> Self {
        RingQueue {
            spec,
            drain: Drain::new(spec),
            playing: None,
        }
    }

    /// The queue (bytes) at `now` (ms), with the page's flag and the ring's counters; and
    /// Some(playing) when this look found the page switched since the last.
    pub fn queued(
        &mut self,
        running: bool,
        read: u32,
        write: u32,
        now: u32,
    ) -> (u32, Option<bool>) {
        let switched = match self.playing {
            Some(was) if was != running => Some(running),
            _ => None,
        };
        if !running && self.playing != Some(false) {
            self.drain = Drain::new(self.spec);
        }
        self.playing = Some(running);
        if running {
            (write.wrapping_sub(read), switched)
        } else {
            (self.drain.queued(now), switched)
        }
    }

    /// Data put while the page doesn't play: drained by the clock, not written to the ring.
    pub fn put_idle(&mut self, now: u32, len: usize) {
        if self.playing != Some(false) {
            self.drain = Drain::new(self.spec);
            self.playing = Some(false);
        }
        self.drain.put(now, len);
    }
}

bitflags::bitflags! {
    #[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
    pub struct MouseButton: u16 {
        const Left = 1 << 0;
        const Middle = 1 << 1;
        const Right = 1 << 2;
    }
}

/// x and y of a button event without a position (under a browser's pointer lock): it
/// happened wherever user32's tracked cursor is.
pub const AT_CURSOR: u32 = u32::MAX;

pub struct MouseMessage {
    pub x: u32,
    pub y: u32,
    /// In a click, which button triggered the click.
    pub button: MouseButton,
    /// Bitfield, which buttons are pressed.
    pub buttons: MouseButton,
    /// The host's time() when the event happened, where the host knows it (the web page: the
    /// browser's event.timeStamp, so an event the page took late still carries when it happened);
    /// None: when it is taken.
    pub time: Option<u32>,
}

/// A key press/release, described the way DOS-era Windows apps expect: by
/// PC/AT scan code (what DirectInput calls DIK_*) plus virtual key code.
pub struct KeyMessage {
    /// PC "set 1" scan code, without the 0xe0 prefix of extended keys.
    pub scancode: u8,
    /// Windows VK_* code. Uses the side-specific code (VK_RSHIFT, not VK_SHIFT)
    /// where one exists; user32 widens it for window messages.
    pub vkey: u8,
    /// Key from the extended (0xe0-prefixed) part of the keyboard: arrows,
    /// right ctrl/alt, keypad enter. Distinguishes e.g. arrow up from keypad 8,
    /// which share scan code 0x48.
    pub extended: bool,
    /// Event produced by auto-repeat rather than a fresh press.
    pub repeat: bool,
    /// The host's time() when the key went down or up, where the host knows it (as
    /// MouseMessage::time); None: when it is taken.
    pub time: Option<u32>,
}

pub enum Message {
    #[cfg(not(target_family = "wasm"))] // no "quit" menu on web
    Quit,
    #[cfg(not(target_family = "wasm"))] // no paint on web, browser does painting
    Paint,
    MouseDown(MouseMessage),
    MouseUp(MouseMessage),
    MouseMove(MouseMessage),
    /// Motion without a position (a browser's pointer lock): user32 moves the cursor it
    /// tracks by (dx, dy), so a game that re-centers it with SetCursorPos sees the deltas.
    MouseMotion(i32, i32),
    /// Put the program's cursor at (x, y), client pixels: a touch, or a pointer without lock.
    /// For a program that draws its own cursor from relative motion, user32 drives that
    /// cursor there (see MessageQueue::cursor_to); `home` re-finds it first instead of trusting
    /// where the last MouseTo left it.
    MouseTo {
        x: i32,
        y: i32,
        home: bool,
    },
    /// The pointer is at (x, y), client pixels, as far as the next MouseTo is concerned: it
    /// (re)entered the game, the page got the focus back, the pointer lock was released, or other
    /// input came (web host.ts). Where it was before is stale, so this is no motion: the
    /// cursor is re-found there without a turn of a 3D view (user32 MessageQueue::rebase).
    MouseRebase {
        x: i32,
        y: i32,
    },
    /// The mouse wheel turned by this many WHEEL_DELTA units (120 a notch; positive is away
    /// from the user), with the cursor where user32 tracks it.
    MouseWheel(i32),
    /// Scroll the program's view by (dx, dy) of its pixels (a touch drag, web): for a program
    /// with a hook that moves its view itself (winapi user32::take_view_scroll), else ignored.
    ViewScroll(i32, i32),
    KeyDown(KeyMessage),
    KeyUp(KeyMessage),
    /// The host window or page has the focus again (SDL WINDOW_FOCUS_GAINED; web focus or shown
    /// again) after a Deactivate: user32 tells the program it is the active, focused application
    /// again, as Windows does when the user switches back to it (WM_ACTIVATEAPP(TRUE),
    /// WM_NCACTIVATE, WM_ACTIVATE, WM_SETFOCUS). A program that went inactive (Halo: on
    /// WM_KILLFOCUS, WM_ACTIVATEAPP 0, a minimizing WM_SIZE) stops drawing until it hears so.
    /// Without a Deactivate before it, nothing changes.
    Activate,
    /// The host window or page lost the focus (SDL WINDOW_FOCUS_LOST; web blur or hidden):
    /// user32 tells the program another application took the foreground (WM_NCACTIVATE(FALSE),
    /// WM_ACTIVATE(WA_INACTIVE), WM_ACTIVATEAPP(FALSE), WM_KILLFOCUS). Issue 1626.
    Deactivate,
    /// The user or the window manager gave the window this client size, or minimized or restored
    /// it. Only for a program that uses the host's Vulkan (`use_vulkan`): the size of what it draws
    /// follows (deusex-web plans/VULKAN.md 4.4). `Window::client_size` says which it is by the time
    /// this is dealt with; that may be the one the program gave it.
    #[cfg(not(target_family = "wasm"))]
    Resized,
    #[cfg(not(target_family = "wasm"))]
    Minimized,
    #[cfg(not(target_family = "wasm"))]
    Restored {
        maximized: bool,
    },
}

/// A report for test runs (winapi crash.rs): `kind` "fail" (a failure: a JSON object) or
/// "coverage" (a coverage build's arrays). Natively a `THESEUS_FAIL {json}` line on stderr; on
/// the web a message to the page (web/testrun.ts), which prints that line on its console.
#[cfg(not(target_family = "wasm"))]
pub fn report(kind: &str, json: &str) {
    eprintln!("THESEUS_{} {json}", kind.to_ascii_uppercase());
}

/// A configuration variable (THESEUS_CMDLINE, THESEUS_INPUT...): the environment natively;
/// on the web, which has none, values the page sets with `set_env` before starting. A
/// THESEUS_X key is read as UTSUSHI_X first, then THESEUS_X (envvar::lookup).
#[cfg(not(target_family = "wasm"))]
pub fn env_var(key: &str) -> Option<String> {
    envvar::var(key).ok()
}

#[cfg(target_family = "wasm")]
static ENV: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// A configuration variable: the values the page set with `set_env` (see the native one).
#[cfg(target_family = "wasm")]
pub fn env_var(key: &str) -> Option<String> {
    page_env_var(&ENV.lock().unwrap(), key)
}

/// `key` among `env`, the page's variables in the order set: the last set of a name wins, and
/// a THESEUS_X key is read as UTSUSHI_X first, then THESEUS_X (envvar::lookup).
#[cfg(any(target_family = "wasm", test))]
fn page_env_var(env: &[(String, String)], key: &str) -> Option<String> {
    envvar::lookup(key, |name| {
        env.iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    })
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn set_env(key: &str, value: &str) {
    ENV.lock()
        .unwrap()
        .push((key.to_string(), value.to_string()));
}

/// Which winapi calls to trace, in the syntax `trace::init` parses.
#[cfg(not(target_family = "wasm"))]
pub fn trace_spec() -> String {
    envvar::var("THESEUS_TRACE").unwrap_or_default()
}

/// The web build has no environment to read a spec from, so the page sets one
/// with `set_trace` before starting the program. Tracing every call is slow
/// enough to change how a program behaves, so it is off unless asked for.
#[cfg(target_family = "wasm")]
static TRACE_SPEC: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

#[cfg(target_family = "wasm")]
pub fn trace_spec() -> String {
    TRACE_SPEC.lock().unwrap().clone()
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn set_trace(spec: &str) {
    *TRACE_SPEC.lock().unwrap() = spec.to_string();
}

pub fn init() {
    logger::init();
    LazyLock::force(&HOST);
}

pub fn host() -> &'static Host {
    &*HOST
}

/// Fill `buf` with random bytes from the platform's cryptographic source: natively the OS's
/// (/dev/urandom), on the web the worker's crypto.getRandomValues (in 65536-byte calls, its
/// limit, into a fresh unshared array: it refuses views of the shared wasm memory). False when
/// there is no such source or it fails (`buf` is then unspecified). Called from the wasm
/// glue, not through the page's message channel (web/host.ts), so no page changes.
pub fn random_bytes(buf: &mut [u8]) -> bool {
    #[cfg(target_family = "wasm")]
    {
        use wasm_bindgen::JsCast;
        let global = js_sys::global();
        let Ok(crypto) = js_sys::Reflect::get(&global, &"crypto".into()) else {
            return false;
        };
        let Ok(get) = js_sys::Reflect::get(&crypto, &"getRandomValues".into()) else {
            return false;
        };
        let Ok(get) = get.dyn_into::<js_sys::Function>() else {
            return false;
        };
        for chunk in buf.chunks_mut(65536) {
            let n = u32::try_from(chunk.len()).unwrap_or(65536);
            let arr = js_sys::Uint8Array::new_with_length(n);
            if get.call1(&crypto, &arr).is_err() {
                return false;
            }
            arr.copy_to(chunk);
        }
        true
    }
    #[cfg(not(target_family = "wasm"))]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(buf))
            .is_ok()
    }
}

#[cfg(test)]
mod env_tests {
    fn page(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// The page's variables (web): the old name, the new name, the new one winning, the last
    /// set winning within a name.
    #[test]
    fn page_env_var() {
        let env = page(&[("THESEUS_CMDLINE", "a.exe"), ("UTSUSHI_CWD", "C:\\x")]);
        assert_eq!(
            super::page_env_var(&env, "THESEUS_CMDLINE").as_deref(),
            Some("a.exe")
        );
        assert_eq!(
            super::page_env_var(&env, "THESEUS_CWD").as_deref(),
            Some("C:\\x")
        );
        assert_eq!(super::page_env_var(&env, "THESEUS_INPUT"), None);
        let env = page(&[
            ("UTSUSHI_SCREEN", "800x600"),
            ("THESEUS_SCREEN", "640x480"),
            ("THESEUS_TRACE", "a"),
            ("THESEUS_TRACE", "b"),
        ]);
        assert_eq!(
            super::page_env_var(&env, "THESEUS_SCREEN").as_deref(),
            Some("800x600")
        );
        assert_eq!(
            super::page_env_var(&env, "THESEUS_TRACE").as_deref(),
            Some("b")
        );
    }

    /// The process environment (native), with names no other test uses.
    #[test]
    fn env_var_native() {
        // SAFETY: only this test touches these names.
        unsafe {
            std::env::set_var("THESEUS_HOST_ENV_SELFTEST_OLD", "1");
            std::env::set_var("UTSUSHI_HOST_ENV_SELFTEST_NEW", "2");
            std::env::set_var("THESEUS_HOST_ENV_SELFTEST_NEW", "1");
        }
        assert_eq!(
            super::env_var("THESEUS_HOST_ENV_SELFTEST_OLD").as_deref(),
            Some("1")
        );
        assert_eq!(
            super::env_var("THESEUS_HOST_ENV_SELFTEST_NEW").as_deref(),
            Some("2")
        );
        assert_eq!(super::env_var("THESEUS_HOST_ENV_SELFTEST_NONE"), None);
    }
}

#[cfg(test)]
mod random_tests {
    /// Two draws differ and aren't all zero; an empty buffer is fine; a buffer larger than one
    /// getRandomValues call (65536) is filled to its end.
    #[test]
    fn random_bytes() {
        let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
        assert!(super::random_bytes(&mut a));
        assert!(super::random_bytes(&mut b));
        assert_ne!(a, b);
        assert_ne!(a, [0; 32]);
        assert!(super::random_bytes(&mut []));
        let mut big = vec![0u8; 65536 * 2 + 100];
        assert!(super::random_bytes(&mut big));
        assert!(big.iter().rev().take(64).any(|&x| x != 0));
    }
}

/// The wall clock: milliseconds since 1970-01-01 UTC, and the local time's offset from UTC in
/// minutes (natively 0: local time is UTC there).
pub fn wall_clock() -> (f64, i32) {
    if vclock::on() {
        return (vclock::wall_ms(), 0);
    }
    #[cfg(target_family = "wasm")]
    {
        let now = js_sys::Date::new_0();
        (now.get_time(), -(now.get_timezone_offset() as i32))
    }
    #[cfg(not(target_family = "wasm"))]
    {
        let d = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        (d.as_millis() as f64, 0)
    }
}

/// Run `f` on a thread of its own: a host thread natively, a worker on the web (the page starts
/// it on the same memory, and it calls `thread_entry`). Err if it couldn't be started.
pub fn spawn_thread(name: String, f: Box<dyn FnOnce() + Send>) -> Result<(), String> {
    #[cfg(all(target_family = "wasm", feature = "wasm_worker"))]
    return wasm::spawn_thread(&name, f);
    #[cfg(all(target_family = "wasm", not(feature = "wasm_worker")))]
    return Err(format!("{name}: no threads without worker mode"));
    #[cfg(all(not(target_family = "wasm"), unix))]
    return stack::spawn_protected_thread(name, f);
    #[cfg(all(not(target_family = "wasm"), not(unix)))]
    std::thread::Builder::new()
        .name(name)
        .spawn(f)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// On the web, a DLL's translated code may be a wasm module of its own (build-wasm.sh splits it
/// out of the program's: web/wasm_split.py), which every worker that runs the code instantiates
/// (code_module_index, load_code_module). Natively, and for code that isn't split, there's none:
/// the index of the module named so (a DLL's file stem: "m00"), if it's split.
pub fn code_module_index(name: &str) -> Option<usize> {
    #[cfg(target_family = "wasm")]
    return wasm::code_module_index(name);
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = name;
        None
    }
}

/// Make split code module `index` (code_module_index) callable in this thread: read it (once
/// for all threads), compile and instantiate it in this worker (once per worker).
pub fn load_code_module(index: usize) {
    #[cfg(target_family = "wasm")]
    wasm::load_code_module(index);
    #[cfg(not(target_family = "wasm"))]
    let _ = index;
}

/// Whether split code module `index` is callable in this thread, making it so only if that
/// needs no download: it is instantiated here already, or its file is all in the page's store
/// (asked of the page at most once a second; it is then read, compiled and instantiated, which
/// takes a while for a large module). For code fetched in the background (the cold module of a
/// pruned build, runtime cold.rs). Natively there are no code modules: false.
pub fn code_module_ready(index: usize) -> bool {
    #[cfg(target_family = "wasm")]
    return wasm::code_module_ready(index);
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = index;
        false
    }
}

/// End the calling thread (not the first) from anywhere in its stack, without returning. Its
/// Rust frames are abandoned, not unwound: the caller holds no locks. Natively the host thread
/// parks for good; on the web the worker's stack is thrown away and the page ends the worker.
pub fn exit_thread() -> ! {
    #[cfg(target_family = "wasm")]
    wasm::exit_thread();
    #[cfg(not(target_family = "wasm"))]
    loop {
        std::thread::park();
    }
}

#[cfg(test)]
mod ring_queue_tests {
    use super::*;

    const SPEC: AudioSpec = AudioSpec {
        sample_rate: 44100,
        channels: 2,
    };

    /// While the page plays, the ring's queue, and no switch however long.
    #[test]
    fn playing_uses_the_ring() {
        let mut q = RingQueue::new(SPEC);
        let mut read = 0u32;
        for ms in (0..120_000).step_by(10) {
            read = read.wrapping_add(1764);
            assert_eq!(
                q.queued(true, read, read.wrapping_add(8000), ms),
                (8000, None)
            );
        }
    }

    /// The page stops (suspend, interrupted): one switch, then the queue drains by the clock,
    /// data put meanwhile included, whatever the ring's counters say. It plays again: one switch
    /// back, and the ring's queue (the page skipped its reader to the writer: empty).
    #[test]
    fn stop_and_play_switch_once_each_way() {
        let mut q = RingQueue::new(SPEC);
        assert_eq!(q.queued(true, 1000, 9000, 0), (8000, None));
        // Suspended: what the ring held won't play; the drain starts empty.
        assert_eq!(q.queued(false, 1000, 9000, 10), (0, Some(false)));
        q.put_idle(10, 17640);
        let (n, s) = q.queued(false, 1000, 9000, 60);
        assert_eq!(s, None);
        assert!((8810..=8830).contains(&n), "{n}"); // 50 ms of 100 played
        assert_eq!(q.queued(false, 1000, 9000, 5000), (0, None));
        // Resumed: the page set read = write.
        assert_eq!(q.queued(true, 9000, 9000, 5010), (0, Some(true)));
        assert_eq!(q.queued(true, 9000, 13000, 5011), (4000, None));
    }

    /// Before the first tap: the drain from the start, and no switch reported for the first look.
    #[test]
    fn not_started_drains() {
        let mut q = RingQueue::new(SPEC);
        assert_eq!(q.queued(false, 0, 0, 0), (0, None));
        q.put_idle(0, 1764);
        let (n, _) = q.queued(false, 0, 0, 5);
        assert!((870..=890).contains(&n), "{n}");
    }
}

/// Wait while `*word` is `val`, at most `timeout_ns`, or until `word_wake` (web workers:
/// `memory.atomic.wait32`; without the worker build, return at once). For winapi's parallel-mode
/// lock (gil.rs plock).
#[cfg(target_family = "wasm")]
pub fn word_wait(word: &std::sync::atomic::AtomicU32, val: u32, timeout_ns: i64) {
    #[cfg(feature = "wasm_worker")]
    unsafe {
        std::arch::wasm32::memory_atomic_wait32(word.as_ptr() as *mut i32, val as i32, timeout_ns);
    }
    #[cfg(not(feature = "wasm_worker"))]
    let _ = (word, val, timeout_ns);
}

/// Wake up to `n` waiters in `word_wait` on `word`.
#[cfg(target_family = "wasm")]
pub fn word_wake(word: &std::sync::atomic::AtomicU32, n: u32) {
    #[cfg(feature = "wasm_worker")]
    unsafe {
        std::arch::wasm32::memory_atomic_notify(word.as_ptr() as *mut i32, n);
    }
    #[cfg(not(feature = "wasm_worker"))]
    let _ = (word, n);
}
