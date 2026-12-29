//! Test runs: what unattended runs looking for crashes (the tours) and tools/coverage_report.py
//! need from the program.
//!
//! **Failures.** Each panic is reported once as a JSON object through `host::report("fail")`:
//! natively a `THESEUS_FAIL {json}` line on stderr, on the web a message to the page, which
//! prints the same line on its console and posts it to telemetry (web/testrun.ts). Fields:
//! - `kind`: "unknown-addr" (a jump or call to code tc never found; `addr` is the target),
//!   "panic" (any other Rust panic, `api` naming an unimplemented import), "exit" (ExitProcess,
//!   with `code`), "fatal" (the program's own fatal error box, MessageBoxA/W), "unsupported"
//!   (strict mode, faked.rs: the program hit a feature winapi only fakes; `api` names it, e.g.
//!   "qi dsound: IDirectSoundBuffer::QueryInterface(IID_IDirectSound3DBuffer) ..."). The page adds
//!   "trap", "stack" and "oom" for failures the program can't report itself (web/worker.ts).
//! - `msg`, `at` (the Rust source location), `addr`;
//! - the guest's state, when the thread has a context: `ret` (the return address of the last
//!   system call, i.e. the call site of a failing one), `esp`, `depth` (translated calls nested
//!   as host calls), `thread`, and `chain`: up to 16 return addresses found on the guest stack,
//!   innermost first (a dword is one if it follows a call instruction and starts translated
//!   code).
//!
//! **Coverage** (coverage builds, tc TC_COVERAGE=1, which register one byte per block with the
//! runtime): natively `THESEUS_COVERAGE=<file>` (`%p` in it: the process id) writes them at exit, on a panic and every
//! THESEUS_COVERAGE_EVERY seconds (default 30), as JSON (`coverage_json`); on the web the page
//! gets where the arrays are and reads them itself from the shared memory, at any time.
//!
//! **Self-test.** `THESEUS_FAIL_TEST=<kind>[@<seconds>]` provokes a failure that long after start
//! (default 5 s), the next time the program polls for messages: unknown-addr (a dispatch to an
//! address with no code), panic, exit, fatal, stack (unbounded host recursion), trap, oom,
//! guest-range (a guest read past the guest memory: natively reported by guard_guest).

use std::cell::Cell;
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};

use runtime::{Context, Memory};

thread_local! {
    static CTX: Cell<*const Context> = const { Cell::new(std::ptr::null()) };
}

/// This thread's guest context, for reports from the panic hook (which has none). Set where the
/// context stays put for the thread's life.
pub fn set_context(ctx: &Context) {
    CTX.with(|c| c.set(ctx));
}

/// This host thread's guest thread id, if it runs guest code.
pub fn thread_id() -> Option<u32> {
    let p = CTX.with(|c| c.get());
    // SAFETY: set_context's context lives as long as its thread.
    (!p.is_null()).then(|| unsafe { (*p).thread_id })
}

/// How far up the guest stack to look for return addresses.
const STACK_SCAN: u32 = 64 << 10;

/// Whether the bytes before `ret` are a call instruction (rel32, or `call r/m32` in any form).
pub(crate) fn after_call(mem: &Memory, ret: u32) -> bool {
    // The call would start up to 7 bytes before `ret` (THESEUS_INTERP_DIFF passes any [esp]).
    if ret < 8 {
        return false;
    }
    let b = |k: u32| mem.read::<u8>(ret - k);
    let call_rm = |k: u32| b(k) == 0xff && (b(k - 1) >> 3) & 7 == 2;
    let md = |k: u32| (b(k) >> 6, b(k) & 7);
    if b(5) == 0xe8 {
        return true;
    }
    if call_rm(2) {
        let (m, r) = md(1);
        if m == 3 || (m == 0 && r != 4 && r != 5) {
            return true;
        }
    }
    if call_rm(3) {
        let (m, r) = md(2);
        if (m == 1 && r != 4) || (m == 0 && r == 4 && b(1) & 7 != 5) {
            return true;
        }
    }
    if call_rm(4) && md(3) == (1, 4) {
        return true;
    }
    if call_rm(6) {
        let (m, r) = md(5);
        if (m == 2 && r != 4) || (m == 0 && r == 5) {
            return true;
        }
    }
    if call_rm(7) {
        let (m, r) = md(6);
        if (m == 2 && r == 4) || (m == 0 && r == 4 && b(5) & 7 == 5) {
            return true;
        }
    }
    false
}

