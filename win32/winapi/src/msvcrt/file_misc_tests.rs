//! _open with access mode 3 (issue 1324), _getmaxstdio/_setmaxstdio, _get_fmode/_set_fmode,
//! fopen_s/_wfopen_s and _spawnvp. Each check prints the line tools/wineprobe/msvcrt_file_misc.c
//! prints and finds it in Microsoft's msvcrt.dll 6.00 and msvcr71.dll 7.10 run natively
//! (probes/msvcrt_file_misc.*native.txt), or, for the functions those runtimes lack
//! (_get_fmode, _set_fmode, fopen_s, _wfopen_s), in Wine 12's run.

use super::tests::{A, B, C, ctx, errno, put, putw, set_errno0, w};
use super::*;
use crate::test_util::in_own_process;

const MS0: &str = include_str!("probes/msvcrt_file_misc.native.txt");
const MS71: &str = include_str!("probes/msvcrt_file_misc.msvcr71.native.txt");
const WINE: &str = include_str!("probes/msvcrt_file_misc.wine.txt");

#[track_caller]
fn ms(line: &str) {
    super::tests::wine_in(MS0, line);
    super::tests::wine_in(MS71, line);
}

#[track_caller]
fn wine(line: &str) {
    super::tests::wine_in(WINE, line);
}

const O_CREAT: i32 = 0x100;
const O_TRUNC: i32 = 0x200;
const O_TEXT: i32 = 0x4000;
const O_BINARY: i32 = 0x8000;
const PFILE: u32 = 0x4c00;

fn in_temp_dir(name: &str) {
    let dir = std::env::temp_dir().join(format!("crtcov-fm-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
}

fn size_of(name: &str) -> i64 {
    std::fs::metadata(name).map_or(-1, |m| m.len() as i64)
}

fn faked_hit(kind: &str, what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|&(k, area, w, n)| k == kind && area == "msvcrt" && w.starts_with(what) && n > 0)
}

/// Access mode 3 is EINVAL in Microsoft's runtimes, the file untouched (Wine opens it with no
/// access and truncates: Microsoft wins, issue 1324).
#[test]
fn open_access_mode_3_is_einval() {
    in_own_process(
        concat!(module_path!(), "::open_access_mode_3_is_einval"),
        || {
            in_temp_dir("mode3");
            let mut c = ctx();
            let name = put(&mut c, A, b"m3.tst");
            for (label, oflag, exists) in [
                ("3", 3, true),
                ("3|TRUNC", 3 | O_TRUNC, true),
                ("3|CREAT", 3 | O_CREAT, true),
                ("3|CREAT missing", 3 | O_CREAT, false),
                ("3|CREAT|TRUNC", 3 | O_CREAT | O_TRUNC, true),
                ("3|TRUNC missing", 3 | O_TRUNC, false),
            ] {
                let _ = std::fs::remove_file("m3.tst");
                if exists {
                    std::fs::write("m3.tst", b"hello").unwrap();
                }
                set_errno0(&mut c);
                let fd = _open(&mut c, name, oflag, 0x180);
                let e = errno(&mut c);
                assert!(fd < 0, "{label}: _open gave {fd}");
                ms(&format!(
                    "{label}: _open=-1 errno={e} size={}",
                    size_of("m3.tst")
                ));
            }
        },
    );
}

#[test]
fn setmaxstdio_range() {
    in_own_process(concat!(module_path!(), "::setmaxstdio_range"), || {
        let mut c = ctx();
        ms(&format!("_getmaxstdio initial={}", _getmaxstdio(&mut c)));
        for n in [512, 2048, 2049, 1000, 20, 19, 0, -1, 512] {
            set_errno0(&mut c);
            let r = _setmaxstdio(&mut c, n);
            let e = errno(&mut c);
            ms(&format!(
                "_setmaxstdio({n})={r} errno={e} _getmaxstdio={}",
                _getmaxstdio(&mut c)
            ));
        }
    });
}

#[test]
fn get_set_fmode() {
    in_own_process(concat!(module_path!(), "::get_set_fmode"), || {
        let mut c = ctx();
        let pm = 0x4d00;
        let mode = |c: &mut runtime::Context| {
            _get_fmode(c, pm);
            c.memory.read::<i32>(pm)
        };
        set_errno0(&mut c);
        let r = _get_fmode(&mut c, pm);
        let m = c.memory.read::<i32>(pm);
        wine(&format!(
            "_get_fmode={r} mode={m:#x} errno={}",
            errno(&mut c)
        ));
        set_errno0(&mut c);
        let r = _set_fmode(&mut c, O_BINARY);
        let e = errno(&mut c);
        let m = mode(&mut c);
        let p = __p__fmode(&mut c);
        wine(&format!(
            "_set_fmode(BINARY)={r} errno={e} mode={m:#x} *__p__fmode={:#x}",
            c.memory.read::<i32>(p)
        ));
        for (v, label) in [(0x1234, "0x1234"), (0, "0"), (O_TEXT, "TEXT")] {
            set_errno0(&mut c);
            let r = _set_fmode(&mut c, v);
            let e = errno(&mut c);
            let m = mode(&mut c);
            wine(&format!("_set_fmode({label})={r} errno={e} mode={m:#x}"));
        }
        // A NULL pointer: EINVAL (Wine's MSVCRT_CHECK_PMT).
        set_errno0(&mut c);
        assert_eq!(_get_fmode(&mut c, 0), 22);
        assert_eq!(errno(&mut c), 22);
    });
}

fn file_word(c: &runtime::Context) -> &'static str {
    match c.memory.read::<u32>(PFILE) {
        0 => "NULL",
        1 => "untouched",
        _ => "set",
    }
}

