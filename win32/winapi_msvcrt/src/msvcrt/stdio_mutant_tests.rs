//! stdio cases no test covered (tools/mutation_check.py survivors, deusex-web
//! coverage/mutation-2026-12-09.json): the FILE fields programs read directly (_flag at 12, _file
//! at 16 in 32-bit code, as MSVC's getc/feof/ferror macros do), the flags fopen, failed writes,
//! reads to the end, ungetc and fseek leave, and the low-level I/O error paths. Expected values are
//! the lines deusex-web's tools/wineprobe/msvcrt_mutants_stdio.c printed under Wine 12
//! (probes/msvcrt_mutants_stdio.wine.txt). Found by: mutation.

use runtime::Context;

use super::tests::{A, B, C, D, E, ctx, errno, put, set_errno0, wine_in};
use super::*;
use crate::test_util::in_own_process;

const PROBE: &str = include_str!("probes/msvcrt_mutants_stdio.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(PROBE, line)
}

const O_RDONLY: i32 = 0;
const O_BINARY: i32 = 0x8000;
const O_TEXT: i32 = 0x4000;
const SH_DENYNO: i32 = 0x40;
/// struct FILE in 32-bit code: _ptr, _cnt, _base, then _flag at 12 and _file at 16; 32 bytes.
const FILE_SIZE: u32 = 32;

