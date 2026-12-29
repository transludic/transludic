//! An allocator that says how much memory a decode holds at most. In a file of its own, because a program
//! can have one only.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use dxbc::{Container, Result, Shader};

/// Counts for each thread by itself, since tests run beside each other. A block that grows counts twice
/// while it is copied: `realloc` is the trait's own, which makes a second one.
struct Counting;

thread_local! {
    static NOW: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: every call goes to the system's allocator unchanged, and the counters allocate nothing.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        NOW.set(NOW.get().wrapping_add(layout.size()));
        PEAK.set(PEAK.get().max(NOW.get()));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        NOW.set(NOW.get().wrapping_sub(layout.size()));
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// What `run` gives, and the most memory it held at any moment.
pub fn measured<T>(run: impl FnOnce() -> T) -> (T, usize) {
    // High enough that freeing older blocks can't bring it below zero.
    const START: usize = 1 << 30;
    NOW.set(START);
    PEAK.set(START);
    let out = run();
    (out, PEAK.get() - START)
}

/// The most memory that decoding held, in bytes for each byte of the input.
#[derive(Default)]
pub struct Most {
    /// Of whole containers.
    whole: f64,
    /// Of the chunks that have a budget, the only ones that can end in `Error::TooMuchData`. The budget is
    /// charged a little more than what is held, 5.0 where this is 3.8: Vecs that grow are charged in advance.
    with_budget: f64,
}

impl Most {
    pub fn decode<'a>(&mut self, data: &'a [u8]) -> Result<Shader<'a>> {
        let (shader, peak) = measured(|| Shader::decode(data));
        self.whole = self.whole.max(peak as f64 / data.len() as f64);
        for chunk in Container::parse_unverified(data)?.chunks {
            if matches!(&chunk.tag, b"RDEF" | b"ISGN" | b"OSGN" | b"OSG5" | b"PCSG") {
                let container = Container {
                    checksum: [0; 16],
                    chunks: vec![chunk],
                    trailing: 0,
                };
                let (_, peak) = measured(|| Shader::from_container(&container).map(drop));
                let ratio = peak as f64 / chunk.data.len() as f64;
                self.with_budget = self.with_budget.max(ratio);
            }
        }
        shader
    }

    /// The crate's documentation has these numbers; the bound is 64.
    pub fn check(&self) {
        let (whole, with_budget) = (self.whole, self.with_budget);
        println!(
            "at most {whole:.1} bytes of memory for each byte of a container, {with_budget:.1} of a chunk with a budget"
        );
        assert!(whole < 16.0 && with_budget < 8.0);
    }
}
