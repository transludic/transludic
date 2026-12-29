//! Cross-boundary `kernel32` + `msvcrt` tests moved from `win32/winapi/src/kernel32/` when
//! `msvcrt` was split into `win32/winapi_msvcrt`.

use crate::kernel32::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr, Uptr};
use runtime::{Cont, Context, RETURN_FROM_X86_ADDR32};

fn put_a(ctx: &mut Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn own_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("winapi-msvcrt-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    dir
}

fn overlay_tree(tag: &str, real: &[(&str, &[u8])], over: &[(&str, &[u8])]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("winapi-cow-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("Save")).unwrap();
    std::fs::create_dir_all(root.join("ov").join("Save")).unwrap();
    for (n, b) in real {
        std::fs::write(root.join("Save").join(n), b).unwrap();
    }
    for (n, b) in over {
        let p = root.join("ov").join("Save").join(n);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }
    std::env::set_current_dir(&root).unwrap();
    // SAFETY: this child process runs only this test, on one thread, before the first read.
    unsafe { std::env::set_var("THESEUS_OVERLAY", "ov") };
    root
}

fn guest_bytes(name: &str) -> Option<Vec<u8>> {
    std::fs::read(resolve_path(name)).ok()
}

fn drive_tree(tag: &str) -> std::path::PathBuf {
    let base = std::env::temp_dir().join(format!("winapi-k32drv-{tag}-{}", std::process::id()));
    let c = base.join("c");
    std::fs::create_dir_all(c.join("GAME")).unwrap();
    std::fs::create_dir_all(c.join("CD1").join("DATA")).unwrap();
    std::fs::write(base.join("secret.txt"), b"s").unwrap();
    std::fs::write(c.join("top.txt"), b"t").unwrap();
    std::fs::write(c.join("CD1").join("disc.txt"), b"d").unwrap();
    std::fs::write(c.join("CD1").join("setup.ini"), b"i").unwrap();
    std::env::set_current_dir(&c).unwrap();
    // SAFETY: this child process runs only this test, on one thread, before the first read of
    // THESEUS_CDROM.
    unsafe { std::env::set_var("THESEUS_CDROM", "D,CD1,CD1") };
    init_state(0x40_0000, 0..0);
    c
}

/// A process with the low 64 KB and a process heap mapped.
fn process() -> Context {
    const SIZE: usize = 0x800_0000;
    let ctx = crate::test_util::context_with(SIZE);
    crate::kernel32::init_state(0x40_0000, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(SIZE);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
    ctx
}

// provenance: clean (expected behaviour: C fopen "a" appends, "w" truncates)
/// msvcrt fopen "a" and "w" of overlay files: real copies (appended to, emptied), the overlay's
/// copies unchanged; "r" reads the overlay's.
#[test]
fn crt_fopen_for_writing_copies_up() {
    in_own_process(
        concat!(module_path!(), "::crt_fopen_for_writing_copies_up"),
        || {
            let root = overlay_tree("fopen", &[], &[("a.txt", b"one"), ("w.txt", b"old")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2000, b"Save\\a.txt\0");
            put_a(&mut ctx, 0x2100, b"a\0");
            let f = crate::msvcrt::fopen(&mut ctx, 0x2000, 0x2100);
            assert_ne!(f, 0);
            put_a(&mut ctx, 0x2200, b"two\0");
            assert!(crate::msvcrt::fputs(&mut ctx, 0x2200, f) >= 0);
            assert_eq!(crate::msvcrt::fclose(&mut ctx, f), 0);
            assert_eq!(std::fs::read(root.join("Save/a.txt")).unwrap(), b"onetwo");
            assert_eq!(std::fs::read(root.join("ov/Save/a.txt")).unwrap(), b"one");
            put_a(&mut ctx, 0x2000, b"Save\\w.txt\0");
            put_a(&mut ctx, 0x2100, b"w\0");
            let f = crate::msvcrt::fopen(&mut ctx, 0x2000, 0x2100);
            assert_ne!(f, 0);
            assert_eq!(crate::msvcrt::fclose(&mut ctx, f), 0);
            assert_eq!(guest_bytes("Save\\w.txt").unwrap(), b"");
            assert_eq!(std::fs::read(root.join("ov/Save/w.txt")).unwrap(), b"old");
        },
    );
}

// provenance: clean (expected behaviour: _O_CREAT|_O_EXCL fails EEXIST on an existing file,
// Wine's msvcrt file.c _wsopen_dispatch maps it to CREATE_NEW)
/// _sopen(_O_CREAT|_O_EXCL|_O_TRUNC) of an overlay file: EEXIST and nothing copied up (review
/// of k32cow 1ef99410, bug 2: an empty real copy masked the overlay's).
#[test]
fn crt_exclusive_create_of_an_overlay_file_changes_nothing() {
    in_own_process(
        concat!(
            module_path!(),
            "::crt_exclusive_create_of_an_overlay_file_changes_nothing"
        ),
        || {
            let root = overlay_tree(
                "excl",
                &[],
                &[("e.sav", b"overlay"), ("Deep/d.sav", b"overlay")],
            );
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2000, b"Save\\e.sav\0");
            // _O_WRONLY | _O_CREAT | _O_TRUNC | _O_EXCL
            let fd = crate::msvcrt::_open(&mut ctx, 0x2000, 0x1 | 0x100 | 0x200 | 0x400, 0x180);
            assert_eq!(fd, -1);
            let errno = crate::msvcrt::_errno(&mut ctx);
            assert_eq!(ctx.memory.read::<i32>(errno), 17); // EEXIST
            assert!(!root.join("Save/e.sav").exists());
            assert_eq!(guest_bytes("Save\\e.sav").unwrap(), b"overlay");
            // In a directory only the overlay has: no real directory is made for the failure.
            put_a(&mut ctx, 0x2000, b"Save\\Deep\\d.sav\0");
            let fd = crate::msvcrt::_open(&mut ctx, 0x2000, 0x1 | 0x100 | 0x400, 0x180);
            assert_eq!(fd, -1);
            assert!(!root.join("Save/Deep").exists());
        },
    );
}

// provenance: clean (expected behaviour: _O_RDONLY|_O_CREAT is OPEN_ALWAYS with GENERIC_READ in
// Wine's msvcrt file.c _wsopen_dispatch: an existing file opens for reading, a missing one is
// made)
/// _open(_O_RDONLY|_O_CREAT): an overlay file (read-only on the host, as a shared overlay is)
/// opens for reading with its contents, nothing copied up; a missing file in a directory only
/// the overlay has is made in a real directory (review of k32cow 1ef99410, bug 7).
#[test]
fn crt_read_only_create_mirrors_create_file() {
    in_own_process(
        concat!(module_path!(), "::crt_read_only_create_mirrors_create_file"),
        || {
            let root = overlay_tree("rdcreat", &[], &[("r.sav", b"overlay"), ("Deep/x", b"x")]);
            let ov = root.join("ov/Save/r.sav");
            let mut perms = std::fs::metadata(&ov).unwrap().permissions();
            perms.set_readonly(true);
            std::fs::set_permissions(&ov, perms).unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2000, b"Save\\r.sav\0");
            let fd = crate::msvcrt::_open(&mut ctx, 0x2000, 0x100 | 0x8000, 0x180);
            assert!(fd >= 0);
            assert_eq!(crate::msvcrt::_read(&mut ctx, fd, 0x3000, 16), 7);
            assert_eq!(crate::msvcrt::_close(&mut ctx, fd), 0);
            assert!(!root.join("Save/r.sav").exists());
            put_a(&mut ctx, 0x2000, b"Save\\Deep\\new.sav\0");
            let fd = crate::msvcrt::_open(&mut ctx, 0x2000, 0x100 | 0x8000, 0x180);
            assert!(fd >= 0);
            assert_eq!(crate::msvcrt::_close(&mut ctx, fd), 0);
            assert!(root.join("Save/Deep/new.sav").exists());
            assert!(!root.join("ov/Save/Deep/new.sav").exists());
        },
    );
}

// provenance: clean (expected values: the directory loop of Wine's kernel32 tests file.c
// test_CreateFile, 4572-4601: a directory is never opened or made as a file, ERROR_ACCESS_DENIED,
// errno EACCES through the CRT; _O_RDONLY|_O_TRUNC from native msvcrt 6.00 and msvcr71,
// probes/msvcrt_stdio_ms*.native.txt: opens, errno 0, size 0 after)
/// Review 2 of k32cow, items 2 and 3: every writer refuses a directory only the overlay has
/// (_open with _O_CREAT, fopen "w"/"a", WritePrivateProfileString, CopyFile's destination), no
/// real file masking it; _open(_O_RDONLY|_O_TRUNC) of an overlay file empties a real copy,
/// never the overlay's.
#[test]
fn every_writer_refuses_an_overlay_directory_name() {
    in_own_process(
        concat!(
            module_path!(),
            "::every_writer_refuses_an_overlay_directory_name"
        ),
        || {
            let root = overlay_tree(
                "writers",
                &[("src.sav", b"src")],
                &[("Dir/x.sav", b"x"), ("t.sav", b"overlay")],
            );
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            let errno = |ctx: &mut Context| {
                let at = crate::msvcrt::_errno(ctx);
                ctx.memory.read::<i32>(at)
            };
            put_a(&mut ctx, 0x2000, b"Save\\Dir\0");
            // _O_WRONLY|_O_CREAT, _O_RDONLY|_O_CREAT, _O_WRONLY|_O_CREAT|_O_EXCL
            for oflag in [0x1 | 0x100, 0x100, 0x1 | 0x100 | 0x400] {
                assert_eq!(crate::msvcrt::_open(&mut ctx, 0x2000, oflag, 0x180), -1);
                assert_eq!(errno(&mut ctx), 13, "{oflag:#x}"); // EACCES
            }
            for mode in [&b"w\0"[..], b"a\0"] {
                put_a(&mut ctx, 0x2100, mode);
                assert_eq!(crate::msvcrt::fopen(&mut ctx, 0x2000, 0x2100), 0);
                assert_eq!(errno(&mut ctx), 13);
            }
            put_a(&mut ctx, 0x2200, b"S\0");
            put_a(&mut ctx, 0x2300, b"k\0");
            put_a(&mut ctx, 0x2400, b"v\0");
            put_a(&mut ctx, 0x2500, b".\\Save\\Dir\0");
            set_last_error(0xdeadbeef);
            assert!(!WritePrivateProfileStringA(
                &mut ctx, 0x2200, 0x2300, 0x2400, 0x2500
            ));
            assert_eq!(last_error(), 5);
            // Deleting a key (NULL string) or a whole section (NULL key) is refused the same.
            set_last_error(0xdeadbeef);
            assert!(!WritePrivateProfileStringA(
                &mut ctx, 0x2200, 0x2300, 0, 0x2500
            ));
            assert_eq!(last_error(), 5);
            set_last_error(0xdeadbeef);
            assert!(!WritePrivateProfileStringA(&mut ctx, 0x2200, 0, 0, 0x2500));
            assert_eq!(last_error(), 5);
            // fopen "r" is EACCES as _open(_O_RDONLY) is.
            put_a(&mut ctx, 0x2100, b"r\0");
            assert_eq!(crate::msvcrt::fopen(&mut ctx, 0x2000, 0x2100), 0);
            assert_eq!(errno(&mut ctx), 13);
            assert_eq!(crate::msvcrt::_open(&mut ctx, 0x2000, 0, 0), -1);
            assert_eq!(errno(&mut ctx), 13);
            put_a(&mut ctx, 0x2600, b"Save\\src.sav\0");
            set_last_error(0xdeadbeef);
            assert!(!CopyFileA(
                &mut ctx,
                Ptr::new(0x2600),
                Ptr::new(0x2000),
                false
            ));
            assert_eq!(last_error(), 5);
            assert!(!root.join("Save/Dir").exists());
            assert_eq!(guest_bytes("Save\\Dir\\x.sav").unwrap(), b"x");
            // _O_RDONLY|_O_TRUNC of an overlay file: as Microsoft's msvcrt does to a real one
            // (probes/msvcrt_stdio_ms*.native.txt), it opens with errno 0 and the file is
            // empty after; the emptying is a real copy, the overlay's copy keeps its bytes.
            put_a(&mut ctx, 0x2000, b"Save\\t.sav\0");
            let at = crate::msvcrt::_errno(&mut ctx);
            ctx.memory.write::<i32>(at, 0);
            let fd = crate::msvcrt::_open(&mut ctx, 0x2000, 0x200, 0x180);
            assert!(fd > 2);
            assert_eq!(errno(&mut ctx), 0);
            assert_eq!(crate::msvcrt::_read(&mut ctx, fd, 0x3000, 16), 0);
            assert_eq!(crate::msvcrt::_close(&mut ctx, fd), 0);
            assert_eq!(std::fs::read(root.join("Save/t.sav")).unwrap(), b"");
            assert_eq!(guest_bytes("Save\\t.sav").unwrap(), b"");
            assert_eq!(
                std::fs::read(root.join("ov/Save/t.sav")).unwrap(),
                b"overlay"
            );
        },
    );
}

// provenance: clean (expected behaviour: Wine 12 dlls/msvcrt/dir.c _wchdir calls
// SetCurrentDirectoryW; _getcwd and _fullpath read the same current directory)
/// msvcrt's _chdir onto D: is the same current directory kernel32 sees.
#[test]
fn msvcrt_chdir_onto_d() {
    in_own_process(concat!(module_path!(), "::msvcrt_chdir_onto_d"), || {
        let mut ctx = context();
        let c = drive_tree("crtchdir");
        put_a(&mut ctx, 0x2000, b"D:\\DATA\0");
        assert_eq!(crate::msvcrt::_chdir(&mut ctx, 0x2000), 0);
        assert_eq!(current_dir_win(), "D:\\DATA");
        assert_eq!(resolve_real("..\\disc.txt"), c.join("CD1").join("disc.txt"));
        put_a(&mut ctx, 0x2000, b"D:..\\..\\..\\..\0");
        assert_eq!(crate::msvcrt::_chdir(&mut ctx, 0x2000), 0);
        assert_eq!(current_dir_win(), "D:\\");
    });
}

// provenance: clean (expected behaviour: Wine dlls/msvcrt/dir.c _chdir calls SetCurrentDirectoryA,
// so kernel32's current directory is the one _chdir set)
/// msvcrt's _chdir changes kernel32's current directory too: after a SetCurrentDirectoryA, a
/// _chdir is what GetCurrentDirectoryA reports and what relative names resolve against.
#[test]
fn push_msvcrt_chdir_moves_kernel32s_directory() {
    in_own_process(
        concat!(
            module_path!(),
            "::push_msvcrt_chdir_moves_kernel32s_directory"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushchdir");
            std::fs::create_dir_all(dir.join("a")).unwrap();
            std::fs::create_dir_all(dir.join("b")).unwrap();
            std::fs::write(dir.join("b").join("only_in_b.txt"), b"x").unwrap();
            put_a(&mut ctx, 0x2000, b"a\0");
            assert!(SetCurrentDirectoryA(&mut ctx, Ptr::new(0x2000)));
            put_a(&mut ctx, 0x2100, b"..\\b\0");
            assert_eq!(crate::msvcrt::_chdir(&mut ctx, 0x2100), 0);
            let n = GetCurrentDirectoryA(&mut ctx, 260, Ptr::new(0x3000));
            assert!(n > 0);
            let cur = ctx.memory.read_str(0x3000).to_string();
            assert!(cur.ends_with("\\b"), "{cur}");
            put_a(&mut ctx, 0x2200, b"only_in_b.txt\0");
            assert_ne!(GetFileAttributesA(&mut ctx, Ptr::new(0x2200)), u32::MAX);
        },
    );
}

#[test]
fn beginthreadex_fails_when_the_host_cannot_spawn() {
    in_own_process(
        concat!(
            module_path!(),
            "::beginthreadex_fails_when_the_host_cannot_spawn"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x100_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x100_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
                assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
            }
            lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
            set_fail_spawn(true);
            assert_eq!(
                crate::msvcrt::_beginthreadex(&mut ctx, 0, 0, 0x1100, Uptr(0), 0, 0),
                0
            );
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
            let dup = ctx.memory.read::<u32>(0x2500);
            assert_ne!(dup, os);
            assert_eq!(crate::msvcrt::_close(&mut ctx, fd), 0);
            put_a(&mut ctx, 0x2600, b"z");
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    dup,
                    Ptr::new(0x2600),
                    1,
                    Ptr::new(0x2700),
                    Ptr::new(0)
                ),
                0
            );
            assert!(CloseHandle(&mut ctx, HANDLE::from_raw(dup)));
            set_last_error(0xdeadbeef);
            assert!(!CloseHandle(&mut ctx, HANDLE::from_raw(dup)));
            assert_eq!(last_error(), 6);
        },
    );
}