/// The guest's state as JSON fields (each preceded by a comma), if this thread has a context.
/// Allocates nothing and takes no locks: the page also asks for it after the program trapped
/// (`crash_context`), possibly in the middle of anything.
fn guest_state(out: &mut impl Write) -> std::fmt::Result {
    let p = CTX.with(|c| c.get());
    if p.is_null() {
        return Ok(());
    }
    // Read through the pointer while the thread's code holds `&mut Context` further up: only
    // when it panicked or trapped, to report it.
    let ctx = unsafe { &*p };
    let r = &ctx.cpu.regs;
    write!(
        out,
        ",\"esp\":\"{:#x}\",\"ret\":\"{:#x}\",\"depth\":{},\"thread\":{},\"chain\":",
        r.esp, r.eip_context, ctx.depth, ctx.thread_id
    )?;
    write_chain(ctx, out)?;
    // In a compiled region: its address, and the registers it was entered with.
    let pc = runtime::jit_region::get();
    if pc != 0 {
        write!(
            out,
            ",\"jit_region\":\"{pc:#x}\",\"jit_entry_regs\":\"{:x?}\"",
            [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi]
        )?;
    }
    Ok(())
}

/// Up to 16 return addresses on the guest stack, innermost first, as a JSON array. The scan
/// ends at the thread's stack base (its TEB's StackBase) when esp is below it: nothing above
/// is this thread's stack. A normal exit's report has a short stack, and scanning the 64 KiB
/// above it cost each run some 16,000 lookups (gap EXITRPT).
fn write_chain(ctx: &Context, out: &mut impl Write) -> std::fmt::Result {
    let r = &ctx.cpu.regs;
    out.write_str("[")?;
    let limit = ctx.memory.bytes.len() as u32;
    let (mut at, mut n) = (r.esp & !3, 0u32);
    let mut end = at.saturating_add(STACK_SCAN).min(limit.saturating_sub(4));
    if r.fs_base != 0 && r.fs_base < limit.saturating_sub(8) {
        // (fs_base + 4 is inside the guest memory: tested just above.)
        let base = ctx.memory.read::<u32>(r.fs_base.wrapping_add(4));
        if base > at {
            end = end.min(base);
        }
    }
    while at < end && n < 16 {
        let v = ctx.memory.read::<u32>(at);
        // (The code map itself: find_func may allocate, which a signal handler mustn't.)
        if v >= 8 && v < limit && ctx.find_func_raw(v).is_some() && after_call(&ctx.memory, v) {
            write!(out, "{}\"{v:#x}\"", if n > 0 { "," } else { "" })?;
            n = n.saturating_add(1);
        }
        at = at.wrapping_add(4); // (at < end <= u32::MAX - 4)
    }
    out.write_str("]")
}

/// The latest GetProcAddress that answered NULL, as "<module>!<name> from <its return address>":
/// a jump to address 0 is most often a call through the pointer it gave (issue 1862: MFC42
/// called ole32!CoRegisterMessageFilter through its delay-load slot), so the failure names it.
/// The buffer is reused: a name probed every frame allocates nothing after the first.
static NULL_PROC: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// GetProcAddress (kernel32/dll.rs) found no `name` in `module`.
pub fn note_null_proc(ctx: &Context, module: &str, name: &str) {
    let ret = ctx.cpu.regs.eip_context;
    let mut s = NULL_PROC.lock().unwrap_or_else(|e| e.into_inner());
    s.clear();
    let _ = write!(s, "{module}!{name} from {ret:#x}");
}

