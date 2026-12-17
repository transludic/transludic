//! SafeArrayCopy and the rest of the SAFEARRAY API (issue 2115's follow-up), ported from Wine's
//! dlls/oleaut32/tests/safearray.c: test_SafeArrayAllocDestroyDescriptor, test_SafeArrayCopy,
//! test_SafeArrayCopyData, test_SafeArrayDestroyData, test_SafeArrayRedim, the IID and
//! record parts of test_SafeArrayCreateEx and test_safearray's SafeArrayPtrOfIndex and
//! SafeArrayGetVartype checks. Wine's real-IRecordInfo cases are replaced by checks that they
//! are refused through faked!.

use super::tests_safearray::{
    IDX, OUT, SAB, VAL, live, set_bounds, setup, test_bstr, unknown_object,
};
use super::*;

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_POINTER: u32 = 0x8000_4003;
const E_UNEXPECTED: u32 = 0x8000_ffff;
const E_NOTIMPL: u32 = 0x8000_4001;
const DISP_E_ARRAYISLOCKED: u32 = 0x8002_000d;
const DISP_E_BADINDEX: u32 = 0x8002_000b;
const DISP_E_TYPEMISMATCH: u32 = 0x8002_0005;
const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_DISPATCH: u16 = 9;
const VT_VARIANT: u16 = 12;
const VT_UNKNOWN: u16 = 13;
const VT_UI1: u16 = 17;
const VT_INT: u16 = 22;
const VT_RECORD: u16 = 36;
const VT_ARRAY: u16 = 0x2000;
const VT_BYREF: u16 = 0x4000;
const FADF_HAVEVARTYPE: u16 = 0x80;
const FADF_CREATEVECTOR: u16 = 0x2000;
/// Wine's ignored_copy_features: FADF_AUTO, STATIC, EMBEDDED, FIXEDSIZE, CREATEVECTOR.
const IGNORED: [u16; 5] = [0x1, 0x2, 0x4, 0x10, 0x2000];
const PSA: u32 = 0x9700;
const GUID: u32 = 0x9780;

fn faked(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(_, area, w, _)| *area == "oleaut32" && w.starts_with(what))
}

fn feats(ctx: &Context, psa: u32) -> u16 {
    ctx.memory.read::<u16>(psa + 2)
}

