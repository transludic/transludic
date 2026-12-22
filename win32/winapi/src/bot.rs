//! `THESEUS_BOT=<unix socket path, or @abstract name>`: the in-process end of the coverage-driven test bots
//! (deusex-web tools/bots). Native x86-64 Linux only; with the variable unset nothing here
//! runs beyond one check per presented frame.
//!
//! The program connects to the controller's socket and runs in steps: each step queues input
//! (THESEUS_INPUT syntax, user32 script.rs) and runs until a number of presented frames, or
//! until a span of virtual time passes without them (a level load presents nothing); then it
//! reports what the step reached and waits for the next command. Snapshots are forks (tfork.rs):
//! `snapshot` makes a frozen copy of the process that only forks running copies of itself
//! (`fork`), each of which continues from the snapshot as its own process, with its own
//! connection.
//!
//! Commands (one line each, from the controller):
//! - `step <frames> <max virtual ms> [input steps...]`
//! - `shot <path>`: write the next step's last frame to <path> (PPM)
//! - `snapshot` (a running process): fork a frozen copy; replies `{"pid":..}`
//! - `fork` (a frozen copy): fork a running copy; replies `{"pid":..}`
//! - `mem <addr> <len>`, `scan ...`: guest memory reads and a cheat finder's scan (see `Scan`)
//! - `threads`: each guest thread's last winapi call, whether it is inside it, and its state
//! - `audio`: the DirectSound buffers (dsound.rs `bot_report`) and those released since the
//!   last `audio`
//! - `faked`: the features winapi faked for the program so far (winapi faked.rs):
//!   `{"strict":..,"faked":[{"kind","area","what","n"},..]}`
//! - `quit`; end of file ends the process too.
//!
//! Messages to the controller: one JSON line, followed by `bin` bytes when it says so.
//! - `{"type":"hello","role":"root|frozen|run","pid":..,"ppid":..,"modules":[..]}`
//! - `{"type":"step","frames":..,"vms":..,"stall":..,"ow":..,"oh":..,"ncov":..,"stubs":{..},
//!   "events":[..],"bin":..}` then the observation (ow*oh grey bytes, 0 bytes without a frame)
//!   and ncov coverage records (u32 index across all modules in hello order, little-endian, and
//!   u8 hit count, since the last step: the arrays are reset at each report).
//! - `{"type":"fail",...}`: a failure crash.rs reports (an unknown address, a panic, the
//!   program's exit or fatal error box); the process then ends.
//!
//! Time: the bots run on the virtual clock (THESEUS_VCLOCK=1, host vclock.rs), advanced to
//! 1/60 s past the previous frame at each presented frame (`frame`) when the program didn't
//! wait that long itself, so the game sees 60 frames a second however fast they're made.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};

const OBS_W: usize = 64;
const OBS_H: usize = 48;
/// Virtual time per presented frame.
const FRAME_NS: u64 = 16_666_667;
/// The virtual CPU: guest instructions between preemptions, and the time they take.
const PREEMPT_BLOCKS: i64 = 4_000_000;
const PREEMPT_NS: u64 = 1_000_000;

static ON: AtomicBool = AtomicBool::new(false);
/// The connection's fd, for failure reports (written without locking: a panic may come from
/// anywhere, including while `BOT` is held).
static FD: AtomicI32 = AtomicI32::new(-1);
static FRAMES: AtomicU64 = AtomicU64::new(0);
/// Frames nobody looks at aren't drawn (d3d9's draw calls are skipped; the rest of the frame,
/// state and uploads, is as usual): only the last two frames of a step and shots are drawn.
/// With a software renderer drawing is most of a frame's time. THESEUS_BOT_DRAWS=all draws all.
static SKIP_DRAWS: AtomicBool = AtomicBool::new(false);

/// Whether draw calls are skipped now (see SKIP_DRAWS).
#[inline]
pub fn draws_skipped() -> bool {
    SKIP_DRAWS.load(Ordering::Relaxed)
}

fn update_skip(frames_left: u32, shot: bool) {
    static ALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let all = *ALL.get_or_init(|| envvar::var("THESEUS_BOT_DRAWS").as_deref() == Ok("all"));
    // A scripted wait for a pixel (until/tapuntil) looks at frames the step doesn't end with.
    let probing = crate::hooks::script_pixel_wanted().is_some();
    SKIP_DRAWS.store(
        !all && frames_left > 2 && !shot && !probing,
        Ordering::Relaxed,
    );
}

struct Bot {
    path: String,
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    /// Frames left in this step; 0 between steps.
    frames_left: u32,
    frames_run: u32,
    step_start_ns: u64,
    max_ns: u64,
    last_frame_ns: u64,
    /// The latest observation (grey), with whether it's from this step.
    obs: Vec<u8>,
    obs_fresh: bool,
    shot: Option<String>,
    events: Vec<String>,
    modules: Vec<runtime::CoverageModule>,
}

// The coverage arrays are statics of the module crates (runtime::CoverageModule).
unsafe impl Send for Bot {}

static BOT: Mutex<Option<Bot>> = Mutex::new(None);

/// The guest memory (program.rs: `set_memory`), for the memory commands.
static MEM_BASE: AtomicUsize = AtomicUsize::new(0);
static MEM_LEN: AtomicUsize = AtomicUsize::new(0);

/// Where the guest memory is (program.rs, once it's allocated).
pub fn set_memory(base: *const u8, len: usize) {
    MEM_BASE.store(base as usize, Ordering::Relaxed);
    MEM_LEN.store(len, Ordering::Relaxed);
}

