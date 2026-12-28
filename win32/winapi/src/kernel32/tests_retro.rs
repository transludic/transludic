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
    super::test_tmpdir::fresh_dir(&format!("winapi-k32retro-{tag}"))
}

/// The mapping allocator over a test's `size` bytes of memory, with the low 64 KB taken as in a
/// program (the NULL page and its neighbours), so no view, stack or TEB lands at 0.
fn reserve_low_memory(size: usize) {
    let mut m = super::mappings();
    m.set_limit(size);
    assert!(m.reserve_at("null".into(), 0, 0x10000));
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
            reserve_low_memory(0x40_0000);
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
/// "C:\*.*" lists neither "." nor ".."; the current directory at C:\ (the install directory,
/// never a drive root on Windows) listed as "*.*" lists both, as does a subdirectory; ".."
/// from C:\ stays at C:\ (issue 1090).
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
            // C:\ named as a root: no "." or "..".
            let root = names("C:\\*.*");
            assert!(!root.iter().any(|n| n == "." || n == ".."), "{root:?}");
            assert!(root.iter().any(|n| n == "a.txt"));
            // The install directory listed through a relative pattern keeps them, as Windows
            // lists a directory that isn't a drive's root (programs skip the first two).
            let cur = names("*.*");
            assert_eq!(&cur[..2], [".", ".."], "{cur:?}");
            let up = names("..\\*.*");
            assert!(up.iter().any(|n| n == "a.txt"), "{up:?}");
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
            // (Room for a thread's 4 MB stack above the image.)
            ctx.memory = runtime::Memory::leak_new(0x100_0000);
            init_state(0x40_0000, 0..0);
            reserve_low_memory(0x100_0000);
            // A process heap (the TEB's blocks), its range taken from the mapping allocator.
            assert!(mappings().reserve_at("heap".into(), 0x20_0000, 0x4_0000));
            lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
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
                    crate::Uptr(0),
                    flags,
                    Ptr::new(0x2000),
                );
                assert!(h.is_null());
                assert_eq!(last_error(), 8); // ERROR_NOT_ENOUGH_MEMORY
                assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
            }
            assert_eq!(lock().objects.iter().count(), objects_before);
            assert_eq!(
                crate::msvcrt::_beginthreadex(&mut ctx, 0, 0, 0x1100, crate::Uptr(0), 0, 0),
                0
            );
        },
    );
}

// provenance: clean (expected values: Wine dlls/kernelbase/sync.c WaitForMultipleObjectsEx
// (count > 64) and dlls/ntdll/unix/sync.c NtWaitForMultipleObjects (count 0): WAIT_FAILED,
// ERROR_INVALID_PARAMETER)
/// WaitForMultipleObjects(Ex) with no handles or more than 64 is WAIT_FAILED with
/// ERROR_INVALID_PARAMETER, without waiting (issue 1075).
#[test]
fn wait_for_multiple_objects_count_limits() {
    in_own_process(
        concat!(module_path!(), "::wait_for_multiple_objects_count_limits"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let e = CreateEventA(&mut ctx, Ptr::new(0), true, true, Ptr::new(0));
            for i in 0..65u32 {
                ctx.memory.write::<u32>(0x2000 + 4 * i, e.to_raw());
            }
            for (n, all) in [(0u32, false), (0, true), (65, false), (65, true)] {
                set_last_error(0xdeadbeef);
                assert_eq!(
                    WaitForMultipleObjects(&mut ctx, n, Ptr::new(0x2000), all, 0xffff_ffff),
                    0xffff_ffff,
                    "count {n}"
                );
                assert_eq!(last_error(), 87);
                set_last_error(0xdeadbeef);
                assert_eq!(
                    WaitForMultipleObjectsEx(&mut ctx, n, Ptr::new(0x2000), all, 0, false),
                    0xffff_ffff
                );
                assert_eq!(last_error(), 87);
            }
            assert_eq!(
                WaitForMultipleObjects(&mut ctx, 64, Ptr::new(0x2000), true, 0),
                0
            );
        },
    );
}

