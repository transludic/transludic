//! Values a program hands in to get back unchanged (ULONG_PTR, PVOID, a HANDLE stored for it):
//! all 8 bytes in a 64-bit program, 4 in a 32-bit one. Microsoft's "Windows Data Types"
//! (learn.microsoft.com/windows/win32/winprog/windows-data-types): a pointer, ULONG_PTR and
//! HANDLE are the pointer's width; DWORD and BOOL stay 32 bits.

use super::*;
use crate::test_util::{context, in_own_process, push_call};
use crate::{HANDLE, Ptr, Uptr};
use runtime::Context;

/// A variable as the program left it before the call.
const POISON: u64 = 0xcccc_cccc_cccc_cccc;

/// The slot `index` of the 32-bit TEB at `teb`.
fn slot32(teb: u32, index: u32) -> u32 {
    teb + std::mem::offset_of!(TEB, TlsSlots) as u32 + 4 * index
}

/// A 32-bit program's TlsSetValue and TlsGetValue: 4 bytes of the slot, the next 4 untouched.
#[test]
fn tls_32() {
    const TEB_AT: u32 = 0x3000;
    let mut ctx = context();
    ctx.cpu.regs.fs_base = TEB_AT;
    ctx.memory.write::<u64>(slot32(TEB_AT, 5), POISON);
    push_call(&mut ctx, &[5, 0x8765_4321]);
    TlsSetValue_stdcall(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax, 1);
    assert_eq!(
        ctx.memory.read::<u64>(slot32(TEB_AT, 5)),
        0xcccc_cccc_8765_4321
    );
    push_call(&mut ctx, &[5]);
    TlsGetValue_stdcall(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax, 0x8765_4321);
}

/// A 32-bit completion port: key and OVERLAPPED pointer are 4 bytes each.
#[test]
fn completion_port_32() {
    in_own_process(concat!(module_path!(), "::completion_port_32"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0x40_0000, 0..0);
        let invalid = HANDLE::from_raw(u32::MAX);
        let port = CreateIoCompletionPort(&mut ctx, invalid, HANDLE::null(), Uptr(0), 0);
        assert!(PostQueuedCompletionStatus(
            &mut ctx,
            port,
            5,
            Uptr(0x8765_4321),
            Uptr(0x6000)
        ));
        for at in [0x2000, 0x2008, 0x2010] {
            ctx.memory.write::<u64>(at, POISON);
        }
        assert!(GetQueuedCompletionStatus(
            &mut ctx,
            port,
            Ptr::new(0x2000),
            Ptr::new(0x2008),
            Ptr::new(0x2010),
            0
        ));
        assert_eq!(ctx.memory.read::<u64>(0x2000), 0xcccc_cccc_0000_0005);
        assert_eq!(ctx.memory.read::<u64>(0x2008), 0xcccc_cccc_8765_4321);
        assert_eq!(ctx.memory.read::<u64>(0x2010), 0xcccc_cccc_0000_6000);
    });
}

/// A 32-bit INIT_ONCE and context are 4 bytes each.
#[test]
fn init_once_32() {
    let mut ctx = context();
    let (once, pending, out) = (0x2000, 0x2010, 0x2020);
    ctx.memory.write::<u64>(once, POISON);
    InitOnceInitialize(&mut ctx, once);
    assert_eq!(ctx.memory.read::<u64>(once), 0xcccc_cccc_0000_0000);
    assert!(InitOnceBeginInitialize(&mut ctx, once, 0, pending, 0));
    assert!(InitOnceComplete(&mut ctx, once, 0, Uptr(0x8765_4320)));
    assert_eq!(ctx.memory.read::<u64>(once), 0xcccc_cccc_8765_4322);
    ctx.memory.write::<u64>(out, POISON);
    assert!(InitOnceBeginInitialize(&mut ctx, once, 1, pending, out));
    assert_eq!(ctx.memory.read::<u64>(out), 0xcccc_cccc_8765_4320);
}