fn guest_bytes() -> &'static [u8] {
    let (base, len) = (
        MEM_BASE.load(Ordering::Relaxed),
        MEM_LEN.load(Ordering::Relaxed),
    );
    if base == 0 {
        return &[];
    }
    // Safety: the guest memory lives for the whole process; the program is stopped (between
    // steps) while the controller reads it.
    unsafe { std::slice::from_raw_parts(base as *const u8, len) }
}

/// A memory scan (`scan` commands), as in a cheat finder: candidate addresses and the value
/// each had at the last look. Finds what a game keeps its health or alert state in.
#[derive(Default)]
struct Scan {
    float: bool,
    cands: Vec<(u32, u32)>,
}

impl Scan {
    fn value(&self, raw: u32) -> f64 {
        if self.float {
            f32::from_bits(raw) as f64
        } else {
            raw as i32 as f64
        }
    }

    /// `scan new f32|i32 <lo> <hi>`: every aligned value in [lo, hi] in the mapped memory.
    fn start(float: bool, lo: f64, hi: f64) -> Scan {
        let mem = guest_bytes();
        let mut scan = Scan {
            float,
            cands: Vec::new(),
        };
        let regions: Vec<(u32, u32)> = crate::hooks::mappings()
            .vec()
            .iter()
            .map(|m| (m.addr, m.size))
            .collect();
        for (addr, size) in regions {
            let (a, e) = (
                addr as usize & !3,
                (addr as usize + size as usize).min(mem.len()),
            );
            let mut i = a;
            while i + 4 <= e {
                let raw = u32::from_le_bytes(mem[i..i + 4].try_into().unwrap());
                let v = scan.value(raw);
                if v.is_finite() && v >= lo && v <= hi && raw != 0 {
                    scan.cands.push((i as u32, raw));
                }
                i += 4;
            }
        }
        scan
    }

    /// `scan same|changed|dec|inc|le|ge`: keep the candidates whose value since the last look
    /// stayed, changed, went down, went up, didn't go up, didn't go down.
    fn filter(&mut self, op: &str) -> bool {
        let mem = guest_bytes();
        let float = self.float;
        let val = |raw: u32| {
            if float {
                f32::from_bits(raw) as f64
            } else {
                raw as i32 as f64
            }
        };
        let keep = |old: f64, new: f64| match op {
            "same" => new == old,
            "changed" => new != old,
            "dec" => new < old,
            "inc" => new > old,
            "le" => new <= old,
            "ge" => new >= old,
            _ => true,
        };
        if !matches!(op, "same" | "changed" | "dec" | "inc" | "le" | "ge") {
            return false;
        }
        self.cands.retain_mut(|(a, raw)| {
            let i = *a as usize;
            if i + 4 > mem.len() {
                return false;
            }
            let new = u32::from_le_bytes(mem[i..i + 4].try_into().unwrap());
            let ok = keep(val(*raw), val(new)) && val(new).is_finite();
            *raw = new;
            ok
        });
        true
    }

    fn list(&self, n: usize) -> String {
        let items: Vec<String> = self
            .cands
            .iter()
            .take(n)
            .map(|&(a, raw)| format!("[{a},{}]", self.value(raw)))
            .collect();
        format!(
            "{{\"count\":{},\"cands\":[{}]}}",
            self.cands.len(),
            items.join(",")
        )
    }
}

static SCAN: Mutex<Option<Scan>> = Mutex::new(None);

/// Per guest thread (slot `id % CALL_SLOTS`, taken over by the thread that uses it): the
/// winapi builtins it is inside, outermost first (a builtin that calls back into the guest, as
/// DialogBox into a window procedure, nests the callback's calls), its last call, how many it
/// made and the virtual time of the last one. Atomics written by the thread itself, only with
/// the bots on; `threads` reads them between steps.
const CALL_SLOTS: usize = 1024;
/// Nested builtins kept per thread (deeper ones only count in `depth`).
const CALL_STACK: usize = 6;
struct CallSlot {
    /// The guest thread id using this slot + 1 (0: unused).
    owner: std::sync::atomic::AtomicU32,
    /// The thread's exit code + 1 once it ended (0: running), from kernel32's thread_ended
    /// (its handle object may be gone by the time `threads` asks).
    ended: AtomicU64,
    /// Builtins the thread is inside now.
    depth: std::sync::atomic::AtomicU32,
    /// Per depth: the builtin (address of its name static) and its x86 caller.
    stack: [AtomicUsize; CALL_STACK],
    stack_ret: [std::sync::atomic::AtomicU32; CALL_STACK],
    /// The last call (it may have returned).
    name: AtomicUsize,
    ret: std::sync::atomic::AtomicU32,
    calls: AtomicU64,
    vms: AtomicU64,
}
static CALLS: [CallSlot; CALL_SLOTS] = [const {
    CallSlot {
        owner: std::sync::atomic::AtomicU32::new(0),
        ended: AtomicU64::new(0),
        depth: std::sync::atomic::AtomicU32::new(0),
        stack: [const { AtomicUsize::new(0) }; CALL_STACK],
        stack_ret: [const { std::sync::atomic::AtomicU32::new(0) }; CALL_STACK],
        name: AtomicUsize::new(0),
        ret: std::sync::atomic::AtomicU32::new(0),
        calls: AtomicU64::new(0),
        vms: AtomicU64::new(0),
    }
}; CALL_SLOTS];
/// Threads that took over a slot whose previous thread had not ended (its report is lost).
static SLOT_CLASHES: AtomicU64 = AtomicU64::new(0);

