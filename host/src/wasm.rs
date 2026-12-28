use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering},
};

use web_sys::wasm_bindgen::prelude::*;

use crate as host;
// The frame clock (note_wait, frame_busy_ms): frameclock.rs, on every target.
use crate::frameclock::{frame_busy_ms, frame_times, note_wait};

/// Frames the program sent the page (2D renders and GL frames), for test harnesses: frames sent
/// that the page doesn't show are frames lost on the way; none sent while the page shows none is
/// a static screen, or a program that stopped presenting (globalThis.guestWords.presents).
static PRESENTS: AtomicU32 = AtomicU32::new(0);

fn note_present() {
    if PRESENTS.fetch_add(1, Ordering::Relaxed) == 0 {
        host::host().word("presents", &PRESENTS);
    }
}

pub struct Surface {
    id: i32,
}

impl Drop for Surface {
    /// The page frees the surface's texture and framebuffer (or canvas): a game releasing
    /// offscreen surfaces kept them for the session (deusex-web issue 1792). Sent after any
    /// render naming it, on the same channel.
    fn drop(&mut self) {
        if self.id == FAILED {
            return;
        }
        let args = js_sys::Array::of1(&JsValue::from(self.id));
        host::host()
            .chan
            .lock()
            .unwrap()
            .send_async("free_surface", args);
    }
}

impl Surface {
    pub fn new(width: u32, height: u32) -> Self {
        let id = host::host()
            .chan
            .lock()
            .unwrap()
            .create_surface(width, height);
        Self { id }
    }

    pub fn set_pixels(&mut self, pixels: &[u8], _stride: u32) {
        // TODO: investigate using OffscreenCanvas here instead,
        // https://news.ycombinator.com/item?id=48297805
        host::host()
            .chan
            .lock()
            .unwrap()
            .set_pixels(self.id, pixels);
    }

    /// 8-bit pixels, `width` to a row, and their palette (256 entries of R, G, B and a flags
    /// byte): the page looks the colors up as it draws (web/present.ts), so a frame crosses as
    /// a quarter of the bytes of RGBA.
    pub fn set_indexed(&mut self, pixels: &[u8], _width: u32, palette: &[u8; 1024]) {
        host::host()
            .chan
            .lock()
            .unwrap()
            .set_indexed(self.id, pixels, palette);
    }

    /// As set_indexed, but the program doesn't wait for the page to take the frame (a copy goes):
    /// false, and nothing sent, while the page hasn't taken the last one (it's busy: WebGL's
    /// setup takes up to 160 ms in WebKit, and a DOS program's sound, made on this worker, ran
    /// dry while it waited, issue 1916). The caller sends the frame again later.
    pub fn post_indexed(&mut self, pixels: &[u8], _width: u32, palette: &[u8; 1024]) -> bool {
        host::host()
            .chan
            .lock()
            .unwrap()
            .post_indexed(self.id, pixels, palette)
    }
}

pub struct Window {
    id: i32,
}

impl Window {
    pub fn new(title: &str, width: u32, height: u32) -> Self {
        let id = host::host()
            .chan
            .lock()
            .unwrap()
            .create_window(title, width, height);
        Window { id }
    }

    pub fn create_surface(&mut self, width: u32, height: u32) -> Surface {
        Surface::new(width, height)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        host::host()
            .chan
            .lock()
            .unwrap()
            .resize_window(self.id, width, height);
    }

    pub fn render(&mut self, surface: &mut Surface) {
        if self.id != FAILED {
            note_present();
        }
        host::host()
            .chan
            .lock()
            .unwrap()
            .render(self.id, surface.id);
    }
}

/// Audio for the page: a ring of 16-bit samples in wasm memory, which the page's AudioWorklet
/// reads straight from the shared memory (web/audio.ts). The worker never yields to the page,
/// so neither side waits: the program writes ahead, the worklet takes what it plays, and each
/// moves its own counter.
#[repr(C)]
struct Ring {
    /// Bytes written by the program and read by the worklet, from the start, wrapping at 2^32
    /// (a multiple of the ring's size).
    write: AtomicU32,
    read: AtomicU32,
    /// Set by the page while its AudioContext runs. Until the user first touches the page
    /// (browsers start audio only then), or while the browser suspends it, nothing plays and
    /// the stream drains on its own instead (see host::Drain).
    running: AtomicU32,
    /// Set by the page once the closed stream's player has stopped and touches the ring no more
    /// (web/audio.ts RELEASED): the ring can serve another stream (RINGS).
    released: AtomicU32,
    data: std::cell::UnsafeCell<[u8; RING_BYTES]>,
}
unsafe impl Sync for Ring {}

/// About 1.5 s of 44.1 kHz stereo.
const RING_BYTES: usize = 1 << 18;

/// Rings of closed streams, for the next one once the page let go of them (issue 963).
static RINGS: crate::ringpool::RingPool<Ring> = crate::ringpool::RingPool::new();

pub struct AudioStream {
    ring: &'static Ring,
    /// The ring's queue while the page plays it, a wall-clock drain while it doesn't
    /// (host::RingQueue, switched by the page's `running` flag).
    queue: Mutex<host::RingQueue>,
    spec: host::AudioSpec,
    /// Bytes put_data couldn't fit in the ring: since the last report, in all, and when that
    /// report was (real ms).
    dropped: Mutex<(u64, u64, f64)>,
}

impl AudioStream {
    pub fn is_open(&self) -> bool {
        true
    }

    /// The stream's id in logs: its ring's address, as the page's audio lines give it.
    pub fn id(&self) -> u32 {
        self.ring as *const Ring as u32
    }

    /// Whether the page is playing the stream now (its AudioContext runs): not before the user's
    /// first touch, nor while the page or the browser holds it suspended (a pause, a call).
    pub fn is_playing(&self) -> bool {
        self.ring.running.load(Ordering::Acquire) != 0
    }

