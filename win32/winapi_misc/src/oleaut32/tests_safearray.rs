//! SAFEARRAY tests (issue 2115), ported from Wine's dlls/oleaut32/tests/safearray.c:
//! test_SafeArrayCreateLockDestroy, test_VectorCreateLockDestroy, test_LockUnlock,
//! test_SafeArrayGetPutElement (its plain 4-dimension part), test_SafeArrayGetPutElement_BSTR,
//! _IUnknown and _VARIANT, test_safearray_layout (the IID and VARTYPE fields) and the bounds
//! checks of test_safearray. Wine's SafeArraySetIID/GetVartype/DestroyData calls (not exported
//! here) are replaced by reads of fFeatures and the hidden bytes; the record cases (no
//! SafeArrayCreateEx here) by a check that a program-built record array is refused (faked!).

use super::*;
use crate::test_util::{
    CALLBACK_1, CALLBACK_2, CALLBACK_3, ON_CALLBACK, context_with, in_own_process,
};

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_UNEXPECTED: u32 = 0x8000_ffff;
const DISP_E_BADINDEX: u32 = 0x8002_000b;
const DISP_E_ARRAYISLOCKED: u32 = 0x8002_000d;
const VT_I4: u16 = 3;
const VT_UI1: u16 = 17;
const VT_INT: u16 = 22;
const VT_BSTR: u16 = 8;
const VT_VARIANT: u16 = 12;
const VT_UNKNOWN: u16 = 13;
const VT_DISPATCH: u16 = 9;
const VT_RECORD: u16 = 36;
const VT_CLSID: u16 = 72;

// Scratch guest memory, clear of the test callbacks (0x1100..0x2900) and the stack (below
// 0x8000); the heap from 0x10000.
pub(super) const SAB: u32 = 0x9000;
pub(super) const IDX: u32 = 0x9100;
pub(super) const VAL: u32 = 0x9200;
pub(super) const OUT: u32 = 0x9300;

pub(super) fn setup() -> Context {
    let ctx = context_with(0x40000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x30000);
    ctx
}

pub(super) fn set_bounds(ctx: &mut Context, b: &[(u32, i32)]) {
    for (i, &(c, l)) in b.iter().enumerate() {
        ctx.memory.write::<u32>(SAB + 8 * i as u32, c);
        ctx.memory.write::<i32>(SAB + 8 * i as u32 + 4, l);
    }
}

fn features(ctx: &Context, psa: u32) -> u16 {
    ctx.memory.read::<u16>(psa + 2)
}

/// The element size Wine's test expects (its SAFEARRAY_GetVTSize, with VT_I8/UI8 and
/// VT_INT_PTR/UINT_PTR present as on Wine).
fn wine_test_size(vt: u16) -> u32 {
    match vt {
        16 | 17 => 1,
        11 | 2 | 18 => 2,
        3 | 19 | 4 | 10 => 4,
        5 | 20 | 21 => 8,
        22 | 23 | 37 | 38 => 4,
        6 | 7 => 8,
        8 | 9 | 13 => 4,
        12 | 14 => 16,
        _ => 0,
    }
}

#[test]
fn create_lock_destroy_as_wine() {
    in_own_process(
        concat!(module_path!(), "::create_lock_destroy_as_wine"),
        || {
            let mut ctx = setup();
            set_bounds(&mut ctx, &[(8, 0); 4]);
            // "Max bounds didn't fail"; no bounds or 0 dimensions are NULL too.
            assert_eq!(SafeArrayCreate(&mut ctx, VT_UI1, 65536, SAB), 0);
            assert_eq!(SafeArrayCreate(&mut ctx, VT_UI1, 1, 0), 0);
            assert_eq!(SafeArrayCreate(&mut ctx, VT_UI1, 0, SAB), 0);
            for dims in 1..4u32 {
                for vt in 0..VT_CLSID {
                    let len = wine_test_size(vt);
                    let sa = SafeArrayCreate(&mut ctx, vt, dims, SAB);
                    if vt == VT_RECORD || len == 0 {
                        assert_eq!(sa, 0, "VARTYPE {vt} (@{dims} dimensions) succeeded");
                        continue;
                    }
                    assert_ne!(sa, 0, "VARTYPE {vt} (@{dims} dimensions) failed");
                    assert_eq!(SafeArrayGetDim(&mut ctx, sa), dims);
                    assert_eq!(SafeArrayGetElemsize(&mut ctx, sa), len);
                    let f = features(&ctx, sa);
                    if vt != VT_UNKNOWN && vt != VT_DISPATCH {
                        assert_eq!(f & 0x40, 0, "non-interface FADF_HAVEIID");
                        assert_ne!(f & 0x80, 0, "FADF_HAVEVARTYPE");
                        assert_eq!(ctx.memory.read::<u32>(sa - 4), u32::from(vt));
                    } else {
                        assert_ne!(f & 0x40, 0, "interface FADF_HAVEIID");
                        assert_eq!(f & 0x80, 0, "interface FADF_HAVEVARTYPE");
                    }
                    assert_eq!(SafeArrayLock(&mut ctx, sa), S_OK);
                    assert_eq!(SafeArrayDestroy(&mut ctx, sa), DISP_E_ARRAYISLOCKED);
                    assert_eq!(SafeArrayUnlock(&mut ctx, sa), S_OK);
                    assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
                }
            }
            // The element features SAFEARRAY_Create adds.
            for (vt, flag) in [
                (VT_BSTR, 0x100),
                (VT_UNKNOWN, 0x200),
                (VT_DISPATCH, 0x400),
                (VT_VARIANT, 0x800),
            ] {
                let sa = SafeArrayCreate(&mut ctx, vt, 1, SAB);
                assert_ne!(features(&ctx, sa) & flag, 0, "vt {vt}");
                assert_eq!(features(&ctx, sa) & 0x2000, 0, "not a vector");
                assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            }
            assert_eq!(SafeArrayDestroy(&mut ctx, 0), S_OK);
        },
    );
}

