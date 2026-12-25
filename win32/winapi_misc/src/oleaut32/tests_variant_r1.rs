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
const DISP_E_BADVARTYPE: u32 = 0x8002_0008;
const DISP_E_OVERFLOW: u32 = 0x8002_000a;

const VT_EMPTY: u16 = 0;
const VT_NULL: u16 = 1;
const VT_I2: u16 = 2;
const VT_I4: u16 = 3;
const VT_R4: u16 = 4;
const VT_R8: u16 = 5;
const VT_DATE: u16 = 7;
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
const VT_RECORD: u16 = 36;
const VT_ARRAY: u16 = 0x2000;
const VT_BYREF: u16 = 0x4000;
const VT_RESERVED: u16 = 0x8000;
const VARIANT_NOVALUEPROP: u16 = 0x0001;
const VARIANT_NOUSEROVERRIDE: u16 = 0x0004;
const VARIANT_LOCALBOOL: u16 = 0x0010;
const VARIANT_CALENDAR_THAI: u16 = 0x0020;
const VARIANT_USE_NLS: u16 = 0x0080;
const VARCMP_EQ: u32 = 1;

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

#[test]
fn m2_real_to_bstr_formatting() {
    in_own_process(
        concat!(module_path!(), "::m2_real_to_bstr_formatting"),
        || {
            let mut ctx = setup();
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);

            // Expected values from Wine dlls/oleaut32/tests/vartype.c test_VarBstrFromR4.
            let r4_cases: &[(f32, &str)] = &[
                (-0.0_f32, "0"),
                (654322.23456_f32, "654322.3"),
                (0.5_f32, "0.5"),
                (0.000005_f32, "0.000005"),
                (1.0e8_f32, "1E+08"),
                (1.0e12_f32, "1E+12"),
                (1200000000000000.0_f32, "1.2E+15"),
                (std::f32::consts::PI, "3.141593"),
                (12.34567890_f32, "12.34568"),
                (1234.56789012_f32, "1234.568"),
            ];
            for &(v, expect) in r4_cases {
                ctx.memory
                    .write::<[u32; 4]>(VAL, [u32::from(VT_R4), 0, v.to_bits(), 0]);
                assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BSTR), S_OK);
                let bstr = ctx.memory.read::<u32>(OUT.wrapping_add(8));
                assert_eq!(read_bstr(&mut ctx, bstr), expect, "VT_R4({v})");
                assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
            }

            // Expected values from Wine dlls/oleaut32/tests/vartype.c test_VarBstrFromR8.
            let r8_cases: &[(f64, &str)] = &[
                (-0.0_f64, "0"),
                (0.1_f64 + 0.2_f64, "0.3"),
                (1.0e20_f64, "1E+20"),
                (0.56789_f64, "0.56789"),
                (5.6789e-11_f64, "0.000000000056789"),
                (5.6789e-12_f64, "5.6789E-12"),
                (999999999999999.0_f64, "999999999999999"),
                (1000000000000000.0_f64, "1E+15"),
                (1200000000000000.0_f64, "1.2E+15"),
                (3.141592653590000_f64, "3.14159265359"),
                (std::f64::consts::PI, "3.14159265358979"),
                (12.345678901234567_f64, "12.3456789012346"),
                (1234.567890123456789_f64, "1234.56789012346"),
            ];
            for &(v, expect) in r8_cases {
                ctx.memory.write::<[u32; 4]>(VAL, [0; 4]);
                ctx.memory.write::<u16>(VAL, VT_R8);
                ctx.memory.write::<f64>(VAL.wrapping_add(8), v);
                assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BSTR), S_OK);
                let bstr = ctx.memory.read::<u32>(OUT.wrapping_add(8));
                assert_eq!(read_bstr(&mut ctx, bstr), expect, "VT_R8({v})");
                assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
            }

            // VarCat shares the same real-to-BSTR formatter.
            let right_addr = VAL.wrapping_add(32);
            let s_x = make_bstr(&mut ctx, "x");
            ctx.memory
                .write::<[u32; 4]>(right_addr, [u32::from(VT_BSTR), 0, s_x, 0]);
            ctx.memory.write::<[u32; 4]>(VAL, [0; 4]);
            ctx.memory.write::<u16>(VAL, VT_R8);
            ctx.memory.write::<f64>(VAL.wrapping_add(8), 0.1 + 0.2);
            assert_eq!(VarCat(&mut ctx, VAL, right_addr, OUT), S_OK);
            let cat_bstr = ctx.memory.read::<u32>(OUT.wrapping_add(8));
            assert_eq!(read_bstr(&mut ctx, cat_bstr), "0.3x");
            assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
            assert_eq!(VariantClear(&mut ctx, right_addr), S_OK);
        },
    );
}

