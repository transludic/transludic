//! Unit tests for `VariantCopyInd`, `VarBstrFromBool`, `VarBstrCat`, `VarBstrCmp`, `VarCat`,
//! and `VarCmp`.

use super::*;
use crate::test_util::{context, in_own_process};

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const DISP_E_TYPEMISMATCH: u32 = 0x8002_0005;
const DISP_E_BADVARTYPE: u32 = 0x8002_0008;

const VARCMP_LT: u32 = 0;
const VARCMP_EQ: u32 = 1;
const VARCMP_GT: u32 = 2;
const VARCMP_NULL: u32 = 3;

const VT_EMPTY: u16 = 0;
const VT_NULL: u16 = 1;
const VT_I2: u16 = 2;
const VT_I4: u16 = 3;
const VT_R4: u16 = 4;
const VT_R8: u16 = 5;
const VT_DATE: u16 = 7;
const VT_BSTR: u16 = 8;
const VT_ERROR: u16 = 10;
const VT_VARIANT: u16 = 12;
const VT_DECIMAL: u16 = 14;
const VT_UI1: u16 = 17;
const VT_INT: u16 = 22;
const VT_BYREF: u16 = 0x4000;
const VT_RESERVED: u16 = 0x8000;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    ctx
}

fn alloc_wstr_bstr(ctx: &mut Context, scratch: u32, s: &str) -> u32 {
    let mut off = 0u32;
    for u in s.encode_utf16().chain(std::iter::once(0)) {
        ctx.memory.write::<u16>(scratch.wrapping_add(off), u);
        off = off.wrapping_add(2);
    }
    SysAllocString(ctx, scratch)
}

fn read_bstr(ctx: &mut Context, bstr: u32) -> String {
    let chars = SysStringLen(ctx, bstr);
    let mut units = Vec::with_capacity(chars as usize);
    for i in 0..chars {
        units.push(ctx.memory.read::<u16>(bstr.wrapping_add(i * 2)));
    }
    String::from_utf16_lossy(&units)
}

fn write_var_u64(ctx: &mut Context, addr: u32, vt: u16, payload: u64) {
    ctx.memory.write::<[u32; 4]>(addr, [0; 4]);
    ctx.memory.write::<u16>(addr, vt);
    ctx.memory.write::<u64>(addr.wrapping_add(8), payload);
}

#[test]
fn variant_copy_ind_byref_and_inplace() {
    in_own_process(
        concat!(module_path!(), "::variant_copy_ind_byref_and_inplace"),
        || {
            let mut ctx = setup();
            let src = 0x2000u32;
            let dst = 0x2020u32;
            let ref_var = 0x2040u32;
            let ref_var2 = 0x2060u32;
            let scalar_buf = 0x2080u32;

            // Scalar VT_UI1|VT_BYREF -> VT_UI1 (separate dest and in-place).
            ctx.memory.write::<u8>(scalar_buf, 0x77);
            write_var_u64(&mut ctx, src, VT_UI1 | VT_BYREF, u64::from(scalar_buf));
            write_var_u64(&mut ctx, dst, VT_EMPTY, 0);
            assert_eq!(VariantCopyInd(&mut ctx, dst, src), S_OK);
            assert_eq!(ctx.memory.read::<u16>(dst), VT_UI1);
            assert_eq!(ctx.memory.read::<u8>(dst + 8), 0x77);

            // In-place dereference.
            assert_eq!(VariantCopyInd(&mut ctx, src, src), S_OK);
            assert_eq!(ctx.memory.read::<u16>(src), VT_UI1);
            assert_eq!(ctx.memory.read::<u8>(src + 8), 0x77);

            // VT_VARIANT|VT_BYREF -> VT_UI1|VT_BYREF succeeds.
            ctx.memory.write::<u8>(scalar_buf, 0x88);
            write_var_u64(&mut ctx, ref_var, VT_UI1 | VT_BYREF, u64::from(scalar_buf));
            write_var_u64(&mut ctx, src, VT_VARIANT | VT_BYREF, u64::from(ref_var));
            assert_eq!(VariantCopyInd(&mut ctx, dst, src), S_OK);
            assert_eq!(ctx.memory.read::<u16>(dst), VT_UI1);
            assert_eq!(ctx.memory.read::<u8>(dst + 8), 0x88);

            // VT_VARIANT|VT_BYREF -> VT_VARIANT|VT_BYREF fails with E_INVALIDARG.
            write_var_u64(&mut ctx, ref_var2, VT_UI1, 0x55);
            write_var_u64(
                &mut ctx,
                ref_var,
                VT_VARIANT | VT_BYREF,
                u64::from(ref_var2),
            );
            write_var_u64(&mut ctx, src, VT_VARIANT | VT_BYREF, u64::from(ref_var));
            assert_eq!(VariantCopyInd(&mut ctx, dst, src), E_INVALIDARG);

            // Invalid VT_BYREF (VT_EMPTY|VT_BYREF) -> E_INVALIDARG.
            write_var_u64(&mut ctx, src, VT_EMPTY | VT_BYREF, u64::from(scalar_buf));
            assert_eq!(VariantCopyInd(&mut ctx, dst, src), E_INVALIDARG);

            // In-place self-referential VT_VARIANT|VT_BYREF (pvargDest == pvargSrc == ptr) -> E_INVALIDARG.
            write_var_u64(&mut ctx, src, VT_VARIANT | VT_BYREF, u64::from(src));
            assert_eq!(VariantCopyInd(&mut ctx, src, src), E_INVALIDARG);
            assert_eq!(ctx.memory.read::<u16>(src), VT_VARIANT | VT_BYREF);
        },
    );
}

