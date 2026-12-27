//! RaiseException as a 64-bit program calls it (rcx = code, edx = flags, r8d = count, r9 =
//! arguments). The thread-naming exception and its THREADNAME_INFO: Microsoft's "How to set a
//! thread name in native code". Every other code ends the program: there is no dispatch to
//! 64-bit frames' handlers.

use super::*;
use crate::test_util::{RET, call_win64, context, context_of, in_own_process};

const INFO: u32 = 0x5000;
const NAME: u32 = 0x5100;
const MS_VC_EXCEPTION: u64 = 0x406d_1388;

/// THREADNAME_INFO of a 64-bit program at INFO: dwType, szName at 8, dwThreadID, dwFlags.
fn thread_name_info(ctx: &mut Context, kind: u32, name: u64) {
    ctx.memory.write::<u32>(INFO, kind);
    ctx.memory.write::<u32>(INFO + 4, 0xcccc_cccc); // padding
    ctx.memory.write::<u64>(INFO + 8, name);
    ctx.memory.write::<u32>(INFO + 16, u32::MAX); // the calling thread
    ctx.memory.write::<u32>(INFO + 20, 0);
}

fn put(ctx: &mut Context, at: u32, text: &[u8]) {
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, text));
}

#[test]
fn thread_naming_returns_to_the_caller() {
    let mut ctx = context();
    thread_name_info(&mut ctx, 0x1000, u64::from(NAME));
    put(&mut ctx, NAME, b"Render\0");
    // (call_win64 checks that the return address was popped.)
    call_win64(
        &mut ctx,
        RaiseException_win64,
        &[MS_VC_EXCEPTION, 0, 3, u64::from(INFO)],
    );
    // Bad arguments are never trusted, and the call still returns.
    for (count, args) in [
        (0, 0),
        (3, 0),
        (u64::from(u32::MAX), 0xffff_fff0),
        (3, u64::MAX),
    ] {
        call_win64(
            &mut ctx,
            RaiseException_win64,
            &[MS_VC_EXCEPTION, 0, count, args],
        );
    }
}

#[test]
fn thread_name_is_read_with_a_limit() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let info = u64::from(INFO);
    thread_name_info(ctx, 0x1000, u64::from(NAME));
    put(ctx, NAME, b"Render\0");
    assert_eq!(thread_name(ctx, 3, info).as_deref(), Some("Render"));
    // Too few parameters to hold a name, or no parameters.
    assert_eq!(thread_name(ctx, 1, info), None);
    assert_eq!(thread_name(ctx, 3, 0), None);
    assert_eq!(thread_name(ctx, 3, u64::from(u32::MAX - 8)), None);
    // Another dwType isn't this structure.
    thread_name_info(ctx, 0x1001, u64::from(NAME));
    assert_eq!(thread_name(ctx, 3, info), None);
    // No name, or a name outside guest memory.
    for name in [0, 0x20_0000_0000, u64::from(u32::MAX)] {
        thread_name_info(ctx, 0x1000, name);
        assert_eq!(thread_name(ctx, 3, info), None, "{name:#x}");
    }
    // A name without an end is cut.
    thread_name_info(ctx, 0x1000, u64::from(NAME));
    put(ctx, NAME, &[b'x'; 1000]);
    assert_eq!(thread_name(ctx, 3, info), Some("x".repeat(THREAD_NAME_MAX)));
}

#[test]
#[should_panic(
    expected = "unhandled exception 0xc0000005 at 0x1000: exception handlers of 64-bit frames are not supported yet"
)]
fn any_other_code_ends_the_program() {
    let mut ctx = context();
    assert_eq!(RET, 0x1000);
    call_win64(&mut ctx, RaiseException_win64, &[0xc000_0005, 0, 0, 0]);
}

#[test]
fn registered_vectored_handlers_are_named() {
    in_own_process(
        concat!(module_path!(), "::registered_vectored_handlers_are_named"),
        || {
            // (The registration is on the process heap.)
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            assert_ne!(AddVectoredExceptionHandler(&mut ctx, 0, RET), 0);
            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                call_win64(&mut ctx, RaiseException_win64, &[0xe06d_7363, 1, 0, 0]);
            }))
            .expect_err("a C++ exception ends the program");
            let text = panic.downcast_ref::<String>().expect("a message");
            assert!(
                text.starts_with("unhandled exception 0xe06d7363 at 0x1000"),
                "{text}"
            );
            assert!(
                text.ends_with("the registered vectored handlers were not called"),
                "{text}"
            );
        },
    );
}