/// A jump to address 0's fields: `caller`, the dword at the guest's esp when it follows a call
/// instruction (a call through a NULL pointer pushed it: the call site is just before it), and
/// `null_proc`, the latest GetProcAddress that answered NULL (note_null_proc). The panic hook
/// only: it takes a lock (try_lock: never waits).
fn null_jump_fields(fields: &mut String) {
    let p = CTX.with(|c| c.get());
    if !p.is_null() {
        // SAFETY: as guest_state: read only once the thread panicked.
        let ctx = unsafe { &*p };
        let esp = ctx.cpu.regs.esp;
        let limit = ctx.memory.bytes.len() as u32;
        if esp < limit.saturating_sub(4) {
            let v = ctx.memory.read::<u32>(esp);
            if v >= 8 && v < limit && after_call(&ctx.memory, v) {
                let _ = write!(fields, ",\"caller\":\"{v:#x}\"");
            }
        }
    }
    if let Ok(s) = NULL_PROC.try_lock()
        && !s.is_empty()
    {
        let _ = write!(fields, ",\"null_proc\":{}", json_str(&s, 300));
        log::error!("jump to address 0; the latest GetProcAddress that answered NULL: {s}");
    }
}

// In the core now (faked.rs, which uses it); its old path.
pub use crate::faked::json_str;

/// Report a failure: `fields` are its JSON fields after the kind (each preceded by a comma).
/// The guest's state is added.
pub fn report_failure(kind: &str, fields: &str) {
    let mut json = format!("{{\"kind\":{}{fields}", json_str(kind, 40));
    let _ = guest_state(&mut json);
    json.push('}');
    host::report("fail", &json);
    // The test bots: sent to the controller, then the process ends.
    crate::bot::failure(kind, &json);
}