#[test]
fn crt_read_only_marks_follow_their_files() {
    in_own_process(
        concat!(module_path!(), "::crt_read_only_marks_follow_their_files"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x30_0000, 0x4_0000);
            let dir = own_dir("romarks-crt");
            let w = 0x4000_0000u32;
            let ro =
                |ctx: &mut Context, name: u32| GetFileAttributesA(ctx, Ptr::new(name)) & 1 != 0;
            let (a, b) = (0x2000u32, 0x2100u32);
            put_a(&mut ctx, a, b"a.tmp\0");
            put_a(&mut ctx, b, b"b.tmp\0");
            let h = CreateFileA(
                &mut ctx,
                Ptr::new(a),
                w,
                3,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_NEW),
                1,
                0,
            );
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));
            // msvcrt: remove refuses it, rename moves its mark.
            assert_eq!(crate::msvcrt::remove(&mut ctx, a), -1);
            assert!(dir.join("a.tmp").exists());
            assert_eq!(crate::msvcrt::rename(&mut ctx, a, b), 0);
            assert!(ro(&mut ctx, b));
        },
    );
}

#[test]
fn mb_cur_max_func_of_the_c_locale() {
    in_own_process(
        concat!(module_path!(), "::mb_cur_max_func_of_the_c_locale"),
        || {
            let mut ctx = process();
            assert_eq!(crate::msvcrt::___mb_cur_max_func(&mut ctx), 1);
        },
    );
}

