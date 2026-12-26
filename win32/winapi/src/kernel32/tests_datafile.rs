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

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr.wrapping_add(2 * i as u32), u);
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

            // module.c 450-454: no path names the loaded builtin (no builtins load in a unit
            // test's context, so the data-file check itself is asked).
            assert!(!super::image_file::datafile_missing("kernel32.dll"));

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

            // The same through LoadLibraryExW. fresh_dir made the empty directory current, so
            // the path can't name a file cargo's own directory has.
            let missing = path.replace("kernel32.dll", "shell32.dll");
            put_w(&mut ctx, 0x3000, &missing);
            set_last_error(0xdead_beef);
            let m = LoadLibraryExW(&mut ctx, Ptr::new(0x3000), 0, LOAD_LIBRARY_AS_DATAFILE);
            assert_eq!(m, 0, "{missing}");
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND, "{missing}");

            // The system directory has no files here (as a Wine prefix's has builtins): a
            // path there still names the builtin, as module.c 434-440 expects.
            assert!(!super::image_file::datafile_missing(
                "C:\\WINDOWS\\SYSTEM\\kernel32.dll"
            ));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

static GAME_EXE: runtime::ModuleData = runtime::ModuleData {
    name: "game.exe",
    path: "C:\\Game\\game.exe",
    base: 0x40_0000,
    size: 0x1000,
    entry: 0,
    is_dll: false,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

static GAME_DLL: runtime::ModuleData = runtime::ModuleData {
    name: "res.dll",
    path: "C:\\Game\\res.dll",
    base: 0x10_0000,
    size: 0x1000,
    entry: 0,
    is_dll: true,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

/// Windows looks a data-file name up as a loaded module first (LdrGetDllHandleEx by its full
/// name): the program's own exe (GetModuleFileName(NULL), the common way to read one's own
/// resources) and its translated DLLs have no host files here but are there. Trailing spaces
/// are trimmed first (kernelbase/loader.c LoadLibraryExW). Builtins in System32/SysWOW64 load
/// as they do from C:\WINDOWS\SYSTEM.
#[test]
fn datafile_of_a_loaded_module_or_system_path_is_not_missing() {
    in_own_process(
        concat!(
            module_path!(),
            "::datafile_of_a_loaded_module_or_system_path_is_not_missing"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            crate::program::set_modules_for_tests(&[&GAME_EXE, &GAME_DLL]);

            // The game's own exe, by the path GetModuleFileName gives it.
            let n = GetModuleFileNameA(&mut ctx, 0, Ptr::new(0x2000), 260);
            assert!(n > 0);
            let exe = ctx.memory.read_str(0x2000);
            assert!(!super::image_file::datafile_missing(&exe), "{exe}");
            assert!(!super::image_file::datafile_missing("c:\\game\\GAME.EXE"));
            assert!(!super::image_file::datafile_missing("C:\\Game\\res.dll"));
            assert!(!super::image_file::datafile_missing("C:\\Game\\res.dll   "));
            assert!(super::image_file::datafile_missing("C:\\Game\\other.dll"));

            for sys in [
                "C:\\Windows\\System32\\shell32.dll",
                "c:\\windows\\syswow64\\shell32.dll",
                "C:\\WINDOWS\\SYSTEM\\shell32.dll",
                "C:\\WINDOWS\\shell32.dll",
            ] {
                assert!(!super::image_file::datafile_missing(sys), "{sys}");
            }
        },
    );
}

/// A \\?\ (or NT \??\) prefix names the same file: Windows strips it before the loaded-module
/// lookup and the file check (RtlDosPathNameToNtPathName_U), so the prefixed exe and System32
/// paths aren't missing, and a prefixed missing path still is (issue 1665).
#[test]
fn datafile_with_a_long_path_prefix_is_the_same_path() {
    in_own_process(
        concat!(
            module_path!(),
            "::datafile_with_a_long_path_prefix_is_the_same_path"
        ),
        || {
            let _ctx = context();
            init_state(0x40_0000, 0..0);
            crate::program::set_modules_for_tests(&[&GAME_EXE, &GAME_DLL]);
            for p in [
                "\\\\?\\C:\\Game\\game.exe",
                "\\??\\C:\\Game\\res.dll",
                "\\\\?\\C:\\Windows\\System32\\shell32.dll",
                "\\\\?\\C:\\WINDOWS\\SYSTEM\\kernel32.dll",
            ] {
                assert!(!super::image_file::datafile_missing(p), "{p}");
            }
            assert!(super::image_file::datafile_missing(
                "\\\\?\\C:\\Game\\other.dll"
            ));
        },
    );
}
