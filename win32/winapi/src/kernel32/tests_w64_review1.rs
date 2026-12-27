//! WriteProcessMemory's refusals, UnregisterWaitEx's last error, and what 64-bit callers give
//! WriteProcessMemory, ReadProcessMemory, NtQueueApcThread, _beginthread and the C runtime's
//! block of inherited descriptors (ticket 3574).
//!
//! Expected values: w64_review1_wine_probe.txt. The read-only destination (ERROR_NOACCESS, the
//! count untouched) and the executable one (written) are also in Wine's test
//! dlls/kernel32/tests/virtual.c ("test readonly buffers"), which passes on Windows.

// (The parameters' types may still change to the pointer's width.)
#![allow(clippy::useless_conversion)]

use super::*;
use crate::test_util::in_own_process;
use crate::{HANDLE, Ptr, Uptr};
use runtime::Context;

const SRC: u32 = 0x3000;
const DST: u32 = 0x3020;
const COUNT: u32 = 0x3040;
/// GetCurrentProcess().
const SELF: u32 = u32::MAX;
/// *lpNumberOfBytesWritten before a call.
const UNTOUCHED: u32 = 0xcccc_cccc;
const TEXT: u32 = 0x6463_6261;

/// A process with the low 64 KB and a process heap mapped, and TEXT at SRC.
fn process() -> Context {
    const SIZE: usize = 0x800_0000;
    let mut ctx = crate::test_util::context_with(SIZE);
    crate::kernel32::init_state(0x40_0000, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(SIZE);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
    ctx.memory.write::<u32>(SRC, TEXT);
    ctx
}

fn new_event(ctx: &mut Context, signalled: bool) -> HANDLE {
    let h = CreateEventA(ctx, Ptr::new(0), true, signalled, Ptr::new(0));
    assert!(!h.is_null());
    h
}

/// WriteProcessMemory of 4 bytes from `src`: (returned, last error of a failure, count, whether
/// `dst` holds them after it).
fn write(ctx: &mut Context, process: u32, dst: u32, src: u32) -> (bool, u32, u32, bool) {
    ctx.memory.write::<u32>(COUNT, UNTOUCHED);
    if dst != 0 {
        ctx.memory.write::<u32>(dst, 0);
    }
    set_last_error(0xdead_beef);
    let ok = WriteProcessMemory(ctx, process.into(), dst.into(), src.into(), Uptr(4), COUNT);
    let error = if ok { 0 } else { last_error() };
    let written = dst != 0 && ctx.memory.read::<u32>(dst) == TEXT;
    (ok, error, ctx.memory.read::<u32>(COUNT), written)
}

/// A handle that is no process: nothing is written.
#[test]
fn write_process_memory_needs_a_process() {
    in_own_process(
        concat!(module_path!(), "::write_process_memory_needs_a_process"),
        || {
            let mut ctx = process();
            let event = new_event(&mut ctx, false).to_raw();
            let mut wrong = Vec::new();
            for (what, h, want) in [
                ("self", SELF, (true, 0, 4, true)),
                ("NULL handle", 0, (false, 6, UNTOUCHED, false)),
                ("event handle", event, (false, 6, UNTOUCHED, false)),
                ("bogus handle", 0xdead0, (false, 6, UNTOUCHED, false)),
            ] {
                let got = write(&mut ctx, h, DST, SRC);
                if got != want {
                    wrong.push(format!("{what}: {got:x?}, recorded {want:x?}"));
                }
            }
            assert!(wrong.is_empty(), "{wrong:#?}");
        },
    );
}

/// The destination's protection counts: a read-only or no-access page is refused, an executable
/// one is written though it isn't writable.
#[test]
fn write_process_memory_honours_protection() {
    in_own_process(
        concat!(module_path!(), "::write_process_memory_honours_protection"),
        || {
            let mut ctx = process();
            let page = VirtualAlloc(&mut ctx, Ptr::new(0), 0x1000, 0x3000, 0x04);
            let reserved = VirtualAlloc(&mut ctx, Ptr::new(0), 0x1000, 0x2000, 0x04);
            assert!(page != 0 && reserved != 0);
            let refused = (false, 998, UNTOUCHED, false);
            let done = (true, 0, 4, true);
            let mut wrong = Vec::new();
            for (what, protection, want) in [
                ("PAGE_READWRITE", 0x04, done),
                ("PAGE_READONLY", 0x02, refused),
                ("PAGE_NOACCESS", 0x01, refused),
                ("PAGE_EXECUTE", 0x10, done),
                ("PAGE_EXECUTE_READ", 0x20, done),
                ("PAGE_EXECUTE_READWRITE", 0x40, done),
            ] {
                assert!(VirtualProtect(&mut ctx, page, 0x1000, protection, 0x3050));
                let got = write(&mut ctx, SELF, page, SRC);
                if got != want {
                    wrong.push(format!("to {what}: {got:x?}, recorded {want:x?}"));
                }
            }
            let got = write(&mut ctx, SELF, reserved, SRC);
            if got != refused {
                wrong.push(format!("to reserved: {got:x?}, recorded {refused:x?}"));
            }
            assert!(VirtualProtect(&mut ctx, page, 0x1000, 0x01, 0x3050));
            let got = write(&mut ctx, SELF, DST, page);
            let want = (false, 299, 0, false);
            if got != want {
                wrong.push(format!("from PAGE_NOACCESS: {got:x?}, recorded {want:x?}"));
            }
            assert!(wrong.is_empty(), "{wrong:#?}");
        },
    );
}

/// A bad destination is ERROR_NOACCESS with the count untouched, a bad source ERROR_PARTIAL_COPY
/// with a count of 0.
#[test]
fn write_process_memory_errors() {
    in_own_process(
        concat!(module_path!(), "::write_process_memory_errors"),
        || {
            let mut ctx = process();
            assert_eq!(
                write(&mut ctx, SELF, DST, 0),
                (false, 299, 0, false),
                "NULL source"
            );
            assert_eq!(
                write(&mut ctx, SELF, 0, SRC),
                (false, 998, UNTOUCHED, false),
                "NULL destination"
            );
        },
    );
}

static STARTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static RETURNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Each wait thread's callback: signals STARTED, sleeps, sets RETURNED.
fn slow_callback() {
    use std::sync::atomic::Ordering::SeqCst;
    crate::test_util::ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, _args| {
            SetEvent(ctx, HANDLE::from_raw(STARTED.load(SeqCst)));
            Sleep(ctx, 50);
            RETURNED.store(true, SeqCst);
        }))
    });
}

