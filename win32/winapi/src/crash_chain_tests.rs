//! The crash report's call chain: the words on the guest stack that are both the start of
//! translated code and the address after a call.

use super::write_chain;
use crate::test_util::context;

/// A stack with one return address, 0x1005, among words that aren't.
fn chain_context() -> runtime::Context {
    fn code(_: &mut runtime::Context, pc: u32) -> u32 {
        pc
    }
    let mut ctx = context();
    ctx.funcs = runtime::CodeMap::made(&[(0x1005, code), (0x1006, code)]);
    // `call` (e8 rel32) before 0x1005 and 0x2005; 0x1006 is code, but follows no call.
    for at in [0x1000, 0x2000] {
        ctx.memory.write(at, [0xe8u8, 0, 0, 0, 0]);
    }
    ctx.cpu.regs.esp = 0x8000;
    for (at, v) in (0x8000..).step_by(4).zip([0x2005u32, 0x1005, 0x1006, 4]) {
        ctx.memory.write::<u32>(at, v);
    }
    ctx
}

#[test]
fn chain_lists_known_return_addresses() {
    let mut chain = String::new();
    write_chain(&chain_context(), &mut chain).unwrap();
    assert_eq!(chain, "[\"0x1005\"]");
}

/// The scan stops at the thread's stack base (TEB StackBase at fs:4): a return address above it
/// isn't on this thread's stack.
#[test]
fn chain_ends_at_the_stack_base() {
    let mut ctx = chain_context();
    ctx.cpu.regs.fs_base = 0x9000;
    for (base, want) in [
        (0x8004u32, "[]"),
        (0x8008, "[\"0x1005\"]"),
        (0x7000, "[\"0x1005\"]"),
    ] {
        ctx.memory.write::<u32>(0x9004, base);
        let mut chain = String::new();
        write_chain(&ctx, &mut chain).unwrap();
        assert_eq!(chain, want, "StackBase {base:#x}");
    }
}

/// Registers a broken program left pointing nowhere don't end the report: an fs_base outside the
/// guest memory is no TEB (not even one whose fs:4 wraps to a dword that looks like a stack base),
/// and an esp outside it is no stack.
#[test]
fn chain_ignores_an_fs_base_or_esp_outside_the_memory() {
    let mut ctx = chain_context();
    let limit = ctx.memory.bytes.len() as u32;
    // fs:4 of an fs_base of -4: a stack base that would end the scan before 0x1005.
    ctx.memory.write::<u32>(0, 0x8004);
    let mut chain_of = |fs_base: u32, esp: u32| {
        ctx.cpu.regs.fs_base = fs_base;
        ctx.cpu.regs.esp = esp;
        let mut chain = String::new();
        write_chain(&ctx, &mut chain).unwrap();
        chain
    };
    for fs_base in [limit - 4, limit, 0x8000_0000, 0xffff_fffc, 0xffff_ffff] {
        assert_eq!(chain_of(fs_base, 0x8000), "[\"0x1005\"]", "fs {fs_base:#x}");
    }
    for esp in [limit - 4, limit, 0xffff_fffc, 0xffff_ffff] {
        assert_eq!(chain_of(0, esp), "[]", "esp {esp:#x}");
    }
}

/// Counts the allocations a thread makes while it asks to (`allocations`). `host-heap-stats` has a
/// global allocator of its own (memstat.rs).
#[cfg(not(feature = "host-heap-stats"))]
mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static COUNT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    struct Counting;

    fn note() {
        // A thread that is ending no longer has COUNT.
        let _ = COUNT.try_with(|c| c.set(c.get().map(|n| n.wrapping_add(1))));
    }

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            note();
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            note();
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            note();
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static GLOBAL: Counting = Counting;

    /// How many allocations `f` makes on this thread.
    pub fn allocations(f: impl FnOnce()) -> usize {
        COUNT.set(Some(0));
        f();
        COUNT.replace(None).unwrap()
    }
}

/// The crash report is written in a signal handler, which may have interrupted the allocator: the
/// chain takes nothing from the heap (deusex-web issue 2936). In a process of its own, because the
/// lookup that did allocate (an index of the code map, gone since) did so once per process.
#[cfg(not(any(feature = "host-heap-stats", target_family = "wasm")))]
#[test]
fn writing_the_chain_allocates_nothing() {
    const CHILD: &str = "WINAPI_CHAIN_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "crash::chain_tests::writing_the_chain_allocates_nothing",
                "--exact",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let ctx = chain_context();
    let mut chain = String::with_capacity(64);
    let n = counting::allocations(|| write_chain(&ctx, &mut chain).unwrap());
    assert_eq!((chain.as_str(), n), ("[\"0x1005\"]", 0));
    // The counter sees this thread's allocations.
    let n = counting::allocations(|| drop(std::hint::black_box(Box::new(1u8))));
    assert_eq!(n, 1);
}
