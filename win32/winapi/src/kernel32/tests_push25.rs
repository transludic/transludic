//! push25 (k32cov lane): checks for the kernel32 functions winapi lacked or stubbed, each against
//! Wine 12: ported Wine conformance checks (marked wine-data, with the Wine test and lines) and
//! Wine 12 runs of deusex-web tools/wineprobe programs (marked clean). A topic module of its own,
//! so new tests don't append to the shared wine_ported_tests.rs.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &[u16]) {
    for (i, &u) in s.iter().enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

fn get_w(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u16> {
    (0..n)
        .map(|i| ctx.memory.read::<u16>(addr + 2 * i as u32))
        .collect()
}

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

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn own_dir(tag: &str) -> std::path::PathBuf {
    super::test_tmpdir::fresh_dir(&format!("winapi-k32cov-{tag}"))
}

// ---- push25: functions winapi lacked or stubbed, against Wine 12
// (tools/wineprobe/kernel32_push_missing.c, recorded under wine-12.0-rc1)

// provenance: clean (expected values: a Wine 12 run of tools/wineprobe/kernel32_push_missing.c)
/// Serial ports and console input on a file, NULL and INVALID_HANDLE_VALUE: Wine 12 fails
/// every Comm call with ERROR_INVALID_HANDLE, except a NULL DCB or timeouts pointer and an
/// EscapeCommFunction function out of 1..=9 (ERROR_INVALID_PARAMETER first) and
/// SetCommTimeouts on a file (ERROR_NOT_SUPPORTED); the console input calls are
/// ERROR_INVALID_HANDLE with the count 0 (Peek/Read) or untouched.
#[test]
fn push_comm_and_console_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_comm_and_console_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushcomm");
            put_a(&mut ctx, 0x2000, b"push_missing.tmp\0");
            let file = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            assert!(!file.is_invalid());
            let (dcb, buf, count) = (0x3000u32, 0x3100u32, 0x3200u32);
            let r = |ctx: &mut runtime::Context, f: &dyn Fn(&mut runtime::Context) -> bool| {
                set_last_error(0xdeadbeef);
                let ok = f(ctx);
                (ok, last_error())
            };
            for (h, name) in [(file.to_raw(), "file"), (0, "NULL"), (u32::MAX, "INVALID")] {
                let timeouts_error = if name == "file" { 50 } else { 6 };
                assert_eq!(
                    r(&mut ctx, &|c| GetCommState(c, h, dcb)),
                    (false, 6),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| GetCommState(c, h, 0)),
                    (false, 87),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| SetCommState(c, h, dcb)),
                    (false, 6),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| SetCommState(c, h, 0)),
                    (false, 87),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| SetCommTimeouts(c, h, dcb)),
                    (false, timeouts_error),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| ClearCommError(c, h, buf, dcb)),
                    (false, 6),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| EscapeCommFunction(c, h, 5)),
                    (false, 6),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| EscapeCommFunction(c, h, 0)),
                    (false, 87),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| EscapeCommFunction(c, h, 10)),
                    (false, 87),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| GetCommModemStatus(c, h, buf)),
                    (false, 6),
                    "{name}"
                );
                assert_eq!(r(&mut ctx, &|c| PurgeComm(c, h, 0xc)), (false, 6), "{name}");
                assert_eq!(
                    r(&mut ctx, &|c| SetupComm(c, h, 1024, 1024)),
                    (false, 6),
                    "{name}"
                );
                ctx.memory.write::<u32>(count, 77);
                assert_eq!(
                    r(&mut ctx, &|c| GetNumberOfConsoleInputEvents(c, h, count)),
                    (false, 6)
                );
                assert_eq!(ctx.memory.read::<u32>(count), 77);
                ctx.memory.write::<u32>(count, 77);
                assert_eq!(
                    r(&mut ctx, &|c| PeekConsoleInputA(c, h, buf, 2, count)),
                    (false, 6)
                );
                assert_eq!(ctx.memory.read::<u32>(count), 0);
                ctx.memory.write::<u32>(count, 77);
                assert_eq!(
                    r(&mut ctx, &|c| ReadConsoleA(c, h, buf, 64, count, 0)),
                    (false, 6)
                );
                assert_eq!(ctx.memory.read::<u32>(count), 0);
                ctx.memory.write::<u32>(count, 77);
                assert_eq!(
                    r(&mut ctx, &|c| ReadConsoleInputA(c, h, buf, 2, count)),
                    (false, 6)
                );
                assert_eq!(ctx.memory.read::<u32>(count), 0);
                ctx.memory.write::<u32>(count, 77);
                assert_eq!(r(&mut ctx, &|c| GetConsoleMode(c, h, count)), (false, 6));
                assert_eq!(ctx.memory.read::<u32>(count), 77);
                assert_eq!(r(&mut ctx, &|c| SetConsoleMode(c, h, 1)), (false, 6));
            }
            // Beep: TRUE (Microsoft's Beep docs: nonzero on success; Wine's ERROR_INVALID_ACCESS
            // left behind by its failed console ioctl isn't Windows behaviour).
            assert!(r(&mut ctx, &|c| Beep(c, 440, 1)).0);
            assert!(CloseHandle(&mut ctx, file));
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// provenance: clean (expected values: a Wine 12 run of tools/wineprobe/kernel32_push_missing.c)
/// OVERLAPPED I/O on a synchronous handle (Wine 12): the write and read happen at Offset, the
/// file pointer ends after them, Internal/InternalHigh are the status and count, and the
/// event is signaled; reading past the end is FALSE with ERROR_HANDLE_EOF, Internal
/// STATUS_END_OF_FILE, *count 0, the event still signaled, where a plain read is TRUE with 0.
/// GetOverlappedResult reports Internal: 0 -> TRUE with InternalHigh, STATUS_END_OF_FILE ->
/// ERROR_HANDLE_EOF, STATUS_PENDING without waiting -> ERROR_IO_INCOMPLETE (count untouched).
#[test]
fn push_overlapped_io_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_overlapped_io_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushov");
            put_a(&mut ctx, 0x2000, b"push_ov.tmp\0");
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            let ev = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            let (ov, n, data, rd) = (0x3000u32, 0x3100u32, 0x3200u32, 0x3300u32);
            put_a(&mut ctx, data, b"abcdef");
            let set_ov = |ctx: &mut runtime::Context, offset: u32| {
                for i in 0..5 {
                    ctx.memory.write::<u32>(ov + 4 * i, 0);
                }
                ctx.memory.write::<u32>(ov + 8, offset);
                ctx.memory.write::<u32>(ov + 16, ev.to_raw());
            };
            let signaled = |ctx: &mut runtime::Context| {
                let s = WaitForSingleObject(ctx, ev, 0) == 0;
                ResetEvent(ctx, ev);
                s
            };
            set_ov(&mut ctx, 4);
            ctx.memory.write::<u32>(n, 77);
            assert_eq!(
                WriteFile(
                    &mut ctx,
                    f.to_raw(),
                    Ptr::new(data),
                    6,
                    Ptr::new(n),
                    Ptr::new(ov)
                ),
                1
            );
            assert_eq!(
                (
                    ctx.memory.read::<u32>(n),
                    ctx.memory.read::<u32>(ov),
                    ctx.memory.read::<u32>(ov + 4)
                ),
                (6, 0, 6)
            );
            assert!(signaled(&mut ctx));
            assert_eq!(GetFileSize(&mut ctx, f, Ptr::new(0)), 10);

            set_ov(&mut ctx, 6);
            ctx.memory.write::<u32>(n, 77);
            assert!(ReadFile(
                &mut ctx,
                f,
                Ptr::new(rd),
                3,
                Ptr::new(n),
                Ptr::new(ov)
            ));
            assert_eq!(get_a(&ctx, rd, 3), b"cde");
            assert_eq!(
                (
                    ctx.memory.read::<u32>(n),
                    ctx.memory.read::<u32>(ov),
                    ctx.memory.read::<u32>(ov + 4)
                ),
                (3, 0, 3)
            );
            assert!(signaled(&mut ctx));
            assert_eq!(
                SetFilePointer(&mut ctx, f, 0, Ptr::new(0), Ok(MoveMethod::FILE_CURRENT)),
                9
            );

            set_ov(&mut ctx, 100);
            ctx.memory.write::<u32>(n, 77);
            set_last_error(0xdeadbeef);
            assert!(!ReadFile(
                &mut ctx,
                f,
                Ptr::new(rd),
                3,
                Ptr::new(n),
                Ptr::new(ov)
            ));
            assert_eq!(last_error(), 38);
            assert_eq!(
                (
                    ctx.memory.read::<u32>(n),
                    ctx.memory.read::<u32>(ov),
                    ctx.memory.read::<u32>(ov + 4)
                ),
                (0, 0xc000_0011, 0)
            );
            assert!(signaled(&mut ctx));
            SetFilePointer(&mut ctx, f, 100, Ptr::new(0), Ok(MoveMethod::FILE_BEGIN));
            ctx.memory.write::<u32>(n, 77);
            assert!(ReadFile(
                &mut ctx,
                f,
                Ptr::new(rd),
                3,
                Ptr::new(n),
                Ptr::new(0)
            ));
            assert_eq!(ctx.memory.read::<u32>(n), 0);

            let result = |ctx: &mut runtime::Context, internal: u32, high: u32| {
                ctx.memory.write::<u32>(ov, internal);
                ctx.memory.write::<u32>(ov + 4, high);
                ctx.memory.write::<u32>(n, 77);
                set_last_error(0xdeadbeef);
                let ok = GetOverlappedResult(ctx, f.to_raw(), ov, n, false);
                (ok, last_error(), ctx.memory.read::<u32>(n))
            };
            assert_eq!(result(&mut ctx, 0, 1234), (true, 0, 1234));
            assert_eq!(result(&mut ctx, 0xc000_0011, 5), (false, 38, 5));
            assert_eq!(result(&mut ctx, 0x103, 5), (false, 996, 77));
            assert!(CloseHandle(&mut ctx, f));
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// provenance: clean (expected values: a Wine 12 run of tools/wineprobe/kernel32_push_missing.c)
/// _lcreat/_lwrite/_llseek/_hwrite/_lread/_hread/_lclose/_lopen, SearchPathA and OpenFile
/// as Wine 12 runs them.
#[test]
fn push_lfile_searchpath_openfile_follow_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::push_lfile_searchpath_openfile_follow_wine"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushlfile");
            let (name, text, rd) = (0x2000u32, 0x2100u32, 0x2200u32);
            put_a(&mut ctx, name, b"push_l.tmp\0");
            put_a(&mut ctx, text, b"hello world");
            let hf = _lcreat(&mut ctx, name, 0);
            assert_ne!(hf, u32::MAX);
            assert_eq!(_lwrite(&mut ctx, hf, text, 11), 11);
            assert_eq!(_llseek(&mut ctx, hf, 0, 2), 11);
            assert_eq!(_llseek(&mut ctx, hf, 6, 0), 6);
            assert_eq!(_hwrite(&mut ctx, hf, text, 0), 0);
            assert_eq!(
                GetFileSize(&mut ctx, crate::HANDLE::from_raw(hf), Ptr::new(0)),
                6
            );
            assert_eq!(_llseek(&mut ctx, hf, 0, 0), 0);
            put_a(&mut ctx, rd, &[0; 16]);
            assert_eq!(_lread(&mut ctx, hf, rd, 16), 6);
            assert_eq!(get_a(&ctx, rd, 7), b"hello \0");
            assert_eq!(_hread(&mut ctx, hf, rd, 16), 0);
            set_last_error(0xdeadbeef);
            assert_eq!(_llseek(&mut ctx, hf, -1, 0), u32::MAX);
            assert_eq!(last_error(), 131);
            assert_eq!(_llseek(&mut ctx, hf, 0, 3), u32::MAX);
            assert_eq!(last_error(), 87);
            assert_eq!(_lclose(&mut ctx, hf), 0);
            let hf2 = _lopen(&mut ctx, name, 0); // OF_READ
            assert_ne!(hf2, u32::MAX);
            set_last_error(0xdeadbeef);
            assert_eq!(_lwrite(&mut ctx, hf2, text, 2), u32::MAX);
            assert_eq!(last_error(), 5);
            _lclose(&mut ctx, hf2);
            put_a(&mut ctx, 0x2300, b"no_such_l.tmp\0");
            set_last_error(0xdeadbeef);
            assert_eq!(_lopen(&mut ctx, 0x2300, 0), u32::MAX);
            assert_eq!(last_error(), 2);

            // SearchPathA: a buffer too small gives the size needed (with the NUL); the part is the
            // name; an extension is added only to a name without one; a path "." searches the
            // current directory, as ".\name" does; a missing file is ERROR_FILE_NOT_FOUND, a blank
            // name ERROR_INVALID_PARAMETER.
            let (full, part) = (0x4000u32, 0x2400u32);
            let search = |ctx: &mut runtime::Context, path: u32, name: u32, ext: u32, size: u32| {
                set_last_error(0xdeadbeef);
                let n = SearchPathA(ctx, path, name, ext, size, full, part);
                (n, last_error())
            };
            let (n, _) = search(&mut ctx, 0, name, 0, 0x200);
            assert!(n > 0);
            let found = String::from_utf8(get_a(&ctx, full, n as usize)).unwrap();
            assert!(found.ends_with("\\push_l.tmp"), "{found}");
            assert_eq!(ctx.memory.read::<u8>(full + n), 0);
            assert_eq!(
                get_a(&ctx, ctx.memory.read::<u32>(part), 11),
                b"push_l.tmp\0"
            );
            // A buffer without room for the terminator: the size needed, nothing stored.
            assert_eq!(search(&mut ctx, 0, name, 0, n), (n + 1, 0xdeadbeef));
            put_a(&mut ctx, 0x2500, b"push_l\0");
            put_a(&mut ctx, 0x2510, b".tmp\0");
            put_a(&mut ctx, 0x2520, b".xyz\0");
            put_a(&mut ctx, 0x2530, b".\0");
            put_a(&mut ctx, 0x2540, b".\\push_l.tmp\0");
            put_a(&mut ctx, 0x2560, b"no_such_search.tmp\0");
            put_a(&mut ctx, 0x2580, b"  \0");
            assert!(search(&mut ctx, 0, 0x2500, 0x2510, 0x200).0 > 0);
            assert!(search(&mut ctx, 0, name, 0x2520, 0x200).0 > 0);
            assert!(search(&mut ctx, 0x2530, name, 0, 0x200).0 > 0);
            assert!(search(&mut ctx, 0, 0x2540, 0, 0x200).0 > 0);
            assert_eq!(search(&mut ctx, 0, 0x2560, 0, 0x200), (0, 2));
            assert_eq!(search(&mut ctx, 0, 0x2580, 0, 0x200), (0, 87));

            // OpenFile: OF_EXIST is TRUE with cBytes 136, nErrCode 0 and the full path; OF_PARSE
            // returns 0 with fFixedDisk 1; a missing file is HFILE_ERROR with nErrCode 2; OF_READ
            // opens; OF_DELETE deletes and returns TRUE.
            let ofs = 0x5000u32;
            put_a(&mut ctx, ofs, &[0; 136]);
            assert_eq!(OpenFile(&mut ctx, name, ofs, 0x4000), 1);
            assert_eq!(
                (ctx.memory.read::<u8>(ofs), ctx.memory.read::<u16>(ofs + 2)),
                (136, 0)
            );
            assert!(ctx.memory.read_str(ofs + 8).ends_with("\\push_l.tmp"));
            put_a(&mut ctx, ofs, &[0; 136]);
            assert_eq!(OpenFile(&mut ctx, name, ofs, 0x100), 0);
            assert_eq!(ctx.memory.read::<u8>(ofs + 1), 1);
            assert!(ctx.memory.read_str(ofs + 8).ends_with("\\push_l.tmp"));
            put_a(&mut ctx, ofs, &[0; 136]);
            set_last_error(0xdeadbeef);
            assert_eq!(OpenFile(&mut ctx, 0x2300, ofs, 0), u32::MAX);
            assert_eq!((last_error(), ctx.memory.read::<u16>(ofs + 2)), (2, 2));
            let h = OpenFile(&mut ctx, name, ofs, 0);
            assert_ne!(h, u32::MAX);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            assert_eq!(OpenFile(&mut ctx, name, ofs, 0x200), 1);
            assert!(!dir.join("push_l.tmp").exists());
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// provenance: clean (expected values: a Wine 12 run of tools/wineprobe/kernel32_push_missing.c)
/// LoadModule, GetProfileStringA, SetLocalTime, UTRegister/UTUnRegister, OpenProcess,
/// SetThreadPriority/GetThreadPriority and GetThreadContext as Wine 12 runs them.
#[test]
fn push_misc_follow_wine() {
    in_own_process(concat!(module_path!(), "::push_misc_follow_wine"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let _dir = own_dir("pushmisc");
        put_a(&mut ctx, 0x2000, b"no_such_program_xyz.exe\0");
        assert_eq!(LoadModule(&mut ctx, 0x2000, 0), 2);
        assert_eq!(LoadModule(&mut ctx, 0, 0), 2);

        put_a(&mut ctx, 0x2100, b"NoSuchSectionXyz\0");
        put_a(&mut ctx, 0x2120, b"NoKey\0");
        put_a(&mut ctx, 0x2130, b"dflt\0");
        put_a(&mut ctx, 0x2200, &[b'x'; 64]);
        assert_eq!(
            GetProfileStringA(&mut ctx, 0x2100, 0x2120, 0x2130, 0x2200, 64),
            4
        );
        assert_eq!(get_a(&ctx, 0x2200, 5), b"dflt\0");
        put_a(&mut ctx, 0x2200, &[b'x'; 64]);
        assert_eq!(
            GetProfileStringA(&mut ctx, 0x2100, 0x2120, 0x2130, 0x2200, 3),
            2
        );
        assert_eq!(get_a(&ctx, 0x2200, 3), b"df\0");

        let st = 0x2300u32;
        GetLocalTime(&mut ctx, Ptr::new(st));
        set_last_error(0xdeadbeef);
        assert!(SetLocalTime(&mut ctx, st));
        assert_eq!(last_error(), 0xdeadbeef);
        let year = ctx.memory.read::<u16>(st);
        ctx.memory.write::<u16>(st, year + 1);
        assert!(!SetLocalTime(&mut ctx, st));
        assert_eq!(last_error(), 1314);
        ctx.memory.write::<u16>(st + 2, 13);
        assert!(!SetLocalTime(&mut ctx, st));
        assert_eq!(last_error(), 87);

        put_a(&mut ctx, 0x2400, b"nosuch16.dll\0");
        put_a(&mut ctx, 0x2420, b"UTProc\0");
        ctx.memory.write::<u32>(0x2440, 0x1234);
        set_last_error(0xdeadbeef);
        assert!(!UTRegister(
            &mut ctx, 0x40_0000, 0x2400, 0, 0x2420, 0x2440, 0, 0
        ));
        assert_eq!((last_error(), ctx.memory.read::<u32>(0x2440)), (2, 0x1234));
        UTUnRegister(&mut ctx, 0x40_0000);

        let pid = GetCurrentProcessId(&mut ctx);
        set_last_error(0xdeadbeef);
        assert_ne!(OpenProcess(&mut ctx, 0x400, false, pid), 0);
        assert_eq!(last_error(), 0xdeadbeef);
        assert_eq!(OpenProcess(&mut ctx, 0x400, false, 0xffff_fff0), 0);
        assert_eq!(last_error(), 87);
        assert_eq!(OpenProcess(&mut ctx, 0x400, false, 0), 0);
        assert_eq!(last_error(), 87);

        // The current thread's pseudo-handle, as Windows' GetCurrentThread returns (the test
        // context has no thread object of its own).
        let me = crate::HANDLE::from_raw(0xffff_fffe);
        let set = |ctx: &mut runtime::Context, h: crate::HANDLE, p: i32| {
            set_last_error(0xdeadbeef);
            (SetThreadPriority(ctx, h, p as u32), last_error())
        };
        assert_eq!(set(&mut ctx, me, 1), (true, 0xdeadbeef));
        assert_eq!(GetThreadPriority(&mut ctx, me), 1);
        assert_eq!(set(&mut ctx, me, 15), (true, 0xdeadbeef));
        assert_eq!(GetThreadPriority(&mut ctx, me), 15);
        assert_eq!(set(&mut ctx, me, 7), (false, 87));
        assert_eq!(set(&mut ctx, me, 0), (true, 0xdeadbeef));
        assert_eq!(set(&mut ctx, crate::HANDLE::from_raw(0), 0), (false, 6));

        set_last_error(0xdeadbeef);
        assert!(!GetThreadContext(&mut ctx, 0, 0x2500));
        assert_eq!(last_error(), 6);
    });
}

