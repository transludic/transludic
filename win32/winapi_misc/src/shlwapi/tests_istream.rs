// SPDX-License-Identifier: Apache-2.0
//! Unit tests for `SHCreateStreamOnFileA/W/Ex` and its file-backed COM `IStream`.

use std::sync::atomic::Ordering;

use super::*;
use crate::shlwapi_stream::{
    FileStream, S_OK, STG_E_ACCESSDENIED, STG_E_INVALIDPOINTER, STGM_CREATE, STGM_READ,
    STGM_READWRITE, VTABLE,
};

#[test]
fn sh_create_stream_on_file_lifecycle() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::sh_create_stream_on_file_lifecycle"),
        run_istream_tests,
    );
}

fn run_istream_tests() {
    let dir = std::env::temp_dir().join(format!("shlwapi-istream-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();

    let mut ctx = crate::test_util::context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);

    let path_a = 0x2000;
    let path_a2 = 0x2080;
    let path_w = 0x2100;
    let stm_out = 0x2200;
    let stm_out2 = 0x2204;
    let buf = 0x2300;
    let cnt = 0x2400;
    let pos = 0x2410;
    let cnt64_r = 0x2420;
    let cnt64_w = 0x2428;
    let stat = 0x2500;

    // Without a vtable / "dynamic shlwapi_stream" registration, stream creation returns
    // REGDB_E_CLASSNOTREG cleanly instead of panicking.
    crate::guest::write_bytes(&mut ctx.memory, path_a, b"unreg_test.bin\0");
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_a, STGM_READWRITE | STGM_CREATE, stm_out),
        crate::com::REGDB_E_CLASSNOTREG
    );

    // Simulate a translated program's vtable (no manual register_export needed).
    VTABLE.store(0x5000, Ordering::Relaxed);

    // NULL path checks: A -> HRESULT_FROM_WIN32(ERROR_PATH_NOT_FOUND), W/Ex -> E_INVALIDARG.
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, 0, STGM_READ, stm_out),
        0x8007_0003
    );
    assert_eq!(
        SHCreateStreamOnFileW(&mut ctx, 0, STGM_READ, stm_out),
        E_INVALIDARG
    );
    assert_eq!(
        SHCreateStreamOnFileEx(&mut ctx, 0, STGM_READ, 0, false, 0, stm_out),
        E_INVALIDARG
    );

    // Blocker #5: bad guest pointers return error without panicking.
    assert_eq!(
        SHCreateStreamOnFileEx(&mut ctx, 0xffff_fff0, STGM_READ, 0, false, 0, stm_out),
        hresult_from_win32(crate::guest::ERROR_NOACCESS)
    );
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, 0xffff_fff0, STGM_READ, stm_out),
        hresult_from_win32(crate::guest::ERROR_NOACCESS)
    );

    // Unsupported flags on W/A -> E_INVALIDARG.
    crate::guest::write_bytes(&mut ctx.memory, path_a, b"stream_test.bin\0");
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_a, STGM_READ | STGM_TRANSACTED, stm_out),
        E_INVALIDARG
    );

    // Nonexistent file with STGM_READ -> HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND).
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_a, STGM_READ, stm_out),
        0x8007_0002
    );

    // Create + write + seek + read + SetSize + CopyTo + stat + release via SHCreateStreamOnFileA.
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_a, STGM_READWRITE | STGM_CREATE, stm_out),
        S_OK
    );
    let stm = ctx.memory.read::<u32>(stm_out);
    assert_ne!(stm, 0);

    crate::guest::write_bytes(&mut ctx.memory, buf, b"hello stream!");
    assert_eq!(FileStream::Write(&mut ctx, stm, buf, 13, cnt), S_OK);
    assert_eq!(ctx.memory.read::<u32>(cnt), 13);

    assert_eq!(FileStream::Seek(&mut ctx, stm, 0, 0, pos), S_OK);
    assert_eq!(ctx.memory.read::<u64>(pos), 0);

    crate::guest::write_bytes(&mut ctx.memory, buf, &[0u8; 16]);
    assert_eq!(FileStream::Read(&mut ctx, stm, buf, 13, cnt), S_OK);
    assert_eq!(ctx.memory.read::<u32>(cnt), 13);
    assert_eq!(&ctx.memory.read::<[u8; 13]>(buf), b"hello stream!");

    assert_eq!(FileStream::Stat(&mut ctx, stm, stat, 1 /* NONAME */), S_OK);
    assert_eq!(ctx.memory.read::<u32>(stat + 4), 2); // STGTY_STREAM
    assert_eq!(ctx.memory.read::<u64>(stat + 8), 13);

    // Blocker #5: SetSize truncates/resizes while preserving seek position.
    assert_eq!(FileStream::Seek(&mut ctx, stm, 5, 0, pos), S_OK);
    assert_eq!(FileStream::SetSize(&mut ctx, stm, 8), S_OK);
    assert_eq!(FileStream::Seek(&mut ctx, stm, 0, 1, pos), S_OK);
    assert_eq!(ctx.memory.read::<u64>(pos), 5);
    assert_eq!(FileStream::Stat(&mut ctx, stm, stat, 1), S_OK);
    assert_eq!(ctx.memory.read::<u64>(stat + 8), 8);

    // Blocker #4: CopyTo handles cb == 0 with NULL destination, rejects non-zero NULL, and copies.
    assert_eq!(
        FileStream::CopyTo(&mut ctx, stm, 0, 0, cnt64_r, cnt64_w),
        S_OK
    );
    assert_eq!(ctx.memory.read::<u64>(cnt64_r), 0);
    assert_eq!(ctx.memory.read::<u64>(cnt64_w), 0);
    assert_eq!(
        FileStream::CopyTo(&mut ctx, stm, 0, 8, cnt64_r, cnt64_w),
        STG_E_INVALIDPOINTER
    );
    assert_eq!(FileStream::Seek(&mut ctx, stm, 0, 20, 0), E_INVALIDARG);
    crate::guest::write_bytes(&mut ctx.memory, path_a2, b"stream_copy.bin\0");
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_a2, STGM_READWRITE | STGM_CREATE, stm_out2),
        S_OK
    );
    let stm2 = ctx.memory.read::<u32>(stm_out2);
    assert_eq!(FileStream::Seek(&mut ctx, stm, 0, 0, pos), S_OK);
    assert_eq!(
        FileStream::CopyTo(&mut ctx, stm, stm2, 100, cnt64_r, cnt64_w),
        S_OK
    );
    assert_eq!(ctx.memory.read::<u64>(cnt64_r), 8);
    assert_eq!(ctx.memory.read::<u64>(cnt64_w), 8);
    assert_eq!(FileStream::Seek(&mut ctx, stm2, 0, 0, pos), S_OK);
    crate::guest::write_bytes(&mut ctx.memory, buf, &[0u8; 16]);
    assert_eq!(FileStream::Read(&mut ctx, stm2, buf, 8, cnt), S_OK);
    assert_eq!(&ctx.memory.read::<[u8; 8]>(buf), b"hello st");
    assert_eq!(FileStream::Release(&mut ctx, stm2), 0);

    assert_eq!(FileStream::AddRef(&mut ctx, stm), 2);
    assert_eq!(FileStream::Release(&mut ctx, stm), 1);
    assert_eq!(FileStream::Release(&mut ctx, stm), 0);

    // Blocker #5: SetSize on STGM_READ stream must return STG_E_ACCESSDENIED.
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_a, STGM_READ, stm_out),
        S_OK
    );
    let rstm = ctx.memory.read::<u32>(stm_out);
    assert_eq!(FileStream::SetSize(&mut ctx, rstm, 4), STG_E_ACCESSDENIED);
    assert_eq!(FileStream::Release(&mut ctx, rstm), 0);

    // SHCreateStreamOnFileEx with fCreate=true on existing file -> ERROR_FILE_EXISTS (0x80070050).
    let w: Vec<u8> = "stream_test.bin\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, path_w, &w);
    assert_eq!(
        SHCreateStreamOnFileEx(&mut ctx, path_w, STGM_READWRITE, 0, true, 0, stm_out),
        0x8007_0050
    );

    let _ = std::fs::remove_dir_all(&dir);
}