/// Thread `thread`'s slot, taking it over if another thread had it.
#[inline]
fn slot(thread: u32) -> &'static CallSlot {
    let s = &CALLS[thread as usize % CALL_SLOTS];
    let owner = s.owner.load(Ordering::Relaxed);
    if owner != thread + 1 {
        if owner != 0 && s.ended.load(Ordering::Relaxed) == 0 {
            SLOT_CLASHES.fetch_add(1, Ordering::Relaxed);
        }
        s.owner.store(thread + 1, Ordering::Relaxed);
        s.ended.store(0, Ordering::Relaxed);
        s.depth.store(0, Ordering::Relaxed);
        s.name.store(0, Ordering::Relaxed);
        s.calls.store(0, Ordering::Relaxed);
    }
    s
}

/// A winapi builtin is called (win32-derive's wrapper, with the bots on).
#[inline]
pub fn note_call(thread: u32, name: &'static &'static str, ret: u32) {
    let s = slot(thread);
    let name = name as *const &str as usize;
    let d = s.depth.fetch_add(1, Ordering::Relaxed) as usize;
    if d < CALL_STACK {
        s.stack[d].store(name, Ordering::Relaxed);
        s.stack_ret[d].store(ret, Ordering::Relaxed);
    }
    s.name.store(name, Ordering::Relaxed);
    s.ret.store(ret, Ordering::Relaxed);
    s.calls.fetch_add(1, Ordering::Relaxed);
    s.vms
        .store(host::vclock::elapsed_ns() / 1_000_000, Ordering::Relaxed);
}

/// A guest thread ended (kernel32 thread_ended).
pub fn note_exit(thread: u32, code: u32) {
    if !on() {
        return;
    }
    let s = slot(thread);
    s.ended.store(code as u64 + 1, Ordering::Relaxed);
    s.depth.store(0, Ordering::Relaxed);
}

/// The builtin `note_call` noted returned.
#[inline]
pub fn note_return(thread: u32) {
    let s = slot(thread);
    let d = s.depth.load(Ordering::Relaxed);
    s.depth.store(d.saturating_sub(1), Ordering::Relaxed);
}

