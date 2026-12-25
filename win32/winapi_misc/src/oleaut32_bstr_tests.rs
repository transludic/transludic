//! SysAllocString (2), SysFreeString (6), SysStringByteLen (149), SysAllocStringByteLen (150)
//! and GetErrorInfo (200). Expected values ported from Wine's conformance tests:
//! dlls/oleaut32/tests/vartype.c test_SysStringByteLen, test_SysAllocString,
//! test_SysAllocStringByteLen, and dlls/ole32/tests/errorinfo.c test_error_info (GetErrorInfo
//! with nothing set: S_FALSE and NULL; reserved 0xdeadbeef: E_INVALIDARG).
//! - SysReAllocStringLen (5) and SysStringLen (7): vartype.c test_SysReAllocStringLen and
//!   test_SysStringLen.
//! - VariantCopy (10): vartest.c test_VariantCopy (the type validation table, source == dest,
//!   an invalid destination type, a BSTR copied into a new string) and Wine's VariantCopy
//!   (VT_UNKNOWN/VT_DISPATCH AddRef'd).

use super::*;
use crate::test_util::{CALLBACK_1, CALLBACK_3, ON_CALLBACK, context, in_own_process};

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

/// VariantChangeType (ordinal 12): unimplemented conversions (e.g. VT_CY -> VT_BSTR) return
/// DISP_E_TYPEMISMATCH and report through faked!.
#[test]
fn variant_change_type_refused_ours() {
    let mut ctx = context();
    ctx.memory.write::<[u32; 4]>(0x2000, [6, 0, 0, 0]); // VT_CY
    ctx.memory.write::<[u32; 4]>(0x1000, [0; 4]);
    assert_eq!(ordinal12(&mut ctx, 0x1000, 0x2000, 0, 8), 0x8002_0005);
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, area, what, _)| *area == "oleaut32" && what.starts_with("VariantChangeType"))
    );
}

fn get_bstr(ctx: &Context, b: u32) -> Vec<u16> {
    let n = ctx.memory.read::<u32>(b - 4) / 2;
    (0..n).map(|i| ctx.memory.read::<u16>(b + 2 * i)).collect()
}

