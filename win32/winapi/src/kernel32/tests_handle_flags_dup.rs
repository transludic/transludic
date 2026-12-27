use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn handle_flags_persist_protect_close_and_dup_current_process() {
    in_own_process(
        concat!(
            module_path!(),
            "::handle_flags_persist_protect_close_and_dup_current_process"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let out = 0x2000;
            let info = 0x2010;
            const INHERIT: u32 = 1;
            const PROTECT: u32 = 2;

            // DuplicateHandle(GetCurrentProcess()) produces a real handle distinct from -1
            // and honors bInheritHandle in GetHandleInformation.
            assert!(DuplicateHandle(
                &mut ctx,
                0xffff_ffff,
                0xffff_ffff,
                0xffff_ffff,
                out,
                0,
                true,
                2 | 1,
            ));
            let dup = ctx.memory.read::<u32>(out);
            assert_ne!(dup, 0xffff_ffff);
            assert!(GetHandleInformation(&mut ctx, dup, info));
            assert_eq!(ctx.memory.read::<u32>(info), INHERIT);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(dup)));

            // DuplicateHandle(GetCurrentProcess()) with NULL lpTargetHandle succeeds without leaking a selfproc handle.
            assert!(DuplicateHandle(
                &mut ctx,
                0xffff_ffff,
                0xffff_ffff,
                0xffff_ffff,
                0,
                0,
                false,
                2,
            ));
            assert!(DuplicateHandle(
                &mut ctx,
                0xffff_ffff,
                0xffff_ffff,
                0xffff_ffff,
                out,
                0,
                false,
                2,
            ));
            let dup2 = ctx.memory.read::<u32>(out);
            // (The next handle: they go in steps of 4, issue 3503.)
            assert_eq!(dup2, dup + 4);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(dup2)));

            // SetHandleInformation persists flags and HANDLE_FLAG_PROTECT_FROM_CLOSE blocks CloseHandle.
            let ev = CreateEventA(
                &mut ctx,
                crate::Ptr::new(0),
                false,
                false,
                crate::Ptr::new(0),
            );
            assert!(!ev.is_null());
            assert!(SetHandleInformation(
                &mut ctx,
                ev.to_raw(),
                INHERIT | PROTECT,
                INHERIT | PROTECT
            ));
            assert!(GetHandleInformation(&mut ctx, ev.to_raw(), info));
            assert_eq!(ctx.memory.read::<u32>(info), INHERIT | PROTECT);
            assert!(!CloseHandle(&mut ctx, ev));
            assert_eq!(last_error(), 6);
            assert!(SetHandleInformation(&mut ctx, ev.to_raw(), PROTECT, 0));
            assert!(GetHandleInformation(&mut ctx, ev.to_raw(), info));
            assert_eq!(ctx.memory.read::<u32>(info), INHERIT);
            assert!(CloseHandle(&mut ctx, ev));
        },
    );
}