/// UnregisterWaitEx(INVALID_HANDLE_VALUE) that waited for the callback succeeds: the last error
/// stays what it was.
#[test]
fn unregister_wait_ex_success_keeps_the_last_error() {
    in_own_process(
        concat!(
            module_path!(),
            "::unregister_wait_ex_success_keeps_the_last_error"
        ),
        || {
            use std::sync::atomic::Ordering::SeqCst;
            let mut ctx = process();
            *super::waitreg::TEST_HOOK.lock().unwrap() = Some(slow_callback);
            let started = new_event(&mut ctx, false);
            STARTED.store(started.to_raw(), SeqCst);
            let go = new_event(&mut ctx, true);
            let wait = RegisterWaitForSingleObjectEx(
                &mut ctx,
                go,
                crate::test_util::CALLBACK_2,
                Uptr(0),
                u32::MAX,
                8,
            );
            assert!(!wait.is_null());
            assert_eq!(WaitForSingleObject(&mut ctx, started, u32::MAX), 0);
            set_last_error(0xdead_beef);
            assert!(UnregisterWaitEx(&mut ctx, wait.to_raw(), u32::MAX));
            let error = last_error();
            assert!(RETURNED.load(SeqCst));
            assert_eq!(error, 0xdead_beef, "last error {error:#x}");
        },
    );
}

#[cfg(feature = "x64")]
mod x64 {
    use super::*;
    use crate::test_util::{CALLBACK_64, SEEN_64, call_win64};

    const BIG: u64 = 0x1122_3344_5566_7788;
    /// Added to an address: nothing is mapped there.
    const ABOVE: u64 = 0x35_0000_0000;
    const POISON: u64 = 0xcccc_cccc_cccc_cccc;