// ---- change.c test_FindFirstChangeNotification (100-142, 153-249) and test_ffcn (253-358)

// provenance: wine-data dlls/kernel32/tests/change.c test_FindFirstChangeNotification, test_ffcn (LGPL-2.1-or-later)
#[test]
fn push_change_notifications_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_change_notifications_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushchange");
            const NOT_SIGNALED: u32 = 0x102; // WAIT_TIMEOUT
            let h = crate::HANDLE::from_raw;
            // 100-103 a missing path: ERROR_FILE_NOT_FOUND
            put_a(&mut ctx, 0x2000, b"not-a-file\0");
            assert_eq!(
                FindFirstChangeNotificationA(&mut ctx, 0x2000, false, 1),
                u32::MAX
            );
            assert_eq!(last_error(), 2);
            // 105-109 NULL: ERROR_PATH_NOT_FOUND
            assert_eq!(
                FindFirstChangeNotificationA(&mut ctx, 0, false, 1),
                u32::MAX
            );
            assert_eq!(last_error(), 3);
            // 111-117 NULL handles: ERROR_INVALID_HANDLE
            assert!(!FindNextChangeNotification(&mut ctx, 0));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert!(!FindCloseChangeNotification(&mut ctx, 0));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);

            put_a(&mut ctx, 0x2100, b"work\0");
            put_a(&mut ctx, 0x2200, b"work\\FCN1.tmp\0");
            put_a(&mut ctx, 0x2300, b"work\\FCN1.tmpdir\0");
            put_a(&mut ctx, 0x2400, b"work\\FCN1.tmpdirnew\0");
            put_a(&mut ctx, 0x2500, b"work\\FCN1.tmpnew\0");
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2100), 0));
            let create = |ctx: &mut runtime::Context, name: u32, access: u32| {
                CreateFileA(
                    ctx,
                    Ptr::new(name),
                    access,
                    0,
                    Ptr::new(0),
                    Ok(CreationDisposition::CREATE_ALWAYS),
                    0x80,
                    0,
                )
            };
            let f = create(&mut ctx, 0x2200, 0xc000_0000);
            assert!(!f.is_invalid());
            assert!(CloseHandle(&mut ctx, f));
            // 138-142 a file: ERROR_DIRECTORY
            assert_eq!(
                FindFirstChangeNotificationA(&mut ctx, 0x2200, false, 1),
                u32::MAX
            );
            assert_eq!(last_error(), 267);

            // A watch's state after `change`: (signaled, then FindClose succeeded).
            let watch = |ctx: &mut runtime::Context,
                         path: u32,
                         filter: u32,
                         change: &mut dyn FnMut(&mut runtime::Context)| {
                let n = FindFirstChangeNotificationA(ctx, path, false, filter);
                assert_ne!(n, u32::MAX, "error {}", last_error());
                assert_eq!(WaitForSingleObject(ctx, h(n), 0), NOT_SIGNALED);
                change(ctx);
                let signaled = WaitForSingleObject(ctx, h(n), 0) == 0;
                assert!(FindCloseChangeNotification(ctx, n));
                signaled
            };
            // 153-157 moving the watched directory itself: no notification
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2300), 0));
            assert!(!watch(&mut ctx, 0x2300, 2, &mut |ctx| assert!(MoveFileA(
                ctx,
                Ptr::new(0x2300),
                Ptr::new(0x2400)
            ))));
            // 159-164 removing the watched directory: notified (Windows; todo_wine in Wine)
            assert!(watch(&mut ctx, 0x2400, 2, &mut |ctx| assert!(
                RemoveDirectoryA(ctx, Ptr::new(0x2400))
            )));
            // 168-172 create, 174-178 rename, 180-184 delete a directory
            assert!(watch(&mut ctx, 0x2100, 2, &mut |ctx| assert!(
                CreateDirectoryA(ctx, Ptr::new(0x2300), 0)
            )));
            assert!(watch(&mut ctx, 0x2100, 2, &mut |ctx| assert!(MoveFileA(
                ctx,
                Ptr::new(0x2300),
                Ptr::new(0x2400)
            ))));
            assert!(watch(&mut ctx, 0x2100, 2, &mut |ctx| assert!(
                RemoveDirectoryA(ctx, Ptr::new(0x2400))
            )));
            // A directory filter doesn't see file changes.
            assert!(!watch(&mut ctx, 0x2100, 2, &mut |ctx| {
                let f = create(ctx, 0x2500, 0x4000_0000);
                assert!(CloseHandle(ctx, f));
                assert!(DeleteFileA(ctx, Ptr::new(0x2500)));
            }));
            // 189-193 rename, 195-199 delete, 201-208 create a file
            assert!(watch(&mut ctx, 0x2100, 1, &mut |ctx| assert!(MoveFileA(
                ctx,
                Ptr::new(0x2200),
                Ptr::new(0x2500)
            ))));
            assert!(watch(&mut ctx, 0x2100, 1, &mut |ctx| assert!(DeleteFileA(
                ctx,
                Ptr::new(0x2500)
            ))));
            assert!(watch(&mut ctx, 0x2100, 1, &mut |ctx| {
                let f = create(ctx, 0x2500, 0xc000_0000);
                assert!(!f.is_invalid());
                assert!(CloseHandle(ctx, f));
            }));
            // 214-218 attributes
            assert!(watch(&mut ctx, 0x2100, 4, &mut |ctx| assert!(
                SetFileAttributesA(ctx, Ptr::new(0x2500), 0)
            )));
            // 220-230 last write, by writing 2048 bytes
            put_a(&mut ctx, 0x4000, &[0; 2048]);
            assert!(watch(&mut ctx, 0x2100, 0x10, &mut |ctx| {
                let f = create(ctx, 0x2500, 0x4000_0000);
                assert_ne!(
                    WriteFile(
                        ctx,
                        f.to_raw(),
                        Ptr::new(0x4000),
                        2048,
                        Ptr::new(0x3800),
                        Ptr::new(0)
                    ),
                    0
                );
                assert!(CloseHandle(ctx, f));
            }));
            // 232-241 size, by truncating and writing half
            assert!(watch(&mut ctx, 0x2100, 8, &mut |ctx| {
                let f = create(ctx, 0x2500, 0x4000_0000);
                assert_ne!(
                    WriteFile(
                        ctx,
                        f.to_raw(),
                        Ptr::new(0x4000),
                        1024,
                        Ptr::new(0x3800),
                        Ptr::new(0)
                    ),
                    0
                );
                assert!(CloseHandle(ctx, f));
            }));
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2500)));

            // test_ffcn 281-353: a subtree watch of file and directory names; FindNext waits
            // for the next change.
            put_a(&mut ctx, 0x2600, b"work\\zoo\0");
            put_a(&mut ctx, 0x2700, b"work\\hoo\0");
            let n = FindFirstChangeNotificationA(&mut ctx, 0x2100, true, 3);
            assert_ne!(n, u32::MAX);
            assert_eq!(WaitForSingleObject(&mut ctx, h(n), 0), NOT_SIGNALED);
            let f = create(&mut ctx, 0x2600, 0xc000_0000);
            assert!(CloseHandle(&mut ctx, f));
            let step = |ctx: &mut runtime::Context| {
                assert_eq!(WaitForSingleObject(ctx, h(n), 0), 0);
                assert_eq!(WaitForSingleObject(ctx, h(n), 0), 0);
                assert!(FindNextChangeNotification(ctx, n));
                assert_eq!(WaitForSingleObject(ctx, h(n), 0), NOT_SIGNALED);
            };
            step(&mut ctx);
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2600)));
            step(&mut ctx);
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2700), 0));
            step(&mut ctx);
            assert!(RemoveDirectoryA(&mut ctx, Ptr::new(0x2700)));
            assert_eq!(WaitForSingleObject(&mut ctx, h(n), 0), 0);
            assert!(FindNextChangeNotification(&mut ctx, n));
            assert!(FindNextChangeNotification(&mut ctx, n));
            assert!(FindCloseChangeNotification(&mut ctx, n));
            assert!(RemoveDirectoryA(&mut ctx, Ptr::new(0x2100)));
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// ---- heap.c test_HeapCreate (204-225): GetProcessHeaps