#[test]
fn fopen_s_and_wfopen_s() {
    in_own_process(concat!(module_path!(), "::fopen_s_and_wfopen_s"), || {
        in_temp_dir("fopens");
        std::fs::write("fs.tst", b"abc").unwrap();
        let mut c = ctx();
        let name = put(&mut c, A, b"fs.tst");
        let r_mode = put(&mut c, B, b"r");
        c.memory.write::<u32>(PFILE, 1);
        set_errno0(&mut c);
        let r = fopen_s(&mut c, PFILE, name, r_mode);
        let e = errno(&mut c);
        let f = c.memory.read::<u32>(PFILE);
        let ch = getc(&mut c, f) as u8 as char;
        wine(&format!(
            "fopen_s(r)={r} errno={e} file={} getc={ch}",
            file_word(&c)
        ));
        fclose(&mut c, f);
        let missing = put(&mut c, C, b"no_such_file.tst");
        c.memory.write::<u32>(PFILE, 1);
        set_errno0(&mut c);
        let r = fopen_s(&mut c, PFILE, missing, r_mode);
        wine(&format!(
            "fopen_s(missing)={r} errno={} file={}",
            errno(&mut c),
            file_word(&c)
        ));
        let q = put(&mut c, B, b"q");
        c.memory.write::<u32>(PFILE, 1);
        set_errno0(&mut c);
        let r = fopen_s(&mut c, PFILE, name, q);
        wine(&format!(
            "fopen_s(bad mode)={r} errno={} file={}",
            errno(&mut c),
            file_word(&c)
        ));
        // NULL arguments: EINVAL, *pfile untouched.
        c.memory.write::<u32>(PFILE, 1);
        assert_eq!(fopen_s(&mut c, PFILE, 0, r_mode), 22);
        assert_eq!(fopen_s(&mut c, PFILE, name, 0), 22);
        assert_eq!(fopen_s(&mut c, 0, name, r_mode), 22);
        assert_eq!(file_word(&c), "untouched");

        let wname = putw(&mut c, A, &w("fs.tst"));
        let wr = putw(&mut c, B, &w("r"));
        c.memory.write::<u32>(PFILE, 1);
        set_errno0(&mut c);
        let r = _wfopen_s(&mut c, PFILE, wname, wr);
        let e = errno(&mut c);
        let f = c.memory.read::<u32>(PFILE);
        let ch = getc(&mut c, f) as u8 as char;
        wine(&format!(
            "_wfopen_s(r)={r} errno={e} file={} getc={ch}",
            file_word(&c)
        ));
        fclose(&mut c, f);
        let wmissing = putw(&mut c, C, &w("no_such_file.tst"));
        c.memory.write::<u32>(PFILE, 1);
        set_errno0(&mut c);
        let r = _wfopen_s(&mut c, PFILE, wmissing, wr);
        wine(&format!(
            "_wfopen_s(missing)={r} errno={} file={}",
            errno(&mut c),
            file_word(&c)
        ));
    });
}

/// _spawnvp runs nothing: -1 with ENOENT, which Microsoft's runtimes give for a missing program
/// in any mode; logged with faked!.
#[test]
fn spawnvp_runs_nothing() {
    in_own_process(concat!(module_path!(), "::spawnvp_runs_nothing"), || {
        let mut c = ctx();
        let name = put(&mut c, A, b"no_such_prog_xyz");
        let argv = 0x4d00;
        c.memory.write::<u32>(argv, name);
        c.memory.write::<u32>(argv + 4, 0);
        assert!(!faked_hit("differs", "_spawnvp"));
        set_errno0(&mut c);
        let r = _spawnvp(&mut c, 0, name, argv);
        ms(&format!("_spawnvp(missing)={r} errno={}", errno(&mut c)));
        set_errno0(&mut c);
        let r = _spawnvp(&mut c, 99, name, argv);
        ms(&format!(
            "_spawnvp(mode 99, missing)={r} errno={}",
            errno(&mut c)
        ));
        assert!(faked_hit("differs", "_spawnvp"));
    });
}

/// fopen's ccs= encodings aren't translated: logged (issue 1352).
#[test]
fn fopen_ccs_is_logged() {
    in_own_process(concat!(module_path!(), "::fopen_ccs_is_logged"), || {
        in_temp_dir("ccs");
        let mut c = ctx();
        let name = put(&mut c, A, b"ccs.tst");
        let mode = put(&mut c, B, b"w, ccs=UNICODE");
        assert!(!faked_hit("flag", "fopen ccs="));
        let f = fopen(&mut c, name, mode);
        assert_ne!(f, 0);
        fclose(&mut c, f);
        assert!(faked_hit("flag", "fopen ccs="));
    });
}
