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

const MUI_QUERY_CHECKSUM: u32 = 2;

/// The FILEMUIINFO at INFO after a call: (dwSize, dwVersion, dwFileType), whether its other
/// 68 bytes are zero, and the byte past it (sizeof(FILEMUIINFO) is 80).
fn info_out(ctx: &runtime::Context) -> (u32, u32, u32, bool, u8) {
    let zero = (12..80).all(|i| ctx.memory.read::<u8>(INFO + i) == 0);
    (
        ctx.memory.read::<u32>(INFO),
        ctx.memory.read::<u32>(INFO + 4),
        ctx.memory.read::<u32>(INFO + 8),
        zero,
        ctx.memory.read::<u8>(INFO + 80),
    )
}

fn fill_info(ctx: &mut runtime::Context) {
    for i in 0..256 {
        ctx.memory.write::<u8>(INFO + i, 0xfe);
    }
    set_info(ctx, 96, 1);
}

/// A DLL file without a MUI resource, by the oracle's "self" lines (the test exe: a file with
/// code and an entry point): "self size query: r=1 size=80"; "self flags 0: r=1 size=96",
/// "dwSize=96 dwVersion=1 dwFileType=1 cksum0=0 lastbuf=0 past=254"; "self
/// MUI_QUERY_CHECKSUM: r=1 size=96", "dwFileType=0". The file is looked at as data
/// (LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE, dlls/kernelbase/locale.c): its
/// code never runs and no module stays loaded (GetModuleHandle of it is NULL after).
fn success_path(entry: u32) {
    let mut image = super::tests_load_file::dll_image();
    // AddressOfEntryPoint (optional header + 16)
    super::tests_load_file::set32(&mut image, 0x40 + 24 + 16, entry);
    let (mut ctx, dir) = super::tests_load_file::setup("winapi-k32mui", image);
    let ctx = &mut ctx;
    put_w(ctx, PATH, "1\\winetestdll.dll");

    let (r, err, size) = call(ctx, PATH, 0, 0);
    assert!(r, "size query failed, err {err}");
    assert_eq!(size, 80);

    fill_info(ctx);
    let (r, err, size) = call(ctx, PATH, INFO, 96);
    assert!(r, "flags 0 failed, err {err}");
    assert_eq!(size, 96);
    assert_eq!(info_out(ctx), (96, 1, 1, true, 0xfe));

    fill_info(ctx);
    ctx.memory.write::<u32>(SIZE, 96);
    assert!(GetFileMUIInfo(
        ctx,
        MUI_QUERY_CHECKSUM,
        Ptr::new(PATH),
        INFO,
        SIZE
    ));
    assert_eq!(ctx.memory.read::<u32>(SIZE), 96);
    assert_eq!(info_out(ctx).2, 0);

    assert_eq!(GetModuleHandleW(ctx, Ptr::new(PATH)), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn get_file_mui_info_of_a_dll_file_without_mui() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_file_mui_info_of_a_dll_file_without_mui"
        ),
        || success_path(0),
    );
}

/// The same for a DLL file with code (an entry point, as the oracle's exe has): read as data,
/// not refused as LoadLibrary refuses it (tests_load_file dll_file_with_code_is_refused).
#[test]
fn get_file_mui_info_of_a_dll_file_with_code_runs_none() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_file_mui_info_of_a_dll_file_with_code_runs_none"
        ),
        || success_path(0x1000),
    );
}