fn w(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[test]
fn sys_string_len_as_wine() {
    in_own_process(concat!(module_path!(), "::sys_string_len_as_wine"), || {
        let mut ctx = setup();
        assert_eq!(ordinal7(&mut ctx, 0), 0);
        let s = ordinal4(&mut ctx, 0, 8);
        assert_eq!(ordinal7(&mut ctx, s), 8);
        let s = ordinal150(&mut ctx, 0, 7);
        assert_eq!(ordinal7(&mut ctx, s), 3, "7 bytes: 3 whole characters");
    });
}

#[test]
fn sys_realloc_string_len_as_wine() {
    in_own_process(
        concat!(module_path!(), "::sys_realloc_string_len_as_wine"),
        || {
            let mut ctx = setup();
            const PB: u32 = 0x1f00;
            const SRC: u32 = 0x2000;
            assert!(crate::guest::write_bytes(&mut ctx.memory, SRC, &w("Test")));
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC + 0x40,
                &w("x")
            ));
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC + 0x80,
                &w("Larger")
            ));
            let s = ordinal4(&mut ctx, SRC, 4);
            ctx.memory.write::<u32>(PB, s);
            // Smaller: in place on Windows' heap; length 2 bytes, "x".
            assert_eq!(ordinal5(&mut ctx, PB, SRC + 0x40, 1), 1);
            let s = ctx.memory.read::<u32>(PB);
            assert_eq!(ctx.memory.read::<u32>(s - 4), 2);
            assert_eq!(get_bstr(&ctx, s), "x".encode_utf16().collect::<Vec<_>>());
            assert_eq!(ctx.memory.read::<u16>(s + 2), 0);
            // Larger.
            assert_eq!(ordinal5(&mut ctx, PB, SRC + 0x80, 6), 1);
            let s = ctx.memory.read::<u32>(PB);
            assert_eq!(ctx.memory.read::<u32>(s - 4), 12);
            assert_eq!(
                get_bstr(&ctx, s),
                "Larger".encode_utf16().collect::<Vec<_>>()
            );
            assert_eq!(ctx.memory.read::<u16>(s + 12), 0);
            // Its own string as the source.
            assert_eq!(ordinal5(&mut ctx, PB, s, 6), 1);
            let s = ctx.memory.read::<u32>(PB);
            assert_eq!(
                get_bstr(&ctx, s),
                "Larger".encode_utf16().collect::<Vec<_>>()
            );
            ordinal6(&mut ctx, s);

            // NULL source: the old characters stay; shrinking reuses the memory and terminates.
            let s = ordinal4(&mut ctx, SRC, 4);
            ctx.memory.write::<u32>(PB, s);
            assert_eq!(ordinal5(&mut ctx, PB, 0, 64), 1);
            let s = ctx.memory.read::<u32>(PB);
            assert_ne!(s, 0);
            assert_eq!(
                get_bstr(&ctx, s)[..4],
                *"Test".encode_utf16().collect::<Vec<_>>()
            );
            assert!(crate::guest::fill(&mut ctx.memory, s, 128, 0xab));
            assert_eq!(ordinal5(&mut ctx, PB, 0, 24), 1);
            assert_eq!(ctx.memory.read::<u32>(PB), s, "the old string's memory");
            assert_eq!(ctx.memory.read::<u16>(s + 48), 0, "terminated");
            ordinal6(&mut ctx, s);

            // NULL *pbstr: SysAllocStringLen.
            ctx.memory.write::<u32>(PB, 0);
            assert_eq!(ordinal5(&mut ctx, PB, SRC, 4), 1);
            let s = ctx.memory.read::<u32>(PB);
            assert_eq!(get_bstr(&ctx, s), "Test".encode_utf16().collect::<Vec<_>>());
            // An overflowing length: FALSE, unchanged.
            assert_eq!(ordinal5(&mut ctx, PB, SRC, 0x7fff_fffd), 0);
            assert_eq!(ctx.memory.read::<u32>(PB), s);
        },
    );
}

const VT_EMPTY: u32 = 0;
const VT_BSTR: u32 = 8;
const VT_UNKNOWN: u32 = 13;
const DISP_E_BADVARTYPE: u32 = 0x8002_0008;

/// Wine's vartest.c IsValidVariantClearVT, the types VariantCopy accepts (with S_OK).
fn valid_vt(vt: u32, extra: u32) -> bool {
    if extra & 0x1000 != 0 || extra & 0x8000 != 0 {
        return false; // VT_VECTOR, VT_RESERVED
    }
    if extra & 0x6000 != 0 && vt <= 1 {
        return false; // VT_ARRAY/VT_BYREF of VT_EMPTY/VT_NULL
    }
    (vt < 24 || vt == 36) && vt != 15
}

