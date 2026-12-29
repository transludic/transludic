// SPDX-License-Identifier: Apache-2.0
//! NULL for a string argument (issue 3711): the call fails; address 0 is never read, which a
//! 64-bit program can't do. Each call finds a string at address 0 that would make it succeed.
//! Rows marked "recording" wait for probe null_strings.c: only their failure is asserted.
// provenance: wine-data dlls/kernel32/tests/environ.c 180-190, 299-316; file.c 1688-1691,
// 1881-1884, 1959-1966 (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

const BUF: u32 = 0x2_0000;

const PATH_NOT_FOUND: u32 = 3;
const INVALID_PARAMETER: u32 = 87;
const ENVVAR_NOT_FOUND: u32 = 203;

fn process(long_mode: bool) -> Context {
    const SIZE: usize = 4 << 20;
    #[cfg_attr(not(feature = "x64"), allow(unused_mut))]
    let mut ctx = context_with(SIZE);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(SIZE);
        assert!(m.reserve_at("null".into(), 0, 0x1000));
        assert!(m.reserve_at("block".into(), BUF, 0x1000));
    }
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = long_mode;
    }
    #[cfg(not(feature = "x64"))]
    let _ = long_mode;
    ctx
}

fn at_zero(ctx: &mut Context, bytes: &[u8]) {
    for (i, &b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(i as u32, b);
    }
}

/// The call's answer and the last error it left.
fn call<T>(ctx: &mut Context, f: impl FnOnce(&mut Context) -> T) -> (T, u32) {
    set_last_error(0xdead_beef);
    let answer = f(ctx);
    (answer, last_error())
}

fn environment(ctx: &mut Context) {
    env_set("NULLREAD", Some("x".into()));
    let (none, buf) = (Ptr::new(0), BUF);
    at_zero(ctx, b"NULLREAD\0");
    for (out, size) in [(0, 0), (buf, 16)] {
        let (n, e) = call(ctx, |c| {
            GetEnvironmentVariableA(c, none, Ptr::new(out), size)
        });
        assert_eq!(n, 0, "environ.c 180-188");
        assert!(e == INVALID_PARAMETER || e == ENVVAR_NOT_FOUND, "{e}");
    }
    let (ok, _) = call(ctx, |c| SetEnvironmentVariableA(c, none, Ptr::new(0)));
    assert!(!ok, "recording");

    let wide: Vec<u8> = "NULLREAD\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    at_zero(ctx, &wide);
    for (out, size) in [(0, 0), (buf, 16)] {
        let (n, e) = call(ctx, |c| {
            GetEnvironmentVariableW(c, Ptr::new(0), Ptr::new(out), size)
        });
        assert_eq!(n, 0, "environ.c 299-309");
        assert!(e == INVALID_PARAMETER || e == ENVVAR_NOT_FOUND, "{e}");
    }
    let (ok, e) = call(ctx, |c| SetEnvironmentVariableW(c, 0, 0));
    assert!(!ok, "environ.c 313");
    assert!(e == INVALID_PARAMETER || e == ENVVAR_NOT_FOUND, "{e}");
    assert_eq!(env_get("NULLREAD").as_deref(), Some("x"));
}

fn files(ctx: &mut Context) {
    // "." as an ANSI and as a wide string: the current directory, which is there.
    at_zero(ctx, b".\0\0\0");
    let open = || Ok(CreationDisposition::OPEN_EXISTING);

    let (ok, e) = call(ctx, |c| DeleteFileA(c, Ptr::new(0)));
    assert!(
        !ok && (e == INVALID_PARAMETER || e == PATH_NOT_FOUND),
        "file.c 1882: {e}"
    );
    let (ok, e) = call(ctx, |c| DeleteFileW(c, Ptr::new(0)));
    assert_eq!((ok, e), (false, PATH_NOT_FOUND), "file.c 1964");
    let (h, e) = call(ctx, |c| {
        let new = Ok(CreationDisposition::CREATE_NEW);
        CreateFileW(
            c,
            Ptr::new(0),
            0x8000_0000,
            0,
            Ptr::new(0),
            new,
            0x1000_0000,
            0,
        )
    });
    assert!(h.is_invalid(), "file.c 1690");
    assert_eq!(e, PATH_NOT_FOUND, "file.c 1690");

    // recording: every row below.
    let (h, _) = call(ctx, |c| {
        CreateFileA(
            c,
            Ptr::new(0),
            0x8000_0000,
            7,
            Ptr::new(0),
            open(),
            0x0200_0000,
            0,
        )
    });
    assert!(h.is_invalid());
    assert!(!call(ctx, |c| SetCurrentDirectoryA(c, Ptr::new(0))).0);
    assert!(!call(ctx, |c| SetCurrentDirectoryW(c, Ptr::new(0))).0);
    let (h, _) = call(ctx, |c| FindFirstFileA(c, Ptr::new(0), Ptr::new(BUF)));
    assert!(h.is_invalid());
    let (h, _) = call(ctx, |c| FindFirstFileW(c, Ptr::new(0), Ptr::new(BUF)));
    assert!(h.is_invalid());
    assert_eq!(
        call(ctx, |c| GetFileAttributesA(c, Ptr::new(0))).0,
        u32::MAX
    );
    assert_eq!(
        call(ctx, |c| GetFileAttributesW(c, Ptr::new(0))).0,
        u32::MAX
    );
    assert!(!call(ctx, |c| GetFileAttributesExA(c, Ptr::new(0), 0, BUF)).0);
    assert!(!call(ctx, |c| GetFileAttributesExW(c, Ptr::new(0), 0, BUF)).0);
    assert!(!call(ctx, |c| SetFileAttributesA(c, Ptr::new(0), 0x80)).0);
    assert!(!call(ctx, |c| SetFileAttributesW(c, Ptr::new(0), 0x80)).0);
    assert!(!call(ctx, |c| RemoveDirectoryA(c, Ptr::new(0))).0);
    assert!(!call(ctx, |c| RemoveDirectoryW(c, Ptr::new(0))).0);
    assert!(!call(ctx, |c| MoveFileA(c, Ptr::new(0), Ptr::new(0))).0);
    assert!(!call(ctx, |c| MoveFileW(c, Ptr::new(0), Ptr::new(0))).0);
    assert!(!call(ctx, |c| MoveFileExA(c, Ptr::new(0), Ptr::new(0), 0)).0);
    assert!(!call(ctx, |c| MoveFileExW(c, Ptr::new(0), Ptr::new(0), 0)).0);
}

fn every_row(long_mode: bool) {
    let mut ctx = process(long_mode);
    environment(&mut ctx);
    files(&mut ctx);
}

#[test]
fn a_32_bit_program() {
    in_own_process(concat!(module_path!(), "::a_32_bit_program"), || {
        every_row(false);
    });
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_program() {
    in_own_process(concat!(module_path!(), "::a_64_bit_program"), || {
        every_row(true);
    });
}
