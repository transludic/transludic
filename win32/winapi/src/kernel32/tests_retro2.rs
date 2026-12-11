//! kernel32 fixes from the second review of k32retro-fixes (4cb25af6, traces/review-verdicts/
//! k32retro-fixes in deusex-web): each test fails without its fix. Expected behaviour from
//! Microsoft's docs or Wine.

use super::*;
use crate::Ptr;
use crate::test_util::{CALLBACK_A, context, in_own_process};

/// `s` (with its NUL) at `addr`.
fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, *b);
    }
}

/// A fresh current directory of the test's own.
fn own_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("winapi-k32retro2-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    dir
}

/// This process's CPU time (user + system) in clock ticks, from /proc/self/stat.
fn cpu_ticks() -> u64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    // Fields after the command's closing parenthesis: state is field 3, utime 14, stime 15.
    let rest = &stat[stat.rfind(')').unwrap() + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    f[11].parse::<u64>().unwrap() + f[12].parse::<u64>().unwrap()
}

// provenance: clean (expected behaviour: Microsoft's Sleep docs, INFINITE "the thread never
// wakes"; a waiting thread uses no processor time (Wine: NtDelayExecution blocks))
/// Sleep(INFINITE) while a winmm timer is due that this thread can't run (another thread's pass
/// holds the timers) waits instead of spinning with the turn held.
#[test]
fn sleep_infinite_beside_a_held_timer_pass_does_not_spin() {
    in_own_process(
        concat!(
            module_path!(),
            "::sleep_infinite_beside_a_held_timer_pass_does_not_spin"
        ),
        || {
            let _ctx = context();
            crate::winmm::hold_pass_with_a_due_timer(99, CALLBACK_A);
            std::thread::spawn(|| {
                let mut ctx = context();
                Sleep(&mut ctx, 0xffff_ffff);
            });
            std::thread::sleep(std::time::Duration::from_millis(100));
            let before = cpu_ticks();
            std::thread::sleep(std::time::Duration::from_millis(600));
            let used = cpu_ticks() - before;
            // A spinning loop takes ~60 ticks (100 Hz) of these 600 ms; a waiting one ~0.
            assert!(used < 20, "Sleep(INFINITE) used {used} ticks in 600 ms");
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/profile.c GetPrivateProfileStringA
// converts into len - 1 bytes with WideCharToMultiByte and stores the NUL at buffer[ret])
/// GetPrivateProfileStringA of a value with a character outside the BMP (a UTF-8-BOM file)
/// writes no more than nSize bytes: the bytes are cut, not the characters.
#[test]
fn private_profile_string_stays_inside_the_buffer() {
    in_own_process(
        concat!(
            module_path!(),
            "::private_profile_string_stays_inside_the_buffer"
        ),
        || {
            let mut ctx = context();
            let dir = own_dir("inibmp");
            init_state(0x40_0000, 0..0);
            let mut ini = b"\xef\xbb\xbf[s]\r\nk=a".to_vec();
            ini.extend("\u{1F600}b".as_bytes());
            ini.extend(b"\r\n");
            std::fs::write(dir.join("u.ini"), ini).unwrap();
            put_a(&mut ctx, 0x2000, b".\\u.ini\0");
            put_a(&mut ctx, 0x2100, b"s\0");
            put_a(&mut ctx, 0x2200, b"k\0");
            put_a(&mut ctx, 0x2300, b"\0");
            for i in 0..8 {
                ctx.memory.write::<u8>(0x3000 + i, 0xcc);
            }
            let n = GetPrivateProfileStringA(&mut ctx, 0x2100, 0x2200, 0x2300, 0x3000, 3, 0x2000);
            assert_eq!(n, 2);
            assert_eq!(ctx.memory.read::<[u8; 4]>(0x3000), *b"a?\0\xcc");
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/file.c FindFirstFileExW returns a
// heap pointer, not a kernel handle (FindClose checks FIND_FIRST_MAGIC), so NtDuplicateObject
// refuses it: ERROR_INVALID_HANDLE)
/// DuplicateHandle of a search handle fails with ERROR_INVALID_HANDLE; the search goes on and
/// one FindClose ends it, a second fails.
#[test]
fn search_handles_are_not_duplicated() {
    in_own_process(
        concat!(module_path!(), "::search_handles_are_not_duplicated"),
        || {
            let mut ctx = context();
            let dir = own_dir("dupfind");
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("a.txt"), b"x").unwrap();
            std::fs::write(dir.join("b.txt"), b"y").unwrap();
            let me = GetCurrentProcess(&mut ctx);
            put_a(&mut ctx, 0x2000, b"*.txt\0");
            let find = FindFirstFileA(&mut ctx, Ptr::new(0x2000), Ptr::new(0x4000));
            assert!(!find.is_invalid());
            set_last_error(0xdeadbeef);
            assert!(!DuplicateHandle(
                &mut ctx,
                me,
                find.to_raw(),
                me,
                0x2200,
                0,
                false,
                2
            ));
            assert_eq!(last_error(), 6);
            assert!(FindNextFileA(&mut ctx, find, Ptr::new(0x4000)));
            assert!(FindClose(&mut ctx, find));
            set_last_error(0xdeadbeef);
            assert!(!FindClose(&mut ctx, find));
            assert_eq!(last_error(), 6);
        },
    );
}

// provenance: clean (expected behaviour: Microsoft's DuplicateHandle docs, "the object is not
// destroyed until each handle is closed"; the CRT's _close closes the descriptor's handle only)
/// A file whose OS handle was duplicated survives the CRT's _close of its descriptor; the
/// duplicate then closes once, and a close past it fails.
#[test]
fn crt_close_counts_duplicates() {
    in_own_process(
        concat!(module_path!(), "::crt_close_counts_duplicates"),
        || {
            let mut ctx = context();
            let _dir = own_dir("dupcrt");
            init_state(0x40_0000, 0..0);
            // The CRT's descriptor table lives on the process heap.
            lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            let me = GetCurrentProcess(&mut ctx);
            put_a(&mut ctx, 0x2400, b"c.txt\0");
            let fd = crate::msvcrt::_open(&mut ctx, 0x2400, 0x0102, 0x180); // O_RDWR|O_CREAT
            assert!(fd >= 0);
            let os = crate::msvcrt::_get_osfhandle(&mut ctx, fd);
            assert!(DuplicateHandle(&mut ctx, me, os, me, 0x2500, 0, false, 2));
            assert_eq!(crate::msvcrt::_close(&mut ctx, fd), 0);
            put_a(&mut ctx, 0x2600, b"z");
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    os,
                    Ptr::new(0x2600),
                    1,
                    Ptr::new(0x2700),
                    Ptr::new(0)
                ),
                0
            );
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(os)));
            set_last_error(0xdeadbeef);
            assert!(!CloseHandle(&mut ctx, crate::HANDLE::from_raw(os)));
            assert_eq!(last_error(), 6);
        },
    );
}

/// A C: root with `sub\a\` and `top.txt`, and a CD-ROM D: (`CD1\` with `disc.txt` and `DATA\`),
/// made the current directory before kernel32 looks at it.
fn roots_tree(tag: &str) {
    let dir = own_dir(tag);
    std::fs::create_dir_all(dir.join("CD1").join("DATA")).unwrap();
    std::fs::write(dir.join("CD1").join("disc.txt"), b"d").unwrap();
    std::fs::create_dir_all(dir.join("sub").join("a")).unwrap();
    std::fs::write(dir.join("top.txt"), b"t").unwrap();
    // SAFETY: this child process runs only this test, on one thread, before the first read of
    // THESEUS_CDROM.
    unsafe { std::env::set_var("THESEUS_CDROM", "D,CD1,CD1") };
    init_state(0x40_0000, 0..0);
}

/// The names FindFirstFile's pattern `p` lists.
fn names(p: &str) -> Vec<String> {
    super::file::find_entries(p)
        .into_iter()
        .map(|e| e.name)
        .collect()
}

/// SetCurrentDirectoryA(`to`, with its NUL).
fn cd(ctx: &mut runtime::Context, to: &[u8]) {
    put_a(ctx, 0x2000, to);
    assert!(SetCurrentDirectoryA(ctx, Ptr::new(0x2000)));
}

// provenance: clean (expected behaviour: a drive's root has no "." or ".." entries on Windows;
// "\" is the current drive's root (Microsoft's "Naming Files, Paths, and Namespaces"))
/// "\*" and "/*" list C:'s root (not the current directory) without "." and "..".
#[test]
fn find_root_named_by_a_slash() {
    in_own_process(
        concat!(module_path!(), "::find_root_named_by_a_slash"),
        || {
            let mut ctx = context();
            roots_tree("slashroot");
            cd(&mut ctx, b"sub\0");
            for p in ["\\*", "/*"] {
                let root = names(p);
                assert!(root.iter().any(|n| n == "top.txt"), "{p}: {root:?}");
                assert!(!root.iter().any(|n| n == "." || n == ".."), "{p}: {root:?}");
            }
        },
    );
}

// provenance: clean (expected behaviour: "C:a\" is the directory "a" in C:'s current directory
// (Microsoft's "Naming Files, Paths, and Namespaces"), a directory that lists "." and "..")
/// "C:a\*" is a directory, not a root: "." and ".." are listed.
#[test]
fn find_drive_relative_dir_is_not_a_root() {
    in_own_process(
        concat!(module_path!(), "::find_drive_relative_dir_is_not_a_root"),
        || {
            let mut ctx = context();
            roots_tree("driverel");
            cd(&mut ctx, b"sub\0");
            let a = names("C:a\\*");
            assert_eq!(a, [".", ".."], "{a:?}");
        },
    );
}

// provenance: clean (expected behaviour: a drive's root has no "." or ".." entries on Windows,
// however the pattern reaches it)
/// The CD-ROM's root reached through a relative pattern ("*.*" at D:\, "..\*" from D:\DATA)
/// lists no "." or "..".
#[test]
fn find_cd_root_reached_relatively() {
    in_own_process(
        concat!(module_path!(), "::find_cd_root_reached_relatively"),
        || {
            let mut ctx = context();
            roots_tree("cdroot");
            cd(&mut ctx, b"D:\\\0");
            let here = names("*.*");
            assert!(here.iter().any(|n| n == "disc.txt"), "{here:?}");
            assert!(!here.iter().any(|n| n == "." || n == ".."), "{here:?}");
            cd(&mut ctx, b"DATA\0");
            let up = names("..\\*");
            assert!(up.iter().any(|n| n == "disc.txt"), "{up:?}");
            assert!(!up.iter().any(|n| n == "." || n == ".."), "{up:?}");
        },
    );
}

// provenance: clean (expected behaviour: "\" is the root of the current directory's drive
// (Microsoft's "Naming Files, Paths, and Namespaces"); a drive's root has no parent and lists no
// "." or "..")
/// With the current directory on the CD-ROM (D:\DATA), "\*" lists D:\; from D:\, "..\*" and
/// "D:\..\*" stay at D:\ (no "." or "..", not C:'s files).
#[test]
fn cd_root_is_its_drives_root() {
    in_own_process(
        concat!(module_path!(), "::cd_root_is_its_drives_root"),
        || {
            let mut ctx = context();
            roots_tree("cdfloor");
            cd(&mut ctx, b"D:\\DATA\0");
            let slash = names("\\*");
            assert!(slash.iter().any(|n| n == "disc.txt"), "{slash:?}");
            assert!(
                !slash
                    .iter()
                    .any(|n| n == "top.txt" || n == "." || n == ".."),
                "{slash:?}"
            );
            cd(&mut ctx, b"D:\\\0");
            for p in ["..\\*", "D:\\..\\*"] {
                let up = names(p);
                assert!(up.iter().any(|n| n == "disc.txt"), "{p}: {up:?}");
                assert!(
                    !up.iter().any(|n| n == "top.txt" || n == "." || n == ".."),
                    "{p}: {up:?}"
                );
            }
        },
    );
}

// provenance: clean (expected behaviour: C:\ is the install directory, never a drive's root on
// Windows, so a relative listing of it keeps "." and "..")
/// A CD-ROM whose directory is C:'s root itself (THESEUS_CDROM dir ".") doesn't make relative
/// listings of C:\ lose "." and "..".
#[test]
fn cd_at_the_c_root_keeps_c_listings() {
    in_own_process(
        concat!(module_path!(), "::cd_at_the_c_root_keeps_c_listings"),
        || {
            let _ctx = context();
            let dir = own_dir("cddot");
            std::fs::write(dir.join("top.txt"), b"t").unwrap();
            // SAFETY: this child process runs only this test, on one thread, before the first
            // read of THESEUS_CDROM.
            unsafe { std::env::set_var("THESEUS_CDROM", "D,CD1,.") };
            init_state(0x40_0000, 0..0);
            let here = names("*.*");
            assert_eq!(&here[..2], [".", ".."], "{here:?}");
        },
    );
}

// provenance: clean (expected behaviour: Windows runs winmm timer callbacks on one timer
// thread, one at a time, so a second thread can't run them while one does)
/// run_timers says whether this thread ran the due timers: not while another thread's pass
/// holds them (Sleep(INFINITE) then sleeps a millisecond instead of spinning), yes otherwise.
#[test]
fn run_timers_reports_a_held_pass() {
    in_own_process(
        concat!(module_path!(), "::run_timers_reports_a_held_pass"),
        || {
            let mut ctx = context();
            crate::winmm::hold_pass_with_a_due_timer(99, crate::test_util::CALLBACK_A);
            assert!(!crate::winmm::run_timers(&mut ctx));
            crate::winmm::thread_exiting(99);
            // The pass free: this thread runs the due timer (CALLBACK_A).
            let ran = std::rc::Rc::new(std::cell::Cell::new(false));
            let seen = ran.clone();
            crate::test_util::ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |_, addr, _| {
                    seen.set(seen.get() || addr == CALLBACK_A)
                }))
            });
            assert!(crate::winmm::run_timers(&mut ctx));
            assert!(ran.get(), "the due timer's callback ran");
        },
    );
}

