//! Unit tests for VariantChangeTypeEx, VariantChangeType, BstrFromVector, and VectorFromBstr.

use super::tests_safearray::{OUT, SAB, VAL, set_bounds, setup};
use super::*;
use crate::test_util::in_own_process;

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const DISP_E_TYPEMISMATCH: u32 = 0x8002_0005;
const DISP_E_BADVARTYPE: u32 = 0x8002_0008;
const DISP_E_OVERFLOW: u32 = 0x8002_000a;

const VT_EMPTY: u16 = 0;
const VT_NULL: u16 = 1;
const VT_I2: u16 = 2;
const VT_I4: u16 = 3;
const VT_R4: u16 = 4;
const VT_R8: u16 = 5;
const VT_BSTR: u16 = 8;
const VT_ERROR: u16 = 10;
const VT_BOOL: u16 = 11;
const VT_VARIANT: u16 = 12;
const VT_DECIMAL: u16 = 14;
const VT_I1: u16 = 16;
const VT_UI1: u16 = 17;
const VT_I8: u16 = 20;
const VT_UI8: u16 = 21;
const VT_RECORD: u16 = 36;
const VT_INT_PTR: u16 = 37;
const VT_CLSID: u16 = 72;
const VT_VECTOR: u16 = 0x1000;
const VT_ARRAY: u16 = 0x2000;
const VT_BYREF: u16 = 0x4000;
const VARIANT_ALPHABOOL: u16 = 0x0002;

fn read_bstr_ascii(ctx: &mut Context, bstr: u32) -> String {
    let n = SysStringByteLen(ctx, bstr) >> 1;
    let mut units = Vec::new();
    for i in 0..n {
        units.push(ctx.memory.read::<u16>(bstr.wrapping_add(i.wrapping_mul(2))));
    }
    String::from_utf16_lossy(&units)
}

#[test]
fn array_and_bstr_coercions() {
    in_own_process(
        concat!(module_path!(), "::array_and_bstr_coercions"),
        || {
            let mut ctx = setup();
            let hello = b"Hello World\0";
            set_bounds(&mut ctx, &[(hello.len() as u32, 0)]);
            let sa = SafeArrayCreate(&mut ctx, VT_UI1, 1, SAB);
            assert_ne!(sa, 0);
            let data = ctx.memory.read::<u32>(sa.wrapping_add(12));
            crate::guest::write_user(&mut ctx.memory, data, hello);

            // VT_ARRAY|VT_UI1 -> VT_BSTR (separate dest).
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_ARRAY | VT_UI1), 0, sa, 0]);
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BSTR), S_OK);
            assert_eq!(ctx.memory.read::<u16>(OUT), VT_BSTR);
            let bstr = ctx.memory.read::<u32>(OUT.wrapping_add(8));
            assert_eq!(SysStringByteLen(&mut ctx, bstr), hello.len() as u32);
            assert_eq!(ctx.memory.read::<u16>(bstr), 0x6548); // "He"
            assert_eq!(VariantClear(&mut ctx, OUT), S_OK);

            // In-place VT_ARRAY|VT_UI1 -> VT_BSTR.
            assert_eq!(VariantChangeTypeEx(&mut ctx, VAL, VAL, 0, 0, VT_BSTR), S_OK);
            assert_eq!(ctx.memory.read::<u16>(VAL), VT_BSTR);
            let bstr2 = ctx.memory.read::<u32>(VAL.wrapping_add(8));
            assert_eq!(ctx.memory.read::<u16>(bstr2), 0x6548);

            // VT_BSTR -> VT_ARRAY|VT_UI1.
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_ARRAY | VT_UI1),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u16>(OUT), VT_ARRAY | VT_UI1);
            let sa2 = ctx.memory.read::<u32>(OUT.wrapping_add(8));
            assert_ne!(sa2, 0);
            let data2 = ctx.memory.read::<u32>(sa2.wrapping_add(12));
            assert_eq!(ctx.memory.read::<[u8; 5]>(data2), *b"Hello");

            // Same-type VT_ARRAY|VT_UI1 -> VT_ARRAY|VT_UI1 copies the array.
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, VAL, OUT, 0, 0, VT_ARRAY | VT_UI1),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u16>(VAL), VT_ARRAY | VT_UI1);
            assert_ne!(
                ctx.memory.read::<u32>(VAL.wrapping_add(8)),
                ctx.memory.read::<u32>(OUT.wrapping_add(8))
            );

            // Different array element types -> DISP_E_TYPEMISMATCH.
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, VAL, OUT, 0, 0, VT_ARRAY | VT_I1),
                DISP_E_TYPEMISMATCH
            );
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            assert_eq!(VariantClear(&mut ctx, OUT), S_OK);

            // Invalid VARTYPEs -> DISP_E_BADVARTYPE.
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_VECTOR | VT_UI1), 0, 0, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BSTR),
                DISP_E_BADVARTYPE
            );
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_ARRAY | VT_INT_PTR), 0, 0, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BSTR),
                DISP_E_BADVARTYPE
            );
        },
    );
}