// provenance: clean (expected behaviour: Microsoft's SetWaitableTimer docs, the timer is
// signaled when the due time arrives and waiting threads are released; CancelWaitableTimer on a
// handle that isn't a timer: Wine NtCancelTimer's STATUS_OBJECT_TYPE_MISMATCH/INVALID_HANDLE)
/// A thread already waiting on a timer that wasn't set wakes when another thread sets it
/// (issue 1076); CancelWaitableTimer of a non-timer is FALSE with ERROR_INVALID_HANDLE.
#[test]
fn set_waitable_timer_wakes_a_waiter() {
    in_own_process(
        concat!(module_path!(), "::set_waitable_timer_wakes_a_waiter"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let timer = CreateWaitableTimerA(&mut ctx, 0, true, 0);
            assert!(!timer.is_null());
            let (thread, _) = lock().create_thread(&mut ctx, "waiter".into(), false, move |ctx| {
                assert_eq!(WaitForSingleObject(ctx, timer, 0xffff_ffff), 0);
            });
            assert!(!thread.is_null());
            Sleep(&mut ctx, 200); // the waiter is waiting on the unset timer
            ctx.memory.write::<i64>(0x2000, -10_000); // 1 ms from now
            assert!(SetWaitableTimer(&mut ctx, timer, 0x2000, 0, 0, 0, false));
            assert_eq!(WaitForSingleObject(&mut ctx, thread, 5000), 0);
            set_last_error(0xdeadbeef);
            let e = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            assert!(!CancelWaitableTimer(&mut ctx, e));
            assert_eq!(last_error(), 6);
        },
    );
}

