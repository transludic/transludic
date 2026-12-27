//! The WebGPU command stream: the backend records commands into a buffer in wasm memory, and the
//! page runs them (web/webgpu.ts, which numbers the ops as here). Transport and pacing are the
//! GL path's (opengl32/remote.rs): two buffers, the program at most one frame ahead, a buffer
//! past SEND_BYTES sent before its frame ends, `Host::run_gl`/`wait_gl`. Every buffer starts
//! with MAGIC, so the page knows it from a GL one.
//!
//! Natively, `send` runs the buffer at once with native.rs (desktop GL), with no second buffer.
//!
//! Commands are 32-bit words: the op, then its arguments (floats as their bits, objects as handles
//! named here). Bytes go as their length and then the bytes, padded to a word. Objects are made
//! rarely and described in JSON (`create`); the per-draw commands are words.

use std::cell::{Cell, RefCell};
#[cfg(any(test, target_family = "wasm"))]
use std::sync::{Arc, Mutex, Weak, atomic::AtomicU32};

pub const MAGIC: u32 = 0x5547_5057; // "WPGU"

/// A WebGPU object named here (0: none).
pub type H = u32;

#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Op {
    /// (handle, kind, JSON): kinds in `Kind`.
    Create = 1,
    /// (handle): drop the page's object (destroying textures and buffers).
    Destroy = 2,
    /// (buffer, offset, bytes).
    WriteBuffer = 20,
    /// (texture, mip, layer, x, y, width, height, depth, bytes per row, rows per image, bytes).
    WriteTexture = 21,
    /// (buffer): Direct3D's DISCARD: the page gives the buffer fresh storage if the frame drew
    /// from it (its contents are undefined).
    Discard = 22,
    /// (width, height, 4 color views, depth view): the targets of the next draws (a pass begins
    /// at the next draw or clear).
    Targets = 30,
    /// (flags 1 color 2 depth 4 stencil, r, g, b, a, z, stencil, x, y, w, h; w = 0: all of it).
    Clear = 31,
    SetPipeline = 32,
    /// (index, bind group).
    SetBindGroup = 33,
    /// (slot, buffer, offset).
    SetVertexBuffer = 34,
    /// (buffer, 0 uint16 / 1 uint32, offset).
    SetIndexBuffer = 35,
    /// (vertices, instances, first vertex, first instance).
    Draw = 36,
    /// (indices, instances, first index, base vertex, first instance).
    DrawIndexed = 37,
    /// (x, y, w, h, min z, max z) as floats.
    Viewport = 38,
    /// (x, y, w, h).
    Scissor = 39,
    StencilRef = 40,
    /// (r, g, b, a) floats.
    BlendConstant = 41,
    /// (source view, destination view, source rect x0 y0 x1 y1, destination rect x0 y0 x1 y1,
    /// linear): a scaled copy (StretchRect) as a draw; same-size copies use CopyTexture.
    Blit = 50,
    /// (source texture, mip, layer, x, y, destination texture, mip, layer, x, y, w, h).
    CopyTexture = 51,
    /// (texture, mip, layer, width, height, bytes per texel, wasm address): read a level back
    /// (the worker waits for it; rows tightly packed).
    ReadTexture = 52,
    /// (view, width, height): show the frame drawn into this view, and submit.
    Present = 60,
    /// (width, height, scale): size the canvas.
    Canvas = 61,
    /// Submit what is recorded (end the pass).
    Submit = 62,
}

/// What a Create makes.
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Kind {
    Shader = 1,
    BindGroupLayout = 2,
    PipelineLayout = 3,
    Pipeline = 4,
    Texture = 5,
    View = 6,
    Sampler = 7,
    BindGroup = 8,
    Buffer = 9,
}

const SEND_BYTES: usize = 4 << 20;

// The page holds pointers to two buffers and their completion flags. Each recorder
// owns a stable pair: one context's completion must never free another's buffer.
#[cfg(any(test, target_family = "wasm"))]
static RECORDERS: Mutex<Vec<Weak<[AtomicU32; 2]>>> = Mutex::new(Vec::new());

#[cfg(any(test, target_family = "wasm"))]
pub(crate) struct PageBuffers(pub(crate) Arc<[AtomicU32; 2]>);

#[cfg(any(test, target_family = "wasm"))]
impl PageBuffers {
    pub(crate) fn new() -> Self {
        let flags = Arc::new([const { AtomicU32::new(0) }; 2]);
        let mut all = RECORDERS.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|w| w.strong_count() != 0);
        all.push(Arc::downgrade(&flags));
        Self(flags)
    }

    pub(crate) fn flag(&self, slot: bool) -> &AtomicU32 {
        let [first, second] = self.0.as_ref();
        if slot { second } else { first }
    }
}

#[cfg(target_family = "wasm")]
impl Drop for PageBuffers {
    fn drop(&mut self) {
        // Runs before the recorder's Vecs are freed. Keep both the flags and the
        // command bytes alive until the page has finished reading them.
        for b in self.0.iter() {
            host::host().wait_gl(b);
        }
    }
}

