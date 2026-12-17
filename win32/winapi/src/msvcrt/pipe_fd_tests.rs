//! Descriptors on kernel32 pipe ends (deusex-web issue 1321). Expected values: Wine's
//! dlls/msvcrt/tests/file.c test__open_osfhandle (a pipe's read end opens on a descriptor above
//! 0, which holds that handle) and Wine's dlls/msvcrt/file.c read/_write (ReadFile's
//! ERROR_BROKEN_PIPE is the end of the file, ERROR_ACCESS_DENIED is EBADF).

use super::tests::{ctx, errno, set_errno0};
use super::*;
use crate::test_util::in_own_process;

/// Guest scratch: the two handles CreatePipe stores, and a buffer.
const HANDLES: u32 = 0x2000;
const BUF: u32 = 0x2100;

fn pipe(c: &mut runtime::Context) -> (u32, u32) {
    assert!(crate::kernel32::CreatePipe(c, HANDLES, HANDLES + 4, 0, 0));
    (
        c.memory.read::<u32>(HANDLES),
        c.memory.read::<u32>(HANDLES + 4),
    )
}

fn put_bytes(c: &mut runtime::Context, at: u32, b: &[u8]) {
    for (i, &x) in b.iter().enumerate() {
        c.memory.write::<u8>(at + i as u32, x);
    }
}

fn get_bytes(c: &runtime::Context, at: u32, n: usize) -> Vec<u8> {
    (0..n).map(|i| c.memory.read::<u8>(at + i as u32)).collect()
}

#[test]
fn open_osfhandle_takes_pipe_ends() {
    in_own_process(
        concat!(module_path!(), "::open_osfhandle_takes_pipe_ends"),
        || {
            let mut c = ctx();
            let (r, w) = pipe(&mut c);
            // Wine file.c:2845: ok(fd > 0) for CreatePipe's read end; the descriptor holds it.
            let rfd = _open_osfhandle(&mut c, r, 0);
            assert!(rfd > 0, "_open_osfhandle(read end) = {rfd}");
            assert_eq!(_get_osfhandle(&mut c, rfd), r);
            let wfd = _open_osfhandle(&mut c, w, 0);
            assert!(wfd > rfd);

            put_bytes(&mut c, BUF, b"ab\r\ncd");
            assert_eq!(_write(&mut c, wfd, BUF, 6), 6);
            assert_eq!(
                _read(&mut c, rfd, BUF + 0x40, 64),
                6,
                "binary: bytes as written"
            );
            assert_eq!(get_bytes(&c, BUF + 0x40, 6), b"ab\r\ncd");

            // The wrong end: EBADF.
            set_errno0(&mut c);
            assert_eq!(_read(&mut c, wfd, BUF + 0x40, 4), -1);
            assert_eq!(errno(&mut c), 9);
            set_errno0(&mut c);
            assert_eq!(_write(&mut c, rfd, BUF, 1), -1);
            assert_eq!(errno(&mut c), 9);

            // The writer closed and the pipe empty: the end of the file.
            assert_eq!(_close(&mut c, wfd), 0);
            assert_eq!(_read(&mut c, rfd, BUF + 0x40, 4), 0);
            assert_eq!(_close(&mut c, rfd), 0);
        },
    );
}

/// Text mode: "\r\n" reads as "\n", and Ctrl-Z ends what's read.
#[test]
fn pipe_text_mode_read() {
    in_own_process(concat!(module_path!(), "::pipe_text_mode_read"), || {
        let mut c = ctx();
        let (r, w) = pipe(&mut c);
        let rfd = _open_osfhandle(&mut c, r, 0x4000); // _O_TEXT
        let wfd = _open_osfhandle(&mut c, w, 0);
        put_bytes(&mut c, BUF, b"x\r\ny\x1az");
        assert_eq!(_write(&mut c, wfd, BUF, 6), 6);
        assert_eq!(_read(&mut c, rfd, BUF + 0x40, 64), 3);
        assert_eq!(get_bytes(&c, BUF + 0x40, 3), b"x\ny");
        // Wine: Ctrl-Z sets WX_ATEOF: later reads give 0 though the writer is open.
        put_bytes(&mut c, BUF, b"more");
        assert_eq!(_write(&mut c, wfd, BUF, 4), 4);
        assert_eq!(_read(&mut c, rfd, BUF + 0x40, 64), 0);
    });
}

/// No reader left: _write fails (Wine: ERROR_NO_DATA maps to EINVAL).
#[test]
fn pipe_write_without_reader() {
    in_own_process(
        concat!(module_path!(), "::pipe_write_without_reader"),
        || {
            let mut c = ctx();
            let (r, w) = pipe(&mut c);
            let rfd = _open_osfhandle(&mut c, r, 0);
            let wfd = _open_osfhandle(&mut c, w, 0);
            assert_eq!(_close(&mut c, rfd), 0);
            set_errno0(&mut c);
            put_bytes(&mut c, BUF, b"q");
            assert_eq!(_write(&mut c, wfd, BUF, 1), -1);
            assert_eq!(errno(&mut c), 22);
        },
    );
}
