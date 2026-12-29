//! _dup, _dup2, _pipe, _setmode, _fstat, __pioinfo, setbuf, _getw, _flushall, _fcloseall,
//! _mktemp, tmpnam, fgetws and fputws (deusex-web issue 1326). Each check prints the line
//! tools/wineprobe/msvcrt_file_exports.c prints and finds it in the output of Microsoft's
//! msvcrt.dll 6.00 and msvcr71.dll 7.10 run natively (probes/msvcrt_file_exports.*native.txt).

use super::tests::{A, B, C, ctx, errno, put, set_errno0};
use super::*;
use crate::test_util::in_own_process;

const MS0: &str = include_str!("probes/msvcrt_file_exports.native.txt");
const MS71: &str = include_str!("probes/msvcrt_file_exports.msvcr71.native.txt");

#[track_caller]
fn ms(line: &str) {
    super::tests::wine_in(MS0, line);
    super::tests::wine_in(MS71, line);
}

const O_RDONLY: i32 = 0;
const O_TEXT: i32 = 0x4000;
const O_BINARY: i32 = 0x8000;
/// Guest scratch beyond tests.rs's A..E strings.
const BUF: u32 = 0x4800;
const ST: u32 = 0x4c00;
const FDS: u32 = 0x4d00;

fn in_temp_dir(name: &str) {
    let dir = std::env::temp_dir().join(format!("crtcov-fe-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
}

fn hex(c: &runtime::Context, at: u32, n: u32) -> String {
    (0..n)
        .map(|i| format!(" {:02x}", c.memory.read::<u8>(at + i)))
        .collect()
}

fn zero(c: &mut runtime::Context, at: u32, n: u32) {
    for i in 0..n {
        c.memory.write::<u8>(at + i, 0);
    }
}

#[test]
fn dup_dup2_setmode_fstat() {
    in_own_process(concat!(module_path!(), "::dup_dup2_setmode_fstat"), || {
        in_temp_dir("dup");
        std::fs::write("fe_a.txt", b"hello\r\nworld\x1azz").unwrap();
        let mut c = ctx();
        let path = put(&mut c, A, b"fe_a.txt");
        let fd = _open(&mut c, path, O_RDONLY, 0);
        let fd2 = _dup(&mut c, fd);
        ms(&format!("_open={fd} _dup={fd2}"));
        for (od, label) in [(-1, "-1"), (99, "99")] {
            set_errno0(&mut c);
            let r = _dup(&mut c, od);
            ms(&format!("_dup({label})={r} errno={}", errno(&mut c)));
        }
        ms(&format!("_dup2(fd,10)={}", _dup2(&mut c, fd, 10)));
        ms(&format!("_dup2(fd,fd)={}", _dup2(&mut c, fd, fd)));
        set_errno0(&mut c);
        let r = _dup2(&mut c, 55, 11);
        ms(&format!("_dup2(55,11)={r} errno={}", errno(&mut c)));
        set_errno0(&mut c);
        let r = _dup2(&mut c, fd, -1);
        ms(&format!("_dup2(fd,-1)={r} errno={}", errno(&mut c)));
        zero(&mut c, BUF, 256);
        let r = _read(&mut c, 10, BUF, 100);
        ms(&format!("_read(10)={r}{}", hex(&c, BUF, 16)));
        let r = _lseek(&mut c, fd2, 0, 1);
        ms(&format!("dup shares the offset: tell(fd2)={r}"));
        _close(&mut c, fd2);
        _close(&mut c, 10);

        _lseek(&mut c, fd, 0, 0);
        ms(&format!(
            "_setmode(fd,BINARY)={:x}",
            _setmode(&mut c, fd, O_BINARY)
        ));
        ms(&format!(
            "_setmode(fd,TEXT) old={:x}",
            _setmode(&mut c, fd, O_TEXT)
        ));
        set_errno0(&mut c);
        let r = _setmode(&mut c, fd, 0x1234);
        ms(&format!("_setmode(fd,0x1234)={r} errno={}", errno(&mut c)));
        set_errno0(&mut c);
        let r = _setmode(&mut c, 77, O_TEXT);
        ms(&format!("_setmode(77)={r} errno={}", errno(&mut c)));
        _setmode(&mut c, fd, O_BINARY);
        let r = _read(&mut c, fd, BUF, 100);
        ms(&format!("binary _read={r}"));

        for i in 0..48 {
            c.memory.write::<u8>(ST + i, 0xcc);
        }
        let r = _fstat(&mut c, fd, ST);
        ms(&format!(
            "_fstat(file)={r} size={} mode={:o} nlink={} dev={} rdev={}",
            c.memory.read::<i32>(ST + 20),
            c.memory.read::<u16>(ST + 6),
            c.memory.read::<i16>(ST + 8),
            c.memory.read::<i32>(ST),
            c.memory.read::<i32>(ST + 16)
        ));
        set_errno0(&mut c);
        let r = _fstat(&mut c, 99, ST);
        ms(&format!("_fstat(99)={r} errno={}", errno(&mut c)));
        _close(&mut c, fd);
        // The file closed with its last descriptor: a new _open gets descriptor 3 again.
        assert_eq!(_open(&mut c, path, O_RDONLY, 0), 3);
    });
}

/// The pipe's ioinfo entries, read the way the probe reads them (36 bytes each).
fn pioinfo_line(c: &mut runtime::Context, table: u32, fd: i32, which: i32) -> String {
    let b = c.memory.read::<u32>(table);
    let e = b + 36 * fd as u32;
    format!(
        "pioinfo[pipe {which}] handle_matches={} wxflag={:02x} pipech={:02x}",
        i32::from(c.memory.read::<u32>(e) == _get_osfhandle(c, fd)),
        c.memory.read::<u8>(e + 4),
        c.memory.read::<u8>(e + 5)
    )
}

#[test]
fn pipe_and_pioinfo() {
    in_own_process(concat!(module_path!(), "::pipe_and_pioinfo"), || {
        let mut c = ctx();
        let table = data_export(&mut c, "__pioinfo").unwrap();
        let r = _pipe(&mut c, FDS, 256, O_BINARY);
        let (rfd, wfd) = (c.memory.read::<i32>(FDS), c.memory.read::<i32>(FDS + 4));
        ms(&format!("_pipe={r} fds={rfd},{wfd}"));
        let data = put(&mut c, A, b"pipe!");
        ms(&format!("_write(pipe)={}", _write(&mut c, wfd, data, 5)));
        zero(&mut c, BUF, 256);
        let r = _read(&mut c, rfd, BUF, 100);
        ms(&format!("_read(pipe)={r} [{}]", super::tests::get(&c, BUF)));
        ms("__pioinfo export=yes");
        // Standard descriptors: the probe's are pipes (its "pioinfo[0] handle_is_std=1
        // wxflag=89": open, pipe, text); here they are the console: open, tty (FDEV), text.
        let b = c.memory.read::<u32>(table);
        for i in 0..3u32 {
            assert_eq!(c.memory.read::<u8>(b + 36 * i + 4), 0xc1, "pioinfo[{i}]");
        }
        ms(&pioinfo_line(&mut c, table, rfd, 0));
        ms(&pioinfo_line(&mut c, table, wfd, 1));
        _close(&mut c, wfd);
        ms(&format!(
            "_read(pipe after writer closed)={}",
            _read(&mut c, rfd, BUF, 100)
        ));
        _close(&mut c, rfd);
        // A closed descriptor's entry is unused again.
        assert_eq!(c.memory.read::<u32>(b + 36 * rfd as u32), u32::MAX);
        assert_eq!(c.memory.read::<u8>(b + 36 * rfd as u32 + 4), 0);

        _pipe(&mut c, FDS, 256, O_TEXT);
        let (rfd, wfd) = (c.memory.read::<i32>(FDS), c.memory.read::<i32>(FDS + 4));
        let data = put(&mut c, A, b"a\r\nb\x1ac");
        _write(&mut c, wfd, data, 6);
        _close(&mut c, wfd);
        zero(&mut c, BUF, 256);
        let r = _read(&mut c, rfd, BUF, 100);
        ms(&format!("_read(text pipe)={r}{}", hex(&c, BUF, 8)));
        let r = _read(&mut c, rfd, BUF, 100);
        ms(&format!("_read(text pipe) again={r}"));
    });
}

#[test]
fn setbuf_getw_flushall_fcloseall() {
    in_own_process(
        concat!(module_path!(), "::setbuf_getw_flushall_fcloseall"),
        || {
            in_temp_dir("getw");
            let mut c = ctx();
            let wb = put(&mut c, B, b"wb");
            let rb = put(&mut c, C, b"rb");
            let path = put(&mut c, A, b"fe_b.bin");
            let f = fopen(&mut c, path, wb);
            setbuf(&mut c, f, 0);
            fputc(&mut c, i32::from(b'x'), f);
            ms(&format!(
                "setbuf(NULL) flushes each write: tell={}",
                ftell(&mut c, f)
            ));
            fclose(&mut c, f);
            std::fs::write("fe_b.bin", [0x44, 0x43, 0x42, 0x41, 0x45, 0, 0, 0]).unwrap();
            let f = fopen(&mut c, path, rb);
            ms(&format!("_getw={:x}", _getw(&mut c, f)));
            ms(&format!("_getw={:x}", _getw(&mut c, f)));
            let r = _getw(&mut c, f);
            ms(&format!(
                "_getw at eof={r:x} feof={}",
                i32::from(feof(&mut c, f) != 0)
            ));
            fclose(&mut c, f);
            std::fs::write("fe_c.bin", b"AB").unwrap();
            let path = put(&mut c, A, b"fe_c.bin");
            let f = fopen(&mut c, path, rb);
            let r = _getw(&mut c, f);
            ms(&format!(
                "_getw short={r:x} feof={}",
                i32::from(feof(&mut c, f) != 0)
            ));
            fclose(&mut c, f);

            std::fs::write("fe_a.txt", b"x").unwrap();
            let w = put(&mut c, B, b"w");
            let r = put(&mut c, C, b"r");
            let p1 = put(&mut c, A, b"fe_d1.txt");
            let a = fopen(&mut c, p1, w);
            let p2 = put(&mut c, A, b"fe_d2.txt");
            fopen(&mut c, p2, w);
            let p3 = put(&mut c, A, b"fe_a.txt");
            fopen(&mut c, p3, r);
            let x = put(&mut c, A, b"x");
            fputs(&mut c, x, a);
            ms(&format!("_flushall={} (3 open + std)", _flushall(&mut c)));
            ms(&format!("_fcloseall={}", _fcloseall(&mut c)));
            let y = put(&mut c, A, b"y");
            ms(&format!("fputs after _fcloseall={}", fputs(&mut c, y, a)));
        },
    );
}

/// The probe's process and thread ids, and _mktemp's digits in its run.
fn probe_ids(probe: &str) -> (String, String, String) {
    let line = probe.lines().find(|l| l.starts_with("pid=")).unwrap();
    let (pid, tid) = line.trim_start_matches("pid=").split_once(" tid=").unwrap();
    let suffix = probe
        .lines()
        .find_map(|l| l.strip_prefix("_mktemp suffix="))
        .unwrap();
    (pid.to_string(), tid.to_string(), suffix.to_string())
}

#[test]
fn mktemp_takes_the_thread_id() {
    in_own_process(
        concat!(module_path!(), "::mktemp_takes_the_thread_id"),
        || {
            // Microsoft's msvcrt.dll and msvcr71.dll both take the thread id (Wine the
            // process id).
            for probe in [MS0, MS71] {
                let (pid, tid, suffix) = probe_ids(probe);
                assert_ne!(pid, tid);
                assert_eq!(suffix, format!("a{tid}"));
            }
            in_temp_dir("mktemp");
            let mut c = ctx();
            let tid = crate::kernel32::GetCurrentThreadId(&mut c) % 100_000;
            let t1 = put(&mut c, A, b"feXXXXXX");
            let p = _mktemp(&mut c, t1);
            assert_eq!(p, t1);
            let name = super::tests::get(&c, p);
            ms(&format!(
                "_mktemp={}",
                if name.starts_with("fe") && name.len() == 8 {
                    "fe+6"
                } else {
                    &name
                }
            ));
            assert_eq!(&name[2..], format!("a{tid:05}"));
            std::fs::write(&name, b"").unwrap();
            let t2 = put(&mut c, B, b"feXXXXXX");
            let p = _mktemp(&mut c, t2);
            assert_eq!(super::tests::get(&c, p)[2..], format!("b{tid:05}"));
            std::fs::remove_file(&name).unwrap();
            for (t, label) in [(&b"feXXXX"[..], "4 X"), (&b""[..], "\"\"")] {
                let at = put(&mut c, C, t);
                set_errno0(&mut c);
                let p = _mktemp(&mut c, at);
                ms(&format!(
                    "_mktemp({label})={} errno={}",
                    if p == 0 {
                        "NULL".to_string()
                    } else {
                        super::tests::get(&c, p)
                    },
                    errno(&mut c)
                ));
            }
        },
    );
}

#[test]
fn mktemp_msvcr71_takes_the_thread_id_too() {
    in_own_process(
        concat!(module_path!(), "::mktemp_msvcr71_takes_the_thread_id_too"),
        || {
            in_temp_dir("mktemp71");
            super::version::set_msvcr_ver(71);
            let mut c = ctx();
            let tid = crate::kernel32::GetCurrentThreadId(&mut c) % 100_000;
            let t = put(&mut c, A, b"feXXXXXX");
            let p = _mktemp(&mut c, t);
            assert_eq!(super::tests::get(&c, p)[2..], format!("a{tid:05}"));
        },
    );
}

/// fwrite of a size * count running past guest memory (Wine's file.c passes a failed
/// conversion's -1 length) writes nothing and returns 0, without a host panic (issue 1333).
#[test]
fn fwrite_past_guest_memory() {
    in_own_process(
        concat!(module_path!(), "::fwrite_past_guest_memory"),
        || {
            in_temp_dir("fwrite");
            let mut c = ctx();
            let name = put(&mut c, A, b"fe_w.txt");
            let mode = put(&mut c, B, b"wb");
            let f = fopen(&mut c, name, mode);
            assert_ne!(f, 0);
            assert_eq!(fwrite(&mut c, C, 1, u32::MAX, f), 0);
            assert_eq!(fwrite(&mut c, C, 0x1000, 0x8_0000, f), 0);
            fclose(&mut c, f);
            assert_eq!(std::fs::metadata("fe_w.txt").unwrap().len(), 0);
        },
    );
}

/// _read, fread and _write with a buffer running past guest memory fail without a host panic:
/// -1 with EINVAL from _read/_write, 0 from fread, and nothing written (issue 1345).
#[test]
fn read_write_past_guest_memory() {
    in_own_process(
        concat!(module_path!(), "::read_write_past_guest_memory"),
        || {
            in_temp_dir("fdread");
            std::fs::write("fe_r.txt", b"abcdef").unwrap();
            let mut c = ctx();
            let name = put(&mut c, A, b"fe_r.txt");
            let fd = _open(&mut c, name, 0x8000, 0); // _O_RDONLY | _O_BINARY
            assert!(fd >= 0);
            set_errno0(&mut c);
            assert_eq!(_read(&mut c, fd, C, u32::MAX), -1);
            assert_eq!(errno(&mut c), EINVAL);
            assert_eq!(_close(&mut c, fd), 0);
            let mode = put(&mut c, B, b"rb");
            let f = fopen(&mut c, name, mode);
            assert_ne!(f, 0);
            assert_eq!(fread(&mut c, C, 1, u32::MAX, f), 0);
            fclose(&mut c, f);
            let wname = put(&mut c, A, b"fe_w2.txt");
            let fd = _open(&mut c, wname, 0x8301, 0x180); // _O_WRONLY|_O_CREAT|_O_TRUNC|_O_BINARY
            assert!(fd >= 0);
            set_errno0(&mut c);
            assert_eq!(_write(&mut c, fd, C, u32::MAX), -1);
            assert_eq!(errno(&mut c), EINVAL);
            // A count of 0 reads no memory (issue 1359).
            assert_eq!(_write(&mut c, fd, 0xffff_fff0, 0), 0);
            assert_eq!(_close(&mut c, fd), 0);
            // A closed descriptor is EBADF before the buffer is looked at (issue 1359).
            set_errno0(&mut c);
            assert_eq!(_write(&mut c, fd, C, u32::MAX), -1);
            assert_eq!(errno(&mut c), EBADF);
            assert_eq!(std::fs::metadata("fe_w2.txt").unwrap().len(), 0);
        },
    );
}

#[test]
fn tmpnam_names() {
    in_own_process(concat!(module_path!(), "::tmpnam_names"), || {
        let mut c = ctx();
        let pid = crate::kernel32::GetCurrentProcessId(&mut c);
        let mut b32 = String::new();
        let mut n = pid;
        while n != 0 {
            let d = (n % 32) as u8;
            b32.insert(0, char::from(if d < 10 { b'0' + d } else { b'a' + d - 10 }));
            n /= 32;
        }
        // The probe's names have this form: "\s", the process id in base 32, '.', a counter
        // that starts empty.
        for probe in [MS0, MS71] {
            let name = probe
                .lines()
                .find_map(|l| l.strip_prefix("tmpnam(NULL)="))
                .unwrap();
            let id = name.strip_prefix("\\s").unwrap().strip_suffix('.').unwrap();
            assert!(
                id.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'v').contains(&b))
            );
            assert!(probe.contains(&format!("tmpnam(buf) is buf=1 {name}1")));
            assert!(probe.contains(&format!("tmpnam again={name}2")));
        }
        let p = tmpnam(&mut c, 0);
        let first = super::tests::get(&c, p);
        assert_eq!(first, format!("\\s{b32}."));
        let p = tmpnam(&mut c, BUF);
        assert_eq!(p, BUF);
        assert_eq!(super::tests::get(&c, p), format!("\\s{b32}.1"));
        let p = tmpnam(&mut c, 0);
        assert_eq!(super::tests::get(&c, p), format!("\\s{b32}.2"));
    });
}

