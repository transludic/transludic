//! GetFileMUIInfo's argument checks and a file that doesn't load. Expected values: deusex-web
//! tools/wine_oracle/mui_oracle.c, recorded under Wine 12.0-rc1 in mui_oracle.wine.txt, and
//! Wine's dlls/kernel32/tests/resource.c 686-690 (dwVersion 0). A topic module of its own, so
//! new tests don't append to the shared test files.

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{Ptr, kernel32};

const PATH: u32 = 0x2000;
const SIZE: u32 = 0x3000;
const INFO: u32 = 0x3100;

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr.wrapping_add(2 * i as u32), u);
    }
}

/// Calls GetFileMUIInfo(0, path, info, &size) with `size` in; (result, last error, size out).
fn call(ctx: &mut runtime::Context, path: u32, info: u32, size: u32) -> (bool, u32, u32) {
    ctx.memory.write::<u32>(SIZE, size);
    kernel32::set_last_error(0xdead_beef);
    let r = GetFileMUIInfo(ctx, 0, Ptr::new(path), info, SIZE);
    (r, kernel32::last_error(), ctx.memory.read::<u32>(SIZE))
}

fn set_info(ctx: &mut runtime::Context, dw_size: u32, version: u32) {
    ctx.memory.write::<u32>(INFO, dw_size);
    ctx.memory.write::<u32>(INFO + 4, version);
}

/// Oracle lines: "NULL path: r=0 err=87 size=0", "NULL size: r=0 err=87", "size 80 without
/// info: r=0 err=87 size=0", "size 79: r=0 err=87 size=0", "dwSize 88 size 96: r=0 err=87
/// size=0", "dwVersion 0: r=0 err=87 size=0", "missing absolute: r=0 err=2 size=0".
#[test]
fn get_file_mui_info_refuses_bad_arguments() {
    in_own_process(
        concat!(module_path!(), "::get_file_mui_info_refuses_bad_arguments"),
        body,
    );
}

fn body() {
    let mut ctx = context();
    kernel32::init_state(0, 0..0);
    let ctx = &mut ctx;
    put_w(ctx, PATH, "C:\\no\\such\\dir\\none.dll");

    assert_eq!(call(ctx, 0, 0, 77), (false, 87, 0));
    kernel32::set_last_error(0xdead_beef);
    assert!(!GetFileMUIInfo(ctx, 0, Ptr::new(PATH), 0, 0));
    assert_eq!(kernel32::last_error(), 87);
    assert_eq!(call(ctx, PATH, 0, 80), (false, 87, 0));
    set_info(ctx, 79, 1);
    assert_eq!(call(ctx, PATH, INFO, 79), (false, 87, 0));
    set_info(ctx, 88, 1);
    assert_eq!(call(ctx, PATH, INFO, 96), (false, 87, 0));
    set_info(ctx, 96, 0);
    assert_eq!(call(ctx, PATH, INFO, 96), (false, 87, 0));
    assert_eq!(call(ctx, PATH, 0, 0), (false, 2, 0));
}
