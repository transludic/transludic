//! Unit tests for StgCreateStorageEx and StgOpenStorageEx.

use super::*;
use crate::ole32::{StgCreateStorageEx, StgOpenStorageEx};
use crate::test_util::{context_with, in_own_process};

const STGFMT_STORAGE: u32 = 0;
const STGFMT_FILE: u32 = 3;
const STGFMT_ANY: u32 = 4;
const STGFMT_DOCFILE: u32 = 5;

fn register_ole32_stg() {
    let mut addr = 0x5000u32;
    for exports in [IStorage::EXPORTS, StgStream::EXPORTS, IEnumSTATSTG::EXPORTS] {
        for name in exports {
            crate::kernel32::register_export(crate::ole32_stg::DLL, name, addr);
            addr = addr.wrapping_add(4);
        }
    }
}

fn write_wstr(ctx: &mut Context, addr: u32, s: &str) {
    let mut off = 0u32;
    for unit in s.encode_utf16().chain(std::iter::once(0)) {
        ctx.memory.write::<u16>(addr.wrapping_add(off), unit);
        off = off.wrapping_add(2);
    }
}

#[test]
fn stg_create_and_open_storage_ex_roundtrip() {
    in_own_process(
        concat!(module_path!(), "::stg_create_and_open_storage_ex_roundtrip"),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x30000);
            register_ole32_stg();

            let dir = std::env::temp_dir().join(format!("theseus_stgex_{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            let file_path = dir.join("test_ex.stg");
            let _ = std::fs::remove_file(&file_path);

            let name_addr = 0x2000u32;
            let iid_addr = 0x2400u32;
            let bad_iid_addr = 0x2420u32;
            let opts_addr = 0x2440u32;
            let out_addr = 0x2480u32;

            write_wstr(&mut ctx, name_addr, "test_ex.stg");
            ctx.memory.write::<[u8; 16]>(iid_addr, IID_ISTORAGE);
            ctx.memory.write::<[u8; 16]>(bad_iid_addr, IID_IENUMSTATSTG);

            // STGFMT_FILE is NTFS-only -> STG_E_INVALIDPARAMETER.
            assert_eq!(
                StgCreateStorageEx(
                    &mut ctx,
                    name_addr,
                    STGM_SHARE_EXCLUSIVE | STGM_READWRITE,
                    STGFMT_FILE,
                    0,
                    0,
                    0,
                    iid_addr,
                    out_addr,
                ),
                STG_E_INVALIDPARAMETER
            );

            // Bad sector size in STGOPTIONS -> STG_E_INVALIDPARAMETER.
            ctx.memory.write::<u16>(opts_addr, 1);
            ctx.memory.write::<u16>(opts_addr.wrapping_add(2), 0);
            ctx.memory.write::<u32>(opts_addr.wrapping_add(4), 1024);
            assert_eq!(
                StgCreateStorageEx(
                    &mut ctx,
                    name_addr,
                    STGM_SHARE_EXCLUSIVE | STGM_READWRITE,
                    STGFMT_DOCFILE,
                    0,
                    opts_addr,
                    0,
                    iid_addr,
                    out_addr,
                ),
                STG_E_INVALIDPARAMETER
            );

            // Unsupported IID in StgCreateStorageEx -> E_NOINTERFACE + faked! naming the IID.
            assert_eq!(
                StgCreateStorageEx(
                    &mut ctx,
                    name_addr,
                    STGM_SHARE_EXCLUSIVE | STGM_READWRITE,
                    STGFMT_STORAGE,
                    0,
                    0,
                    0,
                    bad_iid_addr,
                    out_addr,
                ),
                E_NOINTERFACE
            );
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "ole32"
                        && what.contains("StgCreateStorageEx")),
                "expected faked! entry for StgCreateStorageEx refused IID"
            );

            // Valid StgCreateStorageEx with STGOPTIONS {1, 0, 4096}.
            ctx.memory.write::<u32>(opts_addr.wrapping_add(4), 4096);
            assert_eq!(
                StgCreateStorageEx(
                    &mut ctx,
                    name_addr,
                    STGM_SHARE_EXCLUSIVE | STGM_READWRITE | STGM_CREATE,
                    STGFMT_DOCFILE,
                    0,
                    opts_addr,
                    0,
                    iid_addr,
                    out_addr,
                ),
                0
            );
            let stg = ctx.memory.read::<u32>(out_addr);
            assert_ne!(stg, 0);
            assert_eq!(IStorage::Release(&mut ctx, stg), 0);

            // Reopen with StgOpenStorageEx (STGFMT_ANY).
            ctx.memory.write::<u32>(out_addr, 0);
            assert_eq!(
                StgOpenStorageEx(
                    &mut ctx,
                    name_addr,
                    STGM_SHARE_EXCLUSIVE | STGM_READWRITE,
                    STGFMT_ANY,
                    0,
                    0,
                    0,
                    iid_addr,
                    out_addr,
                ),
                0
            );
            let stg2 = ctx.memory.read::<u32>(out_addr);
            assert_ne!(stg2, 0);
            assert_eq!(IStorage::Release(&mut ctx, stg2), 0);

            // X1: StgOpenStorageEx with an unsupported riid logs via qi_refused, zeroes
            // *ppObjectOpen, and returns E_NOINTERFACE (matching Microsoft docs and
            // StgCreateStorageEx, rather than handing back an IStorage as another interface).
            ctx.memory.write::<u32>(out_addr, 0x1234_5678);
            assert_eq!(
                StgOpenStorageEx(
                    &mut ctx,
                    name_addr,
                    STGM_SHARE_EXCLUSIVE | STGM_READWRITE,
                    STGFMT_STORAGE,
                    0,
                    0,
                    0,
                    bad_iid_addr,
                    out_addr,
                ),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(out_addr), 0);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "ole32"
                        && what.contains("StgOpenStorageEx")),
                "expected qi_refused faked! entry for StgOpenStorageEx unsupported riid"
            );

            // IID_IUnknown is accepted alongside IID_IStorage.
            let iunk_iid: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
            ctx.memory.write::<[u8; 16]>(bad_iid_addr, iunk_iid);
            ctx.memory.write::<u32>(out_addr, 0);
            assert_eq!(
                StgOpenStorageEx(
                    &mut ctx,
                    name_addr,
                    STGM_SHARE_EXCLUSIVE | STGM_READWRITE,
                    STGFMT_STORAGE,
                    0,
                    0,
                    0,
                    bad_iid_addr,
                    out_addr,
                ),
                0
            );
            let stg3 = ctx.memory.read::<u32>(out_addr);
            assert_ne!(stg3, 0);
            assert_eq!(IStorage::Release(&mut ctx, stg3), 0);

            let _ = std::fs::remove_file(&file_path);
            let _ = std::fs::remove_dir(&dir);
        },
    );
}