#[test]
fn fputws_fgetws() {
    in_own_process(concat!(module_path!(), "::fputws_fgetws"), || {
        in_temp_dir("ws");
        let mut c = ctx();
        let path = put(&mut c, A, b"fe_e.txt");
        let text = super::tests::putw(&mut c, C, &super::tests::w("ab\ncd"));
        for (wmode, rmode, label) in [(&b"w"[..], &b"r"[..], "text"), (b"wb", b"rb", "binary")] {
            let m = put(&mut c, B, wmode);
            let f = fopen(&mut c, path, m);
            ms(&format!("fputws({label})={}", fputws(&mut c, text, f)));
            fclose(&mut c, f);
            let bytes = std::fs::read("fe_e.txt").unwrap();
            let dump: String = bytes.iter().map(|b| format!(" {b:02x}")).collect();
            ms(&format!(
                "{label} fputws wrote {} bytes:{dump}",
                bytes.len()
            ));
            let m = put(&mut c, B, rmode);
            let f = fopen(&mut c, path, m);
            if label == "text" {
                for which in ["fgetws(text)", "fgetws(text) 2"] {
                    zero(&mut c, BUF, 128);
                    let r = fgetws(&mut c, BUF, 64, f);
                    let mut line = format!("{which}={}", if r != 0 { "ok" } else { "NULL" });
                    let mut at = BUF;
                    while c.memory.read::<u16>(at) != 0 {
                        line += &format!(" {:04x}", c.memory.read::<u16>(at));
                        at += 2;
                    }
                    ms(&line);
                }
                let r = fgetws(&mut c, BUF, 64, f);
                ms(&format!(
                    "fgetws at eof={}",
                    if r != 0 { "ok" } else { "NULL" }
                ));
            } else {
                zero(&mut c, BUF, 128);
                let r = fgetws(&mut c, BUF, 3, f);
                ms(&format!(
                    "fgetws(binary, n=3)={} {:04x} {:04x}",
                    if r != 0 { "ok" } else { "NULL" },
                    c.memory.read::<u16>(BUF),
                    c.memory.read::<u16>(BUF + 2)
                ));
                assert_eq!(c.memory.read::<u16>(BUF + 4), 0);
            }
            fclose(&mut c, f);
        }
    });
}