#[test]
fn scalar_coercions() {
    in_own_process(concat!(module_path!(), "::scalar_coercions"), || {
        let mut ctx = setup();

        // VT_I4 -> VT_BSTR -> VT_I2 / VT_R8 / VT_BOOL / VT_UI1.
        ctx.memory
            .write::<[u32; 4]>(VAL, [u32::from(VT_I4), 0, (-42i32) as u32, 0]);
        ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);
        assert_eq!(VariantChangeType(&mut ctx, OUT, VAL, 0, VT_BSTR), S_OK);
        let bstr = ctx.memory.read::<u32>(OUT.wrapping_add(8));
        assert_eq!(read_bstr_ascii(&mut ctx, bstr), "-42");

        // VT_BSTR -> VT_I2.
        assert_eq!(VariantChangeType(&mut ctx, VAL, OUT, 0, VT_I2), S_OK);
        assert_eq!(ctx.memory.read::<u16>(VAL), VT_I2);
        assert_eq!(ctx.memory.read::<i16>(VAL.wrapping_add(8)), -42);

        // Negative -> VT_UI1 overflows.
        assert_eq!(
            VariantChangeType(&mut ctx, VAL, OUT, 0, VT_UI1),
            DISP_E_OVERFLOW
        );

        // VT_I2 -> VT_R4 & VT_R8.
        assert_eq!(VariantChangeType(&mut ctx, VAL, VAL, 0, VT_R4), S_OK);
        assert_eq!(ctx.memory.read::<f32>(VAL.wrapping_add(8)), -42.0f32);
        assert_eq!(VariantChangeType(&mut ctx, VAL, VAL, 0, VT_R8), S_OK);
        assert_eq!(ctx.memory.read::<f64>(VAL.wrapping_add(8)), -42.0f64);

        // Non-zero -> VT_BOOL (-1), VT_BOOL -> VT_BSTR ("-1"/"0" with wFlags=0, "True"/"False" with VARIANT_ALPHABOOL).
        assert_eq!(VariantChangeType(&mut ctx, VAL, VAL, 0, VT_BOOL), S_OK);
        assert_eq!(ctx.memory.read::<i16>(VAL.wrapping_add(8)), -1);
        assert_eq!(VariantChangeType(&mut ctx, OUT, VAL, 0, VT_BSTR), S_OK);
        let tb_num = ctx.memory.read::<u32>(OUT.wrapping_add(8));
        assert_eq!(read_bstr_ascii(&mut ctx, tb_num), "-1");
        assert_eq!(VariantClear(&mut ctx, OUT), S_OK);

        assert_eq!(
            VariantChangeType(&mut ctx, OUT, VAL, VARIANT_ALPHABOOL, VT_BSTR),
            S_OK
        );
        let tb_alpha = ctx.memory.read::<u32>(OUT.wrapping_add(8));
        assert_eq!(read_bstr_ascii(&mut ctx, tb_alpha), "True");
        assert_eq!(VariantClear(&mut ctx, OUT), S_OK);

        // VT_BOOL FALSE -> "0" with wFlags=0, "False" with VARIANT_ALPHABOOL.
        ctx.memory
            .write::<[u32; 4]>(VAL, [u32::from(VT_BOOL), 0, 0, 0]);
        assert_eq!(VariantChangeType(&mut ctx, OUT, VAL, 0, VT_BSTR), S_OK);
        let fb_num = ctx.memory.read::<u32>(OUT.wrapping_add(8));
        assert_eq!(read_bstr_ascii(&mut ctx, fb_num), "0");
        assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
        assert_eq!(
            VariantChangeType(&mut ctx, OUT, VAL, VARIANT_ALPHABOOL, VT_BSTR),
            S_OK
        );
        let fb_alpha = ctx.memory.read::<u32>(OUT.wrapping_add(8));
        assert_eq!(read_bstr_ascii(&mut ctx, fb_alpha), "False");
        assert_eq!(VariantClear(&mut ctx, OUT), S_OK);

        // VT_EMPTY -> VT_I4 gives 0.
        assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
        assert_eq!(VariantChangeType(&mut ctx, VAL, OUT, 0, VT_I4), S_OK);
        assert_eq!(ctx.memory.read::<i32>(VAL.wrapping_add(8)), 0);
        assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
        assert_eq!(ctx.memory.read::<u16>(VAL), VT_EMPTY);
    });
}

