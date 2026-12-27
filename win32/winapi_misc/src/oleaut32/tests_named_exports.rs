//! Unit tests for named oleaut32 BSTR / Variant / ErrorInfo forwarding exports and SysReAllocString.

use super::*;
use crate::test_util::{context, in_own_process};

fn write_wstr(ctx: &mut Context, addr: u32, s: &str) {
    let mut off = 0u32;
    for unit in s.encode_utf16().chain(std::iter::once(0)) {
        ctx.memory.write::<u16>(addr.wrapping_add(off), unit);
        off = off.wrapping_add(2);
    }
}

#[test]
fn named_bstr_and_realloc_roundtrip() {
    in_own_process(
        concat!(module_path!(), "::named_bstr_and_realloc_roundtrip"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);

            write_wstr(&mut ctx, 0x2000, "Test");
            write_wstr(&mut ctx, 0x2040, "x");
            write_wstr(&mut ctx, 0x2080, "LargerString");

            let b = SysAllocString(&mut ctx, 0x2000);
            assert_ne!(b, 0);
            assert_eq!(SysStringLen(&mut ctx, b), 4);
            assert_eq!(SysStringByteLen(&mut ctx, b), 8);

            let slot = 0x2100;
            ctx.memory.write::<u32>(slot, b);

            // NULL pbstr fails.
            assert_eq!(SysReAllocString(&mut ctx, 0, 0x2040), 0);

            // Shrink via SysReAllocString.
            assert_eq!(SysReAllocString(&mut ctx, slot, 0x2040), 1);
            let b2 = ctx.memory.read::<u32>(slot);
            assert_ne!(b2, 0);
            assert_eq!(SysStringLen(&mut ctx, b2), 1);
            assert_eq!(ctx.memory.read::<u16>(b2), b'x' as u16);

            // Grow via SysReAllocString.
            assert_eq!(SysReAllocString(&mut ctx, slot, 0x2080), 1);
            let b3 = ctx.memory.read::<u32>(slot);
            assert_ne!(b3, 0);
            assert_eq!(SysStringLen(&mut ctx, b3), 12);
            assert_eq!(SysStringByteLen(&mut ctx, b3), 24);

            // Aliasing: reallocating from a suffix of itself.
            assert_eq!(SysReAllocString(&mut ctx, slot, b3.wrapping_add(12)), 1);
            let b4 = ctx.memory.read::<u32>(slot);
            assert_ne!(b4, 0);
            assert_eq!(SysStringLen(&mut ctx, b4), 6);
            assert_eq!(ctx.memory.read::<u16>(b4), b'S' as u16);

            // Realloc to NULL frees and sets *pbstr = 0.
            assert_eq!(SysReAllocString(&mut ctx, slot, 0), 1);
            assert_eq!(ctx.memory.read::<u32>(slot), 0);

            // SysReAllocStringLen & SysAllocStringByteLen & SysFreeString.
            assert_eq!(SysReAllocStringLen(&mut ctx, slot, 0x2000, 2), 1);
            let b5 = ctx.memory.read::<u32>(slot);
            assert_eq!(SysStringLen(&mut ctx, b5), 2);
            SysFreeString(&mut ctx, b5);

            ctx.memory.write::<[u8; 5]>(0x2200, *b"hello");
            let bb = SysAllocStringByteLen(&mut ctx, 0x2200, 5);
            assert_ne!(bb, 0);
            assert_eq!(SysStringByteLen(&mut ctx, bb), 5);
            assert_eq!(SysStringLen(&mut ctx, bb), 2);
            SysFreeString(&mut ctx, bb);

            // GetErrorInfo named export works on NULL/empty thread slot.
            let out = 0x2300;
            assert_eq!(GetErrorInfo(&mut ctx, 1, out), 0x8007_0057);
            assert_eq!(GetErrorInfo(&mut ctx, 0, out), 1);
            assert_eq!(ctx.memory.read::<u32>(out), 0);
        },
    );
}