/// Wine: test_SafeArrayAllocDestroyDescriptor.
#[test]
fn alloc_destroy_descriptor_as_wine() {
    in_own_process("alloc_destroy_descriptor_as_wine", || {
        let mut ctx = setup();
        assert_eq!(SafeArrayAllocDescriptor(&mut ctx, 0, PSA), E_INVALIDARG);
        assert_eq!(SafeArrayAllocDescriptor(&mut ctx, 65536, PSA), E_INVALIDARG);
        assert_eq!(SafeArrayAllocDescriptor(&mut ctx, 1, 0), E_POINTER);
        for dims in [5, 35, 3005] {
            assert_eq!(SafeArrayAllocDescriptor(&mut ctx, dims, PSA), S_OK);
            let sa = ctx.memory.read::<u32>(PSA);
            assert_eq!(SafeArrayGetDim(&mut ctx, sa), dims);
            assert_eq!(SafeArrayDestroyDescriptor(&mut ctx, sa), S_OK);
            assert!(!live(&ctx, sa - 16));
        }
        assert_eq!(
            SafeArrayAllocDescriptorEx(&mut ctx, VT_UI1, 0, PSA),
            E_INVALIDARG
        );
        assert_eq!(
            SafeArrayAllocDescriptorEx(&mut ctx, VT_UI1, 65536, PSA),
            E_INVALIDARG
        );
        assert_eq!(
            SafeArrayAllocDescriptorEx(&mut ctx, VT_UI1, 1, 0),
            E_POINTER
        );
        assert_eq!(SafeArrayAllocDescriptorEx(&mut ctx, 0xffff, 1, PSA), S_OK);
        let sa = ctx.memory.read::<u32>(PSA);
        ctx.memory.write::<[u32; 2]>(sa + 16, [0, 1]);
        assert_eq!(SafeArrayAllocData(&mut ctx, sa), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        // AllocDescriptorEx sets the type's features but no element feature (FADF_BSTR).
        assert_eq!(SafeArrayAllocDescriptorEx(&mut ctx, VT_BSTR, 1, PSA), S_OK);
        let sa = ctx.memory.read::<u32>(PSA);
        assert_eq!(feats(&ctx, sa), FADF_HAVEVARTYPE);
        assert_eq!(ctx.memory.read::<u32>(sa + 4), 4);
        assert_eq!(SafeArrayAllocData(&mut ctx, 0), E_INVALIDARG);
        assert_eq!(SafeArrayDestroyDescriptor(&mut ctx, 0), S_OK);
        assert_eq!(SafeArrayDestroyDescriptor(&mut ctx, sa), S_OK);
    });
}

/// Wine: test_SafeArrayCopy.
#[test]
fn copy_as_wine() {
    in_own_process("copy_as_wine", || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(10, 0)]);
        let sa = SafeArrayCreate(&mut ctx, VT_UI1, 1, SAB);
        assert_ne!(sa, 0);
        let data = ctx.memory.read::<u32>(sa + 12);
        ctx.memory.write::<[u8; 4]>(data, *b"abcd");
        // By reference: a shallow copy.
        ctx.memory.write::<u32>(PSA, sa);
        let vt = u32::from(VT_ARRAY | VT_BYREF | VT_UI1);
        ctx.memory.write::<[u32; 4]>(VAL, [vt, 0, PSA, 0]);
        ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);
        assert_eq!(VariantCopy(&mut ctx, OUT, VAL), S_OK);
        assert_eq!(ctx.memory.read::<[u32; 4]>(OUT), [vt, 0, PSA, 0], "shallow");
        // By value: a deep copy.
        let vt = u32::from(VT_ARRAY | VT_UI1);
        ctx.memory.write::<[u32; 4]>(VAL, [vt, 0, sa, 0]);
        ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);
        assert_eq!(VariantCopy(&mut ctx, OUT, VAL), S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), vt);
        let copy = ctx.memory.read::<u32>(OUT + 8);
        assert!(copy != 0 && copy != sa, "deep copy");
        let cdata = ctx.memory.read::<u32>(copy + 12);
        assert_ne!(cdata, data);
        assert_eq!(ctx.memory.read::<[u8; 4]>(cdata), *b"abcd");
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, copy), S_OK);

        assert_eq!(SafeArrayAllocDescriptor(&mut ctx, 1, PSA), S_OK);
        let sa = ctx.memory.read::<u32>(PSA);
        ctx.memory.write::<u32>(sa + 4, 16);
        assert_eq!(SafeArrayCopy(&mut ctx, sa, OUT), S_OK);
        let sa2 = ctx.memory.read::<u32>(OUT);
        assert!(sa2 != 0 && sa2 != sa);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa2), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);

        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(SafeArrayCopy(&mut ctx, 0, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert_eq!(SafeArrayCopy(&mut ctx, 0, 0), E_INVALIDARG);

        assert_eq!(SafeArrayAllocDescriptor(&mut ctx, 1, PSA), S_OK);
        let sa = ctx.memory.read::<u32>(PSA);
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(
            SafeArrayCopy(&mut ctx, sa, OUT),
            E_INVALIDARG,
            "cbElements 0"
        );
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert_eq!(feats(&ctx, sa), 0);
        ctx.memory.write::<u32>(sa + 4, 16);
        for f in IGNORED {
            ctx.memory.write::<u16>(sa + 2, f);
            assert_eq!(SafeArrayCopy(&mut ctx, sa, OUT), S_OK);
            let sa2 = ctx.memory.read::<u32>(OUT);
            assert_eq!(feats(&ctx, sa2), 0, "feature {f:#x} not copied");
            assert_eq!(SafeArrayDestroy(&mut ctx, sa2), S_OK);
        }
        ctx.memory.write::<u16>(sa + 2, 0);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);

        let sa = SafeArrayCreateVector(&mut ctx, VT_UI1, 0, 2);
        assert_eq!(feats(&ctx, sa), FADF_HAVEVARTYPE | FADF_CREATEVECTOR);
        assert_eq!(SafeArrayCopy(&mut ctx, sa, OUT), S_OK);
        let sa2 = ctx.memory.read::<u32>(OUT);
        assert_eq!(feats(&ctx, sa2), FADF_HAVEVARTYPE);
        assert_eq!(ctx.memory.read::<u32>(sa2 - 4), u32::from(VT_UI1));
        assert_eq!(SafeArrayDestroy(&mut ctx, sa2), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

/// Wine: test_SafeArrayCopyData (and SAFEARRAY_CopyData's BSTR and interface elements).
#[test]
fn copy_data_as_wine() {
    in_own_process("copy_data_as_wine", || {
        let mut ctx = setup();
        let bounds: Vec<(u32, i32)> = (0..4).map(|d| (d * 3 + 1, d as i32 * 2 + 2)).collect();
        let size: u32 = bounds.iter().map(|b| b.0).product();
        set_bounds(&mut ctx, &bounds);
        let sa = SafeArrayCreate(&mut ctx, VT_INT, 4, SAB);
        let sacopy = SafeArrayCreate(&mut ctx, VT_INT, 4, SAB);
        assert!(sa != 0 && sacopy != 0);
        let data = ctx.memory.read::<u32>(sa + 12);
        for i in 0..size {
            ctx.memory.write::<u32>(data + 4 * i, i);
        }
        assert_eq!(SafeArrayCopyData(&mut ctx, sa, sacopy), S_OK);
        let cdata = ctx.memory.read::<u32>(sacopy + 12);
        assert!((0..size).all(|i| ctx.memory.read::<u32>(cdata + 4 * i) == i));
        assert_eq!(SafeArrayCopyData(&mut ctx, 0, sacopy), E_INVALIDARG);
        assert_eq!(SafeArrayCopyData(&mut ctx, sa, 0), E_INVALIDARG);
        // rgsabound[0] (the last dimension) and rgsabound[3] (the first), bigger and smaller.
        for at in [sacopy + 16, sacopy + 16 + 24] {
            let n = ctx.memory.read::<u32>(at);
            for m in [n + 1, n - 1] {
                ctx.memory.write::<u32>(at, m);
                assert_eq!(SafeArrayCopyData(&mut ctx, sa, sacopy), E_INVALIDARG);
            }
            ctx.memory.write::<u32>(at, n);
        }
        assert_eq!(feats(&ctx, sacopy), FADF_HAVEVARTYPE);
        for f in IGNORED {
            ctx.memory.write::<u16>(sa + 2, FADF_HAVEVARTYPE | f);
            assert_eq!(SafeArrayCopyData(&mut ctx, sa, sacopy), S_OK);
            assert_eq!(feats(&ctx, sacopy), FADF_HAVEVARTYPE, "feature {f:#x}");
        }
        ctx.memory.write::<u16>(sa + 2, FADF_HAVEVARTYPE);
        assert_eq!(SafeArrayDestroy(&mut ctx, sacopy), S_OK);
        assert_eq!(SafeArrayCopy(&mut ctx, sa, OUT), S_OK);
        let sacopy = ctx.memory.read::<u32>(OUT);
        assert_eq!(SafeArrayGetElemsize(&mut ctx, sacopy), 4);
        assert_eq!(SafeArrayGetDim(&mut ctx, sacopy), 4);
        let cdata = ctx.memory.read::<u32>(sacopy + 12);
        assert!((0..size).all(|i| ctx.memory.read::<u32>(cdata + 4 * i) == i));
        assert_eq!(SafeArrayDestroy(&mut ctx, sacopy), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);

        // Vectors keep the target's FADF_CREATEVECTOR.
        let sa = SafeArrayCreateVector(&mut ctx, VT_UI1, 0, 2);
        let sacopy = SafeArrayCreateVector(&mut ctx, VT_UI1, 0, 2);
        assert_eq!(SafeArrayCopyData(&mut ctx, sa, sacopy), S_OK);
        assert_eq!(feats(&ctx, sacopy), FADF_HAVEVARTYPE | FADF_CREATEVECTOR);
        // Source data marked FADF_DATADELETED: E_INVALIDARG. After SafeArrayDestroyData the
        // vector has no data (pvData NULL, as Windows): nothing to copy, S_OK.
        ctx.memory.write::<u16>(sa + 2, feats(&ctx, sa) | 0x1000);
        assert_eq!(SafeArrayCopyData(&mut ctx, sa, sacopy), E_INVALIDARG);
        ctx.memory.write::<u16>(sa + 2, feats(&ctx, sa) & !0x1000);
        assert_eq!(SafeArrayDestroyData(&mut ctx, sa), S_OK);
        assert_eq!(SafeArrayCopyData(&mut ctx, sa, sacopy), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, sacopy), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);

        // BSTRs: new strings, the target's old ones freed; a copy onto itself keeps the text.
        set_bounds(&mut ctx, &[(1, 0)]);
        let sa = SafeArrayCreate(&mut ctx, VT_BSTR, 1, SAB);
        let sacopy = SafeArrayCreate(&mut ctx, VT_BSTR, 1, SAB);
        let b = test_bstr(&mut ctx);
        ctx.memory.write::<i32>(IDX, 0);
        assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, b), S_OK);
        assert_eq!(SafeArrayPutElement(&mut ctx, sacopy, IDX, b), S_OK);
        let old = ctx.memory.read::<u32>(ctx.memory.read::<u32>(sacopy + 12));
        assert_eq!(SafeArrayCopyData(&mut ctx, sa, sacopy), S_OK);
        let new = ctx.memory.read::<u32>(ctx.memory.read::<u32>(sacopy + 12));
        let src = ctx.memory.read::<u32>(ctx.memory.read::<u32>(sa + 12));
        assert!(new != src && new != 0);
        assert!(!live(&ctx, old - 4), "the target's old string freed");
        assert_eq!(ctx.memory.read::<[u8; 8]>(new), *b"T\0e\0s\0t\0");
        assert_eq!(SafeArrayCopyData(&mut ctx, sa, sa), S_OK);
        let again = ctx.memory.read::<u32>(ctx.memory.read::<u32>(sa + 12));
        assert_eq!(ctx.memory.read::<[u8; 8]>(again), *b"T\0e\0s\0t\0");
        assert_eq!(SafeArrayDestroy(&mut ctx, sacopy), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);

        // Interfaces: the new one AddRef'd, the old one Released; the IID copied.
        let (obj, calls) = unknown_object(&mut ctx);
        let sa = SafeArrayCreate(&mut ctx, VT_UNKNOWN, 1, SAB);
        let sacopy = SafeArrayCreate(&mut ctx, VT_UNKNOWN, 1, SAB);
        assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, obj), S_OK);
        assert_eq!(SafeArrayPutElement(&mut ctx, sacopy, IDX, obj), S_OK);
        ctx.memory.write::<[u8; 16]>(GUID, [7; 16]);
        assert_eq!(SafeArraySetIID(&mut ctx, sa, GUID), S_OK);
        calls.borrow_mut().clear();
        assert_eq!(SafeArrayCopyData(&mut ctx, sa, sacopy), S_OK);
        assert_eq!(*calls.borrow(), [("AddRef", obj), ("Release", obj)]);
        assert_eq!(ctx.memory.read::<[u8; 16]>(sacopy - 16), [7; 16]);
        assert_eq!(SafeArrayDestroy(&mut ctx, sacopy), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

/// Wine: test_SafeArrayDestroyData (and SafeArrayDestroyDescriptor's lock check).
#[test]
fn destroy_data_as_wine() {
    in_own_process("destroy_data_as_wine", || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(10, 0)]);
        let sa = SafeArrayCreate(&mut ctx, VT_INT, 1, SAB);
        let data = ctx.memory.read::<u32>(sa + 12);
        assert_eq!(SafeArrayLock(&mut ctx, sa), S_OK);
        assert_eq!(SafeArrayDestroyData(&mut ctx, sa), DISP_E_ARRAYISLOCKED);
        assert_eq!(
            SafeArrayDestroyDescriptor(&mut ctx, sa),
            DISP_E_ARRAYISLOCKED
        );
        assert_eq!(SafeArrayUnlock(&mut ctx, sa), S_OK);
        assert_eq!(SafeArrayDestroyData(&mut ctx, 0), E_INVALIDARG);
        assert_eq!(SafeArrayDestroyData(&mut ctx, sa), S_OK);
        assert_eq!(ctx.memory.read::<u32>(sa + 12), 0, "pvData NULL");
        assert!(!live(&ctx, data));
        assert_eq!(SafeArrayAllocData(&mut ctx, sa), S_OK);
        // A static array's data is zeroed and kept.
        let data = ctx.memory.read::<u32>(sa + 12);
        ctx.memory.write::<u32>(data, 0x1234);
        ctx.memory.write::<u16>(sa + 2, feats(&ctx, sa) | 0x2);
        assert_eq!(SafeArrayDestroyData(&mut ctx, sa), S_OK);
        assert_eq!(ctx.memory.read::<u32>(sa + 12), data);
        assert_eq!(ctx.memory.read::<u32>(data), 0);
        ctx.memory.write::<u16>(sa + 2, feats(&ctx, sa) & !0x2);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        // A vector's data isn't freed: as Windows (Wine's tests/safearray.c:1970-1973,
        // todo_wine), fFeatures is FADF_HAVEVARTYPE alone and pvData NULL.
        let sa = SafeArrayCreateVector(&mut ctx, VT_INT, 0, 10);
        assert_eq!(feats(&ctx, sa), FADF_CREATEVECTOR | FADF_HAVEVARTYPE);
        assert_eq!(SafeArrayDestroyData(&mut ctx, sa), S_OK);
        assert_eq!(feats(&ctx, sa), FADF_HAVEVARTYPE);
        assert_eq!(ctx.memory.read::<u32>(sa + 12), 0, "pvData NULL");
        assert!(live(&ctx, sa - 16), "the descriptor's block isn't freed");
        assert_eq!(SafeArrayDestroyDescriptor(&mut ctx, sa), S_OK);
        assert!(!live(&ctx, sa - 16));
    });
}

