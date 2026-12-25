//! Round 1 regression tests for VariantChangeTypeEx / VarCmp / VariantCopyInd:
//! - M1: VT_BYREF aliasing dest's own BSTR / interface slot
//! - M3: Same-width signed <-> unsigned integer coercions (Wine NEGATIVE_TYPETEST)
//! - M4: VT_BOOL TRUE (-1) to unsigned integer types (Wine VarUI1/2/4/8FromBool)
//! - M11: VT_DISPATCH / VT_UNKNOWN / VT_VARIANT -> VT_EMPTY and VARIANT_NOVALUEPROP

use std::cell::RefCell;
use std::rc::Rc;

use super::tests_safearray::{OUT, VAL, setup};
use super::*;
use crate::test_util::{CALLBACK_1, CALLBACK_4, ON_CALLBACK, in_own_process};

const S_OK: u32 = 0;
const DISP_E_TYPEMISMATCH: u32 = 0x8002_0005;
const DISP_E_OVERFLOW: u32 = 0x8002_000a;

const VT_EMPTY: u16 = 0;
const VT_NULL: u16 = 1;
const VT_I2: u16 = 2;
const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_DISPATCH: u16 = 9;
const VT_ERROR: u16 = 10;
const VT_BOOL: u16 = 11;
const VT_VARIANT: u16 = 12;
const VT_UNKNOWN: u16 = 13;
const VT_I1: u16 = 16;
const VT_UI1: u16 = 17;
const VT_UI2: u16 = 18;
const VT_UI4: u16 = 19;
const VT_I8: u16 = 20;
const VT_UI8: u16 = 21;
const VT_INT: u16 = 22;
const VT_UINT: u16 = 23;
const VT_BYREF: u16 = 0x4000;
const VARIANT_NOVALUEPROP: u16 = 0x0001;

fn make_bstr(ctx: &mut Context, s: &str) -> u32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut bytes = Vec::with_capacity(units.len() * 2);
    for u in units {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let bstr = ordinal150(ctx, 0, bytes.len() as u32);
    assert_ne!(bstr, 0);
    if !bytes.is_empty() {
        crate::guest::write_user(&mut ctx.memory, bstr, &bytes);
    }
    bstr
}

fn read_bstr(ctx: &mut Context, bstr: u32) -> String {
    let n = SysStringByteLen(ctx, bstr) >> 1;
    let mut units = Vec::with_capacity(n as usize);
    for i in 0..n {
        units.push(ctx.memory.read::<u16>(bstr.wrapping_add(i.wrapping_mul(2))));
    }
    String::from_utf16_lossy(&units)
}

#[test]
fn m1_byref_aliasing_dest_bstr_and_interface() {
    in_own_process(
        concat!(
            module_path!(),
            "::m1_byref_aliasing_dest_bstr_and_interface"
        ),
        || {
            let mut ctx = setup();

            // dest holds VT_BSTR("alive"); src is VT_BSTR|VT_BYREF pointing directly at dest+8.
            let bstr = make_bstr(&mut ctx, "alive");
            ctx.memory
                .write::<[u32; 4]>(OUT, [u32::from(VT_BSTR), 0, bstr, 0]);
            ctx.memory.write::<[u32; 4]>(
                VAL,
                [u32::from(VT_BSTR | VT_BYREF), 0, OUT.wrapping_add(8), 0],
            );

            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BSTR), S_OK);
            assert_eq!(ctx.memory.read::<u16>(OUT), VT_BSTR);
            let out_bstr = ctx.memory.read::<u32>(OUT.wrapping_add(8));
            assert_ne!(out_bstr, 0);
            // Must survive clearing dest without reading freed memory.
            assert_eq!(read_bstr(&mut ctx, out_bstr), "alive");
            assert_eq!(VariantClear(&mut ctx, OUT), S_OK);

            // dest holds VT_UNKNOWN with refcount 1; src is VT_UNKNOWN|VT_BYREF pointing at dest+8.
            // AddRef must run BEFORE Release so refcount never hits 0 (no premature destruction).
            let refs = Rc::new(RefCell::new(1i32));
            let hit_zero = Rc::new(RefCell::new(false));
            let refs_cb = Rc::clone(&refs);
            let hit_zero_cb = Rc::clone(&hit_zero);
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
                        if *r == 0 {
                            *hit_zero_cb.borrow_mut() = true;
                        }
                    }
                    ctx.cpu.regs.eax = *r as u32;
                }));
            });

            ctx.memory
                .write::<[u32; 4]>(OUT, [u32::from(VT_UNKNOWN), 0, obj, 0]);
            ctx.memory.write::<[u32; 4]>(
                VAL,
                [u32::from(VT_UNKNOWN | VT_BYREF), 0, OUT.wrapping_add(8), 0],
            );
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UNKNOWN),
                S_OK
            );
            assert!(!*hit_zero.borrow(), "refcount dropped to 0 before AddRef");
            assert_eq!(*refs.borrow(), 1);
            assert_eq!(ctx.memory.read::<u16>(OUT), VT_UNKNOWN);
            assert_eq!(ctx.memory.read::<u32>(OUT.wrapping_add(8)), obj);
            assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
            assert_eq!(*refs.borrow(), 0);
        },
    );
}