/// A process with room for threads: the low 64 KB taken, a process heap, `size` bytes in all.
fn process() -> Context {
    const SIZE: usize = 0x200_0000;
    let mut ctx = crate::test_util::context_with(SIZE);
    crate::kernel32::init_state(0x40_0000, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(SIZE);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
    ctx.memory.write::<u64>(0x2000, POISON);
    ctx
}

/// A 32-bit RegisterWaitForSingleObject stores a 4-byte handle.
#[test]
fn register_wait_32() {
    in_own_process(concat!(module_path!(), "::register_wait_32"), || {
        let mut ctx = process();
        let event = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
        assert!(RegisterWaitForSingleObject(
            &mut ctx,
            Ptr::new(0x2000),
            event,
            crate::test_util::CALLBACK_2,
            Uptr(7),
            u32::MAX,
            8
        ));
        let stored = ctx.memory.read::<u64>(0x2000);
        assert_eq!(stored >> 32, 0xcccc_cccc);
        assert!(UnregisterWait(&mut ctx, stored as u32));
    });
}

#[cfg(feature = "x64")]
mod x64 {
    use super::*;
    use crate::HANDLE;
    use crate::test_util::{CALLBACK_64, ON_CALLBACK, SEEN_64, call_win64};

    /// A value whose upper half matters.
    const BIG: u64 = 0x1122_3344_5566_7788;
    const TEB64: u32 = 0x3000;

    /// The slot `index` of the TEB64 at `teb` (Wine's include/winternl.h:566, TlsSlots at
    /// 0x1480 in a 64-bit TEB).
    fn slot(teb: u32, index: u32) -> u32 {
        teb + 0x1480 + 8 * index
    }

    /// Until the program's callback has been given `value` as its argument `n` (another
    /// thread runs it).
    fn wait_for_argument(ctx: &mut Context, n: u32, value: u64) {
        for _ in 0..500 {
            if ctx.memory.read::<u64>(SEEN_64 + 8 * n) == value {
                return;
            }
            SleepEx(ctx, 10, false);
        }
        assert_eq!(ctx.memory.read::<u64>(SEEN_64 + 8 * n), value);
    }

    #[test]
    fn tls_slots_hold_eight_bytes() {
        let mut ctx = context();
        ctx.cpu64.regs.gs_base = TEB64.into();
        for i in 4..7 {
            ctx.memory.write::<u64>(slot(TEB64, i), POISON);
        }
        assert_eq!(call_win64(&mut ctx, TlsSetValue_win64, &[5, BIG]), 1);
        assert_eq!(ctx.memory.read::<u64>(slot(TEB64, 4)), POISON);
        assert_eq!(ctx.memory.read::<u64>(slot(TEB64, 5)), BIG);
        assert_eq!(ctx.memory.read::<u64>(slot(TEB64, 6)), POISON);
        assert_eq!(call_win64(&mut ctx, TlsGetValue_win64, &[5]), BIG);
        // A small value clears the upper half.
        assert_eq!(call_win64(&mut ctx, TlsSetValue_win64, &[5, 9]), 1);
        assert_eq!(ctx.memory.read::<u64>(slot(TEB64, 5)), 9);
    }

    /// TlsFree zeroes all 8 bytes in every thread, and a new thread's TEB64 starts with empty
    /// slots, whatever its memory held.
    #[test]
    fn tls_free_clears_every_thread() {
        in_own_process(
            concat!(module_path!(), "::tls_free_clears_every_thread"),
            || {
                let mut ctx = process();
                // Old bytes wherever a TEB can be mapped (below and above the heap).
                for (at, len) in [(0x1_0000, 0x1f_0000), (0x24_0000, 0x1dc_0000)] {
                    assert!(crate::guest::fill(&mut ctx.memory, at, len, 0xcc));
                }
                ctx.cpu.long_mode = true;
                let index = call_win64(&mut ctx, TlsAlloc_win64, &[]) as u32;
                let mut tebs = Vec::new();
                for _ in 0..2 {
                    crate::kernel32::lock().init_thread(&mut ctx, 0x2000);
                    let teb = ctx.cpu64.regs.gs_base as u32;
                    assert_eq!(ctx.memory.read::<u64>(slot(teb, index)), 0);
                    let args = [index.into(), BIG];
                    assert_eq!(call_win64(&mut ctx, TlsSetValue_win64, &args), 1);
                    ctx.memory.write::<u64>(slot(teb, index + 1), BIG);
                    tebs.push(teb);
                }
                assert_eq!(call_win64(&mut ctx, TlsFree_win64, &[index.into()]), 1);
                for teb in tebs {
                    assert_eq!(ctx.memory.read::<u64>(slot(teb, index)), 0);
                    assert_eq!(ctx.memory.read::<u64>(slot(teb, index + 1)), BIG);
                }
            },
        );
    }

    #[test]
    fn fls_values_and_callback() {
        in_own_process(concat!(module_path!(), "::fls_values_and_callback"), || {
            let mut ctx = context();
            let callback = u64::from(CALLBACK_64);
            let index = call_win64(&mut ctx, FlsAlloc_win64, &[callback]);
            assert_eq!(call_win64(&mut ctx, FlsSetValue_win64, &[index, BIG]), 1);
            assert_eq!(call_win64(&mut ctx, FlsGetValue_win64, &[index]), BIG);
            assert_eq!(call_win64(&mut ctx, FlsFree_win64, &[index]), 1);
            assert_eq!(ctx.memory.read::<u64>(SEEN_64), BIG);
        });
    }

    /// CreateThread's, _beginthreadex's and _beginthread's parameter reaches the thread's
    /// start whole; the thread id stays a DWORD.
    #[test]
    fn thread_parameters() {
        in_own_process(concat!(module_path!(), "::thread_parameters"), || {
            let mut ctx = process();
            let start = u64::from(CALLBACK_64);
            let args = [0, 0, start, BIG, 0, 0x2000];
            let h = call_win64(&mut ctx, CreateThread_win64, &args);
            assert_ne!(h, 0);
            assert_eq!(ctx.memory.read::<u64>(0x2000) >> 32, 0xcccc_cccc);
            let h = HANDLE::from_raw(h as u32);
            assert_eq!(WaitForSingleObject(&mut ctx, h, 5000), 0);
            assert_eq!(ctx.memory.read::<u64>(SEEN_64), BIG, "CreateThread");

            let args = [0, 0, start, BIG + 1, 0, 0];
            let h = call_win64(&mut ctx, crate::msvcrt::_beginthreadex_win64, &args);
            assert_ne!(h, 0);
            let h = HANDLE::from_raw(h as u32);
            assert_eq!(WaitForSingleObject(&mut ctx, h, 5000), 0);
            assert_eq!(ctx.memory.read::<u64>(SEEN_64), BIG + 1, "_beginthreadex");

            let args = [start, 0, BIG + 2];
            let h = call_win64(&mut ctx, crate::msvcrt::_beginthread_win64, &args);
            assert_ne!(h as u32, u32::MAX);
            wait_for_argument(&mut ctx, 0, BIG + 2);
        });
    }

    #[test]
    fn apc_data() {
        in_own_process(concat!(module_path!(), "::apc_data"), || {
            let mut ctx = context();
            crate::kernel32::init_state(0x40_0000, 0..0);
            // GetCurrentThread()'s pseudo-handle, (HANDLE)-2.
            let args = [u64::from(CALLBACK_64), u64::MAX - 1, BIG];
            assert_eq!(call_win64(&mut ctx, QueueUserAPC_win64, &args), 1);
            assert_eq!(SleepEx(&mut ctx, 0, true), WAIT_IO_COMPLETION);
            assert_eq!(ctx.memory.read::<u64>(SEEN_64), BIG);
        });
    }

    /// The completion key (ULONG_PTR) and the OVERLAPPED address, from a posted packet and
    /// from a file's association; *lpNumberOfBytesTransferred is a DWORD.
    #[test]
    fn completion_port() {
        in_own_process(concat!(module_path!(), "::completion_port"), || {
            let mut ctx = context();
            crate::kernel32::init_state(0x40_0000, 0..0);
            let (bytes, key, ov) = (0x2000u32, 0x2008u32, 0x2010u32);
            let outputs = |port: u64| [port, bytes.into(), key.into(), ov.into(), 0];
            let poison = |ctx: &mut Context| {
                for at in [bytes, key, ov] {
                    ctx.memory.write::<u64>(at, POISON);
                }
            };
            let new = [u64::MAX, 0, 0, 0];
            let port = call_win64(&mut ctx, CreateIoCompletionPort_win64, &new);
            assert_ne!(port, 0);
            let overlapped = 0x9988_7766_5544_3322;
            let post = [port, 5, BIG, overlapped];
            assert_eq!(
                call_win64(&mut ctx, PostQueuedCompletionStatus_win64, &post),
                1
            );
            poison(&mut ctx);
            let get = GetQueuedCompletionStatus_win64;
            assert_eq!(call_win64(&mut ctx, get, &outputs(port)), 1);
            assert_eq!(ctx.memory.read::<u64>(bytes), 0xcccc_cccc_0000_0005);
            assert_eq!(ctx.memory.read::<u64>(key), BIG);
            assert_eq!(ctx.memory.read::<u64>(ov), overlapped);
            // Nothing queued: *lpOverlapped is a NULL pointer, the key left alone.
            poison(&mut ctx);
            assert_eq!(call_win64(&mut ctx, get, &outputs(port)), 0);
            assert_eq!(ctx.memory.read::<u64>(ov), 0);
            assert_eq!(ctx.memory.read::<u64>(key), POISON);

            // A file's key, given with its packets.
            let dir = super::super::test_tmpdir::fresh_dir("winapi-w64-values");
            let file = super::super::file::create_file(
                "w64_values.dat",
                0xc000_0000, // GENERIC_READ | GENERIC_WRITE
                CreationDisposition::CREATE_ALWAYS,
                0x4000_0080, // FILE_FLAG_OVERLAPPED
                None,
            );
            let associate = [u64::from(file.to_raw()), port, BIG, 0];
            assert_eq!(
                call_win64(&mut ctx, CreateIoCompletionPort_win64, &associate),
                port
            );
            super::super::iocp::completed(&mut ctx, file.to_raw(), 0x2100, 0, 3);
            poison(&mut ctx);
            assert_eq!(call_win64(&mut ctx, get, &outputs(port)), 1);
            assert_eq!(ctx.memory.read::<u64>(key), BIG);
            assert_eq!(ctx.memory.read::<u64>(ov), 0x2100);
            CloseHandle(&mut ctx, file);
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    /// INIT_ONCE is one pointer: 8 bytes, the context with the state in its low bits
    /// (Microsoft's "InitOnceComplete function (synchapi.h)": the context's low
    /// INIT_ONCE_CTX_RESERVED_BITS are zero).
    #[test]
    fn init_once() {
        let mut ctx = context();
        let (once, pending, out) = (0x2000u64, 0x2010u64, 0x2020u64);
        let (first, second) = (BIG & !3, (BIG + 0x100) & !3);
        ctx.memory.write::<u64>(once as u32, POISON);
        call_win64(&mut ctx, InitOnceInitialize_win64, &[once]);
        assert_eq!(ctx.memory.read::<u64>(once as u32), 0);
        ctx.memory.write::<u64>(pending as u32, POISON);
        let begin = [once, 0, pending, out];
        assert_eq!(
            call_win64(&mut ctx, InitOnceBeginInitialize_win64, &begin),
            1
        );
        assert_eq!(
            ctx.memory.read::<u64>(pending as u32),
            0xcccc_cccc_0000_0001
        );
        let complete = [once, 0, first];
        assert_eq!(call_win64(&mut ctx, InitOnceComplete_win64, &complete), 1);
        assert_eq!(ctx.memory.read::<u64>(once as u32), first | 2);
        ctx.memory.write::<u64>(out as u32, POISON);
        let check = [once, 1, pending, out]; // INIT_ONCE_CHECK_ONLY
        assert_eq!(
            call_win64(&mut ctx, InitOnceBeginInitialize_win64, &check),
            1
        );
        assert_eq!(ctx.memory.read::<u64>(out as u32), first);

        // InitOnceExecuteOnce: the parameter and the context the callback stores.
        ctx.memory.write::<u64>(once as u32, 0);
        ctx.memory.write::<u64>(out as u32, POISON);
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, _| {
                let context = ctx.cpu64.regs.r8 as u32;
                ctx.memory.write::<u64>(context, second);
            }))
        });
        let execute = [once, u64::from(CALLBACK_64), BIG, out];
        assert_eq!(call_win64(&mut ctx, InitOnceExecuteOnce_win64, &execute), 1);
        assert_eq!(ctx.memory.read::<u64>(SEEN_64), once);
        assert_eq!(ctx.memory.read::<u64>(SEEN_64 + 8), BIG);
        assert_eq!(ctx.memory.read::<u64>(SEEN_64 + 16), out);
        assert_eq!(ctx.memory.read::<u64>(once as u32), second | 2);
        ctx.memory.write::<u64>(out as u32, POISON);
        assert_eq!(call_win64(&mut ctx, InitOnceExecuteOnce_win64, &execute), 1);
        assert_eq!(ctx.memory.read::<u64>(out as u32), second);
        ON_CALLBACK.with(|c| *c.borrow_mut() = None);
    }

    /// RegisterWaitForSingleObject(Ex): the 8-byte handle it stores and the context its
    /// callback gets.
    #[test]
    fn registered_wait_context() {
        in_own_process(concat!(module_path!(), "::registered_wait_context"), || {
            let mut ctx = process();
            let signalled = CreateEventA(&mut ctx, Ptr::new(0), true, true, Ptr::new(0));
            let event = u64::from(signalled.to_raw());
            let callback = u64::from(CALLBACK_64);
            // WT_EXECUTEONLYONCE, INFINITE.
            let args = [0x2000, event, callback, BIG, u64::from(u32::MAX), 8];
            assert_eq!(
                call_win64(&mut ctx, RegisterWaitForSingleObject_win64, &args),
                1
            );
            let stored = ctx.memory.read::<u64>(0x2000);
            assert_eq!(stored >> 32, 0, "{stored:#x}");
            wait_for_argument(&mut ctx, 0, BIG);
            assert_eq!(ctx.memory.read::<u8>(SEEN_64 + 8), 0, "not a timeout");

            let args = [event, callback, BIG + 1, u64::from(u32::MAX), 8];
            let wait = call_win64(&mut ctx, RegisterWaitForSingleObjectEx_win64, &args);
            assert_ne!(wait, 0);
            wait_for_argument(&mut ctx, 0, BIG + 1);
        });
    }
}