#[test]
fn var_bstr_helpers_and_varcat() {
    in_own_process(
        concat!(module_path!(), "::var_bstr_helpers_and_varcat"),
        || {
            let mut ctx = setup();
            let out_bstr = 0x2100u32;
            let left = 0x2120u32;
            let right = 0x2140u32;
            let out = 0x2160u32;

            // VarBstrFromBool.
            assert_eq!(
                VarBstrFromBool(&mut ctx, (-1i16) as u16, 0x0409, 0, out_bstr),
                S_OK
            );
            let t = ctx.memory.read::<u32>(out_bstr);
            assert_eq!(read_bstr(&mut ctx, t), "True");
            SysFreeString(&mut ctx, t);

            assert_eq!(VarBstrFromBool(&mut ctx, 0, 0x0409, 0, out_bstr), S_OK);
            let f = ctx.memory.read::<u32>(out_bstr);
            assert_eq!(read_bstr(&mut ctx, f), "False");
            SysFreeString(&mut ctx, f);

            // VarBstrCat & VarBstrCmp.
            let b1 = alloc_wstr_bstr(&mut ctx, 0x2200, "12");
            let b2 = alloc_wstr_bstr(&mut ctx, 0x2240, "34");
            assert_eq!(VarBstrCat(&mut ctx, b1, b2, out_bstr), S_OK);
            let cat = ctx.memory.read::<u32>(out_bstr);
            assert_eq!(read_bstr(&mut ctx, cat), "1234");
            assert_eq!(VarBstrCmp(&mut ctx, b1, b2, 0, 0), VARCMP_LT);
            assert_eq!(VarBstrCmp(&mut ctx, b1, b1, 0x0409, 0), VARCMP_EQ);
            assert_eq!(VarBstrCmp(&mut ctx, b2, 0, 0x0409, 0), VARCMP_GT);
            SysFreeString(&mut ctx, cat);

            // VarCat: NULL + NULL -> VT_NULL; BSTR + DATE -> "129/30/1980"; ERROR -> TYPEMISMATCH.
            write_var_u64(&mut ctx, left, VT_NULL, 0);
            write_var_u64(&mut ctx, right, VT_NULL, 0);
            assert_eq!(VarCat(&mut ctx, left, right, out), S_OK);
            assert_eq!(ctx.memory.read::<u16>(out), VT_NULL);

            write_var_u64(&mut ctx, left, VT_BSTR, u64::from(b1));
            write_var_u64(&mut ctx, right, VT_DATE, 29494.0f64.to_bits());
            assert_eq!(VarCat(&mut ctx, left, right, out), S_OK);
            assert_eq!(ctx.memory.read::<u16>(out), VT_BSTR);
            let res_b = ctx.memory.read::<u32>(out + 8);
            assert_eq!(read_bstr(&mut ctx, res_b), "129/30/1980");
            VariantClear(&mut ctx, out);

            write_var_u64(&mut ctx, left, VT_ERROR, 0);
            write_var_u64(&mut ctx, right, VT_BSTR, u64::from(b2));
            assert_eq!(VarCat(&mut ctx, left, right, out), DISP_E_TYPEMISMATCH);
            assert_eq!(ctx.memory.read::<u16>(out), VT_EMPTY);

            // M18: when an operand conversion inside VarCat fails (e.g. out-of-range VT_DATE),
            // `out` must be left untouched (preserving it when `out` aliases an input).
            write_var_u64(&mut ctx, left, VT_BSTR, u64::from(b1));
            write_var_u64(&mut ctx, right, VT_DATE, 1e20_f64.to_bits());
            assert_eq!(VarCat(&mut ctx, left, right, left), E_INVALIDARG);
            assert_eq!(ctx.memory.read::<u16>(left), VT_BSTR);
            assert_eq!(ctx.memory.read::<u32>(left + 8), b1);
            assert_eq!(read_bstr(&mut ctx, b1), "12");

            SysFreeString(&mut ctx, b1);
            SysFreeString(&mut ctx, b2);
        },
    );
}

