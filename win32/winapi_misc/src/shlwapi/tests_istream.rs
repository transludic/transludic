// SPDX-License-Identifier: Apache-2.0
//! Unit tests for `SHCreateStreamOnFileA/W/Ex` and its file-backed COM `IStream`.

use std::sync::atomic::Ordering;

use super::*;
use crate::shlwapi_stream::{
    FileStream, S_FALSE, S_OK, STGM_CREATE, STGM_READ, STGM_READWRITE, VTABLE,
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

    // L1: without a vtable / "dynamic shlwapi_stream" registration, stream creation returns
    // REGDB_E_CLASSNOTREG cleanly BEFORE opening or truncating any existing file on disk.
    std::fs::write(dir.join("unreg_test.bin"), b"keep existing save").unwrap();
    crate::guest::write_bytes(&mut ctx.memory, path_a, b"unreg_test.bin\0");
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_a, STGM_READWRITE | STGM_CREATE, stm_out),
        crate::com::REGDB_E_CLASSNOTREG
    );
    assert_eq!(
        std::fs::read(dir.join("unreg_test.bin")).unwrap(),
        b"keep existing save",
        "SHCreateStreamOnFileA with STGM_CREATE must not truncate when layout lacks shlwapi_stream"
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

    // L38: Wine filestream_Stat sets type=0, fills times from GetFileInformationByHandle, and
    // sets clsid = IID_IStream (dlls/shcore/main.c filestream_Stat).
    assert_eq!(FileStream::Stat(&mut ctx, stm, stat, 1 /* NONAME */), S_OK);
    assert_eq!(ctx.memory.read::<u32>(stat + 4), 0);
    assert_eq!(ctx.memory.read::<u64>(stat + 8), 13);
    const IID_ISTREAM: [u8; 16] = [
        0x0c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x46,
    ];
    assert_eq!(ctx.memory.read::<[u8; 16]>(stat + 48), IID_ISTREAM);
    assert_ne!(ctx.memory.read::<u64>(stat + 16), 0, "mtime from file info");

    // SetSize truncates/resizes while preserving seek position.
    assert_eq!(FileStream::Seek(&mut ctx, stm, 5, 0, pos), S_OK);
    assert_eq!(FileStream::SetSize(&mut ctx, stm, 8), S_OK);
    assert_eq!(FileStream::Seek(&mut ctx, stm, 0, 1, pos), S_OK);
    assert_eq!(ctx.memory.read::<u64>(pos), 5);
    assert_eq!(FileStream::Stat(&mut ctx, stm, stat, 1), S_OK);
    assert_eq!(ctx.memory.read::<u64>(stat + 8), 8);

    // L39: CopyTo with NULL dest zeroes counts and returns S_OK even for cb > 0 (Wine shcore/main.c).
    crate::guest::write_bytes(&mut ctx.memory, cnt64_r, &0xdead_beefu64.to_le_bytes());
    crate::guest::write_bytes(&mut ctx.memory, cnt64_w, &0xdead_beefu64.to_le_bytes());
    assert_eq!(
        FileStream::CopyTo(&mut ctx, stm, 0, 8, cnt64_r, cnt64_w),
        S_OK
    );
    assert_eq!(ctx.memory.read::<u64>(cnt64_r), 0);
    assert_eq!(ctx.memory.read::<u64>(cnt64_w), 0);
    // L39: Seek failure returns HRESULT_FROM_WIN32(GetLastError()) (ERROR_NEGATIVE_SEEK = 131).
    assert_eq!(
        FileStream::Seek(&mut ctx, stm, (-10i64) as u64, 0, 0),
        0x8007_0083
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

    // L10: CopyTo stops immediately on a short write from the destination IStream and reports
    // true read and written counts (Wine: dlls/shcore/main.c filestream_CopyTo).
    let path_big = 0x20c0;
    crate::guest::write_bytes(&mut ctx.memory, path_big, b"big_src.bin\0");
    std::fs::write(dir.join("big_src.bin"), vec![b'A'; 2500]).unwrap();
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_big, STGM_READ, stm_out2),
        S_OK
    );
    let big_stm = ctx.memory.read::<u32>(stm_out2);
    static WRITE_CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    WRITE_CALLS.store(0, Ordering::Relaxed);
    let fake_vtbl = 0x2700u32;
    let fake_dst = 0x2780u32;
    ctx.memory.write::<u32>(fake_dst, fake_vtbl);
    ctx.memory
        .write::<u32>(fake_vtbl + 4 * 4, crate::test_util::CALLBACK_4);
    crate::test_util::ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, target, a| {
            assert_eq!(target, crate::test_util::CALLBACK_4);
            WRITE_CALLS.fetch_add(1, Ordering::Relaxed);
            let pcb_written = a[3];
            if pcb_written != 0 {
                ctx.memory.write::<u32>(pcb_written, 300);
            }
            ctx.cpu.regs.eax = S_OK;
        }));
    });
    assert_eq!(
        FileStream::CopyTo(&mut ctx, big_stm, fake_dst, 2500, cnt64_r, cnt64_w),
        S_OK
    );
    crate::test_util::ON_CALLBACK.with(|c| {
        *c.borrow_mut() = None;
    });
    assert_eq!(
        WRITE_CALLS.load(Ordering::Relaxed),
        1,
        "CopyTo must stop after the first short write"
    );
    assert_eq!(ctx.memory.read::<u64>(cnt64_r), 1024);
    assert_eq!(ctx.memory.read::<u64>(cnt64_w), 300);
    assert_eq!(FileStream::Release(&mut ctx, big_stm), 0);

    assert_eq!(FileStream::AddRef(&mut ctx, stm), 2);
    assert_eq!(FileStream::Release(&mut ctx, stm), 1);
    assert_eq!(FileStream::Release(&mut ctx, stm), 0);

    // L39: SetSize on STGM_READ returns S_OK without truncating (Wine shcore/main.c).
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_a, STGM_READ, stm_out),
        S_OK
    );
    let rstm = ctx.memory.read::<u32>(stm_out);
    assert_eq!(FileStream::SetSize(&mut ctx, rstm, 4), S_OK);
    // L39 & W13: Read with NULL or bad buffer returns S_FALSE without touching *pcbRead
    // (Wine: dlls/shcore/main.c filestream_Read).
    crate::guest::write_bytes(&mut ctx.memory, cnt, &0x5555_5555u32.to_le_bytes());
    assert_eq!(FileStream::Read(&mut ctx, rstm, 0, 4, cnt), S_FALSE);
    assert_eq!(ctx.memory.read::<u32>(cnt), 0x5555_5555);
    assert_eq!(
        FileStream::Read(&mut ctx, rstm, 0xffff_fff0, 4, cnt),
        S_FALSE
    );
    assert_eq!(ctx.memory.read::<u32>(cnt), 0x5555_5555);
    // L28: bad output pointers fail cleanly instead of returning S_OK.
    assert_eq!(
        FileStream::Read(&mut ctx, rstm, buf, 0, 0x100),
        0x8003_0009 /* STG_E_INVALIDPOINTER */
    );
    assert_eq!(
        FileStream::Seek(&mut ctx, rstm, 0, 0, 0x100),
        0x8003_0009 /* STG_E_INVALIDPOINTER */
    );
    assert_eq!(
        FileStream::Clone(&mut ctx, rstm, 0x100),
        0x8000_4003 /* E_POINTER */
    );
    assert_eq!(
        FileStream::QueryInterface(&mut ctx, rstm, 0x100, 0x100),
        0x8000_4003 /* E_POINTER */
    );
    assert_eq!(FileStream::Release(&mut ctx, rstm), 0);

    // W13: Write with NULL buffer returns HRESULT_FROM_WIN32(ERROR_NOACCESS) and leaves
    // *pcbWritten untouched (Wine: dlls/shcore/main.c filestream_Write).
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_a, STGM_READWRITE, stm_out),
        S_OK
    );
    let wstm = ctx.memory.read::<u32>(stm_out);
    crate::guest::write_bytes(&mut ctx.memory, cnt, &0x7777_7777u32.to_le_bytes());
    assert_eq!(
        FileStream::Write(&mut ctx, wstm, 0, 4, cnt),
        hresult_from_win32(crate::guest::ERROR_NOACCESS)
    );
    assert_eq!(ctx.memory.read::<u32>(cnt), 0x7777_7777);
    assert_eq!(
        FileStream::Write(&mut ctx, wstm, buf, 0, 0x100),
        0x8003_0009 /* STG_E_INVALIDPOINTER */
    );
    assert_eq!(FileStream::Release(&mut ctx, wstm), 0);

    // L28 & W9: bad output ppstm fails with E_POINTER BEFORE opening or truncating the file.
    std::fs::write(dir.join("bad_out.bin"), b"preserve me").unwrap();
    crate::guest::write_bytes(&mut ctx.memory, path_a, b"bad_out.bin\0");
    assert_eq!(
        SHCreateStreamOnFileA(&mut ctx, path_a, STGM_READWRITE | STGM_CREATE, 0x100),
        0x8000_4003 /* E_POINTER */
    );
    assert_eq!(
        std::fs::read(dir.join("bad_out.bin")).unwrap(),
        b"preserve me",
        "bad output pointer must fail before truncating an existing file"
    );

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