/// A builtin's name from the address `note_call` stored.
fn call_name(p: usize) -> &'static str {
    if p == 0 {
        ""
    } else {
        // Safety: `note_call` stores the address of a `&'static str` static.
        unsafe { *(p as *const &'static str) }
    }
}

/// `threads`: `{"threads":[{"id","state","depth","stack":[[call,ret]..],"call","ret","calls",
/// "vms"}..],"slot_clashes":n}`; `stack` is outermost first.
fn threads_json() -> String {
    // kernel32's thread objects: ended (exit code) and suspend counts.
    let mut known: HashMap<u32, (Option<u32>, u32)> = HashMap::new();
    for t in crate::hooks::thread_objects() {
        known.insert(t.id, (t.exit_code, t.suspend));
    }
    let mut items = Vec::new();
    for s in CALLS.iter() {
        let owner = s.owner.load(Ordering::Relaxed);
        if owner == 0 {
            continue;
        }
        let id = owner - 1;
        let obj = known.remove(&id);
        let depth = s.depth.load(Ordering::Relaxed);
        let ended = s.ended.load(Ordering::Relaxed);
        let state = match obj {
            _ if ended > 0 => format!("ended {}", ended - 1),
            Some((Some(code), _)) => format!("ended {code}"),
            Some((None, n)) if n > 0 => format!("suspended {n}"),
            _ if depth > 0 => "in call".to_string(),
            _ => "guest code".to_string(),
        };
        let stack: Vec<String> = (0..(depth as usize).min(CALL_STACK))
            .map(|d| {
                format!(
                    "[{},{}]",
                    crate::crash::json_str(call_name(s.stack[d].load(Ordering::Relaxed)), 200),
                    s.stack_ret[d].load(Ordering::Relaxed)
                )
            })
            .collect();
        items.push(format!(
            "{{\"id\":{id},\"state\":\"{state}\",\"depth\":{depth},\"stack\":[{}],\"call\":{},\"ret\":{},\"calls\":{},\"vms\":{}}}",
            stack.join(","),
            crate::crash::json_str(call_name(s.name.load(Ordering::Relaxed)), 200),
            s.ret.load(Ordering::Relaxed),
            s.calls.load(Ordering::Relaxed),
            s.vms.load(Ordering::Relaxed)
        ));
    }
    // Threads kernel32 knows that never called a builtin.
    let mut rest: Vec<_> = known.into_iter().collect();
    rest.sort();
    for (id, (code, n)) in rest {
        let state = match (code, n) {
            (Some(c), _) => format!("ended {c}"),
            (None, n) if n > 0 => format!("suspended {n}"),
            _ => "guest code".to_string(),
        };
        items.push(format!(
            "{{\"id\":{id},\"state\":\"{state}\",\"depth\":0,\"stack\":[],\"call\":\"\",\"ret\":0,\"calls\":0,\"vms\":0}}"
        ));
    }
    format!(
        "{{\"threads\":[{}],\"slot_clashes\":{}}}",
        items.join(","),
        SLOT_CLASHES.load(Ordering::Relaxed)
    )
}
/// The coverage arrays (runtime::coverage_modules), in the order hello lists them.
static MODULES: std::sync::OnceLock<Vec<runtime::CoverageModule>> = std::sync::OnceLock::new();
static STUBS: Mutex<Option<HashMap<&'static str, u64>>> = Mutex::new(None);

#[inline]
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// `path`, or with a leading `@` the abstract socket of that name.
fn connect(path: &str) -> UnixStream {
    let r = match path.strip_prefix('@') {
        Some(name) => {
            use std::os::linux::net::SocketAddrExt;
            std::os::unix::net::SocketAddr::from_abstract_name(name)
                .and_then(|a| UnixStream::connect_addr(&a))
        }
        None => UnixStream::connect(path),
    };
    match r {
        Ok(s) => s,
        Err(e) => {
            eprintln!("THESEUS_BOT: can't connect to {path}: {e}");
            unsafe { libc::_exit(71) };
        }
    }
}

impl Bot {
    fn new(path: String, role: &str) -> Bot {
        let s = connect(&path);
        let writer = s.try_clone().unwrap();
        FD.store(s.as_raw_fd(), Ordering::Relaxed);
        let modules = MODULES.get_or_init(runtime::coverage_modules).clone();
        let mut bot = Bot {
            path,
            reader: BufReader::new(s),
            writer,
            frames_left: 0,
            frames_run: 0,
            step_start_ns: host::vclock::now_ns(),
            max_ns: 0,
            last_frame_ns: host::vclock::now_ns(),
            obs: Vec::new(),
            obs_fresh: false,
            shot: None,
            events: Vec::new(),
            modules,
        };
        bot.hello(role);
        bot
    }

    /// A forked process: its own connection (the inherited one is the parent's).
    fn reconnect(&mut self, role: &str) {
        let s = connect(&self.path);
        self.writer = s.try_clone().unwrap();
        FD.store(s.as_raw_fd(), Ordering::Relaxed);
        // Dropping the old reader closes this process's copy of the parent's socket.
        self.reader = BufReader::new(s);
        self.hello(role);
    }

    fn hello(&mut self, role: &str) {
        let mut json = format!(
            "{{\"type\":\"hello\",\"role\":\"{role}\",\"pid\":{},\"ppid\":{},\"vms\":{},\"modules\":[",
            std::process::id(),
            unsafe { libc::getppid() },
            host::vclock::elapsed_ns() / 1_000_000
        );
        for (i, m) in self.modules.iter().enumerate() {
            json.push_str(&format!(
                "{}{{\"name\":{},\"base\":{},\"hash\":\"{:#x}\",\"len\":{}}}",
                if i > 0 { "," } else { "" },
                crate::crash::json_str(m.name, 200),
                m.base,
                m.hash,
                m.len
            ));
        }
        json.push_str("]}");
        self.send(&json, &[]);
    }

    fn send(&mut self, json: &str, bin: &[u8]) {
        let mut buf = Vec::with_capacity(json.len() + 1 + bin.len());
        buf.extend_from_slice(json.as_bytes());
        buf.push(b'\n');
        buf.extend_from_slice(bin);
        if self.writer.write_all(&buf).is_err() {
            unsafe { libc::_exit(0) };
        }
    }

    fn read_line(&mut self) -> String {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) | Err(_) => unsafe { libc::_exit(0) },
            Ok(_) => line.trim_end().to_string(),
        }
    }

    fn report(&mut self, stall: bool) {
        let (ncov, cov) = take_coverage();
        let stubs = STUBS.lock().unwrap().take().unwrap_or_default();
        let mut stubs_json = String::new();
        for (i, (k, v)) in stubs.iter().enumerate() {
            stubs_json.push_str(&format!(
                "{}{}:{v}",
                if i > 0 { "," } else { "" },
                crate::crash::json_str(k, 200)
            ));
        }
        let events = std::mem::take(&mut self.events).join(",");
        let obs = if self.obs_fresh {
            std::mem::take(&mut self.obs)
        } else {
            Vec::new()
        };
        self.obs_fresh = false;
        let json = format!(
            "{{\"type\":\"step\",\"frames\":{},\"total_frames\":{},\"vms\":{},\"stall\":{stall},\"ow\":{OBS_W},\"oh\":{OBS_H},\"nobs\":{},\"ncov\":{ncov},\"stubs\":{{{stubs_json}}},\"events\":[{events}],\"bin\":{}}}",
            self.frames_run,
            FRAMES.load(Ordering::Relaxed),
            host::vclock::elapsed_ns() / 1_000_000,
            obs.len(),
            obs.len() + cov.len()
        );
        let mut bin = obs;
        bin.extend_from_slice(&cov);
        self.send(&json, &bin);
    }

    /// Serve commands until one resumes the program (`step`).
    fn serve(&mut self) {
        loop {
            let line = self.read_line();
            let (cmd, rest) = line.split_once(' ').unwrap_or((&line, ""));
            match cmd {
                "step" => {
                    let mut it = rest.splitn(3, ' ');
                    let frames = it.next().and_then(|s| s.parse().ok()).unwrap_or(1u32);
                    let max_ms = it.next().and_then(|s| s.parse().ok()).unwrap_or(5000u64);
                    let input = it.next().unwrap_or("").trim();
                    if !input.is_empty() {
                        crate::hooks::script_push(input);
                    }
                    self.frames_left = frames.max(1);
                    self.frames_run = 0;
                    update_skip(self.frames_left, self.shot.is_some());
                    self.max_ns = max_ms * 1_000_000;
                    self.step_start_ns = host::vclock::now_ns();
                    return;
                }
                "shot" => {
                    self.shot = Some(rest.to_string());
                    self.send("{\"ok\":true}", &[]);
                }
                "snapshot" => {
                    match crate::tfork::fork_frozen_copy(std::time::Duration::from_secs(10)) {
                        Ok(0) => self.frozen(),
                        Ok(pid) => self.send(&format!("{{\"pid\":{pid}}}"), &[]),
                        Err(e) => self.send(
                            &format!("{{\"error\":{}}}", crate::crash::json_str(&e, 200)),
                            &[],
                        ),
                    }
                }
                // `mem <addr> <len>`: guest memory, between steps (goals that watch a value).
                "mem" => {
                    let mut it = rest.split_whitespace().map(|s| s.parse::<usize>().ok());
                    let (a, n) = (
                        it.next().flatten().unwrap_or(0),
                        it.next().flatten().unwrap_or(0),
                    );
                    let mem = guest_bytes();
                    let n = n.min(64 << 20);
                    if a.checked_add(n).is_some_and(|e| e <= mem.len()) {
                        let bytes = mem[a..a + n].to_vec();
                        self.send(&format!("{{\"len\":{n},\"bin\":{n}}}"), &bytes);
                    } else {
                        self.send("{\"error\":\"out of range\"}", &[]);
                    }
                }
                // `scan new f32|i32 <lo> <hi>`, `scan <same|changed|dec|inc|le|ge>`,
                // `scan list [n]`: a memory scan (Scan).
                "scan" => {
                    let parts: Vec<&str> = rest.split_whitespace().collect();
                    let mut scan = SCAN.lock().unwrap();
                    let reply = match parts.as_slice() {
                        ["new", ty, lo, hi] => {
                            let (lo, hi) = (lo.parse().unwrap_or(0.0), hi.parse().unwrap_or(0.0));
                            let s = Scan::start(*ty == "f32", lo, hi);
                            let r = format!("{{\"count\":{}}}", s.cands.len());
                            *scan = Some(s);
                            r
                        }
                        ["list", rest @ ..] => {
                            let n = rest.first().and_then(|s| s.parse().ok()).unwrap_or(50);
                            scan.as_ref()
                                .map_or("{\"count\":0,\"cands\":[]}".into(), |s| s.list(n))
                        }
                        [op] => match scan.as_mut() {
                            Some(s) => {
                                if s.filter(op) {
                                    format!("{{\"count\":{}}}", s.cands.len())
                                } else {
                                    "{\"error\":\"unknown filter\"}".into()
                                }
                            }
                            None => "{\"error\":\"no scan\"}".into(),
                        },
                        _ => "{\"error\":\"scan: new|list|<filter>\"}".into(),
                    };
                    drop(scan);
                    self.send(&reply, &[]);
                }
                "threads" => {
                    let json = threads_json();
                    self.send(&json, &[]);
                }
                "audio" => {
                    let json = crate::hooks::dsound_bot_report();
                    self.send(&json, &[]);
                }
                // `faked`: what winapi faked for the program so far (faked.rs's table).
                "faked" => {
                    let json = crate::faked::snapshot_json();
                    self.send(&json, &[]);
                }
                "quit" => unsafe { libc::_exit(0) },
                _ => self.send("{\"error\":\"unknown command\"}", &[]),
            }
        }
    }

    /// A frozen copy: fork running copies on request. Returns in a running copy.
    fn frozen(&mut self) {
        self.reconnect("frozen");
        loop {
            let line = self.read_line();
            match line.as_str() {
                "fork" => match crate::tfork::fork_frozen() {
                    Ok(0) => {
                        self.reconnect("run");
                        return;
                    }
                    Ok(pid) => self.send(&format!("{{\"pid\":{pid}}}"), &[]),
                    Err(e) => self.send(
                        &format!("{{\"error\":{}}}", crate::crash::json_str(&e, 200)),
                        &[],
                    ),
                },
                "quit" => unsafe { libc::_exit(0) },
                _ => self.send("{\"error\":\"frozen: fork or quit\"}", &[]),
            }
        }
    }

    fn end_step(&mut self, stall: bool) {
        self.frames_left = 0;
        self.report(stall);
        self.serve();
    }
}