// provenance: wine-data dlls/kernel32/tests/heap.c test_HeapCreate (LGPL-2.1-or-later)
#[test]
fn push_get_process_heaps_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_get_process_heaps_follows_wine"),
        || {
            let mut ctx = crate::test_util::context_with(0x800_0000); // room for HeapCreate's heaps
            init_state(0x40_0000, 0..0);
            // A program's low 64 KB is always mapped (the NULL page and its neighbours), so no
            // heap lands at 0; the test context has no mappings of its own.
            {
                let mut m = super::mappings();
                m.set_limit(0x800_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            let count = GetProcessHeaps(&mut ctx, 0, 0);
            assert!(count >= 1 && count <= 6);
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            assert_ne!(heap, 0);
            assert_eq!(heap & 0xffff, 0, "wrong heap alignment");
            assert_eq!(GetProcessHeaps(&mut ctx, 0, 0), count + 1);
            let heap1 = HeapCreate(&mut ctx, 0, 0, 0);
            assert_eq!(heap1 & 0xffff, 0, "wrong heap alignment");
            assert_eq!(GetProcessHeaps(&mut ctx, 0, 0), count + 2);
            assert_eq!(GetProcessHeaps(&mut ctx, 64, 0x2000), count + 2);
            assert_eq!(ctx.memory.read::<u32>(0x2000), GetProcessHeap(&mut ctx));
            assert_eq!(ctx.memory.read::<u32>(0x2000 + 4 * count), heap);
            // A list too small isn't written.
            ctx.memory.write::<u32>(0x3000, 0x1234);
            assert_eq!(GetProcessHeaps(&mut ctx, 1, 0x3000), count + 2);
            assert_eq!(ctx.memory.read::<u32>(0x3000), 0x1234);
            assert!(HeapDestroy(&mut ctx, heap1));
            assert_eq!(GetProcessHeaps(&mut ctx, 0, 0), count + 1);
            assert!(HeapDestroy(&mut ctx, heap));
            assert_eq!(GetProcessHeaps(&mut ctx, 0, 0), count);
        },
    );
}

// ---- path.c test_GetLongPathNameA (1149-1188) and kernelbase GetLongPathNameW's errors

// provenance: wine-data dlls/kernel32/tests/path.c test_GetLongPathNameA (LGPL-2.1-or-later)
#[test]
fn push_long_path_name_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_long_path_name_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushlongpath");
            // 1149-1153 a wildcard: ERROR_INVALID_NAME
            put_a(&mut ctx, 0x2000, b"sub\\*\0");
            set_last_error(0xdeadbeef);
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 260), 0);
            assert_eq!(last_error(), 123);
            // NULL: ERROR_INVALID_PARAMETER; empty: ERROR_PATH_NOT_FOUND (GetLongPathNameW)
            assert_eq!(GetLongPathNameA(&mut ctx, 0, 0x3000, 260), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            put_a(&mut ctx, 0x2000, b"\0");
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 260), 0);
            assert_eq!(last_error(), 3);
            // A missing component: ERROR_FILE_NOT_FOUND
            put_a(&mut ctx, 0x2000, b"nosuchdir\\longfilename.longext\0");
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 260), 0);
            assert_eq!(last_error(), 2);

            std::fs::create_dir(dir.join("Sub")).unwrap();
            std::fs::write(dir.join("Sub").join("longfilename.longext"), b"").unwrap();
            std::fs::write(dir.join("Sub").join("Short.TXT"), b"").unwrap();
            // 1160-1165 a buffer too small: the length needed with the terminator, untouched
            let name = b"Sub\\longfilename.longext\0";
            put_a(&mut ctx, 0x2000, name);
            put_a(&mut ctx, 0x3000, &[0; 8]);
            assert_eq!(
                GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 4),
                name.len() as u32
            );
            assert_eq!(ctx.memory.read::<u8>(0x3000), 0);
            // Fitting: the length without it. A long name stays as written; an 8.3 one takes
            // the spelling on disk (RtlIsNameLegalDOS8Dot3, then FindFirstFile's cFileName).
            put_a(&mut ctx, 0x2000, b"sub\\longfilename.longext\0");
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 260), 24);
            assert_eq!(get_a(&ctx, 0x3000, 25), b"Sub\\longfilename.longext\0");
            put_a(&mut ctx, 0x2000, b"sub\\.\\short.txt\0");
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 260), 15);
            assert_eq!(get_a(&ctx, 0x3000, 16), b"Sub\\.\\Short.TXT\0");
            // 1168-1184 a "\\?\" path to an existing file returns its expanded length + 1 when
            // the buffer is NULL or too small (path.c creates tempfile first; missing "\\?\"
            // paths fail with ERROR_FILE_NOT_FOUND per path.c:1299-1305).
            std::fs::write(dir.join("x"), b"").unwrap();
            put_a(&mut ctx, 0x2000, b"\\\\?\\C:\\x\0");
            // 8 characters: Wine's explength = strlen + 1 = 9.
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0, 0), 9);
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 4), 9);
            let wname = w("sub\\short.txt");
            put_w(&mut ctx, 0x2000, &wname);
            ctx.memory.write::<u16>(0x2000 + 2 * wname.len() as u32, 0);
            assert_eq!(GetLongPathNameW(&mut ctx, 0x2000, 0x3000, 260), 13);
            assert_eq!(get_w(&ctx, 0x3000, 14), w("Sub\\Short.TXT")); // w() ends in the NUL
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// ---- environ.c test_ExpandEnvironmentStringsA (471-632)