#[test]
fn vector_create_lock_destroy_as_wine() {
    in_own_process(
        concat!(module_path!(), "::vector_create_lock_destroy_as_wine"),
        || {
            let mut ctx = setup();
            let sa = SafeArrayCreateVector(&mut ctx, VT_UI1, 0, 0);
            assert_ne!(sa, 0, "SACV with 0 elements failed");
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            for element in (1..=101u32).step_by(10) {
                for vt in 0..VT_CLSID {
                    let len = wine_test_size(vt);
                    let sa = SafeArrayCreateVector(&mut ctx, vt, 0, element);
                    if vt == VT_RECORD || len == 0 {
                        assert_eq!(sa, 0, "VARTYPE {vt} (@{element} elements) succeeded");
                        continue;
                    }
                    assert_ne!(sa, 0, "VARTYPE {vt} (@{element} elements) failed");
                    assert_eq!(SafeArrayGetDim(&mut ctx, sa), 1);
                    assert_eq!(SafeArrayGetElemsize(&mut ctx, sa), len);
                    // Wine: FADF_CREATEVECTOR, the data right after the 24-byte descriptor.
                    assert_ne!(features(&ctx, sa) & 0x2000, 0);
                    assert_eq!(ctx.memory.read::<u32>(sa + 12), sa + 24);
                    assert_eq!(SafeArrayLock(&mut ctx, sa), S_OK);
                    assert_eq!(SafeArrayUnlock(&mut ctx, sa), S_OK);
                    assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
                }
            }
        },
    );
}

#[test]
fn lock_unlock_as_wine() {
    in_own_process(concat!(module_path!(), "::lock_unlock_as_wine"), || {
        let mut ctx = setup();
        assert_eq!(SafeArrayLock(&mut ctx, 0), E_INVALIDARG);
        assert_eq!(SafeArrayUnlock(&mut ctx, 0), E_INVALIDARG);
        set_bounds(&mut ctx, &[(8, 0); 4]);
        for vector in [false, true] {
            let sa = if vector {
                SafeArrayCreateVector(&mut ctx, VT_UI1, 0, 100)
            } else {
                SafeArrayCreate(&mut ctx, VT_UI1, 4, SAB)
            };
            assert_ne!(sa, 0);
            assert_eq!(SafeArrayUnlock(&mut ctx, sa), E_UNEXPECTED);
            let mut count = 0;
            let hr = loop {
                let hr = SafeArrayLock(&mut ctx, sa);
                if hr != S_OK {
                    break hr;
                }
                count += 1;
            };
            assert_eq!((count, hr), (65535, E_UNEXPECTED), "vector {vector}");
            let hr = loop {
                let hr = SafeArrayUnlock(&mut ctx, sa);
                if hr != S_OK {
                    break hr;
                }
                count -= 1;
            };
            assert_eq!((count, hr), (0, E_UNEXPECTED), "vector {vector}");
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        }
    });
}