/// From program::run, after the modules registered their coverage and before the program's
/// code runs: connect and wait for the first step.
pub fn init() {
    let path = envvar::var("THESEUS_BOT").ok().filter(|p| !p.is_empty());
    if !deterministic_init(path.is_some()) {
        return;
    }
    let Some(path) = path else {
        return;
    };
    ON.store(true, Ordering::Relaxed);
    // The first process ends with the controller (its parent). Forked copies don't: their
    // parent is the copy they were forked from, which ends whenever the explorer is done with
    // it; they end at their connection's end of file, or by the controller.
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) };
    let mut bot = Bot::new(path, "root");
    bot.serve();
    *BOT.lock().unwrap() = Some(bot);
}

/// `THESEUS_DETERMINISTIC=1` (and always with THESEUS_BOT): the bots' deterministic turns
/// without the bot. Guest threads take turns in a fixed order (gil.rs `parked`) and hand over
/// only at points the guest's own work decides: its blocking calls and yields, the
/// interpreter's and JIT's back-edge spin checks (runtime interp.rs SPIN_EVERY), and coverage
/// counts builds' instruction quantum. Code translated without TC_COVERAGE=counts has no
/// quantum: it hands over only at its calls, so a loop of it that makes none never lets
/// another thread run (deusex-web issue 2614). With THESEUS_VCLOCK=1 a run is then a function
/// of its input (THESEUS_INPUT), so two runs or two builds can be compared frame by frame
/// (deusex-web issue 2480). Returns whether it is on; logs its state once.
fn deterministic_init(bot: bool) -> bool {
    let asked = crate::gil::deterministic_asked();
    if !bot && !asked {
        log::info!("deterministic turns off (THESEUS_DETERMINISTIC unset or 0)");
        return false;
    }
    let why = if bot {
        "THESEUS_BOT"
    } else {
        "THESEUS_DETERMINISTIC=1"
    };
    if !host::vclock::on() {
        log::warn!("{why} without THESEUS_VCLOCK=1: time runs at wall-clock speed");
    }
    log::warn!(
        "deterministic turns on ({why}): hand-overs at blocking calls, yields, the interpreter's \
         and JIT's back-edge spin checks and TC_COVERAGE=counts code's quantum; code translated \
         without counts hands over only at its calls (no time slice)"
    );
    crate::tfork::enable();
    crate::gil::first_thread();
    // A virtual CPU: every PREEMPT_BLOCKS instructions of guest code (coverage counts builds) the
    // clock moves PREEMPT_NS and the turn goes round, so a thread spinning on what another
    // thread or a timer changes lets it run, deterministically.
    let blocks = envvar::var("THESEUS_BOT_QUANTUM")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(PREEMPT_BLOCKS);
    runtime::set_cov_quantum(blocks);
    // At the quantum's end itself (between two blocks), not at the program's next call: a loop
    // that makes no calls, spinning on a flag another thread sets, has to let that thread run.
    runtime::interrupt::set_preempt_now(|| {
        host::vclock::advance(std::time::Duration::from_nanos(PREEMPT_NS));
        crate::gil::preempt();
    });
    true
}

