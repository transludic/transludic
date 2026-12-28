//! A 64-bit program's STGMEDIUM (24 bytes), task memory sizes and pointer out-parameters in
//! ole32 (ticket 3574). Recording: gdi32/testdata/layouts3.w64.wine.txt, rows "STGMEDIUM".
//! Values are poisoned, so that a stale half shows.

use super::*;
use crate::test_util::{context_of, in_own_process};

const MEDIUM: u32 = 0x9000;
const OUT: u32 = 0x9100;
const CLSID: u32 = 0x9200;
const POISON: u64 = 0xcccc_cccc_cccc_cccc;
const TYMED_HGLOBAL: u32 = 1;

fn setup() -> Context {
    let ctx = context_of(0x40000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x20000);
    ctx
}

#[cfg(feature = "x64")]
#[test]
fn release_stg_medium_64() {
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::release_stg_medium_64"), || {
        let mut ctx = setup();
        for releaser in [0, 0x1_0000_1234_u64] {
            let flags = crate::kernel32::GMEM::MOVEABLE;
            let h = crate::kernel32::GlobalAlloc(&mut ctx, flags, 16);
            assert_ne!(h, 0);
            ctx.memory.write::<u64>(MEDIUM, TYMED_HGLOBAL.into());
            ctx.memory.write::<u64>(MEDIUM + 8, h.into());
            ctx.memory.write::<u64>(MEDIUM + 16, releaser);
            call_win64(&mut ctx, ReleaseStgMedium_win64, &[MEDIUM.into()]);
            assert_eq!(ctx.memory.read::<u32>(MEDIUM), 0, "tymed");
            assert_eq!(ctx.memory.read::<u64>(MEDIUM + 16), 0, "pUnkForRelease");
            // With a releaser the data is the releaser's.
            let size = crate::kernel32::GlobalSize(&mut ctx, h);
            assert_eq!(size != 0, releaser != 0, "GlobalSize {size}");
        }
    });
}

#[cfg(feature = "x64")]
#[test]
fn task_memory_and_out_pointers_64() {
    use crate::test_util::call_win64;
    in_own_process(
        concat!(module_path!(), "::task_memory_and_out_pointers_64"),
        || {
            let mut ctx = setup();
            // A SIZE_T above 4 GB isn't cut to a small block.
            let args = [0x1_0000_0010];
            assert_eq!(call_win64(&mut ctx, CoTaskMemAlloc_win64, &args), 0);

            ctx.memory.write::<[u8; 16]>(CLSID, [0x11; 16]);
            ctx.memory.write::<u64>(OUT, POISON);
            let args = [CLSID.into(), OUT.into()];
            assert_eq!(call_win64(&mut ctx, StringFromCLSID_win64, &args), 0);
            let text = ctx.memory.read::<u64>(OUT);
            assert!(text != 0 && text >> 32 == 0, "*lplpsz {text:#x}");

            ctx.memory.write::<u64>(OUT, POISON);
            let args = [0, OUT.into()];
            let hr = call_win64(&mut ctx, GetHGlobalFromStream_win64, &args);
            assert_eq!(hr as u32, E_INVALIDARG);
            assert_eq!(ctx.memory.read::<u64>(OUT), 0);
        },
    );
}

#[test]
fn release_stg_medium_32() {
    in_own_process(concat!(module_path!(), "::release_stg_medium_32"), || {
        let mut ctx = setup();
        let h = crate::kernel32::GlobalAlloc(&mut ctx, crate::kernel32::GMEM::MOVEABLE, 16);
        ctx.memory
            .write::<[u32; 4]>(MEDIUM, [TYMED_HGLOBAL, h, 0, 0xcccc_cccc]);
        ReleaseStgMedium(&mut ctx, MEDIUM);
        assert_eq!(ctx.memory.read::<u32>(MEDIUM), 0);
        assert_eq!(ctx.memory.read::<u32>(MEDIUM + 12), 0xcccc_cccc);
        assert_eq!(crate::kernel32::GlobalSize(&mut ctx, h), 0);
    });
}