/// Wine: test_SafeArrayRedim (growing keeps the data and zero-fills; shrinking clears the cut
/// elements), and a vector's growth refused through faked!.
#[test]
fn redim_as_wine() {
    in_own_process("redim_as_wine", || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(4, 1), (3, 0)]);
        let sa = SafeArrayCreate(&mut ctx, VT_UI1, 2, SAB);
        let data = ctx.memory.read::<u32>(sa + 12);
        for i in 0..12 {
            ctx.memory.write::<u8>(data + i, i as u8 + 1);
        }
        assert_eq!(SafeArrayRedim(&mut ctx, 0, SAB), E_INVALIDARG);
        assert_eq!(SafeArrayRedim(&mut ctx, sa, 0), E_INVALIDARG);
        ctx.memory
            .write::<[u32; 2]>(SAB + 0x40, [5, (-2i32) as u32]);
        assert_eq!(SafeArrayRedim(&mut ctx, sa, SAB + 0x40), S_OK);
        assert_eq!(ctx.memory.read::<[u32; 2]>(sa + 16), [5, (-2i32) as u32]);
        let grown = ctx.memory.read::<u32>(sa + 12);
        assert!(!live(&ctx, data), "old data freed");
        assert!((0..12).all(|i| ctx.memory.read::<u8>(grown + i) == i as u8 + 1));
        assert!((12..20).all(|i| ctx.memory.read::<u8>(grown + i) == 0));
        assert_eq!(ctx.memory.read::<u32>(sa + 8), 0, "unlocked");
        // Locked or FADF_FIXEDSIZE: DISP_E_ARRAYISLOCKED.
        assert_eq!(SafeArrayLock(&mut ctx, sa), S_OK);
        assert_eq!(SafeArrayRedim(&mut ctx, sa, SAB), DISP_E_ARRAYISLOCKED);
        assert_eq!(SafeArrayUnlock(&mut ctx, sa), S_OK);
        ctx.memory.write::<u16>(sa + 2, feats(&ctx, sa) | 0x10);
        assert_eq!(SafeArrayRedim(&mut ctx, sa, SAB), DISP_E_ARRAYISLOCKED);
        ctx.memory.write::<u16>(sa + 2, feats(&ctx, sa) & !0x10);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);

        // Shrinking a BSTR array frees the strings past the new end.
        set_bounds(&mut ctx, &[(2, 0)]);
        let sa = SafeArrayCreate(&mut ctx, VT_BSTR, 1, SAB);
        let b = test_bstr(&mut ctx);
        for i in 0..2 {
            ctx.memory.write::<i32>(IDX, i);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, b), S_OK);
        }
        let data = ctx.memory.read::<u32>(sa + 12);
        let second = ctx.memory.read::<u32>(data + 4);
        ctx.memory.write::<[u32; 2]>(SAB + 0x40, [1, 0]);
        assert_eq!(SafeArrayRedim(&mut ctx, sa, SAB + 0x40), S_OK);
        assert!(!live(&ctx, second - 4), "the cut element freed");
        assert!(
            live(&ctx, ctx.memory.read::<u32>(data) - 4),
            "the kept one isn't"
        );
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);

        let sa = SafeArrayCreateVector(&mut ctx, VT_UI1, 0, 2);
        ctx.memory.write::<[u32; 2]>(SAB + 0x40, [4, 0]);
        assert_eq!(SafeArrayRedim(&mut ctx, sa, SAB + 0x40), E_NOTIMPL);
        assert!(faked("SafeArrayRedim: a vector isn't grown"));
        assert_eq!(ctx.memory.read::<u32>(sa + 16), 2, "unchanged");
        ctx.memory.write::<[u32; 2]>(SAB + 0x40, [1, 0]);
        assert_eq!(
            SafeArrayRedim(&mut ctx, sa, SAB + 0x40),
            S_OK,
            "shrinking is fine"
        );
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