#[test]
fn m7_shared_ole_number_parser_changetype_and_varcmp() {
    in_own_process(
        concat!(
            module_path!(),
            "::m7_shared_ole_number_parser_changetype_and_varcmp"
        ),
        || {
            let mut ctx = setup();
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);

            // VariantChangeTypeEx with OLE number formats (Wine VarParseNumFromStr NUMPRS_STD).
            let i4_cases: &[(&str, i32)] = &[
                ("1,000", 1000),
                ("(5)", -5),
                (" ( 5 ) ", -5),
                ("&H10", 16),
                ("&h1a", 26),
                ("&O10", 8),
                ("5-", -5),
                ("$1,000", 1000),
            ];
            for &(text, expect) in i4_cases {
                let b = make_bstr(&mut ctx, text);
                ctx.memory
                    .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, b, 0]);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I4),
                    S_OK,
                    "input={text}"
                );
                assert_eq!(
                    ctx.memory.read::<i32>(OUT.wrapping_add(8)),
                    expect,
                    "input={text}"
                );
                assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            }

            // Currency with decimal & parens -> VT_R8.
            for &(text, expect) in &[("$12.50", 12.5_f64), ("($1,234.50)", -1234.5_f64)] {
                let b = make_bstr(&mut ctx, text);
                ctx.memory
                    .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, b, 0]);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_R8),
                    S_OK,
                    "input={text}"
                );
                assert_eq!(
                    ctx.memory.read::<f64>(OUT.wrapping_add(8)),
                    expect,
                    "input={text}"
                );
                assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            }

            // Overflow vs type mismatch: "1e400" must return DISP_E_OVERFLOW (not TYPEMISMATCH).
            let b_ovf = make_bstr(&mut ctx, "1e400");
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, b_ovf, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_R8),
                DISP_E_OVERFLOW
            );
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I4),
                DISP_E_OVERFLOW
            );
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);

            // Leading thousands separator or unclosed paren -> DISP_E_TYPEMISMATCH.
            for bad in [",100", "(5", "5)", "1e", "."] {
                let b = make_bstr(&mut ctx, bad);
                ctx.memory
                    .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, b, 0]);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_R8),
                    DISP_E_TYPEMISMATCH,
                    "bad={bad}"
                );
                assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            }

            // Dutch rounding from string to VT_UI1 (Wine dlls/oleaut32/tests/vartype.c test_VarUI1FromStr).
            for &(text, expect) in &[
                ("-0.5", Ok(0u8)),
                ("0.5", Ok(0u8)),
                ("1.5", Ok(2u8)),
                ("255.49", Ok(255u8)),
                ("255.5", Err(DISP_E_OVERFLOW)),
            ] {
                let b = make_bstr(&mut ctx, text);
                ctx.memory
                    .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, b, 0]);
                let hr = VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI1);
                match expect {
                    Ok(v) => {
                        assert_eq!(hr, S_OK, "input={text}");
                        assert_eq!(
                            ctx.memory.read::<u8>(OUT.wrapping_add(8)),
                            v,
                            "input={text}"
                        );
                    }
                    Err(e) => assert_eq!(hr, e, "input={text}"),
                }
                assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            }

            // VarCmp uses the same shared parser when comparing VT_BSTR against VT_RESERVED numeric.
            let right_addr = VAL.wrapping_add(32);
            for &(text, num) in &[
                ("1,000", 1000.0_f64),
                ("(5)", -5.0_f64),
                ("&H10", 16.0_f64),
                ("$12.50", 12.5_f64),
            ] {
                let b = make_bstr(&mut ctx, text);
                ctx.memory
                    .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, b, 0]);
                ctx.memory.write::<[u32; 4]>(right_addr, [0; 4]);
                ctx.memory.write::<u16>(right_addr, VT_R8 | VT_RESERVED);
                ctx.memory.write::<f64>(right_addr.wrapping_add(8), num);
                assert_eq!(
                    VarCmp(&mut ctx, VAL, right_addr, 0x0409, 0),
                    VARCMP_EQ,
                    "VarCmp({text}, {num})"
                );
                assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            }
        },
    );
}