#[test]
fn variant_copy_as_wine() {
    in_own_process(concat!(module_path!(), "::variant_copy_as_wine"), || {
        let mut ctx = setup();
        const SRC: u32 = 0x2000;
        const DST: u32 = 0x2010;
        // The validation table, with simple values (no BSTR, interface, array or record).
        for extra in [0u32, 0x1000, 0x2000, 0x4000, 0x8000] {
            for vt in 0..=72u32 {
                if matches!(vt, 8 | 9 | 13 | 36) || extra == 0x2000 {
                    continue;
                }
                ctx.memory
                    .write::<[u32; 4]>(SRC, [vt | extra, 0, 0x1234, 0]);
                ctx.memory.write::<[u32; 4]>(DST, [VT_EMPTY, 0, 0, 0]);
                let hr = ordinal10(&mut ctx, DST, SRC);
                let want = if valid_vt(vt, extra) {
                    0
                } else {
                    DISP_E_BADVARTYPE
                };
                assert_eq!(hr, want, "vt {:#x}", vt | extra);
                if hr == 0 {
                    assert_eq!(ctx.memory.read::<[u32; 4]>(DST), [vt | extra, 0, 0x1234, 0]);
                }
            }
        }
        // Source == dest: S_OK, nothing done.
        ctx.memory.write::<[u32; 4]>(SRC, [VT_BSTR, 0, 0x5000, 0]);
        assert_eq!(ordinal10(&mut ctx, SRC, SRC), 0);
        assert_eq!(ctx.memory.read::<[u32; 4]>(SRC), [VT_BSTR, 0, 0x5000, 0]);
        // An invalid destination type: VariantClear fails first.
        ctx.memory.write::<[u32; 4]>(SRC, [3, 0, 7, 0]);
        ctx.memory.write::<[u32; 4]>(DST, [15, 0, 0, 0]);
        assert_eq!(ordinal10(&mut ctx, DST, SRC), DISP_E_BADVARTYPE);
        assert_eq!(ctx.memory.read::<u16>(DST), 15);

        // A BSTR: a new string of the same bytes.
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            0x2100,
            &w("Test")
        ));
        let b = ordinal2(&mut ctx, 0x2100);
        ctx.memory.write::<[u32; 4]>(SRC, [VT_BSTR, 0, b, 0]);
        ctx.memory.write::<[u32; 4]>(DST, [VT_EMPTY, 0, 0, 0]);
        assert_eq!(ordinal10(&mut ctx, DST, SRC), 0);
        let c = ctx.memory.read::<u32>(DST + 8);
        assert_ne!(c, b);
        assert_eq!(ordinal149(&mut ctx, c), 8);
        assert_eq!(get_bstr(&ctx, c), get_bstr(&ctx, b));
        // The destination's old BSTR is cleared (freed) before the copy is allocated: the copy
        // reuses its block.
        assert_eq!(ordinal10(&mut ctx, DST, SRC), 0);
        assert_eq!(ctx.memory.read::<u32>(DST + 8), c);
        // A NULL BSTR copies as an empty string (SysAllocStringByteLen(NULL, 0)).
        ctx.memory.write::<[u32; 4]>(SRC, [VT_BSTR, 0, 0, 0]);
        assert_eq!(ordinal10(&mut ctx, DST, SRC), 0);
        let e = ctx.memory.read::<u32>(DST + 8);
        assert_ne!(e, 0);
        assert_eq!(ordinal149(&mut ctx, e), 0);
    });
}

#[test]
fn variant_copy_addrefs_interfaces() {
    in_own_process(
        concat!(module_path!(), "::variant_copy_addrefs_interfaces"),
        || {
            let mut ctx = setup();
            const OBJ: u32 = 0x3000;
            const VTBL: u32 = 0x3100;
            ctx.memory.write::<u32>(OBJ, VTBL);
            for (i, f) in [CALLBACK_3, CALLBACK_1, CALLBACK_1].iter().enumerate() {
                ctx.memory.write::<u32>(VTBL + 4 * i as u32, *f);
            }
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let s = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
                    s.borrow_mut().push((addr, a[0]));
                    ctx.cpu.regs.eax = 2;
                }))
            });
            ctx.memory
                .write::<[u32; 4]>(0x2000, [VT_UNKNOWN, 0, OBJ, 0]);
            ctx.memory.write::<[u32; 4]>(0x2010, [VT_EMPTY, 0, 0, 0]);
            assert_eq!(ordinal10(&mut ctx, 0x2010, 0x2000), 0);
            assert_eq!(ctx.memory.read::<[u32; 4]>(0x2010), [VT_UNKNOWN, 0, OBJ, 0]);
            assert_eq!(*seen.borrow(), [(CALLBACK_1, OBJ)], "AddRef'd once");
            // NULL interface: copied, nothing called.
            ctx.memory.write::<[u32; 4]>(0x2000, [VT_UNKNOWN, 0, 0, 0]);
            ctx.memory.write::<[u32; 4]>(0x2010, [VT_EMPTY, 0, 0, 0]);
            assert_eq!(ordinal10(&mut ctx, 0x2010, 0x2000), 0);
            assert_eq!(seen.borrow().len(), 1);
        },
    );
}
