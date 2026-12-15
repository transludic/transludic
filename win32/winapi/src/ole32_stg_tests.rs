//! IStream and ILockBytes on an HGLOBAL, and ReadClassStm/WriteClassStm, with expected values
//! ported from Wine's dlls/ole32/tests/hglobalstream.c (test_streamonhglobal, test_copyto,
//! test_freed_hglobal) and dlls/ole32/tests/storage32.c (test_hglobal_storage_stat's
//! ILockBytes, test_readclassstm-style checks in test_writeclassstg).

use super::*;
use crate::ole32;
use crate::test_util::{context_with, in_own_process};

const OUT: u32 = 0x1000; // out pointers
const BUF: u32 = 0x1800; // data buffers
const STAT: u32 = 0x1c00; // a STATSTG
const IIDS: u32 = 0x1f00; // GUIDs

fn setup() -> Context {
    let mut ctx = context_with(0x40000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20000, 0x10000);
    // A vtable address stands for the registered methods (a translated program's).
    unsafe {
        *std::ptr::addr_of_mut!(IStream::VTABLE) = 0x5000;
        *std::ptr::addr_of_mut!(ILockBytes::VTABLE) = 0x5100;
    }
    ctx.memory.write::<u32>(OUT, 0);
    ctx
}

fn new_stream(ctx: &mut Context, h: u32, delete: bool) -> u32 {
    assert_eq!(ole32::CreateStreamOnHGlobal(ctx, h, delete, OUT), 0);
    ctx.memory.read::<u32>(OUT)
}

fn pos(ctx: &mut Context, s: u32) -> u64 {
    ctx.memory.write::<u64>(OUT + 8, 0xcafe_cafe_cafe_cafe);
    assert_eq!(IStream::Seek(ctx, s, 0, 0, 1, OUT + 8), 0);
    ctx.memory.read::<u64>(OUT + 8)
}