/// Set once the run's end was reported (a panic, or the program's exit): later panics, e.g.
/// the web's std::process::exit, aren't new failures.
static ENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set once the first panic's report is written.
static REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Waits until the report of the run's end that another thread began is written, for a thread that
/// is about to end the process: at most 2 s, as it may hold a lock that the report needs, and an
/// exit of the program ends the process itself.
pub fn wait_for_report() {
    for _ in 0..200 {
        if REPORTED.load(Ordering::Acquire) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The program's last PostQuitMessage (whether it quit the main thread's loop, then its code,
/// thread, caller's chain and the window messages before it), for the exit report. A worker's
/// quit of its own loop (issue 1024) doesn't replace one of the main thread's.
static QUIT_POSTED: std::sync::Mutex<Option<(bool, String)>> = std::sync::Mutex::new(None);

/// The program posted its quit (PostQuitMessage): logged with its caller's return addresses and
/// the last window messages, and kept for the exit report (deusex-web issue 1858: every
/// program-initiated end says who asked for it and after which message). `main_loop`: the quit
/// is the main thread's loop's (PostQuitMessage on it, or in a window procedure).
pub fn note_quit_posted(ctx: &Context, code: i32, main_loop: bool) {
    let mut chain = String::new();
    let _ = write_chain(ctx, &mut chain);
    // (The poster's messages now: the exit may come on another thread, or after more messages.)
    let msgs = crate::hooks::recent_messages_json();
    let tid = ctx.thread_id;
    log::warn!(
        "PostQuitMessage({code}) by thread {tid}, return addresses {chain}, last messages {msgs}"
    );
    let fields =
        format!("{{\"code\":{code},\"thread\":{tid},\"chain\":{chain},\"last_msgs\":{msgs}}}");
    let mut q = QUIT_POSTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if quit_replaces(q.as_ref().map(|(m, _)| *m), main_loop) {
        *q = Some((main_loop, fields));
    }
}

/// Whether a quit posted now (`main_loop`: the main thread's loop's) replaces the one held
/// (`held`: whether that one was the main loop's): anything replaces a worker's, only the
/// main loop's replaces the main loop's.
fn quit_replaces(held: Option<bool>, main_loop: bool) -> bool {
    main_loop || held != Some(true)
}

/// The program exits (ExitProcess): not a crash, but the end of the run.
pub fn report_exit(code: u32) {
    ENDED.store(true, Ordering::Relaxed);
    // (Before the report: the page ends the program's workers when it gets it.)
    host::fs::store_open_files();
    // What led to the exit: the window messages handled last and the quit posted, if any.
    let quit = QUIT_POSTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map_or_else(|| "null".into(), |(_, f)| f.clone());
    report_failure(
        "exit",
        &format!(
            ",\"code\":{code},\"msg\":\"ExitProcess({code})\",\"last_msgs\":{},\"quit_posted\":{quit}",
            crate::hooks::recent_messages_json()
        ),
    );
    #[cfg(not(target_family = "wasm"))]
    dump_coverage();
}

/// The program's fatal error box (MessageBox): reported as kind "fatal".
pub fn report_fatal(caption: &str, text: &str) {
    let msg = format!("MessageBox: {caption}: {text}");
    report_failure("fatal", &format!(",\"msg\":{}", json_str(&msg, 2000)));
}

fn panic_fields(info: &std::panic::PanicHookInfo) -> (&'static str, String) {
    let msg = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_default();
    let mut fields = format!(",\"msg\":{}", json_str(&msg, 2000));
    if let Some(l) = info.location() {
        let at = format!("{}:{}", l.file(), l.line());
        let _ = write!(fields, ",\"at\":{}", json_str(&at, 300));
    }
    // builtins.rs's stubs: "import <dll>!<func> is not implemented".
    if let Some(api) = msg
        .strip_prefix("import ")
        .and_then(|m| m.strip_suffix(" is not implemented"))
    {
        let _ = write!(fields, ",\"api\":{}", json_str(api, 200));
    }
    // Strict mode's failures (faked.rs): "unsupported: <kind> <area>: <what> (strict mode...)".
    if let Some(rest) = msg.strip_prefix("unsupported: ") {
        let api = rest.split(" (strict mode").next().unwrap_or(rest);
        let _ = write!(fields, ",\"api\":{}", json_str(api, 300));
        return ("unsupported", fields);
    }
    match runtime::take_failure() {
        Some((kind, addr)) => {
            let _ = write!(fields, ",\"addr\":\"{addr:#x}\"");
            if kind == "unknown-addr" && addr == 0 {
                null_jump_fields(&mut fields);
            }
            (kind, fields)
        }
        None => ("panic", fields),
    }
}

/// Install the panic hook and (coverage builds) the coverage readout. After the modules'
/// `init`, which registers their coverage arrays.
pub fn install() {
    crate::trace::init_from_env();
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Reported once, by the first panic: a panic while reporting must not recurse.
        if !ENDED.swap(true, Ordering::Relaxed) {
            let (kind, fields) = panic_fields(info);
            report_failure(kind, &fields);
            #[cfg(not(target_family = "wasm"))]
            dump_coverage();
            REPORTED.store(true, Ordering::Release);
        }
        prev(info);
    }));

    if let Some(test) = host::env_var("THESEUS_FAIL_TEST") {
        let secs = test
            .split_once('@')
            .and_then(|(_, s)| s.parse::<f64>().ok())
            .unwrap_or(5.0);
        FAIL_TEST_AT.store(now_ms() + (secs * 1000.0) as u64, Ordering::Relaxed);
        *FAIL_TEST.lock().unwrap() = test.split('@').next().unwrap_or("").to_string();
    }

    #[cfg(target_family = "wasm")]
    host::set_crash_context(crash_context);

    #[cfg(target_os = "linux")]
    install_fault_handler();

    let modules = runtime::coverage_modules();
    if modules.is_empty() {
        return;
    }
    #[cfg(target_family = "wasm")]
    {
        // The page reads the arrays out of the shared memory (web/testrun.ts).
        let mut json = String::from("{\"modules\":[");
        for (i, m) in modules.iter().enumerate() {
            let _ = write!(
                json,
                "{}{{\"name\":{},\"base\":\"{:#x}\",\"hash\":\"{:#x}\",\"ptr\":{},\"len\":{}}}",
                if i > 0 { "," } else { "" },
                json_str(m.name, 200),
                m.base,
                m.hash,
                m.ptr as usize,
                m.len
            );
        }
        json.push_str("]}");
        host::report("coverage", &json);
    }
    #[cfg(not(target_family = "wasm"))]
    {
        let blocks: usize = modules.iter().map(|m| m.len).sum();
        let Some(path) = envvar::var_os("THESEUS_COVERAGE") else {
            log::info!(
                "coverage build: {} modules, {blocks} blocks; THESEUS_COVERAGE=<file> writes what ran",
                modules.len()
            );
            return;
        };
        log::info!(
            "coverage: {} modules, {blocks} blocks, written to {}",
            modules.len(),
            path.to_string_lossy()
        );
        extern "C" fn at_exit() {
            dump_coverage();
        }
        unsafe { libc::atexit(at_exit) };
        let every: f64 = envvar::var("THESEUS_COVERAGE_EVERY")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(30.0);
        if every > 0.0 {
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs_f64(every));
                    dump_coverage();
                }
            });
        }
    }
}