#[test]
fn adversarial_and_boundary_coercions() {
    in_own_process(
        concat!(module_path!(), "::adversarial_and_boundary_coercions"),
        || {
            let mut ctx = setup();
            ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);

            // Forged huge BSTR byte-length prefix (0xFFFF_FFFE) must fail without host OOM.
            let fake_bstr_hdr = 0x2500u32;
            let fake_bstr = fake_bstr_hdr.wrapping_add(4);
            ctx.memory.write::<u32>(fake_bstr_hdr, 0xffff_fffe);
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, fake_bstr, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I4),
                E_INVALIDARG
            );

            // Self-referential / cyclic VT_VARIANT | VT_BYREF must fail without stack overflow.
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_VARIANT | VT_BYREF), 0, VAL, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I4),
                E_INVALIDARG
            );

            // Exact f64 upper bounds: 2^63 overflows VT_I8, 2^64 overflows VT_UI8.
            let two_pow_63: f64 = 9_223_372_036_854_775_808.0;
            let two_pow_64: f64 = 18_446_744_073_709_551_616.0;
            ctx.memory.write::<[u32; 4]>(VAL, [0; 4]);
            ctx.memory.write::<u16>(VAL, VT_R8);
            ctx.memory.write::<f64>(VAL.wrapping_add(8), two_pow_63);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I8),
                DISP_E_OVERFLOW
            );
            // -2^63 fits in VT_I8.
            ctx.memory.write::<f64>(VAL.wrapping_add(8), -two_pow_63);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_I8), S_OK);
            assert_eq!(ctx.memory.read::<i64>(OUT.wrapping_add(8)), i64::MIN);

            // 2^64 overflows VT_UI8.
            ctx.memory.write::<f64>(VAL.wrapping_add(8), two_pow_64);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_UI8),
                DISP_E_OVERFLOW
            );

            // VT_CLSID source rejected with DISP_E_BADVARTYPE.
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_CLSID), 0, 0, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_EMPTY),
                DISP_E_BADVARTYPE
            );

            // VT_NULL / VT_ERROR / VT_RECORD -> VT_EMPTY rejected with DISP_E_TYPEMISMATCH.
            for bad_src in [VT_NULL, VT_ERROR, VT_RECORD] {
                ctx.memory
                    .write::<[u32; 4]>(VAL, [u32::from(bad_src), 0, 0, 0]);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_EMPTY),
                    DISP_E_TYPEMISMATCH
                );
            }

            // Standard scalar types (including VT_EMPTY, VT_I4) -> VT_NULL succeed; VT_ERROR fails.
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_I4), 0, 7, 0]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_NULL), S_OK);
            assert_eq!(ctx.memory.read::<u16>(OUT), VT_NULL);
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_EMPTY), 0, 0, 0]);
            assert_eq!(VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_NULL), S_OK);
            assert_eq!(ctx.memory.read::<u16>(OUT), VT_NULL);
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_ERROR), 0, 0, 0]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_NULL),
                DISP_E_TYPEMISMATCH
            );

            // VT_DECIMAL | VT_BYREF must stamp VT_DECIMAL into dereferenced bytes regardless
            // of DECIMAL.wReserved (0 or garbage like 0x1234).
            let dec_addr = 0x2600u32;
            for reserved in [0u16, 0x1234u16] {
                ctx.memory.write::<[u32; 4]>(dec_addr, [0; 4]);
                ctx.memory.write::<u16>(dec_addr, reserved);
                ctx.memory.write::<u64>(dec_addr.wrapping_add(8), 42);
                ctx.memory
                    .write::<[u32; 4]>(VAL, [u32::from(VT_DECIMAL | VT_BYREF), 0, dec_addr, 0]);
                ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_DECIMAL),
                    S_OK
                );
                assert_eq!(ctx.memory.read::<u16>(OUT), VT_DECIMAL);
                assert_eq!(ctx.memory.read::<u64>(OUT.wrapping_add(8)), 42);
                assert_eq!(
                    VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_EMPTY),
                    S_OK
                );
                assert_eq!(ctx.memory.read::<u16>(OUT), VT_EMPTY);
            }
        },
    );
}