    /// An address above 4 GB isn't the block its low half names.
    #[test]
    fn process_memory_addresses_are_64_bit() {
        in_own_process(
            concat!(module_path!(), "::process_memory_addresses_are_64_bit"),
            || {
                let mut ctx = process();
                type Wrapper = fn(&mut Context) -> runtime::Cont;
                let (src, dst) = (u64::from(SRC), u64::from(DST));
                let mut wrong = Vec::new();
                for (what, f, base, buffer, error, count) in [
                    (
                        "WriteProcessMemory to it",
                        WriteProcessMemory_win64 as Wrapper,
                        dst + ABOVE,
                        src,
                        998,
                        POISON,
                    ),
                    (
                        "WriteProcessMemory from it",
                        WriteProcessMemory_win64 as Wrapper,
                        dst,
                        src + ABOVE,
                        299,
                        0,
                    ),
                    (
                        "ReadProcessMemory from it",
                        ReadProcessMemory_win64 as Wrapper,
                        src + ABOVE,
                        dst,
                        299,
                        0,
                    ),
                ] {
                    ctx.memory.write::<u32>(DST, 0);
                    ctx.memory.write::<u64>(COUNT, POISON);
                    set_last_error(0xdead_beef);
                    let args = [u64::MAX, base, buffer, 4, COUNT.into()];
                    let ok = call_win64(&mut ctx, f, &args);
                    let got = (
                        ok,
                        last_error(),
                        ctx.memory.read::<u64>(COUNT),
                        ctx.memory.read::<u32>(DST),
                    );
                    let want = (0, error, count, 0);
                    if got != want {
                        wrong.push(format!("{what}: {got:x?}, recorded {want:x?}"));
                    }
                }
                assert!(wrong.is_empty(), "{wrong:#?}");
            },
        );
    }

    #[test]
    fn nt_queue_apc_thread_arguments() {
        in_own_process(
            concat!(module_path!(), "::nt_queue_apc_thread_arguments"),
            || {
                let mut ctx = process();
                let args = [u64::MAX - 1, u64::from(CALLBACK_64), BIG, BIG + 1, BIG + 2];
                let status = call_win64(&mut ctx, crate::ntdll::NtQueueApcThread_win64, &args);
                assert_eq!(status as u32, 0);
                assert_eq!(SleepEx(&mut ctx, 0, true), 0xc0);
                let seen = [0, 8, 16].map(|at| ctx.memory.read::<u64>(SEEN_64 + at));
                assert_eq!(seen, [BIG, BIG + 1, BIG + 2], "{seen:x?}");
            },
        );
    }

    /// The routine (it returns 1) has no exit code to give.
    #[test]
    fn beginthread_exit_code_is_zero() {
        in_own_process(
            concat!(module_path!(), "::beginthread_exit_code_is_zero"),
            || {
                let mut ctx = process();
                let args = [u64::from(CALLBACK_64), 0, 0];
                let h = call_win64(&mut ctx, crate::msvcrt::_beginthread_win64, &args) as u32;
                assert_ne!(h, u32::MAX);
                // Kept open past the thread's end, which closes its own handle.
                let to = 0x3050;
                assert!(DuplicateHandle(&mut ctx, SELF, h, SELF, to, 0, false, 2));
                let h = HANDLE::from_raw(ctx.memory.read::<u32>(to));
                assert_eq!(WaitForSingleObject(&mut ctx, h, 5000), 0);
                assert!(GetExitCodeThread(&mut ctx, h, Ptr::new(0x3060)));
                assert_eq!(ctx.memory.read::<u32>(0x3060), 0, "the exit code");
            },
        );
    }

    /// The handles in the block a 64-bit parent's C runtime builds are 8 bytes each: none of
    /// them comes to name an object of the child.
    #[test]
    fn inherited_handles_of_a_64_bit_block() {
        in_own_process(
            concat!(module_path!(), "::inherited_handles_of_a_64_bit_block"),
            || {
                let mut ctx = process();
                ctx.cpu.long_mode = true;
                let first = new_event(&mut ctx, false).to_raw();
                let named = [first + 8, first + 16, first + 24];
                let mut block = 3u32.to_le_bytes().to_vec();
                block.extend([0x09u8; 3]);
                block.extend(named.iter().flat_map(|&h| u64::from(h).to_le_bytes()));
                assert_eq!(block.len(), 4 + 3 * 9);
                let (cb, at) = super::super::startinfo_block::adopt(&mut ctx, &block);
                assert_eq!(usize::from(cb), block.len());
                assert_ne!(at, 0);
                let own: Vec<u32> = (0..12)
                    .map(|_| new_event(&mut ctx, false).to_raw())
                    .collect();
                assert!(own.iter().any(|&h| h > first + 24), "{own:x?}");
                let stray: Vec<_> = named.iter().filter(|h| own.contains(h)).collect();
                assert!(
                    stray.is_empty(),
                    "given out again: {stray:x?} of {named:x?}"
                );
            },
        );
    }
}