#[test]
fn m12_faked_diagnostics_for_ignored_lcid_flags_and_byref_record() {
    in_own_process(
        concat!(
            module_path!(),
            "::m12_faked_diagnostics_for_ignored_lcid_flags_and_byref_record"
        ),
        || {
            let mut ctx = setup();
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);

            // X12: non-English LCID on whole-number -> BSTR must NOT log (locale doesn't affect
            // integers), whereas float -> BSTR DOES log, and VARIANT_USE_NLS /
            // VARIANT_NOUSEROVERRIDE / VARIANT_CALENDAR_* flags each log.
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_I4), 0, 42, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0x0407, 0, VT_BSTR),
                S_OK
            );
            assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
            assert!(
                !crate::faked::snapshot().iter().any(|(_, area, what, _)| {
                    *area == "oleaut32" && what.contains("non-English LCID")
                }),
                "whole-number -> BSTR must not emit non-English LCID faked!"
            );

            ctx.memory.write::<[u32; 4]>(VAL, [0; 4]);
            ctx.memory.write::<u16>(VAL, VT_R8);
            ctx.memory.write::<f64>(VAL.wrapping_add(8), 1.5);
            assert_eq!(
                VariantChangeTypeEx(
                    &mut ctx,
                    OUT,
                    VAL,
                    0x0c0a,
                    VARIANT_USE_NLS | VARIANT_NOUSEROVERRIDE | VARIANT_CALENDAR_THAI,
                    VT_BSTR
                ),
                S_OK
            );
            assert_eq!(VariantClear(&mut ctx, OUT), S_OK);

            // Non-English LCID + VARIANT_LOCALBOOL on VarBstrFromBool.
            let bstr_out = VAL.wrapping_add(32);
            assert_eq!(
                VarBstrFromBool(
                    &mut ctx,
                    u16::MAX,
                    0x0c0a,
                    u32::from(VARIANT_LOCALBOOL),
                    bstr_out
                ),
                S_OK
            );
            let bstr = ctx.memory.read::<u32>(bstr_out);
            ordinal6(&mut ctx, bstr);

            // VT_RECORD | VT_BYREF refused with faked!.
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_RECORD | VT_BYREF), 0, OUT, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I4),
                DISP_E_BADVARTYPE
            );

            // VarUdateFromDate with unknown flag + VarDateFromUdateEx with non-English LCID.
            let udate_addr = VAL.wrapping_add(64);
            let date_out = VAL.wrapping_add(128);
            assert_eq!(VarUdateFromDate(&mut ctx, 2.0, 0x0010, udate_addr), S_OK);
            assert_eq!(
                VarDateFromUdateEx(&mut ctx, udate_addr, 0x0c0a, 0, date_out),
                S_OK
            );

            let snap = crate::faked::snapshot();
            for needle in [
                "non-English LCID",
                "VARIANT_USE_NLS",
                "VARIANT_NOUSEROVERRIDE",
                "VARIANT_CALENDAR_",
                "VarBstrFromBool",
                "VT_RECORD|VT_BYREF",
                "VarUdateFromDate",
                "VarDateFromUdateEx",
            ] {
                assert!(
                    snap.iter()
                        .any(|(_, area, what, _)| *area == "oleaut32" && what.contains(needle)),
                    "expected faked! entry containing {needle}"
                );
            }
        },
    );
}