/// Whether the frame being presented is wanted (`frame` will be given its pixels): the step's
/// last, which `shot` writes too.
pub fn wants_frame() -> bool {
    if !on() {
        return false;
    }
    let g = BOT.lock().unwrap();
    g.as_ref().is_some_and(|b| b.frames_left <= 1)
}

/// Each presented frame (user32 dump_frame), with its RGBA pixels if `wants_frame` said so.
pub fn frame(width: u32, height: u32, rgba: Option<&[u8]>) {
    if !on() {
        return;
    }
    FRAMES.fetch_add(1, Ordering::Relaxed);
    crate::gil::progress();
    let mut g = BOT.lock().unwrap();
    let Some(bot) = g.as_mut() else { return };
    // Frame-locked virtual time.
    let now = host::vclock::now_ns();
    let since = now.saturating_sub(bot.last_frame_ns);
    if since < FRAME_NS {
        host::vclock::advance(std::time::Duration::from_nanos(FRAME_NS - since));
    }
    bot.last_frame_ns = host::vclock::now_ns();
    if let Some(px) = rgba {
        bot.obs = downscale(px, width as usize, height as usize);
        bot.obs_fresh = true;
        // The step's last frame (a step that stalls before it keeps the shot for a later one).
        if bot.frames_left <= 1 {
            if let Some(path) = bot.shot.take() {
                write_ppm(&path, px, width, height);
            }
        }
    }
    bot.frames_run += 1;
    if bot.frames_left > 1 {
        bot.frames_left -= 1;
        update_skip(bot.frames_left, bot.shot.is_some());
        return;
    }
    bot.end_step(false);
}

/// Where the program waits or polls (Sleep, the message pump): ends a step that ran out of
/// virtual time without enough frames.
pub fn tick() {
    if !on() {
        return;
    }
    let mut g = BOT.lock().unwrap();
    let Some(bot) = g.as_mut() else { return };
    if bot.frames_left == 0 {
        return;
    }
    if host::vclock::now_ns().saturating_sub(bot.step_start_ns) >= bot.max_ns {
        bot.end_step(true);
    }
}

/// An event for the step's report: a JSON object.
pub fn event(json: String) {
    if !on() {
        return;
    }
    if let Some(bot) = BOT.lock().unwrap().as_mut() {
        if bot.events.len() < 64 {
            bot.events.push(json);
        }
    }
}

/// A call to a stub or an unimplemented function (lib.rs's stub! and unimplemented_call!).
#[cold]
pub fn note_stub(what: &'static str) {
    *STUBS
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .entry(what)
        .or_insert(0) += 1;
}

/// A failure crash.rs reports (its JSON): sent as is, then the process ends (another thread's
/// panic would leave the program running without it). Those the program goes on from are only
/// events: its own error box ("fatal"; it may not end), and a heap out of memory ("oom",
/// kernel32 heap.rs: HeapAlloc returns NULL and the program may cope).
pub fn failure(kind: &str, json: &str) {
    if !on() {
        return;
    }
    if matches!(kind, "fatal" | "oom") {
        event(json.to_string());
        return;
    }
    // The process ends before the panic hook's own report: RUST_BACKTRACE=1 still gets the
    // host stack (replaying a failing trace for a closer look).
    if std::env::var_os("RUST_BACKTRACE").is_some_and(|v| v != "0") {
        eprintln!("{}", std::backtrace::Backtrace::force_capture());
    }
    let fd = FD.load(Ordering::Relaxed);
    if fd >= 0 {
        // With the step's coverage so far: what led there.
        let (ncov, cov) = take_coverage();
        let mut buf = format!(
            "{{\"type\":\"fail\",\"ncov\":{ncov},\"nobs\":0,\"bin\":{},\"report\":{json}}}\n",
            cov.len()
        )
        .into_bytes();
        buf.extend_from_slice(&cov);
        let mut off = 0;
        while off < buf.len() {
            let n = unsafe { libc::write(fd, buf[off..].as_ptr().cast(), buf.len() - off) };
            if n <= 0 {
                break;
            }
            off += n as usize;
        }
    }
    unsafe { libc::_exit(if kind == "exit" { 0 } else { 70 }) };
}

/// The coverage since the last report as (index, count) records; the arrays are reset.
fn take_coverage() -> (usize, Vec<u8>) {
    let mut out = Vec::new();
    let mut n = 0;
    let mut offset = 0u32;
    for m in MODULES.get().map_or(&[][..], |v| &v[..]) {
        let words = m.len / 8;
        for w in 0..words {
            let p = unsafe { (m.ptr as *mut u64).add(w) };
            let v = unsafe { p.read_unaligned() };
            if v == 0 {
                continue;
            }
            unsafe { p.write_unaligned(0) };
            for b in 0..8 {
                let c = (v >> (8 * b)) as u8;
                if c != 0 {
                    out.extend_from_slice(&(offset + (w * 8 + b) as u32).to_le_bytes());
                    out.push(c);
                    n += 1;
                }
            }
        }
        for i in words * 8..m.len {
            let p = unsafe { m.ptr.add(i) };
            let c = unsafe { p.read_volatile() };
            if c != 0 {
                unsafe { p.write_volatile(0) };
                out.extend_from_slice(&(offset + i as u32).to_le_bytes());
                out.push(c);
                n += 1;
            }
        }
        offset += m.len as u32;
    }
    (n, out)
}

