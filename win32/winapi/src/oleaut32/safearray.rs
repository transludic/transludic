//! SAFEARRAYs (issue 2115): SafeArrayCreate, SafeArrayCreateVector, SafeArrayDestroy,
//! SafeArrayLock/Unlock, SafeArrayAccessData/UnaccessData, SafeArrayGetDim, GetElemsize,
//! GetLBound, GetUBound, SafeArrayPutElement and SafeArrayGetElement, by name and by ordinal.
//!
//! The guest-visible layout is Wine's (and Windows'): a block from the process heap (Wine's
//! CoTaskMemAlloc; ole32's CoTaskMemAlloc is the process heap here) of 16 hidden bytes, then
//! the 32-bit SAFEARRAY (cDims u16 @0, fFeatures u16 @2, cbElements @4, cLocks @8, pvData @12,
//! rgsabound @16, 8 bytes each: cElements, lLbound, stored last dimension first). The hidden
//! bytes hold the element VARTYPE as a DWORD at psa-4 (FADF_HAVEVARTYPE) or the interface IID
//! at psa-16 (FADF_HAVEIID). A vector's data follows its descriptor in the same block.
//!
//! Element types: every type Wine sizes, with BSTR, VARIANT and interface elements copied,
//! cleared and reference-counted as Wine does (VARIANT elements through VariantCopy and
//! VariantClear: an interface in one AddRef'd on Put and Released on destroy, an array in one
//! destroyed; a VARIANT holding an array or record isn't copied on Put, refused through
//! VariantCopy's faked!, and a record in one isn't cleared, VariantClear's faked!). VT_RECORD arrays can't be created here (Wine's
//! SafeArrayCreate refuses them too; SafeArrayCreateEx isn't exported); a record array a
//! program built itself is refused through faked! at Put/GetElement and its records aren't
//! cleared on destroy.
// provenance-default: wine-informed (dlls/oleaut32/safearray.c behaviour; own structure)

#![allow(non_snake_case)]

use runtime::Context;

const S_OK: u32 = 0;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_UNEXPECTED: u32 = 0x8000_ffff;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const DISP_E_BADINDEX: u32 = 0x8002_000b;
const DISP_E_ARRAYISLOCKED: u32 = 0x8002_000d;

// Wine: include/oaidl.idl FADF_* (the values are Windows' ABI).
pub(super) const FADF_STATIC: u16 = 0x0002;
pub(super) const FADF_RECORD: u16 = 0x0020;
pub(super) const FADF_HAVEIID: u16 = 0x0040;
pub(super) const FADF_HAVEVARTYPE: u16 = 0x0080;
pub(super) const FADF_BSTR: u16 = 0x0100;
pub(super) const FADF_UNKNOWN: u16 = 0x0200;
pub(super) const FADF_DISPATCH: u16 = 0x0400;
pub(super) const FADF_VARIANT: u16 = 0x0800;
pub(super) const FADF_DATADELETED: u16 = 0x1000;
pub(super) const FADF_CREATEVECTOR: u16 = 0x2000;

const VT_BSTR: u16 = 8;
const VT_DISPATCH: u16 = 9;
const VT_VARIANT: u16 = 12;
const VT_UNKNOWN: u16 = 13;
const VT_RECORD: u16 = 36;

/// The bytes before the descriptor (Wine: SAFEARRAY_HIDDEN_SIZE, sizeof(GUID)).
pub(super) const HIDDEN: u32 = 16;
/// sizeof(SAFEARRAY) with its first bound.
const HEADER: u32 = 24;
/// sizeof(SAFEARRAYBOUND).
const BOUND: u32 = 8;
const OFF_FEATURES: u32 = 2;
const OFF_LOCKS: u32 = 8;
const OFF_DATA: u32 = 12;
const OFF_BOUNDS: u32 = 16;

// Wine: dlls/uuid (IID_IUnknown 00000000-0000-0000-C000-000000000046, IID_IDispatch
// 00020400-0000-0000-C000-000000000046) in memory order.
const IID_IUNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const IID_IDISPATCH: [u8; 16] = [0, 4, 2, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];

/// An element's size for a VARTYPE, 0 for one a SAFEARRAY can't hold (32-bit sizes).
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_GetVTSize (VT_RECORD: 32, a non-zero placeholder)
pub(super) fn vt_size(vt: u16) -> u32 {
    match vt {
        16 | 17 => 1,           // VT_I1, VT_UI1
        11 | 2 | 18 => 2,       // VT_BOOL, VT_I2, VT_UI2
        3 | 19 | 4 | 10 => 4,   // VT_I4, VT_UI4, VT_R4, VT_ERROR
        5 | 20 | 21 => 8,       // VT_R8, VT_I8, VT_UI8
        22 | 23 | 37 | 38 => 4, // VT_INT, VT_UINT, VT_INT_PTR, VT_UINT_PTR
        6 | 7 => 8,             // VT_CY, VT_DATE
        VT_BSTR | VT_DISPATCH | VT_UNKNOWN => 4,
        VT_VARIANT | 14 => 16, // VARIANT, VT_DECIMAL
        VT_RECORD => 32,
        _ => 0,
    }
}

