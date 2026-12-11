//! The C runtime's minor issues from the retro code review of crt-runtime (deusex-web issues
//! 0910-0913, 0916, 0918-0920): the cases of deusex-web's tools/wineprobe/msvcrt_retro_minor.c
//! and msvcrt_retro_minor2.c. Expected values are Microsoft's (source native-ms):
//! probes/msvcrt_retro_minor*.native.txt (msvcrt.dll 6.00.8797) and *.msvcr71.native.txt
//! (msvcr71.dll 7.10.3052.4), both run under Wine 12. Microsoft and Wine agree on every line but
//! strtol's invalid base (Microsoft: 0, errno untouched, *end = the string; Wine: EINVAL, *end
//! untouched; Microsoft's is asserted). Where Microsoft's runtimes fault (strtol(NULL), and
//! _msize(NULL) in every runtime), Theseus keeps Wine's answer or returns -1 without a fault.

use runtime::Context;

use super::tests::{A, B, C, ctx, errno, put, set_errno0, wine_in};
use super::*;
use crate::test_util::{CALLBACK_C, ON_CALLBACK, in_own_process};

const MS0: &str = include_str!("probes/msvcrt_retro_minor.native.txt");
const MS71: &str = include_str!("probes/msvcrt_retro_minor.msvcr71.native.txt");
const WINE0: &str = include_str!("probes/msvcrt_retro_minor.wine.txt");
const MS0_2: &str = include_str!("probes/msvcrt_retro_minor2.native.txt");

/// Both Microsoft runtimes printed `line`.
#[track_caller]
fn ms(line: &str) {
    wine_in(MS0, line);
    wine_in(MS71, line);
}

fn in_temp_dir(name: &str) {
    let dir = std::env::temp_dir().join(format!("crtcov-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
}

/// 0918: clock counts from the process's start, not from its own first call.
#[test]
fn clock_counts_from_process_start() {
    in_own_process(
        concat!(module_path!(), "::clock_counts_from_process_start"),
        || {
            let mut c = ctx();
            std::thread::sleep(std::time::Duration::from_millis(300));
            let t = clock(&mut c);
            ms(&format!("clock after 300ms>=250={}", i32::from(t >= 250)));
        },
    );
}

/// 0916: raise(SIGFPE) hands the handler _FPE_EXPLICITGEN (0x8c).
#[test]
fn raise_sigfpe_code() {
    in_own_process(concat!(module_path!(), "::raise_sigfpe_code"), || {
        let mut c = ctx();
        let got = std::rc::Rc::new(std::cell::Cell::new((-1i32, -1i32)));
        let g = got.clone();
        ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(move |_ctx: &mut Context, _addr, args| {
                g.set((args[0] as i32, args[1] as i32));
            }))
        });
        signal(&mut c, 8, CALLBACK_C);
        raise(&mut c, 8);
        let (sig, code) = got.get();
        ms(&format!("raise(SIGFPE) sig={sig} code={code:x}"));
    });
}

/// 0919: a control word of 0 is a value, and _controlfp leaves _EM_DENORMAL alone.
#[test]
fn controlfp_zero_word() {
    in_own_process(concat!(module_path!(), "::controlfp_zero_word"), || {
        let mut c = ctx();
        let old = _controlfp(&mut c, 0, 0);
        let set = _controlfp(&mut c, 0, 0x300 | 0x30000 | 0x40000);
        let now = _controlfp(&mut c, 0, 0);
        let all = _controlfp(&mut c, 0, u32::MAX);
        let all_now = _controlfp(&mut c, 0, 0);
        _controlfp(&mut c, old, u32::MAX);
        ms(&format!(
            "_controlfp(0, RC|PC|IC)={set:x} then={now:x} (initial {old:x})"
        ));
        ms(&format!("_controlfp(0, ~0)={all:x} then={all_now:x}"));
    });
}

/// 0912: freopen of stdout keeps descriptor 1.
#[test]
fn freopen_stdout_keeps_descriptor_1() {
    in_own_process(
        concat!(module_path!(), "::freopen_stdout_keeps_descriptor_1"),
        || {
            in_temp_dir("retro-freopen");
            let mut c = ctx();
            let stdout = __iob_func(&mut c) + 32;
            let path = put(&mut c, A, b"retro_out.txt");
            let mode = put(&mut c, B, b"w");
            let f = freopen(&mut c, path, mode, stdout);
            let fd = if f != 0 { _fileno(&mut c, f) } else { -2 };
            let line = format!("freopen(stdout) ok={} fileno={fd}", i32::from(f == stdout));
            wine_in(MS0_2, &line);
            // The standard handle follows descriptor 1 to the file (Wine: dlls/msvcrt/file.c
            // msvcrt_free_fd/msvcrt_set_fd call SetStdHandle for fd < 3).
            let h = _get_osfhandle(&mut c, 1);
            assert_ne!(h, 0xF11E_0002, "descriptor 1 is the file, not the console");
            assert_eq!(crate::kernel32::GetStdHandle(&mut c, -11i32 as u32), h);
            assert_eq!(_close(&mut c, 1), 0);
            assert_eq!(crate::kernel32::GetStdHandle(&mut c, -11i32 as u32), 0);
            // A negative descriptor closes nothing (stdin stays).
            set_errno0(&mut c);
            assert_eq!(_close(&mut c, -1), -1);
            assert_eq!(errno(&mut c), 9);
            assert_ne!(_get_osfhandle(&mut c, 0), u32::MAX);
        },
    );
}

