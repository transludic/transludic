//! The review of 3af6b4e4 (crtcov17): _dup2 when DuplicateHandle fails (Microsoft closes the
//! target first, Wine keeps it: Microsoft's behaviour is kept, issue 1346), _pipe under _fmode,
//! _mktemp on a CP1252 template, a saved duplicate of a console descriptor, and the msvcr80
//! cases (wide _setmode modes, __pioinfo's layout) logged with faked!. Each check prints the
//! line tools/wineprobe/msvcrt_fd_review.c prints and finds it in the output of Microsoft's
//! msvcrt.dll 6.00 and msvcr71.dll 7.10 run natively (probes/msvcrt_fd_review.*native.txt).

use super::tests::{A, B, C, ctx, errno, put, set_errno0};
use super::*;
use crate::test_util::in_own_process;

const MS0: &str = include_str!("probes/msvcrt_fd_review.native.txt");
const MS71: &str = include_str!("probes/msvcrt_fd_review.msvcr71.native.txt");

#[track_caller]
fn ms(line: &str) {
    super::tests::wine_in(MS0, line);
    super::tests::wine_in(MS71, line);
}

const O_CREAT: i32 = 0x100;
const O_RDWR: i32 = 2;
const O_TEXT: i32 = 0x4000;
const O_BINARY: i32 = 0x8000;
const FDS: u32 = 0x4d00;