// provenance: clean (expected behaviour: Wine 12 dlls/msvcrt/file.c _wrename renames through
// MoveFileExW)
/// Bug 2: msvcrt's rename of an overlay file behaves as MoveFile: copied, the source whited out,
/// the overlay untouched.
#[test]
fn crt_rename_of_an_overlay_file() {
    in_own_process(
        concat!(module_path!(), "::crt_rename_of_an_overlay_file"),
        || {
            let root = overlay_tree("crtmv", &[], &[("a.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\a.sav\0");
            put_a(&mut ctx, 0x2100, b"Save\\c.sav\0");
            assert_eq!(crate::msvcrt::rename(&mut ctx, 0x2000, 0x2100), 0);
            assert_eq!(guest_bytes("Save\\c.sav").unwrap(), b"overlay");
            assert_eq!(guest_bytes("Save\\a.sav"), None);
            assert_eq!(
                std::fs::read(root.join("ov/Save/a.sav")).unwrap(),
                b"overlay"
            );
        },
    );
}

/// sync.c 3014-3017 as interpreted code: `if (!(code = setjmp(buf))) EnterCriticalSection(&cs);`
/// with a vectored handler that leaves by longjmp(buf, ExceptionCode). setjmp's second result is
/// that code, STATUS_INVALID_HANDLE, and the stack is setjmp's. (With 0 there the program enters
/// again without end: the second pass stops at the ud2.)
#[test]
fn longjmp_out_of_enters_exception_keeps_its_value() {
    const CS: u32 = 0x2000;
    const FS: u32 = 0x5000;
    const FRAME: u32 = 0x5100;
    const SETJMP: u32 = 0xfafb_0000;
    const LONGJMP: u32 = 0xfafb_0010;
    const ENTER: u32 = 0xfafb_0020;
    const CODE: u32 = 0x3000;
    const HANDLER: u32 = 0x3100;
    const BUF: u32 = 0x3200;
    const PASS: u32 = 0x3300;
    fn put(ctx: &mut Context, at: &mut u32, bytes: &[u8]) {
        for &b in bytes {
            ctx.memory.write::<u8>(*at, b);
            *at += 1;
        }
    }
    fn push(ctx: &mut Context, at: &mut u32, v: u32) {
        put(ctx, at, &[0x68]);
        put(ctx, at, &v.to_le_bytes());
    }
    fn call(ctx: &mut Context, at: &mut u32, to: u32) {
        let next = *at + 5;
        put(ctx, at, &[0xe8]);
        put(ctx, at, &to.wrapping_sub(next).to_le_bytes());
    }
    in_own_process(
        concat!(
            module_path!(),
            "::longjmp_out_of_enters_exception_keeps_its_value"
        ),
        || {
            runtime::interp_api::set_heap_code(true);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            ctx.thread_id = 1;
            ctx.cpu.regs.fs_base = FS;
            ctx.memory.write::<u32>(FRAME, 0xffff_ffff);
            ctx.memory
                .write::<u32>(FRAME + 4, crate::test_util::CALLBACK_C);
            ctx.memory.write::<u32>(FS, FRAME);
            ctx.blocks = runtime::CodeMap::made(&[
                (SETJMP, crate::msvcrt::_setjmp3_stdcall as runtime::ContFn),
                (LONGJMP, crate::msvcrt::longjmp_stdcall),
                (ENTER, EnterCriticalSection_stdcall),
                (RETURN_FROM_X86_ADDR32, |ctx| ctx.return_from_x86()),
            ]);
            assert!(InitializeCriticalSectionEx(&mut ctx, CS, 0, 0));
            ctx.memory.write::<u32>(CS + 16, 0xdead_beef);
            ctx.memory.write::<u32>(CS + 4, 0);
            AddVectoredExceptionHandler(&mut ctx, 1, HANDLER);
            ctx.memory.write::<u32>(PASS, 1);

            let c = &mut ctx;
            let mut at = CODE;
            push(c, &mut at, BUF);
            call(c, &mut at, SETJMP);
            put(c, &mut at, &[0x83, 0xc4, 0x04]); // add esp, 4
            put(c, &mut at, &[0x85, 0xc0]); // test eax, eax
            put(c, &mut at, &[0x75, 0x14]); // jnz: the ret below
            put(c, &mut at, &[0xff, 0x0d]); // dec dword [PASS]
            put(c, &mut at, &PASS.to_le_bytes());
            put(c, &mut at, &[0x78, 0x0a]); // js: the ud2 below
            push(c, &mut at, CS);
            call(c, &mut at, ENTER);
            put(c, &mut at, &[0x0f, 0x0b]); // ud2: entered twice, or no exception
            put(c, &mut at, &[0xc3]); // ret
            let mut at = HANDLER;
            put(c, &mut at, &[0x8b, 0x44, 0x24, 0x04]); // mov eax, [esp+4]: EXCEPTION_POINTERS
            put(c, &mut at, &[0x8b, 0x00]); // mov eax, [eax]: the record
            put(c, &mut at, &[0xff, 0x30]); // push dword [eax]: ExceptionCode
            push(c, &mut at, BUF);
            call(c, &mut at, LONGJMP);
            put(c, &mut at, &[0x0f, 0x0b]); // ud2

            let esp = ctx.cpu.regs.esp;
            ctx.call32_x86(Cont(Context::enter_func, CODE), vec![]);
            assert_eq!(ctx.cpu.regs.eax, 0xc000_0008, "setjmp's second result");
            assert_eq!(ctx.cpu.regs.esp, esp, "the stack is setjmp's");
        },
    );
}

/// format_msg.c 565-590 (doit: FormatMessageA with a va_list): a '*' width or precision is read
/// from the arguments, and the value after it is the next argument: "%1!*s!" of 4, "t" is
/// "   t"; "%1!4.2u!" of 3 is "  03"; "%1!*.*u!" of 5, 3, 1 is "  001"; "%1!*.*u!,%1!*.*u!" of
/// 5, 3, 1, 4, 2 is "  001, 0002".
#[test]
fn format_message_star_widths_with_a_va_list() {
    in_own_process(
        concat!(
            module_path!(),
            "::format_message_star_widths_with_a_va_list"
        ),
        || {
            crate::register_hooks();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            put_a(&mut ctx, 0x2200, b"t\0");
            for (src, args, want) in [
                (&b"%1!*s!\0"[..], &[4u32, 0x2200][..], "   t"),
                (b"%1!4.2u!\0", &[3], "  03"),
                (b"%1!*.*u!\0", &[5, 3, 1], "  001"),
                (b"%1!*.*u!,%1!*.*u!\0", &[5, 3, 1, 4, 2], "  001, 0002"),
            ] {
                put_a(&mut ctx, 0x1000, src);
                for (i, &a) in args.iter().enumerate() {
                    ctx.memory.write::<u32>(0x2100 + 4 * i as u32, a);
                }
                ctx.memory.write::<u32>(0x2000, 0x2100); // the va_list
                let n = FormatMessageA(&mut ctx, 0x400, 0x1000, 0, 0, 0x3000, 64, 0x2000);
                assert_eq!(ctx.memory.read_str(0x3000), want, "{want:?}");
                assert_eq!(n as usize, want.len(), "{want:?}");
            }
        },
    );
}

#[cfg(feature = "x64")]
mod x64 {
    use super::*;
    use crate::test_util::{CALLBACK_64, HOLD_64, SEEN_64, call_win64};

    const BIG: u64 = 0x1122_3344_5566_7788;
    const SELF: u32 = u32::MAX;

    fn wait_for_argument(ctx: &mut Context, n: u32, value: u64) {
        for _ in 0..500 {
            if ctx.memory.read::<u64>(SEEN_64 + 8 * n) == value {
                return;
            }
            SleepEx(ctx, 10, false);
        }
        assert_eq!(ctx.memory.read::<u64>(SEEN_64 + 8 * n), value);
    }

    #[test]
    fn beginthread_parameters_x64() {
        in_own_process(
            concat!(module_path!(), "::beginthread_parameters_x64"),
            || {
                let mut ctx = process();
                let start = u64::from(CALLBACK_64);
                let args = [0, 0, start, BIG + 1, 0, 0];
                let h = call_win64(&mut ctx, crate::msvcrt::_beginthreadex_win64, &args);
                assert_ne!(h, 0);
                let h = HANDLE::from_raw(h as u32);
                assert_eq!(WaitForSingleObject(&mut ctx, h, 5000), 0);
                assert_eq!(ctx.memory.read::<u64>(SEEN_64), BIG + 1, "_beginthreadex");

                let args = [start, 0, BIG + 2];
                let h = call_win64(&mut ctx, crate::msvcrt::_beginthread_win64, &args);
                assert_ne!(h as u32, u32::MAX);
                wait_for_argument(&mut ctx, 0, BIG + 2);
            },
        );
    }

    /// The routine (it returns 1) has no exit code to give.
    #[test]
    fn beginthread_exit_code_is_zero() {
        use std::sync::atomic::Ordering::SeqCst;
        in_own_process(
            concat!(module_path!(), "::beginthread_exit_code_is_zero"),
            || {
                let mut ctx = process();
                let args = [u64::from(CALLBACK_64), 0, 0];
                // The thread's end closes its handle, so it is held until there is a second one.
                HOLD_64.store(true, SeqCst);
                let h = call_win64(&mut ctx, crate::msvcrt::_beginthread_win64, &args) as u32;
                assert_ne!(h, u32::MAX);
                let to = 0x3050;
                assert!(DuplicateHandle(&mut ctx, SELF, h, SELF, to, 0, false, 2));
                HOLD_64.store(false, SeqCst);
                let h = HANDLE::from_raw(ctx.memory.read::<u32>(to));
                assert_eq!(WaitForSingleObject(&mut ctx, h, 5000), 0);
                assert!(GetExitCodeThread(&mut ctx, h, Ptr::new(0x3060)));
                assert_eq!(ctx.memory.read::<u32>(0x3060), 0, "the exit code");
            },
        );
    }
}
