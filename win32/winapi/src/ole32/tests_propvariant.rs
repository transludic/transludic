//! Unit tests for PropVariantCopy, PropVariantClear (vectors/interfaces), and FreePropVariantArray.

use std::cell::RefCell;
use std::rc::Rc;

use crate::ole32::{CoTaskMemAlloc, FreePropVariantArray, PropVariantClear, PropVariantCopy};
use crate::test_util::{CALLBACK_1, CALLBACK_4, ON_CALLBACK, context_with, in_own_process};

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const DISP_E_BADVARTYPE: u32 = 0x8002_0008;
const STG_E_INVALIDPARAMETER: u32 = 0x8003_0057;

const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_VARIANT: u16 = 12;
const VT_UNKNOWN: u16 = 13;
const VT_LPSTR: u16 = 30;
const VT_LPWSTR: u16 = 31;
const VT_BLOB: u16 = 65;
const VT_CLSID: u16 = 72;
const VT_VECTOR: u16 = 0x1000;
const VT_BYREF: u16 = 0x4000;

#[test]
fn propvariant_copy_and_clear_types() {
    in_own_process(
        concat!(module_path!(), "::propvariant_copy_and_clear_types"),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x30000);

            let src = 0x2000u32;
            let dst = 0x2020u32;

            // Invalid VARTYPE leaves destination untouched and returns DISP_E_BADVARTYPE.
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_I4 | VT_BYREF), 0, 0, 0]);
            ctx.memory.write::<[u32; 4]>(dst, [0x7777_7777; 4]);
            assert_eq!(PropVariantCopy(&mut ctx, dst, src), DISP_E_BADVARTYPE);
            assert_eq!(ctx.memory.read::<[u32; 4]>(dst), [0x7777_7777; 4]);
            assert_eq!(PropVariantClear(&mut ctx, src), STG_E_INVALIDPARAMETER);
            assert_eq!(ctx.memory.read::<[u32; 4]>(src), [0; 4]);

            // VT_LPSTR deep copy & clear.
            let cstr = 0x2100u32;
            crate::guest::write_user(&mut ctx.memory, cstr, b"Hello\0");
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_LPSTR), 0, cstr, 0]);
            assert_eq!(PropVariantCopy(&mut ctx, dst, src), S_OK);
            let copied_str = ctx.memory.read::<u32>(dst.wrapping_add(8));
            assert_ne!(copied_str, 0);
            assert_ne!(copied_str, cstr);
            assert_eq!(ctx.memory.read::<[u8; 6]>(copied_str), *b"Hello\0");
            assert_eq!(PropVariantClear(&mut ctx, dst), S_OK);

            // VT_LPWSTR deep copy & clear.
            let wstr = 0x2120u32;
            for (i, u) in [b'A' as u16, b'B' as u16, 0u16].iter().enumerate() {
                ctx.memory
                    .write::<u16>(wstr.wrapping_add((i as u32).wrapping_mul(2)), *u);
            }
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_LPWSTR), 0, wstr, 0]);
            assert_eq!(PropVariantCopy(&mut ctx, dst, src), S_OK);
            let copied_w = ctx.memory.read::<u32>(dst.wrapping_add(8));
            assert_ne!(copied_w, 0);
            assert_ne!(copied_w, wstr);
            assert_eq!(ctx.memory.read::<u16>(copied_w), b'A' as u16);
            assert_eq!(PropVariantClear(&mut ctx, dst), S_OK);

            // VT_BSTR with embedded NUL truncates at first NUL (matching Windows/Wine).
            let raw_bstr_block = CoTaskMemAlloc(&mut ctx, 16);
            let bstr = raw_bstr_block.wrapping_add(4);
            ctx.memory.write::<u32>(raw_bstr_block, 10); // 5 chars = 10 bytes
            for (i, u) in [
                b'H' as u16,
                b'i' as u16,
                0u16,
                b'!' as u16,
                b'?' as u16,
                0u16,
            ]
            .iter()
            .enumerate()
            {
                ctx.memory
                    .write::<u16>(bstr.wrapping_add((i as u32).wrapping_mul(2)), *u);
            }
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_BSTR), 0, bstr, 0]);
            assert_eq!(PropVariantCopy(&mut ctx, dst, src), S_OK);
            let dst_bstr = ctx.memory.read::<u32>(dst.wrapping_add(8));
            assert_ne!(dst_bstr, 0);
            assert_eq!(ctx.memory.read::<u32>(dst_bstr.wrapping_sub(4)), 4); // "Hi" = 4 bytes
            assert_eq!(PropVariantClear(&mut ctx, src), S_OK);
            assert_eq!(PropVariantClear(&mut ctx, dst), S_OK);

            // VT_BLOB & VT_CLSID.
            let blob_in = 0x2200u32;
            crate::guest::write_user(&mut ctx.memory, blob_in, &[1, 2, 3, 4]);
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_BLOB), 0, 4, blob_in]);
            assert_eq!(PropVariantCopy(&mut ctx, dst, src), S_OK);
            let blob_out = ctx.memory.read::<u32>(dst.wrapping_add(12));
            assert_ne!(blob_out, 0);
            assert_eq!(ctx.memory.read::<[u8; 4]>(blob_out), [1, 2, 3, 4]);
            assert_eq!(PropVariantClear(&mut ctx, dst), S_OK);

            let clsid_in = 0x2220u32;
            ctx.memory.write::<[u8; 16]>(clsid_in, [0xAB; 16]);
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_CLSID), 0, clsid_in, 0]);
            assert_eq!(PropVariantCopy(&mut ctx, dst, src), S_OK);
            let clsid_out = ctx.memory.read::<u32>(dst.wrapping_add(8));
            assert_ne!(clsid_out, 0);
            assert_eq!(ctx.memory.read::<[u8; 16]>(clsid_out), [0xAB; 16]);
            assert_eq!(PropVariantClear(&mut ctx, dst), S_OK);

            // VT_VECTOR | VT_I4 deep copy + FreePropVariantArray.
            let vec_in = CoTaskMemAlloc(&mut ctx, 12);
            ctx.memory.write::<[i32; 3]>(vec_in, [10, 20, 30]);
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_VECTOR | VT_I4), 0, 3, vec_in]);
            assert_eq!(PropVariantCopy(&mut ctx, dst, src), S_OK);
            let vec_out = ctx.memory.read::<u32>(dst.wrapping_add(12));
            assert_ne!(vec_out, 0);
            assert_ne!(vec_out, vec_in);
            assert_eq!(ctx.memory.read::<[i32; 3]>(vec_out), [10, 20, 30]);
            assert_eq!(FreePropVariantArray(&mut ctx, 1, dst), S_OK);
            assert_eq!(PropVariantClear(&mut ctx, src), S_OK);

            // VT_UNKNOWN calls AddRef on copy and Release on clear.
            let refs = Rc::new(RefCell::new(1i32));
            let refs_cb = Rc::clone(&refs);
            let obj = 0x9500u32;
            let vtbl = 0x9600u32;
            ctx.memory.write::<u32>(obj, vtbl);
            ctx.memory.write::<u32>(vtbl.wrapping_add(4), CALLBACK_1);
            ctx.memory.write::<u32>(vtbl.wrapping_add(8), CALLBACK_4);
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    let mut r = refs_cb.borrow_mut();
                    if addr == CALLBACK_1 {
                        *r = r.wrapping_add(1);
                    } else if addr == CALLBACK_4 {
                        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(12);
                        *r = r.wrapping_sub(1);
                    }
                    ctx.cpu.regs.eax = *r as u32;
                }));
            });
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_UNKNOWN), 0, obj, 0]);
            assert_eq!(PropVariantCopy(&mut ctx, dst, src), S_OK);
            assert_eq!(*refs.borrow(), 2);
            assert_eq!(PropVariantClear(&mut ctx, dst), S_OK);
            assert_eq!(*refs.borrow(), 1);
        },
    );
}

