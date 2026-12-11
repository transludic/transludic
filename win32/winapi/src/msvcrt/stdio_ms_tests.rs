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

const STALE0: &str = include_str!("probes/msvcrt_stale_file.native.txt");
const STALE71: &str = include_str!("probes/msvcrt_stale_file.msvcr71.native.txt");
const STALE_WINE: &str = include_str!("probes/msvcrt_stale_file.wine.txt");

/// The text of a file, as the probe prints it.
fn shown(probe_name: &str, path: &str) -> String {
    let text = std::fs::read(path).unwrap_or_default();
    let _ = std::fs::remove_file(path);
    format!("{probe_name}=\"{}\"", String::from_utf8_lossy(&text))
}

/// A FILE used after fclose (crtcov13 review round 2): a write to it sets only _IOERR, which
/// leaves it free, so the next fopen takes the slot again; a second fclose closes nothing.
/// Microsoft's msvcrt.dll 6.00 and msvcr71 7.10 natively (tools/wineprobe/msvcrt_stale_file).
fn stale_cases(ctx: &mut Context, ms: &str, tag: &str) {
    let line = |l: String| wine_in(ms, &l);
    let flag = |c: &Context, f: u32| c.memory.read::<u32>(f + FILE_FLAG);
    let fd_of = |c: &Context, f: u32| c.memory.read::<i32>(f + FILE_FD);
    let open = |c: &mut Context, name: &str, mode: &[u8]| -> (u32, String) {
        let path = format!("{name}_{tag}.txt");
        let n = put(c, C, path.as_bytes());
        let m = put(c, B, mode);
        let f = fopen(c, n, m);
        assert_ne!(f, 0, "fopen {path}");
        (f, path)
    };

    let (f, a) = open(ctx, "stale_a", b"w");
    let fd = fd_of(ctx, f);
    assert_eq!(fd, 3);
    fputc(ctx, i32::from(b'a'), f);
    let r = fclose(ctx, f);
    line(format!(
        "fclose(f)={r} file={} flag={:x}",
        fd_of(ctx, f),
        flag(ctx, f)
    ));
    set_errno0(ctx);
    let r = fputc(ctx, i32::from(b'x'), f);
    let e = errno(ctx);
    line(format!("stale fputc={r} errno={e} flag={:x}", flag(ctx, f)));
    let (g, b) = open(ctx, "stale_b", b"w+");
    line(format!(
        "fopen(b) same slot={} fd same={} flag={:x}",
        i32::from(g == f),
        i32::from(fd_of(ctx, g) == 3),
        flag(ctx, g)
    ));
    fputc(ctx, i32::from(b'b'), g);
    fclose(ctx, g);
    line(shown("stale_b.txt", &b));
    let _ = std::fs::remove_file(&a);

    let (f, c_) = open(ctx, "stale_c", b"w");
    fclose(ctx, f);
    let (g, d) = open(ctx, "stale_d", b"w");
    line(format!("fopen(d) same slot={}", i32::from(g == f)));
    set_errno0(ctx);
    let r = fputc(ctx, i32::from(b'd'), g);
    let e = errno(ctx);
    line(format!("fputc(d)={r} errno={e}"));
    fclose(ctx, g);
    line(shown("stale_d.txt", &d));
    let _ = std::fs::remove_file(&c_);

    let (f, e_) = open(ctx, "stale_e", b"w");
    fclose(ctx, f);
    let (g, f_) = open(ctx, "stale_f", b"w");
    line(format!("fopen(f) same slot={}", i32::from(g == f)));
    fclose(ctx, g);
    line(shown("stale_f.txt", &f_));
    let _ = std::fs::remove_file(&e_);
}

#[test]
fn stale_file_as_microsoft_msvcrt() {
    in_own_process(
        concat!(module_path!(), "::stale_file_as_microsoft_msvcrt"),
        || {
            let mut c = ctx();
            stale_cases(&mut c, STALE0, "0");
        },
    );
}

#[test]
fn stale_file_as_microsoft_msvcr71() {
    in_own_process(
        concat!(module_path!(), "::stale_file_as_microsoft_msvcr71"),
        || {
            version::set_msvcr_ver(71);
            let mut c = ctx();
            stale_cases(&mut c, STALE71, "71");
        },
    );
}

/// A second fclose of a FILE whose descriptor another stream now has (the review's example,
/// where the stale FILE isn't the slot fopen took): EOF, errno untouched, _flag 0 (Wine: "stale
/// fclose=-1 errno=0 flag=0"), and the other stream's descriptor stays open. A freopen of the
/// stale FILE leaves that descriptor alone too.
#[test]
fn stale_file_leaves_new_descriptor() {
    in_own_process(
        concat!(module_path!(), "::stale_file_leaves_new_descriptor"),
        || {
            let mut c = ctx();
            let iob = __iob_func(&mut c);
            // A stale FILE: slot 5, closed, its _file 3.
            let stale = iob + FILE_SIZE * 5;
            let g_name = "stale_new_g.txt";
            let n = put(&mut c, C, g_name.as_bytes());
            let m = put(&mut c, B, b"w");
            let g = fopen(&mut c, n, m);
            assert_ne!(g, 0);
            assert_ne!(g, stale);
            let fd = c.memory.read::<i32>(g + FILE_FD);
            c.memory.write::<i32>(stale + FILE_FD, fd);
            c.memory.write::<u32>(stale + FILE_FLAG, 0x20);
            set_errno0(&mut c);
            let r = fclose(&mut c, stale);
            let e = errno(&mut c);
            let got = format!(
                "stale fclose={r} errno={e} flag={:x}",
                c.memory.read::<u32>(stale + FILE_FLAG)
            );
            wine_in(STALE_WINE, &got);
            let h_name = put(&mut c, D, b"stale_new_h.txt");
            c.memory.write::<u32>(stale + FILE_FLAG, 0x20);
            let h = freopen(&mut c, h_name, m, stale);
            assert_eq!(h, stale);
            assert_ne!(c.memory.read::<i32>(h + FILE_FD), fd);
            fclose(&mut c, h);
            assert_eq!(fputc(&mut c, i32::from(b'g'), g), i32::from(b'g'));
            assert_eq!(fclose(&mut c, g), 0);
            assert_eq!(std::fs::read(g_name).unwrap(), b"g");
            let _ = std::fs::remove_file(g_name);
            let _ = std::fs::remove_file("stale_new_h.txt");
        },
    );
}
