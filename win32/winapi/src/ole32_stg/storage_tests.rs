//! Structured storage tests, ported from Wine's dlls/ole32/tests/storage32.c (test_create_storage_modes,
//! test_storage_stream, test_open_storage, test_writeclassstg, test_hglobal_storage_creation,
//! test_streamenum, test_transact). Expected values are Wine's.

use super::*;
use crate::ole32;
use crate::ole32_stg::{ILockBytes, IStream};
use crate::test_util::{context_with, in_own_process};

const OUT: u32 = 0x1000; // out pointers
const OUT2: u32 = 0x1010;
const COUNT: u32 = 0x1020;
const POS: u32 = 0x1028;
const NAME: u32 = 0x1100; // the docfile's name
const SNAME: u32 = 0x1200; // an element's name
const SNAME2: u32 = 0x1280;
const BUF: u32 = 0x1800;
const STAT: u32 = 0x1c00; // STATSTGs
const IIDS: u32 = 0x1f00;

const RW_EX: u32 = STGM_SHARE_EXCLUSIVE | STGM_READWRITE;

fn setup(tag: &str) -> Context {
    let mut ctx = context_with(0x40000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20000, 0x18000);
    unsafe {
        *std::ptr::addr_of_mut!(IStream::VTABLE) = 0x5000;
        *std::ptr::addr_of_mut!(ILockBytes::VTABLE) = 0x5100;
        *std::ptr::addr_of_mut!(IStorage::VTABLE) = 0x5200;
        *std::ptr::addr_of_mut!(StgStream::VTABLE) = 0x5300;
        *std::ptr::addr_of_mut!(IEnumSTATSTG::VTABLE) = 0x5400;
    }
    let dir = std::env::temp_dir().join(format!("winapi-olestg-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    put_w(&mut ctx, NAME, "winetest.stg");
    put_w(&mut ctx, SNAME, "Contents");
    put_w(&mut ctx, SNAME2, "Second");
    ctx
}

fn put_w(ctx: &mut Context, addr: u32, s: &str) {
    let b: Vec<u8> = s
        .encode_utf16()
        .chain([0])
        .flat_map(|c| c.to_le_bytes())
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

fn rd(ctx: &Context, addr: u32) -> u32 {
    ctx.memory.read::<u32>(addr)
}

fn create(ctx: &mut Context, mode: u32) -> u32 {
    ctx.memory.write::<u32>(OUT, 0xdead);
    let hr = ole32::StgCreateDocfile(ctx, NAME, mode, 0, OUT);
    assert_eq!(hr, 0, "StgCreateDocfile({mode:#x})");
    rd(ctx, OUT)
}

fn open(ctx: &mut Context, mode: u32) -> Result<u32, u32> {
    ctx.memory.write::<u32>(OUT, 0xdead);
    match ole32::StgOpenStorage(ctx, NAME, 0, mode, 0, 0, OUT) {
        0 => Ok(rd(ctx, OUT)),
        hr => Err(hr),
    }
}

fn new_stream(ctx: &mut Context, stg: u32, name: u32) -> u32 {
    assert_eq!(IStorage::CreateStream(ctx, stg, name, RW_EX, 0, 0, OUT2), 0);
    rd(ctx, OUT2)
}

fn write(ctx: &mut Context, stm: u32, data: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, BUF, data);
    assert_eq!(StgStream::Write(ctx, stm, BUF, data.len() as u32, COUNT), 0);
    assert_eq!(rd(ctx, COUNT), data.len() as u32);
}

fn read_all(ctx: &mut Context, stm: u32) -> Vec<u8> {
    assert_eq!(StgStream::Seek(ctx, stm, 0, 0, 0, 0), 0);
    assert_eq!(StgStream::Read(ctx, stm, BUF, 0x200, COUNT), 0);
    let n = rd(ctx, COUNT) as usize;
    crate::guest::bytes(&ctx.memory, BUF, n).unwrap().to_vec()
}

#[test]
fn create_storage_modes() {
    in_own_process(concat!(module_path!(), "::create_storage_modes"), || {
        let mut ctx = setup("modes");
        // Wine: storage32.c test_create_storage_modes.
        let bad = [
            (0, STGM_CREATE),
            (0, STGM_CREATE | STGM_READWRITE),
            (0, STGM_CREATE | STGM_SHARE_EXCLUSIVE),
            (0, STGM_CREATE | STGM_SHARE_DENY_WRITE | STGM_READWRITE),
            (0, STGM_SHARE_EXCLUSIVE | STGM_READ),
            (0, STGM_PRIORITY),
            (0, RW_EX | STGM_TRANSACTED | STGM_WRITE),
            (0, RW_EX | STGM_TRANSACTED | 8),
            (0, RW_EX | STGM_TRANSACTED | 0x80),
            (0, RW_EX | STGM_TRANSACTED | 0x800),
            (0, RW_EX | STGM_TRANSACTED | 0x8000),
            (0, RW_EX | STGM_TRANSACTED | 0x8_0000),
            (0, RW_EX | STGM_TRANSACTED | 0x80_0000),
            (0, STGM_SHARE_DENY_NONE | STGM_READWRITE),
            (0, STGM_SHARE_DENY_WRITE | STGM_WRITE),
        ];
        for (_, mode) in bad {
            ctx.memory.write::<u32>(OUT, 0xdead);
            assert_eq!(
                ole32::StgCreateDocfile(&mut ctx, NAME, mode, 0, OUT),
                STG_E_INVALIDFLAG,
                "mode {mode:#x}"
            );
            assert_eq!(rd(&ctx, OUT), 0);
        }
        assert_eq!(
            ole32::StgCreateDocfile(&mut ctx, 0, 0, 0, OUT),
            STG_E_INVALIDFLAG
        );
        assert_eq!(
            ole32::StgCreateDocfile(&mut ctx, NAME, STGM_CREATE | RW_EX, 0, 0),
            STG_E_INVALIDPOINTER
        );
        assert_eq!(
            ole32::StgCreateDocfile(&mut ctx, NAME, STGM_CREATE | RW_EX, 1, OUT),
            STG_E_INVALIDPARAMETER
        );
        let stg = create(&mut ctx, RW_EX);
        assert_eq!(IStorage::Release(&mut ctx, stg), 0);
        // FAILIFTHERE is the default.
        assert_eq!(
            ole32::StgCreateDocfile(&mut ctx, NAME, RW_EX | STGM_TRANSACTED, 0, OUT),
            STG_E_FILEALREADYEXISTS
        );
        // The new docfile was written at once: a storage file.
        assert_eq!(ole32::StgIsStorageFile(&mut ctx, NAME), 0);
        let stg = create(&mut ctx, STGM_CREATE | RW_EX | STGM_TRANSACTED);
        assert_eq!(IStorage::Release(&mut ctx, stg), 0);
        assert_eq!(ole32::StgIsStorageFile(&mut ctx, NAME), 0);
        put_w(&mut ctx, SNAME2, "nonexistent.stg");
        assert_eq!(
            ole32::StgIsStorageFile(&mut ctx, SNAME2),
            STG_E_FILENOTFOUND
        );
    });
}

#[test]
fn storage_stream() {
    in_own_process(concat!(module_path!(), "::storage_stream"), || {
        let mut ctx = setup("stream");
        // Wine: storage32.c test_storage_stream.
        let stg = create(&mut ctx, STGM_CREATE | RW_EX | STGM_TRANSACTED);
        let cs = |ctx: &mut Context, name: u32, mode: u32, r1: u32, r2: u32, out: u32| {
            IStorage::CreateStream(ctx, stg, name, mode, r1, r2, out)
        };
        assert_eq!(
            cs(&mut ctx, SNAME, RW_EX, 1, 0, OUT2),
            STG_E_INVALIDPARAMETER
        );
        assert_eq!(
            cs(&mut ctx, SNAME, RW_EX, 0, 1, OUT2),
            STG_E_INVALIDPARAMETER
        );
        assert_eq!(cs(&mut ctx, SNAME, RW_EX, 0, 0, 0), STG_E_INVALIDPOINTER);
        assert_eq!(cs(&mut ctx, 0, RW_EX, 0, 0, OUT2), STG_E_INVALIDNAME);
        put_w(&mut ctx, BUF, "ThisIsAVeryLongStreamNameOfMoreThan31Chars");
        assert_eq!(cs(&mut ctx, BUF, RW_EX, 0, 0, OUT2), STG_E_INVALIDNAME);
        for mode in [
            STGM_READWRITE,
            STGM_READ,
            STGM_WRITE,
            STGM_SHARE_DENY_NONE | STGM_READWRITE,
            STGM_SHARE_DENY_NONE | STGM_READ,
        ] {
            assert_eq!(cs(&mut ctx, SNAME, mode, 0, 0, OUT2), STG_E_INVALIDFLAG);
        }
        let stm = new_stream(&mut ctx, stg, SNAME);
        // IPersist: E_NOINTERFACE.
        crate::guest::write_bytes(
            &mut ctx.memory,
            IIDS,
            &crate::ole32_stg::guid(0x0000_010c, 0, 0),
        );
        assert_eq!(
            StgStream::QueryInterface(&mut ctx, stm, IIDS, OUT),
            E_NOINTERFACE
        );
        assert_eq!(StgStream::Release(&mut ctx, stm), 0);
        assert_eq!(
            cs(&mut ctx, SNAME, RW_EX, 0, 0, OUT2),
            STG_E_FILEALREADYEXISTS
        );
        assert_eq!(IStorage::DestroyElement(&mut ctx, stg, SNAME), 0);
        let stm = new_stream(&mut ctx, stg, SNAME);
        assert_eq!(StgStream::Clone(&mut ctx, stm, OUT), 0);
        let stm2 = rd(&ctx, OUT);
        assert_eq!(
            StgStream::Write(&mut ctx, stm, 0, 0, 0),
            STG_E_INVALIDPOINTER
        );
        crate::guest::write_bytes(&mut ctx.memory, BUF, b"Hello\n");
        assert_eq!(StgStream::Write(&mut ctx, stm, BUF, 0, 0), 0);
        assert_eq!(StgStream::Write(&mut ctx, stm, BUF, 6, COUNT), 0);
        assert_eq!(rd(&ctx, COUNT), 6);
        assert_eq!(StgStream::Commit(&mut ctx, stm, 0), 0);
        // Three bytes from the end; then past it.
        assert_eq!(StgStream::Seek(&mut ctx, stm, 3, 0, 0, POS), 0);
        assert_eq!(ctx.memory.read::<u64>(POS), 3);
        assert_eq!(StgStream::Read(&mut ctx, stm, BUF, 0x100, COUNT), 0);
        assert_eq!(rd(&ctx, COUNT), 3);
        assert_eq!(StgStream::Read(&mut ctx, stm, BUF, 0x100, COUNT), 0);
        assert_eq!(rd(&ctx, COUNT), 0);
        assert_eq!(StgStream::Seek(&mut ctx, stm, 10, 0, 0, POS), 0);
        assert_eq!(StgStream::Read(&mut ctx, stm, BUF, 0x100, COUNT), 0);
        assert_eq!(rd(&ctx, COUNT), 0);
        assert_eq!(
            StgStream::Seek(&mut ctx, stm, 0, 0, 3, POS),
            STG_E_INVALIDFUNCTION
        );
        assert_eq!(StgStream::Seek(&mut ctx, stm, 0, 0, 0, 0), 0);
        assert_eq!(StgStream::SetSize(&mut ctx, stm, 3, 0), 0);
        assert_eq!(StgStream::Seek(&mut ctx, stm, 0, 0, 2, POS), 0);
        assert_eq!(ctx.memory.read::<u64>(POS), 3);
        // A stream open already can't be opened again.
        assert_eq!(
            IStorage::OpenStream(&mut ctx, stg, SNAME, 0, RW_EX, 0, OUT),
            STG_E_ACCESSDENIED
        );
        assert_eq!(StgStream::Release(&mut ctx, stm2), 0);
        assert_eq!(StgStream::Release(&mut ctx, stm), 0);
        assert_eq!(IStorage::Commit(&mut ctx, stg, 0), 0);
        assert_eq!(IStorage::Release(&mut ctx, stg), 0);

        // What was committed is in the file.
        let stg = open(&mut ctx, STGM_SHARE_EXCLUSIVE | STGM_READ).unwrap();
        assert_eq!(
            IStorage::OpenStream(
                &mut ctx,
                stg,
                SNAME,
                0,
                STGM_SHARE_EXCLUSIVE | STGM_READ,
                0,
                OUT
            ),
            0
        );
        let stm = rd(&ctx, OUT);
        assert_eq!(read_all(&mut ctx, stm), b"Hel");
        // Opened for reading: no writes.
        crate::guest::write_bytes(&mut ctx.memory, BUF, b"x");
        assert_eq!(
            StgStream::Write(&mut ctx, stm, BUF, 1, 0),
            STG_E_ACCESSDENIED
        );
        assert_eq!(StgStream::Stat(&mut ctx, stm, STAT, 1), 0);
        assert_eq!(rd(&ctx, STAT), 0); // STATFLAG_NONAME
        assert_eq!(rd(&ctx, STAT + 4), 2); // STGTY_STREAM
        assert_eq!(ctx.memory.read::<u64>(STAT + 8), 3);
        assert_eq!(StgStream::Release(&mut ctx, stm), 0);
        assert_eq!(
            IStorage::OpenStream(
                &mut ctx,
                stg,
                SNAME2,
                0,
                STGM_SHARE_EXCLUSIVE | STGM_READ,
                0,
                OUT
            ),
            STG_E_FILENOTFOUND
        );
        assert_eq!(IStorage::Release(&mut ctx, stg), 0);
    });
}

#[test]
fn open_storage() {
    in_own_process(concat!(module_path!(), "::open_storage"), || {
        let mut ctx = setup("open");
        // Wine: storage32.c test_open_storage. An empty file, then one of junk: not storages.
        std::fs::write("winetest.stg", b"").unwrap();
        let mode = STGM_SHARE_EXCLUSIVE | STGM_READWRITE;
        assert_eq!(open(&mut ctx, mode), Err(STG_E_FILEALREADYEXISTS));
        std::fs::write("winetest.stg", vec![b'j'; 600]).unwrap();
        assert_eq!(open(&mut ctx, mode), Err(STG_E_FILEALREADYEXISTS));
        assert_eq!(ole32::StgIsStorageFile(&mut ctx, NAME), S_FALSE);
        std::fs::remove_file("winetest.stg").unwrap();
        let stg = create(&mut ctx, RW_EX);
        assert_eq!(IStorage::Release(&mut ctx, stg), 0);
        let stg = open(&mut ctx, mode).unwrap();
        assert_eq!(IStorage::Release(&mut ctx, stg), 0);
        assert_eq!(open(&mut ctx, 0), Err(STG_E_INVALIDFLAG));
        assert_eq!(
            ole32::StgOpenStorage(&mut ctx, 0, 0, STGM_SHARE_EXCLUSIVE, 0, 0, OUT),
            STG_E_INVALIDNAME
        );
        let r = STGM_SHARE_EXCLUSIVE | STGM_READ;
        assert_eq!(
            ole32::StgOpenStorage(&mut ctx, NAME, 0, r, 0, 0, 0),
            STG_E_INVALIDPOINTER
        );
        assert_eq!(
            ole32::StgOpenStorage(&mut ctx, NAME, 0, r, 0, 1, OUT),
            STG_E_INVALIDPARAMETER
        );
        put_w(&mut ctx, SNAME2, "nonexistent");
        assert_eq!(
            ole32::StgOpenStorage(&mut ctx, SNAME2, 0, r, 0, 0, OUT),
            STG_E_FILENOTFOUND
        );
        for m in [
            STGM_CREATE | STGM_SHARE_EXCLUSIVE | STGM_READ,
            STGM_SHARE_DENY_NONE | STGM_READ,
            STGM_SHARE_DENY_READ | STGM_READ,
            STGM_SHARE_DENY_WRITE | STGM_READWRITE,
        ] {
            assert_eq!(open(&mut ctx, m), Err(STG_E_INVALIDFLAG), "mode {m:#x}");
        }
        for m in [
            STGM_SHARE_DENY_NONE | STGM_READ | STGM_TRANSACTED,
            STGM_SHARE_DENY_WRITE | STGM_READ,
            STGM_NOSCRATCH | STGM_TRANSACTED | STGM_SHARE_DENY_WRITE | STGM_READWRITE,
        ] {
            let stg = open(&mut ctx, m).unwrap();
            assert_eq!(IStorage::Release(&mut ctx, stg), 0, "mode {m:#x}");
        }
        // The root's Stat: its name is the file's full path, the open mode.
        let stg = open(&mut ctx, r).unwrap();
        assert_eq!(IStorage::Stat(&mut ctx, stg, STAT, 0), 0);
        let pname = rd(&ctx, STAT);
        assert_ne!(pname, 0);
        assert_eq!(
            super::wstr(&ctx, pname).unwrap(),
            crate::kernel32::full_path("winetest.stg")
                .encode_utf16()
                .collect::<Vec<_>>()
        );
        assert_eq!(rd(&ctx, STAT + 4), 1); // STGTY_STORAGE
        assert_eq!(rd(&ctx, STAT + 40), r);
        assert_eq!(IStorage::Release(&mut ctx, stg), 0);
    });
}

#[test]
fn writeclassstg_readclassstg() {
    in_own_process(
        concat!(module_path!(), "::writeclassstg_readclassstg"),
        || {
            let mut ctx = setup("class");
            // Wine: storage32.c test_writeclassstg.
            let stg = create(&mut ctx, STGM_CREATE | RW_EX);
            assert_eq!(ole32::ReadClassStg(&mut ctx, 0, IIDS), E_INVALIDARG);
            assert_eq!(ole32::ReadClassStg(&mut ctx, stg, 0), E_INVALIDARG);
            crate::guest::write_bytes(&mut ctx.memory, IIDS, &[0xaa; 16]);
            assert_eq!(ole32::ReadClassStg(&mut ctx, stg, IIDS), 0);
            assert_eq!(
                crate::guest::bytes(&ctx.memory, IIDS, 16).unwrap(),
                &[0; 16]
            );
            assert_eq!(ole32::WriteClassStg(&mut ctx, 0, IIDS), E_INVALIDARG);
            assert_eq!(ole32::WriteClassStg(&mut ctx, stg, 0), STG_E_INVALIDPOINTER);
            let clsid: [u8; 16] = std::array::from_fn(|i| i as u8 + 1);
            crate::guest::write_bytes(&mut ctx.memory, IIDS + 16, &clsid);
            assert_eq!(ole32::WriteClassStg(&mut ctx, stg, IIDS + 16), 0);
            assert_eq!(ole32::ReadClassStg(&mut ctx, stg, IIDS), 0);
            assert_eq!(crate::guest::bytes(&ctx.memory, IIDS, 16).unwrap(), &clsid);
            assert_eq!(IStorage::Release(&mut ctx, stg), 0);
            // Kept in the file (direct mode, written on the root's release).
            let stg = open(&mut ctx, STGM_SHARE_EXCLUSIVE | STGM_READ).unwrap();
            crate::guest::write_bytes(&mut ctx.memory, IIDS, &[0; 16]);
            assert_eq!(ole32::ReadClassStg(&mut ctx, stg, IIDS), 0);
            assert_eq!(crate::guest::bytes(&ctx.memory, IIDS, 16).unwrap(), &clsid);
            assert_eq!(IStorage::Release(&mut ctx, stg), 0);
        },
    );
}

#[test]
fn hglobal_storage_creation() {
    in_own_process(
        concat!(module_path!(), "::hglobal_storage_creation"),
        || {
            let mut ctx = setup("hglobal");
            // Wine: storage32.c test_hglobal_storage_creation: a docfile over 512 junk bytes.
            assert_eq!(ole32::CreateILockBytesOnHGlobal(&mut ctx, 0, true, OUT), 0);
            let ilb = rd(&ctx, OUT);
            crate::guest::write_bytes(&mut ctx.memory, BUF, &[b'J'; 512]);
            assert_eq!(ILockBytes::WriteAt(&mut ctx, ilb, 0, 0, BUF, 512, 0), 0);
            assert_eq!(ole32::StgIsStorageILockBytes(&mut ctx, ilb), S_FALSE);
            assert_eq!(
                ole32::StgOpenStorageOnILockBytes(
                    &mut ctx,
                    ilb,
                    0,
                    STGM_READ | STGM_SHARE_EXCLUSIVE,
                    0,
                    0,
                    OUT2
                ),
                STG_E_INVALIDHEADER
            );
            assert_eq!(
                ole32::StgCreateDocfileOnILockBytes(&mut ctx, ilb, STGM_CREATE | RW_EX, 0, OUT2),
                0
            );
            let stg = rd(&ctx, OUT2);
            assert_eq!(ole32::StgIsStorageILockBytes(&mut ctx, ilb), 0);
            let stm = new_stream(&mut ctx, stg, SNAME);
            write(&mut ctx, stm, b"in memory");
            assert_eq!(StgStream::Release(&mut ctx, stm), 0);
            assert_eq!(IStorage::Commit(&mut ctx, stg, 0), 0);
            assert_eq!(IStorage::Release(&mut ctx, stg), 0);
            assert_eq!(
                ole32::StgOpenStorageOnILockBytes(
                    &mut ctx,
                    ilb,
                    0,
                    STGM_READ | STGM_SHARE_EXCLUSIVE,
                    0,
                    0,
                    OUT2
                ),
                0
            );
            let stg = rd(&ctx, OUT2);
            assert_eq!(IStorage::Stat(&mut ctx, stg, STAT, 1), 0);
            assert_eq!(
                IStorage::OpenStream(
                    &mut ctx,
                    stg,
                    SNAME,
                    0,
                    STGM_SHARE_EXCLUSIVE | STGM_READ,
                    0,
                    OUT
                ),
                0
            );
            let stm = rd(&ctx, OUT);
            assert_eq!(read_all(&mut ctx, stm), b"in memory");
            assert_eq!(StgStream::Release(&mut ctx, stm), 0);
            assert_eq!(IStorage::Release(&mut ctx, stg), 0);
            assert_eq!(ILockBytes::Stat(&mut ctx, ilb, STAT, 1), 0);
            assert_eq!(ILockBytes::Release(&mut ctx, ilb), 0);
        },
    );
}

#[test]
fn enum_and_substorages() {
    in_own_process(concat!(module_path!(), "::enum_and_substorages"), || {
        let mut ctx = setup("enum");
        // Wine: storage32.c test_streamenum / test_substorage_enum (name order: shorter first).
        let stg = create(&mut ctx, STGM_CREATE | RW_EX);
        let stm = new_stream(&mut ctx, stg, SNAME);
        assert_eq!(StgStream::Release(&mut ctx, stm), 0);
        assert_eq!(
            IStorage::CreateStorage(&mut ctx, stg, SNAME2, RW_EX, 0, 0, OUT),
            0
        );
        let sub = rd(&ctx, OUT);
        // Open already: a second open is refused.
        assert_eq!(
            IStorage::OpenStorage(&mut ctx, stg, SNAME2, 0, RW_EX, 0, 0, OUT),
            STG_E_ACCESSDENIED
        );
        let inner = new_stream(&mut ctx, sub, SNAME);
        write(&mut ctx, inner, b"inner");
        assert_eq!(StgStream::Release(&mut ctx, inner), 0);
        assert_eq!(IStorage::Release(&mut ctx, sub), 0);
        assert_eq!(IStorage::EnumElements(&mut ctx, stg, 0, 0, 0, OUT), 0);
        let en = rd(&ctx, OUT);
        assert_eq!(IEnumSTATSTG::Next(&mut ctx, en, 3, STAT, 0), E_INVALIDARG);
        assert_eq!(IEnumSTATSTG::Next(&mut ctx, en, 3, STAT, COUNT), S_FALSE);
        assert_eq!(rd(&ctx, COUNT), 2);
        // "Second" (6) sorts before "Contents" (8).
        assert_eq!(rd(&ctx, STAT + 4), 1);
        assert_eq!(rd(&ctx, STAT + 72 + 4), 2);
        assert_eq!(
            super::wstr(&ctx, rd(&ctx, STAT + 72)).unwrap(),
            "Contents".encode_utf16().collect::<Vec<_>>()
        );
        assert_eq!(IEnumSTATSTG::Reset(&mut ctx, en), 0);
        assert_eq!(IEnumSTATSTG::Skip(&mut ctx, en, 1), 0);
        assert_eq!(IEnumSTATSTG::Skip(&mut ctx, en, 2), S_FALSE);
        assert_eq!(IEnumSTATSTG::Release(&mut ctx, en), 0);
        // Rename, then destroy.
        put_w(&mut ctx, BUF + 0x100, "Renamed");
        assert_eq!(
            IStorage::RenameElement(&mut ctx, stg, SNAME, BUF + 0x100),
            0
        );
        assert_eq!(
            IStorage::RenameElement(&mut ctx, stg, SNAME, BUF + 0x100),
            STG_E_FILEALREADYEXISTS
        );
        assert_eq!(
            IStorage::DestroyElement(&mut ctx, stg, SNAME),
            STG_E_FILENOTFOUND
        );
        assert_eq!(IStorage::Release(&mut ctx, stg), 0);
        // The substorage's stream survived the root's release.
        let stg = open(&mut ctx, STGM_SHARE_EXCLUSIVE | STGM_READ).unwrap();
        assert_eq!(
            IStorage::OpenStorage(
                &mut ctx,
                stg,
                SNAME2,
                0,
                STGM_SHARE_EXCLUSIVE | STGM_READ,
                0,
                0,
                OUT
            ),
            0
        );
        let sub = rd(&ctx, OUT);
        assert_eq!(
            IStorage::OpenStream(
                &mut ctx,
                sub,
                SNAME,
                0,
                STGM_SHARE_EXCLUSIVE | STGM_READ,
                0,
                OUT
            ),
            0
        );
        let stm = rd(&ctx, OUT);
        assert_eq!(read_all(&mut ctx, stm), b"inner");
        assert_eq!(StgStream::Release(&mut ctx, stm), 0);
        assert_eq!(IStorage::Release(&mut ctx, sub), 0);
        assert_eq!(IStorage::Release(&mut ctx, stg), 0);
    });
}

#[test]
fn transacted_commit_and_revert() {
    in_own_process(
        concat!(module_path!(), "::transacted_commit_and_revert"),
        || {
            let mut ctx = setup("transact");
            // Wine: storage32.c test_transact / test_revert: nothing reaches the file before the
            // root's Commit; Revert drops the changes and reverts what's open.
            let tx = STGM_CREATE | RW_EX | STGM_TRANSACTED;
            let stg = create(&mut ctx, tx);
            let stm = new_stream(&mut ctx, stg, SNAME);
            write(&mut ctx, stm, b"first");
            assert_eq!(IStorage::Revert(&mut ctx, stg), 0);
            assert_eq!(StgStream::Write(&mut ctx, stm, BUF, 1, 0), STG_E_REVERTED);
            assert_eq!(StgStream::Release(&mut ctx, stm), 0);
            assert_eq!(
                IStorage::OpenStream(&mut ctx, stg, SNAME, 0, RW_EX, 0, OUT),
                STG_E_FILENOTFOUND
            );
            let stm = new_stream(&mut ctx, stg, SNAME);
            write(&mut ctx, stm, b"second");
            assert_eq!(StgStream::Release(&mut ctx, stm), 0);
            assert_eq!(IStorage::Commit(&mut ctx, stg, 0), 0);
            let stm = new_stream(&mut ctx, stg, SNAME2);
            write(&mut ctx, stm, b"never committed");
            assert_eq!(StgStream::Release(&mut ctx, stm), 0);
            assert_eq!(IStorage::Release(&mut ctx, stg), 0);

            let stg = open(&mut ctx, STGM_SHARE_EXCLUSIVE | STGM_READ).unwrap();
            assert_eq!(
                IStorage::OpenStream(
                    &mut ctx,
                    stg,
                    SNAME,
                    0,
                    STGM_SHARE_EXCLUSIVE | STGM_READ,
                    0,
                    OUT
                ),
                0
            );
            let stm = rd(&ctx, OUT);
            assert_eq!(read_all(&mut ctx, stm), b"second");
            assert_eq!(StgStream::Release(&mut ctx, stm), 0);
            assert_eq!(
                IStorage::OpenStream(
                    &mut ctx,
                    stg,
                    SNAME2,
                    0,
                    STGM_SHARE_EXCLUSIVE | STGM_READ,
                    0,
                    OUT
                ),
                STG_E_FILENOTFOUND
            );
            assert_eq!(IStorage::Release(&mut ctx, stg), 0);
        },
    );
}

#[test]
fn copyto_and_move() {
    in_own_process(concat!(module_path!(), "::copyto_and_move"), || {
        let mut ctx = setup("copyto");
        // Wine: storage32.c test_copyto / test_copyto_iidexclusions_stream / test_MoveElementTo.
        let a = create(&mut ctx, STGM_CREATE | RW_EX);
        let stm = new_stream(&mut ctx, a, SNAME);
        write(&mut ctx, stm, b"copied");
        assert_eq!(StgStream::Release(&mut ctx, stm), 0);
        put_w(&mut ctx, NAME, "dest.stg");
        let b = create(&mut ctx, STGM_CREATE | RW_EX);
        // Streams excluded: nothing copied.
        crate::guest::write_bytes(
            &mut ctx.memory,
            IIDS,
            &crate::ole32_stg::guid(0x0000_000c, 0, 0),
        );
        assert_eq!(IStorage::CopyTo(&mut ctx, a, 1, IIDS, 0, b), 0);
        assert_eq!(
            IStorage::OpenStream(&mut ctx, b, SNAME, 0, RW_EX, 0, OUT),
            STG_E_FILENOTFOUND
        );
        assert_eq!(
            IStorage::CopyTo(&mut ctx, a, 0, 0, 0, 0),
            STG_E_INVALIDPOINTER
        );
        assert_eq!(IStorage::CopyTo(&mut ctx, a, 0, 0, 0, b), 0);
        assert_eq!(
            IStorage::OpenStream(&mut ctx, b, SNAME, 0, RW_EX, 0, OUT),
            0
        );
        let stm = rd(&ctx, OUT);
        assert_eq!(read_all(&mut ctx, stm), b"copied");
        assert_eq!(StgStream::Release(&mut ctx, stm), 0);
        // STGMOVE_MOVE: copied as the new name, gone from the source.
        assert_eq!(IStorage::MoveElementTo(&mut ctx, a, SNAME, b, SNAME2, 0), 0);
        assert_eq!(
            IStorage::OpenStream(&mut ctx, a, SNAME, 0, RW_EX, 0, OUT),
            STG_E_FILENOTFOUND
        );
        assert_eq!(
            IStorage::OpenStream(&mut ctx, b, SNAME2, 0, RW_EX, 0, OUT),
            0
        );
        let stm = rd(&ctx, OUT);
        assert_eq!(StgStream::Release(&mut ctx, stm), 0);
        assert_eq!(IStorage::Release(&mut ctx, b), 0);
        assert_eq!(IStorage::Release(&mut ctx, a), 0);
    });
}

#[test]
fn storage_refused_without_the_opt_in() {
    in_own_process(
        concat!(module_path!(), "::storage_refused_without_the_opt_in"),
        || {
            let mut ctx = setup("optin");
            // No "dynamic ole32_stg": the creating calls refuse (REGDB_E_CLASSNOTREG, faked!),
            // *out NULL; Wine would make the storage.
            unsafe {
                *std::ptr::addr_of_mut!(IStorage::VTABLE) = 0;
            }
            ctx.memory.write::<u32>(OUT, 0xdead);
            assert_eq!(
                ole32::StgCreateDocfile(&mut ctx, NAME, STGM_CREATE | RW_EX, 0, OUT),
                0x8004_0154
            );
            assert_eq!(rd(&ctx, OUT), 0);
            assert_eq!(
                ole32::StgOpenStorage(
                    &mut ctx,
                    NAME,
                    0,
                    STGM_SHARE_EXCLUSIVE | STGM_READ,
                    0,
                    0,
                    OUT
                ),
                0x8004_0154
            );
            unsafe {
                *std::ptr::addr_of_mut!(ILockBytes::VTABLE) = 0x5100;
            }
            assert_eq!(ole32::CreateILockBytesOnHGlobal(&mut ctx, 0, true, OUT2), 0);
            let ilb = rd(&ctx, OUT2);
            assert_eq!(
                ole32::StgCreateDocfileOnILockBytes(&mut ctx, ilb, STGM_CREATE | RW_EX, 0, OUT),
                0x8004_0154
            );
            assert_eq!(
                ole32::StgOpenStorageOnILockBytes(
                    &mut ctx,
                    ilb,
                    0,
                    STGM_SHARE_EXCLUSIVE | STGM_READ,
                    0,
                    0,
                    OUT
                ),
                0x8004_0154
            );
            let faked = crate::faked::snapshot_json();
            for f in [
                "StgCreateDocfile: no",
                "StgOpenStorage: no",
                "StgCreateDocfileOnILockBytes: no",
                "StgOpenStorageOnILockBytes: no",
            ] {
                assert!(faked.contains(f), "{f}: {faked}");
            }
        },
    );
}

#[test]
fn fmtusertypestg_and_convert() {
    in_own_process(
        concat!(module_path!(), "::fmtusertypestg_and_convert"),
        || {
            let mut ctx = setup("fmt");
            // Wine: storage32.c test_fmtusertypestg: WriteFmtUserTypeStg makes "\1CompObj" (twice:
            // replaced), and the enumeration's last Next zeroes its STATSTG.
            let stg = create(&mut ctx, STGM_CREATE | RW_EX);
            put_w(&mut ctx, BUF + 0x300, "S.O.M.E. U.S.E.R. T.Y.P.E.");
            for _ in 0..2 {
                assert_eq!(ole32::WriteFmtUserTypeStg(&mut ctx, stg, 0, BUF + 0x300), 0);
                assert_eq!(IStorage::EnumElements(&mut ctx, stg, 0, 0, 0, OUT), 0);
                let en = rd(&ctx, OUT);
                crate::guest::write_bytes(&mut ctx.memory, STAT, &[0xad; 72]);
                assert_eq!(IEnumSTATSTG::Next(&mut ctx, en, 1, STAT, COUNT), 0);
                assert_eq!(
                    super::wstr(&ctx, rd(&ctx, STAT)).unwrap(),
                    "\u{1}CompObj".encode_utf16().collect::<Vec<_>>()
                );
                crate::guest::write_bytes(&mut ctx.memory, STAT, &[0xad; 72]);
                assert_eq!(IEnumSTATSTG::Next(&mut ctx, en, 1, STAT, COUNT), S_FALSE);
                assert_eq!(rd(&ctx, COUNT), 0);
                assert_eq!(
                    crate::guest::bytes(&ctx.memory, STAT, 72).unwrap(),
                    &[0u8; 72]
                );
                assert_eq!(IEnumSTATSTG::Release(&mut ctx, en), 0);
            }
            // Read back: the user type, no clipboard format.
            ctx.memory.write::<u32>(OUT, 0xffff_ffff);
            assert_eq!(ole32::ReadFmtUserTypeStg(&mut ctx, stg, OUT, OUT2), 0);
            assert_eq!(ctx.memory.read::<u16>(OUT), 0);
            assert_eq!(
                super::wstr(&ctx, rd(&ctx, OUT2)).unwrap(),
                "S.O.M.E. U.S.E.R. T.Y.P.E."
                    .encode_utf16()
                    .collect::<Vec<_>>()
            );
            // Wine: storage32.c test_convert: "\1Ole" made with the flag, then cleared.
            assert_eq!(ole32::SetConvertStg(&mut ctx, stg, true), 0);
            assert_eq!(ole32::SetConvertStg(&mut ctx, stg, true), 0);
            put_w(&mut ctx, SNAME2, "\u{1}Ole");
            assert_eq!(
                IStorage::OpenStream(&mut ctx, stg, SNAME2, 0, RW_EX, 0, OUT),
                0
            );
            let stm = rd(&ctx, OUT);
            let d = read_all(&mut ctx, stm);
            assert_eq!(d.len(), 20);
            assert_eq!(&d[..8], &[1, 0, 0, 2, 4, 0, 0, 0]);
            assert_eq!(StgStream::Release(&mut ctx, stm), 0);
            assert_eq!(ole32::SetConvertStg(&mut ctx, stg, false), 0);
            assert_eq!(
                IStorage::OpenStream(&mut ctx, stg, SNAME2, 0, RW_EX, 0, OUT),
                0
            );
            let stm = rd(&ctx, OUT);
            assert_eq!(&read_all(&mut ctx, stm)[4..8], &[0, 0, 0, 0]);
            assert_eq!(StgStream::Release(&mut ctx, stm), 0);
            assert_eq!(IStorage::Release(&mut ctx, stg), 0);
        },
    );
}

#[test]
fn root_mode_name_and_short_headers() {
    in_own_process(
        concat!(module_path!(), "::root_mode_name_and_short_headers"),
        || {
            let mut ctx = setup("rootstat");
            // Wine: StorageImpl_Construct keeps openFlags & ~STGM_CREATE; FileLockBytesImpl_Construct
            // keeps GetFullPathNameW's name.
            let stg = create(&mut ctx, STGM_CREATE | RW_EX);
            assert_eq!(IStorage::Stat(&mut ctx, stg, STAT, 0), 0);
            assert_eq!(rd(&ctx, STAT + 40), RW_EX);
            let name = String::from_utf16_lossy(&wstr(&ctx, rd(&ctx, STAT)).unwrap());
            assert_eq!(name, crate::kernel32::full_path("winetest.stg"));
            assert!(
                name.ends_with("\\winetest.stg") && name.len() > 12,
                "{name}"
            );
            assert_eq!(IStorage::Release(&mut ctx, stg), 0);

            // StgIsStorageILockBytes ignores ReadAt's HRESULT: 8 bytes and the signature S_OK,
            // else S_FALSE (Wine: storage32.c StgIsStorageILockBytes).
            assert_eq!(ole32::CreateILockBytesOnHGlobal(&mut ctx, 0, true, OUT), 0);
            let ilb = rd(&ctx, OUT);
            crate::guest::write_bytes(&mut ctx.memory, BUF, &SIGNATURE[..4]);
            assert_eq!(ILockBytes::WriteAt(&mut ctx, ilb, 0, 0, BUF, 4, 0), 0);
            assert_eq!(ole32::StgIsStorageILockBytes(&mut ctx, ilb), S_FALSE);
            // A short header on the ILockBytes: its ReadAt's failure (ours: STG_E_READFAULT).
            assert_eq!(
                ole32::StgOpenStorageOnILockBytes(
                    &mut ctx,
                    ilb,
                    0,
                    STGM_READ | STGM_SHARE_EXCLUSIVE,
                    0,
                    0,
                    OUT2
                ),
                crate::ole32_stg::STG_E_READFAULT
            );
            crate::guest::write_bytes(&mut ctx.memory, BUF, &SIGNATURE);
            assert_eq!(ILockBytes::WriteAt(&mut ctx, ilb, 0, 0, BUF, 8, 0), 0);
            assert_eq!(ole32::StgIsStorageILockBytes(&mut ctx, ilb), 0);
            assert_eq!(ILockBytes::Release(&mut ctx, ilb), 0);
        },
    );
}

#[test]
fn move_element_onto_itself_is_refused() {
    in_own_process(
        concat!(module_path!(), "::move_element_onto_itself_is_refused"),
        || {
            let mut ctx = setup("moveself");
            let a = create(&mut ctx, STGM_CREATE | RW_EX);
            let stm = new_stream(&mut ctx, a, SNAME);
            write(&mut ctx, stm, b"keep");
            assert_eq!(StgStream::Release(&mut ctx, stm), 0);
            // Onto itself: refused, the stream kept.
            assert_eq!(
                IStorage::MoveElementTo(&mut ctx, a, SNAME, a, SNAME, 0),
                STG_E_ACCESSDENIED
            );
            assert_eq!(
                IStorage::OpenStream(&mut ctx, a, SNAME, 0, RW_EX, 0, OUT),
                0
            );
            let stm = rd(&ctx, OUT);
            assert_eq!(read_all(&mut ctx, stm), b"keep");
            assert_eq!(StgStream::Release(&mut ctx, stm), 0);
            // A storage into its own subtree: refused, the storage kept.
            assert_eq!(
                IStorage::CreateStorage(&mut ctx, a, SNAME2, RW_EX, 0, 0, OUT),
                0
            );
            let sub = rd(&ctx, OUT);
            assert_eq!(
                IStorage::MoveElementTo(&mut ctx, a, SNAME2, sub, SNAME, 0),
                STG_E_ACCESSDENIED
            );
            assert_eq!(IStorage::Release(&mut ctx, sub), 0);
            assert_eq!(
                IStorage::OpenStorage(&mut ctx, a, SNAME2, 0, RW_EX, 0, 0, OUT),
                0
            );
            let sub = rd(&ctx, OUT);
            assert_eq!(IStorage::Release(&mut ctx, sub), 0);
            assert_eq!(IStorage::Release(&mut ctx, a), 0);
        },
    );
}

const N1: u32 = 0x1300;
const N2: u32 = 0x1340;
const N3: u32 = 0x1380;
const N4: u32 = 0x13c0;
const N5: u32 = 0x1400;

fn create_stg(ctx: &mut Context, parent: u32, name: u32, mode: u32) -> u32 {
    assert_eq!(
        IStorage::CreateStorage(ctx, parent, name, mode, 0, 0, OUT2),
        0
    );
    rd(ctx, OUT2)
}

#[test]
fn copyto_recursive() {
    in_own_process(concat!(module_path!(), "::copyto_recursive"), || {
        let mut ctx = setup("copyrec");
        // Wine: storage32.c test_copyto_recursive.
        put_w(&mut ctx, N1, "TestStorage");
        put_w(&mut ctx, N2, "TestStorage2");
        let stg = create(&mut ctx, STGM_CREATE | RW_EX);
        let stg2 = create_stg(&mut ctx, stg, N1, RW_EX);
        // copy the parent to the child: STG_E_ACCESSDENIED
        assert_eq!(
            IStorage::CopyTo(&mut ctx, stg, 0, 0, 0, stg2),
            STG_E_ACCESSDENIED
        );
        // a transacted child, same again
        let stg3 = create_stg(&mut ctx, stg, N2, RW_EX | STGM_TRANSACTED);
        assert_eq!(
            IStorage::CopyTo(&mut ctx, stg, 0, 0, 0, stg2),
            STG_E_ACCESSDENIED
        );
        // a grandchild of a transacted child
        let stg4 = create_stg(&mut ctx, stg3, N2, RW_EX | STGM_TRANSACTED);
        assert_eq!(
            IStorage::CopyTo(&mut ctx, stg, 0, 0, 0, stg4),
            STG_E_ACCESSDENIED
        );
        // storages excluded: S_OK
        crate::guest::write_bytes(&mut ctx.memory, IIDS, &IID_ISTORAGE);
        assert_eq!(IStorage::CopyTo(&mut ctx, stg, 1, IIDS, 0, stg4), 0);
        for s in [stg4, stg3, stg2, stg] {
            IStorage::Release(&mut ctx, s);
        }
    });
}

#[test]
fn copyto_iidexclusions_stream() {
    in_own_process(
        concat!(module_path!(), "::copyto_iidexclusions_stream"),
        || {
            let mut ctx = setup("copyiid");
            // Wine: storage32.c test_copyto_iidexclusions_stream (create_test_file: stgA/strmA,
            // stgB/strmB, strmC).
            put_w(&mut ctx, N1, "StorageA");
            put_w(&mut ctx, N2, "StreamA");
            put_w(&mut ctx, N3, "StorageB");
            put_w(&mut ctx, N4, "StreamB");
            put_w(&mut ctx, N5, "StreamC");
            let file1 = create(&mut ctx, STGM_CREATE | RW_EX);
            for (stgn, stmn) in [(N1, N2), (N3, N4)] {
                let sub = create_stg(&mut ctx, file1, stgn, RW_EX);
                let stm = new_stream(&mut ctx, sub, stmn);
                write(&mut ctx, stm, b"data");
                StgStream::Release(&mut ctx, stm);
                IStorage::Release(&mut ctx, sub);
            }
            let stm = new_stream(&mut ctx, file1, N5);
            write(&mut ctx, stm, b"data");
            StgStream::Release(&mut ctx, stm);
            put_w(&mut ctx, NAME, "winetest2.stg");
            let file2 = create(&mut ctx, STGM_CREATE | RW_EX);
            crate::guest::write_bytes(
                &mut ctx.memory,
                IIDS,
                &crate::ole32_stg::guid(0x0000_000c, 0, 0),
            );
            assert_eq!(IStorage::CopyTo(&mut ctx, file1, 1, IIDS, 0, file2), 0);
            for (stgn, stmn) in [(N1, N2), (N3, N4)] {
                assert_eq!(
                    IStorage::OpenStorage(&mut ctx, file2, stgn, 0, RW_EX, 0, 0, OUT),
                    0
                );
                let tmp = rd(&ctx, OUT);
                assert_eq!(
                    IStorage::OpenStream(&mut ctx, tmp, stmn, 0, RW_EX, 0, OUT2),
                    STG_E_FILENOTFOUND
                );
                IStorage::Release(&mut ctx, tmp);
            }
            assert_eq!(
                IStorage::OpenStream(&mut ctx, file2, N5, 0, RW_EX, 0, OUT2),
                STG_E_FILENOTFOUND
            );
            IStorage::Release(&mut ctx, file1);
            IStorage::Release(&mut ctx, file2);
        },
    );
}

#[test]
fn readonly() {
    in_own_process(concat!(module_path!(), "::readonly"), || {
        let mut ctx = setup("readonly");
        // Wine: storage32.c test_readonly.
        put_w(&mut ctx, N1, "storage");
        put_w(&mut ctx, N2, "stream");
        let stg = create(&mut ctx, STGM_CREATE | RW_EX);
        let stg2 = create_stg(&mut ctx, stg, N1, STGM_CREATE | RW_EX);
        let stm = new_stream(&mut ctx, stg2, N2);
        StgStream::Release(&mut ctx, stm);
        IStorage::Release(&mut ctx, stg2);
        IStorage::Release(&mut ctx, stg);
        let stg = open(&mut ctx, STGM_TRANSACTED | STGM_SHARE_DENY_NONE | STGM_READ).unwrap();
        let ro = STGM_SHARE_EXCLUSIVE | STGM_READ;
        assert_eq!(
            IStorage::OpenStorage(&mut ctx, stg, N1, 0, ro, 0, 0, OUT),
            0
        );
        let stg2 = rd(&ctx, OUT);
        let c = STGM_CREATE | ro;
        assert_eq!(
            IStorage::CreateStream(&mut ctx, stg2, N2, c, 0, 0, OUT2),
            STG_E_ACCESSDENIED
        );
        assert_eq!(
            IStorage::CreateStream(&mut ctx, stg2, N1, c, 0, 0, OUT2),
            STG_E_ACCESSDENIED
        );
        assert_eq!(
            IStorage::CreateStorage(&mut ctx, stg2, N2, c, 0, 0, OUT2),
            STG_E_FILEALREADYEXISTS
        );
        assert_eq!(
            IStorage::CreateStorage(&mut ctx, stg2, N1, c, 0, 0, OUT2),
            STG_E_ACCESSDENIED
        );
        assert_eq!(
            IStorage::DestroyElement(&mut ctx, stg2, N2),
            STG_E_ACCESSDENIED
        );
        assert_eq!(
            IStorage::DestroyElement(&mut ctx, stg2, N1),
            STG_E_ACCESSDENIED
        );
        IStorage::Release(&mut ctx, stg2);
        IStorage::Release(&mut ctx, stg);
    });
}

#[test]
fn substorage_enum() {
    in_own_process(concat!(module_path!(), "::substorage_enum"), || {
        let mut ctx = setup("subenum");
        // Wine: storage32.c test_substorage_enum.
        put_w(&mut ctx, N1, "TestStorage");
        let stg = create(&mut ctx, STGM_CREATE | RW_EX);
        let stg2 = create_stg(&mut ctx, stg, N1, RW_EX);
        assert_eq!(IStorage::EnumElements(&mut ctx, stg2, 0, 0, 0, OUT), 0);
        let ee = rd(&ctx, OUT);
        IStorage::Release(&mut ctx, stg2);
        // (Wine's "storage not released" and OpenStorage STG_E_ACCESSDENIED asserts: the
        // enumerator keeps the substorage open there; not ported, see the faked! in Release.)
        assert_eq!(IStorage::DestroyElement(&mut ctx, stg, N1), 0);
        assert_eq!(IEnumSTATSTG::Reset(&mut ctx, ee), STG_E_REVERTED);
        IEnumSTATSTG::Release(&mut ctx, ee);
        IStorage::Release(&mut ctx, stg);
    });
}

#[test]
fn copyto_read_only_destination_and_set_element_times() {
    in_own_process(
        concat!(
            module_path!(),
            "::copyto_read_only_destination_and_set_element_times"
        ),
        || {
            let mut ctx = setup("copyro");
            let a = create(&mut ctx, STGM_CREATE | RW_EX);
            let stm = new_stream(&mut ctx, a, SNAME);
            write(&mut ctx, stm, b"x");
            StgStream::Release(&mut ctx, stm);
            IStorage::Release(&mut ctx, a);
            put_w(&mut ctx, NAME, "dest.stg");
            let b = create(&mut ctx, STGM_CREATE | RW_EX);
            IStorage::Release(&mut ctx, b);
            let b = open(&mut ctx, STGM_SHARE_EXCLUSIVE | STGM_READ).unwrap();
            put_w(&mut ctx, NAME, "winetest.stg");
            let a = open(&mut ctx, STGM_SHARE_EXCLUSIVE | STGM_READ).unwrap();
            // Wine: CopyTo's SetClass on the direct READ destination fails: STG_E_ACCESSDENIED.
            assert_eq!(
                IStorage::CopyTo(&mut ctx, a, 0, 0, 0, b),
                STG_E_ACCESSDENIED
            );
            assert_eq!(
                IStorage::OpenStream(
                    &mut ctx,
                    b,
                    SNAME,
                    0,
                    STGM_SHARE_EXCLUSIVE | STGM_READ,
                    0,
                    OUT
                ),
                STG_E_FILENOTFOUND
            );
            // Wine: StorageBaseImpl_SetElementTimes is a no-op S_OK, a bad name included.
            assert_eq!(IStorage::SetElementTimes(&mut ctx, b, 4, 0, 0, 0), 0);
            IStorage::Release(&mut ctx, a);
            IStorage::Release(&mut ctx, b);
        },
    );
}
