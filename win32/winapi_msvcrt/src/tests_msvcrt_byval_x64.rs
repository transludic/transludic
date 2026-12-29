//! _lseeki64's 8-byte offset, passed by value: one register in a 64-bit program (Microsoft's x64
//! calling convention). The expected positions are what the 32-bit function gives for the same
//! values. The rest of such calls is tested in the core's user32/tests_byval_x64.rs.

use runtime::Context;

use crate::{
    kernel32, msvcrt,
    test_util::{call_win64, context_of, in_own_process},
};

const NAME: u32 = 0x1_0000;

/// Call a Win64 wrapper; the context is a 32-bit program's again afterwards.
fn call(ctx: &mut Context, f: fn(&mut Context) -> runtime::Cont, args: &[u64]) -> u64 {
    let result = call_win64(ctx, f, args);
    ctx.cpu.long_mode = false;
    result
}

/// The position is the file's 10 bytes plus what each call moves it by.
#[test]
fn file_positions_above_4_gb() {
    in_own_process(
        concat!(module_path!(), "::file_positions_above_4_gb"),
        || {
            let dir = std::env::temp_dir().join(format!("winapi-byval-crt-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            std::fs::write("f.bin", b"0123456789").unwrap();
            let mut ctx = context_of(0x40_0000);
            let ctx = &mut ctx;
            kernel32::init_state(0, 0..0);
            kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
            crate::guest::write_bytes(&mut ctx.memory, NAME, b"f.bin\0");
            let minus = |d: i64| (-d) as u64;

            // _O_BINARY (0x8000), read only.
            let fd = call(ctx, msvcrt::_open_win64, &[NAME.into(), 0x8000, 0]);
            assert!(fd as u32 != u32::MAX);
            let seek = |ctx: &mut Context, offset: u64, origin: u64| {
                call(ctx, msvcrt::_lseeki64_win64, &[fd, offset, origin])
            };
            assert_eq!(seek(ctx, 0x1_0000_0000, 0), 0x1_0000_0000);
            assert_eq!(seek(ctx, minus(4), 1), 0xffff_fffc);
            assert_eq!(seek(ctx, minus(4), 2), 6);
        },
    );
}