fn downscale(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; OBS_W * OBS_H];
    if w == 0 || h == 0 || px.len() < w * h * 4 {
        return out;
    }
    for oy in 0..OBS_H {
        let (y0, y1) = (
            oy * h / OBS_H,
            ((oy + 1) * h / OBS_H).max(oy * h / OBS_H + 1),
        );
        for ox in 0..OBS_W {
            let (x0, x1) = (
                ox * w / OBS_W,
                ((ox + 1) * w / OBS_W).max(ox * w / OBS_W + 1),
            );
            let mut sum = 0u32;
            let mut n = 0u32;
            // Every other pixel each way is plenty for a coarse picture.
            for y in (y0..y1.min(h)).step_by(2) {
                for x in (x0..x1.min(w)).step_by(2) {
                    let p = &px[(y * w + x) * 4..][..3];
                    sum += (p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8;
                    n += 1;
                }
            }
            out[oy * OBS_W + ox] = (sum / n.max(1)) as u8;
        }
    }
    out
}

fn write_ppm(path: &str, px: &[u8], w: u32, h: u32) {
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for p in px.chunks_exact(4).take((w * h) as usize) {
        out.extend_from_slice(&p[..3]);
    }
    let _ = std::fs::write(path, out);
}

#[cfg(test)]
mod tests {
    use crate::test_util::in_own_process;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The controller's end of the bot's socket.
    struct Ctl {
        w: UnixStream,
        r: BufReader<UnixStream>,
    }

    impl Ctl {
        fn send(&mut self, cmd: &str) {
            self.w.write_all(format!("{cmd}\n").as_bytes()).unwrap();
        }

        /// A reply's JSON line (its binary part is read and dropped).
        fn read(&mut self) -> String {
            let mut line = String::new();
            self.r.read_line(&mut line).unwrap();
            let bin = line
                .split("\"bin\":")
                .nth(1)
                .map(|t| t.split(|c: char| !c.is_ascii_digit()).next().unwrap())
                .and_then(|n| n.parse().ok())
                .unwrap_or(0usize);
            let mut skip = vec![0; bin];
            self.r.read_exact(&mut skip).unwrap();
            line
        }
    }

