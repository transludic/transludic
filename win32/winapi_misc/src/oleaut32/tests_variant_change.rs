//! Unit tests for VariantChangeTypeEx, VariantChangeType, BstrFromVector, and VectorFromBstr.

use super::tests_safearray::{OUT, SAB, VAL, set_bounds, setup};
use super::*;
use crate::test_util::in_own_process;

const S_OK: u32 = 0;
const DISP_E_TYPEMISMATCH: u32 = 0x8002_0005;
const DISP_E_BADVARTYPE: u32 = 0x8002_0008;
const DISP_E_OVERFLOW: u32 = 0x8002_000a;

const VT_EMPTY: u16 = 0;
const VT_I2: u16 = 2;
const VT_I4: u16 = 3;
const VT_R4: u16 = 4;
const VT_R8: u16 = 5;
const VT_BSTR: u16 = 8;
const VT_BOOL: u16 = 11;
const VT_UI1: u16 = 17;
const VT_I1: u16 = 16;
const VT_INT_PTR: u16 = 37;
const VT_VECTOR: u16 = 0x1000;
const VT_ARRAY: u16 = 0x2000;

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

        // Non-zero -> VT_BOOL (-1), VT_BOOL -> VT_BSTR ("True").
        assert_eq!(VariantChangeType(&mut ctx, VAL, VAL, 0, VT_BOOL), S_OK);
        assert_eq!(ctx.memory.read::<i16>(VAL.wrapping_add(8)), -1);
        assert_eq!(VariantChangeType(&mut ctx, VAL, VAL, 0, VT_BSTR), S_OK);
        let tb = ctx.memory.read::<u32>(VAL.wrapping_add(8));
        assert_eq!(read_bstr_ascii(&mut ctx, tb), "True");

        // VT_EMPTY -> VT_I4 gives 0.
        assert_eq!(VariantClear(&mut ctx, OUT), S_OK);
        assert_eq!(VariantChangeType(&mut ctx, VAL, OUT, 0, VT_I4), S_OK);
        assert_eq!(ctx.memory.read::<i32>(VAL.wrapping_add(8)), 0);
        assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
        assert_eq!(ctx.memory.read::<u16>(VAL), VT_EMPTY);
    });
}