#[test]
fn stream_on_hglobal_read_write_seek() {
    in_own_process(
        concat!(module_path!(), "::stream_on_hglobal_read_write_seek"),
        || {
            let mut ctx = setup();
            let data = b"Test String\0";
            crate::guest::write_bytes(&mut ctx.memory, BUF, data);
            let n = data.len() as u32;
            // Wine: hglobalstream.c test_streamonhglobal.
            assert_eq!(
                ole32::CreateStreamOnHGlobal(&mut ctx, 0, true, 0),
                E_INVALIDARG
            );
            let s = new_stream(&mut ctx, 0, true);
            assert_eq!(IStream::SetSize(&mut ctx, s, n, 0), 0);
            assert_eq!(IStream::Write(&mut ctx, s, BUF, n, 0), 0);
            // Past the end: S_OK, nothing read.
            assert_eq!(IStream::Seek(&mut ctx, s, n + 16, 0, 0, 0), 0);
            ctx.memory.write::<u32>(OUT + 4, 99);
            assert_eq!(IStream::Read(&mut ctx, s, BUF + 0x100, 128, OUT + 4), 0);
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0);
            assert_eq!(pos(&mut ctx, s), (n + 16) as u64);
            assert_eq!(IStream::Seek(&mut ctx, s, 0, 0, 0, 0), 0);
            assert_eq!(IStream::Read(&mut ctx, s, BUF + 0x100, 128, OUT + 4), 0);
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), n);
            assert_eq!(
                crate::guest::bytes(&ctx.memory, BUF + 0x100, 12).unwrap(),
                data
            );
            // SetSize uses the low part only: size 0, position kept.
            assert_eq!(IStream::SetSize(&mut ctx, s, 0, 0xffff_ffff), 0);
            assert_eq!(pos(&mut ctx, s), n as u64);
            // An unknown origin: STG_E_SEEKERROR, position unchanged and written.
            ctx.memory.write::<u64>(OUT + 8, 0xcafe_cafe_cafe_cafe);
            assert_eq!(
                IStream::Seek(&mut ctx, s, 123, 0, 3, OUT + 8),
                STG_E_SEEKERROR
            );
            assert_eq!(ctx.memory.read::<u64>(OUT + 8), n as u64);
            // Backwards past the start: STG_E_SEEKERROR, unchanged.
            assert_eq!(IStream::Seek(&mut ctx, s, 0, 0, 0, 0), 0);
            assert_eq!(
                IStream::Seek(&mut ctx, s, 0xffff_ffff, 0xffff_ffff, 1, OUT + 8),
                STG_E_SEEKERROR
            );
            assert_eq!(ctx.memory.read::<u64>(OUT + 8), 0);
            // Forward from the start then back within it.
            assert_eq!(IStream::Seek(&mut ctx, s, 7, 0, 0, 0), 0);
            assert_eq!(
                IStream::Seek(&mut ctx, s, (-3i32) as u32, 0xffff_ffff, 1, OUT + 8),
                0
            );
            assert_eq!(ctx.memory.read::<u64>(OUT + 8), 4);
            // Stat: STGTY_STREAM, size 0 after the SetSize.
            crate::guest::write_bytes(&mut ctx.memory, STAT, &[0xaa; 72]);
            assert_eq!(IStream::Stat(&mut ctx, s, STAT, 1), 0);
            assert_eq!(ctx.memory.read::<u32>(STAT + 4), 2);
            assert_eq!(ctx.memory.read::<u64>(STAT + 8), 0);
            assert_eq!(ctx.memory.read::<u32>(STAT), 0);
            // Write grows; a zero-byte write is S_OK with 0 written.
            assert_eq!(IStream::Write(&mut ctx, s, BUF, 5, OUT + 4), 0);
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), 5);
            assert_eq!(IStream::Stat(&mut ctx, s, STAT, 1), 0);
            assert_eq!(ctx.memory.read::<u64>(STAT + 8), 9); // at position 4 of an empty stream
            assert_eq!(IStream::Write(&mut ctx, s, BUF, 0, OUT + 4), 0);
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0);
            // Region locks: STG_E_INVALIDFUNCTION; unlock S_OK.
            assert_eq!(
                IStream::LockRegion(&mut ctx, s, 0, 0, 1, 0, 1),
                STG_E_INVALIDFUNCTION
            );
            assert_eq!(IStream::UnlockRegion(&mut ctx, s, 0, 0, 1, 0, 1), 0);
            assert_eq!(IStream::Commit(&mut ctx, s, 0), 0);
            assert_eq!(IStream::Revert(&mut ctx, s), 0);
            assert_eq!(IStream::Release(&mut ctx, s), 0);
        },
    );
}