/// test_safearray's bound checks: GetLBound/GetUBound per dimension (1 is the first), 0 or
/// past cDims DISP_E_BADINDEX, NULL arguments E_INVALIDARG; AccessData locks and gives pvData.
#[test]
fn bounds_and_access_as_wine() {
    in_own_process(
        concat!(module_path!(), "::bounds_and_access_as_wine"),
        || {
            let mut ctx = setup();
            set_bounds(&mut ctx, &[(0, 42)]);
            // A 0-sized dimension is allowed (Windows; safearray.c:403-410).
            let sa = SafeArrayCreate(&mut ctx, VT_I4, 1, SAB);
            assert_ne!(sa, 0, "SAC(VT_I4,1,[0,0]) failed");
            assert_eq!(SafeArrayGetLBound(&mut ctx, sa, 1, OUT), S_OK);
            assert_eq!(ctx.memory.read::<i32>(OUT), 42);
            assert_eq!(SafeArrayGetUBound(&mut ctx, sa, 1, OUT), S_OK);
            assert_eq!(ctx.memory.read::<i32>(OUT), 41);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);

            set_bounds(&mut ctx, &[(3, 1), (5, -2)]);
            let sa = SafeArrayCreate(&mut ctx, VT_I4, 2, SAB);
            assert_ne!(sa, 0);
            // Stored last dimension first.
            assert_eq!(
                ctx.memory.read::<[u32; 4]>(sa + 16),
                [5, -2i32 as u32, 3, 1]
            );
            assert_eq!(SafeArrayGetLBound(&mut ctx, sa, 1, OUT), S_OK);
            assert_eq!(ctx.memory.read::<i32>(OUT), 1);
            assert_eq!(SafeArrayGetUBound(&mut ctx, sa, 1, OUT), S_OK);
            assert_eq!(ctx.memory.read::<i32>(OUT), 3);
            assert_eq!(SafeArrayGetLBound(&mut ctx, sa, 2, OUT), S_OK);
            assert_eq!(ctx.memory.read::<i32>(OUT), -2);
            assert_eq!(SafeArrayGetUBound(&mut ctx, sa, 2, OUT), S_OK);
            assert_eq!(ctx.memory.read::<i32>(OUT), 2);
            assert_eq!(SafeArrayGetUBound(&mut ctx, sa, 0, OUT), DISP_E_BADINDEX);
            assert_eq!(SafeArrayGetLBound(&mut ctx, sa, 3, OUT), DISP_E_BADINDEX);
            assert_eq!(SafeArrayGetLBound(&mut ctx, sa, 1, 0), E_INVALIDARG);
            assert_eq!(SafeArrayGetUBound(&mut ctx, 0, 1, OUT), E_INVALIDARG);
            assert_eq!(SafeArrayGetDim(&mut ctx, 0), 0);
            assert_eq!(SafeArrayGetElemsize(&mut ctx, 0), 0);

            assert_eq!(SafeArrayAccessData(&mut ctx, 0, OUT), E_INVALIDARG);
            assert_eq!(SafeArrayAccessData(&mut ctx, sa, 0), E_INVALIDARG);
            assert_eq!(SafeArrayAccessData(&mut ctx, sa, OUT), S_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), ctx.memory.read::<u32>(sa + 12));
            assert_eq!(ctx.memory.read::<u32>(sa + 8), 1, "locked once");
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), DISP_E_ARRAYISLOCKED);
            assert_eq!(SafeArrayUnaccessData(&mut ctx, sa), S_OK);
            assert_eq!(SafeArrayUnaccessData(&mut ctx, sa), E_UNEXPECTED);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        },
    );
}

/// test_safearray_layout: the IID before an interface array, the VARTYPE DWORD before others.
#[test]
fn layout_as_wine() {
    in_own_process(concat!(module_path!(), "::layout_as_wine"), || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(10, 0)]);
        let sa = SafeArrayCreate(&mut ctx, VT_UNKNOWN, 1, SAB);
        assert_ne!(sa, 0);
        assert_eq!(
            ctx.memory.read::<[u8; 16]>(sa - 16),
            [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46],
            "IID_IUnknown"
        );
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        let sa = SafeArrayCreate(&mut ctx, VT_DISPATCH, 1, SAB);
        assert_eq!(
            ctx.memory.read::<[u8; 16]>(sa - 16),
            [0, 4, 2, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46],
            "IID_IDispatch"
        );
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        let sa = SafeArrayCreate(&mut ctx, VT_UI1, 1, SAB);
        assert_eq!(ctx.memory.read::<u32>(sa - 4), u32::from(VT_UI1));
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

