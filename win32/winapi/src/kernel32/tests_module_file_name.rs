//! GetModuleFileNameA/W's last error as Wine's kernel32 loader tests check it
//! (dlls/kernel32/tests/loader.c test_getmodulefilename{a,w}_string_termination). Expected
//! values are those tests' (Windows' behaviour). A topic module of its own.
// provenance: wine-data dlls/kernel32/tests/loader.c (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn get_a(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| ctx.memory.read::<u8>(addr + i as u32))
        .collect()
}

/// loader.c test_getmodulefilename{a,w}_string_termination 1562-1599: a full copy sets the last
/// error to 0; a truncated one returns the buffer size, terminates at size - 1 and sets
/// ERROR_INSUFFICIENT_BUFFER (122), as does a 0-size buffer. Wine: kernelbase/loader.c
/// GetModuleFileNameW sets RtlNtStatusToDosError(status) on every LdrGetDllFullName result.
#[test]
fn get_module_file_name_last_error() {
    in_own_process(
        concat!(module_path!(), "::get_module_file_name_last_error"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().dlls.register_module("kernel32");
            put_a(&mut ctx, 0x2000, b"kernel32.dll\0");
            let k32 = GetModuleHandleA(&mut ctx, Ptr::new(0x2000));
            assert!(k32 != 0);
            set_last_error(0xdeadbeef);
            let len = GetModuleFileNameA(&mut ctx, k32, Ptr::new(0x3000), 260);
            assert!(len > 0);
            assert_eq!(last_error(), 0);
            for i in 0..300u32 {
                ctx.memory.write::<u8>(0x3000 + i, b'*');
            }
            set_last_error(0xdeadbeef);
            assert_eq!(
                GetModuleFileNameA(&mut ctx, k32, Ptr::new(0x3000), len),
                len
            );
            assert_eq!(last_error(), 122);
            let out = get_a(&ctx, 0x3000, len as usize + 1);
            assert_eq!(out[len as usize - 1], 0);
            assert_eq!(out[len as usize], b'*');
            set_last_error(0xdeadbeef);
            assert_eq!(GetModuleFileNameA(&mut ctx, k32, Ptr::new(0x3000), 0), 0);
            assert_eq!(last_error(), 122);

            set_last_error(0xdeadbeef);
            let lenw = GetModuleFileNameW(&mut ctx, k32, Ptr::new(0x4000), 260);
            assert_eq!(lenw, len);
            assert_eq!(last_error(), 0);
            for i in 0..300u32 {
                ctx.memory.write::<u16>(0x4000 + 2 * i, 0xcccc);
            }
            set_last_error(0xdeadbeef);
            assert_eq!(
                GetModuleFileNameW(&mut ctx, k32, Ptr::new(0x4000), lenw),
                lenw
            );
            assert_eq!(last_error(), 122);
            assert_eq!(ctx.memory.read::<u16>(0x4000 + 2 * (lenw - 1)), 0);
            assert_eq!(ctx.memory.read::<u16>(0x4000 + 2 * lenw), 0xcccc);
            set_last_error(0xdeadbeef);
            assert_eq!(GetModuleFileNameW(&mut ctx, k32, Ptr::new(0x4000), 0), 0);
            assert_eq!(last_error(), 122);

            set_last_error(0xdeadbeef);
            assert_eq!(
                GetModuleFileNameA(&mut ctx, 0x1234_0000, Ptr::new(0x3000), 260),
                0
            );
            assert_eq!(last_error(), 126);
        },
    );
}
