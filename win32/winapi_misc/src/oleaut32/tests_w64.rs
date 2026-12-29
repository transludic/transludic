//! A 64-bit program's VARIANT (24 bytes) and SAFEARRAY (32 bytes, pvData at +16, rgsabound at
//! +24), and the pointers oleaut32 writes (ticket 3574). Recording: winapi's
//! gdi32/testdata/layouts3.w64.wine.txt, rows "VARIANT" and "SAFEARRAY". Values are poisoned, so
//! that a stale half shows. tests_safearray.rs covers the 32-bit SAFEARRAY.

use super::tests_safearray::{IDX, OUT, SAB, VAL, set_bounds, setup};
use crate::test_util::in_own_process;

const DEST: u32 = 0x9400;
const POISON: u64 = 0xcccc_cccc_cccc_cccc;
const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_VARIANT: u16 = 12;
const VT_UNKNOWN: u16 = 13;

#[cfg(feature = "x64")]
#[test]
fn safearray_of_variant_64() {
    use super::safearray::*;
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::safearray_of_variant_64"), || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(3, 5)]);
        let args = [VT_VARIANT.into(), 1, SAB.into()];
        let psa = call_win64(&mut ctx, SafeArrayCreate_win64, &args) as u32;
        assert_ne!(psa, 0);
        assert_eq!(ctx.memory.read::<u16>(psa), 1);
        assert_eq!(ctx.memory.read::<u32>(psa + 4), 24, "cbElements");
        let data = ctx.memory.read::<u64>(psa + 16);
        assert!(data != 0 && data >> 32 == 0, "pvData {data:#x}");
        assert_eq!(ctx.memory.read::<u32>(psa + 24), 3);
        assert_eq!(ctx.memory.read::<u32>(psa + 28), 5);
        let data = data as u32;

        ctx.memory.write::<u64>(OUT, POISON);
        let args = [psa.into(), OUT.into()];
        assert_eq!(call_win64(&mut ctx, SafeArrayAccessData_win64, &args), 0);
        assert_eq!(ctx.memory.read::<u64>(OUT), u64::from(data));
        let args = [psa.into()];
        assert_eq!(call_win64(&mut ctx, SafeArrayUnaccessData_win64, &args), 0);

        // The second element, index 6, is at +24.
        ctx.memory.write::<i32>(IDX, 6);
        crate::guest::fill(&mut ctx.memory, VAL, 24, 0);
        ctx.memory.write::<u16>(VAL, VT_I4);
        ctx.memory.write::<u32>(VAL + 8, 1234);
        let args = [psa.into(), IDX.into(), VAL.into()];
        assert_eq!(call_win64(&mut ctx, SafeArrayPutElement_win64, &args), 0);
        assert_eq!(ctx.memory.read::<u16>(data + 24), VT_I4);
        assert_eq!(ctx.memory.read::<u32>(data + 32), 1234);
        assert_eq!(ctx.memory.read::<u16>(data + 48), 0);

        ctx.memory.write::<u64>(OUT, POISON);
        let args = [psa.into(), OUT.into()];
        assert_eq!(call_win64(&mut ctx, SafeArrayCopy_win64, &args), 0);
        let copy = ctx.memory.read::<u64>(OUT);
        assert!(copy != 0 && copy >> 32 == 0, "*ppsaOut {copy:#x}");
        let copied = ctx.memory.read::<u32>(copy as u32 + 16);
        assert_eq!(ctx.memory.read::<u32>(copied + 32), 1234);

        for array in [psa, copy as u32] {
            let args = [array.into()];
            assert_eq!(call_win64(&mut ctx, SafeArrayDestroy_win64, &args), 0);
        }
    });
}

#[cfg(feature = "x64")]
#[test]
fn safearray_of_bstr_64() {
    use super::safearray::*;
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::safearray_of_bstr_64"), || {
        let mut ctx = setup();
        ctx.cpu.long_mode = true;
        let psa = SafeArrayCreateVector(&mut ctx, VT_BSTR, 0, 3);
        assert_ne!(psa, 0);
        assert_eq!(ctx.memory.read::<u32>(psa + 4), 8, "cbElements");
        assert_eq!(ctx.memory.read::<u64>(psa + 16), u64::from(psa) + 32);
        assert_eq!(ctx.memory.read::<u32>(psa + 24), 3);
        assert_eq!(ctx.memory.read::<u32>(psa + 28), 0);

        crate::guest::fill(&mut ctx.memory, VAL, 8, 0);
        ctx.memory.write::<u16>(VAL, u16::from(b'a'));
        let bstr = super::ordinal2(&mut ctx, VAL);
        ctx.memory.write::<i32>(IDX, 1);
        let args = [psa.into(), IDX.into(), bstr.into()];
        assert_eq!(call_win64(&mut ctx, SafeArrayPutElement_win64, &args), 0);
        let element = ctx.memory.read::<u64>(psa + 32 + 8);
        assert!(element != 0 && element >> 32 == 0, "element {element:#x}");

        ctx.memory.write::<u64>(OUT, POISON);
        let args = [psa.into(), IDX.into(), OUT.into()];
        assert_eq!(call_win64(&mut ctx, SafeArrayGetElement_win64, &args), 0);
        let got = ctx.memory.read::<u64>(OUT);
        assert!(got != 0 && got >> 32 == 0 && got != element, "got {got:#x}");

        let args = [psa.into()];
        assert_eq!(call_win64(&mut ctx, SafeArrayDestroy_win64, &args), 0);
    });
}