fn now_ms() -> u64 {
    host::host().time() as u64
}

/// The coverage arrays as the JSON the page also produces (web/testrun.ts) and
/// tools/coverage_report.py reads: per module its name, base, block-list hash, block count,
/// blocks run and a bitmap of them (bit i of byte i/8 is block i), in base64.
pub fn coverage_json(exe: &str, source: &str) -> String {
    let mut json = format!(
        "{{\"format\":\"theseus-coverage/1\",\"exe\":{},\"source\":{},\"t\":{},\"modules\":[",
        json_str(exe, 200),
        json_str(source, 40),
        now_ms()
    );
    for (i, m) in runtime::coverage_modules().iter().enumerate() {
        let bytes = m.bytes();
        let mut bits = vec![0u8; bytes.len().div_ceil(8)];
        let mut hit = 0;
        for (k, &b) in bytes.iter().enumerate() {
            if b != 0 {
                bits[k / 8] |= 1 << (k % 8);
                hit += 1;
            }
        }
        let _ = write!(
            json,
            "{}{{\"name\":{},\"base\":\"{:#x}\",\"hash\":\"{:#x}\",\"blocks\":{},\"hit\":{hit},\"bits\":\"{}\"}}",
            if i > 0 { "," } else { "" },
            json_str(m.name, 200),
            m.base,
            m.hash,
            m.len,
            base64(&bits)
        );
    }
    json.push_str("]}");
    json
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            out.push(if k <= c.len() {
                T[(n >> (18 - 6 * k) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

/// Natively, THESEUS_COVERAGE=<file>: write the coverage there (through a temporary file, so a
/// reader never sees half of it).
#[cfg(not(target_family = "wasm"))]
pub fn dump_coverage() {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Some(path) = envvar::var_os("THESEUS_COVERAGE") else {
        return;
    };
    if runtime::coverage_modules().is_empty() {
        return;
    }
    let Ok(_guard) = LOCK.try_lock() else {
        return;
    };
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_string()))
        .unwrap_or_default();
    let json = coverage_json(&exe, "native");
    let path = std::path::PathBuf::from(coverage_path(&path.to_string_lossy(), std::process::id()));
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// THESEUS_COVERAGE's file name with `%p` replaced by the process id: a test suite that starts the
/// program many times (tools/bots/regress.sh) keeps each run's dump instead of the last one's.
#[cfg(not(target_family = "wasm"))]
fn coverage_path(path: &str, pid: u32) -> String {
    path.replace("%p", &pid.to_string())
}

#[cfg(all(test, not(target_family = "wasm")))]
mod coverage_path_tests {
    #[test]
    fn pid_placeholder() {
        assert_eq!(super::coverage_path("/t/cov-%p.json", 42), "/t/cov-42.json");
        assert_eq!(super::coverage_path("/t/cov.json", 42), "/t/cov.json");
    }
}

static FAIL_TEST_AT: AtomicU64 = AtomicU64::new(0);
static FAIL_TEST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Where the program polls for messages: the self-test (THESEUS_FAIL_TEST), when due.
#[inline]
pub fn poll(ctx: &mut Context) {
    let at = FAIL_TEST_AT.load(Ordering::Relaxed);
    if at != 0 && now_ms() >= at {
        FAIL_TEST_AT.store(0, Ordering::Relaxed);
        fail_test(ctx);
    }
}

#[cold]
#[inline(never)]
fn fail_test(ctx: &mut Context) {
    let kind = FAIL_TEST.lock().unwrap().clone();
    log::warn!("THESEUS_FAIL_TEST: {kind}");
    match kind.as_str() {
        // As a call through a bad function pointer: the real dispatch path.
        "unknown-addr" => {
            ctx.push32(ctx.cpu.regs.eip_context);
            ctx.dispatch(0x0bad_c0de);
        }
        "exit" => {
            crate::hooks::exit_process(ctx, 3);
        }
        "fatal" => report_fatal("Critical Error", "THESEUS_FAIL_TEST"),
        "stack" => {
            // Scalars only, so the frames grow the host's stack (wasm: the engine's), not the
            // shadow stack in linear memory, which has no guard.
            static DEPTH: AtomicU64 = AtomicU64::new(0);
            fn recurse(n: u64) -> u64 {
                DEPTH.store(n, Ordering::Relaxed);
                if n == u64::MAX {
                    return 0;
                }
                recurse(n + 1).rotate_left(1) ^ n
            }
            log::warn!("{}", recurse(0));
        }
        "trap" => {
            #[cfg(target_family = "wasm")]
            core::arch::wasm32::unreachable();
            #[cfg(not(target_family = "wasm"))]
            std::process::abort();
        }
        "guest-range" => {
            // A guest read 16 MB past the guest memory: natively the guard (guard_guest)
            // reports it; on the web it reads the host's own memory.
            let addr = runtime::guest_size() as u32 + (16 << 20);
            let v = ctx.memory.read::<u32>(std::hint::black_box(addr));
            log::warn!("THESEUS_FAIL_TEST guest-range: read {v:#x} at {addr:#x}");
        }
        "oom" => {
            // Reserved, never touched: wasm memory grows to its limit without using the pages.
            let mut hold = Vec::new();
            loop {
                hold.push(Vec::<u8>::with_capacity(256 << 20));
                std::hint::black_box(&hold);
            }
        }
        _ => panic!("THESEUS_FAIL_TEST: {kind}"),
    }
}

/// After the program trapped (wasm): the guest's state as JSON (an object), written into a
/// static buffer: its address and length. Allocates nothing and takes no locks, since the trap may
/// have hit anywhere (host's crash_context export, web/worker.ts).
#[cfg(target_family = "wasm")]
fn crash_context() -> (u32, u32) {
    struct Buf {
        len: usize,
    }
    static mut BUF: [u8; 2048] = [0; 2048];
    impl Write for Buf {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            let buf = unsafe { &mut *(&raw mut BUF) };
            let end = self.len + s.len();
            if end > buf.len() - 1 {
                return Err(std::fmt::Error);
            }
            buf[self.len..end].copy_from_slice(s.as_bytes());
            self.len = end;
            Ok(())
        }
    }
    let mut b = Buf { len: 0 };
    let _ = b.write_str("{\"_\":0");
    if guest_state(&mut b).is_err() {
        b.len = 0;
        let _ = b.write_str("{\"_\":0");
    }
    let _ = b.write_str("}");
    ((&raw const BUF).cast::<u8>() as u32, b.len as u32)
}

/// Natively, guest addresses past the guest memory (runtime GUEST_SIZE, plus 64 KB for reads that
/// run a little past a block's end) fault instead of reaching the rest of the 4 GiB allocation
/// behind it (runtime memory.rs). On the web such an access lands in the host's own memory past
/// the guest's (or traps past the wasm memory), so a native run catches what a web run would
/// corrupt silently. The fault is reported as a failure of kind "guest-range" with the guest
/// address, then the program aborts. THESEUS_GUARD=0 turns it off. (The null page is left
/// readable: only whole pages can be guarded, and guest address 0 is at the start of one only if
/// the allocator puts it there. glibc puts it 16 bytes past one.) The reserve before
/// guest address 0 (runtime NATIVE_GUARD) is where compiled code's `[r - c]` lands when the sum
/// wraps to the top of the address space: guarded and reported as that top is.
#[cfg(target_os = "linux")]
pub fn guard_guest(mem: &Memory) {
    if host::env_var("THESEUS_GUARD").as_deref() == Some("0") {
        return;
    }
    let base = mem.as_ptr() as usize;
    let guard = Guard::new(base, mem.bytes.len());
    let [(from, to), (front, null)] = guard.ranges;
    // Safety: whole pages inside the guest memory's own allocation, which nothing else uses.
    let r = unsafe {
        libc::mprotect(
            from as *mut libc::c_void,
            to.wrapping_sub(from),
            libc::PROT_NONE,
        )
    };
    if r != 0 {
        log::warn!("guest memory guard: mprotect failed");
        return;
    }
    // Safety: as above.
    let r = unsafe {
        libc::mprotect(
            front as *mut libc::c_void,
            null.wrapping_sub(front),
            libc::PROT_NONE,
        )
    };
    if r != 0 {
        log::warn!("guest memory guard: mprotect of the reserve before address 0 failed");
    }
    *GUARD.lock().unwrap() = Some(guard);
    install_fault_handler();
}

/// Install process-wide `SA_SIGINFO | SA_ONSTACK` handlers for `SIGSEGV` and `SIGBUS` so host
/// stack overflow (protected guest stacks) and guest-range faults are caught on each thread's
/// `sigaltstack`.
#[cfg(target_os = "linux")]
pub fn install_fault_handler() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_fault as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
        let mut old_segv: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGSEGV, &sa, &mut old_segv);
        OLD_SEGV = Some(old_segv);
        let mut old_bus: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGBUS, &sa, &mut old_bus);
        OLD_BUS = Some(old_bus);
    });
}