fn rd16(ctx: &Context, at: u32) -> Option<u16> {
    crate::guest::user_bytes(&ctx.memory, at, 2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)
}

fn rd32(ctx: &Context, at: u32) -> Option<u32> {
    crate::guest::user_bytes(&ctx.memory, at, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

fn wr16(ctx: &mut Context, at: u32, v: u16) -> bool {
    crate::guest::write_user(&mut ctx.memory, at, &v.to_le_bytes())
}

fn wr32(ctx: &mut Context, at: u32, v: u32) -> bool {
    crate::guest::write_user(&mut ctx.memory, at, &v.to_le_bytes())
}

/// A descriptor's fixed fields, read from the guest.
#[derive(Clone, Copy)]
pub(super) struct Desc {
    dims: u16,
    features: u16,
    cb: u32,
    locks: u32,
    data: u32,
}

/// The descriptor at `psa`; None (logged as a bad pointer) when it isn't readable.
pub(super) fn desc(ctx: &Context, call: &str, psa: u32) -> Option<Desc> {
    let b = crate::guest::user_bytes(&ctx.memory, psa, OFF_BOUNDS as usize);
    let Some(b) = b.and_then(|b| <[u8; 16]>::try_from(b).ok()) else {
        crate::guest::bad_pointer(call, psa);
        return None;
    };
    let w = |o: usize| {
        b.get(o..o.saturating_add(4))
            .and_then(|s| <[u8; 4]>::try_from(s).ok())
            .map_or(0, u32::from_le_bytes)
    };
    Some(Desc {
        dims: w(0) as u16,
        features: (w(0) >> 16) as u16,
        cb: w(4),
        locks: w(8),
        data: w(12),
    })
}

/// Bound `i` as stored (0 is the last dimension): (cElements, lLbound).
fn bound(ctx: &Context, psa: u32, i: u32) -> Option<(u32, i32)> {
    let at = psa
        .checked_add(OFF_BOUNDS)?
        .checked_add(i.checked_mul(BOUND)?)?;
    Some((rd32(ctx, at)?, rd32(ctx, at.checked_add(4)?)? as i32))
}

/// The number of elements: the product of the dimensions' sizes, 0 when any is empty. None
/// when a bound isn't readable or the product overflows 32 bits (Wine's ULONG product wraps;
/// here such an array gets no data instead of a short block).
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_GetCellCount
fn cell_count(ctx: &Context, psa: u32, dims: u16) -> Option<u32> {
    let mut n: u32 = 1;
    for i in 0..u32::from(dims) {
        let (c, _) = bound(ctx, psa, i)?;
        if c == 0 {
            return Some(0);
        }
        n = n.checked_mul(c)?;
    }
    Some(n)
}

/// `size` zeroed bytes from the process heap (at least one, as CoTaskMemAlloc(0) is a valid
/// block on Windows and Wine).
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_Malloc (CoTaskMemAlloc + memset 0)
fn alloc_zeroed(ctx: &mut Context, size: u32) -> Option<u32> {
    let size = size.max(1);
    let p = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, size)?;
    if !crate::guest::fill(&mut ctx.memory, p, size as usize, 0) {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, p);
        return None;
    }
    Some(p)
}

fn free(ctx: &mut Context, p: u32) {
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, p);
}

/// A new descriptor of `size` bytes (the hidden bytes added), zeroed; its SAFEARRAY address.
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_AllocDescriptor
fn alloc_block(ctx: &mut Context, size: u32) -> Option<u32> {
    alloc_zeroed(ctx, size.checked_add(HIDDEN)?)?.checked_add(HIDDEN)
}

/// The type's features and hidden data: an interface type's IID (FADF_HAVEIID), a record's
/// FADF_RECORD, otherwise FADF_HAVEVARTYPE and the VARTYPE at psa-4.
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_SetFeatures
fn set_features(ctx: &mut Context, psa: u32, vt: u16) {
    let hidden = psa.wrapping_sub(HIDDEN);
    let features = match vt {
        VT_DISPATCH => {
            crate::guest::write_user(&mut ctx.memory, hidden, &IID_IDISPATCH);
            FADF_HAVEIID
        }
        VT_UNKNOWN => {
            crate::guest::write_user(&mut ctx.memory, hidden, &IID_IUNKNOWN);
            FADF_HAVEIID
        }
        VT_RECORD => FADF_RECORD,
        _ => {
            wr32(ctx, psa.wrapping_sub(4), u32::from(vt));
            FADF_HAVEVARTYPE
        }
    };
    wr16(
        ctx,
        psa.wrapping_add(OFF_FEATURES),
        features | elem_feature(vt),
    );
}