// provenance: clean (expected behaviour: Wine dlls/kernelbase/process.c DuplicateHandle ->
// NtDuplicateObject: an invalid source is ERROR_INVALID_HANDLE; DUPLICATE_CLOSE_SOURCE closes
// the source; Microsoft's DuplicateHandle docs: the duplicate refers to the same object)
/// DuplicateHandle of a handle that isn't one is FALSE with ERROR_INVALID_HANDLE; a duplicated
/// event survives closing one of the two; with DUPLICATE_CLOSE_SOURCE one close ends it
/// (issue 1077).
#[test]
fn duplicate_handle_validates_and_closes_source() {
    in_own_process(
        concat!(
            module_path!(),
            "::duplicate_handle_validates_and_closes_source"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let me = GetCurrentProcess(&mut ctx);
            set_last_error(0xdeadbeef);
            assert!(!DuplicateHandle(
                &mut ctx,
                me,
                0x1234_5678,
                me,
                0x2000,
                0,
                false,
                2
            ));
            assert_eq!(last_error(), 6);
            let e = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            assert!(DuplicateHandle(
                &mut ctx,
                me,
                e.to_raw(),
                me,
                0x2000,
                0,
                false,
                2
            ));
            let dup = crate::HANDLE::from_raw(ctx.memory.read::<u32>(0x2000));
            assert!(CloseHandle(&mut ctx, e));
            assert!(SetEvent(&mut ctx, dup), "the duplicate keeps the event");
            assert!(CloseHandle(&mut ctx, dup));
            let e = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            assert!(DuplicateHandle(
                &mut ctx,
                me,
                e.to_raw(),
                me,
                0x2000,
                0,
                false,
                3
            ));
            let dup = crate::HANDLE::from_raw(ctx.memory.read::<u32>(0x2000));
            assert!(CloseHandle(&mut ctx, dup));
            assert!(lock().objects.get(e).is_none(), "the source was closed");
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/sync.c test_event (640-675) (LGPL-2.1-or-later)
/// OpenEventA finds an event this process created by name (case-sensitively); an unknown name
/// is ERROR_FILE_NOT_FOUND and NULL ERROR_INVALID_PARAMETER (issue 1085).
#[test]
fn open_event_finds_a_named_event() {
    in_own_process(
        concat!(module_path!(), "::open_event_finds_a_named_event"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"sync.c: Test Event\0");
            put_a(&mut ctx, 0x2100, b"sync.c: TEST EVENT\0");
            let e = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0x2000));
            assert!(!e.is_null());
            set_last_error(0xdeadbeef);
            let h = OpenEventA(&mut ctx, 0x1f0003, false, 0x2000);
            assert!(
                h != 0 && h != e.to_raw(),
                "a handle of its own (issue 3590)"
            );
            assert!(SetEvent(&mut ctx, crate::HANDLE::from_raw(h)));
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            assert_eq!(
                WaitForSingleObject(&mut ctx, e, 0),
                0,
                "still open, signaled"
            );
            set_last_error(0xdeadbeef);
            assert_eq!(OpenEventA(&mut ctx, 0x1f0003, false, 0x2100), 0);
            assert_eq!(last_error(), 2);
            set_last_error(0xdeadbeef);
            assert_eq!(OpenEventA(&mut ctx, 0x1f0003, false, 0), 0);
            assert_eq!(last_error(), 87);
            set_last_error(0xdeadbeef);
            assert_eq!(OpenEventW(&mut ctx, 0x1f0003, false, 0), 0);
            assert_eq!(last_error(), 87);
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/module.c testGetModuleHandleEx (1210-1265) (LGPL-2.1-or-later)
/// GetModuleHandleExW(FROM_ADDRESS): a NULL phModule is ERROR_INVALID_PARAMETER; an address
/// in the exe's image gives the exe; one in no module is ERROR_MOD_NOT_FOUND with NULL stored
/// (issue 1087).
#[test]
fn get_module_handle_ex_from_address() {
    in_own_process(
        concat!(module_path!(), "::get_module_handle_ex_from_address"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x50_0000);
            let base = 0x40_0000u32;
            init_state(base, 0..0);
            // A minimal PE header: e_lfanew 0x80, SizeOfImage 0x2000.
            ctx.memory.write::<u32>(base + 0x3c, 0x80);
            ctx.memory.write::<u32>(base + 0x80 + 0x50, 0x2000);
            set_last_error(0xdeadbeef);
            assert!(!GetModuleHandleExW(&mut ctx, 4, Ptr::new(base + 0x10), 0));
            assert_eq!(last_error(), 87);
            ctx.memory.write::<u32>(0x2000, 0xdeadbeef);
            assert!(GetModuleHandleExW(
                &mut ctx,
                4,
                Ptr::new(base + 0x1234),
                0x2000
            ));
            assert_eq!(ctx.memory.read::<u32>(0x2000), base);
            ctx.memory.write::<u32>(0x2000, 0xdeadbeef);
            set_last_error(0xdeadbeef);
            assert!(!GetModuleHandleExW(
                &mut ctx,
                4,
                Ptr::new(0xbeef_dead),
                0x2000
            ));
            assert_eq!(last_error(), 126);
            assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
        },
    );
}

// provenance: clean (expected behaviour: Wine dlls/kernel32/profile.c PROFILE_CopyEntry drops a
// pair of surrounding quotes; GetPrivateProfileStringW strips the default's trailing spaces; the
// A form converts with the ANSI code page both ways, so the file's bytes come back)
/// GetPrivateProfileStringA: a quoted value comes back without its quotes (issue 1088), a
/// cp1252 value byte for byte (issue 1089), and a default without its trailing spaces.
#[test]
fn private_profile_string_quotes_bytes_and_default() {
    in_own_process(
        concat!(
            module_path!(),
            "::private_profile_string_quotes_bytes_and_default"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("profile");
            std::fs::write(
                dir.join("game.ini"),
                b"[s]\r\nPath=\"C:\\Games\\Data\"\r\nName=R\xe9sum\xe9\r\n",
            )
            .unwrap();
            put_a(&mut ctx, 0x2000, b"s\0");
            put_a(&mut ctx, 0x2010, b"Path\0");
            put_a(&mut ctx, 0x2020, b"Name\0");
            put_a(&mut ctx, 0x2030, b"Missing\0");
            put_a(&mut ctx, 0x2040, b"dflt   \0");
            put_a(&mut ctx, 0x2100, b".\\game.ini\0");
            let get = |ctx: &mut runtime::Context, key: u32| -> (u32, Vec<u8>) {
                let n = GetPrivateProfileStringA(ctx, 0x2000, key, 0x2040, 0x3000, 64, 0x2100);
                let bytes = (0..n).map(|i| ctx.memory.read::<u8>(0x3000 + i)).collect();
                (n, bytes)
            };
            assert_eq!(get(&mut ctx, 0x2010), (13, b"C:\\Games\\Data".to_vec()));
            assert_eq!(get(&mut ctx, 0x2020), (6, b"R\xe9sum\xe9".to_vec()));
            assert_eq!(get(&mut ctx, 0x2030), (4, b"dflt".to_vec()));
        },
    );
}

// provenance: clean (expected values: Wine dlls/ntdll/unix/virtual.c NtAllocateVirtualMemory,
// STATUS_NO_MEMORY for a size there is no room for, ERROR_NOT_ENOUGH_MEMORY from VirtualAlloc)
/// VirtualAlloc of a size near 4 GB fails with ERROR_NOT_ENOUGH_MEMORY instead of wrapping to
/// a 0-byte reservation (or overflowing) (issue 1128); a normal one still works.
#[test]
fn virtual_alloc_huge_sizes_fail() {
    in_own_process(
        concat!(module_path!(), "::virtual_alloc_huge_sizes_fail"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            for size in [0xffff_ffffu32, 0xffff_0001, 0x8000_0000] {
                set_last_error(0xdeadbeef);
                assert_eq!(
                    VirtualAlloc(&mut ctx, Ptr::new(0), size, 0x2000, 4),
                    0,
                    "size {size:#x}"
                );
                assert_eq!(last_error(), 8);
            }
            assert_ne!(VirtualAlloc(&mut ctx, Ptr::new(0), 0x1000, 0x3000, 4), 0);
        },
    );
}

// provenance: clean (expected values: Wine dlls/ntdll/heap.c RtlReAllocateHeap and RtlSizeHeap
// on a pointer that isn't a block (unsafe_block_from_ptr): NULL / ~0 with
// ERROR_INVALID_PARAMETER; LocalAlloc that the heap can't hold: NULL, ERROR_NOT_ENOUGH_MEMORY)
/// HeapReAlloc, GlobalReAlloc and HeapSize of a pointer that isn't a block of the heap fail
/// with ERROR_INVALID_PARAMETER instead of reading a stray header (issue 1074); LocalAlloc of
/// more than the heap holds is NULL with ERROR_NOT_ENOUGH_MEMORY instead of a panic (issue 1086).
#[test]
fn heap_calls_on_stray_pointers_and_full_heap() {
    in_own_process(
        concat!(
            module_path!(),
            "::heap_calls_on_stray_pointers_and_full_heap"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x9000, 0x2000);
            let heap = GetProcessHeap(&mut ctx);
            for stray in [0x3f_0010u32, 2, 0x8000] {
                set_last_error(0xdeadbeef);
                assert_eq!(
                    HeapReAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), Ptr::new(stray), 0x100),
                    0,
                    "{stray:#x}"
                );
                assert_eq!(last_error(), 87);
                set_last_error(0xdeadbeef);
                assert_eq!(GlobalReAlloc(&mut ctx, stray, 0x100, GMEM::MOVEABLE), 0);
                // Wine dlls/kernelbase/memory.c LocalReAlloc: neither a heap block
                // (HeapValidate) nor a handle (unsafe_mem_from_HLOCAL): ERROR_INVALID_HANDLE.
                assert_eq!(last_error(), 6);
                set_last_error(0xdeadbeef);
                assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(stray)), u32::MAX);
                assert_eq!(last_error(), 87);
            }
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x10);
            assert_ne!(p, 0);
            assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(p)), 0x10);
            for size in [0x4000u32, 0xf000_0000] {
                set_last_error(0xdeadbeef);
                assert_eq!(LocalAlloc(&mut ctx, 0x40, size), 0, "{size:#x}");
                assert_eq!(last_error(), 8);
            }
        },
    );
}