/// Before taking device locks at Present, wait for the page outside winapi. Take
/// strong references before handing over: a device can go away during the wait.
pub fn wait_idle() {
    #[cfg(target_family = "wasm")]
    {
        let pending: Vec<_> = RECORDERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|flags| {
                flags
                    .iter()
                    .any(|b| b.load(std::sync::atomic::Ordering::Acquire) != 0)
            })
            .collect();
        if !pending.is_empty() {
            crate::gil::blocking(|| {
                for flags in pending {
                    for b in flags.iter() {
                        host::host().wait_gl(b);
                    }
                }
            });
        }
    }
}

pub struct Rec {
    #[cfg(any(test, target_family = "wasm"))]
    busy: PageBuffers,
    cmds: RefCell<Vec<u32>>,
    sent: RefCell<Vec<u32>>,
    slot: Cell<bool>,
    handles: Cell<u32>,
    /// Commands and draws recorded since the last report (THESEUS_D3D9_STATS).
    pub words: Cell<u64>,
    /// Natively: the destinations of the ReadTextures recorded (read_ptr).
    reads: RefCell<Vec<usize>>,
}

impl Rec {
    pub fn new() -> Self {
        Rec {
            #[cfg(any(test, target_family = "wasm"))]
            busy: PageBuffers::new(),
            cmds: RefCell::new(vec![MAGIC]),
            sent: RefCell::new(Vec::new()),
            slot: Cell::new(false),
            handles: Cell::new(0),
            words: Cell::new(0),
            reads: RefCell::new(Vec::new()),
        }
    }

    /// The word a ReadTexture names its destination with: the wasm address in the browser;
    /// natively (64-bit pointers) an index into this buffer's list of destinations.
    pub fn read_ptr(&self, p: *mut u8) -> u32 {
        #[cfg(target_family = "wasm")]
        return p as u32;
        #[cfg(not(target_family = "wasm"))]
        {
            let mut r = self.reads.borrow_mut();
            r.push(p as usize);
            (r.len() - 1) as u32
        }
    }

    pub fn handle(&self) -> H {
        let h = self.handles.get() + 1;
        self.handles.set(h);
        h
    }

    pub fn call(&self, op: Op, args: &[u32]) {
        let mut c = self.cmds.borrow_mut();
        c.push(op as u32);
        c.extend_from_slice(args);
    }

    /// A command with bytes after its arguments.
    pub fn call_bytes(&self, op: Op, args: &[u32], bytes: &[u8]) {
        let size = {
            let mut c = self.cmds.borrow_mut();
            c.push(op as u32);
            c.extend_from_slice(args);
            c.push(bytes.len() as u32);
            let at = c.len();
            c.resize(at + bytes.len().div_ceil(4), 0);
            // Safety: the words just added hold at least bytes.len() bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    c.as_mut_ptr().add(at) as *mut u8,
                    bytes.len(),
                );
            }
            c.len() * 4
        };
        if size >= SEND_BYTES {
            self.send(false);
        }
    }

    /// Make an object described by `json`.
    pub fn create(&self, kind: Kind, json: &str) -> H {
        let h = self.handle();
        self.call_bytes(Op::Create, &[h, kind as u32], json.as_bytes());
        h
    }

    /// Hand what is recorded to the page (`frame`: it ends a frame), and go on in the other
    /// buffer once the page is done with that one.
    pub fn send(&self, frame: bool) {
        let slot = self.slot.get();
        {
            let c = self.cmds.borrow();
            if c.len() <= 1 && !frame {
                return;
            }
            self.words.set(self.words.get() + c.len() as u64);
            #[cfg(target_family = "wasm")]
            host::host().run_gl(&c, self.busy.flag(slot), frame);
            // Natively the commands run here, now (webgpu/native.rs).
            #[cfg(not(target_family = "wasm"))]
            super::native::run(&c, &self.reads.borrow());
        }
        self.reads.borrow_mut().clear();
        #[cfg(target_family = "wasm")]
        host::host().wait_gl(self.busy.flag(!slot));
        self.slot.set(!slot);
        self.sent.swap(&self.cmds);
        let mut c = self.cmds.borrow_mut();
        c.clear();
        c.push(MAGIC);
    }

    /// Send what is recorded and wait until the page has run it (read-backs).
    pub fn sync(&self) {
        let slot = self.slot.get();
        self.send(false);
        #[cfg(target_family = "wasm")]
        host::host().wait_gl(self.busy.flag(slot));
        let _ = slot;
    }

    #[cfg(test)]
    pub fn recorded(&self) -> Vec<u32> {
        self.cmds.borrow().clone()
    }
}

/// JSON string escaping for labels and shader text.
pub fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[cfg(test)]
#[path = "gil_recorder_tests.rs"]
mod gil_recorder_tests;
