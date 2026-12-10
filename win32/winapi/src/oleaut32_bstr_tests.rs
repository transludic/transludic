//! SysAllocString (2), SysFreeString (6), SysStringByteLen (149), SysAllocStringByteLen (150)
//! and GetErrorInfo (200). Expected values ported from Wine's conformance tests:
//! dlls/oleaut32/tests/vartype.c test_SysStringByteLen, test_SysAllocString,
//! test_SysAllocStringByteLen, and dlls/ole32/tests/errorinfo.c test_error_info (GetErrorInfo
//! with nothing set: S_FALSE and NULL; reserved 0xdeadbeef: E_INVALIDARG).

use super::*;
use crate::test_util::{context, in_own_process};

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    ctx
}

const TEST_W: [u8; 10] = [b'T', 0, b'e', 0, b's', 0, b't', 0, 0, 0];

#[test]
fn sys_alloc_string_as_wine() {
    in_own_process(
        concat!(module_path!(), "::sys_alloc_string_as_wine"),
        || {
            let mut ctx = setup();
            assert_eq!(ordinal2(&mut ctx, 0), 0);
            assert!(crate::guest::write_bytes(&mut ctx.memory, 0x2000, &TEST_W));
            let s = ordinal2(&mut ctx, 0x2000);
            assert_ne!(s, 0);
            assert_eq!(s % 4, 0, "aligned to a pointer");
            assert_eq!(ordinal149(&mut ctx, s), 8);
            assert_eq!(ctx.memory.read::<[u8; 10]>(s), TEST_W);
            // An empty string is an empty BSTR, not NULL (Wine's oleaut.c note on native).
            ctx.memory.write::<u16>(0x2100, 0);
            let e = ordinal2(&mut ctx, 0x2100);
            assert_ne!(e, 0);
            assert_eq!(ordinal149(&mut ctx, e), 0);
            // A string running off the end of memory: NULL, no panic.
            let end = ctx.memory.bytes.len() as u32;
            ctx.memory.write::<u16>(end - 2, 0x41);
            assert_eq!(ordinal2(&mut ctx, end - 2), 0);
            // Freed back to the heap: the next string of the size takes its block.
            ordinal6(&mut ctx, s);
            assert_eq!(ordinal2(&mut ctx, 0x2000), s);
            ordinal6(&mut ctx, 0);
        },
    );
}

#[test]
fn sys_string_byte_len_as_wine() {
    let mut ctx = context();
    assert_eq!(ordinal149(&mut ctx, 0), 0);
    ctx.memory.write::<u32>(0x2000, 0);
    assert_eq!(ordinal149(&mut ctx, 0x2004), 0);
    ctx.memory.write::<u32>(0x2000, 2);
    assert_eq!(ordinal149(&mut ctx, 0x2004), 2);
}

#[test]
fn sys_alloc_string_byte_len_as_wine() {
    in_own_process(
        concat!(module_path!(), "::sys_alloc_string_byte_len_as_wine"),
        || {
            let mut ctx = setup();
            let a = 0x2000;
            assert!(crate::guest::write_bytes(&mut ctx.memory, a, b"Test\0?"));
            assert_eq!(ordinal150(&mut ctx, a, 0x8000_0000), 0);
            assert_eq!(ordinal150(&mut ctx, a, 0xffff_ffff), 0);

            let s = ordinal150(&mut ctx, 0, 0);
            assert_ne!(s, 0);
            assert_eq!(ordinal149(&mut ctx, s), 0);
            assert_eq!(ctx.memory.read::<u16>(s), 0);

            let s = ordinal150(&mut ctx, a, 4);
            assert_eq!(ordinal149(&mut ctx, s), 4);
            assert_eq!(ctx.memory.read::<[u8; 5]>(s), *b"Test\0");

            // Odd lengths: truncated at the right place, and the character after the last
            // whole one is zero as well.
            let s = ordinal150(&mut ctx, a, 3);
            assert_eq!(ordinal149(&mut ctx, s), 3);
            assert_eq!(ctx.memory.read::<[u8; 4]>(s), *b"Tes\0");
            assert_eq!(ctx.memory.read::<u16>(s + 2), u16::from_le_bytes([b's', 0]));
            assert_eq!(ctx.memory.read::<u16>(s + 4), 0);

            assert!(crate::guest::write_bytes(&mut ctx.memory, 0x2100, &TEST_W));
            let s = ordinal150(&mut ctx, 0x2100, 8);
            assert_eq!(ordinal149(&mut ctx, s), 8);
            assert_eq!(ctx.memory.read::<[u8; 10]>(s), TEST_W);
        },
    );
}

#[test]
fn get_error_info_as_wine() {
    let mut ctx = context();
    ctx.memory.write::<u32>(0x2000, 0x5555);
    assert_eq!(ordinal200(&mut ctx, 0, 0x2000), 1); // S_FALSE
    assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
    assert_eq!(ordinal200(&mut ctx, 0xdeadbeef, 0x2000), 0x8007_0057);
    assert_eq!(ordinal200(&mut ctx, 0, 0), 0x8007_0057);
}

/// The block is allocated before anything is copied: a length the heap can't give is NULL
/// with no host copy made, and a source that isn't all readable is NULL (the block given back);
/// a NULL source is zeros. (Our ordering: Windows/Wine fault on an unreadable source.)
#[test]
fn bstr_alloc_before_copy() {
    in_own_process(concat!(module_path!(), "::bstr_alloc_before_copy"), || {
        let mut ctx = setup();
        let end = ctx.memory.bytes.len() as u32;
        assert_eq!(ordinal150(&mut ctx, 0, 0x7fff_fff0), 0);
        assert_eq!(ordinal4(&mut ctx, 0, 0x3fff_fff8), 0);
        assert_eq!(ordinal150(&mut ctx, end - 2, 8), 0);
        assert_eq!(ordinal4(&mut ctx, end - 2, 4), 0);
        let s = ordinal150(&mut ctx, 0, 8);
        assert_ne!(s, 0);
        assert_eq!(ordinal149(&mut ctx, s), 8);
        assert_eq!(ctx.memory.read::<[u8; 11]>(s), [0; 11]);
    });
}

/// A large readable source is copied whole, guest to guest (8 MB here; Wine's
/// SysAllocStringByteLen memcpys it): its first and last bytes arrive, then the terminator.
#[test]
fn bstr_large_source() {
    in_own_process(concat!(module_path!(), "::bstr_large_source"), || {
        let mut ctx = crate::test_util::context_of(32 << 20);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x100_0000, 0x100_0000);
        let (src, len) = (0x10_0000u32, 8u32 << 20);
        ctx.memory.write::<u8>(src, 0x11);
        ctx.memory.write::<u8>(src + len - 1, 0x22);
        let s = ordinal150(&mut ctx, src, len);
        assert_ne!(s, 0);
        assert_eq!(ordinal149(&mut ctx, s), len);
        assert_eq!(ctx.memory.read::<u8>(s), 0x11);
        assert_eq!(ctx.memory.read::<[u8; 3]>(s + len - 1), [0x22, 0, 0]);
    });
}

/// VariantChangeType (ordinal 12): every conversion is refused (DISP_E_TYPEMISMATCH, ours: Wine
/// converts), reported through faked!.
#[test]
fn variant_change_type_refused_ours() {
    let mut ctx = context();
    assert_eq!(ordinal12(&mut ctx, 0x1000, 0x2000, 0, 8), 0x8002_0005);
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, area, what, _)| *area == "oleaut32" && what.starts_with("VariantChangeType"))
    );
}