#[test]
fn get_put_element_as_wine() {
    in_own_process(concat!(module_path!(), "::get_put_element_as_wine"), || {
        let mut ctx = setup();
        // sab[d] = { lLbound d*2+1, cElements d*3+1 }.
        let sab: Vec<(u32, i32)> = (0..4).map(|d| (d * 3 + 1, d as i32 * 2 + 1)).collect();
        set_bounds(&mut ctx, &sab);
        let sa = SafeArrayCreate(&mut ctx, VT_INT, 4, SAB);
        assert_ne!(sa, 0);
        assert_eq!(ctx.memory.read::<u32>(sa + 4), 4, "int size");
        let put_idx = |ctx: &mut Context, idx: [i32; 4]| ctx.memory.write::<[i32; 4]>(IDX, idx);
        let lb: [i32; 4] = std::array::from_fn(|d| sab[d].1);
        for x in 0..4 {
            let mut idx = lb;
            idx[x] -= 1;
            put_idx(&mut ctx, idx);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, VAL), DISP_E_BADINDEX);
            assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, VAL), DISP_E_BADINDEX);
            idx[x] = sab[x].1 + sab[x].0 as i32;
            put_idx(&mut ctx, idx);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, VAL), DISP_E_BADINDEX);
            assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, VAL), DISP_E_BADINDEX);
        }
        put_idx(&mut ctx, lb);
        assert_eq!(SafeArrayPutElement(&mut ctx, 0, IDX, VAL), E_INVALIDARG);
        assert_eq!(SafeArrayGetElement(&mut ctx, 0, IDX, VAL), E_INVALIDARG);
        assert_eq!(SafeArrayPutElement(&mut ctx, sa, 0, VAL), E_INVALIDARG);
        assert_eq!(SafeArrayGetElement(&mut ctx, sa, 0, VAL), E_INVALIDARG);
        assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, 0), E_INVALIDARG);
        let each = |f: &mut dyn FnMut([i32; 4])| {
            for x in 0..sab[0].0 {
                for y in 0..sab[1].0 {
                    for z in 0..sab[2].0 {
                        for a in 0..sab[3].0 {
                            f([
                                lb[0] + x as i32,
                                lb[1] + y as i32,
                                lb[2] + z as i32,
                                lb[3] + a as i32,
                            ]);
                        }
                    }
                }
            }
        };
        let mut value = 0i32;
        each(&mut |idx| {
            put_idx(&mut ctx, idx);
            ctx.memory.write::<i32>(VAL, value);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, VAL), S_OK);
            value += 1;
        });
        let mut value = 0i32;
        each(&mut |idx| {
            put_idx(&mut ctx, idx);
            ctx.memory.write::<i32>(OUT, value / 3);
            assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, OUT), S_OK);
            assert_eq!(ctx.memory.read::<i32>(OUT), value, "at {idx:?}");
            value += 1;
        });
        // The first index varies fastest in memory (Wine's SafeArrayPtrOfIndex: c1 unscaled,
        // each later one scaled by the sizes before it). The first dimension has one element,
        // so the next int is (lb0, lb1 + 1, lb2, lb3), put as 1 * 7 * 10 (the last index
        // varied fastest in the put loop).
        let data = ctx.memory.read::<u32>(sa + 12);
        assert_eq!(ctx.memory.read::<[i32; 2]>(data), [0, 70]);
        assert_eq!(ctx.memory.read::<u32>(sa + 8), 0, "unlocked after");
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}

#[test]
fn get_put_element_bstr_as_wine() {
    in_own_process(
        concat!(module_path!(), "::get_put_element_bstr_as_wine"),
        || {
            let mut ctx = setup();
            set_bounds(&mut ctx, &[(1, 1)]);
            let sa = SafeArrayCreate(&mut ctx, VT_BSTR, 1, SAB);
            assert_ne!(sa, 0);
            assert_eq!(ctx.memory.read::<u32>(sa + 4), 4, "BSTR size");
            ctx.memory.write::<i32>(IDX, 1);
            ctx.memory
                .write::<[u8; 10]>(0x9400, [b'T', 0, b'e', 0, b's', 0, b't', 0, 0, 0]);
            let value = super::ordinal2(&mut ctx, 0x9400);
            assert_ne!(value, 0);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, value), S_OK);
            let stored = ctx.memory.read::<u32>(ctx.memory.read::<u32>(sa + 12));
            assert!(stored != 0 && stored != value, "a copy is stored");
            ctx.memory.write::<u32>(OUT, 0);
            assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, OUT), S_OK);
            let got = ctx.memory.read::<u32>(OUT);
            assert!(got != 0 && got != stored, "a new copy is returned");
            assert_eq!(
                super::ordinal7(&mut ctx, got),
                super::ordinal7(&mut ctx, value)
            );
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            // The stored copy went back to the heap with the array: a string of its size
            // takes its block again.
            super::ordinal6(&mut ctx, value);
            super::ordinal6(&mut ctx, got);
        },
    );
}

/// A guest IUnknown whose AddRef and Release are both CALLBACK_1 (the only one-argument stdcall
/// test callback): the calls are counted, and which method each was follows from Wine's order.
/// Which IUnknown method ran, and on which object.
pub(super) type Calls = std::rc::Rc<std::cell::RefCell<Vec<(&'static str, u32)>>>;

/// A guest IUnknown whose QueryInterface, AddRef and Release are distinct callbacks, each
/// logged by name with its `this` (review round 2: one callback in both slots couldn't tell an
/// AddRef from a Release).
pub(super) fn unknown_object(ctx: &mut Context) -> (u32, Calls) {
    const OBJ: u32 = 0x9500;
    const VTBL: u32 = 0x9600;
    ctx.memory.write::<u32>(OBJ, VTBL);
    for (i, f) in [CALLBACK_3, CALLBACK_1, CALLBACK_2].iter().enumerate() {
        ctx.memory.write::<u32>(VTBL + 4 * i as u32, *f);
    }
    let calls: Calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let c2 = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
            let which = match addr {
                CALLBACK_1 => "AddRef",
                CALLBACK_2 => "Release",
                _ => "QueryInterface",
            };
            c2.borrow_mut().push((which, a[0]));
            // The set has one stdcall callback of one argument; Release borrows CALLBACK_2,
            // which pops two, so it gives one slot back here (Release takes only `this`).
            if addr == CALLBACK_2 {
                ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(4);
            }
            ctx.cpu.regs.eax = 1;
        }))
    });
    (OBJ, calls)
}