#[test]
fn propvariant_adversarial_bounds_cycles_and_rollback() {
    in_own_process(
        concat!(
            module_path!(),
            "::propvariant_adversarial_bounds_cycles_and_rollback"
        ),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x30000);

            let src = 0x2000u32;
            let dst = 0x2020u32;

            // Cyclic VT_VECTOR | VT_VARIANT pointing directly to itself: bounded by MAX_DEPTH.
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_VECTOR | VT_VARIANT), 0, 1, src]);
            ctx.memory.write::<[u32; 4]>(dst, [0x5555_5555; 4]);
            assert_eq!(PropVariantCopy(&mut ctx, dst, src), E_INVALIDARG);
            assert_eq!(ctx.memory.read::<[u32; 4]>(dst), [0x5555_5555; 4]);
            assert_eq!(PropVariantClear(&mut ctx, src), STG_E_INVALIDPARAMETER);

            // Huge vector count (u32::MAX) must fail immediately without spinning.
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_VECTOR | VT_LPSTR), 0, u32::MAX, 0x2100]);
            assert_eq!(PropVariantClear(&mut ctx, src), STG_E_INVALIDPARAMETER);
            assert_eq!(ctx.memory.read::<[u32; 4]>(src), [0; 4]);

            // M22: FreePropVariantArray(NULL) returns S_OK per Microsoft docs.
            assert_eq!(FreePropVariantArray(&mut ctx, 0, 0), S_OK);
            assert_eq!(FreePropVariantArray(&mut ctx, 3, 0), S_OK);

            // Huge FreePropVariantArray count must fail immediately without spinning.
            assert_eq!(
                FreePropVariantArray(&mut ctx, u32::MAX, 0x2100),
                E_INVALIDARG
            );
            assert_eq!(
                FreePropVariantArray(&mut ctx, 0x0100_0000, 0x2100),
                E_INVALIDARG
            );

            // Partial failure in VT_VECTOR | VT_VARIANT rolls back and leaves dst untouched.
            let elems = 0x2200u32;
            let cstr = 0x2300u32;
            crate::guest::write_user(&mut ctx.memory, cstr, b"rollback\0");
            ctx.memory
                .write::<[u32; 4]>(elems, [u32::from(VT_LPSTR), 0, cstr, 0]);
            ctx.memory.write::<[u32; 4]>(
                elems.wrapping_add(16),
                [u32::from(VT_I4 | VT_BYREF), 0, 0, 0],
            );
            ctx.memory
                .write::<[u32; 4]>(src, [u32::from(VT_VECTOR | VT_VARIANT), 0, 2, elems]);
            ctx.memory.write::<[u32; 4]>(dst, [0xAAAA_AAAA; 4]);
            assert_eq!(PropVariantCopy(&mut ctx, dst, src), DISP_E_BADVARTYPE);
            assert_eq!(ctx.memory.read::<[u32; 4]>(dst), [0xAAAA_AAAA; 4]);
        },
    );
}
