//! GetStartupInfoA. Expected values: Wine's dlls/kernel32/tests/process.c 684-685 (test_Startup:
//! the child's GetStartupInfoA cb is sizeof(STARTUPINFOA), 68 on x86, whatever the caller's
//! structure held). A topic module of its own, so new tests don't append to the shared test
//! files.

use super::*;
use crate::Ptr;
use crate::test_util::context;

/// The caller's cb is uninitialized (MSVC 7.1's CRT): the whole 68-byte structure is stored,
/// cb = 68, and nothing past it; a process started without STARTUPINFO flags has dwFlags 0.
#[test]
fn startup_info_a_fills_68_bytes_whatever_cb_held() {
    let mut ctx = context();
    let at = 0x2000u32;
    for i in 0..80 {
        ctx.memory.write::<u8>(at + i, 0xcc);
    }
    GetStartupInfoA(&mut ctx, Ptr::new(at));
    assert_eq!(ctx.memory.read::<u32>(at), 68);
    for i in 4..68 {
        assert_ne!(ctx.memory.read::<u8>(at + i), 0xcc, "byte {i} not stored");
    }
    assert_eq!(ctx.memory.read::<u32>(at + 0x2c), 0, "dwFlags");
    for i in 68..80 {
        assert_eq!(
            ctx.memory.read::<u8>(at + i),
            0xcc,
            "byte {i} past the structure"
        );
    }
}