/// Wine's refcounts 1 -> 2 (Put: AddRef) -> 3 (Get: AddRef) -> 2 (Destroy: Release) are one
/// method call on the object at each step; a Put over a stored interface is two (AddRef of the
/// new one, Release of the old).
#[test]
fn get_put_element_iunknown_as_wine() {
    in_own_process(
        concat!(module_path!(), "::get_put_element_iunknown_as_wine"),
        || {
            let mut ctx = setup();
            let (obj, calls) = unknown_object(&mut ctx);
            set_bounds(&mut ctx, &[(1, 1)]);
            let sa = SafeArrayCreate(&mut ctx, VT_UNKNOWN, 1, SAB);
            assert_ne!(sa, 0);
            assert_eq!(ctx.memory.read::<u32>(sa + 4), 4, "LPUNKNOWN size");
            ctx.memory.write::<i32>(IDX, 1);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, obj), S_OK);
            assert_eq!(*calls.borrow(), [("AddRef", obj)], "AddRef'd by Put");
            ctx.memory.write::<u32>(OUT, 0);
            assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, OUT), S_OK);
            assert_eq!(calls.borrow().len(), 2, "AddRef'd by Get");
            assert_eq!(ctx.memory.read::<u32>(OUT), obj);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, obj), S_OK);
            assert_eq!(calls.borrow().len(), 4, "new AddRef'd, old Released");
            assert_eq!(
                calls.borrow()[1..],
                [("AddRef", obj), ("AddRef", obj), ("Release", obj)],
                "Get AddRefs; a Put over a stored one AddRefs the new, then Releases the old"
            );
            // NULL replaces it: only the old one Released.
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, 0), S_OK);
            assert_eq!(calls.borrow().len(), 5);
            assert_eq!(
                calls.borrow()[4],
                ("Release", obj),
                "only the old one Released"
            );
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, obj), S_OK);
            assert_eq!(calls.borrow().len(), 6);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            assert_eq!(calls.borrow().len(), 7, "Released by Destroy");
            assert_eq!(calls.borrow()[6], ("Release", obj), "Released by Destroy");
            assert!(calls.borrow().iter().all(|&(_, t)| t == obj));
        },
    );
}

#[test]
fn get_put_element_variant_as_wine() {
    in_own_process(
        concat!(module_path!(), "::get_put_element_variant_as_wine"),
        || {
            let mut ctx = setup();
            set_bounds(&mut ctx, &[(1, 1)]);
            let sa = SafeArrayCreate(&mut ctx, VT_VARIANT, 1, SAB);
            assert_ne!(sa, 0);
            assert_eq!(ctx.memory.read::<u32>(sa + 4), 16, "VARIANT size");
            ctx.memory.write::<i32>(IDX, 1);
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_I4), 0, 0x4242_4242, 0]);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, VAL), S_OK);
            // The destination's old type (0xdead) is ignored.
            ctx.memory.write::<[u32; 4]>(OUT, [0xdead, 0, 0, 0]);
            assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, OUT), S_OK);
            ctx.memory.write::<[u32; 4]>(OUT, [0, 0, 0, 0]);
            assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, OUT), S_OK);
            assert_eq!(ctx.memory.read::<u16>(OUT), VT_I4);
            assert_eq!(ctx.memory.read::<u32>(OUT + 8), 0x4242_4242);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        },
    );
}

/// The ordinal exports are the same functions (dlls/oleaut32/oleaut32.spec numbering).
#[test]
fn ordinals_as_wine_spec() {
    in_own_process(concat!(module_path!(), "::ordinals_as_wine_spec"), || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(2, 5)]);
        let sa = super::ordinal15(&mut ctx, VT_I4, 1, SAB);
        assert_ne!(sa, 0);
        assert_eq!(super::ordinal17(&mut ctx, sa), 1);
        assert_eq!(super::ordinal18(&mut ctx, sa), 4);
        assert_eq!(super::ordinal19(&mut ctx, sa, 1, OUT), S_OK);
        assert_eq!(ctx.memory.read::<i32>(OUT), 6);
        assert_eq!(super::ordinal20(&mut ctx, sa, 1, OUT), S_OK);
        assert_eq!(ctx.memory.read::<i32>(OUT), 5);
        assert_eq!(super::ordinal21(&mut ctx, sa), S_OK);
        assert_eq!(super::ordinal16(&mut ctx, sa), DISP_E_ARRAYISLOCKED);
        assert_eq!(super::ordinal22(&mut ctx, sa), S_OK);
        assert_eq!(super::ordinal23(&mut ctx, sa, OUT), S_OK);
        assert_eq!(super::ordinal24(&mut ctx, sa), S_OK);
        ctx.memory.write::<i32>(IDX, 6);
        ctx.memory.write::<i32>(VAL, 77);
        assert_eq!(super::ordinal26(&mut ctx, sa, IDX, VAL), S_OK);
        assert_eq!(super::ordinal25(&mut ctx, sa, IDX, OUT), S_OK);
        assert_eq!(ctx.memory.read::<i32>(OUT), 77);
        assert_eq!(super::ordinal16(&mut ctx, sa), S_OK);
        let v = super::ordinal411(&mut ctx, VT_I4, 0, 3);
        assert_ne!(v, 0);
        assert_eq!(super::ordinal16(&mut ctx, v), S_OK);
    });
}

