//! The Direct3D 9 command stream (THESEUS_D3D9_CS=1, native only; off by default): one render
//! thread holds the GL context and runs the backend's work, as DXVK's CS thread (dxvk_cs.cpp
//! DxvkCsThread: a bounded chunk queue, `synchronize` to drain) and wined3d's (cs.c, read for the
//! design only: wine-informed) do. deusex-web traces/crender-NOTES.md has the design and the
//! per-entry-point classes.
//!
//! Phase 1a: the stream, and every backend call routed through it as a **sync** command
//! (backend.rs `with_cache`, `init`, `recreate`): the render thread is the only thread the EGL
//! context is ever current on. `post` (deferred) and `present` (frame-latency gate) are used by the
//! tests; the deferred entry points come with the render-side state replica (phase 1b).
//!
//! The render thread never takes the GIL or the device state lock: a sync command borrows them from
//! its caller, which is blocked (holding them) until the command has run, as std::thread::scope
//! borrows; a posted command owns what it reads (bytes it needs are copied in by the poster).
//!
//! wasm: WebGL is bound to the worker's thread and opengl32/remote.rs already streams the calls
//! to the page; the flag is a no-op that logs once.

use std::any::Any;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

type Job = Box<dyn FnOnce() + Send + 'static>;

enum Cmd {
    Job(Job),
    /// A posted Present: counts down the frames in flight once the commands before it ran.
    Present(Job),
}

#[derive(Default)]
struct Inner {
    cmds: VecDeque<Cmd>,
    /// Commands posted and run so far (drain waits for run == posted).
    posted: u64,
    run: u64,
    /// Presents posted and not yet run.
    frames: u32,
    /// The deepest the queue has been (tests).
    max_depth: usize,
    /// A posted command's panic, logged and kept for the next drain's caller to see.
    panicked: Option<String>,
    stop: bool,
}

struct Shared {
    inner: Mutex<Inner>,
    /// Signalled on every post (for the render thread) and every run (for waiters).
    cv: Condvar,
    depth: usize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn wait<'a>(&self, g: MutexGuard<'a, Inner>) -> MutexGuard<'a, Inner> {
        self.cv.wait(g).unwrap_or_else(|e| e.into_inner())
    }
}