/// What guard_guest protects, as host addresses.
#[cfg(target_os = "linux")]
struct Guard {
    /// Where guest address 0 is.
    base: usize,
    /// Whole pages inside the guest memory's allocation, start and end: those past the guest
    /// memory, and those of the reserve before address 0.
    ranges: [(usize, usize); 2],
}

#[cfg(target_os = "linux")]
impl Guard {
    fn new(base: usize, len: usize) -> Guard {
        let page = 0x1000usize;
        let from = base
            .wrapping_add(len)
            .wrapping_add(64 << 10)
            .next_multiple_of(page);
        let to = base.wrapping_add(1usize << 32) & !(page - 1);
        // The same distance from `base` as the guest's top 64 KiB, less 4 GiB, so the same few
        // bytes before a page boundary stay readable in both. (`base` is NATIVE_GUARD, 16 pages,
        // past the allocation's start: neither difference wraps.)
        let front = base
            .wrapping_sub(runtime::NATIVE_GUARD)
            .next_multiple_of(page);
        let null = base & !(page - 1);
        Guard {
            base,
            ranges: [(from, to), (front, null)],
        }
    }

    /// The guest address of a fault at host address `at`, if it is one of the guard's: below
    /// address 0, the one the guest's wrapping sum gives.
    fn guest_address(&self, at: usize) -> Option<u32> {
        let hit = self.ranges.iter().any(|&(f, t)| (f..t).contains(&at));
        hit.then_some(at.wrapping_sub(self.base) as u32)
    }
}