/// A record array a program built itself (FADF_RECORD; SafeArrayCreateEx isn't exported) is
/// refused at Put/GetElement through faked!, as Wine would call IRecordInfo::RecordCopy.
#[test]
fn record_array_refused_as_faked() {
    in_own_process(
        concat!(module_path!(), "::record_array_refused_as_faked"),
        || {
            let mut ctx = setup();
            set_bounds(&mut ctx, &[(1, 0)]);
            let sa = SafeArrayCreate(&mut ctx, VT_UI1, 1, SAB);
            assert_ne!(sa, 0);
            ctx.memory.write::<u16>(sa + 2, 0x20); // FADF_RECORD (its VARTYPE still at sa-4)
            ctx.memory.write::<i32>(IDX, 0);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, VAL), 0x8000_4001);
            assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, OUT), 0x8000_4001);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "oleaut32"
                        && what.starts_with("SafeArray: a VT_RECORD array"))
            );
            // The VARTYPE at sa-4 isn't Released as an IRecordInfo.
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "oleaut32"
                        && what.starts_with("SafeArray: a record array's psa-4 DWORD"))
            );
            assert!(
                !crate::faked::snapshot()
                    .iter()
                    .any(|(_, _, what, _)| what.starts_with("a COM object whose vtable"))
            );
        },
    );
}

/// VariantInit and VariantClear by name are ordinals 8 and 9.
#[test]
fn variant_init_clear_by_name() {
    let mut ctx = context_with(0x10000);
    ctx.memory.write::<u16>(0x9000, 3);
    assert_eq!(VariantInit(&mut ctx, 0x9000), 0);
    assert_eq!(ctx.memory.read::<u16>(0x9000), 0);
    ctx.memory.write::<u16>(0x9000, 3);
    assert_eq!(VariantClear(&mut ctx, 0x9000), 0);
    assert_eq!(ctx.memory.read::<u16>(0x9000), 0);
}

/// Whether the process heap block at `addr` is allocated now.
pub(super) fn live(ctx: &Context, addr: u32) -> bool {
    crate::kernel32::lock()
        .process_heap
        .is_live(&ctx.memory, addr)
}

/// A BSTR of "Test" (SysAllocString), for the element tests.
pub(super) fn test_bstr(ctx: &mut Context) -> u32 {
    ctx.memory
        .write::<[u8; 10]>(0x9400, [b'T', 0, b'e', 0, b's', 0, b't', 0, 0, 0]);
    let b = super::ordinal2(ctx, 0x9400);
    assert_ne!(b, 0);
    b
}

/// A VARIANT element holding an interface: Put (VariantCopy) AddRefs it, Destroy (VariantClear)
/// Releases it. Wine's test_SafeArrayGetPutElement_VARIANT and variant.c VariantClear.
#[test]
fn variant_element_interface_released_on_destroy() {
    in_own_process(
        concat!(
            module_path!(),
            "::variant_element_interface_released_on_destroy"
        ),
        || {
            let mut ctx = setup();
            let (obj, calls) = unknown_object(&mut ctx);
            set_bounds(&mut ctx, &[(1, 0)]);
            let sa = SafeArrayCreate(&mut ctx, VT_VARIANT, 1, SAB);
            assert_ne!(sa, 0);
            ctx.memory.write::<i32>(IDX, 0);
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_UNKNOWN), 0, obj, 0]);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, VAL), S_OK);
            assert_eq!(*calls.borrow(), [("AddRef", obj)], "AddRef'd by Put");
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            assert_eq!(
                *calls.borrow(),
                [("AddRef", obj), ("Release", obj)],
                "Released by Destroy"
            );
        },
    );
}