#[test]
fn x4_x6_x14_numparse_hex_octal_nul_bool_and_edge_cases() {
    in_own_process(
        concat!(
            module_path!(),
            "::x4_x6_x14_numparse_hex_octal_nul_bool_and_edge_cases"
        ),
        || {
            let mut ctx = setup();
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);

            // X4: hex/octal strings with top bit set copy bit pattern into signed integer types
            // and ignore leading minus sign (Wine VarNumFromParseNum).
            let set_bstr = |ctx: &mut Context, text: &str| {
                let b = make_bstr(ctx, text);
                ctx.memory
                    .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, b, 0]);
            };

            set_bstr(&mut ctx, "&HFFFFFFFF");
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I4), S_OK);
            assert_eq!(ctx.memory.read::<i32>(OUT.wrapping_add(8)), -1);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);

            set_bstr(&mut ctx, "&HFFFF");
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I2), S_OK);
            assert_eq!(ctx.memory.read::<i16>(OUT.wrapping_add(8)), -1);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);

            set_bstr(&mut ctx, "&HFF");
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I1), S_OK);
            assert_eq!(ctx.memory.read::<i8>(OUT.wrapping_add(8)), -1);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);

            set_bstr(&mut ctx, "&O377");
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I1), S_OK);
            assert_eq!(ctx.memory.read::<i8>(OUT.wrapping_add(8)), -1);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);

            set_bstr(&mut ctx, "-&H10");
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I4), S_OK);
            assert_eq!(ctx.memory.read::<i32>(OUT.wrapping_add(8)), 16);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);

            set_bstr(&mut ctx, "&H80000000");
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_R8), S_OK);
            assert_eq!(
                ctx.memory.read::<f64>(OUT.wrapping_add(8)),
                -2_147_483_648.0
            );
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);

            // X6: BSTR whose counted length includes a trailing NUL (e.g. SysAllocStringLen
            // with MultiByteToWideChar(-1) count) parses cleanly for numbers and booleans.
            let nul_num = make_bstr(&mut ctx, "42\0garbage");
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, nul_num, 0]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I4), S_OK);
            assert_eq!(ctx.memory.read::<i32>(OUT.wrapping_add(8)), 42);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);

            let nul_bool = make_bstr(&mut ctx, "true\0tail");
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, nul_bool, 0]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BOOL), S_OK);
            assert_eq!(ctx.memory.read::<i16>(OUT.wrapping_add(8)), -1);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);

            // X14: Wine VarParseNumFromStr parser edge cases accepted by Wine.
            for &(text, expect) in &[
                ("-+5", -5.0_f64),
                ("+5-", -5.0_f64),
                ("(-5", -5.0_f64),
                ("$5$", 5.0_f64),
                ("1e+-5", 1e-5_f64),
                ("1e,5", 100_000.0_f64),
            ] {
                set_bstr(&mut ctx, text);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_R8),
                    S_OK,
                    "expected Wine parser to accept {text:?}"
                );
                assert_eq!(
                    ctx.memory.read::<f64>(OUT.wrapping_add(8)),
                    expect,
                    "input={text:?}"
                );
                assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            }

            // X14: Wine VarBoolFromStr rejects padded " true " and lowercase "#true#", while
            // accepting exact "#TRUE#"/"#FALSE#" and unpadded case-insensitive "true"/"false".
            for bad_bool in [" true ", "#true#", "#false#", " false "] {
                set_bstr(&mut ctx, bad_bool);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BOOL),
                    DISP_E_TYPEMISMATCH,
                    "expected VarBoolFromStr to reject {bad_bool:?}"
                );
                assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            }
            for &(ok_bool, expect) in &[("#TRUE#", -1i16), ("#FALSE#", 0i16), ("TrUe", -1i16)] {
                set_bstr(&mut ctx, ok_bool);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BOOL),
                    S_OK,
                    "expected VarBoolFromStr to accept {ok_bool:?}"
                );
                assert_eq!(ctx.memory.read::<i16>(OUT.wrapping_add(8)), expect);
                assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            }

            // X14: VT_R4 underflow (non-zero magnitude < FLT_MIN) returns DISP_E_OVERFLOW.
            set_bstr(&mut ctx, "1e-45");
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_R4),
                DISP_E_OVERFLOW
            );
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            set_bstr(&mut ctx, "1e-100");
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_R4),
                DISP_E_OVERFLOW
            );
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            // Zero still succeeds.
            set_bstr(&mut ctx, "0");
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_R4), S_OK);
            assert_eq!(ctx.memory.read::<f32>(OUT.wrapping_add(8)), 0.0_f32);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
        },
    );
}