/// The feature naming how elements are copied and freed, added by SafeArrayCreate and
/// SafeArrayCreateVector (not by SafeArrayAllocDescriptorEx).
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_Create, SAFEARRAY_CreateVector (switch on vt)
fn elem_feature(vt: u16) -> u16 {
    match vt {
        VT_BSTR => FADF_BSTR,
        VT_UNKNOWN => FADF_UNKNOWN,
        VT_DISPATCH => FADF_DISPATCH,
        VT_VARIANT => FADF_VARIANT,
        _ => 0,
    }
}

fn refuse_records() -> u32 {
    crate::faked::faked!(
        kind: "refused",
        "oleaut32",
        "SafeArray: a VT_RECORD array's elements aren't copied or cleared (no IRecordInfo): E_NOTIMPL"
    );
    E_NOTIMPL
}

/// Clears every element (SAFEARRAY_DestroyData from cell 0): interfaces Released, BSTRs
/// freed, VARIANTs VariantClear'd; nothing for plain types or data already deleted.
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_DestroyData
fn clear_elements(ctx: &mut Context, psa: u32, d: Desc) {
    if d.data == 0 || d.features & FADF_DATADELETED != 0 {
        return;
    }
    let kinds = FADF_UNKNOWN | FADF_DISPATCH | FADF_RECORD | FADF_BSTR | FADF_VARIANT;
    if d.features & kinds == 0 {
        return;
    }
    if d.features & FADF_RECORD != 0 && d.features & (FADF_UNKNOWN | FADF_DISPATCH) == 0 {
        refuse_records();
        return;
    }
    let Some(cells) = cell_count(ctx, psa, d.dims) else {
        // Wine's SAFEARRAY_GetCellCount reads the bounds (faulting on bad ones) and its ULONG
        // product wraps; here the elements aren't cleared, logged with the array.
        log::warn!(
            "SafeArrayDestroy: array {psa:#x}'s bounds aren't readable or their product overflows 32 bits: its elements aren't cleared"
        );
        crate::faked::faked!(
            "oleaut32",
            "SafeArray: an array whose element count is unreadable or overflows 32 bits: its elements aren't cleared"
        );
        return;
    };
    for i in 0..cells {
        if d.features & (FADF_UNKNOWN | FADF_DISPATCH) != 0 {
            let at = d.data.wrapping_add(i.wrapping_mul(4));
            if let Some(obj) = rd32(ctx, at).filter(|&o| o != 0) {
                crate::ole32::guest_method(ctx, obj, 2, &[]);
            }
        } else if d.features & FADF_BSTR != 0 {
            let at = d.data.wrapping_add(i.wrapping_mul(4));
            if let Some(b) = rd32(ctx, at) {
                super::ordinal6(ctx, b);
            }
        } else if d.features & FADF_VARIANT != 0 {
            super::ordinal9(ctx, d.data.wrapping_add(i.wrapping_mul(16)));
        }
    }
}

/// SafeArrayDestroyData's work: locked is DISP_E_ARRAYISLOCKED; the elements cleared; a static
/// array's data zeroed, a vector's marked deleted, any other's block freed.
// Wine: dlls/oleaut32/safearray.c SafeArrayDestroyData
fn destroy_data(ctx: &mut Context, psa: u32, d: Desc) -> u32 {
    if d.locks != 0 {
        return DISP_E_ARRAYISLOCKED;
    }
    clear_elements(ctx, psa, d);
    if d.data == 0 {
        return S_OK;
    }
    if d.features & FADF_STATIC != 0 {
        let n = cell_count(ctx, psa, d.dims).map_or(0, |c| c.saturating_mul(d.cb));
        crate::guest::fill(&mut ctx.memory, d.data, n as usize, 0);
    } else if d.features & FADF_CREATEVECTOR == 0 {
        free(ctx, d.data);
        wr32(ctx, psa.wrapping_add(OFF_DATA), 0);
    } else {
        wr16(
            ctx,
            psa.wrapping_add(OFF_FEATURES),
            d.features | FADF_DATADELETED,
        );
    }
    S_OK
}

/// SafeArrayDestroyDescriptor's work: locked is DISP_E_ARRAYISLOCKED; a vector's elements
/// cleared unless already deleted; the block (from the hidden bytes) freed.
// Wine: dlls/oleaut32/safearray.c SafeArrayDestroyDescriptor
pub(super) fn destroy_descriptor(ctx: &mut Context, psa: u32, d: Desc) -> u32 {
    if d.locks != 0 {
        return DISP_E_ARRAYISLOCKED;
    }
    if d.features & FADF_RECORD != 0 {
        // Wine releases the IRecordInfo at psa-4 (SafeArraySetRecordInfo(psa, NULL)).
        refuse_records();
    }
    if d.features & FADF_CREATEVECTOR != 0 {
        clear_elements(ctx, psa, d);
    }
    free(ctx, psa.wrapping_sub(HIDDEN));
    S_OK
}