/// Wine: test_safearray's SafeArrayPtrOfIndex checks: the address of an element, without a
/// lock; DISP_E_BADINDEX outside a dimension; E_INVALIDARG for a NULL argument.
#[test]
fn ptr_of_index_as_wine() {
    in_own_process("ptr_of_index_as_wine", || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(2, 1), (3, 0)]);
        let sa = SafeArrayCreate(&mut ctx, VT_I4, 2, SAB);
        let data = ctx.memory.read::<u32>(sa + 12);
        ctx.memory.write::<[i32; 2]>(IDX, [2, 1]);
        assert_eq!(SafeArrayPtrOfIndex(&mut ctx, sa, IDX, OUT), S_OK);
        // Cell (2 - 1) + (1 - 0) * 2 = 3.
        assert_eq!(ctx.memory.read::<u32>(OUT), data + 12);
        assert_eq!(ctx.memory.read::<u32>(sa + 8), 0, "no lock");
        ctx.memory.write::<[i32; 2]>(IDX, [3, 0]);
        assert_eq!(SafeArrayPtrOfIndex(&mut ctx, sa, IDX, OUT), DISP_E_BADINDEX);
        assert_eq!(SafeArrayPtrOfIndex(&mut ctx, 0, IDX, OUT), E_INVALIDARG);
        assert_eq!(SafeArrayPtrOfIndex(&mut ctx, sa, 0, OUT), E_INVALIDARG);
        assert_eq!(SafeArrayPtrOfIndex(&mut ctx, sa, IDX, 0), E_INVALIDARG);
        assert_eq!(ordinal148(&mut ctx, sa, IDX, 0), E_INVALIDARG);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