// provenance: clean (expected values: Wine dlls/kernelbase/process.c CloseHandle and
// dlls/ntdll/unix/server.c NtClose: pseudo-handles -1 to -6 succeed, a value that isn't a
// handle (and one already closed) is ERROR_INVALID_HANDLE (kernel32 tests actctx.c 2333-2335);
// STD_OUTPUT_HANDLE closes and clears the standard handle)
/// CloseHandle: a handle that isn't one, or one already closed, is FALSE with
/// ERROR_INVALID_HANDLE (issue 1145); the current process's and thread's pseudo-handles close
/// as TRUE; STD_OUTPUT_HANDLE closes the standard output and clears it.
#[test]
fn close_handle_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::close_handle_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let h = crate::HANDLE::from_raw;
            for bad in [0u32, 0x1234_5678, 0xdead_beef] {
                set_last_error(0);
                assert!(!CloseHandle(&mut ctx, h(bad)), "{bad:#x}");
                assert_eq!(last_error(), 6);
            }
            let e = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            assert!(CloseHandle(&mut ctx, e));
            set_last_error(0);
            assert!(!CloseHandle(&mut ctx, e), "closed twice");
            assert_eq!(last_error(), 6);
            assert!(CloseHandle(&mut ctx, h(0xffff_ffff))); // GetCurrentProcess()
            assert!(CloseHandle(&mut ctx, h(0xffff_fffe))); // GetCurrentThread()
            const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
            assert_ne!(GetStdHandle(&mut ctx, STD_OUTPUT_HANDLE), 0);
            assert!(CloseHandle(&mut ctx, h(STD_OUTPUT_HANDLE)));
            assert_eq!(GetStdHandle(&mut ctx, STD_OUTPUT_HANDLE), 0);
        },
    );
}