/// The address of the element at `indices` (one LONG per dimension, first dimension first):
/// DISP_E_BADINDEX when any is outside its dimension. Doesn't lock.
// Wine: dlls/oleaut32/safearray.c SafeArrayPtrOfIndex (indices[0] is the last stored bound)
fn element_at(ctx: &Context, psa: u32, d: Desc, indices: u32) -> Result<u32, u32> {
    if d.dims == 0 {
        return Err(DISP_E_BADINDEX);
    }
    let dims = u32::from(d.dims);
    let mut cell: u64 = 0;
    let mut stride: u64 = 1;
    for k in 0..dims {
        let at = indices.checked_add(k.wrapping_mul(4)).ok_or(E_INVALIDARG)?;
        let Some(idx) = rd32(ctx, at) else {
            crate::guest::bad_pointer("SafeArrayPtrOfIndex", at);
            return Err(E_INVALIDARG);
        };
        let stored = dims.wrapping_sub(1).wrapping_sub(k);
        let (count, lbound) = bound(ctx, psa, stored).ok_or(E_INVALIDARG)?;
        let off = i64::from(idx as i32).wrapping_sub(i64::from(lbound));
        if off < 0 || off >= i64::from(count) {
            return Err(DISP_E_BADINDEX);
        }
        cell = cell.saturating_add((off as u64).saturating_mul(stride));
        stride = stride.saturating_mul(u64::from(count));
    }
    // Wine adds the offset to pvData unchecked, so a NULL pvData (data destroyed, or a program's
    // own descriptor) faults on the access; we refuse it, logged, instead of writing low memory.
    if d.data == 0 {
        crate::guest::bad_pointer("SafeArrayPtrOfIndex", d.data);
        return Err(E_INVALIDARG);
    }
    let byte = cell.saturating_mul(u64::from(d.cb));
    u32::try_from(u64::from(d.data).saturating_add(byte)).map_err(|_| DISP_E_BADINDEX)
}

/// SafeArrayCreate (ordinal 15): NULL for VT_RECORD, no bounds, 0 or 65536+ dimensions or a
/// type without an element size; otherwise a descriptor with the type's features and the
/// bounds (stored last dimension first), and a zeroed data block.
// Wine: dlls/oleaut32/safearray.c SafeArrayCreate, SAFEARRAY_Create, SafeArrayAllocDescriptor
// (cDims 0 or >= 0x10000: E_INVALIDARG), SafeArrayAllocDescriptorEx, SafeArrayAllocData
#[win32_derive::dllexport]
pub fn SafeArrayCreate(ctx: &mut Context, vt: u16, cDims: u32, rgsabound: u32) -> u32 {
    if vt == VT_RECORD || rgsabound == 0 || cDims == 0 || cDims >= 0x1_0000 {
        return 0;
    }
    let cb = vt_size(vt);
    let Some(size) = cDims
        .wrapping_sub(1)
        .checked_mul(BOUND)
        .and_then(|b| b.checked_add(HEADER))
    else {
        return 0;
    };
    let Some(psa) = alloc_block(ctx, size) else {
        return 0;
    };
    wr16(ctx, psa, cDims as u16);
    set_features(ctx, psa, vt);
    wr32(ctx, psa.wrapping_add(4), cb);
    // The caller's bounds are first dimension first; the descriptor's the other way round.
    for i in 0..cDims {
        let from = i.checked_mul(BOUND).and_then(|o| rgsabound.checked_add(o));
        let pair = from.and_then(|a| Some((rd32(ctx, a)?, rd32(ctx, a.checked_add(4)?)?)));
        let Some((count, lbound)) = pair else {
            crate::guest::bad_pointer("SafeArrayCreate", rgsabound);
            free(ctx, psa.wrapping_sub(HIDDEN));
            return 0;
        };
        let to = psa
            .wrapping_add(OFF_BOUNDS)
            .wrapping_add(cDims.wrapping_sub(1).wrapping_sub(i).wrapping_mul(BOUND));
        wr32(ctx, to, count);
        wr32(ctx, to.wrapping_add(4), lbound);
    }
    let data = cell_count(ctx, psa, cDims as u16)
        .and_then(|c| c.checked_mul(cb))
        .filter(|_| cb != 0)
        .and_then(|bytes| alloc_zeroed(ctx, bytes));
    let Some(data) = data else {
        free(ctx, psa.wrapping_sub(HIDDEN));
        return 0;
    };
    wr32(ctx, psa.wrapping_add(OFF_DATA), data);
    psa
}