    pub fn queued_bytes(&self) -> u32 {
        // Under the virtual clock a position read moves it as a clock read does (issue 964:
        // the drain otherwise never ends for a program spinning on the position).
        if crate::vclock::on() {
            crate::vclock::advance(std::time::Duration::from_nanos(crate::vclock::QUERY_NS));
        }
        let ring = self.ring;
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let (queued, switched) = queue.queued(
            ring.running.load(Ordering::Acquire) != 0,
            ring.read.load(Ordering::Acquire),
            ring.write.load(Ordering::Relaxed),
            host::host().time(),
        );
        match switched {
            Some(true) => log::warn!("audio: the page's audio plays again: the ring's queue"),
            Some(false) => {
                log::warn!("audio: the page's audio stopped: the queue drains by the clock")
            }
            None => {}
        }
        queued
    }

    pub fn put_data(&self, data: &[u8]) {
        let ring = self.ring;
        if ring.running.load(Ordering::Acquire) == 0 {
            self.queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .put_idle(host::host().time(), data.len());
            return;
        }
        let write = ring.write.load(Ordering::Relaxed);
        let free = RING_BYTES - write.wrapping_sub(ring.read.load(Ordering::Acquire)) as usize;
        let len = data.len().min(free);
        if len < data.len() {
            self.note_dropped(data.len() - len);
        }
        let at = write as usize % RING_BYTES;
        let first = len.min(RING_BYTES - at);
        // Only the bytes past `write` change, which the worklet doesn't read until the store
        // below publishes them.
        unsafe {
            let base = ring.data.get() as *mut u8;
            std::ptr::copy_nonoverlapping(data.as_ptr(), base.add(at), first);
            std::ptr::copy_nonoverlapping(data.as_ptr().add(first), base, len - first);
        }
        ring.write
            .store(write.wrapping_add(len as u32), Ordering::Release);
    }

    pub fn resume(&self) {}

    /// `n` bytes didn't fit in the ring: dropped, not waited for. The worklet frees space as it
    /// plays, but it can stop at any moment without the program knowing (the context suspended
    /// for a call or a hidden page, a processor error), and this worker never yields, so a wait
    /// for space could last for good; programs that pace themselves by queued_bytes don't get
    /// here. Reported at most once a second.
    fn note_dropped(&self, n: usize) {
        let mut d = self.dropped.lock().unwrap();
        d.0 += n as u64;
        d.1 += n as u64;
        let now = now_ms();
        if now - d.2 >= 1000.0 {
            log::warn!(
                "audio: {} bytes didn't fit in the ring and were dropped ({} in all)",
                d.0,
                d.1
            );
            d.0 = 0;
            d.2 = now;
        }
    }
}

impl Drop for AudioStream {
    /// The page stops playing the ring. The ring itself stays: the page's player may still touch
    /// its counters until it has stopped, which it says through `released`; another stream
    /// takes it then (RINGS).
    fn drop(&mut self) {
        let addr = self.ring as *const Ring as u32;
        let args = js_sys::Array::of1(&JsValue::from(addr));
        host::host()
            .chan
            .lock()
            .unwrap()
            .send_async("audio_close", args);
        RINGS.retire(self.ring);
    }
}

pub struct Host {
    chan: Mutex<WebHostSendChannel>,
}

impl Host {
    pub fn new() -> Self {
        std::panic::set_hook(Box::new(console_error_panic_hook::hook));
        // An allocation that fails (wasm memory can't grow) aborts without a panic: report it
        // first, without allocating.
        #[cfg(feature = "wasm_worker")]
        std::alloc::set_alloc_error_hook(|layout| {
            use std::fmt::Write;
            let mut msg = FixedStr::<200>::new();
            let mb = core::arch::wasm32::memory_size(0) >> 4;
            let _ = write!(
                msg,
                "{{\"kind\":\"oom\",\"msg\":\"memory allocation of {} bytes failed\",\"wasmMB\":{mb}}}",
                layout.size()
            );
            report("fail", msg.as_str());
        });

        Host {
            chan: Mutex::new(WebHostSendChannel::new()),
        }
    }

    pub fn poll(&self) -> Option<host::Message> {
        self.chan.lock().unwrap().poll_message()
    }

    /// Block until the page has input. Not under `chan` (issue 973): the wait lasts until the
    /// player does something, and every other thread's file reads, saves and audio calls take
    /// `chan`. The channel holds no state (each call has its own answer word); WAITING only
    /// keeps one waiter at a time, as the page's queue answers one (web/host.ts MessageQueue).
    pub fn wait(&self) -> Option<host::Message> {
        static WAITING: Mutex<()> = Mutex::new(());
        let _one = WAITING.lock().unwrap_or_else(|e| e.into_inner());
        Some(WebHostSendChannel::new().wait_message())
    }

    /// Nothing here: the page answers `wait` when it has input (web/host.ts MessageQueue), and
    /// no worker can end that wait, so a message posted meanwhile is seen at the next input
    /// (ticket 3628). Said once.
    pub fn wake(&self) {
        static SAID: AtomicBool = AtomicBool::new(false);
        if SAID.swap(true, Ordering::Relaxed) {
            return;
        }
        log::warn!("host: wake() doesn't end the page's wait for input (ticket 3628)");
        crate::report(
            "faked",
            "{\"kind\":\"faked\",\"area\":\"host\",\"what\":\"wake(): a message posted by another thread doesn't end the page's wait for input (ticket 3628)\",\"n\":1}",
        );
    }

    pub fn create_window(&self, title: &str, width: u32, height: u32) -> Window {
        Window::new(title, width, height)
    }