/// 0910: fgetc's scratch byte doesn't overwrite _wctime's text.
#[test]
fn wctime_text_survives_fgetc() {
    in_own_process(
        concat!(module_path!(), "::wctime_text_survives_fgetc"),
        || {
            in_temp_dir("retro-wctime");
            let mut c = ctx();
            c.memory.write::<i32>(C, 0);
            let w = _wctime(&mut c, C);
            assert_ne!(w, 0);
            let text = |c: &Context| -> Vec<u16> {
                (0..26).map(|i| c.memory.read::<u16>(w + 2 * i)).collect()
            };
            let before = text(&c);
            std::fs::write("retro_in.txt", b"ab").unwrap();
            let path = put(&mut c, A, b"retro_in.txt");
            let mode = put(&mut c, B, b"rb");
            let f = fopen(&mut c, path, mode);
            assert_ne!(f, 0);
            fgetc(&mut c, f);
            fgetc(&mut c, f);
            fclose(&mut c, f);
            ms(&format!(
                "_wctime after fgetc same={}",
                i32::from(text(&c) == before)
            ));
        },
    );
}

/// 0911: private adjustor thunks (G, H) are virtual.
#[test]
fn undname_adjustor_thunks() {
    in_own_process(concat!(module_path!(), "::undname_adjustor_thunks"), || {
        let mut c = ctx();
        for m in [
            "?f@C@@G3AEXXZ",
            "?f@C@@H3AEXXZ",
            "?f@C@@O3AEXXZ",
            "?f@C@@W3AEXXZ",
            "?f@C@@EAEXXZ",
        ] {
            let (buf, name) = (0x5000u32, 0x5400u32);
            put(&mut c, name, m.as_bytes());
            let r = rtti::__unDName(&mut c, buf, name, 256, 0, 0, 0);
            let s = if r == 0 {
                "(null)".to_string()
            } else {
                String::from_utf8_lossy(c.memory.read_cstr(r)).into_owned()
            };
            ms(&format!("undname {m}={s}"));
        }
    });
}

/// 0913: strtol with a base it doesn't take: Microsoft's 0 with *end the string and errno
/// untouched. strtol(NULL) faults in Microsoft's runtimes: Wine's EINVAL is kept.
#[test]
fn strtol_bad_base_and_null() {
    in_own_process(
        concat!(module_path!(), "::strtol_bad_base_and_null"),
        || {
            let mut c = ctx();
            let end = 0x5800u32;
            let case = |c: &mut Context, s: &str, base: i32| -> String {
                let p = put(c, A, s.as_bytes());
                c.memory.write::<u32>(end, 0x1234);
                set_errno0(c);
                let r = strtol(c, p, end, base);
                let e = errno(c);
                let at = c.memory.read::<u32>(end);
                let where_ = if at == 0x1234 {
                    "untouched"
                } else if at == p {
                    "start"
                } else {
                    "moved"
                };
                format!("strtol(\"{s}\", {base})={r} errno={e} end={where_}")
            };
            for (s, base) in [("12", 1), ("12", 37), ("12", -1), ("z", 36)] {
                ms(&case(&mut c, s, base));
            }
            c.memory.write::<u32>(end, 0x1234);
            set_errno0(&mut c);
            let r = strtol(&mut c, 0, end, 10);
            let e = errno(&mut c);
            let untouched = c.memory.read::<u32>(end) == 0x1234;
            wine_in(
                WINE0,
                &format!(
                    "strtol(NULL)={r} errno={e} end={}",
                    if untouched { "untouched" } else { "set" }
                ),
            );
            // strtoul and _strtoi64 go through the same _strtoi64_l check in Wine (string.c):
            // its strtol(NULL) line holds for them too.
            for which in ["strtoul", "_strtoi64"] {
                c.memory.write::<u32>(end, 0x1234);
                set_errno0(&mut c);
                let r = if which == "strtoul" {
                    i64::from(strtoul(&mut c, 0, end, 10))
                } else {
                    _strtoi64(&mut c, 0, end, 10)
                };
                let e = errno(&mut c);
                let untouched = c.memory.read::<u32>(end) == 0x1234;
                wine_in(
                    WINE0,
                    &format!(
                        "strtol(NULL)={r} errno={e} end={}",
                        if untouched { "untouched" } else { "set" }
                    ),
                );
            }
        },
    );
}

/// 0920: _msize(NULL) faults in Microsoft's and Wine's runtimes (the probes stop there), so there
/// is no oracle value: what's checked is that Theseus doesn't read below address 0. The -1 is a
/// deliberate difference (Wine's _msize answer when HeapSize fails), logged by faked! as
/// "differs msvcrt: _msize(NULL)".
#[test]
fn msize_null() {
    in_own_process(concat!(module_path!(), "::msize_null"), || {
        let mut c = ctx();
        assert!(MS0_2.lines().any(|l| l == "_msize(NULL) next"));
        assert!(!MS0_2.lines().any(|l| l.starts_with("_msize(NULL)=")));
        assert_eq!(_msize(&mut c, 0), u32::MAX);
    });
}