#[cfg(target_os = "linux")]
static GUARD: std::sync::Mutex<Option<Guard>> = std::sync::Mutex::new(None);
#[cfg(target_os = "linux")]
static mut OLD_SEGV: Option<libc::sigaction> = None;
#[cfg(target_os = "linux")]
static mut OLD_BUS: Option<libc::sigaction> = None;

#[cfg(target_os = "linux")]
extern "C" fn on_fault(sig: i32, info: *mut libc::siginfo_t, uctx: *mut libc::c_void) {
    let at = unsafe { (*info).si_addr() } as usize;
    // Check protected host stack guards FIRST, before guest memory modulo arithmetic: lock-free
    // and async-signal-safe, reporting fatal host stack exhaustion via a fixed write(2).
    if host::stack::is_host_stack_guard(at) {
        const MSG: &[u8] =
            b"THESEUS_FAIL {\"kind\":\"stack\",\"msg\":\"host stack overflow (guest recursion exhausted protected host stack)\"}\n";
        unsafe {
            let _ = libc::write(2, MSG.as_ptr() as *const libc::c_void, MSG.len());
            libc::abort();
        }
    }
    let hit = GUARD
        .try_lock()
        .ok()
        .and_then(|g| g.as_ref()?.guest_address(at));
    if let Some(off) = hit {
        ENDED.store(true, Ordering::Relaxed);
        let what = "past the guest memory (runtime GUEST_SIZE)";
        report_failure(
            "guest-range",
            &format!(",\"addr\":\"{off:#x}\",\"msg\":\"guest access at {off:#x}: {what}\""),
        );
        unsafe { libc::abort() };
    }
    // Not ours: chain to the previous handler for this signal, as if we weren't here.
    unsafe {
        let prev = if sig == libc::SIGBUS {
            *(&raw const OLD_BUS)
        } else {
            *(&raw const OLD_SEGV)
        };
        match prev {
            Some(old) if old.sa_sigaction != libc::SIG_DFL && old.sa_sigaction != libc::SIG_IGN => {
                if old.sa_flags & libc::SA_SIGINFO != 0 {
                    let f: extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void) =
                        std::mem::transmute(old.sa_sigaction);
                    f(sig, info, uctx);
                } else {
                    let f: extern "C" fn(i32) = std::mem::transmute(old.sa_sigaction);
                    f(sig);
                }
            }
            _ => {
                libc::signal(sig, libc::SIG_DFL);
            }
        }
    }
}