    pub fn create_audio_stream(&self, spec: host::AudioSpec) -> AudioStream {
        // A closed stream's ring the page let go of, its counters back at 0 (the samples left
        // in it are never read: the player reads from `read` to `write`); or a new one, zeroed
        // in place (too big for a worker's stack).
        let ring: &'static Ring = match RINGS.take(|r| r.released.load(Ordering::Acquire) != 0) {
            Some(ring) => {
                for c in [&ring.write, &ring.read, &ring.running, &ring.released] {
                    c.store(0, Ordering::Release);
                }
                ring
            }
            None => Box::leak(unsafe { Box::<Ring>::new_zeroed().assume_init() }),
        };
        self.chan.lock().unwrap().audio_open(ring, spec);
        AudioStream {
            ring,
            queue: Mutex::new(host::RingQueue::new(spec)),
            spec,
            dropped: Mutex::new((0, 0, f64::NEG_INFINITY)),
        }
    }

    /// Monotonic time in nanoseconds, real even under the virtual clock (crate::vclock).
    pub fn real_time_ns(&self) -> u64 {
        (now_ms() * 1e6) as u64
    }

    /// Monotonic time in nanoseconds (for rdtsc); performance.now() has microsecond-ish
    /// resolution.
    pub fn time_ns(&self) -> u64 {
        if crate::vclock::on() {
            return crate::vclock::now_ns();
        }
        (now_ms() * 1e6) as u64
    }

    pub fn time(&self) -> u32 {
        time_now()
    }

    pub fn console_write(&self, text: &[u8]) {
        self.chan.lock().unwrap().console_write(text);
    }

    /// Runtime interrupts: store 0 to `*request` whenever the time in `*due` (this host's
    /// `time()` + 1, or 0 for none) is `grace_ms` past. Done by the page, in shared memory, since
    /// this worker never yields; it gets this worker's time origin to read the same clock. Under
    /// the virtual clock, which the page can't read, crate::vclock does it instead.
    pub fn start_ticker(
        &self,
        request: &'static std::sync::atomic::AtomicU32,
        due: &'static std::sync::atomic::AtomicU32,
        grace_ms: u32,
    ) {
        if crate::vclock::on() {
            return crate::vclock::add_ticker(request, due, grace_ms);
        }
        let origin = PERF.with(|p| p.time_origin());
        self.chan.lock().unwrap().ticker(
            request.as_ptr() as u32,
            due.as_ptr() as u32,
            grace_ms,
            origin,
        );
    }

    /// Fill `buf` with a file's bytes from the page (see fs::mount_remote): all of it, or with an
    /// offset the part there (fs::File's reads on demand). The page writes straight into `buf`,
    /// which may be the guest's own buffer (ReadFile). False if the page couldn't.
    /// 1 read, 2 failed; `local`: 3 instead of waiting for a download (fs::local_only). Not under
    /// `chan` (as `wait`, issue 973): a read can wait for the network, and meanwhile the threads
    /// whose turn it handed over (fs::fetch, issue 1880) open audio streams and log.
    pub fn read_file(&self, path: &str, offset: Option<u64>, buf: &mut [u8], local: bool) -> i32 {
        WebHostSendChannel::new().read_file(path, offset, buf, local)
    }

    /// Wait until the page has `len` bytes of the file from `offset` (None: all of it), copying
    /// nothing (fs::fetch). Not under `chan` (see read_file).
    pub fn fetch_file(&self, path: &str, offset: u64, len: Option<u64>) -> bool {
        WebHostSendChannel::new().fetch_file(path, offset, len)
    }

    /// Whether the page has the whole file without downloading anything (code_module_ready).
    pub fn file_here(&self, path: &str) -> bool {
        self.chan.lock().unwrap().file_here(path)
    }

    /// The guest memory in use (runtime GUEST_TOP): the page reads it for its telemetry.
    pub fn guest_top(&self, top: &'static AtomicU32) {
        let args = js_sys::Array::of1(&JsValue::from(top.as_ptr() as u32));
        self.chan.lock().unwrap().send_async("guest_top", args);
    }

    /// The display's gamma ramp from now on (gamma.rs; None: levels shown as they are): the page
    /// (web/gamma.ts) looks the finished frame up in it as it draws the canvas, the frame already
    /// shown too.
    pub fn set_gamma(&self, lut: Option<host::Lut>) {
        // (A copy: the page can't be handed a view of this memory for a call it answers later.)
        let table = lut.map_or(JsValue::UNDEFINED, |lut| {
            js_sys::Uint8Array::from(lut.bytes()).into()
        });
        let args = js_sys::Array::of1(&table);
        self.chan.lock().unwrap().send_async("set_gamma", args);
    }

    /// The program's heartbeat count (host::heartbeat): the page's telemetry reads it.
    pub fn heartbeat_counter(&self, count: &'static AtomicU32) {
        let args = js_sys::Array::of1(&JsValue::from(count.as_ptr() as u32));
        self.chan
            .lock()
            .unwrap()
            .send_async("heartbeat_counter", args);
    }

    /// The guest threads' latest calls (host::last_calls): the page's telemetry reads them.
    pub fn last_calls(&self, addr: u32, slots: u32) {
        let args = js_sys::Array::of2(&JsValue::from(addr), &JsValue::from(slots));
        self.chan.lock().unwrap().send_async("last_calls", args);
    }

    /// The last window messages delivered (host::last_messages): the page's telemetry reads them.
    pub fn last_messages(&self, addr: u32, slots: u32) {
        let args = js_sys::Array::of2(&JsValue::from(addr), &JsValue::from(slots));
        self.chan.lock().unwrap().send_async("last_messages", args);
    }

    /// A named word in wasm memory for test harnesses on the page (globalThis.guestWords[name]()):
    /// the guest's cursor (host::note_cursor), the frames it sent (PRESENTS).
    pub fn word(&self, name: &str, word: &'static AtomicU32) {
        // Straight to the page, not through `chan` (wait() once held it while it blocked for
        // input, and a GL or input thread's first frame or cursor then waited for the user).
        let args = js_sys::Array::of2(&JsValue::from(name), &JsValue::from(word.as_ptr() as u32));
        send_to_host("word", args, 0);
    }

    /// Hand a written file to the page, which keeps it across reloads. True if it did (then it
    /// can give it back with read_file).
    pub fn persist_file(&self, path: &str, data: &[u8]) -> bool {
        self.chan.lock().unwrap().write_file(path, data)
    }

    /// The program deleted a file (or renamed it away): the page forgets what it kept of it.
    pub fn forget_file(&self, path: &str) {
        self.chan.lock().unwrap().delete_file(path);
    }
}