// provenance: wine-data dlls/kernel32/tests/environ.c test_ExpandEnvironmentStringsA (LGPL-2.1-or-later)
#[test]
fn push_expand_environment_strings_follow_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::push_expand_environment_strings_follow_wine"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (buf, out) = (0x2000u32, 0x3000u32);
            let set = |ctx: &mut runtime::Context, n: &[u8], v: Option<&[u8]>| {
                put_a(ctx, 0x5000, n);
                if let Some(v) = v {
                    put_a(ctx, 0x5100, v);
                }
                assert!(SetEnvironmentVariableA(
                    ctx,
                    Ptr::new(0x5000),
                    Ptr::new(if v.is_some() { 0x5100 } else { 0 })
                ));
            };
            set(&mut ctx, b"EnvVar\0", Some(b"Long long value\0"));
            // 541-543 a NULL source: 1 (Wine's answer among the accepted ones)
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, 0, out, 256), 1);
            // 546-570 the size needed: strlen + 2 (win2k-and-later's; Wine)
            put_a(&mut ctx, buf, b"%EnvVar%\0");
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, 0, 0), 17);
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, out, 0), 17);
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, out, 12), 17);
            // 572-578 a buffer of that size
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, out, 17), 16);
            assert_eq!(get_a(&ctx, out, 16), b"Long long value\0");
            // 580-586 an unset variable stays as written
            put_a(&mut ctx, buf, b"%NotAnEnvVar%\0");
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, out, 256), 14);
            assert_eq!(get_a(&ctx, out, 14), b"%NotAnEnvVar%\0");
            // 588-591 a large buffer
            put_a(&mut ctx, buf, b"12345\0");
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, out, 0x8000), 6);
            assert_eq!(get_a(&ctx, out, 6), b"12345\0");
            // 602-611 a value referencing another isn't expanded again
            set(&mut ctx, b"IndirectVar\0", Some(b"Foo%EnvVar%Bar\0"));
            put_a(&mut ctx, buf, b"Indirect-%IndirectVar%-Indirect\0");
            let want = b"Indirect-Foo%EnvVar%Bar-Indirect\0";
            assert_eq!(
                ExpandEnvironmentStringsA(&mut ctx, buf, out, 256),
                want.len() as u32
            );
            assert_eq!(get_a(&ctx, out, want.len()), want);
            set(&mut ctx, b"IndirectVar\0", None);
            set(&mut ctx, b"EnvVar\0", None);

            set(&mut ctx, b"TVAR\0", Some(b"WINE\0"));
            // 617-621
            put_w(&mut ctx, buf, &w("Long long value"));
            ctx.memory.write::<u16>(buf + 30, 0);
            set_last_error(0xdeadbeef);
            assert_eq!(ExpandEnvironmentStringsW(&mut ctx, buf, 0, 0), 16);
            assert_eq!(last_error(), 0xdeadbeef);
            // 488-536 the table, 623-632 its loop
            let tests: &[(&str, &str, u32, u32)] = &[
                ("Long long value", "", 0, 17),
                ("Long long value", "", 1, 17),
                ("Long long value", "", 2, 17),
                ("Long long value", "", 3, 17),
                ("Long long value", "", 15, 17),
                ("Long long value", "", 16, 17),
                ("Long long value", "Long long value", 17, 16),
                ("%TVAR% long long", "", 0, 16),
                ("%TVAR% long long", "", 1, 16),
                ("%TVAR% long long", "", 2, 16),
                ("%TVAR% long long", "", 4, 16),
                ("%TVAR% long long", "", 5, 16),
                ("%TVAR% long long", "", 6, 16),
                ("%TVAR% long long", "", 7, 16),
                ("%TVAR% long long", "", 15, 16),
                ("%TVAR% long long", "WINE long long", 16, 15),
                ("%TVAR%%TVAR% long", "", 4, 15),
                ("%TVAR%%TVAR% long", "", 5, 15),
                ("%TVAR%%TVAR% long", "", 6, 15),
                ("%TVAR%%TVAR% long", "", 8, 15),
                ("%TVAR%%TVAR% long", "", 9, 15),
                ("%TVAR%%TVAR% long", "", 10, 15),
                ("%TVAR%%TVAR% long", "", 14, 15),
                ("%TVAR%%TVAR% long", "WINEWINE long", 15, 14),
                ("%TVAR% %TVAR% long", "", 5, 16),
                ("%TVAR% %TVAR% long", "", 6, 16),
                ("%TVAR% %TVAR% long", "", 8, 16),
                ("%TVAR% %TVAR% long", "", 9, 16),
                ("%TVAR% %TVAR% long", "", 10, 16),
                ("%TVAR% %TVAR% long", "", 11, 16),
                ("%TVAR% %TVAR% long", "", 12, 16),
                ("%TVAR% %TVAR% long", "", 14, 16),
                ("%TVAR% %TVAR% long", "", 15, 16),
                ("%TVAR% %TVAR% long", "WINE WINE long", 16, 15),
                ("%TVAR2% long long", "", 1, 19),
                ("%TVAR2% long long", "", 2, 19),
                ("%TVAR2% long long", "", 4, 19),
                ("%TVAR2% long long", "", 7, 19),
                ("%TVAR2% long long", "", 8, 19),
                ("%TVAR2% long long", "", 9, 19),
                ("%TVAR2% long long", "", 10, 19),
                ("%TVAR2% long long", "", 18, 19),
                ("%TVAR2% long long", "%TVAR2% long long", 19, 18),
                ("%TVAR long long", "", 1, 17),
                ("%TVAR long long", "", 2, 17),
                ("%TVAR long long", "", 3, 17),
                ("%TVAR long long", "", 15, 17),
                ("%TVAR long long", "", 16, 17),
                ("%TVAR long long", "%TVAR long long", 17, 16),
            ];
            for (i, &(input, expected, count_in, count_out)) in tests.iter().enumerate() {
                let mut z = input.as_bytes().to_vec();
                z.push(0);
                put_a(&mut ctx, buf, &z);
                put_a(&mut ctx, out, b"abcdefghijklmnopqrstuv\0");
                set_last_error(0xdeadbeef);
                let ret = ExpandEnvironmentStringsA(&mut ctx, buf, out, count_in);
                assert_eq!(ret, count_out, "test {i}");
                assert_eq!(last_error(), 0xdeadbeef, "test {i}");
                let mut want = expected.as_bytes().to_vec();
                want.push(0);
                assert_eq!(get_a(&ctx, out, want.len()), want, "test {i}");
            }
            set(&mut ctx, b"TVAR\0", None);
        },
    );
}

// ---- file.c test_SetFileTime (6379-6418), test_CopyFileA (808-813); kernelbase CompareFileTime

// provenance: wine-data dlls/kernel32/tests/file.c test_SetFileTime, test_CopyFileA (LGPL-2.1-or-later)
#[test]
fn push_file_times_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_file_times_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushftime");
            let (name, copy, data) = (0x2000u32, 0x2100u32, 0x2200u32);
            put_a(&mut ctx, name, b"pfx.tmp\0");
            put_a(&mut ctx, copy, b"pfx2.tmp\0");
            put_a(&mut ctx, data, b"pfx\0\0\0");
            let (ft1, ft2, n) = (0x2400u32, 0x2408u32, 0x2410u32);
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(name),
                0x4000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            assert!(!f.is_invalid());
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    f.to_raw(),
                    Ptr::new(data),
                    8,
                    Ptr::new(n),
                    Ptr::new(0)
                ),
                0
            );
            // 6400-6408 a write time 60 s earlier reads back changed
            assert!(GetFileTime(
                &mut ctx,
                f,
                Ptr::new(0),
                Ptr::new(0),
                Ptr::new(ft1)
            ));
            let t1 = ctx.memory.read::<u64>(ft1);
            assert_ne!(t1, 0);
            ctx.memory.write::<u64>(ft2, t1 - 600_000_000);
            assert!(SetFileTime(&mut ctx, f, 0, 0, ft2));
            ctx.memory.write::<u64>(ft2, 0);
            assert!(GetFileTime(
                &mut ctx,
                f,
                Ptr::new(0),
                Ptr::new(0),
                Ptr::new(ft2)
            ));
            let t2 = ctx.memory.read::<u64>(ft2);
            assert_ne!(t1, t2);
            assert_eq!(t2, t1 - 600_000_000);
            // 6410-6417 all ones leaves it
            ctx.memory.write::<u64>(ft1, u64::MAX);
            assert!(SetFileTime(&mut ctx, f, 0, 0, ft1));
            ctx.memory.write::<u64>(ft1, 0);
            assert!(GetFileTime(
                &mut ctx,
                f,
                Ptr::new(0),
                Ptr::new(0),
                Ptr::new(ft1)
            ));
            assert_eq!(ctx.memory.read::<u64>(ft1), t2);
            assert!(CloseHandle(&mut ctx, f));
            // 808-813 a copy has the source's write time (CompareFileTime 0)
            assert!(CopyFileA(&mut ctx, Ptr::new(name), Ptr::new(copy), false));
            let g = CreateFileA(
                &mut ctx,
                Ptr::new(copy),
                0x8000_0000,
                1,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0,
                0,
            );
            assert!(!g.is_invalid());
            assert!(GetFileTime(
                &mut ctx,
                g,
                Ptr::new(0),
                Ptr::new(0),
                Ptr::new(ft1)
            ));
            assert_eq!(CompareFileTime(&mut ctx, ft1, ft2), 0);
            assert!(CloseHandle(&mut ctx, g));
            // kernelbase CompareFileTime: high dword, then low; a NULL pointer is -1
            ctx.memory.write::<u64>(ft1, 0x1_0000_0000);
            ctx.memory.write::<u64>(ft2, 0x0_ffff_ffff);
            assert_eq!(CompareFileTime(&mut ctx, ft1, ft2), 1);
            assert_eq!(CompareFileTime(&mut ctx, ft2, ft1), -1);
            assert_eq!(CompareFileTime(&mut ctx, 0, ft1), -1);
            assert_eq!(CompareFileTime(&mut ctx, ft1, 0), -1);
            // A handle that isn't a file: ERROR_INVALID_HANDLE
            assert!(!GetFileTime(
                &mut ctx,
                crate::HANDLE::from_raw(0x1234),
                Ptr::new(0),
                Ptr::new(0),
                Ptr::new(ft1)
            ));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// ---- virtual.c test_IsBadReadPtr (1744-1773), test_IsBadWritePtr (1775-1800)

