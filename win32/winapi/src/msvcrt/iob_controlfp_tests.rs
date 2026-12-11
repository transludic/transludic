//! fopen after fclose(stdout) takes stdout's _iob entry (deusex-web issue 1316), and _controlfp
//! keeps only the FPU's bits (issue 1317): the cases of deusex-web's
//! tools/wineprobe/msvcrt_iob_controlfp.c. Expected values are Microsoft's (source native-ms):
//! probes/msvcrt_iob_controlfp.native.txt (msvcrt.dll 6.00.8797) and *.msvcr71.native.txt
//! (msvcr71.dll 7.10.3052.4), both run under Wine 12. Wine agrees on the _iob lines; on
//! _controlfp it returns the kept word (Microsoft: the word asked for) and its msvcrt.dll keeps
//! _MCW_DN (Microsoft's don't); Microsoft's answers are asserted. 64-bit code has no Microsoft
//! runtime to probe: Wine's x86_64 _setfp_sse (dlls/msvcrt/math.c) gives the expected values.

use super::tests::{A, B, ctx, put, wine_in};
use super::*;
use crate::test_util::in_own_process;

const MS0: &str = include_str!("probes/msvcrt_iob_controlfp.native.txt");
const MS71: &str = include_str!("probes/msvcrt_iob_controlfp.msvcr71.native.txt");

/// Both Microsoft runtimes printed `line`.
#[track_caller]
fn ms(line: &str) {
    wine_in(MS0, line);
    wine_in(MS71, line);
}

/// The probe's cfp(): set, read back, restore.
fn cfp(c: &mut runtime::Context, name: &str, new: u32, mask: u32) -> String {
    let old = _controlfp(c, 0, 0);
    let r = _controlfp(c, new, mask);
    let now = _controlfp(c, 0, 0);
    _controlfp(c, old, u32::MAX);
    format!("_controlfp({name} {new:x}, {mask:x})={r:x} then={now:x} (initial {old:x})")
}

/// 1317: the word asked for comes back; only x87 bits stay.
#[test]
fn controlfp_keeps_fpu_bits() {
    in_own_process(
        concat!(module_path!(), "::controlfp_keeps_fpu_bits"),
        || {
            let mut c = ctx();
            for (name, new, mask) in [
                ("all", u32::MAX, u32::MAX),
                ("undefined", 0xfff0e0e0, 0xfff0e0e0),
                ("dn", 0x100_0000, 0x300_0000),
                ("pc24", 0x20000, 0x30000),
                ("ic", 0x40000, 0x40000),
                ("rc", 0x300, 0x300),
                ("em", 0, 0x8001f),
                ("bit 0x40", 0x40, 0x40),
                ("bit 0x1000", 0x1000, 0x1000),
                ("bit 0x2000", 0x2000, 0x2000),
                ("bit 0x80000", 0, 0x80000),
                ("bit 0x100000", 0x10_0000, 0x10_0000),
                ("bit 0x80000000", 0x8000_0000, 0x8000_0000),
            ] {
                let line = cfp(&mut c, name, new, mask);
                ms(&line);
            }
        },
    );
}

/// 1317 in 64-bit code (Wine x86_64 _setfp_sse): only _MCW_EM, _MCW_RC and _MCW_DN change, and
/// the kept word is returned.
#[cfg(feature = "x64")]
#[test]
fn controlfp_x64_keeps_sse_bits() {
    in_own_process(
        concat!(module_path!(), "::controlfp_x64_keeps_sse_bits"),
        || {
            let mut c = ctx();
            c.cpu.long_mode = true;
            assert_eq!(_controlfp(&mut c, 0, 0), 0x8001f);
            assert_eq!(_controlfp(&mut c, 0x20000, 0x30000), 0x8001f, "no _MCW_PC");
            assert_eq!(_controlfp(&mut c, 0x40000, 0x40000), 0x8001f, "no _MCW_IC");
            assert_eq!(_controlfp(&mut c, 0x8000_0000, 0x8000_0000), 0x8001f);
            assert_eq!(_controlfp(&mut c, 0x100_0000, 0x300_0000), 0x108001f);
            assert_eq!(_controlfp(&mut c, 0x300, 0x300), 0x108031f);
            assert_eq!(_controlfp(&mut c, 0, u32::MAX), 0x80000);
            assert_eq!(_controlfp(&mut c, 0, 0), 0x80000);
        },
    );
}

/// sizeof(FILE) in 32-bit code.
const FILE_SIZE: u32 = 32;

fn iob_index(c: &mut runtime::Context, f: u32) -> i32 {
    if f == 0 {
        return -1;
    }
    let base = __iob_func(c);
    ((f - base) / FILE_SIZE) as i32
}

/// 1316: fclose(stdout), then fopen gets _iob[1] and descriptor 1.
#[test]
fn fopen_after_fclose_stdout_is_stdout() {
    in_own_process(
        concat!(module_path!(), "::fopen_after_fclose_stdout_is_stdout"),
        || {
            let dir = std::env::temp_dir().join(format!("crtcov-iob-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            let mut c = ctx();
            let base = __iob_func(&mut c);
            let stdout = base + FILE_SIZE;
            // The probe keeps stdout's descriptor in a _dup (descriptor 3); winapi has no _dup, so
            // a file opened on descriptor 3 stands in for it.
            let stand_in = put(&mut c, A, b"stand_in.txt");
            let o_create_wronly = 0x100 | 1;
            assert_eq!(_open(&mut c, stand_in, o_create_wronly, 0x180), 3);
            assert_eq!(fclose(&mut c, stdout), 0);
            let mode = put(&mut c, B, b"w");
            let path = put(&mut c, A, b"iob_reuse_1.txt");
            let f = fopen(&mut c, path, mode);
            let fd = if f != 0 { _fileno(&mut c, f) } else { -2 };
            let line = format!(
                "after fclose(stdout): fopen iob={} fileno={fd} is_stdout={}",
                iob_index(&mut c, f),
                i32::from(f == stdout)
            );
            ms(&line);
            let path = put(&mut c, A, b"iob_reuse_2.txt");
            let g = fopen(&mut c, path, mode);
            let fd = if g != 0 { _fileno(&mut c, g) } else { -2 };
            ms(&format!(
                "second fopen iob={} fileno={fd}",
                iob_index(&mut c, g)
            ));
            fclose(&mut c, g);
            let stand_in = put(&mut c, A, b"stand_in.txt");
            let d = _open(&mut c, stand_in, 1, 0);
            let h = _fdopen(&mut c, d, mode);
            let fd = if h != 0 { _fileno(&mut c, h) } else { -2 };
            ms(&format!("_fdopen iob={} fileno={fd}", iob_index(&mut c, h)));
        },
    );
}