#[test]
fn stream_query_interface_clone_and_hglobal() {
    in_own_process(
        concat!(module_path!(), "::stream_query_interface_clone_and_hglobal"),
        || {
            let mut ctx = setup();
            let h = crate::kernel32::GlobalAlloc(&mut ctx, crate::kernel32::GMEM::MOVEABLE, 8);
            let p = crate::kernel32::GlobalLock(&mut ctx, h);
            crate::guest::write_bytes(&mut ctx.memory, p, b"abcdefgh");
            crate::kernel32::GlobalUnlock(&mut ctx, h);
            let s = new_stream(&mut ctx, h, false);
            // The size is the HGLOBAL's.
            assert_eq!(IStream::Stat(&mut ctx, s, STAT, 1), 0);
            assert_eq!(ctx.memory.read::<u64>(STAT + 8), 8);
            // QueryInterface: IUnknown, ISequentialStream, IStream; others E_NOINTERFACE, *ppv NULL.
            let seq = [
                0x30, 0x3a, 0x73, 0x0c, 0x1c, 0x2a, 0xce, 0x11, 0xad, 0xe5, 0, 0xaa, 0, 0x44, 0x77,
                0x3d,
            ];
            crate::guest::write_bytes(&mut ctx.memory, IIDS, &seq);
            assert_eq!(IStream::QueryInterface(&mut ctx, s, IIDS, OUT + 4), 0);
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), s);
            assert_eq!(IStream::Release(&mut ctx, s), 1);
            crate::guest::write_bytes(&mut ctx.memory, IIDS, &IID_ILOCKBYTES);
            assert_eq!(
                IStream::QueryInterface(&mut ctx, s, IIDS, OUT + 4),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0);
            assert_eq!(IStream::QueryInterface(&mut ctx, s, IIDS, 0), E_INVALIDARG);
            // GetHGlobalFromStream: the HGLOBAL; NULL arguments E_INVALIDARG.
            assert_eq!(ole32::GetHGlobalFromStream(&mut ctx, s, OUT + 4), 0);
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), h);
            assert_eq!(
                ole32::GetHGlobalFromStream(&mut ctx, 0, OUT + 4),
                E_INVALIDARG
            );
            assert_eq!(ole32::GetHGlobalFromStream(&mut ctx, s, 0), E_INVALIDARG);
            // Clone: same data and position, its own position afterwards.
            assert_eq!(IStream::Seek(&mut ctx, s, 3, 0, 0, 0), 0);
            assert_eq!(IStream::Clone(&mut ctx, s, OUT + 4), 0);
            let c = ctx.memory.read::<u32>(OUT + 4);
            assert_ne!(c, s);
            assert_eq!(pos(&mut ctx, c), 3);
            assert_eq!(IStream::Read(&mut ctx, c, BUF, 2, OUT + 8), 0);
            assert_eq!(crate::guest::bytes(&ctx.memory, BUF, 2).unwrap(), b"de");
            assert_eq!(pos(&mut ctx, s), 3);
            // Writing through the clone is seen by the original (one HGLOBAL).
            crate::guest::write_bytes(&mut ctx.memory, BUF, b"XY");
            assert_eq!(IStream::Write(&mut ctx, c, BUF, 2, 0), 0);
            assert_eq!(IStream::Seek(&mut ctx, s, 5, 0, 0, 0), 0);
            assert_eq!(IStream::Read(&mut ctx, s, BUF + 8, 2, 0), 0);
            assert_eq!(crate::guest::bytes(&ctx.memory, BUF + 8, 2).unwrap(), b"XY");
            // CopyTo into a new stream: the rest from the position; NULL destination STG_E_INVALIDPOINTER.
            let d = new_stream(&mut ctx, 0, true);
            assert_eq!(IStream::Seek(&mut ctx, s, 2, 0, 0, 0), 0);
            assert_eq!(
                IStream::CopyTo(&mut ctx, s, 0, 100, 0, 0, 0),
                STG_E_INVALIDPOINTER
            );
            assert_eq!(
                IStream::CopyTo(&mut ctx, s, d, 100, 0, OUT + 8, OUT + 16),
                0
            );
            assert_eq!(ctx.memory.read::<u64>(OUT + 8), 6);
            assert_eq!(ctx.memory.read::<u64>(OUT + 16), 6);
            assert_eq!(IStream::Stat(&mut ctx, d, STAT, 1), 0);
            assert_eq!(ctx.memory.read::<u64>(STAT + 8), 6);
            assert_eq!(IStream::Release(&mut ctx, c), 0);
            assert_eq!(IStream::Release(&mut ctx, s), 0);
            // Not deleted on release: the HGLOBAL is still the caller's.
            assert_eq!(crate::kernel32::GlobalSize(&mut ctx, h), 8);
            assert_eq!(IStream::Release(&mut ctx, d), 0);
        },
    );
}

#[test]
fn class_stm_round_trip() {
    in_own_process(concat!(module_path!(), "::class_stm_round_trip"), || {
        let mut ctx = setup();
        let clsid: [u8; 16] = core::array::from_fn(|i| i as u8 + 1);
        crate::guest::write_bytes(&mut ctx.memory, IIDS, &clsid);
        let s = new_stream(&mut ctx, 0, true);
        // Wine: coml2/storage32.c WriteClassStm/ReadClassStm (NULL arguments E_INVALIDARG).
        assert_eq!(ole32::WriteClassStm(&mut ctx, 0, IIDS), E_INVALIDARG);
        assert_eq!(ole32::WriteClassStm(&mut ctx, s, 0), E_INVALIDARG);
        assert_eq!(ole32::WriteClassStm(&mut ctx, s, IIDS), 0);
        assert_eq!(ole32::ReadClassStm(&mut ctx, s, 0), E_INVALIDARG);
        // At the end: a short read, STG_E_READFAULT, the CLSID cleared.
        crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xee; 16]);
        assert_eq!(ole32::ReadClassStm(&mut ctx, s, BUF), STG_E_READFAULT);
        assert_eq!(crate::guest::bytes(&ctx.memory, BUF, 16).unwrap(), &[0; 16]);
        assert_eq!(IStream::Seek(&mut ctx, s, 0, 0, 0, 0), 0);
        assert_eq!(ole32::ReadClassStm(&mut ctx, s, BUF), 0);
        assert_eq!(crate::guest::bytes(&ctx.memory, BUF, 16).unwrap(), &clsid);
        assert_eq!(IStream::Release(&mut ctx, s), 0);
    });
}

