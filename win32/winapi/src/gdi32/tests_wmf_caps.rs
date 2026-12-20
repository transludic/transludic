//! A WMF DC has no device: clip box and bounds fail on it, as Wine's dlls/gdi32/tests/dc.c
//! test_device_caps checks (the expected values are Wine's test's).

use super::*;

const OUT: u32 = 0x3e_0000;

fn setup() -> runtime::Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// Wine's dc.c test_device_caps on a WMF DC (metafile.c's CreateMetaFileA(NULL)): GetClipBox
/// ERROR, the rectangle untouched (412); after a
/// Rectangle, GetBoundsRect and SetBoundsRect fail (418, 420).
#[test]
fn wmf_dc_has_no_device() {
    crate::test_util::in_own_process(concat!(module_path!(), "::wmf_dc_has_no_device"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let hdc = CreateMetaFileA(ctx, 0);
        assert!(!hdc.is_null());
        let rect = || crate::Ptr::<crate::RECT>::new(OUT);
        assert!(crate::guest::fill(&mut ctx.memory, OUT, 16, 0xaa));
        assert_eq!(GetClipBox(ctx, hdc, rect()), 0);
        assert_eq!(ctx.memory.read::<[u8; 16]>(OUT), [0xaa; 16]);
        SetBoundsRect(ctx, hdc, crate::Ptr::new(0), 1 | 4); // DCB_RESET | DCB_ENABLE
        Rectangle(ctx, hdc, 2, 2, 5, 5);
        assert_eq!(GetBoundsRect(ctx, hdc, rect(), 1), 0);
        assert_eq!(SetBoundsRect(ctx, hdc, rect(), 1 | 4), 0);
        let hmf = CloseMetaFile(ctx, hdc);
        DeleteMetaFile(ctx, hmf);
    });
}