/// SafeArrayCreateVector (ordinal 411): NULL for VT_RECORD or a type without an element size;
/// otherwise one dimension (lLbound, cElements) with its zeroed data in the descriptor's own
/// block (FADF_CREATEVECTOR). 0 elements is a valid empty vector.
// Wine: dlls/oleaut32/safearray.c SafeArrayCreateVector, SAFEARRAY_CreateVector
#[win32_derive::dllexport]
pub fn SafeArrayCreateVector(ctx: &mut Context, vt: u16, lLbound: i32, cElements: u32) -> u32 {
    let cb = vt_size(vt);
    if vt == VT_RECORD || cb == 0 {
        return 0;
    }
    let Some(psa) = cb
        .checked_mul(cElements)
        .and_then(|b| b.checked_add(HEADER))
        .and_then(|size| alloc_block(ctx, size))
    else {
        return 0;
    };
    set_features(ctx, psa, vt);
    let features = rd16(ctx, psa.wrapping_add(OFF_FEATURES)).unwrap_or(0);
    wr16(ctx, psa, 1);
    wr16(
        ctx,
        psa.wrapping_add(OFF_FEATURES),
        features | FADF_CREATEVECTOR,
    );
    wr32(ctx, psa.wrapping_add(4), cb);
    wr32(ctx, psa.wrapping_add(OFF_DATA), psa.wrapping_add(HEADER));
    wr32(ctx, psa.wrapping_add(OFF_BOUNDS), cElements);
    wr32(ctx, psa.wrapping_add(OFF_BOUNDS + 4), lLbound as u32);
    psa
}

/// SafeArrayDestroy (ordinal 16): NULL is S_OK; a locked array DISP_E_ARRAYISLOCKED; otherwise
/// its elements cleared and its data and descriptor freed, S_OK.
// Wine: dlls/oleaut32/safearray.c SafeArrayDestroy ("Native doesn't check to see if the free
// succeeds")
#[win32_derive::dllexport]
pub fn SafeArrayDestroy(ctx: &mut Context, psa: u32) -> u32 {
    if psa == 0 {
        return S_OK;
    }
    let Some(d) = desc(ctx, "SafeArrayDestroy", psa) else {
        return E_INVALIDARG;
    };
    if d.locks != 0 {
        return DISP_E_ARRAYISLOCKED;
    }
    destroy_data(ctx, psa, d);
    // destroy_data may have changed pvData or fFeatures.
    if let Some(d) = desc(ctx, "SafeArrayDestroy", psa) {
        destroy_descriptor(ctx, psa, d);
    }
    S_OK
}

/// SafeArrayLock (ordinal 21): NULL is E_INVALIDARG; past 65535 locks E_UNEXPECTED (the count
/// unchanged); otherwise cLocks + 1.
// Wine: dlls/oleaut32/safearray.c SafeArrayLock (ulLocks > 0xffff: E_UNEXPECTED)
#[win32_derive::dllexport]
pub fn SafeArrayLock(ctx: &mut Context, psa: u32) -> u32 {
    if psa == 0 {
        return E_INVALIDARG;
    }
    let Some(d) = desc(ctx, "SafeArrayLock", psa) else {
        return E_INVALIDARG;
    };
    let locks = d.locks.wrapping_add(1);
    if locks > 0xffff {
        return E_UNEXPECTED;
    }
    wr32(ctx, psa.wrapping_add(OFF_LOCKS), locks);
    S_OK
}

/// SafeArrayUnlock (ordinal 22): NULL is E_INVALIDARG; no lock held E_UNEXPECTED; otherwise
/// cLocks - 1.
// Wine: dlls/oleaut32/safearray.c SafeArrayUnlock (decrement below 0: undone, E_UNEXPECTED)
#[win32_derive::dllexport]
pub fn SafeArrayUnlock(ctx: &mut Context, psa: u32) -> u32 {
    if psa == 0 {
        return E_INVALIDARG;
    }
    let Some(d) = desc(ctx, "SafeArrayUnlock", psa) else {
        return E_INVALIDARG;
    };
    let locks = d.locks.wrapping_sub(1);
    if (locks as i32) < 0 {
        return E_UNEXPECTED;
    }
    wr32(ctx, psa.wrapping_add(OFF_LOCKS), locks);
    S_OK
}

/// SafeArrayGetDim (ordinal 17): cDims, 0 for NULL.
// Wine: dlls/oleaut32/safearray.c SafeArrayGetDim
#[win32_derive::dllexport]
pub fn SafeArrayGetDim(ctx: &mut Context, psa: u32) -> u32 {
    if psa == 0 {
        return 0;
    }
    desc(ctx, "SafeArrayGetDim", psa).map_or(0, |d| u32::from(d.dims))
}

/// SafeArrayGetElemsize (ordinal 18): cbElements, 0 for NULL.
// Wine: dlls/oleaut32/safearray.c SafeArrayGetElemsize
#[win32_derive::dllexport]
pub fn SafeArrayGetElemsize(ctx: &mut Context, psa: u32) -> u32 {
    if psa == 0 {
        return 0;
    }
    desc(ctx, "SafeArrayGetElemsize", psa).map_or(0, |d| d.cb)
}