#[test]
fn lockbytes_on_hglobal() {
    in_own_process(concat!(module_path!(), "::lockbytes_on_hglobal"), || {
        let mut ctx = setup();
        assert_eq!(ole32::CreateILockBytesOnHGlobal(&mut ctx, 0, true, OUT), 0);
        let lb = ctx.memory.read::<u32>(OUT);
        assert_ne!(lb, 0);
        // Wine: memlockbytes.c Stat: STGTY_LOCKBYTES, empty.
        crate::guest::write_bytes(&mut ctx.memory, STAT, &[0xaa; 72]);
        assert_eq!(ILockBytes::Stat(&mut ctx, lb, STAT, 1), 0);
        assert_eq!(ctx.memory.read::<u32>(STAT + 4), 3);
        assert_eq!(ctx.memory.read::<u64>(STAT + 8), 0);
        // WriteAt past the end grows it (the gap is part of the size).
        crate::guest::write_bytes(&mut ctx.memory, BUF, b"0123456789");
        assert_eq!(ILockBytes::WriteAt(&mut ctx, lb, 4, 0, BUF, 10, OUT + 4), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT + 4), 10);
        assert_eq!(ILockBytes::Stat(&mut ctx, lb, STAT, 1), 0);
        assert_eq!(ctx.memory.read::<u64>(STAT + 8), 14);
        // ReadAt: whole S_OK; short STG_E_READFAULT with the count; past the end E_FAIL.
        assert_eq!(
            ILockBytes::ReadAt(&mut ctx, lb, 4, 0, BUF + 0x40, 10, OUT + 4),
            0
        );
        assert_eq!(
            crate::guest::bytes(&ctx.memory, BUF + 0x40, 10).unwrap(),
            b"0123456789"
        );
        assert_eq!(
            ILockBytes::ReadAt(&mut ctx, lb, 10, 0, BUF + 0x40, 10, OUT + 4),
            STG_E_READFAULT
        );
        assert_eq!(ctx.memory.read::<u32>(OUT + 4), 4);
        assert_eq!(
            ILockBytes::ReadAt(&mut ctx, lb, 15, 0, BUF + 0x40, 1, OUT + 4),
            E_FAIL
        );
        // SetSize: a high part STG_E_INVALIDFUNCTION; shrink S_OK.
        assert_eq!(
            ILockBytes::SetSize(&mut ctx, lb, 0, 1),
            STG_E_INVALIDFUNCTION
        );
        assert_eq!(ILockBytes::SetSize(&mut ctx, lb, 6, 0), 0);
        assert_eq!(ILockBytes::Stat(&mut ctx, lb, STAT, 1), 0);
        assert_eq!(ctx.memory.read::<u64>(STAT + 8), 6);
        assert_eq!(
            ILockBytes::LockRegion(&mut ctx, lb, 0, 0, 1, 0, 1),
            STG_E_INVALIDFUNCTION
        );
        assert_eq!(
            ILockBytes::UnlockRegion(&mut ctx, lb, 0, 0, 1, 0, 1),
            STG_E_INVALIDFUNCTION
        );
        assert_eq!(ILockBytes::Flush(&mut ctx, lb), 0);
        // QueryInterface: ILockBytes yes, IStream no.
        crate::guest::write_bytes(&mut ctx.memory, IIDS, &IID_ILOCKBYTES);
        assert_eq!(ILockBytes::QueryInterface(&mut ctx, lb, IIDS, OUT + 4), 0);
        assert_eq!(ILockBytes::Release(&mut ctx, lb), 1);
        crate::guest::write_bytes(&mut ctx.memory, IIDS, &IID_ISTREAM);
        assert_eq!(
            ILockBytes::QueryInterface(&mut ctx, lb, IIDS, OUT + 4),
            E_NOINTERFACE
        );
        // GetHGlobalFromILockBytes: its HGLOBAL, of the current size.
        assert_eq!(ole32::GetHGlobalFromILockBytes(&mut ctx, lb, OUT + 4), 0);
        let h = ctx.memory.read::<u32>(OUT + 4);
        assert_eq!(crate::kernel32::GlobalSize(&mut ctx, h), 6);
        let p = crate::kernel32::GlobalLock(&mut ctx, h);
        assert_eq!(crate::guest::bytes(&ctx.memory, p + 4, 2).unwrap(), b"01");
        crate::kernel32::GlobalUnlock(&mut ctx, h);
        assert_eq!(
            ole32::GetHGlobalFromILockBytes(&mut ctx, lb, 0),
            E_INVALIDARG
        );
        assert_eq!(ILockBytes::Release(&mut ctx, lb), 0);
    });
}

