//! Interface for the host environment, for APIs like "create window" or "play sound".
//! Implemented using SDL or web technologies.

#![cfg_attr(
    all(target_family = "wasm", feature = "wasm_worker"),
    feature(stdarch_wasm_atomic_wait, alloc_error_hook)
)]

use std::sync::LazyLock;

pub mod fs;
#[cfg(not(target_family = "wasm"))]
mod sdl;
mod single_thread;
pub mod vclock;
#[cfg(not(target_family = "wasm"))]
pub use sdl::*;
pub use single_thread::SingleThreader;

#[cfg(target_family = "wasm")]
mod wasm;
#[cfg(target_family = "wasm")]
pub use wasm::*;

static HOST: LazyLock<Host> = LazyLock::new(Host::new);

/// `std::thread::sleep`, counted as time the program waited rather than worked: on the web, the
/// page's telemetry reports the program's own work per frame (see wasm.rs `frame_busy_ms`).
pub fn sleep(duration: std::time::Duration) {
    if vclock::on() {
        return vclock::advance(duration);
    }
    #[cfg(target_family = "wasm")]
    let start = wasm::now_ms();
    std::thread::sleep(duration);
    #[cfg(target_family = "wasm")]
    wasm::note_wait(wasm::now_ms() - start);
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
        wasm::note_wait(wasm::now_ms() - start);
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
        wasm::note_wait(wasm::now_ms() - start);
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

/// The queue of a ring that an audio callback plays from (the web page's AudioWorklet), as the
/// program should see it. A ring marked running whose reader hasn't moved for `STALL_MS` while
/// bytes wait is stalled: a suspended AudioContext (iOS after backgrounding or an interruption, a
/// hidden tab). The queue then drains by wall clock (`Drain`), and new data goes there instead of
/// into the ring. Cursors keep advancing in real time, as on Windows, where the device always
/// consumes. Games that spin on a play cursor (Bink) or pace themselves by it would otherwise
/// stall with the browser.
///
/// This deliberately differs from Wine. dlls/dsound/mixer.c DSOUND_PerformMix mixes only what the
/// device has consumed (IAudioClient_GetCurrentPadding), so Wine's cursors stop with a stalled
/// device. Windows' devices don't stall; browser audio does.
///
/// When the reader moves again, the bytes that waited in the ring through the stall were drained
/// by wall clock already. They play, but the queue doesn't count them again.
pub struct RingWatch {
    spec: AudioSpec,
    last_read: u32,
    /// When the reader last moved (or the watch first looked), ms.
    moved_ms: Option<u32>,
    stall: Option<Drain>,
    /// Bytes at the ring's read end already drained by wall clock, from the reader at `skip_from`.
    skip: u32,
    skip_from: u32,
}

impl RingWatch {
    /// How long a reader may stay put with bytes waiting before the ring counts as stalled.
    /// Worklets render 128-frame quanta (about 3 ms), but browsers run them in bursts of a device
    /// buffer (10-25 ms; more on some Android and Bluetooth outputs). A stall shorter than this is
    /// a hiccup that the queue absorbs.
    pub const STALL_MS: u32 = 60;

    pub fn new(spec: AudioSpec) -> Self {
        RingWatch {
            spec,
            last_read: 0,
            moved_ms: None,
            stall: None,
            skip: 0,
            skip_from: 0,
        }
    }

    /// Whether the ring counts as stalled now (new data goes to `put`, not the ring).
    pub fn stalled(&self) -> bool {
        self.stall.is_some()
    }

    /// The queue (bytes) of a running ring with these read and write counters at `now` (ms).
    pub fn queued(&mut self, read: u32, write: u32, now: u32) -> u32 {
        let in_ring = write.wrapping_sub(read);
        if self.moved_ms.is_none() || read != self.last_read || in_ring == 0 {
            if self.stall.take().is_some() {
                // Resumed: what the ring holds now waited through the stall.
                self.skip = in_ring;
                self.skip_from = read;
            }
            self.last_read = read;
            self.moved_ms = Some(now);
        } else if self.stall.is_none()
            && now.wrapping_sub(self.moved_ms.unwrap_or(now)) >= Self::STALL_MS
        {
            let mut drain = Drain::new(self.spec);
            drain.put(
                now,
                (in_ring - self.unplayed_skip(read).min(in_ring)) as usize,
            );
            self.stall = Some(drain);
        }
        if let Some(drain) = &mut self.stall {
            return drain.queued(now);
        }
        in_ring - self.unplayed_skip(read).min(in_ring)
    }

    /// Data written while stalled: counted by the drain, not the ring.
    pub fn put(&mut self, now: u32, len: usize) {
        if let Some(drain) = &mut self.stall {
            drain.put(now, len);
        }
    }

    fn unplayed_skip(&self, read: u32) -> u32 {
        self.skip.saturating_sub(read.wrapping_sub(self.skip_from))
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
    /// The mouse wheel turned by this many WHEEL_DELTA units (120 a notch; positive is away
    /// from the user), with the cursor where user32 tracks it.
    MouseWheel(i32),
    /// Scroll the program's view by (dx, dy) of its pixels (a touch drag, web): for a program
    /// with a hook that moves its view itself (winapi user32::take_view_scroll), else ignored.
    ViewScroll(i32, i32),
    KeyDown(KeyMessage),
    KeyUp(KeyMessage),
    /// The page is shown and focused again (web): user32 tells the program it is the active,
    /// focused application again. A program that went inactive (Halo: on WM_KILLFOCUS,
    /// WM_ACTIVATEAPP 0, a minimizing WM_SIZE) stops drawing until it hears so, and nothing
    /// else would say it.
    Activate,
}

/// A report for test runs (winapi crash.rs): `kind` "fail" (a failure: a JSON object) or
/// "coverage" (a coverage build's arrays). Natively a `THESEUS_FAIL {json}` line on stderr; on
/// the web a message to the page (web/testrun.ts), which prints that line on its console.
#[cfg(not(target_family = "wasm"))]
pub fn report(kind: &str, json: &str) {
    eprintln!("THESEUS_{} {json}", kind.to_ascii_uppercase());
}

/// A configuration variable (THESEUS_CMDLINE, THESEUS_INPUT...): the environment natively;
/// on the web, which has none, values the page sets with `set_env` before starting.
#[cfg(not(target_family = "wasm"))]
pub fn env_var(key: &str) -> Option<String> {
    std::env::var(key).ok()
}

#[cfg(target_family = "wasm")]
static ENV: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// A configuration variable: the values the page set with `set_env` (see the native one).
#[cfg(target_family = "wasm")]
pub fn env_var(key: &str) -> Option<String> {
    ENV.lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone()) // the last set wins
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
    std::env::var("THESEUS_TRACE").unwrap_or_default()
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
    #[cfg(not(target_family = "wasm"))]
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
mod ring_watch_tests {
    use super::*;

    const SPEC: AudioSpec = AudioSpec {
        sample_rate: 44100,
        channels: 2,
    };
    /// 44100 Hz stereo 16-bit: 176.4 bytes a ms.
    const PER_MS: u32 = 176;

    /// A reader that moves: the ring's own queue.
    #[test]
    fn moving_reader_uses_the_ring() {
        let mut w = RingWatch::new(SPEC);
        let mut read = 0;
        for ms in (0..1000).step_by(20) {
            read += 20 * PER_MS;
            assert_eq!(w.queued(read, read + 8000, ms), 8000);
            assert!(!w.stalled());
        }
    }

    /// A reader that stops with bytes waiting (a suspended AudioContext): after STALL_MS the
    /// queue drains by wall clock, and data put meanwhile drains too, at the stream's rate.
    #[test]
    fn stalled_reader_drains_by_wall_clock() {
        let mut w = RingWatch::new(SPEC);
        assert_eq!(w.queued(1000, 9000, 0), 8000);
        assert_eq!(w.queued(1000, 9000, RingWatch::STALL_MS - 1), 8000);
        assert!(!w.stalled());
        let t = RingWatch::STALL_MS;
        assert_eq!(w.queued(1000, 9000, t), 8000);
        assert!(w.stalled());
        // 10 ms later: 10 ms of it played (by the clock).
        let q = w.queued(1000, 9000, t + 10);
        assert!(
            (8000 - 10 * PER_MS - 8..=8000 - 10 * PER_MS + 8).contains(&q),
            "{q}"
        );
        // Data put while stalled drains as well.
        w.put(t + 10, 4000);
        let q2 = w.queued(1000, 9000, t + 20);
        assert!(
            (q + 4000 - 10 * PER_MS - 8..=q + 4000 - 10 * PER_MS + 8).contains(&q2),
            "{q2}"
        );
        // Long enough: empty, as a device would have played it all.
        assert_eq!(w.queued(1000, 9000, t + 1000), 0);
    }

    /// The reader moves again: back to the ring, without counting what waited in it through
    /// the stall (the clock drained that already).
    #[test]
    fn resumed_reader_skips_what_was_drained() {
        let mut w = RingWatch::new(SPEC);
        w.queued(1000, 9000, 0);
        w.queued(1000, 9000, 100);
        assert!(w.stalled());
        // Resumes: 128 frames played; 7488 stale bytes still in the ring count as nothing.
        assert_eq!(w.queued(1512, 9000, 200), 0);
        assert!(!w.stalled());
        // New data written after the resume counts; the stale bytes play out uncounted.
        assert_eq!(w.queued(1512, 13000, 201), 4000);
        assert_eq!(w.queued(9000, 13000, 240), 4000);
        assert_eq!(w.queued(11000, 13000, 250), 2000);
    }

    /// An empty ring whose reader doesn't move (nothing to play) isn't stalled.
    #[test]
    fn empty_ring_is_not_stalled() {
        let mut w = RingWatch::new(SPEC);
        for ms in (0..1000).step_by(50) {
            assert_eq!(w.queued(5000, 5000, ms), 0);
            assert!(!w.stalled());
        }
    }
}
