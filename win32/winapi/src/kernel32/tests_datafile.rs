//! LoadLibraryExA with LOAD_LIBRARY_AS_DATAFILE. Expected values: Wine 12's kernel32 tests
//! (third_party/wine/wine-12.0-rc1/dlls/kernel32/tests/module.c testLoadLibraryEx, 434-466): a
//! builtin's bare name loads, and an absolute path to a file that doesn't exist is 0 with
//! ERROR_FILE_NOT_FOUND even when its file name is a loaded DLL's. GetCurrentDirectoryA's
//! module.c:466 check is the second.
// Ported from Wine's dlls/kernel32/tests/module.c (test expectations).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const LOAD_LIBRARY_AS_DATAFILE: u32 = 2;
const ERROR_FILE_NOT_FOUND: u32 = 2;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr.wrapping_add(i as u32), b);
    }
}

#[test]
fn datafile_of_a_missing_absolute_path_is_file_not_found() {
    in_own_process(
        concat!(
            module_path!(),
            "::datafile_of_a_missing_absolute_path_is_file_not_found"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            let dir = super::test_tmpdir::fresh_dir("winapi-k32datafile");

            // module.c 450-454: no path, the loaded kernel32.
            put_a(&mut ctx, 0x1000, "kernel32.dll");
            set_last_error(0xdead_beef);
            let m = LoadLibraryExA(&mut ctx, Ptr::new(0x1000), 0, LOAD_LIBRARY_AS_DATAFILE);
            assert_ne!(m, 0);
            assert_eq!(last_error(), 0xdead_beef);

            // module.c 457-466: <current directory>\kernel32.dll, which doesn't exist.
            let n = GetCurrentDirectoryA(&mut ctx, 260, Ptr::new(0x2000));
            assert!(n > 0);
            let mut path = ctx.memory.read_str(0x2000);
            if !path.ends_with('\\') {
                path.push('\\');
            }
            path.push_str("kernel32.dll");
            put_a(&mut ctx, 0x1000, &path);
            set_last_error(0xdead_beef);
            let m = LoadLibraryExA(&mut ctx, Ptr::new(0x1000), 0, LOAD_LIBRARY_AS_DATAFILE);
            assert_eq!(m, 0, "{path}");
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND, "{path}");

            // The system directory has no files here (as a Wine prefix's has builtins): a
            // path there still finds the builtin, as module.c 434-440 expects.
            put_a(&mut ctx, 0x1000, "C:\\WINDOWS\\SYSTEM\\kernel32.dll");
            let m = LoadLibraryExA(&mut ctx, Ptr::new(0x1000), 0, LOAD_LIBRARY_AS_DATAFILE);
            assert_ne!(m, 0);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