/// Wine: test_safearray's SafeArrayGetVartype checks and test_SafeArrayCreateEx's IID part:
/// GetVartype from the features or the hidden VARTYPE; Set/GetIID on interface arrays only;
/// CreateEx/CreateVectorEx store pvExtra as the IID.
#[test]
fn vartype_and_iid_as_wine() {
    in_own_process("vartype_and_iid_as_wine", || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(1, 0)]);
        for vt in [VT_I4, VT_BSTR, VT_VARIANT, VT_UNKNOWN, VT_DISPATCH] {
            let sa = SafeArrayCreate(&mut ctx, vt, 1, SAB);
            assert_eq!(SafeArrayGetVartype(&mut ctx, sa, OUT), S_OK);
            assert_eq!(ctx.memory.read::<u16>(OUT), vt);
            let copy_vt = SafeArrayCopy(&mut ctx, sa, PSA);
            assert_eq!(copy_vt, S_OK);
            let copy = ctx.memory.read::<u32>(PSA);
            assert_eq!(SafeArrayGetVartype(&mut ctx, copy, OUT), S_OK);
            assert_eq!(ctx.memory.read::<u16>(OUT), vt, "the copy's type");
            assert_eq!(feats(&ctx, copy), feats(&ctx, sa), "the copy's features");
            assert_eq!(SafeArrayDestroy(&mut ctx, copy), S_OK);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        }
        assert_eq!(SafeArrayGetVartype(&mut ctx, 0, OUT), E_INVALIDARG);
        assert_eq!(SafeArrayAllocDescriptor(&mut ctx, 1, PSA), S_OK);
        let bare = ctx.memory.read::<u32>(PSA);
        assert_eq!(SafeArrayGetVartype(&mut ctx, bare, OUT), E_INVALIDARG);
        assert_eq!(SafeArraySetIID(&mut ctx, bare, GUID), E_INVALIDARG);
        assert_eq!(SafeArrayGetIID(&mut ctx, bare, OUT), E_INVALIDARG);
        assert_eq!(SafeArrayDestroyDescriptor(&mut ctx, bare), S_OK);

        ctx.memory.write::<[u8; 16]>(GUID, [9; 16]);
        let sa = SafeArrayCreateEx(&mut ctx, VT_UNKNOWN, 1, SAB, GUID);
        assert_ne!(sa, 0);
        assert_eq!(SafeArrayGetIID(&mut ctx, sa, OUT), S_OK);
        assert_eq!(ctx.memory.read::<[u8; 16]>(OUT), [9; 16]);
        assert_eq!(SafeArrayGetIID(&mut ctx, sa, 0), E_INVALIDARG);
        assert_eq!(SafeArraySetIID(&mut ctx, sa, 0), E_INVALIDARG);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        let sa = SafeArrayCreateVectorEx(&mut ctx, VT_DISPATCH, 0, 1, GUID);
        assert_eq!(ctx.memory.read::<[u8; 16]>(sa - 16), [9; 16]);
        assert_ne!(feats(&ctx, sa) & 0x400, 0, "FADF_DISPATCH");
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        // A plain type ignores pvExtra.
        let sa = SafeArrayCreateEx(&mut ctx, VT_I4, 1, SAB, GUID);
        assert_eq!(feats(&ctx, sa), FADF_HAVEVARTYPE);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