#[test]
fn x2_byval_source_inside_dest_variant_safearray() {
    in_own_process(
        concat!(
            module_path!(),
            "::x2_byval_source_inside_dest_variant_safearray"
        ),
        || {
            let mut ctx = setup();
            let sa = SafeArrayCreateVector(&mut ctx, VT_VARIANT, 0, 2);
            assert_ne!(sa, 0);

            let elem0_bstr = make_bstr(&mut ctx, "from_safearray_element");
            let data_ptr = ctx.memory.read::<u32>(sa.wrapping_add(12));
            assert_ne!(data_ptr, 0);
            ctx.memory
                .write::<[u32; 4]>(data_ptr, [u32::from(VT_BSTR), 0, elem0_bstr, 0]);

            // dest owns the VT_ARRAY|VT_VARIANT; src is a by-value VT_BSTR element inside
            // dest's own SAFEARRAY buffer. VariantChangeTypeEx must copy src before clearing dest.
            ctx.memory
                .write::<[u32; 4]>(OUT, [u32::from(VT_ARRAY | VT_VARIANT), 0, sa, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, data_ptr, 0, 0, VT_BSTR),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u16>(OUT), VT_BSTR);
            let out_bstr = ctx.memory.read::<u32>(OUT.wrapping_add(8));
            assert_ne!(out_bstr, 0);
            assert_eq!(read_bstr(&mut ctx, out_bstr), "from_safearray_element");
            assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
        },
    );
}

#[test]
fn x3_unimplemented_targets_log_faked_before_read_scalar() {
    in_own_process(
        concat!(
            module_path!(),
            "::x3_unimplemented_targets_log_faked_before_read_scalar"
        ),
        || {
            let mut ctx = setup();
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);

            // "1/1/2001" -> VT_DATE must log faked! and refuse before read_scalar fails.
            let b_date = make_bstr(&mut ctx, "1/1/2001");
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, b_date, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_DATE),
                DISP_E_TYPEMISMATCH
            );
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);

            let count_after_date: u64 = crate::faked::snapshot()
                .iter()
                .filter(|(_, area, what, _)| {
                    *area == "oleaut32" && what.contains("VT_CY/VT_DATE/VT_DECIMAL")
                })
                .map(|(_, _, _, n)| *n)
                .sum();
            assert!(
                count_after_date >= 1,
                "expected faked! hit for \"1/1/2001\" -> VT_DATE"
            );

            // VT_UNKNOWN -> VT_DISPATCH must also log faked! before read_scalar fails.
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_UNKNOWN), 0, 0, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_DISPATCH),
                DISP_E_TYPEMISMATCH
            );
            let count_after_disp: u64 = crate::faked::snapshot()
                .iter()
                .filter(|(_, area, what, _)| {
                    *area == "oleaut32" && what.contains("VT_CY/VT_DATE/VT_DECIMAL")
                })
                .map(|(_, _, _, n)| *n)
                .sum();
            assert!(
                count_after_disp > count_after_date,
                "expected faked! hit for VT_UNKNOWN -> VT_DISPATCH"
            );
        },
    );
}

#[test]
fn x5_x14_real_to_bstr_single_rounding_and_specials() {
    in_own_process(
        concat!(
            module_path!(),
            "::x5_x14_real_to_bstr_single_rounding_and_specials"
        ),
        || {
            let mut ctx = setup();
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);

            // X5: exact single rounding (no double-rounding from 17-digit shortest form).
            let r8_cases: &[(f64, &str)] = &[
                (1.0_f64 / 105.0_f64, "0.00952380952380952"),
                (0.7030407620656315_f64, "0.703040762065631"),
                (f64::INFINITY, "INF"),
                (f64::NEG_INFINITY, "-INF"),
                (f64::from_bits(0x7ff8_0000_0000_0000), "NAN"),
                (f64::from_bits(0xfff8_0000_0000_0000), "-NAN(IND)"),
            ];
            for &(v, expect) in r8_cases {
                ctx.memory.write::<[u32; 4]>(VAL, [0; 4]);
                ctx.memory.write::<u16>(VAL, VT_R8);
                ctx.memory.write::<f64>(VAL.wrapping_add(8), v);
                assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BSTR), S_OK);
                let bstr = ctx.memory.read::<u32>(OUT.wrapping_add(8));
                assert_eq!(read_bstr(&mut ctx, bstr), expect, "VT_R8({v:?})");
                assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
            }

            // Exact half-tie on R4 rounds half-up (Wine vartype.c: 654322.25f -> "654322.3").
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_R4), 0, 654322.25_f32.to_bits(), 0]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BSTR), S_OK);
            let bstr = ctx.memory.read::<u32>(OUT.wrapping_add(8));
            assert_eq!(read_bstr(&mut ctx, bstr), "654322.3");
            assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
        },
    );
}
