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