/// Wine: test_SafeArrayCreateEx's record part. The IRecordInfo pointer is stored, AddRef'd and
/// Released as Wine does; creating a record array with one is refused through faked!.
#[test]
fn record_info_and_refused_record_create() {
    in_own_process("record_info_and_refused_record_create", || {
        let mut ctx = setup();
        let (rec, calls) = unknown_object(&mut ctx);
        set_bounds(&mut ctx, &[(2, 0)]);
        assert_eq!(SafeArrayCreateEx(&mut ctx, VT_RECORD, 1, SAB, 0), 0);
        assert_eq!(SafeArrayCreateVectorEx(&mut ctx, VT_RECORD, 0, 2, 0), 0);
        assert!(!faked("SafeArrayCreateEx/CreateVectorEx"));
        assert_eq!(SafeArrayCreateEx(&mut ctx, VT_RECORD, 1, SAB, rec), 0);
        assert_eq!(SafeArrayCreateVectorEx(&mut ctx, VT_RECORD, 0, 2, rec), 0);
        assert!(faked(
            "SafeArrayCreateEx/CreateVectorEx: a VT_RECORD array with an IRecordInfo"
        ));
        assert!(
            calls.borrow().is_empty(),
            "nothing called on the IRecordInfo"
        );

        assert_eq!(
            SafeArrayAllocDescriptorEx(&mut ctx, VT_RECORD, 1, PSA),
            S_OK
        );
        let sa = ctx.memory.read::<u32>(PSA);
        assert_eq!(feats(&ctx, sa), 0x20, "FADF_RECORD");
        assert_eq!(SafeArrayGetVartype(&mut ctx, sa, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u16>(OUT), VT_RECORD);
        assert_eq!(SafeArraySetRecordInfo(&mut ctx, sa, rec), S_OK);
        assert_eq!(*calls.borrow(), [("AddRef", rec)]);
        assert_eq!(SafeArrayGetRecordInfo(&mut ctx, sa, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), rec);
        assert_eq!(calls.borrow()[1], ("AddRef", rec));
        assert_eq!(SafeArrayGetRecordInfo(&mut ctx, sa, 0), E_INVALIDARG);
        assert_eq!(SafeArrayDestroyDescriptor(&mut ctx, sa), S_OK);
        assert_eq!(
            calls.borrow()[2],
            ("Release", rec),
            "released with the descriptor"
        );
        // Not a record array: E_INVALIDARG.
        let sa = SafeArrayCreate(&mut ctx, VT_I4, 1, SAB);
        assert_eq!(SafeArraySetRecordInfo(&mut ctx, sa, rec), E_INVALIDARG);
        assert_eq!(SafeArrayGetRecordInfo(&mut ctx, sa, OUT), E_INVALIDARG);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

/// A VARIANT array of `n` elements, each holding the array itself.
fn self_containing(ctx: &mut Context, n: u32) -> u32 {
    set_bounds(ctx, &[(n, 0)]);
    let sa = SafeArrayCreate(ctx, VT_VARIANT, 1, SAB);
    let data = ctx.memory.read::<u32>(sa + 12);
    let vt = u32::from(VT_ARRAY | VT_VARIANT);
    for i in 0..n {
        ctx.memory.write::<[u32; 4]>(data + 16 * i, [vt, 0, sa, 0]);
    }
    sa
}

/// An array that contains itself (VARIANT elements holding the array), with 1, 2 and 3 such
/// elements: Wine's SafeArrayCopy recurses until the stack overflows (and fans out, N^depth
/// copies); here the copy of an array inside its own copy is refused through faked!, so the
/// copy is one level deep and each element holds a NULL array.
#[test]
fn self_containing_copy_refused() {
    in_own_process("self_containing_copy_refused", || {
        let mut ctx = setup();
        for n in 1..=3 {
            let sa = self_containing(&mut ctx, n);
            assert_eq!(SafeArrayCopy(&mut ctx, sa, OUT), S_OK);
            assert!(faked(
                "SafeArrayCopy/CopyData: an array already being copied or destroyed"
            ));
            let copy = ctx.memory.read::<u32>(OUT);
            assert!(copy != 0 && copy != sa);
            let data = ctx.memory.read::<u32>(copy + 12);
            for i in 0..n {
                let elem = ctx.memory.read::<[u32; 4]>(data + 16 * i);
                assert_eq!(elem[0], u32::from(VT_ARRAY | VT_VARIANT));
                assert_eq!(elem[2], 0, "element {i} of {n} holds no array");
            }
            assert_eq!(SafeArrayDestroy(&mut ctx, copy), S_OK);
            // SafeArrayCopyData from it into another array: each element's copy of the source
            // is refused the same way.
            let sb = SafeArrayCreate(&mut ctx, VT_VARIANT, 1, SAB);
            assert_eq!(SafeArrayCopyData(&mut ctx, sa, sb), S_OK);
            let data = ctx.memory.read::<u32>(sb + 12);
            for i in 0..n {
                assert_eq!(ctx.memory.read::<u32>(data + 16 * i + 8), 0);
            }
            assert_eq!(SafeArrayDestroy(&mut ctx, sb), S_OK);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        }
    });
}

/// SafeArrayCopy nested past 64 distinct arrays (each holding the next): refused through
/// faked! below the 64th copy, which holds a NULL array.
#[test]
fn copy_nested_past_64_refused() {
    in_own_process("copy_nested_past_64_refused", || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(1, 0)]);
        let arrays: Vec<u32> = (0..66)
            .map(|_| SafeArrayCreate(&mut ctx, VT_VARIANT, 1, SAB))
            .collect();
        let vt = u32::from(VT_ARRAY | VT_VARIANT);
        for pair in arrays.windows(2) {
            let data = ctx.memory.read::<u32>(pair[0] + 12);
            ctx.memory.write::<[u32; 4]>(data, [vt, 0, pair[1], 0]);
        }
        assert_eq!(SafeArrayCopy(&mut ctx, arrays[0], OUT), S_OK);
        assert!(faked("SafeArrayCopy: arrays nested past 64 deep"));
        let top = ctx.memory.read::<u32>(OUT);
        let (mut copy, mut depth) = (top, 0);
        while copy != 0 {
            assert!(!arrays.contains(&copy));
            depth += 1;
            copy = ctx
                .memory
                .read::<u32>(ctx.memory.read::<u32>(copy + 12) + 8);
        }
        assert_eq!(depth, 64);
        assert_eq!(SafeArrayDestroy(&mut ctx, top), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, arrays[0]), S_OK);
        assert!(arrays.iter().all(|&a| !live(&ctx, a - 16)), "all freed");
    });
}

