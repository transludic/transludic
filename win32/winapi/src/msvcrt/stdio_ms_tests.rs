//! stdio cases where Theseus differed from Microsoft's runtimes (issues 0821, 0823, 0824, 0835,
//! 1191; 0822 matched Microsoft already): deusex-web's tools/wineprobe/msvcrt_stdio_ms.c, as
//! msvcrt.dll and as msvcr71. Expected values are Microsoft's (source native-ms):
//! probes/msvcrt_stdio_ms.native.txt (msvcrt.dll 6.00.8797) and
//! probes/msvcrt_stdio_ms.msvcr71.native.txt (msvcr71.dll 7.10.3052.4), both run under Wine 12.
//! Where Microsoft and Wine differ (fgetc on a "w" stream, _findclose(-1), _chsize of an unknown
//! descriptor) Microsoft's answer is the one asserted.

use runtime::Context;

use super::tests::{A, B, C, D, ctx, errno, put, set_errno0, wine_in};
use super::*;
use crate::test_util::in_own_process;

const MS0: &str = include_str!("probes/msvcrt_stdio_ms.native.txt");
const MS71: &str = include_str!("probes/msvcrt_stdio_ms.msvcr71.native.txt");

/// struct FILE (32-bit): _ptr, _cnt, _base, _flag, _file, ...
const FILE_FLAG: u32 = 12;
const FILE_FD: u32 = 16;
const FILE_SIZE: u32 = 32;

const O_RDONLY: i32 = 0;
const O_CREAT: i32 = 0x100;
const O_TRUNC: i32 = 0x200;

fn size_of(path: &str) -> i64 {
    std::fs::metadata(path).map_or(-1, |m| m.len() as i64)
}

/// The probe's cases, each line checked against `ms`. File names are this test's own (the probe
/// uses ms_w.txt and ms_t.txt), so the two runtimes' tests don't share files.
fn cases(ctx: &mut Context, ms: &str, tag: &str) {
    let line = |l: String| wine_in(ms, &l);
    let iob = __iob_func(ctx);
    for i in [3u32, 11, 19] {
        let f = iob + FILE_SIZE * i;
        line(format!(
            "iob[{i}] file={} flag={:x}",
            ctx.memory.read::<i32>(f + FILE_FD),
            ctx.memory.read::<u32>(f + FILE_FLAG)
        ));
    }

    let (w_name, t_name) = (
        format!("stdio_ms_w_{tag}.txt"),
        format!("stdio_ms_t_{tag}.txt"),
    );
    let wn = put(ctx, C, w_name.as_bytes());
    let tn = put(ctx, D, t_name.as_bytes());
    let mode = |ctx: &mut Context, m: &str| put(ctx, B, m.as_bytes());

    // 0822: Microsoft sets _IOERR (as Theseus did).
    let m = mode(ctx, "w");
    let f = fopen(ctx, wn, m);
    assert_ne!(f, 0);
    for what in ["", " again"] {
        let r = fgetc(ctx, f);
        let e = ferror(ctx, f);
        let flag = ctx.memory.read::<u32>(f + FILE_FLAG);
        line(format!(
            "fgetc(w stream){what}={r} ferror={e:x} flag={flag:x}"
        ));
    }
    fclose(ctx, f);

    // 0823: _O_RDONLY | _O_TRUNC truncates.
    std::fs::write(&t_name, b"hello").unwrap();
    set_errno0(ctx);
    let fd = _open(ctx, tn, O_RDONLY | O_TRUNC, 0);
    let e = errno(ctx);
    line(format!(
        "_open(RDONLY|TRUNC)>2={} errno={e}",
        i32::from(fd > 2)
    ));
    if fd > 2 {
        _close(ctx, fd);
    }
    line(format!(
        "ms_t.txt after _open(RDONLY|TRUNC) size={}",
        size_of(&t_name)
    ));
    set_errno0(ctx);
    let fd = _open(ctx, tn, O_RDONLY | O_TRUNC | O_CREAT, 0x180);
    let e = errno(ctx);
    line(format!(
        "_open(RDONLY|TRUNC|CREAT)>2={} errno={e}",
        i32::from(fd > 2)
    ));
    if fd > 2 {
        _close(ctx, fd);
    }

    // 0824: _findclose of a closed handle is 0; of -1, EINVAL.
    let pattern = put(ctx, A, format!("stdio_ms_*_{tag}.txt").as_bytes());
    let data = 0x5000;
    let h = _findfirst(ctx, pattern, data);
    line(format!("_findfirst ok={}", i32::from(h != -1)));
    for what in ["", "(closed)"] {
        set_errno0(ctx);
        let r = _findclose(ctx, h as u32);
        let e = errno(ctx);
        line(format!("_findclose{what}={r} errno={e}"));
    }
    set_errno0(ctx);
    let r = _findclose(ctx, u32::MAX);
    let e = errno(ctx);
    line(format!("_findclose(-1)={r} errno={e}"));

    // 0835: fsetpos to a negative position is EINVAL.
    let m = mode(ctx, "w+");
    let f = fopen(ctx, tn, m);
    assert_ne!(f, 0);
    let pos = 0x5400;
    ctx.memory.write::<i64>(pos, -5);
    set_errno0(ctx);
    let r = fsetpos(ctx, f, pos);
    let e = errno(ctx);
    line(format!("fsetpos(-5)={r} errno={e}"));
    ctx.memory.write::<i64>(pos, 3);
    set_errno0(ctx);
    let r = fsetpos(ctx, f, pos);
    let e = errno(ctx);
    let tell = ftell(ctx, f);
    line(format!("fsetpos(3)={r} errno={e} tell={tell}"));
    fclose(ctx, f);

    // 1191: _chsize of a descriptor that isn't open: -1, EBADF.
    set_errno0(ctx);
    let r = _chsize(ctx, 99, 0);
    let e = errno(ctx);
    line(format!("_chsize(99) errno 0={r} errno={e}"));
    let at = _errno(ctx);
    ctx.memory.write::<i32>(at, 22);
    let r = _chsize(ctx, 99, 0);
    let e = errno(ctx);
    line(format!("_chsize(99) errno preset={r} errno={e}"));

    let _ = std::fs::remove_file(&w_name);
    let _ = std::fs::remove_file(&t_name);
}