#[test]
fn m3_same_width_signed_unsigned_coercions() {
    in_own_process(
        concat!(module_path!(), "::m3_same_width_signed_unsigned_coercions"),
        || {
            let mut ctx = setup();

            // Wine dlls/oleaut32/tests/vartype.c NEGATIVE_TYPETEST (lines 648, 940, 1650, 1872):
            // same-width signed <-> unsigned copies raw bits and returns S_OK.
            // VT_I1(-1) <-> VT_UI1(255)
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_I1), 0, 0xff, 0]);
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI1), S_OK);
            assert_eq!(ctx.memory.read::<u16>(OUT), VT_UI1);
            assert_eq!(ctx.memory.read::<u8>(OUT.wrapping_add(8)), 255);
            assert_eq!(VariantChangeTypeEx(&mut ctx, VAL, OUT, 0, 0, VT_I1), S_OK);
            assert_eq!(ctx.memory.read::<i8>(VAL.wrapping_add(8)), -1);

            // VT_I2(-1) <-> VT_UI2(0xffff)
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_I2), 0, 0xffff, 0]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI2), S_OK);
            assert_eq!(ctx.memory.read::<u16>(OUT.wrapping_add(8)), 0xffff);
            assert_eq!(VariantChangeTypeEx(&mut ctx, VAL, OUT, 0, 0, VT_I2), S_OK);
            assert_eq!(ctx.memory.read::<i16>(VAL.wrapping_add(8)), -1);

            // VT_I4(-1) <-> VT_UI4(0xffff_ffff) and VT_INT(-1) <-> VT_UINT(0xffff_ffff)
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_I4), 0, 0xffff_ffff, 0]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI4), S_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT.wrapping_add(8)), 0xffff_ffff);
            assert_eq!(VariantChangeTypeEx(&mut ctx, VAL, OUT, 0, 0, VT_I4), S_OK);
            assert_eq!(ctx.memory.read::<i32>(VAL.wrapping_add(8)), -1);

            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_INT), 0, 0xffff_ffff, 0]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UINT), S_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT.wrapping_add(8)), 0xffff_ffff);
            assert_eq!(VariantChangeTypeEx(&mut ctx, VAL, OUT, 0, 0, VT_INT), S_OK);
            assert_eq!(ctx.memory.read::<i32>(VAL.wrapping_add(8)), -1);

            // VT_I8(-1) <-> VT_UI8(u64::MAX)
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_I8), 0, 0xffff_ffff, 0xffff_ffff]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI8), S_OK);
            assert_eq!(ctx.memory.read::<u64>(OUT.wrapping_add(8)), u64::MAX);
            assert_eq!(VariantChangeTypeEx(&mut ctx, VAL, OUT, 0, 0, VT_I8), S_OK);
            assert_eq!(ctx.memory.read::<i64>(VAL.wrapping_add(8)), -1);

            // Cross-width negative -> unsigned still overflows (e.g. VT_I4(-1) -> VT_UI1, VT_UI2, VT_UI8).
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_I4), 0, 0xffff_ffff, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI1),
                DISP_E_OVERFLOW
            );
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI2),
                DISP_E_OVERFLOW
            );
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI8),
                DISP_E_OVERFLOW
            );
        },
    );
}

#[test]
fn m4_bool_true_to_unsigned_integers() {
    in_own_process(
        concat!(module_path!(), "::m4_bool_true_to_unsigned_integers"),
        || {
            let mut ctx = setup();
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);

            // Wine dlls/oleaut32/tests/vartype.c:728 (test_VarUI1FromBool): -1 -> 255, 256 -> 0.
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_BOOL), 0, 0xffff, 0]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI1), S_OK);
            assert_eq!(ctx.memory.read::<u8>(OUT.wrapping_add(8)), 255);

            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI2), S_OK);
            assert_eq!(ctx.memory.read::<u16>(OUT.wrapping_add(8)), 0xffff);

            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI4), S_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT.wrapping_add(8)), 0xffff_ffff);

            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UINT), S_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT.wrapping_add(8)), 0xffff_ffff);

            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI8), S_OK);
            assert_eq!(ctx.memory.read::<u64>(OUT.wrapping_add(8)), u64::MAX);

            // Non-canonical VARIANT_BOOL (256) truncates to 0 for VT_UI1 (Wine test_VarUI1FromBool).
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_BOOL), 0, 256, 0]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI1), S_OK);
            assert_eq!(ctx.memory.read::<u8>(OUT.wrapping_add(8)), 0);
        },
    );
}

#[test]
fn m11_interfaces_and_variant_to_vt_empty() {
    in_own_process(
        concat!(module_path!(), "::m11_interfaces_and_variant_to_vt_empty"),
        || {
            let mut ctx = setup();
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);

            // VT_DISPATCH, VT_UNKNOWN, VT_VARIANT -> VT_EMPTY all succeed (Wine VARIANT_Coerce).
            for src_vt in [VT_DISPATCH, VT_UNKNOWN, VT_VARIANT] {
                ctx.memory
                    .write::<[u32; 4]>(VAL, [u32::from(src_vt), 0, 0, 0]);
                ctx.memory
                    .write::<[u32; 4]>(OUT, [u32::from(VT_I4), 0, 99, 0]);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_EMPTY),
                    S_OK,
                    "src_vt={src_vt} -> VT_EMPTY"
                );
                assert_eq!(ctx.memory.read::<u16>(OUT), VT_EMPTY);
            }

            // VT_DISPATCH with VARIANT_NOVALUEPROP -> VT_EMPTY is refused with DISP_E_TYPEMISMATCH.
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_DISPATCH), 0, 0, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, VARIANT_NOVALUEPROP, VT_EMPTY),
                DISP_E_TYPEMISMATCH
            );

            // VT_NULL and VT_ERROR -> VT_EMPTY remain refused.
            for bad in [VT_NULL, VT_ERROR] {
                ctx.memory.write::<[u32; 4]>(VAL, [u32::from(bad), 0, 0, 0]);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_EMPTY),
                    DISP_E_TYPEMISMATCH
                );
            }
        },
    );
}
