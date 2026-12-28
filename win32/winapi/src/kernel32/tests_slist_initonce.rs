use super::*;
use crate::test_util::{CALLBACK_3, ON_CALLBACK, context, in_own_process};

#[test]
fn slist_push_pop_flush_and_push_list() {
    in_own_process(
        concat!(module_path!(), "::slist_push_pop_flush_and_push_list"),
        || {
            let mut ctx = context();
            let head = 0x2000;
            let e1 = 0x2100;
            let e2 = 0x2110;
            let e3 = 0x2120;

            InitializeSListHead(&mut ctx, head);
            assert_eq!(QueryDepthSList(&mut ctx, head), 0);
            assert_eq!(InterlockedPopEntrySList(&mut ctx, head), 0);

            assert_eq!(InterlockedPushEntrySList(&mut ctx, head, e1), 0);
            assert_eq!(InterlockedPushEntrySList(&mut ctx, head, e2), e1);
            assert_eq!(InterlockedPushEntrySList(&mut ctx, head, e3), e2);
            assert_eq!(QueryDepthSList(&mut ctx, head), 3);

            assert_eq!(InterlockedPopEntrySList(&mut ctx, head), e3);
            assert_eq!(QueryDepthSList(&mut ctx, head), 2);

            let flushed = InterlockedFlushSList(&mut ctx, head);
            assert_eq!(flushed, e2);
            assert_eq!(ctx.memory.read::<u32>(flushed), e1);
            assert_eq!(QueryDepthSList(&mut ctx, head), 0);
            assert_eq!(InterlockedPopEntrySList(&mut ctx, head), 0);

            // Fastcall RtlInterlockedPushListSList: ecx=head, edx=first, args=(last, count)
            assert_eq!(InterlockedPushEntrySList(&mut ctx, head, e3), 0);
            ctx.memory.write::<u32>(e2, e1);
            ctx.cpu.regs.ecx = head;
            ctx.cpu.regs.edx = e2;
            let prev = crate::ntdll::RtlInterlockedPushListSList(&mut ctx, e1, 42);
            assert_eq!(prev, e3);
            assert_eq!(QueryDepthSList(&mut ctx, head), 43);
            assert_eq!(InterlockedPopEntrySList(&mut ctx, head), e2);
            assert_eq!(InterlockedPopEntrySList(&mut ctx, head), e1);
            assert_eq!(InterlockedPopEntrySList(&mut ctx, head), e3);
            assert_eq!(InterlockedPopEntrySList(&mut ctx, head), 0);
            assert_eq!(QueryDepthSList(&mut ctx, head), 40);

            // Flushing an empty list leaves depth unchanged (Wine sync.c test_slist).
            assert_eq!(InterlockedFlushSList(&mut ctx, head), 0);
            assert_eq!(QueryDepthSList(&mut ctx, head), 40);

            // Stdcall RtlInterlockedPushListSListEx
            assert_eq!(
                crate::ntdll::RtlInterlockedPushListSListEx(&mut ctx, head, e2, e1, 5),
                0
            );
            assert_eq!(QueryDepthSList(&mut ctx, head), 45);
            assert_eq!(InterlockedFlushSList(&mut ctx, head), e2);
            assert_eq!(QueryDepthSList(&mut ctx, head), 0);
        },
    );
}