/// VariantClear of a VT_ARRAY variant destroys the array (its elements cleared, its blocks
/// freed), returns a locked array's DISP_E_ARRAYISLOCKED (VT_EMPTY all the same); an interface
/// is Released; by reference nothing is. Wine: variant.c VariantClear.
#[test]
fn variant_clear_destroys_array_releases_interface() {
    in_own_process(
        concat!(
            module_path!(),
            "::variant_clear_destroys_array_releases_interface"
        ),
        || {
            let mut ctx = setup();
            let (obj, calls) = unknown_object(&mut ctx);
            set_bounds(&mut ctx, &[(1, 0)]);
            let sa = SafeArrayCreate(&mut ctx, VT_UNKNOWN, 1, SAB);
            assert_ne!(sa, 0);
            let data = ctx.memory.read::<u32>(sa + 12);
            ctx.memory.write::<i32>(IDX, 0);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, obj), S_OK);
            assert_eq!(calls.borrow().len(), 1);
            assert!(live(&ctx, sa - 16) && live(&ctx, data));
            ctx.memory
                .write::<[u32; 4]>(VAL, [0x2000 | u32::from(VT_UNKNOWN), 0, sa, 0]);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            assert_eq!(ctx.memory.read::<u16>(VAL), 0, "VT_EMPTY");
            assert!(!live(&ctx, sa - 16), "descriptor freed");
            assert!(!live(&ctx, data), "data freed");
            assert_eq!(calls.borrow().len(), 2, "the element Released");
            assert_eq!(calls.borrow()[1], ("Release", obj));

            // A locked array: SafeArrayDestroy's DISP_E_ARRAYISLOCKED, still VT_EMPTY.
            let sa = SafeArrayCreate(&mut ctx, VT_I4, 1, SAB);
            assert_eq!(SafeArrayLock(&mut ctx, sa), S_OK);
            ctx.memory
                .write::<[u32; 4]>(VAL, [0x2000 | u32::from(VT_I4), 0, sa, 0]);
            assert_eq!(VariantClear(&mut ctx, VAL), DISP_E_ARRAYISLOCKED);
            assert_eq!(ctx.memory.read::<u16>(VAL), 0);
            assert!(live(&ctx, sa - 16));

            // VT_UNKNOWN: Released; VT_BYREF | VT_UNKNOWN: nothing.
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_UNKNOWN), 0, obj, 0]);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            assert_eq!(calls.borrow().len(), 3);
            assert_eq!(calls.borrow()[2], ("Release", obj));
            ctx.memory
                .write::<[u32; 4]>(VAL, [0x4000 | u32::from(VT_UNKNOWN), 0, OUT, 0]);
            assert_eq!(VariantClear(&mut ctx, VAL), S_OK);
            assert_eq!(calls.borrow().len(), 3);
            // An invalid VARTYPE: DISP_E_BADVARTYPE, untouched.
            ctx.memory.write::<[u32; 4]>(VAL, [15, 0, 0, 0]);
            assert_eq!(VariantClear(&mut ctx, VAL), 0x8002_0008);
            assert_eq!(ctx.memory.read::<u16>(VAL), 15);
        },
    );
}

/// SafeArrayDestroy frees a BSTR array's strings (SAFEARRAY_DestroyData's FADF_BSTR case).
#[test]
fn destroy_frees_bstr_elements() {
    in_own_process(
        concat!(module_path!(), "::destroy_frees_bstr_elements"),
        || {
            let mut ctx = setup();
            let value = test_bstr(&mut ctx);
            set_bounds(&mut ctx, &[(2, 0)]);
            let sa = SafeArrayCreate(&mut ctx, VT_BSTR, 1, SAB);
            let data = ctx.memory.read::<u32>(sa + 12);
            let mut stored = Vec::new();
            for i in 0..2 {
                ctx.memory.write::<i32>(IDX, i);
                assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, value), S_OK);
                stored.push(ctx.memory.read::<u32>(data + 4 * i as u32));
            }
            for &b in &stored {
                assert!(b != 0 && live(&ctx, b - 4));
            }
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            for &b in &stored {
                assert!(!live(&ctx, b - 4), "BSTR element {b:#x} freed");
            }
            assert!(live(&ctx, value - 4), "the caller's BSTR is its own");
        },
    );
}

/// SafeArrayDestroy VariantClears a VARIANT array's elements (FADF_VARIANT): a BSTR in one is
/// freed.
#[test]
fn destroy_clears_variant_elements() {
    in_own_process(
        concat!(module_path!(), "::destroy_clears_variant_elements"),
        || {
            let mut ctx = setup();
            let value = test_bstr(&mut ctx);
            set_bounds(&mut ctx, &[(1, 0)]);
            let sa = SafeArrayCreate(&mut ctx, VT_VARIANT, 1, SAB);
            let data = ctx.memory.read::<u32>(sa + 12);
            ctx.memory.write::<i32>(IDX, 0);
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_BSTR), 0, value, 0]);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, VAL), S_OK);
            let copy = ctx.memory.read::<u32>(data + 8);
            assert!(copy != 0 && copy != value && live(&ctx, copy - 4));
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            assert!(!live(&ctx, copy - 4), "the VARIANT's BSTR freed");
        },
    );
}