fn in_temp_dir(name: &str) {
    let dir = std::env::temp_dir().join(format!("crtcov-rv-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
}

fn open_rw(c: &mut runtime::Context, at: u32, name: &[u8]) -> i32 {
    let p = put(c, at, name);
    _open(c, p, O_CREAT | O_RDWR | O_BINARY, 0x180)
}

fn faked_hit(kind: &str, what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|&(k, area, w, n)| k == kind && area == "msvcrt" && w.starts_with(what) && n > 0)
}

#[test]
fn dup2_failed_duplicate_keeps_the_target() {
    in_own_process(
        concat!(module_path!(), "::dup2_failed_duplicate_keeps_the_target"),
        || {
            in_temp_dir("dup2");
            let mut c = ctx();
            let a = open_rw(&mut c, A, b"rv_a.tst");
            let b = open_rw(&mut c, B, b"rv_b.tst");
            let h = _get_osfhandle(&mut c, a);
            crate::kernel32::CloseHandle(&mut c, crate::HANDLE::from_raw(h));
            set_errno0(&mut c);
            let r = _dup2(&mut c, a, b);
            let e = errno(&mut c);
            let kept = if _get_osfhandle(&mut c, b) == u32::MAX {
                "none"
            } else {
                "kept"
            };
            set_errno0(&mut c);
            let x = put(&mut c, C, b"x");
            let w = _write(&mut c, b, x, 1);
            ms(&format!(
                "_dup2(closed src, open dst)={r} errno={e} dst_handle={kept} _write(dst)={w} errno={}",
                errno(&mut c)
            ));
        },
    );
}

#[test]
fn pipe_takes_fmode() {
    in_own_process(concat!(module_path!(), "::pipe_takes_fmode"), || {
        let mut c = ctx();
        let fmode = __p__fmode(&mut c);
        c.memory.write::<i32>(fmode, O_BINARY);
        let r = _pipe(&mut c, FDS, 256, 0);
        let (rd, wr) = (c.memory.read::<i32>(FDS), c.memory.read::<i32>(FDS + 4));
        let (a, b) = (_setmode(&mut c, rd, O_TEXT), _setmode(&mut c, wr, O_TEXT));
        ms(&format!(
            "_pipe(0) under _fmode=BINARY: {r} setmode(rd,TEXT) old={a:#x} setmode(wr,TEXT) old={b:#x}"
        ));
        _close(&mut c, rd);
        _close(&mut c, wr);
        c.memory.write::<i32>(fmode, O_TEXT);
        let r = _pipe(&mut c, FDS, 256, 0);
        let rd = c.memory.read::<i32>(FDS);
        let a = _setmode(&mut c, rd, O_BINARY);
        ms(&format!(
            "_pipe(0) under _fmode=TEXT: {r} setmode(rd,BINARY) old={a:#x}"
        ));
    });
}

#[test]
fn mktemp_keeps_cp1252_bytes() {
    in_own_process(
        concat!(module_path!(), "::mktemp_keeps_cp1252_bytes"),
        || {
            in_temp_dir("mktemp1252");
            let mut c = ctx();
            let t = put(&mut c, A, b"\xe9abXXXXXX");
            let p = _mktemp(&mut c, t);
            let bytes: String = (0..4)
                .map(|i| format!(" {:02x}", c.memory.read::<u8>(t + i)))
                .collect();
            let len = c.memory.read_cstr(t).len();
            ms(&format!(
                "_mktemp(e9 template)={} bytes:{bytes} len={len} nul_at_9={}",
                if p == t { "tmpl" } else { "NULL" },
                i32::from(c.memory.read::<u8>(t + 9) == 0)
            ));
        },
    );
}

#[test]
fn console_dup_keeps_its_handle() {
    in_own_process(
        concat!(module_path!(), "::console_dup_keeps_its_handle"),
        || {
            in_temp_dir("condup");
            // Microsoft's and Wine's runs agree the saved copy isn't f's handle (the line's
            // "same type" part compares a pipe the probe's runner gave it: not the console here).
            for probe in [MS0, MS71] {
                assert!(probe.lines().any(|l| {
                    l.starts_with("dup of fd 1 after _dup2(f,1): _get_osfhandle(saved) is f's=0 ")
                }));
            }
            let mut c = ctx();
            let h1 = _get_osfhandle(&mut c, 1);
            let saved = _dup(&mut c, 1);
            let f = open_rw(&mut c, A, b"rv_c.tst");
            let hf = _get_osfhandle(&mut c, f);
            assert_eq!(_dup2(&mut c, f, 1), 0);
            let hs = _get_osfhandle(&mut c, saved);
            assert_ne!(hs, hf, "the saved copy follows fd 1 onto f");
            assert_eq!(hs, h1, "the saved copy keeps the console's handle");
            _dup2(&mut c, saved, 1);
            _close(&mut c, saved);
            _close(&mut c, f);
        },
    );
}

/// msvcr80's wide text modes: refused with EINVAL and a logged faked! (no native msvcr80 probe;
/// Wine accepts them for _MSVCR_VER >= 80). msvcrt.dll gives the same EINVAL without the log.
#[test]
fn setmode_wide_modes_msvcr80_logged() {
    in_own_process(
        concat!(module_path!(), "::setmode_wide_modes_msvcr80_logged"),
        || {
            in_temp_dir("wtext");
            let mut c = ctx();
            let fd = open_rw(&mut c, A, b"rv_w.tst");
            set_errno0(&mut c);
            assert_eq!(_setmode(&mut c, fd, 0x20000), -1);
            assert_eq!(errno(&mut c), 22);
            assert!(!faked_hit("refused", "_setmode _O_WTEXT"));
            super::version::set_msvcr_ver(80);
            for mode in [0x10000, 0x20000, 0x40000] {
                set_errno0(&mut c);
                assert_eq!(_setmode(&mut c, fd, mode), -1);
                assert_eq!(errno(&mut c), 22);
            }
            assert!(faked_hit("refused", "_setmode _O_WTEXT"));
            _close(&mut c, fd);
        },
    );
}

/// __pioinfo under msvcr80 keeps the 6.00/7.10 layout, logged as a difference.
#[test]
fn pioinfo_msvcr80_layout_logged() {
    in_own_process(
        concat!(module_path!(), "::pioinfo_msvcr80_layout_logged"),
        || {
            let mut c = ctx();
            super::version::set_msvcr_ver(80);
            assert!(!faked_hit("differs", "__pioinfo for msvcr80+"));
            assert!(data_export(&mut c, "__pioinfo").is_some());
            assert!(faked_hit("differs", "__pioinfo for msvcr80+"));
        },
    );
}