/// Two threads release a stream's two references, the second right after the first: each gets the
/// count that its own call left.
#[test]
fn stream_release_from_two_threads() {
    let test = concat!(module_path!(), "::stream_release_from_two_threads");
    crate::test_util::in_own_process(test, || {
        const PATH: u32 = 0x2000;
        const OUT: u32 = 0x2200;
        let dir = std::env::temp_dir().join(format!("shlwapi-release-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let mut ctx = crate::test_util::context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        VTABLE.store(0x5000, Ordering::Relaxed);
        crate::guest::write_bytes(&mut ctx.memory, PATH, b"release.bin\0");
        assert_eq!(
            SHCreateStreamOnFileA(&mut ctx, PATH, STGM_READWRITE | STGM_CREATE, OUT),
            S_OK
        );
        let stream = ctx.memory.read::<u32>(OUT);
        assert_eq!(FileStream::AddRef(&mut ctx, stream), 2);
        let mut other = crate::test_util::context();
        other.memory = ctx.memory.unsafe_clone();
        other.thread_id = 2;
        let (left, second_left) = std::sync::mpsc::channel();
        *FileStream::TEST_RELEASED.lock().unwrap() = Some(Box::new(move || {
            std::thread::spawn(move || left.send(FileStream::Release(&mut other, stream)).unwrap())
                .join()
                .unwrap();
        }));
        assert_eq!(FileStream::Release(&mut ctx, stream), 1);
        assert_eq!(second_left.recv().unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    });
}