/// A dimension's stored bound for SafeArrayGetLBound/GetUBound: E_INVALIDARG for NULL
/// arguments, DISP_E_BADINDEX for dimension 0 or past cDims (dimension 1 is the first).
// Wine: dlls/oleaut32/safearray.c SafeArrayGetUBound, SafeArrayGetLBound
fn dim_bound(ctx: &Context, call: &str, psa: u32, nDim: u32, out: u32) -> Result<(u32, i32), u32> {
    if psa == 0 || out == 0 {
        return Err(E_INVALIDARG);
    }
    let d = desc(ctx, call, psa).ok_or(E_INVALIDARG)?;
    if nDim == 0 || nDim > u32::from(d.dims) {
        return Err(DISP_E_BADINDEX);
    }
    bound(ctx, psa, u32::from(d.dims).wrapping_sub(nDim)).ok_or(E_INVALIDARG)
}

/// SafeArrayGetUBound (ordinal 19): *plUbound = lLbound + cElements - 1 of dimension nDim.
// Wine: dlls/oleaut32/safearray.c SafeArrayGetUBound
#[win32_derive::dllexport]
pub fn SafeArrayGetUBound(ctx: &mut Context, psa: u32, nDim: u32, plUbound: u32) -> u32 {
    match dim_bound(ctx, "SafeArrayGetUBound", psa, nDim, plUbound) {
        Ok((count, lbound)) => {
            let ub = lbound.wrapping_add(count as i32).wrapping_sub(1);
            if !wr32(ctx, plUbound, ub as u32) {
                crate::guest::bad_pointer("SafeArrayGetUBound", plUbound);
                return E_INVALIDARG;
            }
            S_OK
        }
        Err(hr) => hr,
    }
}

/// SafeArrayGetLBound (ordinal 20): *plLbound = lLbound of dimension nDim.
// Wine: dlls/oleaut32/safearray.c SafeArrayGetLBound
#[win32_derive::dllexport]
pub fn SafeArrayGetLBound(ctx: &mut Context, psa: u32, nDim: u32, plLbound: u32) -> u32 {
    match dim_bound(ctx, "SafeArrayGetLBound", psa, nDim, plLbound) {
        Ok((_, lbound)) => {
            if !wr32(ctx, plLbound, lbound as u32) {
                crate::guest::bad_pointer("SafeArrayGetLBound", plLbound);
                return E_INVALIDARG;
            }
            S_OK
        }
        Err(hr) => hr,
    }
}

/// SafeArrayAccessData (ordinal 23): E_INVALIDARG for NULL arguments; otherwise the array
/// locked and *ppvData = pvData (NULL when the lock fails).
// Wine: dlls/oleaut32/safearray.c SafeArrayAccessData
#[win32_derive::dllexport]
pub fn SafeArrayAccessData(ctx: &mut Context, psa: u32, ppvData: u32) -> u32 {
    if psa == 0 || ppvData == 0 {
        return E_INVALIDARG;
    }
    let hr = SafeArrayLock(ctx, psa);
    let data = if hr == S_OK {
        desc(ctx, "SafeArrayAccessData", psa).map_or(0, |d| d.data)
    } else {
        0
    };
    if !wr32(ctx, ppvData, data) {
        // Wine faults writing *ppvData with the lock taken; we undo the lock and fail instead,
        // so the array isn't left locked with no pointer handed out.
        crate::guest::bad_pointer("SafeArrayAccessData", ppvData);
        if hr == S_OK {
            SafeArrayUnlock(ctx, psa);
        }
        return E_INVALIDARG;
    }
    hr
}

/// SafeArrayUnaccessData (ordinal 24): SafeArrayUnlock.
// Wine: dlls/oleaut32/safearray.c SafeArrayUnaccessData
#[win32_derive::dllexport]
pub fn SafeArrayUnaccessData(ctx: &mut Context, psa: u32) -> u32 {
    SafeArrayUnlock(ctx, psa)
}

/// SafeArrayPutElement (ordinal 26): E_INVALIDARG for a NULL array or indices; locked for the
/// call; the element at the indices (DISP_E_BADINDEX outside) set from pvData: a VARIANT by
/// VariantCopy, a BSTR (pvData is the BSTR) as a new copy with the old freed, an interface
/// (pvData is the pointer) AddRef'd with the old Released, anything else cbElements bytes.
// Wine: dlls/oleaut32/safearray.c SafeArrayPutElement
#[win32_derive::dllexport]
pub fn SafeArrayPutElement(ctx: &mut Context, psa: u32, rgIndices: u32, pvData: u32) -> u32 {
    if psa == 0 || rgIndices == 0 {
        return E_INVALIDARG;
    }
    let hr = SafeArrayLock(ctx, psa);
    if hr != S_OK {
        return hr;
    }
    let hr = match desc(ctx, "SafeArrayPutElement", psa) {
        None => E_INVALIDARG,
        Some(d) => match element_at(ctx, psa, d, rgIndices) {
            Err(hr) => hr,
            Ok(dest) => put(ctx, d, dest, pvData),
        },
    };
    SafeArrayUnlock(ctx, psa);
    hr
}