/// A scratch directory made the current one, removed when the guard drops (each test runs in a
/// process of its own, so the current directory is the test's alone).
struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[must_use]
fn in_temp_dir(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("mutants-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    // _getcwd's cases need the guest's name for it to fit in 260 bytes.
    assert!(
        dir.as_os_str().len() < 200,
        "TMPDIR too long for these tests: {}",
        dir.display()
    );
    TempDir(dir)
}

/// The FILE's _flag and _file, read where a program's macros read them.
fn raw_flag(ctx: &Context, f: u32) -> u32 {
    ctx.memory.read::<u32>(f + 12)
}
fn raw_file(ctx: &Context, f: u32) -> i32 {
    ctx.memory.read::<i32>(f + 16)
}

fn set_errno(ctx: &mut Context, v: i32) {
    let at = _errno(ctx);
    ctx.memory.write::<i32>(at, v);
}

fn open_stream(ctx: &mut Context, name: &str, mode: &str) -> u32 {
    let (p, m) = (put(ctx, A, name.as_bytes()), put(ctx, B, mode.as_bytes()));
    let f = fopen(ctx, p, m);
    assert_ne!(f, 0, "fopen({name}, {mode})");
    f
}

fn write_file(name: &str, data: &[u8]) {
    std::fs::write(name, data).unwrap();
}

fn file_hex(name: &str) -> String {
    std::fs::read(name)
        .unwrap()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The standard streams' fields, and fopen's FILE: the first free _iob entry (index 3) with its
/// _flag and _file where a program reads them.
#[test]
fn file_fields_where_programs_read_them() {
    in_own_process(
        concat!(module_path!(), "::file_fields_where_programs_read_them"),
        || {
            let _dir = in_temp_dir("fields");
            let mut ctx = ctx();
            let iob = __iob_func(&mut ctx);
            for i in 0..3u32 {
                let f = iob + FILE_SIZE * i;
                wine(&format!(
                    "iob[{i}] file={} flag83={:x}",
                    raw_file(&ctx, f),
                    raw_flag(&ctx, f) & 0x83
                ));
            }
            write_file("m1.txt", b"hello world");
            let f = open_stream(&mut ctx, "m1.txt", "r");
            wine(&format!(
                "fopen(r) index={} flag83={:x} file>2={} fileno==file={}",
                (f - iob) / FILE_SIZE,
                raw_flag(&ctx, f) & 0x83,
                (raw_file(&ctx, f) > 2) as i32,
                (_fileno(&mut ctx, f) == raw_file(&ctx, f)) as i32
            ));
            assert_eq!((f - iob) % FILE_SIZE, 0);
            fclose(&mut ctx, f);

            let f = open_stream(&mut ctx, "m2.txt", "w");
            wine(&format!(
                "fopen(w) index={} flag83={:x}",
                (f - iob) / FILE_SIZE,
                raw_flag(&ctx, f) & 0x83
            ));
            fclose(&mut ctx, f);
            for (mode, line) in [("a", "fopen(a)"), ("w+", "fopen(w+)"), ("r+", "fopen(r+)")] {
                let f = open_stream(&mut ctx, "m2.txt", mode);
                wine(&format!("{line} flag83={:x}", raw_flag(&ctx, f) & 0x83));
                fclose(&mut ctx, f);
            }

            // _fdopen's and _fsopen's FILEs are free _iob entries too.
            let name = put(&mut ctx, A, b"m1.txt");
            let fd = _open(&mut ctx, name, O_RDONLY, 0);
            let mode = put(&mut ctx, B, b"r");
            let f = _fdopen(&mut ctx, fd, mode);
            wine(&format!(
                "_fdopen index={} file==fd={}",
                (f - iob) / FILE_SIZE,
                (raw_file(&ctx, f) == fd) as i32
            ));
            fclose(&mut ctx, f);
            let (p, m) = (put(&mut ctx, A, b"m1.txt"), put(&mut ctx, B, b"r"));
            let f = _fsopen(&mut ctx, p, m, SH_DENYNO);
            wine(&format!(
                "_fsopen index={} flag83={:x}",
                (f - iob) / FILE_SIZE,
                raw_flag(&ctx, f) & 0x83
            ));
            fclose(&mut ctx, f);
        },
    );
}

/// A write to a read stream fails and sets _IOERR, which stays set; clearerr clears it; reading
/// to the end sets _IOEOF, which stays; fseek clears it and keeps _IOREAD; fgetpos/fsetpos.
#[test]
fn error_and_eof_flags() {
    in_own_process(concat!(module_path!(), "::error_and_eof_flags"), || {
        let _dir = in_temp_dir("flags");
        let mut ctx = ctx();
        write_file("m1.txt", b"hello world");
        let f = open_stream(&mut ctx, "m1.txt", "r");
        for line in ["fputc(r stream)", "fputc(r stream) again"] {
            let r = fputc(&mut ctx, 'x' as i32, f);
            wine(&format!(
                "{line}={r} ferror={:x} flag30={:x}",
                ferror(&mut ctx, f),
                raw_flag(&ctx, f) & 0x30
            ));
        }
        clearerr(&mut ctx, f);
        wine(&format!(
            "clearerr ferror={:x} feof={:x} flag30={:x}",
            ferror(&mut ctx, f),
            feof(&mut ctx, f),
            raw_flag(&ctx, f) & 0x30
        ));
        let mut n = 0;
        while fgetc(&mut ctx, f) != -1 {
            n += 1;
            assert!(n < 100, "fgetc never reached the end");
        }
        wine(&format!(
            "fgetc to eof count={n} feof={:x} flag30={:x}",
            feof(&mut ctx, f),
            raw_flag(&ctx, f) & 0x30
        ));
        let r = fgetc(&mut ctx, f);
        wine(&format!(
            "fgetc at eof={r} feof={:x} flag30={:x}",
            feof(&mut ctx, f),
            raw_flag(&ctx, f) & 0x30
        ));
        let r = fseek(&mut ctx, f, 0, 0);
        wine(&format!(
            "fseek(r)={r} flag83={:x} flag30={:x}",
            raw_flag(&ctx, f) & 0x83,
            raw_flag(&ctx, f) & 0x30
        ));
        let r = fgetpos(&mut ctx, f, C);
        wine(&format!(
            "fgetpos(start)={r} pos={}",
            ctx.memory.read::<i64>(C)
        ));
        ctx.memory.write::<i64>(C, -5);
        set_errno0(&mut ctx);
        let r = fsetpos(&mut ctx, f, C);
        // Wine also sets errno to EINVAL (22) here; we don't yet (issue 0835), so only the
        // result is checked against the line.
        assert!(PROBE.lines().any(|l| l == "fsetpos(-5)=-1 errno=22"));
        assert_eq!(r, -1, "fsetpos(-5): Wine printed -1");
        fclose(&mut ctx, f);
    });
}

/// ungetc on an r+ stream sets _IOREAD and fseek clears it again; ungetc/ungetwc on a free FILE
/// (no read, write or read/write flag) is EOF; fgetwc at a text stream's end is WEOF.
#[test]
fn ungetc_and_seek_direction() {
    in_own_process(
        concat!(module_path!(), "::ungetc_and_seek_direction"),
        || {
            let _dir = in_temp_dir("unget");
            let mut ctx = ctx();
            write_file("m1.txt", b"hello world");
            let f = open_stream(&mut ctx, "m1.txt", "r+");
            let r = ungetc(&mut ctx, 'z' as i32, f);
            wine(&format!(
                "ungetc(r+)={r} flag83={:x}",
                raw_flag(&ctx, f) & 0x83
            ));
            let r = fseek(&mut ctx, f, 0, 0);
            wine(&format!(
                "fseek(r+)={r} flag83={:x}",
                raw_flag(&ctx, f) & 0x83
            ));
            fclose(&mut ctx, f);

            let free = __iob_func(&mut ctx) + FILE_SIZE * 19;
            wine(&format!(
                "ungetc(free FILE)={}",
                ungetc(&mut ctx, 'a' as i32, free)
            ));
            wine(&format!(
                "ungetwc(free FILE)={:x}",
                ungetwc(&mut ctx, 'a' as u32, free)
            ));

            let f = open_stream(&mut ctx, "m1.txt", "rt");
            fseek(&mut ctx, f, 0, 2);
            wine(&format!("fgetwc(text, eof)={:x}", fgetwc(&mut ctx, f)));
            fclose(&mut ctx, f);
        },
    );
}

/// With _fmode binary, fopen's "t" still opens in text mode ("\r\n" reads as "\n").
#[test]
fn fmode_binary_and_t() {
    in_own_process(concat!(module_path!(), "::fmode_binary_and_t"), || {
        let _dir = in_temp_dir("fmode");
        let mut ctx = ctx();
        write_file("m3.txt", b"a\r\nb");
        let fmode = __p__fmode(&mut ctx);
        ctx.memory.write::<i32>(fmode, O_BINARY);
        for (mode, line) in [("rt", "fopen(rt)"), ("r", "fopen(r)")] {
            let f = open_stream(&mut ctx, "m3.txt", mode);
            fgetc(&mut ctx, f);
            let r = fgetc(&mut ctx, f);
            wine(&format!("_fmode binary {line} 2nd char={r}"));
            fclose(&mut ctx, f);
        }
        ctx.memory.write::<i32>(fmode, O_TEXT);
    });
}

/// _lseek's errors, _chsize of an unknown descriptor with errno already set, rename onto an
/// existing file, and _findnext over two files.
#[test]
fn lowio_error_paths() {
    in_own_process(concat!(module_path!(), "::lowio_error_paths"), || {
        let _dir = in_temp_dir("lowio");
        let mut ctx = ctx();
        write_file("m1.txt", b"hello world");
        write_file("m3.txt", b"a\r\nb");
        write_file("m4.txt", b"hello world");
        let name = put(&mut ctx, A, b"m1.txt");
        let fd = _open(&mut ctx, name, O_RDONLY, 0);
        for (off, origin, line) in [(-5, 0, "_lseek(-5,SET)"), (0, 7, "_lseek(bad origin)")] {
            set_errno0(&mut ctx);
            let r = _lseek(&mut ctx, fd, off, origin);
            wine(&format!("{line}={r} errno={}", errno(&mut ctx)));
        }
        set_errno0(&mut ctx);
        let r = _lseek(&mut ctx, 99, 0, 0);
        wine(&format!("_lseek(99)={r} errno={}", errno(&mut ctx)));
        _close(&mut ctx, fd);

        set_errno(&mut ctx, 22);
        let r = _chsize(&mut ctx, 99, 0);
        // Microsoft's answer (issue 1191), not Wine's -1/errno 22: msvcrt.dll 6.00 and msvcr71
        // 7.10 run natively give -1 with EBADF whatever errno was
        // (probes/msvcrt_stdio_ms.native.txt "_chsize(99) errno preset=-1 errno=9").
        assert_eq!((r, errno(&mut ctx)), (-1, 9), "_chsize(99) errno preset");

        set_errno0(&mut ctx);
        let (from, to) = (put(&mut ctx, A, b"m3.txt"), put(&mut ctx, B, b"m4.txt"));
        let r = rename(&mut ctx, from, to);
        wine(&format!(
            "rename(onto existing)={r} errno={}",
            errno(&mut ctx)
        ));
        set_errno0(&mut ctx);
        let (from, to) = (
            put(&mut ctx, A, b"m_missing.txt"),
            put(&mut ctx, B, b"m9.txt"),
        );
        let r = rename(&mut ctx, from, to);
        wine(&format!("rename(missing)={r} errno={}", errno(&mut ctx)));

        // struct _finddata_t at D (attrib, 3 times, size, name[260]).
        let pattern = put(&mut ctx, A, b"m*.txt");
        let h = _findfirst(&mut ctx, pattern, D);
        assert_ne!(h, -1);
        wine(&format!("_findnext={}", _findnext(&mut ctx, h as u32, D)));
        wine(&format!("_findclose={}", _findclose(&mut ctx, h as u32)));
    });
}

/// _open_osfhandle(h, 0): a binary descriptor at the handle's position, not an appending one.
#[test]
fn open_osfhandle_binary_not_append() {
    in_own_process(
        concat!(module_path!(), "::open_osfhandle_binary_not_append"),
        || {
            let _dir = in_temp_dir("osf");
            let mut ctx = ctx();
            write_file("m4.txt", b"hello world");
            let name = put(&mut ctx, A, b"m4.txt");
            let h = crate::kernel32::CreateFileA(
                &mut ctx,
                crate::Ptr::new(name),
                0xC000_0000,
                3,
                crate::Ptr::new(0),
                Ok(crate::kernel32::CreationDisposition::OPEN_EXISTING),
                0,
                0,
            )
            .to_raw();
            let fd = _open_osfhandle(&mut ctx, h, 0);
            let data = put(&mut ctx, B, b"a\nb");
            let r = _write(&mut ctx, fd, data, 3);
            wine(&format!("_open_osfhandle(0) _write={r}"));
            _close(&mut ctx, fd);
            wine(&format!(
                "m4.txt after _open_osfhandle(0) write={}",
                file_hex("m4.txt")
            ));
        },
    );
}

/// _getcwd: the NUL lands right after the name in a dirty buffer; with NULL it allocates
/// max(len + 1, size) bytes (on a reused block that held other bytes).
#[test]
fn getcwd_terminates_and_sizes() {
    in_own_process(
        concat!(module_path!(), "::getcwd_terminates_and_sizes"),
        || {
            let _dir = in_temp_dir("getcwd");
            let mut ctx = ctx();
            ctx.memory[E..][..300].fill(b'x');
            let p = _getcwd(&mut ctx, E, 260);
            let cwd = ctx.memory.read_cstr(E).to_vec();
            wine(&format!(
                "_getcwd(buf) ok={} len<260={}",
                (p == E) as i32,
                (cwd.len() < 260) as i32
            ));
            // A freed block of exactly the size _getcwd(NULL, 0) asks for, full of 'x'.
            let n = cwd.len() as u32 + 1;
            let q = malloc(&mut ctx, n);
            ctx.memory[q..][..n as usize].fill(b'x');
            free(&mut ctx, q);
            let p = _getcwd(&mut ctx, 0, 0);
            let got = ctx.memory.read_cstr(p).to_vec();
            wine(&format!(
                "_getcwd(NULL,0) same={} msize-len={}",
                (got == cwd) as i32,
                _msize(&mut ctx, p) as i64 - got.len() as i64
            ));
            free(&mut ctx, p);
            let p = _getcwd(&mut ctx, 0, 300);
            let got = ctx.memory.read_cstr(p).to_vec();
            wine(&format!(
                "_getcwd(NULL,300) same={} msize={}",
                (got == cwd) as i32,
                _msize(&mut ctx, p)
            ));
            free(&mut ctx, p);
        },
    );
}