// provenance: wine-data dlls/kernel32/tests/virtual.c test_IsBadReadPtr, test_IsBadWritePtr (LGPL-2.1-or-later)
#[test]
fn push_is_bad_ptr_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_is_bad_ptr_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            for f in [IsBadReadPtr, IsBadWritePtr] {
                assert!(!f(&mut ctx, 0, 0));
                assert!(f(&mut ctx, 0, 1));
                assert!(!f(&mut ctx, 0xdead_beef, 0));
                assert!(f(&mut ctx, 0xdead_beef, 1));
                assert!(!f(&mut ctx, 0x2000, 0));
                assert!(!f(&mut ctx, 0x2000, 1));
            }
        },
    );
}

// ---- thread.c test_thread_processor (911-925); ntdll NtSetInformationProcess

// provenance: wine-data dlls/kernel32/tests/thread.c test_thread_processor (LGPL-2.1-or-later)
#[test]
fn push_affinity_masks_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_affinity_masks_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let me = 0xffff_fffe; // GetCurrentThread's pseudo-handle, as on Windows
            assert!(GetProcessAffinityMask(&mut ctx, u32::MAX, 0x2000, 0x2004));
            let process_mask = ctx.memory.read::<u32>(0x2000);
            assert_eq!(
                SetThreadAffinityMask(&mut ctx, me, process_mask),
                process_mask
            );
            assert_eq!(SetThreadAffinityMask(&mut ctx, me, process_mask + 1), 0);
            assert_eq!(SetThreadAffinityMask(&mut ctx, me, u32::MAX), process_mask);
            set_last_error(0xdeadbeef);
            assert_eq!(SetThreadAffinityMask(&mut ctx, me, 0), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            let system_mask = ctx.memory.read::<u32>(0x2004);
            assert!(SetProcessAffinityMask(&mut ctx, u32::MAX, system_mask));
            set_last_error(0xdeadbeef);
            assert!(!SetProcessAffinityMask(&mut ctx, u32::MAX, 0));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert!(!SetProcessAffinityMask(
                &mut ctx,
                u32::MAX,
                system_mask << 1
            ));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        },
    );
}

// ---- mailslot.c test_mailslot (86-91), pipe.c (2692-2697): I/O on INVALID_HANDLE_VALUE

// provenance: wine-data dlls/kernel32/tests/mailslot.c test_mailslot, dlls/kernel32/tests/pipe.c (LGPL-2.1-or-later)
#[test]
fn push_io_on_bad_handles_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_io_on_bad_handles_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let bad = crate::HANDLE::from_raw(u32::MAX);
            ctx.memory.write::<u32>(0x2100, 0xdead_beef);
            set_last_error(0xdeadbeef);
            assert!(!ReadFile(
                &mut ctx,
                bad,
                Ptr::new(0x2000),
                0,
                Ptr::new(0x2100),
                Ptr::new(0)
            ));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_eq!(ctx.memory.read::<u32>(0x2100), 0);
            // The same NtWriteFile/NtSetInformationFile failure for the others.
            set_last_error(0xdeadbeef);
            assert_eq!(
                WriteFile(
                    &mut ctx,
                    0x1234,
                    Ptr::new(0x2000),
                    1,
                    Ptr::new(0x2100),
                    Ptr::new(0)
                ),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            set_last_error(0xdeadbeef);
            assert!(!SetEndOfFile(&mut ctx, bad));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        },
    );
}

// ---- pipe.c test_CreatePipe (1542-1612); PeekNamedPipe and the closed-end errors

// provenance: wine-data dlls/kernel32/tests/pipe.c test_CreatePipe (LGPL-2.1-or-later)
#[test]
fn push_anonymous_pipes_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_anonymous_pipes_follow_wine"),
        || {
            let mut ctx = crate::test_util::context_with(0x40000); // the 32 KB transfer at 0x10000-0x28000
            init_state(0x40_0000, 0..0);
            let (pr, pw, n) = (0x2000u32, 0x2004u32, 0x2008u32);
            let (src, dst) = (0x10000u32, 0x20000u32);
            let h =
                |ctx: &runtime::Context, p: u32| crate::HANDLE::from_raw(ctx.memory.read::<u32>(p));
            let name = b"\\\\.\\pipe\\TestPipe\0";
            put_a(&mut ctx, src, name);
            let write = |ctx: &mut runtime::Context, w: crate::HANDLE, len: u32| {
                WriteFile(
                    ctx,
                    w.to_raw(),
                    Ptr::new(src),
                    len,
                    Ptr::new(n),
                    Ptr::new(0),
                ) != 0
            };
            let read = |ctx: &mut runtime::Context, r: crate::HANDLE, len: u32| {
                ReadFile(ctx, r, Ptr::new(dst), len, Ptr::new(n), Ptr::new(0))
            };
            // write then read
            assert!(CreatePipe(&mut ctx, pr, pw, 0, 0));
            let (r, w) = (h(&ctx, pr), h(&ctx, pw));
            assert_eq!(GetFileType(&mut ctx, r.to_raw()), 3); // FILE_TYPE_PIPE
            assert!(write(&mut ctx, w, name.len() as u32));
            assert_eq!(ctx.memory.read::<u32>(n), name.len() as u32);
            // PeekNamedPipe sees the data without taking it.
            assert!(PeekNamedPipe(
                &mut ctx,
                r.to_raw(),
                0x3000,
                4,
                0x2010,
                0x2014,
                0x2018
            ));
            assert_eq!(
                (
                    ctx.memory.read::<u32>(0x2010),
                    ctx.memory.read::<u32>(0x2014),
                    ctx.memory.read::<u32>(0x2018)
                ),
                (4, name.len() as u32, 0)
            );
            assert_eq!(get_a(&ctx, 0x3000, 4), b"\\\\.\\");
            assert!(read(&mut ctx, r, 32));
            assert_eq!(ctx.memory.read::<u32>(n), name.len() as u32);
            assert_eq!(get_a(&ctx, dst, name.len()), name);
            assert!(CloseHandle(&mut ctx, w));
            assert!(CloseHandle(&mut ctx, r));
            // data written before the write end closed still reads; then the pipe is
            // broken
            assert!(CreatePipe(&mut ctx, pr, pw, 0, 0));
            let (r, w) = (h(&ctx, pr), h(&ctx, pw));
            assert!(write(&mut ctx, w, name.len() as u32));
            assert!(CloseHandle(&mut ctx, w));
            assert!(read(&mut ctx, r, 32));
            assert_eq!(ctx.memory.read::<u32>(n), name.len() as u32);
            set_last_error(0xdeadbeef);
            assert!(!read(&mut ctx, r, 32));
            assert_eq!(last_error(), 109); // ERROR_BROKEN_PIPE
            assert!(!PeekNamedPipe(&mut ctx, r.to_raw(), 0, 0, 0, 0, 0));
            assert_eq!(last_error(), 109);
            assert!(CloseHandle(&mut ctx, r));
            // 32768 bytes in one write, one read
            let size = 32768u32;
            let pattern: Vec<u8> = (0..size).map(|i| i as u8).collect();
            put_a(&mut ctx, src, &pattern);
            assert!(CreatePipe(&mut ctx, pr, pw, 0, size + 24));
            let (r, w) = (h(&ctx, pr), h(&ctx, pw));
            assert!(write(&mut ctx, w, size));
            assert_eq!(ctx.memory.read::<u32>(n), size);
            assert!(CloseHandle(&mut ctx, w));
            assert!(read(&mut ctx, r, size));
            assert_eq!(ctx.memory.read::<u32>(n), size);
            assert_eq!(get_a(&ctx, dst, size as usize), pattern);
            assert!(!read(&mut ctx, r, 32));
            assert!(CloseHandle(&mut ctx, r));
            // A write with the read end closed: ERROR_NO_DATA; each end refuses the other's
            // direction: ERROR_ACCESS_DENIED.
            assert!(CreatePipe(&mut ctx, pr, pw, 0, 1));
            let (r, w) = (h(&ctx, pr), h(&ctx, pw));
            set_last_error(0xdeadbeef);
            assert!(!read(&mut ctx, w, 1));
            assert_eq!(last_error(), 5);
            assert!(!write(&mut ctx, r, 1));
            assert_eq!(last_error(), 5);
            assert!(CloseHandle(&mut ctx, r));
            assert!(!write(&mut ctx, w, 1));
            assert_eq!(last_error(), 232);
            assert!(CloseHandle(&mut ctx, w));
            // Not a pipe: ERROR_INVALID_HANDLE
            assert!(!PeekNamedPipe(&mut ctx, 0x1234, 0, 0, 0, 0, 0));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        },
    );
}

// provenance: clean (expected values: dlls/kernelbase/file.c SetFilePointerEx's checks and the
// Wine 12 wtrace sequence seq_kernel32, issue 0811)
/// Issue 0811: a move before the start of the file (FILE_BEGIN negative, FILE_CURRENT or
/// FILE_END past the start) is INVALID_SET_FILE_POINTER with ERROR_NEGATIVE_SEEK, the position
/// unchanged; FILE_END works from the end of file.
#[test]
fn set_file_pointer_negative_seek_follows_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_file_pointer_negative_seek_follows_wine"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("negseek");
            put_a(&mut ctx, 0x2000, b"seek.tmp\0");
            put_a(&mut ctx, 0x2100, b"0123456789");
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            assert!(!f.is_invalid());
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    f.to_raw(),
                    Ptr::new(0x2100),
                    10,
                    Ptr::new(0x2200),
                    Ptr::new(0)
                ),
                0
            );
            let seek = |ctx: &mut runtime::Context, d: i32, m: MoveMethod| {
                set_last_error(0xdeadbeef);
                (SetFilePointer(ctx, f, d, Ptr::new(0), Ok(m)), last_error())
            };
            assert_eq!(seek(&mut ctx, 4, MoveMethod::FILE_BEGIN), (4, 0xdeadbeef));
            assert_eq!(
                seek(&mut ctx, -5, MoveMethod::FILE_CURRENT),
                (u32::MAX, 131)
            );
            assert_eq!(seek(&mut ctx, -1, MoveMethod::FILE_BEGIN), (u32::MAX, 131));
            assert_eq!(seek(&mut ctx, -11, MoveMethod::FILE_END), (u32::MAX, 131));
            // The failures left it at 4.
            assert_eq!(seek(&mut ctx, 0, MoveMethod::FILE_CURRENT), (4, 0xdeadbeef));
            assert_eq!(seek(&mut ctx, -3, MoveMethod::FILE_END), (7, 0xdeadbeef));
            assert_eq!(
                seek(&mut ctx, -7, MoveMethod::FILE_CURRENT),
                (0, 0xdeadbeef)
            );
            assert!(CloseHandle(&mut ctx, f));
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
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