fn put(ctx: &mut Context, d: Desc, dest: u32, pvData: u32) -> u32 {
    if d.features & FADF_VARIANT != 0 {
        super::ordinal10(ctx, dest, pvData)
    } else if d.features & FADF_BSTR != 0 {
        // Wine frees the old BSTR, then copies pvData; we copy first because putting the
        // element's own BSTR back would read a freed block. The end state is Wine's either way.
        let n = super::ordinal149(ctx, pvData);
        let copy = super::ordinal150(ctx, pvData, n);
        if let Some(old) = rd32(ctx, dest) {
            super::ordinal6(ctx, old);
        }
        wr32(ctx, dest, copy);
        if copy == 0 { E_OUTOFMEMORY } else { S_OK }
    } else if d.features & (FADF_UNKNOWN | FADF_DISPATCH) != 0 {
        if pvData != 0 {
            crate::ole32::guest_method(ctx, pvData, 1, &[]);
        }
        if let Some(old) = rd32(ctx, dest).filter(|&o| o != 0) {
            crate::ole32::guest_method(ctx, old, 2, &[]);
        }
        wr32(ctx, dest, pvData);
        S_OK
    } else if d.features & FADF_RECORD != 0 {
        refuse_records()
    } else if copy_named(ctx, "SafeArrayPutElement", dest, pvData, d.cb) {
        S_OK
    } else {
        E_INVALIDARG
    }
}

/// SafeArrayGetElement (ordinal 25): E_INVALIDARG for a NULL array, indices or destination;
/// locked for the call; the element at the indices (DISP_E_BADINDEX outside) copied to pvData:
/// a VARIANT by VariantCopy into a VT_EMPTY destination (its old contents ignored), a BSTR as a
/// new copy (NULL stays NULL), an interface AddRef'd, anything else cbElements bytes.
// Wine: dlls/oleaut32/safearray.c SafeArrayGetElement
#[win32_derive::dllexport]
pub fn SafeArrayGetElement(ctx: &mut Context, psa: u32, rgIndices: u32, pvData: u32) -> u32 {
    if psa == 0 || rgIndices == 0 || pvData == 0 {
        return E_INVALIDARG;
    }
    let hr = SafeArrayLock(ctx, psa);
    if hr != S_OK {
        return hr;
    }
    let hr = match desc(ctx, "SafeArrayGetElement", psa) {
        None => E_INVALIDARG,
        Some(d) => match element_at(ctx, psa, d, rgIndices) {
            Err(hr) => hr,
            Ok(src) => get(ctx, d, src, pvData),
        },
    };
    SafeArrayUnlock(ctx, psa);
    hr
}

fn get(ctx: &mut Context, d: Desc, src: u32, pvData: u32) -> u32 {
    if d.features & FADF_VARIANT != 0 {
        wr16(ctx, pvData, 0);
        super::ordinal10(ctx, pvData, src)
    } else if d.features & FADF_BSTR != 0 {
        let b = rd32(ctx, src).unwrap_or(0);
        if b == 0 {
            wr32(ctx, pvData, 0);
            return S_OK;
        }
        let n = super::ordinal149(ctx, b);
        let copy = super::ordinal150(ctx, b, n);
        if !wr32(ctx, pvData, copy) {
            // Wine faults on the write; we free the copy and fail.
            super::ordinal6(ctx, copy);
            crate::guest::bad_pointer("SafeArrayGetElement", pvData);
            return E_INVALIDARG;
        }
        if copy == 0 { E_OUTOFMEMORY } else { S_OK }
    } else if d.features & (FADF_UNKNOWN | FADF_DISPATCH) != 0 {
        // Wine AddRefs, then writes (faulting on a bad pvData with the reference taken); we
        // write first and AddRef only what was handed out.
        let obj = rd32(ctx, src).unwrap_or(0);
        if !wr32(ctx, pvData, obj) {
            crate::guest::bad_pointer("SafeArrayGetElement", pvData);
            return E_INVALIDARG;
        }
        if obj != 0 {
            crate::ole32::guest_method(ctx, obj, 1, &[]);
        }
        S_OK
    } else if d.features & FADF_RECORD != 0 {
        refuse_records()
    } else if copy_named(ctx, "SafeArrayGetElement", pvData, src, d.cb) {
        S_OK
    } else {
        E_INVALIDARG
    }
}

/// `len` bytes from `src` to `dst`; false when either range isn't guest memory, logged as a bad
/// pointer naming the one that failed (the source when it isn't readable, else the destination).
fn copy_named(ctx: &mut Context, call: &str, dst: u32, src: u32, len: u32) -> bool {
    if crate::guest::copy(&mut ctx.memory, dst, src, len as usize) {
        return true;
    }
    let bad = if crate::guest::user_bytes(&ctx.memory, src, len as usize).is_none() {
        src
    } else {
        dst
    };
    crate::guest::bad_pointer(call, bad);
    false
}

// The same functions by ordinal (Wine: dlls/oleaut32/oleaut32.spec), as programs linked
// against oleaut32.lib import them.