#[test]
fn string_from_guid2() {
    in_own_process(concat!(module_path!(), "::string_from_guid2"), || {
        let mut ctx = setup();
        // Wine: dlls/ole32/tests/compobj.c test_StringFromGUID2 (CLSID_StdFont; cmax 38 too small).
        let font: [u8; 16] = [
            0x03, 0x52, 0xe3, 0x0b, 0x91, 0x8f, 0xce, 0x11, 0x9d, 0xe3, 0x00, 0xaa, 0x00, 0x4b,
            0xb8, 0x51,
        ];
        crate::guest::write_bytes(&mut ctx.memory, IIDS, &font);
        assert_eq!(ole32::StringFromGUID2(&mut ctx, IIDS, BUF, 50), 39);
        let w: Vec<u16> = (0..39)
            .map(|i| ctx.memory.read::<u16>(BUF + 2 * i))
            .collect();
        let want: Vec<u16> = "{0BE35203-8F91-11CE-9DE3-00AA004BB851}\0"
            .encode_utf16()
            .collect();
        assert_eq!(w, want);
        assert_eq!(ole32::StringFromGUID2(&mut ctx, IIDS, BUF, 38), 0);
    });
}

#[test]
fn refused_without_the_opt_in() {
    in_own_process(
        concat!(module_path!(), "::refused_without_the_opt_in"),
        || {
            let mut ctx = setup();
            // A program translated without "dynamic ole32_stg": no vtable, no method addresses. The
            // creating calls refuse (REGDB_E_CLASSNOTREG, counted by com::try_new_object), *out NULL;
            // Wine would make the object.
            unsafe {
                *std::ptr::addr_of_mut!(IStream::VTABLE) = 0;
                *std::ptr::addr_of_mut!(ILockBytes::VTABLE) = 0;
            }
            ctx.memory.write::<u32>(OUT, 0xdead);
            assert_eq!(
                ole32::CreateStreamOnHGlobal(&mut ctx, 0, true, OUT),
                0x8004_0154
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            ctx.memory.write::<u32>(OUT, 0xdead);
            assert_eq!(
                ole32::CreateILockBytesOnHGlobal(&mut ctx, 0, true, OUT),
                0x8004_0154
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            // Never silent: each refusal is counted as faked.
            let faked = crate::faked::snapshot_json();
            assert!(faked.contains("CreateStreamOnHGlobal: no"), "{faked}");
            assert!(faked.contains("CreateILockBytesOnHGlobal: no"), "{faked}");
        },
    );
}

#[test]
fn freed_hglobal() {
    in_own_process(concat!(module_path!(), "::freed_hglobal"), || {
        let mut ctx = setup();
        // Wine: hglobalstream.c test_freed_hglobal.
        let text = b"this is a test string\0";
        let n = text.len() as u32;
        let cap = n + 8; // sizeof(buffer)
        let h = crate::kernel32::GlobalAlloc(&mut ctx, crate::kernel32::GMEM::MOVEABLE, n);
        assert_ne!(h, 0);
        let p = crate::kernel32::GlobalLock(&mut ctx, h);
        crate::guest::write_bytes(&mut ctx.memory, p, text);
        crate::kernel32::GlobalUnlock(&mut ctx, h);
        let s = new_stream(&mut ctx, h, false);
        assert_eq!(IStream::Read(&mut ctx, s, BUF, cap, OUT + 4), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT + 4), n);
        assert_eq!(
            crate::guest::bytes(&ctx.memory, BUF, n as usize),
            Some(&text[..])
        );
        crate::kernel32::GlobalFree(&mut ctx, crate::Ptr::new(h));
        // Read: S_OK, nothing read, the buffer untouched.
        crate::guest::write_bytes(&mut ctx.memory, BUF, &[0; 32]);
        ctx.memory.write::<u32>(OUT + 4, u32::MAX);
        assert_eq!(IStream::Seek(&mut ctx, s, 0, 0, 0, 0), 0);
        assert_eq!(IStream::Read(&mut ctx, s, BUF, cap, OUT + 4), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0);
        assert_eq!(ctx.memory.read::<u8>(BUF), 0);
        // SetSize and a growing Write: E_OUTOFMEMORY, nothing written.
        assert_eq!(IStream::SetSize(&mut ctx, s, cap, 0), E_OUTOFMEMORY);
        assert_eq!(IStream::Seek(&mut ctx, s, n, 0, 0, 0), 0);
        ctx.memory.write::<u32>(OUT + 4, u32::MAX);
        assert_eq!(
            IStream::Write(&mut ctx, s, BUF, cap, OUT + 4),
            E_OUTOFMEMORY
        );
        assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0);
        IStream::Release(&mut ctx, s);
    });
}