// provenance: clean (expected behaviour: Wine dlls/ntdll/unix/file.c NtWriteFile/NtReadFile:
// FILE_WRITE_TO_END_OF_FILE, FILE_USE_FILE_POINTER_POSITION, other negative offsets
// STATUS_INVALID_PARAMETER; Microsoft's WriteFile docs: Offset and OffsetHigh 0xFFFFFFFF append)
/// An OVERLAPPED's special offsets: -1 (both halves 0xFFFFFFFF) writes at the end of the file, -2
/// at the file pointer; another negative offset fails with ERROR_INVALID_PARAMETER.
#[test]
fn push_overlapped_special_offsets_follow_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::push_overlapped_special_offsets_follow_wine"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushovoff");
            put_a(&mut ctx, 0x2000, b"ov.bin\0");
            put_a(&mut ctx, 0x2100, b"abcdefgh");
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0x80,
                0,
            );
            assert!(!f.is_invalid());
            let (ov, n) = (0x3000u32, 0x3100u32);
            let write = |ctx: &mut runtime::Context, lo: u32, hi: u32, at: u32, len: u32| {
                for i in 0..5 {
                    ctx.memory.write::<u32>(ov + 4 * i, 0);
                }
                ctx.memory.write::<u32>(ov + 8, lo);
                ctx.memory.write::<u32>(ov + 12, hi);
                set_last_error(0xdeadbeef);
                WriteFile(
                    ctx,
                    f.to_raw(),
                    Ptr::new(at),
                    len,
                    Ptr::new(n),
                    Ptr::new(ov),
                )
            };
            assert_ne!(write(&mut ctx, 0, 0, 0x2100, 4), 0); // "abcd" at 0
            assert_ne!(write(&mut ctx, 0xffff_ffff, 0xffff_ffff, 0x2104, 2), 0); // "ef" appended
            assert_ne!(write(&mut ctx, 0, 0, 0x2106, 1), 0); // "g" at 0: the pointer is 1
            assert_ne!(write(&mut ctx, 0xffff_fffe, 0xffff_ffff, 0x2107, 1), 0); // "h" at 1
            assert_eq!(write(&mut ctx, 0xffff_fffb, 0xffff_ffff, 0x2100, 1), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert!(CloseHandle(&mut ctx, f));
            assert_eq!(std::fs::read(dir.join("ov.bin")).unwrap(), b"ghcdef");
        },
    );
}

// provenance: clean (expected behaviour: Microsoft's FindNextChangeNotification docs, "If a
// change occurs after a call to FindFirstChangeNotification but before a call to
// FindNextChangeNotification, the operating system records the change"; Wine's server queues it)
/// A change made after a notification fired and before FindNextChangeNotification isn't lost:
/// FindNext leaves the handle signaled; the FindNext after that, with nothing new, unsignals it.
#[test]
fn push_change_between_wake_and_find_next_is_kept() {
    in_own_process(
        concat!(
            module_path!(),
            "::push_change_between_wake_and_find_next_is_kept"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("pushchnext");
            put_a(&mut ctx, 0x2000, b"w\0");
            put_a(&mut ctx, 0x2100, b"w\\d1\0");
            put_a(&mut ctx, 0x2200, b"w\\d2\0");
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2000), 0));
            let n = FindFirstChangeNotificationA(&mut ctx, 0x2000, false, 2);
            assert_ne!(n, u32::MAX);
            let h = crate::HANDLE::from_raw(n);
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0x102);
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2100), 0));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0);
            // Woken; another change before FindNext.
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2200), 0));
            assert!(FindNextChangeNotification(&mut ctx, n));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0);
            assert!(FindNextChangeNotification(&mut ctx, n));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0x102);
            assert!(FindCloseChangeNotification(&mut ctx, n));
        },
    );
}

// provenance: clean (expected behaviour: one file's times are the same through GetFileTime,
// FindFirstFile's WIN32_FIND_DATA and GetFileAttributesEx, as on Windows and Wine, which all read
// the file's own times)
/// After a SetFileTime, FindFirstFileA and GetFileAttributesExA report the times GetFileTime does.
#[test]
fn push_find_data_times_match_get_file_time() {
    in_own_process(
        concat!(module_path!(), "::push_find_data_times_match_get_file_time"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("pushfindtimes");
            put_a(&mut ctx, 0x2000, b"t.bin\0");
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0x80,
                0,
            );
            assert!(!f.is_invalid());
            // 2001-01-01 and 2002-02-02 (any distinct times).
            let (c, w_) = (126_227_808_000_000_000u64, 126_572_544_000_000_000u64);
            ctx.memory.write::<u64>(0x2100, c);
            ctx.memory.write::<u64>(0x2108, w_);
            assert!(SetFileTime(&mut ctx, f, 0x2100, 0, 0x2108));
            let (gc, ga, gw) = (0x2200u32, 0x2208u32, 0x2210u32);
            assert!(GetFileTime(
                &mut ctx,
                f,
                Ptr::new(gc),
                Ptr::new(ga),
                Ptr::new(gw)
            ));
            let got = [gc, ga, gw].map(|a| ctx.memory.read::<u64>(a));
            assert_eq!((got[0], got[2]), (c, w_));
            assert!(CloseHandle(&mut ctx, f));
            let fd = 0x3000u32;
            let h = FindFirstFileA(&mut ctx, Ptr::new(0x2000), Ptr::new(fd));
            assert!(!h.is_invalid());
            let ft = |ctx: &runtime::Context, a: u32| {
                ctx.memory.read::<u32>(a) as u64 | (ctx.memory.read::<u32>(a + 4) as u64) << 32
            };
            let find = [4u32, 12, 20].map(|o| ft(&ctx, fd + o));
            assert_eq!(find, got);
            assert!(FindClose(&mut ctx, h));
            let ad = 0x4000u32;
            assert!(GetFileAttributesExA(&mut ctx, Ptr::new(0x2000), 0, ad));
            let attr = [4u32, 12, 20].map(|o| ft(&ctx, ad + o));
            assert_eq!(attr, got);
        },
    );
}

// provenance: clean (expected behaviour: Wine dlls/kernel32/file.c OpenFile: Reserved1/2 get the
// file's DOS date and time from GetFileTime's last write; OF_REOPEN|OF_VERIFY with others fails,
// ERROR_FILE_NOT_FOUND)
/// OpenFile stores the file's DOS date and time in the OFSTRUCT; an OF_REOPEN|OF_VERIFY reopen
/// succeeds while they match the file and fails with ERROR_FILE_NOT_FOUND once they don't.
#[test]
fn push_open_file_verify_uses_file_times() {
    in_own_process(
        concat!(module_path!(), "::push_open_file_verify_uses_file_times"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushofverify");
            std::fs::write(dir.join("v.txt"), b"data").unwrap();
            put_a(&mut ctx, 0x2000, b"v.txt\0");
            let ofs = 0x3000u32;
            const OF_READ: u32 = 0;
            const OF_VERIFY: u32 = 0x400;
            const OF_REOPEN: u32 = 0x8000;
            let h = OpenFile(&mut ctx, 0x2000, ofs, OF_READ);
            assert_ne!(h, 0xffff_ffff);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            let (date, time) = (
                ctx.memory.read::<u16>(ofs + 4),
                ctx.memory.read::<u16>(ofs + 6),
            );
            assert_ne!(date, 0);
            let h = OpenFile(&mut ctx, 0, ofs, OF_READ | OF_REOPEN | OF_VERIFY);
            assert_ne!(h, 0xffff_ffff);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            ctx.memory.write::<u16>(ofs + 4, date ^ 1);
            set_last_error(0xdeadbeef);
            let h = OpenFile(&mut ctx, 0, ofs, OF_READ | OF_REOPEN | OF_VERIFY);
            assert_eq!(h, 0xffff_ffff);
            assert_eq!(last_error(), 2);
            assert_eq!(ctx.memory.read::<u16>(ofs + 2), 2); // nErrCode
            let _ = time;
        },
    );
}

// provenance: clean (expected values: kernel32 tests console.c 6226-6240 with a console,
// 4645-4662 after FreeConsole; Microsoft's CreateFile docs for CON)
/// CreateFile of "CONIN$"/"CONOUT$"/"CON": the console's input and screen buffer while there is
/// one (GetConsoleScreenBufferInfo works on the CONOUT$ handle); ERROR_INVALID_HANDLE without one.
#[test]
fn push_console_device_names_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_console_device_names_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let open = |ctx: &mut runtime::Context, name: &[u8], access: u32| {
                put_a(ctx, 0x2000, name);
                set_last_error(0xdeadbeef);
                let h = CreateFileA(
                    ctx,
                    Ptr::new(0x2000),
                    access,
                    0,
                    Ptr::new(0),
                    Ok(CreationDisposition::OPEN_EXISTING),
                    0,
                    0,
                );
                (h, last_error())
            };
            const RW: u32 = 0xc000_0000;
            for name in [&b"CONOUT$\0"[..], b"CONIN$\0", b"CON\0"] {
                let (h, e) = open(&mut ctx, name, 0x8000_0000);
                assert!(h.is_invalid());
                assert_eq!(e, ERROR_INVALID_HANDLE);
            }
            // Without a console the refusal is a logged fake (a console program has one on
            // Windows).
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "kernel32"
                        && what.starts_with("CreateFile(CONIN$/CONOUT$/CON) before AllocConsole"))
            );
            assert!(AllocConsole(&mut ctx));
            let (out, _) = open(&mut ctx, b"conout$\0", RW);
            assert!(!out.is_invalid());
            assert!(GetConsoleScreenBufferInfo(&mut ctx, out.to_raw(), 0x3000));
            let (inp, _) = open(&mut ctx, b"CONIN$\0", RW);
            assert!(!inp.is_invalid());
            assert_ne!(inp, out);
            // Microsoft's CreateFile docs (Consoles): CON for writing is the screen buffer.
            assert_eq!(open(&mut ctx, b"CON\0", 0x4000_0000).0, out);
            // CON for reading and writing: ERROR_FILE_NOT_FOUND (same docs).
            let (h, e) = open(&mut ctx, b"CON\0", RW);
            assert!(h.is_invalid());
            assert_eq!(e, 2);
            // CONOUT$ is the console's screen buffer, not whatever the standard output was
            // redirected to (Microsoft's CreateFile docs: "CONOUT$ gets a handle to the active
            // screen buffer, even if SetStdHandle redirects the standard output handle").
            assert!(SetStdHandle(&mut ctx, 0xffff_fff5, 0x1234)); // STD_OUTPUT_HANDLE
            assert!(SetStdHandle(&mut ctx, 0xffff_fff6, 0x1238)); // STD_INPUT_HANDLE
            let (out2, _) = open(&mut ctx, b"CONOUT$\0", RW);
            assert_eq!(out2, out);
            assert!(GetConsoleScreenBufferInfo(&mut ctx, out2.to_raw(), 0x3000));
            assert_eq!(open(&mut ctx, b"CONIN$\0", RW).0, inp);
            assert!(FreeConsole(&mut ctx));
            let (h, e) = open(&mut ctx, b"CONOUT$\0", 0x4000_0000);
            assert!(h.is_invalid());
            assert_eq!(e, ERROR_INVALID_HANDLE);
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/time.c test_FileTimeToSystemTime (373-408) (LGPL-2.1-or-later)
/// FileTimeToSystemTime: 0 is 1601-01-01 00:00:00.000, 1970-01-01 00:00:01 converts back, all
/// ones is ERROR_INVALID_PARAMETER. (The day of week: 1601-01-01 was a Monday, 1970-01-01 a
/// Thursday.)
#[test]
fn push_file_time_to_system_time_follows_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::push_file_time_to_system_time_follows_wine"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (ft, st) = (0x2000u32, 0x2100u32);
            let fields = |ctx: &runtime::Context| -> Vec<u16> {
                (0..8).map(|i| ctx.memory.read::<u16>(st + 2 * i)).collect()
            };
            ctx.memory.write::<u64>(ft, 0);
            assert!(FileTimeToSystemTime(&mut ctx, Ptr::new(ft), Ptr::new(st)));
            assert_eq!(fields(&ctx), [1601, 1, 1, 1, 0, 0, 0, 0]);
            ctx.memory
                .write::<u64>(ft, 10_000_000 + 116_444_736_000_000_000); // TICKSPERSEC + TICKS_1601_TO_1970
            assert!(FileTimeToSystemTime(&mut ctx, Ptr::new(ft), Ptr::new(st)));
            assert_eq!(fields(&ctx), [1970, 1, 4, 1, 0, 0, 1, 0]);
            ctx.memory.write::<u64>(ft, u64::MAX);
            set_last_error(0xdeadbeef);
            assert!(!FileTimeToSystemTime(&mut ctx, Ptr::new(ft), Ptr::new(st)));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        },
    );
}