#[test]
fn init_once_sync_async_and_execute() {
    in_own_process(
        concat!(module_path!(), "::init_once_sync_async_and_execute"),
        || {
            let mut ctx = context();
            let once = 0x2000;
            let pending = 0x2010;
            let out_ctx = 0x2020;

            const CHECK_ONLY: u32 = 1;
            const ASYNC: u32 = 2;
            const INIT_FAILED: u32 = 4;

            ctx.memory.write::<u32>(once, 0xdead_beef);
            InitOnceInitialize(&mut ctx, once);
            assert_eq!(ctx.memory.read::<u32>(once), 0);

            // Check-only before init fails with ERROR_GEN_FAILURE (31).
            assert!(!InitOnceBeginInitialize(
                &mut ctx, once, CHECK_ONLY, pending, out_ctx
            ));
            assert_eq!(last_error(), 31);

            // Begin sync init -> pending=1, Ptr=1.
            assert!(InitOnceBeginInitialize(&mut ctx, once, 0, pending, out_ctx));
            assert_eq!(ctx.memory.read::<u32>(pending), 1);
            assert_eq!(ctx.memory.read::<u32>(once), 1);

            // Unaligned context rejected with ERROR_INVALID_PARAMETER (87).
            assert!(!InitOnceComplete(
                &mut ctx,
                once,
                0,
                crate::Uptr(0xdead_beef)
            ));
            assert_eq!(last_error(), 87);

            // Complete with aligned context -> Ptr = ctx | 2.
            assert!(InitOnceComplete(
                &mut ctx,
                once,
                0,
                crate::Uptr(0xdead_bee0)
            ));
            assert_eq!(ctx.memory.read::<u32>(once), 0xdead_bee2);

            // Subsequent check-only succeeds and returns context.
            assert!(InitOnceBeginInitialize(
                &mut ctx, once, CHECK_ONLY, pending, out_ctx
            ));
            assert_eq!(ctx.memory.read::<u32>(pending), 0);
            assert_eq!(ctx.memory.read::<u32>(out_ctx), 0xdead_bee0);

            // Async flow: begin async -> Ptr=3, sync begin fails 87, complete async succeeds.
            InitOnceInitialize(&mut ctx, once);
            assert!(InitOnceBeginInitialize(
                &mut ctx, once, ASYNC, pending, out_ctx
            ));
            assert_eq!(ctx.memory.read::<u32>(once), 3);
            assert!(!InitOnceBeginInitialize(
                &mut ctx, once, 0, pending, out_ctx
            ));
            assert_eq!(last_error(), 87);
            assert!(!InitOnceComplete(
                &mut ctx,
                once,
                INIT_FAILED,
                crate::Uptr(0)
            ));
            assert_eq!(last_error(), 87);
            assert!(InitOnceComplete(
                &mut ctx,
                once,
                ASYNC,
                crate::Uptr(0x1234_5670)
            ));
            assert_eq!(ctx.memory.read::<u32>(once), 0x1234_5672);

            // InitOnceExecuteOnce with callback returning 1 sets context and runs once.
            InitOnceInitialize(&mut ctx, once);
            ctx.memory.write::<u32>(out_ctx, 0xaaaa_bbb0);
            let calls = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let c1 = calls.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
                    assert_eq!(args[0], once);
                    assert_eq!(args[1], 0x1111);
                    assert_eq!(args[2], out_ctx);
                    c1.set(c1.get() + 1);
                    ctx.cpu.regs.eax = 1;
                }))
            });
            assert!(InitOnceExecuteOnce(
                &mut ctx,
                once,
                CALLBACK_3,
                crate::Uptr(0x1111),
                out_ctx
            ));
            assert_eq!(calls.get(), 1);
            assert_eq!(ctx.memory.read::<u32>(once), 0xaaaa_bbb2);
            // Second call returns cached context without calling callback again.
            ctx.memory.write::<u32>(out_ctx, 0);
            assert!(InitOnceExecuteOnce(
                &mut ctx,
                once,
                CALLBACK_3,
                crate::Uptr(0x1111),
                out_ctx
            ));
            assert_eq!(calls.get(), 1);
            assert_eq!(ctx.memory.read::<u32>(out_ctx), 0xaaaa_bbb0);

            // InitOnceExecuteOnce with callback returning 0 preserves LastError and resets Ptr.
            InitOnceInitialize(&mut ctx, once);
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, _addr, _args| {
                    ctx.cpu.regs.eax = 0;
                }))
            });
            set_last_error(0xdead_beef);
            assert!(!InitOnceExecuteOnce(
                &mut ctx,
                once,
                CALLBACK_3,
                crate::Uptr(0),
                out_ctx
            ));
            assert_eq!(last_error(), 0xdead_beef);
            assert_eq!(ctx.memory.read::<u32>(once), 0);
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
        },
    );
}