#[test]
fn var_cmp_coercion_and_reserved_rules() {
    in_own_process(
        concat!(module_path!(), "::var_cmp_coercion_and_reserved_rules"),
        || {
            let mut ctx = setup();
            let left = 0x2300u32;
            let right = 0x2320u32;
            let lcid = 0x0409u32;

            // Basic numeric, ERROR, NULL, and VT_INT left-only rules.
            write_var_u64(&mut ctx, left, VT_INT, 4711);
            write_var_u64(&mut ctx, right, VT_I2, 4711);
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_EQ);
            assert_eq!(VarCmp(&mut ctx, right, left, lcid, 0), DISP_E_BADVARTYPE);

            write_var_u64(&mut ctx, left, VT_ERROR, 0);
            write_var_u64(&mut ctx, right, VT_ERROR, 0);
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_EQ);
            write_var_u64(&mut ctx, right, VT_I4, 0);
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), DISP_E_TYPEMISMATCH);

            write_var_u64(&mut ctx, left, VT_NULL, 0);
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_NULL);

            // BSTR vs non-BSTR with all 4 VT_RESERVED combinations.
            let b7 = alloc_wstr_bstr(&mut ctx, 0x2400, "7");
            write_var_u64(&mut ctx, left, VT_BSTR, u64::from(b7));
            write_var_u64(&mut ctx, right, VT_I4, 42);
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_GT);
            write_var_u64(&mut ctx, left, VT_BSTR | VT_RESERVED, u64::from(b7));
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_GT); // "7" > "42"
            write_var_u64(&mut ctx, left, VT_BSTR, u64::from(b7));
            write_var_u64(&mut ctx, right, VT_I4 | VT_RESERVED, 42);
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_LT); // 7 < 42
            write_var_u64(&mut ctx, left, VT_BSTR | VT_RESERVED, u64::from(b7));
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_GT); // +7 >= 0
            SysFreeString(&mut ctx, b7);

            // R4 vs R8 precision & overflow fallback, DATE as R8, DECIMAL high precision.
            write_var_u64(&mut ctx, left, VT_R4, u64::from(1.0f32.to_bits()));
            write_var_u64(&mut ctx, right, VT_R8, (1.0f64 + 1e-8).to_bits());
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_EQ);
            write_var_u64(&mut ctx, left, VT_R4, u64::from(f32::MAX.to_bits()));
            write_var_u64(&mut ctx, right, VT_R8, f64::MAX.to_bits());
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_LT);

            write_var_u64(&mut ctx, left, VT_DATE, 25570.0f64.to_bits());
            write_var_u64(&mut ctx, right, VT_DATE, 25571.0f64.to_bits());
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_LT);

            // DECIMAL 1 + 1e-20 vs R8 1.0 -> VARCMP_GT.
            ctx.memory.write::<[u32; 4]>(left, [0; 4]);
            ctx.memory.write::<u16>(left, VT_DECIMAL);
            ctx.memory.write::<u8>(left.wrapping_add(2), 20);
            ctx.memory.write::<u8>(left.wrapping_add(3), 0);
            ctx.memory.write::<u32>(left.wrapping_add(4), 0x5);
            ctx.memory.write::<u32>(left.wrapping_add(8), 0x6310_0001);
            ctx.memory.write::<u32>(left.wrapping_add(12), 0x6BC7_5E2D);
            write_var_u64(&mut ctx, right, VT_R8, 1.0f64.to_bits());
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_GT);

            // DECIMAL max vs R8_MAX -> falls back to R8 -> VARCMP_LT.
            ctx.memory.write::<[u32; 4]>(left, [0; 4]);
            ctx.memory.write::<u16>(left, VT_DECIMAL);
            ctx.memory.write::<u32>(left.wrapping_add(4), u32::MAX);
            ctx.memory.write::<u32>(left.wrapping_add(8), u32::MAX);
            ctx.memory.write::<u32>(left.wrapping_add(12), u32::MAX);
            write_var_u64(&mut ctx, right, VT_R8, f64::MAX.to_bits());
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_LT);

            // Forged huge BSTR length prefix (0xFFFF_FFFE) in VarCmp must not OOM host.
            let fake_hdr = 0x2500u32;
            let fake_bstr = fake_hdr.wrapping_add(4);
            ctx.memory.write::<u32>(fake_hdr, 0xffff_fffe);
            ctx.memory.write::<u16>(fake_bstr, b'7' as u16);
            write_var_u64(&mut ctx, left, VT_BSTR, u64::from(fake_bstr));
            write_var_u64(&mut ctx, right, VT_I4 | VT_RESERVED, 42);
            assert_eq!(VarCmp(&mut ctx, left, right, lcid, 0), VARCMP_GT);
        },
    );
}