#[test]
fn write_past_4gb_writes_nothing() {
    in_own_process(
        concat!(module_path!(), "::write_past_4gb_writes_nothing"),
        || {
            // Not a Wine expectation (Wine's 32-bit end wraps and copies below the block): an
            // end past 4 GB can't be grown to, so it fails as a failed grow, writing nothing.
            let mut ctx = setup();
            crate::guest::write_bytes(&mut ctx.memory, BUF, &[0x5a; 16]);
            // IStream: a position of 0xfffffffe (two forward seeks), then 16 bytes.
            let s = new_stream(&mut ctx, 0, true);
            assert_eq!(IStream::Write(&mut ctx, s, BUF, 4, 0), 0);
            assert_eq!(IStream::Seek(&mut ctx, s, 0x7fff_ffff, 0, 0, 0), 0);
            assert_eq!(IStream::Seek(&mut ctx, s, 0x7fff_ffff, 0, 1, 0), 0);
            assert_eq!(pos(&mut ctx, s), 0xffff_fffe);
            ctx.memory.write::<u32>(OUT + 4, u32::MAX);
            assert_eq!(IStream::Write(&mut ctx, s, BUF, 16, OUT + 4), E_OUTOFMEMORY);
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0);
            assert_eq!(pos(&mut ctx, s), 0xffff_fffe);
            assert_eq!(IStream::Stat(&mut ctx, s, STAT, 1), 0);
            assert_eq!(ctx.memory.read::<u64>(STAT + 8), 4);
            IStream::Release(&mut ctx, s);
            // ILockBytes: an offset of 0xfffffff8 and 16 bytes: STG_E_MEDIUMFULL, size unchanged.
            assert_eq!(ole32::CreateILockBytesOnHGlobal(&mut ctx, 0, true, OUT), 0);
            let lb = ctx.memory.read::<u32>(OUT);
            assert_eq!(ILockBytes::WriteAt(&mut ctx, lb, 0, 0, BUF, 4, 0), 0);
            ctx.memory.write::<u32>(OUT + 4, u32::MAX);
            assert_eq!(
                ILockBytes::WriteAt(&mut ctx, lb, 0xffff_fff8, 0, BUF, 16, OUT + 4),
                STG_E_MEDIUMFULL
            );
            assert_eq!(ILockBytes::Stat(&mut ctx, lb, STAT, 1), 0);
            assert_eq!(ctx.memory.read::<u64>(STAT + 8), 4);
        },
    );
}