/// Destroying an array that contains itself (through SafeArrayDestroy, SafeArrayDestroyData
/// and VariantClear): Wine recurses until the stack overflows; here the inner destroy is
/// refused through faked! and the outer one frees the array once.
#[test]
fn self_containing_destroy_refused() {
    in_own_process("self_containing_destroy_refused", || {
        let mut ctx = setup();
        for n in 1..=3 {
            let sa = self_containing(&mut ctx, n);
            let data = ctx.memory.read::<u32>(sa + 12);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            assert!(faked(
                "SafeArrayDestroy/DestroyData/DestroyDescriptor: an array already being copied or destroyed"
            ));
            assert!(!live(&ctx, data) && !live(&ctx, sa - 16), "freed once");

            let sa = self_containing(&mut ctx, n);
            let data = ctx.memory.read::<u32>(sa + 12);
            assert_eq!(SafeArrayDestroyData(&mut ctx, sa), S_OK);
            assert!(!live(&ctx, data));
            assert_eq!(ctx.memory.read::<u32>(sa + 12), 0);
            assert_eq!(SafeArrayDestroyDescriptor(&mut ctx, sa), S_OK);
            assert!(!live(&ctx, sa - 16));

            let sa = self_containing(&mut ctx, n);
            let data = ctx.memory.read::<u32>(sa + 12);
            let vt = u32::from(VT_ARRAY | VT_VARIANT);
            ctx.memory.write::<[u32; 4]>(VAL, [vt, 0, sa, 0]);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            assert_eq!(ctx.memory.read::<u16>(VAL), 0, "VT_EMPTY");
            assert!(!live(&ctx, data) && !live(&ctx, sa - 16));
        }
    });
}

/// SafeArrayRedim doesn't grow an array whose data isn't its own process heap block: an
/// FADF_STATIC, FADF_EMBEDDED or FADF_AUTO one, or a pvData the program set. Wine frees the
/// old pvData anyway (safearray.c SafeArrayRedim); refused through faked!, nothing changed.
#[test]
fn redim_foreign_data_refused() {
    in_own_process("redim_foreign_data_refused", || {
        let mut ctx = setup();
        ctx.memory.write::<[u32; 2]>(SAB + 0x40, [4, 0]);
        for flag in [0x2u16, 0x4, 0x1, 0] {
            set_bounds(&mut ctx, &[(2, 0)]);
            let sa = SafeArrayCreate(&mut ctx, VT_UI1, 1, SAB);
            let own = ctx.memory.read::<u32>(sa + 12);
            let data = if flag == 0 {
                ctx.memory.write::<u32>(sa + 12, 0x9800);
                0x9800
            } else {
                ctx.memory.write::<u16>(sa + 2, feats(&ctx, sa) | flag);
                own
            };
            assert_eq!(
                SafeArrayRedim(&mut ctx, sa, SAB + 0x40),
                E_NOTIMPL,
                "flag {flag:#x}"
            );
            assert!(faked(
                "SafeArrayRedim: an array whose data isn't its own heap block"
            ));
            assert_eq!(ctx.memory.read::<u32>(sa + 12), data, "pvData kept");
            assert_eq!(ctx.memory.read::<u32>(sa + 16), 2, "bound kept");
            assert_eq!(ctx.memory.read::<u32>(sa + 8), 0, "unlocked");
            assert!(live(&ctx, own), "the data isn't freed");
            ctx.memory.write::<u32>(sa + 12, own);
            ctx.memory.write::<u16>(sa + 2, feats(&ctx, sa) & !flag);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        }
    });
}