    /// For a test in its own process: the virtual clock, a watchdog, and a controller thread
    /// running `script` once the bot (`super::init`, the test's to call) said hello.
    fn controller<T: Send + 'static>(
        script: impl FnOnce(Ctl) -> T + Send + 'static,
    ) -> std::thread::JoinHandle<T> {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(20));
            eprintln!("the test timed out");
            std::process::exit(3);
        });
        let name = format!("theseus-bot-test-{}", std::process::id());
        unsafe {
            envvar::set_var("THESEUS_VCLOCK", "1");
            envvar::set_var("THESEUS_BOT", format!("@{name}"));
        }
        use std::os::linux::net::SocketAddrExt;
        let addr = std::os::unix::net::SocketAddr::from_abstract_name(&name).unwrap();
        let listener = std::os::unix::net::UnixListener::bind_addr(&addr).unwrap();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut ctl = Ctl {
                w: s.try_clone().unwrap(),
                r: BufReader::new(s),
            };
            let hello = ctl.read();
            assert!(hello.contains("\"hello\""), "{hello}");
            script(ctl)
        })
    }

    /// `shot` writes the step's last frame, not its first.
    #[test]
    fn shot_is_the_last_frame() {
        in_own_process("bot::tests::shot_is_the_last_frame", || {
            let path = std::env::temp_dir().join(format!("bot-shot-{}.ppm", std::process::id()));
            let p = path.to_str().unwrap().to_string();
            let controller = controller(move |mut ctl| {
                ctl.send(&format!("shot {p}"));
                ctl.read();
                ctl.send("step 3 5000");
                let report = ctl.read();
                let ppm = std::fs::read(&p).unwrap_or_default();
                let _ = std::fs::remove_file(&p);
                ctl.send("step 100 5000");
                (report, ppm, ctl)
            });
            super::init();
            let (w, h) = (4u32, 2u32);
            for shade in 1..=3u8 {
                let px = vec![shade; (w * h * 4) as usize];
                if super::wants_frame() {
                    super::frame(w, h, Some(&px));
                } else {
                    super::frame(w, h, None);
                }
            }
            let (report, ppm, _ctl) = controller.join().unwrap();
            assert!(report.contains("\"frames\":3"), "{report}");
            assert_eq!(ppm.last(), Some(&3), "the shot isn't the step's last frame");
        });
    }

    /// A bot step's scripted wait for a pixel (until) completes: the frames are probed.
    #[test]
    fn until_sees_the_pixel() {
        in_own_process("bot::tests::until_sees_the_pixel", || {
            let controller = controller(|mut ctl| {
                ctl.send("step 10 5000 until:1,0,030303");
                ctl
            });
            super::init();
            let _ctl = controller.join().unwrap();
            let (w, h) = (4u32, 2u32);
            for shade in 1..=6u8 {
                crate::user32::script::due_events();
                crate::user32::dump_frame(w, h, || {
                    Some(std::borrow::Cow::Owned(vec![shade; (w * h * 4) as usize]))
                });
            }
            crate::user32::script::due_events();
            assert_eq!(
                crate::user32::script::pixel_wanted(),
                None,
                "the until step never saw its pixel"
            );
        });
    }

    /// A heap out of memory ("oom") is reported, and the program goes on: HeapAlloc returned
    /// NULL, which it may cope with.
    #[test]
    fn oom_is_an_event() {
        in_own_process("bot::tests::oom_is_an_event", || {
            let controller = controller(|mut ctl| {
                ctl.send("step 1 5000");
                let report = ctl.read();
                ctl.send("step 100 5000");
                (report, ctl)
            });
            super::init();
            super::failure("oom", "{\"kind\":\"oom\",\"msg\":\"test\"}");
            super::frame(4, 2, None);
            let (report, _ctl) = controller.join().unwrap();
            assert!(report.contains("\"kind\":\"oom\""), "{report}");
        });
    }

    /// Every thread waits for good (a deadlock in WaitForSingleObject): the step still ends at
    /// its virtual time limit, with a report (a stall).
    #[test]
    fn deadlock_ends_the_step() {
        in_own_process("bot::tests::deadlock_ends_the_step", || {
            static RELEASE: AtomicBool = AtomicBool::new(false);
            let controller = controller(|mut ctl| {
                ctl.send("step 1 50");
                let report = ctl.read();
                // Let the waits end, and the program run on.
                RELEASE.store(true, Ordering::SeqCst);
                ctl.send("step 1 5000");
                (report, ctl)
            });
            super::init();
            let ticket = crate::gil::thread_created();
            let wait = || {
                crate::gil::wait_until(
                    None,
                    || RELEASE.load(Ordering::SeqCst).then_some(()),
                    || None,
                );
            };
            let t = std::thread::spawn(move || crate::gil::thread_body(ticket, wait));
            wait();
            let (report, _ctl) = controller.join().unwrap();
            while !t.is_finished() {
                crate::gil::yield_now();
            }
            t.join().unwrap();
            assert!(report.contains("\"type\":\"step\""), "{report}");
            assert!(report.contains("\"stall\":true"), "{report}");
        });
    }

    /// Without THESEUS_DETERMINISTIC (or a bot) turns stay host-scheduled: `init`, as
    /// program::run calls it, turns nothing on.
    #[test]
    fn deterministic_turns_off_by_default() {
        in_own_process("bot::tests::deterministic_turns_off_by_default", || {
            unsafe {
                envvar::remove_var("THESEUS_BOT");
                envvar::remove_var("THESEUS_DETERMINISTIC");
            }
            super::init();
            assert!(!crate::gil::deterministic());
            unsafe { envvar::set_var("THESEUS_DETERMINISTIC", "0") };
            super::init();
            assert!(!crate::gil::deterministic());
            assert!(!super::on());
        });
    }

    /// THESEUS_DETERMINISTIC=1 without a bot (issue 2480): the threads take turns in ticket
    /// order (gil.rs: a FIFO ticket lock, every hand-over queues the thread behind those
    /// waiting) at each hand-over, whatever the host does between them. Here the first thread
    /// hands over with a blocking call, A with a yield (Sleep(0)), B with the spin hook (the
    /// interpreter's back-edge check, runtime interp.rs SPIN_EVERY). A and B were created in
    /// that order, but A's host thread starts late, so B's asks for the turn first: host order
    /// B A (as host-scheduled turns would run them), creation order A B. By the definition the
    /// log is M A B repeated, in every round and every run. The switch is turned on as
    /// program::run does, through `init` without THESEUS_BOT. The sleeps only vary the host's
    /// timing; nothing is asserted about time. A deadlock ends at in_own_process's watchdog
    /// (THESEUS_OWN_PROCESS_TIMEOUT).
    #[test]
    fn deterministic_switch_fixes_the_turn_order() {
        in_own_process(
            "bot::tests::deterministic_switch_fixes_the_turn_order",
            || {
                unsafe {
                    envvar::remove_var("THESEUS_BOT");
                    envvar::set_var("THESEUS_DETERMINISTIC", "1");
                    envvar::set_var("THESEUS_VCLOCK", "1");
                }
                super::init();
                assert!(
                    crate::gil::deterministic(),
                    "init turns the switch on without a bot"
                );
                assert!(!super::on(), "no bot without THESEUS_BOT");
                const N: usize = 12;
                let jitter = |who: usize, i: usize| {
                    let us = ((who * 7 + i * 13) % 5) as u64 * 300;
                    std::thread::sleep(std::time::Duration::from_micros(us));
                };
                for round in 0..2 {
                    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
                    let left = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(2));
                    let (ta, tb) = (crate::gil::thread_created(), crate::gil::thread_created());
                    let mut threads = Vec::new();
                    for (who, ticket, name) in [(1, ta, b'A'), (2, tb, b'B')] {
                        let (log, left) = (log.clone(), left.clone());
                        threads.push(std::thread::spawn(move || {
                            if who == 1 {
                                std::thread::sleep(std::time::Duration::from_millis(50));
                            }
                            crate::gil::thread_body(ticket, || {
                                for i in 0..N {
                                    jitter(who, i);
                                    log.lock().unwrap().push(name);
                                    if who == 1 {
                                        crate::gil::yield_now();
                                    } else {
                                        crate::gil::spin();
                                    }
                                }
                                left.fetch_sub(1, Ordering::SeqCst);
                            })
                        }));
                    }
                    for i in 0..N {
                        jitter(0, i);
                        log.lock().unwrap().push(b'M');
                        crate::gil::blocking(|| ());
                    }
                    while left.load(Ordering::SeqCst) != 0 {
                        crate::gil::yield_now();
                    }
                    for t in threads {
                        t.join().unwrap();
                    }
                    let got = String::from_utf8(log.lock().unwrap().clone()).unwrap();
                    assert_eq!(got, "MAB".repeat(N), "round {round}");
                }
            },
        );
    }
}