// provenance: clean (expected behaviour: Windows runs a due timeSetEvent callback while the
// program's thread sleeps forever)
/// Sleep(INFINITE) runs a timer that is due when this thread can take the pass. Sleep never
/// returns, so the callback ends the child test with the panic it expects; the parent, seeing
/// the child pass, panics the same way (a child whose Sleep returned fails: "did not panic").
#[test]
#[should_panic(expected = "the due timer ran during Sleep(INFINITE)")]
fn sleep_infinite_runs_a_due_timer() {
    let out = crate::test_util::in_own_process_output(
        concat!(module_path!(), "::sleep_infinite_runs_a_due_timer"),
        || {
            let mut ctx = context();
            crate::winmm::hold_pass_with_a_due_timer(99, CALLBACK_A);
            crate::winmm::thread_exiting(99);
            crate::test_util::ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|_, addr, _| {
                    if addr == CALLBACK_A {
                        panic!("the due timer ran during Sleep(INFINITE)");
                    }
                }))
            });
            Sleep(&mut ctx, 0xffff_ffff);
        },
    );
    // The parent (the child's output is empty): its child panicked as expected.
    if !out.is_empty() {
        panic!("the due timer ran during Sleep(INFINITE)");
    }
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/profile.c GetPrivateProfileIntA
// converts the names with the ANSI code page (Windows-1252) as it reads the file)
/// GetPrivateProfileIntA finds a section and key named in cp1252 (0xE9, 0x80).
#[test]
fn private_profile_int_names_are_cp1252() {
    in_own_process(
        concat!(module_path!(), "::private_profile_int_names_are_cp1252"),
        || {
            let mut ctx = context();
            let dir = own_dir("iniint");
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("i.ini"), b"[caf\xe9]\r\nprix\x80=42\r\n").unwrap();
            put_a(&mut ctx, 0x2000, b".\\i.ini\0");
            put_a(&mut ctx, 0x2100, b"caf\xe9\0");
            put_a(&mut ctx, 0x2200, b"prix\x80\0");
            assert_eq!(
                GetPrivateProfileIntA(&mut ctx, 0x2100, 0x2200, 7, 0x2000),
                42
            );
        },
    );
}