/// Text formatted without allocating (for the allocation failure hook).
struct FixedStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> FixedStr<N> {
    fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> std::fmt::Write for FixedStr<N> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let end = self.len + s.len();
        if end > N {
            return Err(std::fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// A report for test runs (winapi crash.rs): `kind` "fail" (a failure, as a JSON object) or
/// "coverage" (where a coverage build's arrays are). The page prints failures as
/// `THESEUS_FAIL {json}` lines on its console (web/testrun.ts). Allocates nothing here.
pub fn report(kind: &str, json: &str) {
    let args = js_sys::Array::new();
    args.push(&JsValue::from(kind));
    args.push(&JsValue::from(json));
    send_to_host("report", args, 0);
}

static CRASH_CONTEXT: std::sync::OnceLock<fn() -> (u32, u32)> = std::sync::OnceLock::new();
static CRASH_LEN: AtomicU32 = AtomicU32::new(0);

/// The guest state for a failure the program couldn't report itself (a trap, the host stack
/// overflowing): `f` writes it as JSON somewhere static, returning address and length. The
/// worker asks for it after the program stopped (web/worker.ts).
pub fn set_crash_context(f: fn() -> (u32, u32)) {
    let _ = CRASH_CONTEXT.set(f);
}

/// The guest state as JSON (see set_crash_context): its address in memory, or 0 for none; the
/// length is crash_context_len's.
#[wasm_bindgen]
pub fn crash_context() -> u32 {
    let Some(f) = CRASH_CONTEXT.get() else {
        return 0;
    };
    let (ptr, len) = f();
    CRASH_LEN.store(len, Ordering::Relaxed);
    ptr
}

#[wasm_bindgen]
pub fn crash_context_len() -> u32 {
    CRASH_LEN.load(Ordering::Relaxed)
}

thread_local! {
    /// This worker's Performance object. Programs read the clock constantly (rdtsc), so it is
    /// looked up once per worker: fetching it each time cost as much as the call itself.
    static PERF: web_sys::Performance = js_sys::global()
        .unchecked_into::<web_sys::WorkerGlobalScope>()
        .performance()
        .unwrap();
}

/// performance.now().
pub(crate) fn now_ms() -> f64 {
    PERF.with(|p| p.now())
}

/// A wait for the page's answer outside worker mode (`wasm_worker`, which every build-wasm.sh
/// build has): the page can only answer once this thread returns to its event loop, which a
/// synchronous call never does, so the call can't complete. A build without the feature is a
/// configuration error (only `cargo check` makes one), not something a program can cause.
#[cfg(not(feature = "wasm_worker"))]
#[cold]
fn no_worker(call: &str) -> ! {
    panic!("host: {call} waits for the page, which needs worker mode (build with -F wasm_worker)")
}

/// A page message kind this module doesn't know: logged, and reported once per kind.
#[cold]
fn unknown_message(kind: i32) {
    static SEEN: std::sync::Mutex<Vec<i32>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.contains(&kind) {
        return;
    }
    seen.push(kind);
    log::warn!("host: unknown page message kind {kind}: skipped");
    crate::report(
        "faked",
        &format!(
            "{{\"kind\":\"faked\",\"area\":\"host\",\"what\":\"page message kind {kind} unknown: skipped\",\"n\":1}}"
        ),
    );
}

/// How many input events the page has queued for the program (see poll_message), in shared
/// memory: the page adds to it and notifies waiters (wait_input) as input arrives.
static PENDING: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// The page knows PENDING's address (it gets it with the first poll).
static REGISTERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Block for up to `ms`, or until the page has input queued for the program (it notifies
/// PENDING). Before the first poll the page can't notify, and this just sleeps.
pub(crate) fn wait_input(ms: f64) {
    if REGISTERED.load(Ordering::Relaxed) && PENDING.load(Ordering::Acquire) != 0 {
        return;
    }
    #[cfg(feature = "wasm_worker")]
    unsafe {
        std::arch::wasm32::memory_atomic_wait32(PENDING.as_ptr(), 0, (ms * 1e6) as i64);
    }
    // Without worker mode (a check build; every build-wasm.sh build has it) the main thread
    // can't block: returning early is within this wait's contract (an upper bound).
    #[cfg(not(feature = "wasm_worker"))]
    let _ = ms;
}

/// The display's refreshes, counted by the page in shared memory (0 until it has its address,
/// which goes along with the first refresh_count).
static REFRESHES: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static REFRESHES_SENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn refresh_count() -> Option<u32> {
    if !REFRESHES_SENT.swap(true, Ordering::Relaxed) {
        let args = js_sys::Array::of1(&JsValue::from(REFRESHES.as_ptr() as u32));
        host::host()
            .chan
            .lock()
            .unwrap()
            .send_async("refresh_counter", args);
    }
    match REFRESHES.load(Ordering::Acquire) {
        0 => None,
        n => Some(n as u32),
    }
}

/// Block until the page counts a refresh past `seen` (it notifies REFRESHES), or for `ms`.
pub(crate) fn wait_refresh(seen: u32, ms: f64) {
    if REFRESHES.load(Ordering::Acquire) == 0 {
        return wait_input(ms);
    }
    #[cfg(feature = "wasm_worker")]
    unsafe {
        std::arch::wasm32::memory_atomic_wait32(REFRESHES.as_ptr(), seen as i32, (ms * 1e6) as i64);
    }
    // Without worker mode, as wait_input: an early return.
    #[cfg(not(feature = "wasm_worker"))]
    let _ = (seen, ms);
}

impl Host {
    /// WebGL runs on the page (see opengl32's remote.rs): have it run the GL commands in `cmds`,
    /// then store 0 to `busy` and notify it. `frame`: they end a frame (the page may hold
    /// `busy` back to pace the program, see ?fps). The commands stay untouched until then.
    pub fn run_gl(&self, cmds: &[u32], busy: &AtomicU32, frame: bool) {
        busy.store(1, Ordering::Release);
        let args = js_sys::Array::new();
        for v in [
            cmds.as_ptr() as u32,
            cmds.len() as u32,
            busy.as_ptr() as u32,
            frame as u32,
        ] {
            args.push(&JsValue::from(v));
        }
        if frame {
            // host.ts gl_run's workerMs and guestWaitMs.
            let times = frame_times();
            args.push(&JsValue::from(times.work));
            args.push(&JsValue::from(times.guest_wait));
            note_present();
        }
        send_to_host("gl_run", args, 0);
    }

    /// Wait until the page is done with the commands sent with `busy` (run_gl).
    pub fn wait_gl(&self, busy: &AtomicU32) {
        if busy.load(Ordering::Acquire) == 0 {
            return;
        }
        let start = now_ms();
        while busy.load(Ordering::Acquire) != 0 {
            #[cfg(feature = "wasm_worker")]
            unsafe {
                // Bounded, and the flag looked at again: a missed notify costs a second at most.
                std::arch::wasm32::memory_atomic_wait32(
                    busy.as_ptr() as *mut i32,
                    1,
                    1_000_000_000,
                );
            }
            #[cfg(not(feature = "wasm_worker"))]
            no_worker("wait_gl");
        }
        note_wait(now_ms() - start);
    }
}

/// Start `f` on a worker of its own (see host::spawn_thread): the page creates it on this memory
/// and it calls `thread_entry` with the closure's address. The program's worker adds its
/// compiled module and clock origin to the message (web/worker.ts).
#[cfg(feature = "wasm_worker")]
pub(crate) fn spawn_thread(name: &str, f: Box<dyn FnOnce() + Send>) -> Result<(), String> {
    let ptr = Box::into_raw(Box::new(f)) as u32;
    let args = js_sys::Array::new();
    args.push(&JsValue::from(ptr));
    args.push(&JsValue::from(name));
    send_to_host("spawn_thread", args, 0);
    Ok(())
}

/// A thread worker's start: run the closure spawn_thread sent.
#[wasm_bindgen]
pub fn thread_entry(ptr: u32) {
    let f = unsafe { Box::from_raw(ptr as *mut Box<dyn FnOnce() + Send>) };
    f();
}

/// What a thread worker throws to end its thread mid-stack (see exit_thread); web/worker.ts
/// takes it for the thread's end, not a failure.
const THREAD_EXIT: &str = "theseus: thread exit";

/// End this worker's thread from anywhere in its stack: a JavaScript exception through the wasm
/// frames back to the worker (web/worker.ts), which frees this instance's stack and TLS and
/// asks the page to end the worker.
pub(crate) fn exit_thread() -> ! {
    wasm_bindgen::throw_str(THREAD_EXIT)
}

/// Code split out of the program's module (web/wasm_split.py): the page lists the split
/// modules in THESEUS_SPLIT ("m00,m01,..."; the order numbers them) and mounts each as the file
/// /theseus-split/<name>.wasm. A module's bytes, once read, are kept here for every worker: the
/// address and length of module i at SPLIT_BYTES[2i] and [2i+1] (the length stored last), which
/// web/worker.ts reads from shared memory (split_registry) when it instantiates the module.
const SPLIT_MAX: usize = 64;
static SPLIT_BYTES: [AtomicU32; 2 * SPLIT_MAX] = [const { AtomicU32::new(0) }; 2 * SPLIT_MAX];
static SPLIT_READ: Mutex<()> = Mutex::new(());

std::thread_local! {
    /// The split modules instantiated in this worker (bit i: module i).
    static SPLIT_HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn split_names() -> Vec<String> {
    host::env_var("THESEUS_SPLIT")
        .map(|l| l.split(',').map(str::to_string).collect())
        .unwrap_or_default()
}

pub(crate) fn code_module_index(name: &str) -> Option<usize> {
    split_names()
        .iter()
        .position(|n| n.eq_ignore_ascii_case(name))
        .filter(|&i| i < SPLIT_MAX)
}

/// Read split module `i`'s bytes into SPLIT_BYTES (once); false if its file can't be read.
fn split_read(i: usize) -> bool {
    let _guard = SPLIT_READ.lock().unwrap();
    if SPLIT_BYTES[2 * i + 1].load(Ordering::Acquire) != 0 {
        return true;
    }
    let Some(name) = split_names().into_iter().nth(i) else {
        return false;
    };
    let path = format!("/theseus-split/{name}.wasm");
    match crate::fs::read(&path) {
        Ok(bytes) if !bytes.is_empty() => {
            // Exactly its length (read_to_end leaves spare capacity), for good.
            let bytes: &'static [u8] = Box::leak(bytes.into_boxed_slice());
            SPLIT_BYTES[2 * i].store(bytes.as_ptr() as u32, Ordering::Relaxed);
            SPLIT_BYTES[2 * i + 1].store(bytes.len() as u32, Ordering::Release);
            true
        }
        Ok(_) => {
            log::error!("{path}: empty");
            false
        }
        Err(err) => {
            log::error!("{path}: {err}");
            false
        }
    }
}

pub(crate) fn load_code_module(i: usize) {
    if i >= SPLIT_MAX || SPLIT_HERE.get() & (1 << i) != 0 {
        return;
    }
    let begin = now_ms();
    if !split_read(i) {
        // Its code can't run here: calling it will trap (a null table slot).
        return;
    }
    let read = now_ms();
    theseus_code_module(i as u32);
    SPLIT_HERE.set(SPLIT_HERE.get() | 1 << i);
    log::info!(
        "code module {i}: loaded in {:.0} ms (read {:.0} ms, compiled and instantiated {:.0} ms)",
        now_ms() - begin,
        read - begin,
        now_ms() - read
    );
}

/// Split modules whose file the page said it has whole (code_module_ready), bit i: module i.
static SPLIT_HERE_FILE: AtomicU64 = AtomicU64::new(0);
/// When code_module_ready last asked the page (ms, now_ms), for any module.
static SPLIT_ASKED: Mutex<f64> = Mutex::new(f64::NEG_INFINITY);

pub(crate) fn code_module_ready(i: usize) -> bool {
    if i >= SPLIT_MAX {
        return false;
    }
    if SPLIT_HERE.get() & (1 << i) != 0 {
        return true;
    }
    if SPLIT_HERE_FILE.load(Ordering::Acquire) & (1 << i) == 0 {
        {
            let now = now_ms();
            let mut asked = SPLIT_ASKED.lock().unwrap_or_else(|e| e.into_inner());
            if now - *asked < 1000.0 {
                return false;
            }
            *asked = now;
        }
        let Some(name) = split_names().into_iter().nth(i) else {
            return false;
        };
        if !crate::host().file_here(&format!("/theseus-split/{name}.wasm")) {
            return false;
        }
        SPLIT_HERE_FILE.fetch_or(1 << i, Ordering::AcqRel);
    }
    load_code_module(i);
    SPLIT_HERE.get() & (1 << i) != 0
}

/// Where SPLIT_BYTES is (web/worker.ts reads it once, after instantiating).
#[wasm_bindgen]
pub fn split_registry() -> u32 {
    SPLIT_BYTES.as_ptr() as u32
}

#[wasm_bindgen]
extern "C" {
    /// web/worker.ts: compile and instantiate split module `i` in this worker, from its bytes
    /// in SPLIT_BYTES.
    fn theseus_code_module(i: u32);
}

/// Add a file to the program's filesystem. The page calls this for each file
/// of the program's data before starting it.
#[wasm_bindgen]
pub fn mount_file(path: &str, data: &[u8]) {
    crate::fs::mount(path, data.to_vec());
}

/// Add a file the page supplies when the program opens it (its `read_file`).
#[wasm_bindgen]
pub fn mount_remote_file(path: &str, len: u32) {
    crate::fs::mount_remote(path, len as u64);
}

/// Set the directory the program starts in, the equivalent of launching it
/// from that directory natively.
#[wasm_bindgen]
pub fn set_current_dir(path: &str) {
    if let Err(err) = crate::fs::set_current_dir(std::path::Path::new(path)) {
        log::warn!("set_current_dir({path}): {err}");
    }
}

struct WebHostSendChannel {
    posted: PostedFrame,
}

/// The frame post_indexed handed the page last: its copy (pixels, then the palette), which the
/// page reads after the program has gone on, and the word the page sets (finishSync) once it has.
struct PostedFrame {
    buf: Vec<u8>,
    /// 0 while the page hasn't taken `buf`; its address is the call's answer slot, so it is boxed
    /// (fixed for good) and `buf` is only rewritten once it is nonzero.
    taken: Box<AtomicI32>,
    /// When it was sent (now_ms).
    at: f64,
}

/// How long post_indexed lets a frame wait for the page before the program waits too, as
/// set_indexed does: a page that holds its answers stops the program that way (web/lifecycle.ts:
/// paused, hidden), and one this slow is better shown every frame than not at all.
const POSTED_WAIT_MS: f64 = 250.0;

/// The page's answer to a call the worker waits for that failed on the page (it threw): see
/// web/host.ts SYNC_FAILED. Each call takes it for its own failure.
const FAILED: i32 = -1;

#[wasm_bindgen(typescript_custom_section)]
const MSG_TYPES: &'static str = r#"
export interface Msg {
    func: string,
    args: unknown[],
    retAddr: number,
}

export interface WasmHost {
    console_write(text: string): void;

    create_surface(width: number, height: number): number;

    create_window(title: string, width: number, height: number): number;
    resize_window(window_id: number, width: number, height: number): void;
    render(window_id: number, surface_id: number): void;

    set_pixels(surface_id: number, ptr: number, len: number): void;
    set_indexed(surface_id: number, ptr: number, len: number, palette: number): void;

    audio_open(counters: number, data: number, size: number, rate: number, channels: number): void;
    audio_close(counters: number): void;

    ticker(request: number, due: number, grace: number, origin: number): void;
    refresh_counter(addr: number): void;

    read_file(path: string, ptr: number, len: number, offset?: number): number | Promise<number>;
    write_file(path: string, ptr: number, len: number): number | Promise<number>;

    poll_message(): number[];
    wait_message(): Promise<number[]>;
}
"#;

#[wasm_bindgen]
extern "C" {
    fn send_to_host(msg: &str, args: js_sys::Array, ret: u32);
}

/// Host::time: the virtual clock's ms when it runs, else the worker's.
fn time_now() -> u32 {
    if crate::vclock::on() {
        return (crate::vclock::now_ns() / 1_000_000) as u32;
    }
    now_ms() as u32
}

impl WebHostSendChannel {
    pub fn new() -> Self {
        Self {
            posted: PostedFrame {
                buf: Vec::new(),
                taken: Box::new(AtomicI32::new(1)),
                at: 0.0,
            },
        }
    }

    pub fn console_write(&mut self, text: &[u8]) {
        // Sent as a copy: the call is asynchronous and the caller's buffer may be reused
        // before the page reads it.
        let args = js_sys::Array::new();
        args.push(&JsValue::from(String::from_utf8_lossy(text).as_ref()));
        self.send_async("console_write", args);
    }

    pub fn create_surface(&mut self, width: u32, height: u32) -> i32 {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(width));
        args.push(&JsValue::from(height));
        let id = self.send_sync("create_surface", args);
        if id == FAILED {
            // (Kept: the page fails the calls that name it, which the program doesn't wait on.)
            log::error!("create_surface({width}x{height}): the page couldn't create it");
        }
        id
    }

    /// Have the page play `ring` (see AudioStream): the addresses of its counters (write,
    /// read, running) and samples, its size, and the samples' rate and channels.
    /// (AudioStream's drop sends "audio_close" with the same counters' address.)
    fn audio_open(&mut self, ring: &Ring, spec: host::AudioSpec) {
        let args = js_sys::Array::new();
        for v in [
            ring as *const Ring as u32,
            ring.data.get() as u32,
            RING_BYTES as u32,
            spec.sample_rate,
            spec.channels,
        ] {
            args.push(&JsValue::from(v));
        }
        self.send_async("audio_open", args);
    }

    /// Have the page store 0 to the u32 at `request` whenever the time in the u32 at `due` is
    /// `grace_ms` past, on this worker's clock (`origin`: its performance.timeOrigin).
    fn ticker(&mut self, request: u32, due: u32, grace_ms: u32, origin: f64) {
        let args = js_sys::Array::new();
        for v in [request, due, grace_ms] {
            args.push(&JsValue::from(v));
        }
        args.push(&JsValue::from(origin));
        self.send_async("ticker", args);
    }

    pub fn create_window(&mut self, title: &str, width: u32, height: u32) -> i32 {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(title));
        args.push(&JsValue::from(width));
        args.push(&JsValue::from(height));
        let id = self.send_sync("create_window", args);
        if id == FAILED {
            log::error!("create_window({title:?}, {width}x{height}): the page couldn't create it");
        }
        id
    }

    pub fn resize_window(&mut self, id: i32, width: u32, height: u32) {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(id));
        args.push(&JsValue::from(width));
        args.push(&JsValue::from(height));
        self.send_async("resize_window", args);
    }

    pub fn render(&mut self, window_id: i32, surface_id: i32) {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(window_id));
        args.push(&JsValue::from(surface_id));
        args.push(&JsValue::from(frame_busy_ms()));
        self.send_async("render", args);
    }

    /// `buf.len()` bytes of the file, from the start or from `offset`, into `buf`.
    pub fn read_file(
        &mut self,
        path: &str,
        offset: Option<u64>,
        buf: &mut [u8],
        local: bool,
    ) -> i32 {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(path));
        args.push(&JsValue::from(buf.as_mut_ptr() as u32));
        args.push(&JsValue::from(buf.len()));
        args.push(&offset.map_or(JsValue::UNDEFINED, |o| JsValue::from(o as f64)));
        args.push(&JsValue::from(local));
        // 1: filled in; 2 (or FAILED): the page couldn't get it; 3 (`local`): it would wait for
        // a download (io.ts read_file).
        self.send_sync("read_file", args)
    }