#[cfg(feature = "x64")]
#[test]
fn variant_copy_and_clear_64() {
    use crate::test_util::call_win64;
    in_own_process(
        concat!(module_path!(), "::variant_copy_and_clear_64"),
        || {
            let mut ctx = setup();
            // All 24 bytes are copied.
            crate::guest::fill(&mut ctx.memory, VAL, 24, 0x5a);
            ctx.memory.write::<u16>(VAL, VT_I4);
            crate::guest::fill(&mut ctx.memory, DEST, 24, 0xcc);
            ctx.memory.write::<u16>(DEST, 0);
            let args = [DEST.into(), VAL.into()];
            assert_eq!(call_win64(&mut ctx, super::ordinal10_win64, &args), 0);
            for at in 0..3 {
                assert_eq!(
                    ctx.memory.read::<u64>(DEST + 8 * at),
                    ctx.memory.read::<u64>(VAL + 8 * at)
                );
            }

            // A BSTR is copied and its pointer written whole.
            crate::guest::fill(&mut ctx.memory, OUT, 8, 0);
            ctx.memory.write::<u16>(OUT, u16::from(b'a'));
            let bstr = super::ordinal2(&mut ctx, OUT);
            ctx.memory.write::<u16>(VAL, VT_BSTR);
            ctx.memory.write::<u64>(VAL + 8, u64::from(bstr));
            assert_eq!(call_win64(&mut ctx, super::ordinal10_win64, &args), 0);
            let copy = ctx.memory.read::<u64>(DEST + 8);
            assert!(copy != 0 && copy >> 32 == 0 && copy != u64::from(bstr));
            for variant in [VAL, DEST] {
                let args = [variant.into()];
                assert_eq!(call_win64(&mut ctx, super::ordinal9_win64, &args), 0);
                assert_eq!(ctx.memory.read::<u16>(variant), 0);
            }

            // An interface above 4 GB is none of ours: nothing is called.
            ctx.memory.write::<u16>(VAL, VT_UNKNOWN);
            ctx.memory.write::<u64>(VAL + 8, 0x1_0000_1234);
            assert_eq!(call_win64(&mut ctx, super::ordinal10_win64, &args), 0);
            assert_eq!(ctx.memory.read::<u64>(DEST + 8), 0x1_0000_1234);
            let args = [DEST.into()];
            assert_eq!(call_win64(&mut ctx, super::ordinal9_win64, &args), 0);
            assert_eq!(ctx.memory.read::<u16>(DEST), 0);
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn string_and_error_out_pointers_64() {
    use crate::test_util::call_win64;
    in_own_process(
        concat!(module_path!(), "::string_and_error_out_pointers_64"),
        || {
            let mut ctx = setup();
            super::tests_errorinfo::register_errorinfo();
            // *pbstr is NULL in its low half: SysReAllocStringLen writes all of it.
            ctx.memory.write::<u64>(OUT, POISON << 32);
            let args = [OUT.into(), 0, 3];
            assert_eq!(call_win64(&mut ctx, super::ordinal5_win64, &args), 1);
            assert_eq!(ctx.memory.read::<u64>(OUT) >> 32, 0);

            ctx.memory.write::<u64>(OUT, POISON);
            let args = [0, OUT.into()];
            let get = super::errorinfo::GetErrorInfo_win64;
            assert_eq!(call_win64(&mut ctx, get, &args), 1); // S_FALSE
            assert_eq!(ctx.memory.read::<u64>(OUT), 0);

            ctx.memory.write::<u64>(OUT, POISON);
            let args = [OUT.into()];
            let create = super::errorinfo::CreateErrorInfo_win64;
            assert_eq!(call_win64(&mut ctx, create, &args), 0);
            let object = ctx.memory.read::<u64>(OUT);
            assert!(object != 0 && object >> 32 == 0, "*pperrinfo {object:#x}");
        },
    );
}

#[test]
fn variant_copy_32() {
    in_own_process(concat!(module_path!(), "::variant_copy_32"), || {
        let mut ctx = setup();
        crate::guest::fill(&mut ctx.memory, VAL, 24, 0x5a);
        ctx.memory.write::<u16>(VAL, VT_I4);
        crate::guest::fill(&mut ctx.memory, DEST, 24, 0xcc);
        ctx.memory.write::<u16>(DEST, 0);
        assert_eq!(super::ordinal10(&mut ctx, DEST, VAL), 0);
        assert_eq!(ctx.memory.read::<u32>(DEST + 8), 0x5a5a_5a5a);
        assert_eq!(ctx.memory.read::<u64>(DEST + 16), POISON);
    });
}

/// VectorFromBstr and BstrFromVector: the array and the string pointer written whole.
#[cfg(feature = "x64")]
#[test]
fn bstr_and_vector_64() {
    use super::variant::*;
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::bstr_and_vector_64"), || {
        let mut ctx = setup();
        ctx.memory.write::<u32>(VAL, 0x0062_0061); // "ab"
        ctx.memory.write::<u32>(VAL + 4, 0);
        let bstr = super::ordinal2(&mut ctx, VAL);
        ctx.memory.write::<u64>(OUT, POISON);
        let args = [bstr.into(), OUT.into()];
        assert_eq!(call_win64(&mut ctx, VectorFromBstr_win64, &args), 0);
        let psa = ctx.memory.read::<u64>(OUT);
        assert!(psa != 0 && psa >> 32 == 0, "*ppsa {psa:#x}");
        assert_eq!(ctx.memory.read::<u32>(psa as u32 + 24), 4);
        let data = ctx.memory.read::<u64>(psa as u32 + 16) as u32;
        assert_eq!(ctx.memory.read::<u32>(data), 0x0062_0061);

        ctx.memory.write::<u64>(OUT, POISON);
        assert_eq!(
            call_win64(&mut ctx, BstrFromVector_win64, &[psa, OUT.into()]),
            0
        );
        let back = ctx.memory.read::<u64>(OUT);
        assert!(back != 0 && back >> 32 == 0, "*pbstr {back:#x}");
        assert_eq!(ctx.memory.read::<u32>(back as u32), 0x0062_0061);
        assert_eq!(ctx.memory.read::<u32>((back as u32).wrapping_sub(4)), 4);
    });
}

/// Rows "VariantCopyInd by value" (all 24 bytes) and "by reference" (vt and value). A pointer
/// above 4 GB isn't read by its low half.
// provenance: clean (recording testdata/w64_review1.w64.wine.txt (Wine 12, 64-bit); above 4 GB: robustness)
#[cfg(feature = "x64")]
#[test]
fn variant_copy_ind_64() {
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::variant_copy_ind_64"), || {
        const REFERRED: u32 = 0x9800;
        const BY_REF_I4: u64 = 0x4000 | VT_I4 as u64;
        let mut ctx = setup();
        let value: [u64; 3] = [VT_I4.into(), 0x5a5a_5a5a_0000_04d2, 0x5a5a_5a5a_5a5a_5a5a];
        ctx.memory.write::<[u64; 3]>(VAL, value);
        ctx.memory.write::<[u64; 3]>(DEST, [0; 3]);
        let args = [DEST.into(), VAL.into()];
        let copy = super::variant_ops::ordinal11_win64;
        assert_eq!(call_win64(&mut ctx, copy, &args) as u32, 0);
        assert_eq!(ctx.memory.read::<[u64; 3]>(DEST), value);

        ctx.memory.write::<u32>(REFERRED, 0x4d2);
        ctx.memory
            .write::<[u64; 3]>(VAL, [BY_REF_I4, REFERRED.into(), 0]);
        ctx.memory.write::<[u64; 3]>(DEST, [0; 3]);
        assert_eq!(call_win64(&mut ctx, copy, &args) as u32, 0);
        assert_eq!(ctx.memory.read::<u16>(DEST), VT_I4);
        assert_eq!(ctx.memory.read::<u32>(DEST + 8), 0x4d2);

        let above = 0x1_0000_0000 | u64::from(REFERRED);
        ctx.memory.write::<[u64; 3]>(VAL, [BY_REF_I4, above, 0]);
        ctx.memory.write::<[u64; 3]>(DEST, [0; 3]);
        assert_ne!(call_win64(&mut ctx, copy, &args) as u32, 0);
        assert_eq!(ctx.memory.read::<u32>(DEST + 8), 0);
    });
}