#[cfg(test)]
#[path = "crash_chain_tests.rs"]
mod chain_tests;

#[cfg(test)]
#[path = "crash_null_tests.rs"]
mod null_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "crash_guard_tests.rs"]
mod guard_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "crash_perf_fix1_tests.rs"]
mod tests_perf_fix1_crash;

#[cfg(test)]
mod tests {
    /// A thread that panics while another's report is being written leaves only after it.
    #[test]
    fn a_second_panic_waits_for_the_report() {
        static WRITTEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        use super::{Ordering, REPORTED};
        let first = std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(200));
            WRITTEN.store(true, Ordering::Relaxed);
            REPORTED.store(true, Ordering::Release);
        });
        super::wait_for_report();
        assert!(WRITTEN.load(Ordering::Relaxed));
        first.join().unwrap();
        // (For a real panic in this test process.)
        REPORTED.store(false, Ordering::Relaxed);
    }

    /// The page gets the files the program left open before it hears of the exit, on which it
    /// ends the program's workers (issue 3072; what is stored: host's
    /// an_exit_stores_the_files_left_open). By the source: only a wasm build stores anything.
    #[test]
    fn an_exit_stores_open_files_before_its_report() {
        let body = include_str!("crash.rs")
            .split("\npub fn report_exit(code: u32) {")
            .nth(1)
            .and_then(|s| s.split("\n}\n").next())
            .unwrap();
        let stores = body.find("\n    host::fs::store_open_files();");
        assert!(
            stores.is_some() && stores < body.find("report_failure("),
            "{body}"
        );
    }

    /// A return address too low to follow a call (THESEUS_INTERP_DIFF's hook passes any [esp])
    /// isn't one, instead of underflowing `ret - k`.
    #[test]
    fn after_call_low_addresses() {
        let ctx = crate::test_util::context();
        for ret in 0..8 {
            assert!(!super::after_call(&ctx.memory, ret));
        }
    }

    /// A worker's PostQuitMessage (its own loop's, issue 1024) doesn't hide the main thread's
    /// quit from the exit report; a later main-loop quit, or any quit over a worker's, does.
    #[test]
    fn worker_quit_keeps_the_main_loops() {
        assert!(super::quit_replaces(None, false));
        assert!(super::quit_replaces(None, true));
        assert!(
            !super::quit_replaces(Some(true), false),
            "a worker's over the main loop's"
        );
        assert!(super::quit_replaces(Some(true), true));
        assert!(super::quit_replaces(Some(false), false));
        assert!(super::quit_replaces(Some(false), true));
    }
}