/// SafeArrayCreate.
// Wine: dlls/oleaut32/oleaut32.spec 15 SafeArrayCreate
#[win32_derive::dllexport]
pub fn ordinal15(ctx: &mut Context, vt: u16, cDims: u32, rgsabound: u32) -> u32 {
    SafeArrayCreate(ctx, vt, cDims, rgsabound)
}

/// SafeArrayDestroy.
// Wine: dlls/oleaut32/oleaut32.spec 16 SafeArrayDestroy
#[win32_derive::dllexport]
pub fn ordinal16(ctx: &mut Context, psa: u32) -> u32 {
    SafeArrayDestroy(ctx, psa)
}

/// SafeArrayGetDim.
// Wine: dlls/oleaut32/oleaut32.spec 17 SafeArrayGetDim
#[win32_derive::dllexport]
pub fn ordinal17(ctx: &mut Context, psa: u32) -> u32 {
    SafeArrayGetDim(ctx, psa)
}

/// SafeArrayGetElemsize.
// Wine: dlls/oleaut32/oleaut32.spec 18 SafeArrayGetElemsize
#[win32_derive::dllexport]
pub fn ordinal18(ctx: &mut Context, psa: u32) -> u32 {
    SafeArrayGetElemsize(ctx, psa)
}

/// SafeArrayGetUBound.
// Wine: dlls/oleaut32/oleaut32.spec 19 SafeArrayGetUBound
#[win32_derive::dllexport]
pub fn ordinal19(ctx: &mut Context, psa: u32, nDim: u32, plUbound: u32) -> u32 {
    SafeArrayGetUBound(ctx, psa, nDim, plUbound)
}

/// SafeArrayGetLBound.
// Wine: dlls/oleaut32/oleaut32.spec 20 SafeArrayGetLBound
#[win32_derive::dllexport]
pub fn ordinal20(ctx: &mut Context, psa: u32, nDim: u32, plLbound: u32) -> u32 {
    SafeArrayGetLBound(ctx, psa, nDim, plLbound)
}

/// SafeArrayLock.
// Wine: dlls/oleaut32/oleaut32.spec 21 SafeArrayLock
#[win32_derive::dllexport]
pub fn ordinal21(ctx: &mut Context, psa: u32) -> u32 {
    SafeArrayLock(ctx, psa)
}

/// SafeArrayUnlock.
// Wine: dlls/oleaut32/oleaut32.spec 22 SafeArrayUnlock
#[win32_derive::dllexport]
pub fn ordinal22(ctx: &mut Context, psa: u32) -> u32 {
    SafeArrayUnlock(ctx, psa)
}

/// SafeArrayAccessData.
// Wine: dlls/oleaut32/oleaut32.spec 23 SafeArrayAccessData
#[win32_derive::dllexport]
pub fn ordinal23(ctx: &mut Context, psa: u32, ppvData: u32) -> u32 {
    SafeArrayAccessData(ctx, psa, ppvData)
}

/// SafeArrayUnaccessData.
// Wine: dlls/oleaut32/oleaut32.spec 24 SafeArrayUnaccessData
#[win32_derive::dllexport]
pub fn ordinal24(ctx: &mut Context, psa: u32) -> u32 {
    SafeArrayUnaccessData(ctx, psa)
}

/// SafeArrayGetElement.
// Wine: dlls/oleaut32/oleaut32.spec 25 SafeArrayGetElement
#[win32_derive::dllexport]
pub fn ordinal25(ctx: &mut Context, psa: u32, rgIndices: u32, pvData: u32) -> u32 {
    SafeArrayGetElement(ctx, psa, rgIndices, pvData)
}

/// SafeArrayPutElement.
// Wine: dlls/oleaut32/oleaut32.spec 26 SafeArrayPutElement
#[win32_derive::dllexport]
pub fn ordinal26(ctx: &mut Context, psa: u32, rgIndices: u32, pvData: u32) -> u32 {
    SafeArrayPutElement(ctx, psa, rgIndices, pvData)
}

/// SafeArrayCreateVector.
// Wine: dlls/oleaut32/oleaut32.spec 411 SafeArrayCreateVector
#[win32_derive::dllexport]
pub fn ordinal411(ctx: &mut Context, vt: u16, lLbound: i32, cElements: u32) -> u32 {
    SafeArrayCreateVector(ctx, vt, lLbound, cElements)
}

/// VariantInit by name (the ordinal 8 export), for programs importing it by name.
// Wine: dlls/oleaut32/oleaut32.spec 8 VariantInit
#[win32_derive::dllexport]
pub fn VariantInit(ctx: &mut Context, pvarg: u32) -> u32 {
    super::ordinal8(ctx, pvarg)
}

/// VariantClear by name (the ordinal 9 export), for programs importing it by name.
// Wine: dlls/oleaut32/oleaut32.spec 9 VariantClear
#[win32_derive::dllexport]
pub fn VariantClear(ctx: &mut Context, pvarg: u32) -> u32 {
    super::ordinal9(ctx, pvarg)
}