// ---- review of k32retro (711068d7)

// provenance: clean (expected behaviour: memmove semantics of RtlMoveMemory, which HeapReAlloc's
// copy needs; checked here on the shared guest copy)
/// guest::copy moves overlapping ranges either way and refuses ranges outside guest memory,
/// without a host buffer.
#[test]
fn guest_copy_moves_overlapping_ranges() {
    let mut ctx = context();
    put_a(&mut ctx, 0x2000, b"abcdef");
    assert!(crate::guest::copy(&mut ctx.memory, 0x2002, 0x2000, 4));
    assert_eq!(ctx.memory.read::<[u8; 6]>(0x2000), *b"ababcd");
    assert!(crate::guest::copy(&mut ctx.memory, 0x2000, 0x2002, 4));
    assert_eq!(ctx.memory.read::<[u8; 6]>(0x2000), *b"abcdcd");
    let end = ctx.memory.bytes.len() as u32;
    assert!(!crate::guest::copy(&mut ctx.memory, end - 2, 0x2000, 4));
    assert!(!crate::guest::copy(&mut ctx.memory, 0x2000, end - 2, 4));
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/file.c CloseHandle → NtClose on
// a token handle OpenProcessToken gave: TRUE; DuplicateHandle gives a handle of its own, each
// closed once: TRUE, then the closed one is ERROR_INVALID_HANDLE)
/// CloseHandle of advapi32's process token succeeds; a file and its DuplicateHandle copy each
/// close (the file stays open after the first), and a third close fails.
#[test]
fn close_handle_of_tokens_and_duplicated_files() {
    in_own_process(
        concat!(
            module_path!(),
            "::close_handle_of_tokens_and_duplicated_files"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("dupclose");
            assert!(crate::advapi32::OpenProcessToken(&mut ctx, !0, 8, 0x2000));
            let token = ctx.memory.read::<u32>(0x2000);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(token)));
            put_a(&mut ctx, 0x2100, b"dup.txt\0");
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(0x2100),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0x80,
                0,
            );
            assert!(!f.is_invalid());
            let me = GetCurrentProcess(&mut ctx);
            assert!(DuplicateHandle(
                &mut ctx,
                me,
                f.to_raw(),
                me,
                0x2200,
                0,
                false,
                2 // DUPLICATE_SAME_ACCESS
            ));
            let dup = crate::HANDLE::from_raw(ctx.memory.read::<u32>(0x2200));
            assert!(CloseHandle(&mut ctx, f));
            // Still open through the duplicate.
            put_a(&mut ctx, 0x2300, b"x");
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    dup.to_raw(),
                    Ptr::new(0x2300),
                    1,
                    Ptr::new(0x2400),
                    Ptr::new(0)
                ),
                0
            );
            assert!(CloseHandle(&mut ctx, dup));
            set_last_error(0xdeadbeef);
            assert!(!CloseHandle(&mut ctx, dup));
            assert_eq!(last_error(), 6);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/loader.c GetModuleHandleExW