/// SafeArrayCopy of a BSTR array whose second string can't be copied (a length past 2 GB:
/// SysAllocStringByteLen is NULL): E_OUTOFMEMORY, and the first string's copy is freed with
/// the half-made array (Wine leaks it), so the heap's use is as before.
#[test]
fn copy_bstr_out_of_memory_frees_copies() {
    in_own_process("copy_bstr_out_of_memory_frees_copies", || {
        let mut ctx = setup();
        // Two BSTRs outside the heap: "ab" at 0x9804, and one claiming 0x8000_0000 bytes.
        ctx.memory.write::<u32>(0x9800, 4);
        ctx.memory
            .write::<[u8; 6]>(0x9804, [b'a', 0, b'b', 0, 0, 0]);
        ctx.memory.write::<u32>(0x9840, 0x8000_0000);
        set_bounds(&mut ctx, &[(2, 0)]);
        let sa = SafeArrayCreate(&mut ctx, VT_BSTR, 1, SAB);
        let data = ctx.memory.read::<u32>(sa + 12);
        ctx.memory.write::<[u32; 2]>(data, [0x9804, 0x9844]);
        let used = || {
            let (size, free, _) = crate::kernel32::lock().process_heap.stats();
            size - free
        };
        let before = used();
        assert_eq!(SafeArrayCopy(&mut ctx, sa, OUT), 0x8007_000e);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert_eq!(used(), before, "nothing left allocated");
        ctx.memory.write::<[u32; 2]>(data, [0, 0]);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

/// SafeArrayCopy and SafeArrayCopyData of a record array (FADF_RECORD, no real IRecordInfo):
/// refused through faked!, E_NOTIMPL, *ppsaOut NULL, nothing called on the hidden DWORD.
#[test]
fn record_copy_refused_as_faked() {
    in_own_process("record_copy_refused_as_faked", || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(2, 0)]);
        let sa = SafeArrayCreate(&mut ctx, VT_UI1, 1, SAB);
        let sb = SafeArrayCreate(&mut ctx, VT_UI1, 1, SAB);
        for a in [sa, sb] {
            ctx.memory.write::<u16>(a + 2, 0x20); // FADF_RECORD
        }
        assert_eq!(SafeArrayCopy(&mut ctx, sa, OUT), E_NOTIMPL);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert!(faked(
            "SafeArray: a VT_RECORD array's elements aren't copied"
        ));
        assert_eq!(SafeArrayCopyData(&mut ctx, sa, sb), E_NOTIMPL);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        assert_eq!(SafeArrayDestroy(&mut ctx, sb), S_OK);
        assert!(!faked("a COM object whose vtable"), "psa-4 not called");
    });
}

/// Review round 2 of issue 2115: GetElement checks its write of a NULL BSTR element;
/// AccessData returns the lock's own error; the uncountable-elements warning names its caller.
#[test]
fn review_round2() {
    in_own_process("review_round2", || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(1, 0)]);
        let sa = SafeArrayCreate(&mut ctx, VT_BSTR, 1, SAB);
        ctx.memory.write::<i32>(IDX, 0);
        assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, 0x10), E_INVALIDARG);
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        // The lock fails at 65535 locks: E_UNEXPECTED, from AccessData whether or not its
        // *ppvData is writable.
        ctx.memory.write::<u32>(sa + 8, 0xffff);
        assert_eq!(SafeArrayAccessData(&mut ctx, sa, OUT), E_UNEXPECTED);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert_eq!(SafeArrayAccessData(&mut ctx, sa, 0x10), E_UNEXPECTED);
        assert_eq!(ctx.memory.read::<u32>(sa + 8), 0xffff);
        ctx.memory.write::<u32>(sa + 8, 0);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

/// VariantChangeTypeEx converts nothing here (DISP_E_TYPEMISMATCH, its own faked!); by name
/// and as ordinal 147.
#[test]
fn change_type_ex_refused_as_faked() {
    in_own_process("change_type_ex_refused_as_faked", || {
        let mut ctx = setup();
        ctx.memory
            .write::<[u32; 4]>(VAL, [u32::from(VT_I4), 0, 5, 0]);
        ctx.memory.write::<[u32; 4]>(OUT, [0; 4]);
        assert_eq!(
            VariantChangeTypeEx(&mut ctx, OUT, VAL, 0, 0, VT_BSTR),
            DISP_E_TYPEMISMATCH
        );
        assert_eq!(
            ordinal147(&mut ctx, OUT, VAL, 0, 0, VT_BSTR),
            DISP_E_TYPEMISMATCH
        );
        assert!(faked("VariantChangeTypeEx: no conversions"));
    });
}

/// The new exports by ordinal are the same functions (dlls/oleaut32/oleaut32.spec).
#[test]
fn new_ordinals_as_named() {
    in_own_process("new_ordinals_as_named", || {
        let mut ctx = setup();
        assert_eq!(ordinal36(&mut ctx, 0, PSA), E_INVALIDARG);
        assert_eq!(ordinal41(&mut ctx, VT_I4, 1, 0), E_POINTER);
        assert_eq!(ordinal37(&mut ctx, 0), E_INVALIDARG);
        assert_eq!(ordinal38(&mut ctx, 0), S_OK);
        assert_eq!(ordinal39(&mut ctx, 0), E_INVALIDARG);
        assert_eq!(ordinal40(&mut ctx, 0, SAB), E_INVALIDARG);
        assert_eq!(ordinal44(&mut ctx, 0, 0), E_INVALIDARG);
        assert_eq!(ordinal45(&mut ctx, 0, OUT), E_INVALIDARG);
        assert_eq!(ordinal57(&mut ctx, 0, GUID), E_INVALIDARG);
        assert_eq!(ordinal67(&mut ctx, 0, OUT), E_INVALIDARG);
        assert_eq!(ordinal77(&mut ctx, 0, OUT), E_INVALIDARG);
        assert_eq!(ordinal412(&mut ctx, 0, 0), E_INVALIDARG);
        assert_eq!(ordinal27(&mut ctx, 0, 0), E_INVALIDARG);
        set_bounds(&mut ctx, &[(1, 0)]);
        let sa = ordinal42(&mut ctx, VT_I4, 1, SAB, 0);
        assert_ne!(sa, 0);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        let sa = ordinal43(&mut ctx, VT_I4, 0, 1, 0);
        assert_ne!(sa, 0);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

fn in_own_process(name: &str, f: impl FnOnce()) {
    crate::test_util::in_own_process(&format!("{}::{name}", module_path!()), f);
}
