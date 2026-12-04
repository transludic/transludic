//! Coverage builds (tc TC_COVERAGE=1): each translated module has one byte per block, set when
//! the block runs, and registers the array here from its `init` (tc codegen/coverage.rs). The
//! platform layer reads them: winapi writes them to a file natively, and on the web the page
//! reads them straight out of the shared wasm memory.
//!
//! Also the failure the runtime was about to panic over (an unknown address), so the panic
//! hook (winapi crash.rs) can report it with its kind and address rather than parse messages.

use std::cell::Cell;
use std::sync::Mutex;

/// One module's coverage array.
#[derive(Clone, Copy)]
pub struct CoverageModule {
    /// File name, e.g. "Core.dll".
    pub name: &'static str,
    pub base: u32,
    /// Hash of the module's block list (tc), naming the coverage.map that indexes the bytes.
    pub hash: u64,
    /// Translated code stores 1 to byte i when block i runs, without synchronization (every
    /// writer stores the same value, and readers only need to see it eventually).
    pub ptr: *mut u8,
    pub len: usize,
}

// The array is a static of the module crate; see `ptr`.
unsafe impl Send for CoverageModule {}
unsafe impl Sync for CoverageModule {}

impl CoverageModule {
    /// A copy of the bytes as they are now.
    pub fn bytes(&self) -> Vec<u8> {
        (0..self.len)
            .map(|i| unsafe { self.ptr.add(i).read_volatile() })
            .collect()
    }
}

static MODULES: Mutex<Vec<CoverageModule>> = Mutex::new(Vec::new());

/// Called by a coverage build's generated `init` (once per module).
pub fn coverage_register(name: &'static str, base: u32, hash: u64, ptr: *mut u8, len: usize) {
    let mut mods = MODULES.lock().unwrap();
    if !mods.iter().any(|m| m.ptr == ptr) {
        mods.push(CoverageModule {
            name,
            base,
            hash,
            ptr,
            len,
        });
    }
}

/// The registered arrays: empty unless the program is a coverage build.
pub fn coverage_modules() -> Vec<CoverageModule> {
    MODULES.lock().unwrap().clone()
}

thread_local! {
    static PENDING: Cell<Option<(&'static str, u32)>> = const { Cell::new(None) };
}

/// The runtime is about to panic over a failure of this kind at a guest address (e.g.
/// "unknown-addr" and the target): kept for the panic hook (`take_failure`).
#[cold]
pub fn note_failure(kind: &'static str, addr: u32) {
    PENDING.with(|p| p.set(Some((kind, addr))));
}

/// The failure `note_failure` recorded on this thread, if any.
pub fn take_failure() -> Option<(&'static str, u32)> {
    PENDING.with(|p| p.take())
}