// (FROM_ADDRESS: the module whose image holds the address); a builtin DLL's function is in that
// DLL)
/// GetModuleHandleExW(FROM_ADDRESS) of a builtin DLL's export address is that DLL's handle.
#[test]
fn module_handle_from_a_builtin_export_address() {
    in_own_process(
        concat!(
            module_path!(),
            "::module_handle_from_a_builtin_export_address"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock()
                .dlls
                .register_export("user32.dll", "MessageBoxA", 0x0100_0020);
            let user32 = lock().dlls.module_handle("user32.dll").unwrap();
            assert!(GetModuleHandleExW(
                &mut ctx,
                4 | 2,
                Ptr::new(0x0100_0020),
                0x2000
            ));
            assert_eq!(ctx.memory.read::<u32>(0x2000), user32);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/heap.c LocalSize (GlobalSize): a
// pointer HeapValidate refuses is 0 with ERROR_INVALID_HANDLE; kernel32 tests virtual.c 369-373:
// VirtualAlloc(NULL, 0) is NULL with ERROR_INVALID_PARAMETER)
/// GlobalSize of a pointer that isn't a block is 0 with ERROR_INVALID_HANDLE (its header isn't
/// read); VirtualAlloc of 0 bytes is NULL with ERROR_INVALID_PARAMETER.
#[test]
fn global_size_of_a_stray_pointer_and_empty_virtual_alloc() {
    in_own_process(
        concat!(
            module_path!(),
            "::global_size_of_a_stray_pointer_and_empty_virtual_alloc"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            set_last_error(0xdeadbeef);
            assert_eq!(GlobalSize(&mut ctx, 2), 0);
            assert_eq!(last_error(), 6);
            set_last_error(0xdeadbeef);
            assert_eq!(VirtualAlloc(&mut ctx, Ptr::new(0), 0, 0x2000, 1), 0);
            assert_eq!(last_error(), 87);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/profile.c reads the file and the
// names through the ANSI code page (Windows-1252), where 0x85 is U+2026, not whitespace)
/// GetPrivateProfileStringA: a key named in cp1252 (0xE9) matches the file's, and a value
/// ending in 0x85 keeps it (not trimmed as U+0085).
#[test]
fn private_profile_names_and_values_are_cp1252() {
    in_own_process(
        concat!(
            module_path!(),
            "::private_profile_names_and_values_are_cp1252"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("ini1252");
            std::fs::write(dir.join("c.ini"), b"[S]\r\ncaf\xe9=v\x85\r\n").unwrap();
            put_a(&mut ctx, 0x2000, b".\\c.ini\0");
            put_a(&mut ctx, 0x2100, b"S\0");
            put_a(&mut ctx, 0x2200, b"caf\xe9\0");
            put_a(&mut ctx, 0x2300, b"\0");
            let n = GetPrivateProfileStringA(&mut ctx, 0x2100, 0x2200, 0x2300, 0x3000, 32, 0x2000);
            assert_eq!(n, 2);
            assert_eq!(ctx.memory.read::<[u8; 3]>(0x3000), *b"v\x85\0");
        },
    );
}
