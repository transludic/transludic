//! What a small damaged chunk can make the decoder allocate. The crate says that memory stays proportional
//! to the input; on wasm32 an allocation that fails ends the whole program.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use dxbc::{Chunk, Container, Shader};

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to the system's allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(now, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// 1000 constant buffers that all name the same table of 1000 variables. An error is as good as a shader
/// here; only the memory counts. The limit of 100 times the chunk's size is the review's own: such a chunk
/// under 1 MB still asks for less than 100 MB.
#[test]
fn constant_buffers_sharing_their_variables() {
    const N: u32 = 1000;
    let (buffers, variables) = (28, 28 + 24 * N);
    let ty = variables + 24 * N;
    let empty = ty + 16;
    let mut words = vec![N, buffers, 0, 0, 0xfffe_0400, 0, empty];
    for _ in 0..N {
        words.extend([empty, N, variables, 16, 0, 0]);
    }
    for _ in 0..N {
        words.extend([empty, 0, 4, 2, ty, 0]);
    }
    // float, and a zero byte for the names.
    words.extend([0x0003_0000, 0x0001_0001, 0, 0, 0]);
    let data: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let chunk = Chunk {
        tag: *b"RDEF",
        offset: 0,
        data: &data,
    };
    let container = Container {
        checksum: [0; 16],
        chunks: vec![chunk],
        trailing: 0,
    };
    let before = NOW.load(Relaxed);
    PEAK.store(before, Relaxed);
    let decoded = Shader::from_container(&container);
    let peak = PEAK.load(Relaxed) - before;
    drop(decoded);
    assert!(
        peak <= 100 * data.len(),
        "{peak} bytes for a chunk of {}: {} times as much",
        data.len(),
        peak / data.len()
    );
}