#[test]
fn stdio_as_microsoft_msvcrt() {
    in_own_process(
        concat!(module_path!(), "::stdio_as_microsoft_msvcrt"),
        || {
            let mut c = ctx();
            cases(&mut c, MS0, "0");
        },
    );
}

#[test]
fn stdio_as_microsoft_msvcr71() {
    in_own_process(
        concat!(module_path!(), "::stdio_as_microsoft_msvcr71"),
        || {
            version::set_msvcr_ver(71);
            let mut c = ctx();
            cases(&mut c, MS71, "71");
        },
    );
}

const UNUSED0: &str = include_str!("probes/msvcrt_iob_unused.native.txt");
const UNUSED71: &str = include_str!("probes/msvcrt_iob_unused.msvcr71.native.txt");

/// An _iob entry never opened (flags 0, _file 0) isn't stdin: fgetc/fread give EOF, fseek EINVAL,
/// ftell 0, fputc -1 with _IOERR; fclose leaves _file; _chsize checks the descriptor before the
/// size. Microsoft's msvcrt.dll 6.00 and msvcr71 7.10 natively (tools/wineprobe/msvcrt_iob_unused,
/// crtcov13 review).
fn unused_cases(ctx: &mut Context, ms: &str, tag: &str) {
    let line = |l: String| wine_in(ms, &l);
    let u = __iob_func(ctx) + FILE_SIZE * 7;
    let flag = |c: &Context| c.memory.read::<u32>(u + FILE_FLAG);
    let buf = 0x5800;
    set_errno0(ctx);
    let r = fgetc(ctx, u);
    let e = errno(ctx);
    line(format!("unused fgetc={r} errno={e} flag={:x}", flag(ctx)));
    set_errno0(ctx);
    let r = fread(ctx, buf, 1, 4, u);
    let e = errno(ctx);
    line(format!("unused fread={r} errno={e} flag={:x}", flag(ctx)));
    set_errno0(ctx);
    let r = fseek(ctx, u, 0, 0);
    let e = errno(ctx);
    line(format!("unused fseek={r} errno={e}"));
    set_errno0(ctx);
    let l = ftell(ctx, u);
    let e = errno(ctx);
    line(format!("unused ftell={l} errno={e}"));
    set_errno0(ctx);
    let r = fputc(ctx, i32::from(b'x'), u);
    let e = errno(ctx);
    line(format!("unused fputc={r} errno={e} flag={:x}", flag(ctx)));

    let name = format!("iob_u_{tag}.txt");
    let n = put(ctx, C, name.as_bytes());
    let m = put(ctx, B, b"w");
    let f = fopen(ctx, n, m);
    assert_ne!(f, 0);
    let fd = ctx.memory.read::<i32>(f + FILE_FD);
    line(format!("fopen file>2={}", i32::from(fd > 2)));
    fclose(ctx, f);
    // Microsoft printed the descriptor number (3): here, whatever fopen gave.
    assert_eq!(
        ctx.memory.read::<i32>(f + FILE_FD),
        fd,
        "after fclose: _file kept"
    );
    assert!(ms.lines().any(|l| l == "after fclose file=3 flag=0"));
    assert_eq!(ctx.memory.read::<u32>(f + FILE_FLAG), 0);
    let _ = std::fs::remove_file(&name);

    set_errno0(ctx);
    let r = _chsize(ctx, 99, -1);
    let e = errno(ctx);
    line(format!("_chsize(99, -1)={r} errno={e}"));
}

#[test]
fn unused_iob_as_microsoft_msvcrt() {
    in_own_process(
        concat!(module_path!(), "::unused_iob_as_microsoft_msvcrt"),
        || {
            let mut c = ctx();
            unused_cases(&mut c, UNUSED0, "0");
        },
    );
}

#[test]
fn unused_iob_as_microsoft_msvcr71() {
    in_own_process(
        concat!(module_path!(), "::unused_iob_as_microsoft_msvcr71"),
        || {
            version::set_msvcr_ver(71);
            let mut c = ctx();
            unused_cases(&mut c, UNUSED71, "71");
        },
    );
}

/// _findclose closes only find handles: given a file's handle it fails (-1, EINVAL: Microsoft's
/// runtime on FindClose's failure) and the file stays open.
#[test]
fn findclose_leaves_other_handles() {
    in_own_process(
        concat!(module_path!(), "::findclose_leaves_other_handles"),
        || {
            let mut c = ctx();
            let name = "findclose_other.txt";
            let n = put(&mut c, C, name.as_bytes());
            let fd = _open(&mut c, n, 0x101 | 0x200 | 0x8000, 0x180);
            assert!(fd > 2);
            let h = _get_osfhandle(&mut c, fd);
            set_errno0(&mut c);
            assert_eq!(_findclose(&mut c, h), -1);
            assert_eq!(errno(&mut c), 22);
            let data = put(&mut c, D, b"ok");
            assert_eq!(_write(&mut c, fd, data, 2), 2, "the file is still open");
            _close(&mut c, fd);
            let _ = std::fs::remove_file(name);
        },
    );
}