thread_local! {
    static ON_RENDER_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the calling thread is a command stream's render thread.
pub fn on_render_thread() -> bool {
    ON_RENDER_THREAD.with(|c| c.get())
}

/// A command stream: a bounded queue of commands run in order by its own thread.
pub struct Stream {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// A sync command's captures and result, handed to the render thread while the caller waits.
struct AssertSend<T>(T);
// Safety: only used by `Stream::sync`, whose caller blocks until the render thread is done with
// the value, so it is never used from two threads at once.
unsafe impl<T> Send for AssertSend<T> {}

fn panic_text(p: &(dyn Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(non-string panic)".into())
}

impl Stream {
    /// A stream whose queue holds at most `depth` commands (a poster blocks at the bound).
    pub fn new(depth: usize) -> std::io::Result<Stream> {
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner::default()),
            cv: Condvar::new(),
            depth: depth.max(1),
        });
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("d3d9-cs".into())
            .spawn(move || run(&s))?;
        Ok(Stream {
            shared,
            thread: Some(thread),
        })
    }

    fn push(&self, cmd: Cmd) -> MutexGuard<'_, Inner> {
        let sh = &*self.shared;
        let mut g = sh.lock();
        while g.cmds.len() >= sh.depth {
            g = sh.wait(g);
        }
        if matches!(cmd, Cmd::Present(_)) {
            g.frames = g.frames.saturating_add(1);
        }
        g.cmds.push_back(cmd);
        g.posted = g.posted.saturating_add(1);
        g.max_depth = g.max_depth.max(g.cmds.len());
        sh.cv.notify_all();
        g
    }

    /// Defer `job`: it runs after every command posted before it. It must own what it reads (copy
    /// the caller's bytes in: the caller may reuse its memory as soon as this returns).
    pub fn post(&self, job: impl FnOnce() + Send + 'static) {
        drop(self.push(Cmd::Job(Box::new(job))));
    }

    /// Defer `job` on a copy of `bytes` taken now (the copy class: an Unlock's or
    /// UpdateSurface's data, a DrawPrimitiveUP's vertices), so the caller may overwrite its memory
    /// as soon as this returns and the job still sees what was there (D3D9's Unlock contract).
    pub fn post_copy(&self, bytes: &[u8], job: impl FnOnce(&[u8]) + Send + 'static) {
        let snap = bytes.to_vec();
        self.post(move || job(&snap));
    }

    /// Post a Present, then wait until at most `frames` presents are still queued (DXVK's
    /// maximum frame latency; remote.rs's two buffers), so the poster runs at most that far ahead.
    pub fn present(&self, frames: u32, job: impl FnOnce() + Send + 'static) {
        let sh = &*self.shared;
        let mut g = self.push(Cmd::Present(Box::new(job)));
        while g.frames > frames {
            g = sh.wait(g);
        }
    }

    /// Wait until every command posted so far has run. Returns a posted command's panic since the
    /// last drain, if any.
    pub fn drain(&self) -> Option<String> {
        let sh = &*self.shared;
        let mut g = sh.lock();
        let target = g.posted;
        while g.run < target {
            g = sh.wait(g);
        }
        g.panicked.take()
    }

    /// Run `f` on the render thread after everything posted before it, and wait for its result
    /// (the sync class: anything returning data, or borrowing the caller's state). A panic in `f`
    /// carries on in the caller, as it would have running there.
    pub fn sync<R>(&self, f: impl FnOnce() -> R) -> R {
        if on_render_thread() {
            return f();
        }
        let slot: Arc<Mutex<Option<std::thread::Result<AssertSend<R>>>>> =
            Arc::new(Mutex::new(None));
        let out = slot.clone();
        let f = AssertSend(f);
        let job: Box<dyn FnOnce() + Send + '_> = Box::new(move || {
            let f = f;
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || (f.0)()));
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.map(AssertSend));
        });
        // Safety: the job borrows the caller's frame (f's captures); this function returns only
        // once the job has run (the drain below), so the borrows outlive every use.
        let job: Job = unsafe { std::mem::transmute(job) };
        drop(self.push(Cmd::Job(job)));
        let posted_panic = self.drain();
        if let Some(p) = posted_panic {
            log::error!("d3d9 cs: an earlier deferred command panicked: {p}");
        }
        let r = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        match r {
            Some(Ok(v)) => v.0,
            Some(Err(p)) => std::panic::resume_unwind(p),
            // (drain returned, so the job ran and filled the slot.)
            None => std::panic::resume_unwind(Box::new("d3d9 cs: sync command lost")),
        }
    }

    /// The deepest the queue has been.
    pub fn max_depth(&self) -> usize {
        self.shared.lock().max_depth
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.drain();
        self.shared.lock().stop = true;
        self.shared.cv.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(sh: &Shared) {
    ON_RENDER_THREAD.with(|c| c.set(true));
    loop {
        let cmd = {
            let mut g = sh.lock();
            loop {
                if let Some(c) = g.cmds.pop_front() {
                    // A slot freed: wake a poster blocked at the bound.
                    sh.cv.notify_all();
                    break c;
                }
                if g.stop {
                    return;
                }
                g = sh.wait(g);
            }
        };
        let (job, present) = match cmd {
            Cmd::Job(j) => (j, false),
            Cmd::Present(j) => (j, true),
        };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
        let mut g = sh.lock();
        if let Err(p) = r {
            let text = panic_text(&*p);
            log::error!("d3d9 cs: a deferred command panicked: {text}");
            g.panicked.get_or_insert(text);
        }
        if present {
            g.frames = g.frames.saturating_sub(1);
        }
        g.run = g.run.saturating_add(1);
        sh.cv.notify_all();
    }
}

/// THESEUS_D3D9_CS=1: whether the device's backend runs on the render thread (read once).
pub fn on() -> bool {
    stream().is_some()
}

/// The device's stream, made at the first call when the flag is on.
fn stream() -> Option<&'static Stream> {
    static S: std::sync::OnceLock<Option<Stream>> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        if host::env_var("THESEUS_D3D9_CS").as_deref() != Some("1") {
            return None;
        }
        if cfg!(target_family = "wasm") {
            log::info!(
                "d3d9 cs: THESEUS_D3D9_CS ignored in the browser (WebGL stays on its thread)"
            );
            return None;
        }
        let depth = host::env_var("THESEUS_D3D9_CS_DEPTH")
            .and_then(|v| v.parse().ok())
            .unwrap_or(4096);
        match Stream::new(depth) {
            Ok(s) => {
                log::info!("d3d9 cs: render thread on (queue {depth} commands)");
                Some(s)
            }
            Err(e) => {
                log::error!("d3d9 cs: no render thread ({e}): backend runs on the game thread");
                None
            }
        }
    })
    .as_ref()
}

/// Run `f` where the GL context is current: on the render thread (waiting for it) with the flag,
/// else right here (flag off: the call is exactly today's).
pub fn sync<R>(f: impl FnOnce() -> R) -> R {
    match stream() {
        Some(s) if !on_render_thread() => s.sync(f),
        _ => f(),
    }
}