/// A vector's elements are cleared on SafeArrayDestroy (through SafeArrayDestroyData, which
/// then sets pvData NULL and clears FADF_CREATEVECTOR, as Windows), and SafeArrayDestroyDescriptor clears a vector's elements
/// itself when the data wasn't destroyed first. Wine: safearray.c SafeArrayDestroyDescriptor
/// (FADF_CREATEVECTOR && !FADF_DATADELETED: SAFEARRAY_DestroyData).
#[test]
fn destroy_clears_vector_elements() {
    in_own_process(
        concat!(module_path!(), "::destroy_clears_vector_elements"),
        || {
            let mut ctx = setup();
            let value = test_bstr(&mut ctx);
            ctx.memory.write::<i32>(IDX, 0);
            // Through SafeArrayDestroy.
            let sa = SafeArrayCreateVector(&mut ctx, VT_BSTR, 0, 1);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, value), S_OK);
            let stored = ctx.memory.read::<u32>(sa + 24);
            assert!(stored != 0 && live(&ctx, stored - 4));
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            assert!(!live(&ctx, stored - 4), "vector element freed by Destroy");
            // SafeArrayDestroyDescriptor alone.
            let sa = SafeArrayCreateVector(&mut ctx, VT_BSTR, 0, 1);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, value), S_OK);
            let stored = ctx.memory.read::<u32>(sa + 24);
            assert!(stored != 0 && live(&ctx, stored - 4));
            let d = super::safearray::desc(&ctx, "test", sa).unwrap();
            assert_eq!(
                super::safearray::destroy_descriptor(&mut ctx, "test", sa, d),
                S_OK
            );
            assert!(
                !live(&ctx, stored - 4),
                "vector element freed by DestroyDescriptor"
            );
            assert!(!live(&ctx, sa - 16), "descriptor freed");
        },
    );
}

/// An array whose element count overflows 32 bits isn't cleared silently: logged through
/// faked! (CLAUDE.md: never stub silently).
#[test]
fn uncountable_elements_logged_on_destroy() {
    in_own_process(
        concat!(module_path!(), "::uncountable_elements_logged_on_destroy"),
        || {
            let mut ctx = setup();
            set_bounds(&mut ctx, &[(1, 0), (1, 0)]);
            let sa = SafeArrayCreate(&mut ctx, VT_BSTR, 2, SAB);
            assert_ne!(sa, 0);
            ctx.memory.write::<u32>(sa + 16, 0x1_0000);
            ctx.memory.write::<u32>(sa + 24, 0x1_0000);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "oleaut32"
                        && what.starts_with("SafeArray: an array whose element count"))
            );
        },
    );
}

/// The nits of review round 1: a NULL pvData is refused, not written at low memory;
/// AccessData with an unwritable *ppvData leaves the array unlocked; GetElement with an
/// unwritable destination doesn't AddRef; putting an element's own BSTR back keeps its text.
#[test]
fn review_edges() {
    in_own_process(concat!(module_path!(), "::review_edges"), || {
        let mut ctx = setup();
        set_bounds(&mut ctx, &[(1, 0)]);
        ctx.memory.write::<i32>(IDX, 0);
        let sa = SafeArrayCreate(&mut ctx, VT_I4, 1, SAB);
        let data = ctx.memory.read::<u32>(sa + 12);
        ctx.memory.write::<u32>(sa + 12, 0);
        ctx.memory.write::<i32>(VAL, 5);
        assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, VAL), E_INVALIDARG);
        assert_eq!(ctx.memory.read::<u32>(sa + 8), 0, "unlocked again");
        ctx.memory.write::<u32>(sa + 12, data);
        // AccessData into the null page: E_INVALIDARG, no lock left held.
        assert_eq!(SafeArrayAccessData(&mut ctx, sa, 0x10), E_INVALIDARG);
        assert_eq!(ctx.memory.read::<u32>(sa + 8), 0);
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);

        let (obj, calls) = unknown_object(&mut ctx);
        let sa = SafeArrayCreate(&mut ctx, VT_UNKNOWN, 1, SAB);
        assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, obj), S_OK);
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, 0x10), E_INVALIDARG);
        assert_eq!(calls.borrow().len(), 1, "no AddRef without the write");
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);

        let value = test_bstr(&mut ctx);
        let sa = SafeArrayCreate(&mut ctx, VT_BSTR, 1, SAB);
        assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, value), S_OK);
        let data = ctx.memory.read::<u32>(sa + 12);
        let own = ctx.memory.read::<u32>(data);
        assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, own), S_OK);
        let again = ctx.memory.read::<u32>(data);
        assert_eq!(super::ordinal149(&mut ctx, again), 8);
        assert_eq!(ctx.memory.read::<[u8; 8]>(again), *b"T\0e\0s\0t\0");
        assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
    });
}