// provenance: clean (expected values: kernel32 tests thread.c test_reserved_tls 2373-2394)
/// TLS slot 0 is reserved: TlsAlloc never returns it.
#[test]
fn push_tls_slot_zero_is_reserved() {
    in_own_process(
        concat!(module_path!(), "::push_tls_slot_zero_is_reserved"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let tls = TlsAlloc(&mut ctx);
            assert!(tls != 0 && tls != 0xffff_ffff, "tls = {tls:#x}");
            assert!(TlsFree(&mut ctx, tls));
            assert_eq!(TlsAlloc(&mut ctx), tls); // freed, the lowest free slot again
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/path.c test_GetTempPathA, test_GetTempPathW, test_GetTempPath (930-1080) (LGPL-2.1-or-later)
/// GetTempPathA/W follow TMP (TMP=C:\WINDOWS gives "C:\WINDOWS\"). The W form zeroes a buffer
/// too small for the path and returns the size needed; one that fits gets the path and the rest
/// zeroed. The A form leaves a too-small buffer untouched.
#[test]
fn push_temp_path_follows_tmp_like_wine() {
    in_own_process(
        concat!(module_path!(), "::push_temp_path_follows_tmp_like_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x1000, b"TMP\0");
            put_a(&mut ctx, 0x1100, b"C:\\WINDOWS\0");
            assert!(SetEnvironmentVariableA(
                &mut ctx,
                Ptr::new(0x1000),
                Ptr::new(0x1100)
            ));
            let want = w("C:\\WINDOWS\\"); // with its NUL
            let len_with_null = want.len() as u32;
            let (buf, n) = (0x2000u32, 260u32);
            let fill = |ctx: &mut runtime::Context| {
                for i in 0..n {
                    ctx.memory.write::<u16>(buf + 2 * i, b'a' as u16);
                }
            };
            let read = |ctx: &runtime::Context| -> Vec<u16> {
                (0..n)
                    .map(|i| ctx.memory.read::<u16>(buf + 2 * i))
                    .collect()
            };
            fill(&mut ctx);
            assert_eq!(GetTempPathW(&mut ctx, 1, Ptr::new(buf)), len_with_null);
            assert_eq!(read(&ctx)[0], 0);
            assert_eq!(GetTempPathW(&mut ctx, 0, Ptr::new(0)), len_with_null);
            fill(&mut ctx);
            let len = GetTempPathW(&mut ctx, n, Ptr::new(buf));
            assert_eq!(len, len_with_null - 1);
            let got = read(&ctx);
            assert_eq!(&got[..want.len()], &want[..]);
            assert!(got[want.len()..].iter().all(|&c| c == 0));
            let slen = len + 1;
            fill(&mut ctx);
            assert_eq!(GetTempPathW(&mut ctx, slen / 2, Ptr::new(buf)), slen);
            let got = read(&ctx);
            assert!(got[..(slen / 2) as usize].iter().all(|&c| c == 0));
            assert!(got[(slen / 2) as usize..].iter().all(|&c| c == b'a' as u16));
            // The A form: the too-small buffer untouched.
            for i in 0..n {
                ctx.memory.write::<u8>(buf + i, b'a');
            }
            assert_eq!(GetTempPathA(&mut ctx, slen / 2, buf), slen);
            assert!((0..n).all(|i| ctx.memory.read::<u8>(buf + i) == b'a'));
            assert_eq!(GetTempPathA(&mut ctx, n, buf), slen - 1);
            assert_eq!(ctx.memory.read_str(buf), "C:\\WINDOWS\\");
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/version.c test_VerifyVersionInfo (verify_version_tests rows and the v3.10 checks, 195-705) (LGPL-2.1-or-later)
/// VerifyVersionInfoA compares GetVersionEx's version with the structure field by field, major
/// first: a later field is compared only while the earlier ones are equal under an
/// EQUAL/GREATER/LESS condition; a mismatch is ERROR_OLD_WIN_VERSION.
#[test]
fn push_verify_version_info_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_verify_version_info_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // The version Wine's test saw: 6.2.9200 (Wine's win10 default, as an exe without a
            // compatibility manifest reads it). The v3.10 checks below depend on the minor
            // version not being 0.
            super::osversion::set_for_test(Some(super::osversion::OsVersion {
                major: 6,
                minor: 2,
                build: 9200,
                platform: 2,
                csd: "",
                sp_major: 0,
                sp_minor: 0,
                suite: 0x100,
                product: 1,
            }));
            const MINOR: u32 = 0x01;
            const MAJOR: u32 = 0x02;
            const SPMINOR: u32 = 0x10;
            const SPMAJOR: u32 = 0x20;
            const ALL: u32 = MAJOR | MINOR | SPMAJOR | SPMINOR;
            const EQ: u64 = 1;
            const GE: u64 = 3;
            const LT: u64 = 4;
            const LE: u64 = 5;
            const AND: u64 = 6;
            const OR: u64 = 7;
            const ERROR_OLD_WIN_VERSION: u32 = 1150;
            // A condition for one field (its bit's shift: VerSetConditionMask).
            let c = |bit: u32, cond: u64| cond << (3 * bit.trailing_zeros());
            let info = 0x2000u32;
            // The current version, then one field changed (SRCVERSION_*).
            let src = |ctx: &mut runtime::Context, minor: i32, sp_minor: i32, sp_major: i32| {
                ctx.memory.write::<u32>(info, 156);
                assert!(GetVersionExA(ctx, Ptr::new(info)));
                let m = ctx.memory.read::<u32>(info + 8);
                ctx.memory
                    .write::<u32>(info + 8, m.wrapping_add_signed(minor));
                let spj = ctx.memory.read::<u16>(info + 148);
                ctx.memory
                    .write::<u16>(info + 148, spj.wrapping_add_signed(sp_major as i16));
                let spn = ctx.memory.read::<u16>(info + 150);
                ctx.memory
                    .write::<u16>(info + 150, spn.wrapping_add_signed(sp_minor as i16));
            };
            let verify = |ctx: &mut runtime::Context, mask: u32, cond: u64| -> Result<(), u32> {
                set_last_error(0xdeadbeef);
                if VerifyVersionInfoA(ctx, info, mask, cond) {
                    Ok(())
                } else {
                    Err(last_error())
                }
            };
            // (source: minor, sp minor, sp major deltas), type mask, conditions, expected error.
            let rows: &[((i32, i32, i32), u32, u64, Option<u32>)] = &[
                ((1, 0, 0), ALL, c(MAJOR, EQ) | c(MINOR, LT), None),
                (
                    (1, 0, 0),
                    ALL,
                    c(MAJOR, GE) | c(MINOR, LT),
                    Some(ERROR_OLD_WIN_VERSION),
                ),
                ((0, 0, 0), ALL, c(MAJOR, GE) | c(MINOR, LT), None),
                ((0, 0, 0), ALL, c(MAJOR, GE) | c(MINOR, AND), None),
                ((1, 0, 0), ALL, c(MAJOR, LE) | c(MINOR, LT), None),
                (
                    (1, 0, 0),
                    ALL,
                    c(MAJOR, AND) | c(MINOR, LT),
                    Some(ERROR_OLD_WIN_VERSION),
                ),
                (
                    (1, 0, 0),
                    ALL,
                    c(MAJOR, OR) | c(MINOR, LT),
                    Some(ERROR_OLD_WIN_VERSION),
                ),
                (
                    (0, 1, 0),
                    ALL,
                    c(MINOR, EQ) | c(SPMINOR, LT),
                    Some(ERROR_OLD_WIN_VERSION),
                ),
                (
                    (0, 1, 0),
                    ALL,
                    c(MAJOR, EQ) | c(SPMINOR, LT),
                    Some(ERROR_OLD_WIN_VERSION),
                ),
                (
                    (0, 0, 1),
                    ALL,
                    c(MAJOR, EQ) | c(SPMAJOR, EQ),
                    Some(ERROR_OLD_WIN_VERSION),
                ),
                (
                    (0, 1, 0),
                    SPMAJOR | SPMINOR,
                    c(SPMAJOR, EQ) | c(SPMINOR, LT),
                    None,
                ),
                (
                    (0, 1, 0),
                    ALL,
                    c(SPMAJOR, EQ) | c(SPMINOR, LT),
                    Some(ERROR_OLD_WIN_VERSION),
                ),
                (
                    (0, 1, 0),
                    MINOR | SPMAJOR | SPMINOR,
                    c(MINOR, EQ) | c(SPMAJOR, EQ) | c(SPMINOR, LT),
                    None,
                ),
                (
                    (0, 1, 0),
                    ALL,
                    c(MINOR, EQ) | c(SPMAJOR, EQ) | c(SPMINOR, LT),
                    Some(ERROR_OLD_WIN_VERSION),
                ),
                (
                    (0, 1, 0),
                    ALL,
                    c(MAJOR, EQ) | c(MINOR, EQ) | c(SPMAJOR, EQ) | c(SPMINOR, LT),
                    None,
                ),
            ];
            for (i, &((minor, spn, spj), mask, cond, err)) in rows.iter().enumerate() {
                src(&mut ctx, minor, spn, spj);
                let got = verify(&mut ctx, mask, cond);
                assert_eq!(got, err.map_or(Ok(()), Err), "row {i}");
            }
            // v3.10 is below v4.x even when the minor version is compared.
            src(&mut ctx, 0, 0, 0);
            ctx.memory.write::<u32>(info + 4, 3);
            ctx.memory.write::<u32>(info + 8, 10);
            let ge = c(MINOR, GE) | c(MAJOR, GE);
            assert_eq!(verify(&mut ctx, ALL, ge), Ok(()));
            ctx.memory.write::<u32>(info + 8, 0);
            ctx.memory.write::<u16>(info + 148, 10);
            assert_eq!(verify(&mut ctx, ALL, ge), Ok(()));
            ctx.memory.write::<u16>(info + 148, 0);
            ctx.memory.write::<u16>(info + 150, 10);
            assert_eq!(verify(&mut ctx, MINOR | SPMAJOR | SPMINOR, ge), Ok(()));
            // A size of 0 isn't checked.
            src(&mut ctx, 0, 0, 0);
            ctx.memory.write::<u32>(info, 0);
            assert_eq!(verify(&mut ctx, ALL, c(MAJOR, GE)), Ok(()));
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/path.c test_GetFullPathNameA/W invalid_parameters (1996-2102) (LGPL-2.1-or-later)
/// GetFullPathNameA/W of a NULL or empty name: 0, the buffer and file part untouched, the last
/// error unchanged.
#[test]
fn push_full_path_name_of_nothing_follows_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::push_full_path_name_of_nothing_follows_wine"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (empty, out, part) = (0x1000u32, 0x2000u32, 0x3000u32);
            ctx.memory.write::<u16>(empty, 0);
            for name in [0, empty] {
                for (len, buf, lastpart) in [
                    (0, 0, 0),
                    (0, 0, part),
                    (260, 0, 0),
                    (260, out, 0),
                    (260, out, part),
                ] {
                    put_a(&mut ctx, out, b"deadbeef\0");
                    ctx.memory.write::<u32>(part, 0xdeadbeef);
                    set_last_error(0xdeadbeef);
                    assert_eq!(
                        GetFullPathNameA(&mut ctx, Ptr::new(name), len, buf, lastpart),
                        0
                    );
                    assert_eq!(ctx.memory.read_str(out), "deadbeef");
                    assert_eq!(ctx.memory.read::<u32>(part), 0xdeadbeef);
                    assert_eq!(last_error(), 0xdeadbeef);
                    put_w(&mut ctx, out, &w("deadbeef"));
                    assert_eq!(
                        GetFullPathNameW(&mut ctx, Ptr::new(name), len, buf, lastpart),
                        0
                    );
                    assert_eq!(ctx.memory.read::<u16>(out), b'd' as u16);
                    assert_eq!(ctx.memory.read::<u32>(part), 0xdeadbeef);
                    assert_eq!(last_error(), 0xdeadbeef);
                }
            }
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/file.c test__lcreat (331-348) (LGPL-2.1-or-later)
/// _lcreat with attribute 1 makes a read-only file: its handle still writes, DeleteFileA refuses
/// it with ERROR_ACCESS_DENIED, and once SetFileAttributesA makes it normal it can be deleted.
#[test]
fn push_read_only_file_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_read_only_file_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("pushro");
            let (name, data) = (0x2000u32, 0x2100u32);
            put_a(&mut ctx, name, b"ro.tmp\0");
            put_a(&mut ctx, data, b"sillytext\0");
            let h = _lcreat(&mut ctx, name, 1);
            assert_ne!(h, 0xffff_ffff);
            assert_eq!(_hwrite(&mut ctx, h, data, 9), 9);
            assert_eq!(_lclose(&mut ctx, h), 0);
            assert_eq!(GetFileAttributesA(&mut ctx, Ptr::new(name)) & 1, 1);
            set_last_error(0xdeadbeef);
            assert!(!DeleteFileA(&mut ctx, Ptr::new(name)));
            assert_eq!(last_error(), 5); // ERROR_ACCESS_DENIED
            assert!(SetFileAttributesA(&mut ctx, Ptr::new(name), 0x80));
            assert!(DeleteFileA(&mut ctx, Ptr::new(name)));
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/drive.c test_GetDriveTypeA/W (30-135) (LGPL-2.1-or-later)
/// GetDriveTypeA/W: every drive GetLogicalDrives doesn't list is DRIVE_NO_ROOT_DIR; "C:" (the
/// current directory) is a real type; "C?", "C", "?" and "" are DRIVE_NO_ROOT_DIR.
#[test]
fn push_drive_type_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_drive_type_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("pushdrive");
            let s = 0x2000u32;
            let ty = |ctx: &mut runtime::Context, spec: &str| -> (u32, u32) {
                let mut a = spec.as_bytes().to_vec();
                a.push(0);
                put_a(ctx, s, &a);
                let ta = GetDriveTypeA(ctx, s);
                put_w(ctx, s, &w(spec));
                (ta, GetDriveTypeW(ctx, s))
            };
            let drives = GetLogicalDrives(&mut ctx);
            assert_ne!(drives, 0);
            let mut existing = None;
            for (i, letter) in (b'A'..=b'Z').enumerate() {
                let (ta, tw) = ty(&mut ctx, &format!("{}:\\", letter as char));
                assert_eq!(ta, tw);
                assert!((1..=6).contains(&ta), "{}: {ta}", letter as char);
                if drives & (1 << i) == 0 {
                    assert_eq!(ta, 1, "{}:", letter as char);
                } else if ta != 1 {
                    existing = Some(letter as char);
                }
            }
            let c = existing.expect("a drive");
            let (ta, tw) = ty(&mut ctx, &format!("{c}:"));
            assert!(ta > 1 && ta <= 6 && tw > 1 && tw <= 6);
            for spec in [format!("{c}?"), format!("{c}"), "?".into(), String::new()] {
                assert_eq!(ty(&mut ctx, &spec), (1, 1), "{spec:?}");
            }
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/drive.c test_GetDiskFreeSpaceA (137-215) (LGPL-2.1-or-later)
/// GetDiskFreeSpaceA: NULL, "\", "/" and "C:\" succeed; "" fails with ERROR_PATH_NOT_FOUND, as
/// does a drive GetLogicalDrives doesn't list; the total it reports is at least
/// GetDiskFreeSpaceExA's.
#[test]
fn push_disk_free_space_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_disk_free_space_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("pushdisk");
            let (s, spc, bps, free, total) = (0x2000u32, 0x2100u32, 0x2104, 0x2108, 0x210c);
            let call = |ctx: &mut runtime::Context, root: Option<&[u8]>| -> Result<(), u32> {
                let r = match root {
                    Some(b) => {
                        put_a(ctx, s, b);
                        s
                    }
                    None => 0,
                };
                set_last_error(0xdeadbeef);
                if GetDiskFreeSpaceA(ctx, r, spc, bps, free, total) {
                    Ok(())
                } else {
                    Err(last_error())
                }
            };
            assert_eq!(call(&mut ctx, None), Ok(()));
            assert_eq!(call(&mut ctx, Some(b"\0")), Err(3));
            assert_eq!(call(&mut ctx, Some(b"\\\0")), Ok(()));
            assert_eq!(call(&mut ctx, Some(b"/\0")), Ok(()));
            assert_eq!(call(&mut ctx, Some(b"C:\\\0")), Ok(()));
            let drives = GetLogicalDrives(&mut ctx);
            let missing = (0..26).find(|i| drives & (1 << i) == 0).unwrap();
            let root = [b'A' + missing as u8, b':', b'\\', 0];
            assert_eq!(call(&mut ctx, Some(&root)), Err(3));
            assert_eq!(call(&mut ctx, Some(b"C:\\\0")), Ok(()));
            let r = |a: u32| ctx.memory.read::<u32>(a) as u64;
            let tot = r(spc) * r(bps) * r(total);
            put_a(&mut ctx, s, b"C:\\\0");
            let (avail, tot_ex) = (0x2200u32, 0x2208u32);
            assert!(GetDiskFreeSpaceExA(&mut ctx, s, avail, tot_ex, 0));
            assert!(ctx.memory.read::<u64>(tot_ex) <= tot);
        },
    );
}

// provenance: clean (expected values: Wine dlls/ntdll/loader.c LdrGetProcedureAddress, an export
// that isn't there: STATUS_PROCEDURE_NOT_FOUND, ERROR_PROC_NOT_FOUND)
/// GetProcAddress of a name a builtin module doesn't export: NULL with ERROR_PROC_NOT_FOUND, and a
/// soft faked site ("missing-export") naming the module and the function, made once per name:
/// strict mode doesn't stop on it (the CRT probes FlsAlloc this way and goes on), and a name
/// probed again adds no hit (one site, one telemetry report).
#[test]
fn push_get_proc_address_miss_is_a_faked_site() {
    in_own_process(
        concat!(
            module_path!(),
            "::push_get_proc_address_miss_is_a_faked_site"
        ),
        || {
            // Strict mode, read once by the first faked hit: the miss mustn't stop the program.
            // SAFETY: this child process runs only this test, on one thread, before any read.
            unsafe { std::env::set_var("THESEUS_STRICT", "1") };
            assert!(crate::faked::strict());
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x3_0000);
            ctx.memory.null_page = false;
            init_state(0x40_0000, 0..0);
            lock()
                .dlls
                .register_export("kernel32.dll", "CreateFileA", 0x0100_0010);
            put_a(&mut ctx, 0x2_0000, b"kernel32.dll\0");
            put_a(&mut ctx, 0x2_0100, b"NoSuchExportForTest\0");
            let h = LoadLibraryA(&mut ctx, Ptr::new(0x2_0000));
            assert_ne!(h, 0);
            set_last_error(0xdeadbeef);
            assert_eq!(GetProcAddress(&mut ctx, h, Ptr::new(0x2_0100)), 0);
            assert_eq!(last_error(), 127); // ERROR_PROC_NOT_FOUND
            let sites = crate::faked::snapshot();
            assert!(
                sites
                    .iter()
                    .any(|(kind, area, what, n)| *kind == "missing-export"
                        && *area == "kernel32"
                        && what.contains("GetProcAddress(kernel32, NoSuchExportForTest)")
                        && *n == 1),
                "{sites:?}"
            );
            assert_eq!(GetProcAddress(&mut ctx, h, Ptr::new(0x2_0100)), 0);
            assert_eq!(last_error(), 127);
            let hits: Vec<_> = crate::faked::snapshot()
                .into_iter()
                .filter(|(_, _, what, _)| what.contains("NoSuchExportForTest"))
                .collect();
            assert_eq!(hits.len(), 1, "{hits:?}");
            assert_eq!(hits[0].3, 1, "a name probed again adds no hit");
            // The same name missing in another module is a site of its own.
            lock()
                .dlls
                .register_export("user32.dll", "MessageBoxA", 0x0100_0020);
            put_a(&mut ctx, 0x2_0200, b"user32.dll\0");
            let h2 = LoadLibraryA(&mut ctx, Ptr::new(0x2_0200));
            assert_ne!(h2, 0);
            assert_eq!(GetProcAddress(&mut ctx, h2, Ptr::new(0x2_0100)), 0);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(kind, _, what, _)| *kind == "missing-export"
                        && what.contains("GetProcAddress(user32, NoSuchExportForTest)")),
                "{:?}",
                crate::faked::snapshot()
            );
        },
    );
}
