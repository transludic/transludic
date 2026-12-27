//! Unit tests of the flat (DOS/4GW) layer's services (and the real-mode layer's, real.rs), one or more per dispatcher arm: set the
//! registers and memory, call the dispatcher, and check registers, flags, memory and device
//! state against the documented behaviour (Ralf Brown's Interrupt List, the DPMI 0.9 spec,
//! the DOS/4GW documentation, the 8253/8259/VGA/Sound Blaster programming references). These
//! are what the pre-translation gate (deusex-web tools/dos_services.py) counts: a game's
//! service is covered when a test here runs its arm.
//!
//! The layer's state is a single-threaded global (`state()` asserts the thread that created
//! it), and libtest runs each test on a thread of its own; so every test runs its body on one
//! worker thread (`run`), with the state reset first, and its panic (a failed assertion) is
//! raised again on the test's thread.

use std::panic::AssertUnwindSafe;
use std::sync::mpsc;
use std::sync::{LazyLock, Mutex};

use runtime::{CPU, Context, Flags, Memory};

use super::{SEL_DATA, State, state};

mod bios;
mod biossel;
mod default_vectors;
mod dpmi;
mod dpmi_realcode;
mod dpmi_rmirq;
mod dpmi_rmtick;
mod exc;
mod idle;
mod idle_memspin;
mod int21;
mod isrstack;
mod mouse_batch;
mod mouse_rmcode;
mod pace;
mod pit_control;
mod planar;
mod ports;
mod real;
mod real_setargv;
mod retrace;
mod retro;
mod sb_dsp;
mod sb_music;
mod stubs;
mod touch_handler;
mod touch_mouse;

/// The payload of `super::exit` in tests: the exit code.
#[derive(Debug)]
pub struct Exited(pub u8);

type Job = Box<dyn FnOnce() + Send>;
type Done = mpsc::Sender<std::thread::Result<()>>;

static WORKER: LazyLock<Mutex<mpsc::Sender<(Job, Done)>>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<(Job, Done)>();
    // Services reach the host (its clock, a window for a video mode): headless, with SDL's
    // dummy drivers, as winapi's tests (winapi lib.rs test_util::context).
    unsafe {
        envvar::set_var("THESEUS_HEADLESS", "1");
        std::env::set_var("SDL_VIDEODRIVER", "dummy");
        std::env::set_var("SDL_AUDIODRIVER", "dummy");
    }
    std::thread::Builder::new()
        .name("dos-svc-tests".into())
        .spawn(move || {
            for (job, done) in rx {
                state().heap.clear_code_ranges();
                *state() = State::new();
                // The real-mode layer's state too (real.rs).
                *crate::state() = crate::State::new();
                runtime::dos::set_if(true);
                runtime::interrupt::set_max_depth(u32::MAX);
                // The host's clock unless the test sets its own (idle.rs clock_ns).
                crate::flat::idle::set_test_clock(None);
                crate::flat::idle::set_pit_on_test_clock(false);
                crate::flat::idle::set_test_display(None);
                crate::flat::pace::reset();
                // The runtime's frame count and watch are process globals (runtime dos.rs): a
                // frame a test finished and never took (a VBE 4F07 flip, a planar CRTC 0Dh write)
                // was found at the next test's first serve_interrupts, as if that test had drawn
                // it (issue 1990: a pace test waited a whole frame where it owed none).
                let _ = runtime::dos::take_frames();
                runtime::dos::watch_frame_copies(0, u32::MAX);
                let r = std::panic::catch_unwind(AssertUnwindSafe(job));
                let _ = done.send(r);
            }
        })
        .expect("spawn the test worker");
    Mutex::new(tx)
});

/// Run a test body on the worker thread, with the layer's state fresh.
pub fn run(f: impl FnOnce() + Send + 'static) {
    let (done_tx, done_rx) = mpsc::channel();
    WORKER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .send((Box::new(f), done_tx))
        .expect("the test worker is gone");
    // The worker's panic message went to its own stderr, which libtest doesn't capture or
    // show: say it again here.
    if let Err(p) = done_rx.recv().expect("the test worker is gone") {
        if let Some(s) = p.downcast_ref::<String>() {
            panic!("{s}");
        }
        if let Some(s) = p.downcast_ref::<&str>() {
            panic!("{s}");
        }
        if let Some(e) = p.downcast_ref::<Exited>() {
            panic!("the program exited ({})", e.0);
        }
        std::panic::resume_unwind(p);
    }
}

/// Guest memory for a test: 64 MB, mapped lazily (the DPMI heap starts at 8 MB).
pub const MEM: usize = 64 << 20;

/// A context with the flat selectors loaded (ds = es = the flat data selector, base 0) and no
/// code: services run on registers and memory.
pub fn ctx() -> Context {
    ctx_with(&[])
}

/// ctx() with code: `blocks` (sorted by address) at their addresses.
pub fn ctx_with(blocks: &'static [(u32, runtime::ContFn)]) -> Context {
    let mut c = Context::new(
        CPU::default(),
        0,
        1,
        Memory::leak_new(MEM),
        runtime::CodeMap::made(blocks),
        runtime::CodeMap::EMPTY,
    );
    runtime::dos::set_seg_base(SEL_DATA, 0);
    c.set_sreg(0, SEL_DATA);
    c.set_sreg(3, SEL_DATA);
    c
}

pub fn cf(c: &Context) -> bool {
    c.cpu.flags.contains(Flags::CF)
}

pub fn zf(c: &Context) -> bool {
    c.cpu.flags.contains(Flags::ZF)
}

/// Write a NUL-terminated string at `at`.
pub fn put_str(c: &mut Context, at: u32, s: &str) {
    let at = at as usize;
    c.memory.bytes[at..at + s.len()].copy_from_slice(s.as_bytes());
    c.memory.bytes[at + s.len()] = 0;
}

/// A fresh, empty host directory for C:\ (under the target dir's tmp, unique per test).
pub fn drive_c(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("theseus-dos-svc-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create the test's C:");
    state().files.root = dir.clone();
    dir
}

/// Run `f`, which must end the program (int 21h 4Ch): its exit code.
pub fn exit_code_of(f: impl FnOnce()) -> u8 {
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(()) => panic!("the program didn't exit"),
        Err(p) => match p.downcast::<Exited>() {
            Ok(e) => e.0,
            Err(p) => std::panic::resume_unwind(p),
        },
    }
}