    /// 1: the page has the bytes (io.ts fetch_file).
    pub fn fetch_file(&mut self, path: &str, offset: u64, len: Option<u64>) -> bool {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(path));
        args.push(&JsValue::from(offset as f64));
        args.push(&len.map_or(JsValue::UNDEFINED, |l| JsValue::from(l as f64)));
        self.send_sync("fetch_file", args) == 1
    }

    /// Whether the page has the whole file in its store (or memory): reading it needs no
    /// download. Never waits on the network (io.ts file_here).
    pub fn file_here(&mut self, path: &str) -> bool {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(path));
        // 1: here; 2 (or FAILED): not, or no such file.
        self.send_sync("file_here", args) == 1
    }

    /// 1: stored; 2 (or FAILED): not (no file tree, or the browser couldn't write it).
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> bool {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(path));
        args.push(&JsValue::from(data.as_ptr() as u32));
        args.push(&JsValue::from(data.len()));
        self.send_sync("write_file", args) == 1
    }

    pub fn delete_file(&mut self, path: &str) {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(path));
        self.send_sync("delete_file", args);
    }

    pub fn set_pixels(&mut self, id: i32, pixels: &[u8]) {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(id));
        args.push(&JsValue::from(pixels.as_ptr() as u32));
        args.push(&JsValue::from(pixels.len()));
        self.send_sync("set_pixels", args);
    }

    /// Pixels and palette are read before the page answers.
    pub fn set_indexed(&mut self, id: i32, pixels: &[u8], palette: &[u8; 1024]) {
        let args = js_sys::Array::new();
        args.push(&JsValue::from(id));
        args.push(&JsValue::from(pixels.as_ptr() as u32));
        args.push(&JsValue::from(pixels.len()));
        args.push(&JsValue::from(palette.as_ptr() as u32));
        self.send_sync("set_indexed", args);
    }

    /// set_indexed without waiting (Surface::post_indexed): false while the page hasn't taken the
    /// last frame posted, for up to POSTED_WAIT_MS; then this one goes as set_indexed (waited for).
    pub fn post_indexed(&mut self, id: i32, pixels: &[u8], palette: &[u8; 1024]) -> bool {
        let posted = &mut self.posted;
        if posted.taken.load(Ordering::Acquire) == 0 {
            if now_ms() - posted.at < POSTED_WAIT_MS {
                return false;
            }
            self.set_indexed(id, pixels, palette);
            return true;
        }
        posted.buf.clear();
        posted.buf.extend_from_slice(pixels);
        posted.buf.extend_from_slice(palette);
        posted.taken.store(0, Ordering::Release);
        posted.at = now_ms();
        let base = posted.buf.as_ptr() as u32;
        let args = js_sys::Array::new();
        args.push(&JsValue::from(id));
        args.push(&JsValue::from(base));
        args.push(&JsValue::from(pixels.len()));
        args.push(&JsValue::from(base + pixels.len() as u32));
        // The page reads this as "not waited for" (web/host.ts onMessage: a pause doesn't count
        // the program as stopped here); a page without it reads the frame as before.
        args.push(&JsValue::from(1));
        send_to_host("set_indexed", args, posted.taken.as_ptr() as u32);
        true
    }

    /// A message from the page: [kind, a, b, c, age], where age is how many ms ago the browser's
    /// event happened (event.timeStamp, web/eventage.ts) for a key or button: the event's time
    /// is `now` (this host's time()) less that.
    fn parse_message(buf: &[i32; 5], now: u32) -> Option<host::Message> {
        // (0: the page doesn't know, or the event is that fresh.)
        let time = (buf[4] > 0).then(|| now.wrapping_sub(buf[4] as u32));
        // TOOD: some sort of structured encoding
        Some(match buf[0] {
            // No message, or the page failed to give one (FAILED).
            FAILED => return None,
            2 | 3 | 4 => {
                // The button that changed is in the low half, the buttons held
                // after the event in the high half.
                let button = host::MouseButton::from_bits(buf[3] as u16).unwrap_or_default();
                let buttons =
                    host::MouseButton::from_bits((buf[3] >> 16) as u16).unwrap_or_default();
                let mouse = host::MouseMessage {
                    x: buf[1] as u32,
                    y: buf[2] as u32,
                    button,
                    buttons,
                    time,
                };
                match buf[0] {
                    2 => host::Message::MouseDown(mouse),
                    3 => host::Message::MouseUp(mouse),
                    4 => host::Message::MouseMove(mouse),
                    _ => unreachable!(),
                }
            }
            5 | 6 => {
                // The front end translates the browser's KeyboardEvent.code
                // into the PC scan code and VK_* pair the guest expects; see
                // the SDL host's key table for the mapping.
                let key = host::KeyMessage {
                    scancode: buf[1] as u8,
                    vkey: buf[2] as u8,
                    extended: buf[3] & 1 != 0,
                    repeat: buf[3] & 2 != 0,
                    time,
                };
                if buf[0] == 5 {
                    host::Message::KeyDown(key)
                } else {
                    host::Message::KeyUp(key)
                }
            }
            7 => host::Message::MouseMotion(buf[1], buf[2]),
            // (Bit 1 of the flags: a rebase. A page older than that sends only bit 0.)
            8 if buf[3] & 2 != 0 => host::Message::MouseRebase {
                x: buf[1],
                y: buf[2],
            },
            8 => host::Message::MouseTo {
                x: buf[1],
                y: buf[2],
                home: buf[3] & 1 != 0,
            },
            9 => host::Message::MouseWheel(buf[1]),
            10 => host::Message::ViewScroll(buf[1], buf[2]),
            11 => host::Message::Activate,
            12 => host::Message::Deactivate,
            msg => {
                // A page newer than this module (or a corrupt message): skipped, and reported
                // once per kind, rather than ending the program.
                unknown_message(msg);
                return None;
            }
        })
    }

    /// A round trip to the page only when it has queued input: it counts its queue in
    /// PENDING (in shared wasm memory; its address goes along with the first poll). Programs
    /// poll for messages several times a frame, and each trip costs tens of microseconds.
    pub fn poll_message(&mut self) -> Option<host::Message> {
        if REGISTERED.load(Ordering::Relaxed) && PENDING.load(Ordering::Acquire) == 0 {
            return None;
        }
        let mut buf = [0i32; 5];
        let addr = PENDING.as_ptr() as u32;
        self.send_sync_buf("poll_message", js_sys::Array::of1(&addr.into()), &mut buf);
        REGISTERED.store(true, Ordering::Relaxed);
        Self::parse_message(&buf, time_now())
    }

    pub fn wait_message(&mut self) -> host::Message {
        loop {
            let mut buf = [0i32; 5];
            self.send_sync_buf("wait_message", js_sys::Array::new(), &mut buf);
            // FAILED: the page couldn't pass on the event it had (it dropped it): wait for the
            // next one.
            if let Some(msg) = Self::parse_message(&buf, time_now()) {
                return msg;
            }
        }
    }

    fn send_sync(&mut self, msg: &str, args: js_sys::Array) -> i32 {
        let mut buf = [0i32];
        self.send_sync_buf(msg, args, &mut buf);
        buf[0]
    }

    fn send_sync_buf(&mut self, msg: &str, args: js_sys::Array, buf: &mut [i32]) {
        send_to_host(msg, args, buf.as_ptr() as *mut i32 as u32);
        let start = now_ms();
        #[cfg(feature = "wasm_worker")]
        {
            // The answer is a nonzero first word (the page's finishSync). A wait can end before
            // it's there; taken for the answer, a file read failed ("no such file") and the
            // page's late answer landed in a stack frame that was gone. So: wait until it is.
            let first = unsafe { &*(buf.as_ptr() as *const std::sync::atomic::AtomicI32) };
            // Each wait is bounded (1 s) and the word looked at again, so an answer whose notify
            // went missing is still seen; a call the page hasn't answered in 10 s is logged once
            // (a stall report then says what the program waits for). Not wait_message: the page
            // answers that when there is input, which may be never while the player is idle.
            let mut early = 0;
            let mut told = false;
            while first.load(Ordering::Acquire) == 0 {
                let r = unsafe {
                    std::arch::wasm32::memory_atomic_wait32(
                        buf.as_ptr() as *mut _,
                        0,
                        1_000_000_000,
                    )
                };
                if first.load(Ordering::Acquire) == 0 {
                    // 2: timed out (not a wake).
                    if r != 2 {
                        early += 1;
                    } else if !told && msg != "wait_message" && now_ms() - start > 10_000.0 {
                        told = true;
                        let text = format!("host: {msg}: no answer from the page in 10 s\n");
                        self.console_write(text.as_bytes());
                    }
                }
            }
            if early > 0 {
                let text = format!("host: {msg}: woke {early} time(s) before the page's answer\n");
                self.console_write(text.as_bytes());
            }
        }
        note_wait(now_ms() - start);

        #[cfg(not(feature = "wasm_worker"))]
        no_worker(msg);
    }

    fn send_async(&mut self, msg: &str, args: js_sys::Array) {
        send_to_host(msg, args, 0);
    }
}
