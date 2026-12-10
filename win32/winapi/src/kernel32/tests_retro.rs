//! kernel32 fixes from the retro review of main (traces/retro-review/kernel-misc.md in
//! deusex-web): each test fails without its fix. Expected behaviour from Microsoft's docs or Wine.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

/// `s` (with its NUL) at `addr`.
fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, *b);
    }
}

/// A fresh current directory of the test's own.
fn own_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("winapi-k32retro-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    dir
}

// provenance: clean (expected behaviour: Microsoft's Sleep docs, INFINITE "the thread never
// wakes"; Wine dlls/kernelbase/sync.c Sleep -> NtDelayExecution, no timeout for INFINITE)
/// Sleep(INFINITE) and a Sleep of 2^31 ms or more don't return at once (issue 1127); a short
/// Sleep still returns.
#[test]
fn sleep_infinite_and_long_waits_dont_return() {
    in_own_process(
        concat!(
            module_path!(),
            "::sleep_infinite_and_long_waits_dont_return"
        ),
        || {
            use std::sync::Arc;
            use std::sync::atomic::{AtomicBool, Ordering};
            let mut ctx = context();
            let t0 = std::time::Instant::now();
            Sleep(&mut ctx, 20);
            assert!(t0.elapsed() >= std::time::Duration::from_millis(15));
            for ms in [0xffff_ffffu32, 0x8000_0000, 0xffff_fffe] {
                let done = Arc::new(AtomicBool::new(false));
                let d = done.clone();
                std::thread::spawn(move || {
                    let mut ctx = context();
                    Sleep(&mut ctx, ms);
                    d.store(true, Ordering::SeqCst);
                });
                std::thread::sleep(std::time::Duration::from_millis(300));
                assert!(!done.load(Ordering::SeqCst), "Sleep({ms:#x}) returned");
            }
        },
    );
}

// provenance: clean (expected behaviour: Microsoft's CreateFileMapping docs, "the file mapping
// object ... keeps the file open", and Wine's server, whose mapping holds the file)
/// A view mapped after the file's handle is closed still reads the file (issue 1084); the
/// mapping's handle closes cleanly after.
#[test]
fn map_view_after_file_handle_closed() {
    in_own_process(
        concat!(module_path!(), "::map_view_after_file_handle_closed"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            let dir = own_dir("mapclosed");
            std::fs::write(dir.join("m.bin"), b"mapped data").unwrap();
            put_a(&mut ctx, 0x2000, b"m.bin\0");
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0x8000_0000,
                1,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0x80,
                0,
            );
            assert!(!f.is_invalid());
            let m = CreateFileMappingA(&mut ctx, f, 0, 2, 0, 0, 0); // PAGE_READONLY
            assert!(!m.is_null());
            assert!(CloseHandle(&mut ctx, f));
            let view = MapViewOfFile(&mut ctx, m, 4, 0, 0, 0); // FILE_MAP_READ
            assert_ne!(view, 0, "error {}", last_error());
            let got: Vec<u8> = (0..11).map(|i| ctx.memory.read::<u8>(view + i)).collect();
            assert_eq!(got, b"mapped data");
            assert!(UnmapViewOfFile(&mut ctx, view));
            assert!(CloseHandle(&mut ctx, m));
        },
    );
}

// provenance: clean (expected behaviour: Windows' root directory has no "." or ".." entries and
// "C:\.." is "C:\"; Wine dlls/ntdll/unix/file.c read_directory_data passes on the host's entries
// except at a drive's root)
/// With the current directory at C:\, "*.*" lists neither "." nor ".." and ".." stays at C:\
/// (issue 1090); a subdirectory still lists both.
#[test]
fn root_has_no_dot_entries_and_no_parent() {
    in_own_process(
        concat!(module_path!(), "::root_has_no_dot_entries_and_no_parent"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("rootdots");
            std::fs::create_dir_all(dir.join("sub")).unwrap();
            std::fs::write(dir.join("a.txt"), b"x").unwrap();
            let names = |p: &str| -> Vec<String> {
                super::file::find_entries(p)
                    .into_iter()
                    .map(|e| e.name)
                    .collect()
            };
            let root = names("*.*");
            assert!(!root.iter().any(|n| n == "." || n == ".."), "{root:?}");
            assert!(root.iter().any(|n| n == "a.txt"));
            let up = names("..\\*.*");
            assert!(up.iter().any(|n| n == "a.txt"), "{up:?}");
            assert!(!up.iter().any(|n| n == "." || n == ".."));
            let sub = names("sub\\*.*");
            assert_eq!(&sub[..2], [".", ".."]);
            put_a(&mut ctx, 0x2000, b"..\0");
            assert!(SetCurrentDirectoryA(&mut ctx, Ptr::new(0x2000)));
            let n = GetCurrentDirectoryA(&mut ctx, 260, Ptr::new(0x3000));
            assert_eq!(ctx.memory.read_str(0x3000), "C:\\", "{n}");
        },
    );
}

// provenance: clean (expected behaviour: Microsoft's CreateThread docs, "If the function fails,
// the return value is NULL"; Wine dlls/kernelbase/thread.c CreateRemoteThreadEx returns 0 with
// NtCreateThreadEx's status; msvcrt _beginthread -1, _beginthreadex 0)
/// When the host can't start the thread, CreateThread is NULL with ERROR_NOT_ENOUGH_MEMORY and
/// keeps no thread object (a waiter would wait forever on it), and the CRT's _beginthread is -1
/// and _beginthreadex 0 (issue 1078).
#[test]
fn create_thread_fails_when_the_host_cannot_spawn() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_thread_fails_when_the_host_cannot_spawn"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            super::thread::FAIL_SPAWN.store(true, std::sync::atomic::Ordering::Relaxed);
            let objects_before = lock().objects.iter().count();
            ctx.memory.write::<u32>(0x2000, 0x55);
            set_last_error(0);
            for flags in [0, 4] {
                // (4: CREATE_SUSPENDED)
                let h = CreateThread(
                    &mut ctx,
                    Ptr::new(0),
                    0,
                    Ptr::new(0x1100),
                    Ptr::new(0),
                    flags,
                    Ptr::new(0x2000),
                );
                assert!(h.is_null());
                assert_eq!(last_error(), 8); // ERROR_NOT_ENOUGH_MEMORY
                assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
            }
            assert_eq!(lock().objects.iter().count(), objects_before);
            assert_eq!(
                crate::msvcrt::_beginthreadex(&mut ctx, 0, 0, 0x1100, 0, 0, 0),
                0
            );
        },
    );
}
