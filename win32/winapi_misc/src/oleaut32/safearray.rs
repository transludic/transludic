// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// clear_elements, get, SafeArrayCreateEx, SafeArrayCreateVectorEx follow Wine's dlls/oleaut32/safearray.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/oleaut32/safearray.c:
//   Copyright 1999 Sylvain St-Germain
//   Copyright 2002-2003 Marcus Meissner
//   Copyright 2003 Jon Griffiths
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! SAFEARRAYs (issues 2115 and its SafeArrayCopy follow-up): SafeArrayCreate(Ex),
//! CreateVector(Ex), AllocDescriptor(Ex), AllocData, Destroy, DestroyData, DestroyDescriptor,
//! Lock/Unlock, AccessData/UnaccessData, GetDim, GetElemsize, GetLBound, GetUBound, Put/GetElement,
//! PtrOfIndex, Copy, CopyData, Redim, GetVartype, Get/SetIID and Get/SetRecordInfo, by name and
//! by ordinal.
//!
//! The guest-visible layout is Wine's (and Windows'): a block from the process heap (Wine's
//! CoTaskMemAlloc; ole32's CoTaskMemAlloc is the process heap here) of 16 hidden bytes, then
//! the 32-bit SAFEARRAY (cDims u16 @0, fFeatures u16 @2, cbElements @4, cLocks @8, pvData @12,
//! rgsabound @16, 8 bytes each: cElements, lLbound, stored last dimension first). The hidden
//! bytes hold the element VARTYPE as a DWORD at psa-4 (FADF_HAVEVARTYPE), a record array's
//! IRecordInfo there (FADF_RECORD) or the interface IID at psa-16 (FADF_HAVEIID). A vector's
//! data follows its descriptor in the same block.
//!
//! Element types: every type Wine sizes, with BSTR, VARIANT, interface and VT_RECORD
//! elements copied, cleared and reference-counted as Wine does (VARIANT elements through
//! VariantCopy and VariantClear; VT_RECORD elements through IRecordInfo::GetSize, RecordClear
//! and RecordCopy). Refused through faked!: operating on a record array whose psa-4 has no
//! registered IRecordInfo, growing a vector with Redim (Wine frees its interior data pointer),
//! and SafeArrayCopy nested past 64 arrays (Wine recurses until the stack overflows on an array
//! that contains itself).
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

// A 64-bit program's SAFEARRAY has an 8-byte pvData at +16: the descriptor with one bound is 32
// bytes and the bounds are at +24 (winapi's gdi32/testdata/layouts3.w64.wine.txt, "SAFEARRAY").

/// Where pvData is.
pub(super) fn off_data(ctx: &Context) -> u32 {
    if ctx.cpu.long_mode() { 16 } else { OFF_DATA }
}

/// Where rgsabound is.
pub(super) fn off_bounds(ctx: &Context) -> u32 {
    if ctx.cpu.long_mode() { 24 } else { OFF_BOUNDS }
}

/// sizeof(SAFEARRAY) with its first bound.
fn header(ctx: &Context) -> u32 {
    if ctx.cpu.long_mode() { 32 } else { HEADER }
}

/// vt_size for the running program: in a 64-bit one the pointers (BSTR, interfaces, INT_PTR,
/// UINT_PTR) are 8 bytes and a VARIANT 24.
pub(super) fn vt_size_in(ctx: &Context, vt: u16) -> u32 {
    if !ctx.cpu.long_mode() {
        return vt_size(vt);
    }
    match vt {
        VT_BSTR | VT_DISPATCH | VT_UNKNOWN | 37 | 38 => 8,
        VT_VARIANT => 24,
        _ => vt_size(vt),
    }
}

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

/// Writes a program's pointer (BSTR*, SAFEARRAY**, void**): 8 bytes in a 64-bit one.
fn wr_ptr(ctx: &mut Context, at: u32, v: u32) -> bool {
    crate::guest::write_ptr(ctx, at, u64::from(v))
}

/// psa->pvData = `data`.
fn set_data(ctx: &mut Context, psa: u32, data: u32) {
    let at = psa.wrapping_add(off_data(ctx));
    wr_ptr(ctx, at, data);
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
    let Some(b) = crate::guest::user_bytes(&ctx.memory, psa, off_bounds(ctx) as usize) else {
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
        data: if ctx.cpu.long_mode() {
            // An address above 4 GB is none of ours: no data.
            if w(20) == 0 { w(16) } else { 0 }
        } else {
            w(12)
        },
    })
}

/// Bound `i` as stored (0 is the last dimension): (cElements, lLbound).
fn bound(ctx: &Context, psa: u32, i: u32) -> Option<(u32, i32)> {
    let at = psa
        .checked_add(off_bounds(ctx))?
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
    wr16(ctx, psa.wrapping_add(OFF_FEATURES), features);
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
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_DestroyData (ulStartCell past the count: E_UNEXPECTED)
// provenance: wine-port dlls/oleaut32/safearray.c SAFEARRAY_DestroyData (LGPL-2.1-or-later)
fn clear_elements(ctx: &mut Context, call: &str, psa: u32, d: Desc, start: u32) -> u32 {
    if d.data == 0 || d.features & FADF_DATADELETED != 0 {
        return S_OK;
    }
    let kinds = FADF_UNKNOWN | FADF_DISPATCH | FADF_RECORD | FADF_BSTR | FADF_VARIANT;
    if d.features & kinds == 0 {
        return S_OK;
    }
    let Some(cells) = cell_count(ctx, psa, d.dims) else {
        // Wine's SAFEARRAY_GetCellCount reads the bounds (faulting on bad ones) and its ULONG
        // product wraps; here the elements aren't cleared, logged with the array.
        log::warn!(
            "{call}: array {psa:#x}'s bounds aren't readable or their product overflows 32 bits: its elements aren't cleared"
        );
        crate::faked::faked!(
            "oleaut32",
            "SafeArray: an array whose element count is unreadable or overflows 32 bits: its elements aren't cleared"
        );
        return S_OK;
    };
    if start > cells {
        return E_UNEXPECTED;
    }
    if start == cells {
        return S_OK;
    }
    if d.features & FADF_RECORD != 0 && d.features & (FADF_UNKNOWN | FADF_DISPATCH) == 0 {
        let rec = record_info(ctx, psa);
        if rec == 0 {
            refuse_records();
            return S_OK;
        }
        if d.cb == 0 {
            crate::guest::bad_pointer(call, d.data);
            return E_INVALIDARG;
        }
        let Some(total_bytes) = cells.checked_mul(d.cb) else {
            crate::guest::bad_pointer(call, d.data);
            return E_INVALIDARG;
        };
        if crate::guest::user_bytes(&ctx.memory, d.data, total_bytes as usize).is_none() {
            crate::guest::bad_pointer(call, d.data);
            return E_INVALIDARG;
        }
        // Wine: dlls/oleaut32/safearray.c SAFEARRAY_DestroyData (SafeArrayGetRecordInfo,
        // IRecordInfo::RecordClear per element, IRecordInfo::Release).
        crate::ole32::guest_method(ctx, rec, 1, &[]);
        for i in start..cells {
            let elem = d.data.wrapping_add(i.wrapping_mul(d.cb));
            crate::ole32::guest_method(ctx, rec, 4, &[elem]);
        }
        crate::ole32::guest_method(ctx, rec, 2, &[]);
        return S_OK;
    }
    let pointer = vt_size_in(ctx, VT_BSTR);
    let variant = vt_size_in(ctx, VT_VARIANT);
    for i in start..cells {
        if d.features & (FADF_UNKNOWN | FADF_DISPATCH) != 0 {
            let at = d.data.wrapping_add(i.wrapping_mul(pointer));
            if let Some(obj) = rd32(ctx, at).filter(|&o| o != 0) {
                crate::ole32::guest_method(ctx, obj, 2, &[]);
            }
        } else if d.features & FADF_BSTR != 0 {
            let at = d.data.wrapping_add(i.wrapping_mul(pointer));
            if let Some(b) = rd32(ctx, at) {
                super::ordinal6(ctx, b);
            }
        } else if d.features & FADF_VARIANT != 0 {
            super::ordinal9(ctx, d.data.wrapping_add(i.wrapping_mul(variant)));
        }
    }
    S_OK
}

/// An element pointer that is one of ours (below 4 GB), else None: a 64-bit program's higher one
/// is never freed, copied or released by its low half.
fn our_element(ctx: &Context, at: u32) -> Option<u32> {
    crate::guest::read_ptr(ctx, at).and_then(|p| u32::try_from(p).ok())
}

/// The element at `at` of a BSTR or interface array when it isn't ours.
fn foreign_element(ctx: &Context, d: Desc, at: u32) -> Option<u64> {
    let pointers = d.features & (FADF_BSTR | FADF_UNKNOWN | FADF_DISPATCH) != 0;
    if !pointers || d.features & FADF_VARIANT != 0 {
        return None;
    }
    crate::guest::read_ptr(ctx, at).filter(|&p| p > u64::from(u32::MAX))
}

/// Before `clear_elements`, which takes BSTRs and interfaces from element `start` on by their
/// low half: those that aren't ours are set to NULL, so it passes them over.
fn forget_foreign(ctx: &mut Context, psa: u32, d: Desc, start: u32) {
    let pointers = d.features & (FADF_BSTR | FADF_UNKNOWN | FADF_DISPATCH) != 0;
    if !ctx.cpu.long_mode() || !pointers || d.data == 0 {
        return;
    }
    for i in start..cell_count(ctx, psa, d.dims).unwrap_or(0) {
        let Some(at) = i.checked_mul(8).and_then(|o| d.data.checked_add(o)) else {
            break;
        };
        if crate::guest::read_ptr(ctx, at).is_none() {
            break;
        }
        if foreign_element(ctx, d, at).is_some() {
            crate::guest::write_ptr(ctx, at, 0);
        }
    }
}

/// SafeArrayDestroyData's work: locked is DISP_E_ARRAYISLOCKED; the elements cleared; a static
/// array's data zeroed, a vector's pvData NULL (its FADF_CREATEVECTOR cleared, as Windows does),
/// any other's block freed.
// Wine: dlls/oleaut32/safearray.c SafeArrayDestroyData
fn destroy_data(ctx: &mut Context, call: &str, psa: u32, d: Desc) -> u32 {
    if d.locks != 0 {
        return DISP_E_ARRAYISLOCKED;
    }
    forget_foreign(ctx, psa, d, 0);
    let hr = clear_elements(ctx, call, psa, d, 0);
    if hr != S_OK {
        return hr;
    }
    if d.data == 0 {
        return S_OK;
    }
    if d.features & FADF_STATIC != 0 {
        let n = cell_count(ctx, psa, d.dims).map_or(0, |c| c.saturating_mul(d.cb));
        crate::guest::fill(&mut ctx.memory, d.data, n as usize, 0);
    } else if d.features & FADF_CREATEVECTOR == 0 {
        free(ctx, d.data);
        set_data(ctx, psa, 0);
    } else {
        // Windows (Wine's tests/safearray.c test_SafeArrayDestroyData, todo_wine there): the
        // vector's data, inside the descriptor's block, isn't freed; FADF_CREATEVECTOR goes
        // and pvData is NULL. Wine sets FADF_DATADELETED instead.
        wr16(
            ctx,
            psa.wrapping_add(OFF_FEATURES),
            d.features & !FADF_CREATEVECTOR,
        );
        set_data(ctx, psa, 0);
    }
    S_OK
}

/// SafeArrayDestroyDescriptor's work: locked is DISP_E_ARRAYISLOCKED; a vector's elements
/// cleared unless already deleted; the block (from the hidden bytes) freed.
// Wine: dlls/oleaut32/safearray.c SafeArrayDestroyDescriptor
pub(super) fn destroy_descriptor(ctx: &mut Context, call: &str, psa: u32, d: Desc) -> u32 {
    if d.locks != 0 {
        return DISP_E_ARRAYISLOCKED;
    }
    if d.features & FADF_CREATEVECTOR != 0 {
        forget_foreign(ctx, psa, d, 0);
        clear_elements(ctx, call, psa, d, 0);
    }
    if d.features & FADF_RECORD != 0 {
        // Wine: SafeArraySetRecordInfo(psa, NULL), releasing the IRecordInfo before the
        // descriptor (only one SafeArraySetRecordInfo stored there, record_info).
        SafeArraySetRecordInfo(ctx, psa, 0);
    }
    free(ctx, psa.wrapping_sub(HIDDEN));
    S_OK
}

/// The address of the element at `indices` (one LONG per dimension, first dimension first):
/// DISP_E_BADINDEX when any is outside its dimension. Doesn't lock.
// Wine: dlls/oleaut32/safearray.c SafeArrayPtrOfIndex (indices[0] is the last stored bound)
fn element_at(ctx: &Context, psa: u32, d: Desc, indices: u32, null_ok: bool) -> Result<u32, u32> {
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
    // own descriptor) faults on the access; Get/PutElement refuse it, logged, instead of
    // touching low memory. SafeArrayPtrOfIndex (null_ok) hands the address out as Wine does.
    if d.data == 0 && !null_ok {
        crate::guest::bad_pointer("SafeArrayPtrOfIndex", d.data);
        return Err(E_INVALIDARG);
    }
    let byte = cell.saturating_mul(u64::from(d.cb));
    u32::try_from(u64::from(d.data).saturating_add(byte)).map_err(|_| DISP_E_BADINDEX)
}

/// SafeArrayCreate (ordinal 15): NULL for VT_RECORD, no bounds, 0 or 65536+ dimensions or a
/// type without an element size; otherwise a descriptor with the type's features and the
/// bounds (stored last dimension first), and a zeroed data block.
// Wine: dlls/oleaut32/safearray.c SafeArrayCreate
#[win32_derive::dllexport]
pub fn SafeArrayCreate(ctx: &mut Context, vt: u16, cDims: u32, rgsabound: u32) -> u32 {
    if vt == VT_RECORD {
        return 0;
    }
    create(ctx, vt, cDims, rgsabound, 0)
}

/// An array of `dims` dimensions from the caller's bounds (first dimension first): the
/// descriptor (SafeArrayAllocDescriptorEx), the element feature, the bounds stored last
/// dimension first, `size` as cbElements when non-zero, and a zeroed data block. NULL when any
/// step fails or the element size is 0.
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_Create
fn create(ctx: &mut Context, vt: u16, dims: u32, rgsabound: u32, size: u32) -> u32 {
    if rgsabound == 0 {
        return 0;
    }
    let Ok(psa) = alloc_descriptor_ex(ctx, vt, dims) else {
        return 0;
    };
    let features = rd16(ctx, psa.wrapping_add(OFF_FEATURES)).unwrap_or(0);
    wr16(
        ctx,
        psa.wrapping_add(OFF_FEATURES),
        features | elem_feature(vt),
    );
    // The caller's bounds are first dimension first; the descriptor's the other way round.
    for i in 0..dims {
        let from = i.checked_mul(BOUND).and_then(|o| rgsabound.checked_add(o));
        let pair = from.and_then(|a| Some((rd32(ctx, a)?, rd32(ctx, a.checked_add(4)?)?)));
        let Some((count, lbound)) = pair else {
            crate::guest::bad_pointer("SafeArrayCreate", rgsabound);
            free(ctx, psa.wrapping_sub(HIDDEN));
            return 0;
        };
        let to = psa
            .wrapping_add(off_bounds(ctx))
            .wrapping_add(dims.wrapping_sub(1).wrapping_sub(i).wrapping_mul(BOUND));
        wr32(ctx, to, count);
        wr32(ctx, to.wrapping_add(4), lbound);
    }
    if size != 0 {
        wr32(ctx, psa.wrapping_add(4), size);
    }
    let cb = rd32(ctx, psa.wrapping_add(4)).unwrap_or(0);
    if cb == 0 || SafeArrayAllocData(ctx, psa) != S_OK {
        free(ctx, psa.wrapping_sub(HIDDEN));
        return 0;
    }
    psa
}

/// SafeArrayCreateVector (ordinal 411): NULL for VT_RECORD or a type without an element size;
/// otherwise one dimension (lLbound, cElements) with its zeroed data in the descriptor's own
/// block (FADF_CREATEVECTOR). 0 elements is a valid empty vector.
// Wine: dlls/oleaut32/safearray.c SafeArrayCreateVector
#[win32_derive::dllexport]
pub fn SafeArrayCreateVector(ctx: &mut Context, vt: u16, lLbound: i32, cElements: u32) -> u32 {
    if vt == VT_RECORD {
        return 0;
    }
    create_vector(ctx, vt, lLbound, cElements, vt_size(vt))
}

/// A vector of `count` elements of `size` bytes, its data after the descriptor in one block.
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_CreateVector (ulSize 0 and not VT_RECORD: NULL)
fn create_vector(ctx: &mut Context, vt: u16, lLbound: i32, count: u32, size: u32) -> u32 {
    if size == 0 && vt != VT_RECORD {
        return 0;
    }
    // The type's own size is the running program's; a record's is what the caller measured.
    let size = if vt != VT_RECORD && size == vt_size(vt) {
        vt_size_in(ctx, vt)
    } else {
        size
    };
    let size_of_header = header(ctx);
    let Some(psa) = size
        .checked_mul(count)
        .and_then(|b| b.checked_add(size_of_header))
        .and_then(|bytes| alloc_block(ctx, bytes))
    else {
        return 0;
    };
    set_features(ctx, psa, vt);
    let features = rd16(ctx, psa.wrapping_add(OFF_FEATURES)).unwrap_or(0);
    wr16(ctx, psa, 1);
    wr16(
        ctx,
        psa.wrapping_add(OFF_FEATURES),
        features | FADF_CREATEVECTOR | elem_feature(vt),
    );
    wr32(ctx, psa.wrapping_add(4), size);
    set_data(ctx, psa, psa.wrapping_add(size_of_header));
    let bounds = psa.wrapping_add(off_bounds(ctx));
    wr32(ctx, bounds, count);
    wr32(ctx, bounds.wrapping_add(4), lLbound as u32);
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
    let Some(_busy) = Busy::enter(psa) else {
        return refuse_busy_destroy();
    };
    let Some(d) = desc(ctx, "SafeArrayDestroy", psa) else {
        return E_INVALIDARG;
    };
    if d.locks != 0 {
        return DISP_E_ARRAYISLOCKED;
    }
    destroy_data(ctx, "SafeArrayDestroy", psa, d);
    // destroy_data may have changed pvData or fFeatures.
    if let Some(d) = desc(ctx, "SafeArrayDestroy", psa) {
        destroy_descriptor(ctx, "SafeArrayDestroy", psa, d);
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
    if !wr_ptr(ctx, ppvData, data) {
        // Wine faults writing *ppvData; we fail instead. With the lock taken it's undone (so the
        // array isn't left locked with no pointer handed out) and E_INVALIDARG returned; a
        // failed lock's own error is returned as Wine would.
        crate::guest::bad_pointer("SafeArrayAccessData", ppvData);
        if hr == S_OK {
            SafeArrayUnlock(ctx, psa);
            return E_INVALIDARG;
        }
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
        Some(d) => match element_at(ctx, psa, d, rgIndices, false) {
            Err(hr) => hr,
            Ok(dest) => put(ctx, psa, d, dest, pvData),
        },
    };
    SafeArrayUnlock(ctx, psa);
    hr
}

fn put(ctx: &mut Context, psa: u32, d: Desc, dest: u32, pvData: u32) -> u32 {
    if d.features & FADF_VARIANT != 0 {
        super::ordinal10(ctx, dest, pvData)
    } else if d.features & FADF_BSTR != 0 {
        // Wine frees the old BSTR, then copies pvData; we copy first because putting the
        // element's own BSTR back would read a freed block. The end state is Wine's either way.
        let n = super::ordinal149(ctx, pvData);
        let copy = super::ordinal150(ctx, pvData, n);
        if let Some(old) = our_element(ctx, dest) {
            super::ordinal6(ctx, old);
        }
        wr_ptr(ctx, dest, copy);
        if copy == 0 { E_OUTOFMEMORY } else { S_OK }
    } else if d.features & (FADF_UNKNOWN | FADF_DISPATCH) != 0 {
        if pvData != 0 {
            crate::ole32::guest_method(ctx, pvData, 1, &[]);
        }
        if let Some(old) = our_element(ctx, dest).filter(|&o| o != 0) {
            crate::ole32::guest_method(ctx, old, 2, &[]);
        }
        wr_ptr(ctx, dest, pvData);
        S_OK
    } else if d.features & FADF_RECORD != 0 {
        let rec = record_info(ctx, psa);
        if rec == 0 {
            return refuse_records();
        }
        if d.cb == 0 {
            crate::guest::bad_pointer("SafeArrayPutElement", dest);
            return E_INVALIDARG;
        }
        if crate::guest::user_bytes(&ctx.memory, pvData, d.cb as usize).is_none() {
            crate::guest::bad_pointer("SafeArrayPutElement", pvData);
            return E_INVALIDARG;
        }
        if crate::guest::user_bytes(&ctx.memory, dest, d.cb as usize).is_none() {
            crate::guest::bad_pointer("SafeArrayPutElement", dest);
            return E_INVALIDARG;
        }
        // Wine: dlls/oleaut32/safearray.c SafeArrayPutElement (IRecordInfo::RecordCopy).
        crate::ole32::guest_method(ctx, rec, 1, &[]);
        let hr = crate::ole32::guest_method(ctx, rec, 5, &[pvData, dest]).unwrap_or(E_INVALIDARG);
        crate::ole32::guest_method(ctx, rec, 2, &[]);
        hr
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
        Some(d) => match element_at(ctx, psa, d, rgIndices, false) {
            Err(hr) => hr,
            Ok(src) => match foreign_element(ctx, d, src) {
                // Not ours to copy or AddRef: the program gets its own pointer back.
                Some(p) if crate::guest::write_ptr(ctx, pvData, p) => S_OK,
                Some(_) => {
                    crate::guest::bad_pointer("SafeArrayGetElement", pvData);
                    E_INVALIDARG
                }
                None => {
                    let hr = get(ctx, psa, d, src, pvData);
                    if hr == S_OK && ctx.cpu.long_mode() {
                        upper_half_of_element(ctx, d, src, pvData);
                    }
                    hr
                }
            },
        },
    };
    SafeArrayUnlock(ctx, psa);
    hr
}

// provenance: wine-port dlls/oleaut32/safearray.c SafeArrayGetElement (LGPL-2.1-or-later)
fn get(ctx: &mut Context, psa: u32, d: Desc, src: u32, pvData: u32) -> u32 {
    if d.features & FADF_VARIANT != 0 {
        wr16(ctx, pvData, 0);
        super::ordinal10(ctx, pvData, src)
    } else if d.features & FADF_BSTR != 0 {
        let b = rd32(ctx, src).unwrap_or(0);
        if b == 0 {
            if !wr32(ctx, pvData, 0) {
                crate::guest::bad_pointer("SafeArrayGetElement", pvData);
                return E_INVALIDARG;
            }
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
        let rec = record_info(ctx, psa);
        if rec == 0 {
            return refuse_records();
        }
        if d.cb == 0 {
            crate::guest::bad_pointer("SafeArrayGetElement", src);
            return E_INVALIDARG;
        }
        if crate::guest::user_bytes(&ctx.memory, src, d.cb as usize).is_none() {
            crate::guest::bad_pointer("SafeArrayGetElement", src);
            return E_INVALIDARG;
        }
        if crate::guest::user_bytes(&ctx.memory, pvData, d.cb as usize).is_none() {
            crate::guest::bad_pointer("SafeArrayGetElement", pvData);
            return E_INVALIDARG;
        }
        // Wine: dlls/oleaut32/safearray.c SafeArrayGetElement (IRecordInfo::RecordCopy).
        crate::ole32::guest_method(ctx, rec, 1, &[]);
        let hr = crate::ole32::guest_method(ctx, rec, 5, &[src, pvData]).unwrap_or(E_INVALIDARG);
        crate::ole32::guest_method(ctx, rec, 2, &[]);
        hr
    } else if copy_named(ctx, "SafeArrayGetElement", pvData, src, d.cb) {
        S_OK
    } else {
        E_INVALIDARG
    }
}

/// After `get` in a 64-bit program: the upper half of the pointer it gave, a new BSTR's (ours,
/// below 4 GB) or the element's interface's.
fn upper_half_of_element(ctx: &mut Context, d: Desc, src: u32, out: u32) {
    let upper = if d.features & FADF_BSTR != 0 {
        0
    } else if d.features & (FADF_UNKNOWN | FADF_DISPATCH) != 0 {
        rd32(ctx, src.wrapping_add(4)).unwrap_or(0)
    } else {
        return;
    };
    wr32(ctx, out.wrapping_add(4), upper);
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

const E_POINTER: u32 = 0x8000_4003;
const FADF_AUTO: u16 = 0x0001;
const FADF_EMBEDDED: u16 = 0x0004;
const FADF_FIXEDSIZE: u16 = 0x0010;
/// Features SafeArrayCopy and SafeArrayCopyData don't carry over.
// Wine: dlls/oleaut32/safearray.c ignored_copy_features
const IGNORED_COPY_FEATURES: u16 =
    FADF_AUTO | FADF_STATIC | FADF_EMBEDDED | FADF_FIXEDSIZE | FADF_CREATEVECTOR;

/// How deep SafeArrayCopy may nest (a VARIANT array holding arrays copies each through
/// VariantCopy). Wine recurses without a limit, so an array that contains itself overflows the
/// stack; here the copy past this depth is refused through faked!.
const MAX_COPY_DEPTH: u32 = 64;

thread_local! {
    static COPY_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// The arrays being copied (from or into) or destroyed now. An array that contains itself
    /// (directly or through other arrays) reaches itself again inside that work: Wine recurses
    /// until the stack overflows (a copy also fans out, N^depth copies for N such elements);
    /// here the inner call is refused through faked!.
    static BUSY: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Process-wide map of IRecordInfo pointers stored by SafeArraySetRecordInfo at psa-4 so a
/// VT_RECORD SAFEARRAY created on one thread can be copied or destroyed on another. A DWORD at
/// psa-4 that SafeArraySetRecordInfo did not store (e.g. a forged FADF_RECORD over a VARTYPE)
/// isn't called as an interface. Never held across guest callbacks.
static RECORD_INFOS: std::sync::Mutex<std::collections::BTreeMap<u32, u32>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// `psa` marked busy (being copied or destroyed) until dropped.
struct Busy(u32);

impl Busy {
    /// None when `psa` is busy already (the call is inside that array's own copy or destroy).
    fn enter(psa: u32) -> Option<Busy> {
        BUSY.with(|b| {
            let mut b = b.borrow_mut();
            if b.contains(&psa) {
                return None;
            }
            b.push(psa);
            Some(Busy(psa))
        })
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.with(|b| b.borrow_mut().retain(|&p| p != self.0));
    }
}

/// A copy from or into an array already being copied or destroyed: refused, E_UNEXPECTED.
fn refuse_busy_copy() -> u32 {
    crate::faked::faked!(
        kind: "refused",
        "oleaut32",
        "SafeArrayCopy/CopyData: an array already being copied or destroyed (it contains itself) isn't copied again: E_UNEXPECTED"
    );
    E_UNEXPECTED
}

/// A destroy of an array already being copied or destroyed: refused, DISP_E_ARRAYISLOCKED
/// (the outer call frees it).
fn refuse_busy_destroy() -> u32 {
    crate::faked::faked!(
        kind: "refused",
        "oleaut32",
        "SafeArrayDestroy/DestroyData/DestroyDescriptor: an array already being copied or destroyed (it contains itself) isn't destroyed again: DISP_E_ARRAYISLOCKED"
    );
    DISP_E_ARRAYISLOCKED
}

/// Where a record array's IRecordInfo is: the pointer that ends where the descriptor starts.
fn record_info_at(ctx: &Context, psa: u32) -> u32 {
    psa.wrapping_sub(crate::guest::ptr_size(ctx))
}

/// The IRecordInfo before the descriptor when SafeArraySetRecordInfo stored it there, else 0 (a
/// nonzero value it didn't store is refused through faked!, not called).
fn record_info(ctx: &Context, psa: u32) -> u32 {
    let held = crate::guest::read_ptr(ctx, record_info_at(ctx, psa)).unwrap_or(0);
    if held == 0 {
        return 0;
    }
    // One above 4 GB is none that was stored.
    let held = u32::try_from(held).unwrap_or(0);
    let known = RECORD_INFOS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&psa)
        == Some(&held);
    if known {
        return held;
    }
    crate::faked::faked!(
        kind: "refused",
        "oleaut32",
        "SafeArray: a record array's psa-4 DWORD wasn't stored by SafeArraySetRecordInfo (a VARTYPE, say): it isn't called as an IRecordInfo"
    );
    0
}

/// A zeroed descriptor for `dims` dimensions (cDims set, nothing else): E_INVALIDARG for 0 or
/// 65536+ dimensions, E_OUTOFMEMORY when the heap is full.
// Wine: dlls/oleaut32/safearray.c SafeArrayAllocDescriptor, SAFEARRAY_AllocDescriptor
fn alloc_descriptor(ctx: &mut Context, dims: u32) -> Result<u32, u32> {
    if dims == 0 || dims >= 0x1_0000 {
        return Err(E_INVALIDARG);
    }
    let size = dims
        .wrapping_sub(1)
        .checked_mul(BOUND)
        .and_then(|b| b.checked_add(header(ctx)))
        .ok_or(E_OUTOFMEMORY)?;
    let psa = alloc_block(ctx, size).ok_or(E_OUTOFMEMORY)?;
    wr16(ctx, psa, dims as u16);
    Ok(psa)
}

/// alloc_descriptor with the type's features and hidden data, and its element size (0 for a
/// type a SAFEARRAY can't hold, logged as Wine warns). No element feature (FADF_BSTR etc.).
// Wine: dlls/oleaut32/safearray.c SafeArrayAllocDescriptorEx
fn alloc_descriptor_ex(ctx: &mut Context, vt: u16, dims: u32) -> Result<u32, u32> {
    let cb = vt_size_in(ctx, vt);
    if cb == 0 {
        log::warn!("SafeArrayAllocDescriptorEx: a descriptor with an invalid VARTYPE {vt}");
    }
    let psa = alloc_descriptor(ctx, dims)?;
    set_features(ctx, psa, vt);
    wr32(ctx, psa.wrapping_add(4), cb);
    Ok(psa)
}

/// Writes a new descriptor to `*out`; when that write fails it's freed, logged, E_INVALIDARG.
fn hand_out(ctx: &mut Context, call: &str, out: u32, made: Result<u32, u32>) -> u32 {
    match made {
        Err(hr) => hr,
        Ok(psa) => {
            if wr_ptr(ctx, out, psa) {
                return S_OK;
            }
            crate::guest::bad_pointer(call, out);
            free(ctx, psa.wrapping_sub(HIDDEN));
            E_INVALIDARG
        }
    }
}

/// SafeArrayAllocDescriptor (ordinal 36): a zeroed descriptor of cDims dimensions in
/// *ppsaOut. E_INVALIDARG for 0 or 65536+ dimensions, then E_POINTER for a NULL ppsaOut.
// Wine: dlls/oleaut32/safearray.c SafeArrayAllocDescriptor
#[win32_derive::dllexport]
pub fn SafeArrayAllocDescriptor(ctx: &mut Context, cDims: u32, ppsaOut: u32) -> u32 {
    if cDims == 0 || cDims >= 0x1_0000 {
        return E_INVALIDARG;
    }
    if ppsaOut == 0 {
        return E_POINTER;
    }
    let made = alloc_descriptor(ctx, cDims);
    hand_out(ctx, "SafeArrayAllocDescriptor", ppsaOut, made)
}

/// SafeArrayAllocDescriptorEx (ordinal 41): SafeArrayAllocDescriptor, then the type's
/// features (FADF_HAVEVARTYPE, FADF_HAVEIID or FADF_RECORD) and element size.
// Wine: dlls/oleaut32/safearray.c SafeArrayAllocDescriptorEx
#[win32_derive::dllexport]
pub fn SafeArrayAllocDescriptorEx(ctx: &mut Context, vt: u16, cDims: u32, ppsaOut: u32) -> u32 {
    if cDims == 0 || cDims >= 0x1_0000 {
        return E_INVALIDARG;
    }
    if ppsaOut == 0 {
        return E_POINTER;
    }
    let made = alloc_descriptor_ex(ctx, vt, cDims);
    hand_out(ctx, "SafeArrayAllocDescriptorEx", ppsaOut, made)
}

/// SafeArrayAllocData (ordinal 37): E_INVALIDARG for NULL; otherwise a zeroed block of the
/// element count times cbElements as pvData (any old pvData isn't freed, as in Wine),
/// E_OUTOFMEMORY when it can't be had (or the size overflows 32 bits).
// Wine: dlls/oleaut32/safearray.c SafeArrayAllocData
#[win32_derive::dllexport]
pub fn SafeArrayAllocData(ctx: &mut Context, psa: u32) -> u32 {
    if psa == 0 {
        return E_INVALIDARG;
    }
    let Some(d) = desc(ctx, "SafeArrayAllocData", psa) else {
        return E_INVALIDARG;
    };
    let data = cell_count(ctx, psa, d.dims)
        .and_then(|c| c.checked_mul(d.cb))
        .and_then(|bytes| alloc_zeroed(ctx, bytes));
    let Some(data) = data else {
        return E_OUTOFMEMORY;
    };
    set_data(ctx, psa, data);
    S_OK
}

/// SafeArrayDestroyDescriptor (ordinal 38): NULL is S_OK; locked DISP_E_ARRAYISLOCKED;
/// otherwise a record array's IRecordInfo Released, a vector's elements cleared (unless
/// already deleted) and the descriptor freed. A non-vector's data isn't touched.
// Wine: dlls/oleaut32/safearray.c SafeArrayDestroyDescriptor
#[win32_derive::dllexport]
pub fn SafeArrayDestroyDescriptor(ctx: &mut Context, psa: u32) -> u32 {
    if psa == 0 {
        return S_OK;
    }
    let Some(_busy) = Busy::enter(psa) else {
        return refuse_busy_destroy();
    };
    match desc(ctx, "SafeArrayDestroyDescriptor", psa) {
        Some(d) => destroy_descriptor(ctx, "SafeArrayDestroyDescriptor", psa, d),
        None => E_INVALIDARG,
    }
}

/// SafeArrayDestroyData (ordinal 39): NULL is E_INVALIDARG; locked DISP_E_ARRAYISLOCKED;
/// otherwise the elements cleared, then a static array's data zeroed, a vector's pvData NULL
/// and FADF_CREATEVECTOR cleared (Windows; Wine marks it FADF_DATADELETED), any other's freed
/// (pvData NULL). An array already being copied or destroyed is refused (refuse_busy_destroy).
// Wine: dlls/oleaut32/safearray.c SafeArrayDestroyData
#[win32_derive::dllexport]
pub fn SafeArrayDestroyData(ctx: &mut Context, psa: u32) -> u32 {
    if psa == 0 {
        return E_INVALIDARG;
    }
    let Some(_busy) = Busy::enter(psa) else {
        return refuse_busy_destroy();
    };
    match desc(ctx, "SafeArrayDestroyData", psa) {
        Some(d) => destroy_data(ctx, "SafeArrayDestroyData", psa, d),
        None => E_INVALIDARG,
    }
}

/// SafeArrayPtrOfIndex (ordinal 148): E_INVALIDARG for a NULL argument; DISP_E_BADINDEX for an
/// index outside its dimension; otherwise *ppvData = the element's address (no lock taken).
// Wine: dlls/oleaut32/safearray.c SafeArrayPtrOfIndex
#[win32_derive::dllexport]
pub fn SafeArrayPtrOfIndex(ctx: &mut Context, psa: u32, rgIndices: u32, ppvData: u32) -> u32 {
    if psa == 0 || rgIndices == 0 || ppvData == 0 {
        return E_INVALIDARG;
    }
    let Some(d) = desc(ctx, "SafeArrayPtrOfIndex", psa) else {
        return E_INVALIDARG;
    };
    match element_at(ctx, psa, d, rgIndices, true) {
        Err(hr) => hr,
        Ok(p) => {
            if !wr_ptr(ctx, ppvData, p) {
                crate::guest::bad_pointer("SafeArrayPtrOfIndex", ppvData);
                return E_INVALIDARG;
            }
            S_OK
        }
    }
}

/// Copies `src`'s elements over `dst`'s (same shape, already checked): S_OK for no source
/// data; E_INVALIDARG for no destination data or deleted source data; otherwise dst's
/// features become src's (keeping its FADF_CREATEVECTOR), each element copied (VARIANTs by
/// VariantCopy, BSTRs as new strings with the old freed, interfaces AddRef'd with the old
/// Released, anything else as bytes) and the IID or VARTYPE copied to dst's hidden bytes.
// Wine: dlls/oleaut32/safearray.c SAFEARRAY_CopyData
fn copy_data(ctx: &mut Context, call: &str, src: u32, sd: Desc, dst: u32, dd: Desc) -> u32 {
    if sd.data == 0 {
        return S_OK;
    }
    if dd.data == 0 || sd.features & FADF_DATADELETED != 0 {
        return E_INVALIDARG;
    }
    let Some(cells) = cell_count(ctx, src, sd.dims) else {
        crate::guest::bad_pointer(call, src);
        return E_INVALIDARG;
    };
    if sd.features & FADF_RECORD != 0 && sd.features & (FADF_UNKNOWN | FADF_DISPATCH) == 0 {
        let rec = record_info(ctx, src);
        if rec == 0 {
            return refuse_records();
        }
        if sd.cb == 0 {
            crate::guest::bad_pointer(call, sd.data);
            return E_INVALIDARG;
        }
        let Some(total_bytes) = cells.checked_mul(sd.cb) else {
            crate::guest::bad_pointer(call, sd.data);
            return E_INVALIDARG;
        };
        if total_bytes != 0
            && (crate::guest::user_bytes(&ctx.memory, sd.data, total_bytes as usize).is_none()
                || crate::guest::user_bytes(&ctx.memory, dd.data, total_bytes as usize).is_none())
        {
            crate::guest::bad_pointer(call, sd.data);
            return E_INVALIDARG;
        }
        let features = (dd.features & FADF_CREATEVECTOR) | (sd.features & !IGNORED_COPY_FEATURES);
        wr16(ctx, dst.wrapping_add(OFF_FEATURES), features);
        // Wine: dlls/oleaut32/safearray.c SAFEARRAY_CopyData (SafeArrayGetRecordInfo,
        // IRecordInfo::RecordCopy per element, SafeArraySetRecordInfo, update cbElements, Release).
        crate::ole32::guest_method(ctx, rec, 1, &[]);
        let mut hr = S_OK;
        for i in 0..cells {
            let s = sd.data.wrapping_add(i.wrapping_mul(sd.cb));
            let t = dd.data.wrapping_add(i.wrapping_mul(sd.cb));
            hr = crate::ole32::guest_method(ctx, rec, 5, &[s, t]).unwrap_or(E_INVALIDARG);
            if hr & 0x8000_0000 != 0 {
                break;
            }
        }
        SafeArraySetRecordInfo(ctx, dst, rec);
        wr32(ctx, dst.wrapping_add(4), sd.cb);
        crate::ole32::guest_method(ctx, rec, 2, &[]);
        return hr;
    }
    let features = (dd.features & FADF_CREATEVECTOR) | (sd.features & !IGNORED_COPY_FEATURES);
    wr16(ctx, dst.wrapping_add(OFF_FEATURES), features);
    let step = |i: u32, size: u32| i.wrapping_mul(size);
    let (variant, pointer) = (vt_size_in(ctx, VT_VARIANT), crate::guest::ptr_size(ctx));
    if sd.features & FADF_VARIANT != 0 {
        for i in 0..cells {
            let (s, t) = (
                sd.data.wrapping_add(step(i, variant)),
                dd.data.wrapping_add(step(i, variant)),
            );
            let hr = super::ordinal10(ctx, t, s);
            if hr & 0x8000_0000 != 0 {
                log::warn!("{call}: VariantCopy of element {i} failed: {hr:#x}");
            }
        }
    } else if sd.features & FADF_BSTR != 0 {
        for i in 0..cells {
            let (s, t) = (
                sd.data.wrapping_add(step(i, pointer)),
                dd.data.wrapping_add(step(i, pointer)),
            );
            let whole = crate::guest::read_ptr(ctx, s).unwrap_or(0);
            // Wine frees the old string first; copying first keeps a copy onto itself sound.
            let copy = match u32::try_from(whole) {
                Ok(0) => 0,
                Ok(b) => {
                    let n = super::ordinal149(ctx, b);
                    u64::from(super::ordinal150(ctx, b, n))
                }
                // Not ours: the pointer itself is copied.
                Err(_) => whole,
            };
            if let Some(old) = our_element(ctx, t) {
                super::ordinal6(ctx, old);
            }
            crate::guest::write_ptr(ctx, t, copy);
            if whole != 0 && copy == 0 {
                return E_OUTOFMEMORY;
            }
        }
    } else if sd.features & (FADF_UNKNOWN | FADF_DISPATCH) != 0 {
        for i in 0..cells {
            let (s, t) = (
                sd.data.wrapping_add(step(i, pointer)),
                dd.data.wrapping_add(step(i, pointer)),
            );
            // The whole pointer is copied; one above 4 GB is no object of ours to AddRef.
            let whole = crate::guest::read_ptr(ctx, s).unwrap_or(0);
            let obj = u32::try_from(whole).unwrap_or(0);
            // AddRef before the Release, so a copy onto itself doesn't free the object.
            if obj != 0 {
                crate::ole32::guest_method(ctx, obj, 1, &[]);
            }
            if let Some(old) = our_element(ctx, t).filter(|&o| o != 0) {
                crate::ole32::guest_method(ctx, old, 2, &[]);
            }
            crate::guest::write_ptr(ctx, t, whole);
        }
    } else {
        let Some(bytes) = cells.checked_mul(sd.cb) else {
            crate::guest::bad_pointer(call, src);
            return E_INVALIDARG;
        };
        if !copy_named(ctx, call, dd.data, sd.data, bytes) {
            return E_INVALIDARG;
        }
    }
    if sd.features & FADF_HAVEIID != 0 {
        let iid = crate::guest::user_bytes(&ctx.memory, src.wrapping_sub(HIDDEN), 16)
            .and_then(|b| <[u8; 16]>::try_from(b).ok());
        if let Some(iid) = iid {
            crate::guest::write_user(&mut ctx.memory, dst.wrapping_sub(HIDDEN), &iid);
        }
    } else if sd.features & FADF_HAVEVARTYPE != 0 {
        let vt = rd32(ctx, src.wrapping_sub(4)).unwrap_or(0);
        wr32(ctx, dst.wrapping_sub(4), vt);
    }
    S_OK
}

/// SafeArrayCopyData (ordinal 412): E_INVALIDARG for a NULL array or a different cDims,
/// cbElements or dimension size; otherwise the source's elements copied over the target's.
// Wine: dlls/oleaut32/safearray.c SafeArrayCopyData
#[win32_derive::dllexport]
pub fn SafeArrayCopyData(ctx: &mut Context, psaSource: u32, psaTarget: u32) -> u32 {
    if psaSource == 0 || psaTarget == 0 {
        return E_INVALIDARG;
    }
    let (Some(sd), Some(dd)) = (
        desc(ctx, "SafeArrayCopyData", psaSource),
        desc(ctx, "SafeArrayCopyData", psaTarget),
    ) else {
        return E_INVALIDARG;
    };
    if sd.dims != dd.dims || sd.cb != dd.cb {
        return E_INVALIDARG;
    }
    for i in 0..u32::from(sd.dims) {
        match (bound(ctx, psaSource, i), bound(ctx, psaTarget, i)) {
            (Some((a, _)), Some((b, _))) if a == b => {}
            _ => return E_INVALIDARG,
        }
    }
    // A copy onto itself marks the array once.
    let Some(_src) = Busy::enter(psaSource) else {
        return refuse_busy_copy();
    };
    let _dst = if psaTarget == psaSource {
        None
    } else {
        match Busy::enter(psaTarget) {
            Some(b) => Some(b),
            None => return refuse_busy_copy(),
        }
    };
    copy_data(ctx, "SafeArrayCopyData", psaSource, sd, psaTarget, dd)
}

/// SafeArrayCopy (ordinal 27): E_INVALIDARG for a NULL ppsaOut; *ppsaOut = NULL, then S_OK for
/// a NULL array, E_INVALIDARG for cbElements 0; otherwise a new array of the same type (by
/// SafeArrayGetVartype when it has one, else the source's features less the ignored ones and
/// its cbElements), bounds and a deep copy of its data in *ppsaOut.
// Wine: dlls/oleaut32/safearray.c SafeArrayCopy
#[win32_derive::dllexport]
pub fn SafeArrayCopy(ctx: &mut Context, psa: u32, ppsaOut: u32) -> u32 {
    if ppsaOut == 0 {
        return E_INVALIDARG;
    }
    if !wr_ptr(ctx, ppsaOut, 0) {
        crate::guest::bad_pointer("SafeArrayCopy", ppsaOut);
        return E_INVALIDARG;
    }
    if psa == 0 {
        return S_OK;
    }
    let Some(sd) = desc(ctx, "SafeArrayCopy", psa) else {
        return E_INVALIDARG;
    };
    if sd.cb == 0 {
        return E_INVALIDARG;
    }
    let Some(_busy) = Busy::enter(psa) else {
        return refuse_busy_copy();
    };
    let depth = COPY_DEPTH.with(|d| d.get());
    if depth >= MAX_COPY_DEPTH {
        crate::faked::faked!(
            kind: "refused",
            "oleaut32",
            "SafeArrayCopy: arrays nested past 64 deep (an array that contains itself) aren't copied: E_UNEXPECTED"
        );
        return E_UNEXPECTED;
    }
    COPY_DEPTH.with(|d| d.set(depth.wrapping_add(1)));
    let hr = copy_array(ctx, psa, sd, ppsaOut);
    COPY_DEPTH.with(|d| d.set(depth));
    hr
}

fn copy_array(ctx: &mut Context, psa: u32, sd: Desc, ppsaOut: u32) -> u32 {
    let dims = u32::from(sd.dims);
    let made = if sd.features & (FADF_RECORD | FADF_HAVEIID | FADF_HAVEVARTYPE) != 0 {
        match vartype(sd, rd32(ctx, psa.wrapping_sub(4))) {
            Some(vt) => alloc_descriptor_ex(ctx, vt, dims),
            None => Err(E_INVALIDARG),
        }
    } else {
        alloc_descriptor(ctx, dims).inspect(|&new| {
            wr16(
                ctx,
                new.wrapping_add(OFF_FEATURES),
                sd.features & !IGNORED_COPY_FEATURES,
            );
            wr32(ctx, new.wrapping_add(4), sd.cb);
        })
    };
    let new = match made {
        Ok(new) => new,
        Err(hr) => return hr,
    };
    let bounds = dims.checked_mul(BOUND).unwrap_or(0);
    let at_bounds = off_bounds(ctx);
    let src_bounds = psa.wrapping_add(at_bounds);
    let fail = |ctx: &mut Context, hr: u32| {
        free(ctx, new.wrapping_sub(HIDDEN));
        hr
    };
    if !copy_named(
        ctx,
        "SafeArrayCopy",
        new.wrapping_add(at_bounds),
        src_bounds,
        bounds,
    ) {
        return fail(ctx, E_INVALIDARG);
    }
    let data = cell_count(ctx, psa, sd.dims)
        .and_then(|c| c.checked_mul(sd.cb))
        .and_then(|bytes| alloc_zeroed(ctx, bytes));
    let Some(data) = data else {
        return fail(ctx, E_OUTOFMEMORY);
    };
    set_data(ctx, new, data);
    let Some(dd) = desc(ctx, "SafeArrayCopy", new) else {
        free(ctx, data);
        return fail(ctx, E_INVALIDARG);
    };
    let hr = copy_data(ctx, "SafeArrayCopy", psa, sd, new, dd);
    if (hr as i32) < 0 {
        // A BSTR copy out of memory: the strings copied before it are freed with the copy
        // (Wine frees only pvData, leaking them).
        if hr == E_OUTOFMEMORY
            && let Some(nd) = desc(ctx, "SafeArrayCopy", new)
        {
            forget_foreign(ctx, new, nd, 0);
            clear_elements(ctx, "SafeArrayCopy", new, nd, 0);
        }
        if sd.features & FADF_RECORD != 0 {
            SafeArraySetRecordInfo(ctx, new, 0);
        }
        free(ctx, data);
        return fail(ctx, hr);
    }
    wr_ptr(ctx, ppsaOut, new);
    hr
}

/// SafeArrayRedim (ordinal 40): E_INVALIDARG for a NULL argument; DISP_E_ARRAYISLOCKED for a
/// locked or FADF_FIXEDSIZE array; otherwise the stored-first bound (the last dimension) gets
/// the new lLbound and cElements: shrinking clears the elements past the new end, growing
/// moves the data to a new zero-filled block. A vector (data inside the descriptor's block), an
/// FADF_STATIC, FADF_EMBEDDED or FADF_AUTO array, or one whose pvData isn't a live process heap
/// block isn't grown: Wine frees that pointer anyway; refused through faked!.
// Wine: dlls/oleaut32/safearray.c SafeArrayRedim
#[win32_derive::dllexport]
pub fn SafeArrayRedim(ctx: &mut Context, psa: u32, psabound: u32) -> u32 {
    if psa == 0 || psabound == 0 {
        return E_INVALIDARG;
    }
    let Some(d) = desc(ctx, "SafeArrayRedim", psa) else {
        return E_INVALIDARG;
    };
    if d.features & FADF_FIXEDSIZE != 0 || d.locks != 0 {
        return DISP_E_ARRAYISLOCKED;
    }
    let (Some(count), Some(lbound)) = (rd32(ctx, psabound), rd32(ctx, psabound.wrapping_add(4)))
    else {
        crate::guest::bad_pointer("SafeArrayRedim", psabound);
        return E_INVALIDARG;
    };
    let Some((old, _)) = bound(ctx, psa, 0) else {
        return E_INVALIDARG;
    };
    if count > old && d.features & FADF_CREATEVECTOR != 0 {
        crate::faked::faked!(
            kind: "refused",
            "oleaut32",
            "SafeArrayRedim: a vector isn't grown (its data is inside the descriptor's block): E_NOTIMPL"
        );
        return E_NOTIMPL;
    }
    let foreign = d.features & (FADF_STATIC | FADF_EMBEDDED | FADF_AUTO) != 0
        || !crate::kernel32::lock()
            .process_heap
            .is_live(&ctx.memory, d.data);
    if count > old && d.data != 0 && foreign {
        crate::faked::faked!(
            kind: "refused",
            "oleaut32",
            "SafeArrayRedim: an array whose data isn't its own heap block (FADF_STATIC, FADF_EMBEDDED, FADF_AUTO or a pvData the program set) isn't grown: E_NOTIMPL"
        );
        return E_NOTIMPL;
    }
    let hr = SafeArrayLock(ctx, psa);
    if hr != S_OK {
        return hr;
    }
    let hr = redim(ctx, psa, d, old, count, lbound);
    SafeArrayUnlock(ctx, psa);
    hr
}

fn redim(ctx: &mut Context, psa: u32, d: Desc, old: u32, count: u32, lbound: u32) -> u32 {
    let at = psa.wrapping_add(off_bounds(ctx));
    wr32(ctx, at.wrapping_add(4), lbound);
    if count == old {
        return S_OK;
    }
    // The elements in one step of the changed (stored-first) bound: the product of the
    // other dimensions' counts.
    let mut rest = Some(1u32);
    for i in 1..u32::from(d.dims) {
        rest = rest.and_then(|r| bound(ctx, psa, i).and_then(|(c, _)| r.checked_mul(c)));
    }
    let Some((rest, cells)) = rest.and_then(|r| Some((r, r.checked_mul(old)?))) else {
        crate::guest::bad_pointer("SafeArrayRedim", psa);
        return E_INVALIDARG;
    };
    if count < old {
        // Shorten the last dimension: the cells from count * rest (below cells, so no overflow).
        let start = rest.checked_mul(count).unwrap_or(cells);
        forget_foreign(ctx, psa, d, start);
        clear_elements(ctx, "SafeArrayRedim", psa, d, start);
    } else {
        let old_size = cells.checked_mul(d.cb);
        let new_size = rest.checked_mul(count).and_then(|c| c.checked_mul(d.cb));
        let (Some(old_size), Some(new_size)) = (old_size, new_size) else {
            return E_OUTOFMEMORY;
        };
        let Some(data) = alloc_zeroed(ctx, new_size) else {
            return E_OUTOFMEMORY;
        };
        if old_size != 0 && !copy_named(ctx, "SafeArrayRedim", data, d.data, old_size) {
            free(ctx, data);
            return E_INVALIDARG;
        }
        if d.data != 0 {
            free(ctx, d.data);
        }
        set_data(ctx, psa, data);
    }
    wr32(ctx, at, count);
    S_OK
}

/// The VARTYPE an array's features name: VT_RECORD, VT_DISPATCH or VT_UNKNOWN (with an IID),
/// else the hidden VARTYPE (FADF_HAVEVARTYPE); None without any of them.
// Wine: dlls/oleaut32/safearray.c SafeArrayGetVartype
fn vartype(d: Desc, hidden: Option<u32>) -> Option<u16> {
    if d.features & FADF_RECORD != 0 {
        Some(VT_RECORD)
    } else if d.features & (FADF_HAVEIID | FADF_DISPATCH) == FADF_HAVEIID | FADF_DISPATCH {
        Some(VT_DISPATCH)
    } else if d.features & FADF_HAVEIID != 0 {
        Some(VT_UNKNOWN)
    } else if d.features & FADF_HAVEVARTYPE != 0 {
        hidden.map(|v| v as u16)
    } else {
        None
    }
}

/// SafeArrayGetVartype (ordinal 77): *pvt = the array's VARTYPE; E_INVALIDARG for a NULL
/// argument or an array that doesn't record one.
// Wine: dlls/oleaut32/safearray.c SafeArrayGetVartype
#[win32_derive::dllexport]
pub fn SafeArrayGetVartype(ctx: &mut Context, psa: u32, pvt: u32) -> u32 {
    if psa == 0 || pvt == 0 {
        return E_INVALIDARG;
    }
    let Some(d) = desc(ctx, "SafeArrayGetVartype", psa) else {
        return E_INVALIDARG;
    };
    let Some(vt) = vartype(d, rd32(ctx, psa.wrapping_sub(4))) else {
        return E_INVALIDARG;
    };
    if !wr16(ctx, pvt, vt) {
        crate::guest::bad_pointer("SafeArrayGetVartype", pvt);
        return E_INVALIDARG;
    }
    S_OK
}

/// The features of `psa` when `flag` is among them; None (E_INVALIDARG) otherwise.
fn with_feature(ctx: &Context, call: &str, psa: u32, flag: u16) -> Option<Desc> {
    if psa == 0 {
        return None;
    }
    desc(ctx, call, psa).filter(|d| d.features & flag != 0)
}

/// SafeArraySetRecordInfo (ordinal 44): E_INVALIDARG for NULL or an array without
/// FADF_RECORD; otherwise the new IRecordInfo AddRef'd, the old one (at psa-4) Released and
/// the new one stored.
// Wine: dlls/oleaut32/safearray.c SafeArraySetRecordInfo
#[win32_derive::dllexport]
pub fn SafeArraySetRecordInfo(ctx: &mut Context, psa: u32, pRinfo: u32) -> u32 {
    if with_feature(ctx, "SafeArraySetRecordInfo", psa, FADF_RECORD).is_none() {
        return E_INVALIDARG;
    }
    if pRinfo != 0 {
        crate::ole32::guest_method(ctx, pRinfo, 1, &[]);
    }
    let old = record_info(ctx, psa);
    if old != 0 {
        crate::ole32::guest_method(ctx, old, 2, &[]);
    }
    let at = record_info_at(ctx, psa);
    if crate::guest::write_ptr(ctx, at, u64::from(pRinfo)) && pRinfo != 0 {
        RECORD_INFOS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(psa, pRinfo);
    } else {
        RECORD_INFOS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&psa);
    }
    S_OK
}

/// SafeArrayGetRecordInfo (ordinal 45): E_INVALIDARG for a NULL argument or an array without
/// FADF_RECORD; otherwise *pRinfo = the stored IRecordInfo, AddRef'd.
// Wine: dlls/oleaut32/safearray.c SafeArrayGetRecordInfo
#[win32_derive::dllexport]
pub fn SafeArrayGetRecordInfo(ctx: &mut Context, psa: u32, pRinfo: u32) -> u32 {
    if pRinfo == 0 || with_feature(ctx, "SafeArrayGetRecordInfo", psa, FADF_RECORD).is_none() {
        return E_INVALIDARG;
    }
    let rec = record_info(ctx, psa);
    if !wr_ptr(ctx, pRinfo, rec) {
        crate::guest::bad_pointer("SafeArrayGetRecordInfo", pRinfo);
        return E_INVALIDARG;
    }
    if rec != 0 {
        crate::ole32::guest_method(ctx, rec, 1, &[]);
    }
    S_OK
}

/// SafeArraySetIID (ordinal 57): E_INVALIDARG for a NULL argument or an array without
/// FADF_HAVEIID; otherwise the 16-byte GUID stored before the descriptor.
// Wine: dlls/oleaut32/safearray.c SafeArraySetIID
#[win32_derive::dllexport]
pub fn SafeArraySetIID(ctx: &mut Context, psa: u32, guid: u32) -> u32 {
    if guid == 0 || with_feature(ctx, "SafeArraySetIID", psa, FADF_HAVEIID).is_none() {
        return E_INVALIDARG;
    }
    if copy_named(ctx, "SafeArraySetIID", psa.wrapping_sub(HIDDEN), guid, 16) {
        S_OK
    } else {
        E_INVALIDARG
    }
}

/// SafeArrayGetIID (ordinal 67): E_INVALIDARG for a NULL argument or an array without
/// FADF_HAVEIID; otherwise *pGuid = the GUID stored before the descriptor.
// Wine: dlls/oleaut32/safearray.c SafeArrayGetIID
#[win32_derive::dllexport]
pub fn SafeArrayGetIID(ctx: &mut Context, psa: u32, pGuid: u32) -> u32 {
    if pGuid == 0 || with_feature(ctx, "SafeArrayGetIID", psa, FADF_HAVEIID).is_none() {
        return E_INVALIDARG;
    }
    if copy_named(ctx, "SafeArrayGetIID", pGuid, psa.wrapping_sub(HIDDEN), 16) {
        S_OK
    } else {
        E_INVALIDARG
    }
}

/// Calls `IRecordInfo::GetSize` (vtable slot 8) on `rec`, ignoring its HRESULT (as Windows
/// and Wine do), and returns the written element size; None if `rec` is not a readable COM
/// object or the scratch allocation fails.
// Wine: dlls/oleaut32/safearray.c SafeArrayCreateEx / SafeArrayCreateVectorEx
fn record_info_get_size(ctx: &mut Context, rec: u32) -> Option<u32> {
    let out = alloc_zeroed(ctx, 4)?;
    let called = crate::ole32::guest_method(ctx, rec, 8, &[out]);
    let size = rd32(ctx, out).unwrap_or(0);
    free(ctx, out);
    called.map(|_| size)
}

/// SafeArrayCreateEx (ordinal 42): SafeArrayCreate, with pvExtra an interface array's IID or
/// a VT_RECORD array's IRecordInfo. VT_RECORD without an IRecordInfo is NULL; with one,
/// queries `IRecordInfo::GetSize` and attaches it via `SafeArraySetRecordInfo`.
// Wine: dlls/oleaut32/safearray.c SafeArrayCreateEx
// provenance: wine-port dlls/oleaut32/safearray.c SafeArrayCreateEx (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn SafeArrayCreateEx(
    ctx: &mut Context,
    vt: u16,
    cDims: u32,
    rgsabound: u32,
    pvExtra: u32,
) -> u32 {
    let size = if vt == VT_RECORD {
        if pvExtra == 0 {
            return 0;
        }
        let Some(sz) = record_info_get_size(ctx, pvExtra) else {
            return 0;
        };
        sz
    } else {
        0
    };
    let psa = create(ctx, vt, cDims, rgsabound, size);
    if psa != 0 && pvExtra != 0 {
        if vt == VT_RECORD {
            SafeArraySetRecordInfo(ctx, psa, pvExtra);
        } else if vt == VT_UNKNOWN || vt == VT_DISPATCH {
            SafeArraySetIID(ctx, psa, pvExtra);
        }
    }
    psa
}

/// SafeArrayCreateVectorEx (ordinal 43): SafeArrayCreateVector, with pvExtra an interface
/// vector's IID or a VT_RECORD vector's IRecordInfo.
// Wine: dlls/oleaut32/safearray.c SafeArrayCreateVectorEx
// provenance: wine-port dlls/oleaut32/safearray.c SafeArrayCreateVectorEx (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn SafeArrayCreateVectorEx(
    ctx: &mut Context,
    vt: u16,
    lLbound: i32,
    cElements: u32,
    pvExtra: u32,
) -> u32 {
    let size = if vt == VT_RECORD {
        if pvExtra == 0 {
            return 0;
        }
        let Some(sz) = record_info_get_size(ctx, pvExtra) else {
            return 0;
        };
        sz
    } else {
        vt_size(vt)
    };
    let psa = create_vector(ctx, vt, lLbound, cElements, size);
    if psa != 0 && pvExtra != 0 {
        if vt == VT_RECORD {
            SafeArraySetRecordInfo(ctx, psa, pvExtra);
        } else if vt == VT_UNKNOWN || vt == VT_DISPATCH {
            SafeArraySetIID(ctx, psa, pvExtra);
        }
    }
    psa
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

/// SafeArrayCopy.
// Wine: dlls/oleaut32/oleaut32.spec 27 SafeArrayCopy
#[win32_derive::dllexport]
pub fn ordinal27(ctx: &mut Context, psa: u32, ppsaOut: u32) -> u32 {
    SafeArrayCopy(ctx, psa, ppsaOut)
}

/// SafeArrayAllocDescriptor.
// Wine: dlls/oleaut32/oleaut32.spec 36 SafeArrayAllocDescriptor
#[win32_derive::dllexport]
pub fn ordinal36(ctx: &mut Context, cDims: u32, ppsaOut: u32) -> u32 {
    SafeArrayAllocDescriptor(ctx, cDims, ppsaOut)
}

/// SafeArrayAllocData.
// Wine: dlls/oleaut32/oleaut32.spec 37 SafeArrayAllocData
#[win32_derive::dllexport]
pub fn ordinal37(ctx: &mut Context, psa: u32) -> u32 {
    SafeArrayAllocData(ctx, psa)
}

/// SafeArrayDestroyDescriptor.
// Wine: dlls/oleaut32/oleaut32.spec 38 SafeArrayDestroyDescriptor
#[win32_derive::dllexport]
pub fn ordinal38(ctx: &mut Context, psa: u32) -> u32 {
    SafeArrayDestroyDescriptor(ctx, psa)
}

/// SafeArrayDestroyData.
// Wine: dlls/oleaut32/oleaut32.spec 39 SafeArrayDestroyData
#[win32_derive::dllexport]
pub fn ordinal39(ctx: &mut Context, psa: u32) -> u32 {
    SafeArrayDestroyData(ctx, psa)
}

/// SafeArrayRedim.
// Wine: dlls/oleaut32/oleaut32.spec 40 SafeArrayRedim
#[win32_derive::dllexport]
pub fn ordinal40(ctx: &mut Context, psa: u32, psabound: u32) -> u32 {
    SafeArrayRedim(ctx, psa, psabound)
}

/// SafeArrayAllocDescriptorEx.
// Wine: dlls/oleaut32/oleaut32.spec 41 SafeArrayAllocDescriptorEx
#[win32_derive::dllexport]
pub fn ordinal41(ctx: &mut Context, vt: u16, cDims: u32, ppsaOut: u32) -> u32 {
    SafeArrayAllocDescriptorEx(ctx, vt, cDims, ppsaOut)
}

/// SafeArrayCreateEx.
// Wine: dlls/oleaut32/oleaut32.spec 42 SafeArrayCreateEx
#[win32_derive::dllexport]
pub fn ordinal42(ctx: &mut Context, vt: u16, cDims: u32, rgsabound: u32, pvExtra: u32) -> u32 {
    SafeArrayCreateEx(ctx, vt, cDims, rgsabound, pvExtra)
}

/// SafeArrayCreateVectorEx.
// Wine: dlls/oleaut32/oleaut32.spec 43 SafeArrayCreateVectorEx
#[win32_derive::dllexport]
pub fn ordinal43(ctx: &mut Context, vt: u16, lLbound: i32, cElements: u32, pvExtra: u32) -> u32 {
    SafeArrayCreateVectorEx(ctx, vt, lLbound, cElements, pvExtra)
}

/// SafeArraySetRecordInfo.
// Wine: dlls/oleaut32/oleaut32.spec 44 SafeArraySetRecordInfo
#[win32_derive::dllexport]
pub fn ordinal44(ctx: &mut Context, psa: u32, pRinfo: u32) -> u32 {
    SafeArraySetRecordInfo(ctx, psa, pRinfo)
}

/// SafeArrayGetRecordInfo.
// Wine: dlls/oleaut32/oleaut32.spec 45 SafeArrayGetRecordInfo
#[win32_derive::dllexport]
pub fn ordinal45(ctx: &mut Context, psa: u32, pRinfo: u32) -> u32 {
    SafeArrayGetRecordInfo(ctx, psa, pRinfo)
}

/// SafeArraySetIID.
// Wine: dlls/oleaut32/oleaut32.spec 57 SafeArraySetIID
#[win32_derive::dllexport]
pub fn ordinal57(ctx: &mut Context, psa: u32, guid: u32) -> u32 {
    SafeArraySetIID(ctx, psa, guid)
}

/// SafeArrayGetIID.
// Wine: dlls/oleaut32/oleaut32.spec 67 SafeArrayGetIID
#[win32_derive::dllexport]
pub fn ordinal67(ctx: &mut Context, psa: u32, pGuid: u32) -> u32 {
    SafeArrayGetIID(ctx, psa, pGuid)
}

/// SafeArrayGetVartype.
// Wine: dlls/oleaut32/oleaut32.spec 77 SafeArrayGetVartype
#[win32_derive::dllexport]
pub fn ordinal77(ctx: &mut Context, psa: u32, pvt: u32) -> u32 {
    SafeArrayGetVartype(ctx, psa, pvt)
}

/// SafeArrayPtrOfIndex.
// Wine: dlls/oleaut32/oleaut32.spec 148 SafeArrayPtrOfIndex
#[win32_derive::dllexport]
pub fn ordinal148(ctx: &mut Context, psa: u32, rgIndices: u32, ppvData: u32) -> u32 {
    SafeArrayPtrOfIndex(ctx, psa, rgIndices, ppvData)
}

/// SafeArrayCopyData.
// Wine: dlls/oleaut32/oleaut32.spec 412 SafeArrayCopyData
#[win32_derive::dllexport]
pub fn ordinal412(ctx: &mut Context, psaSource: u32, psaTarget: u32) -> u32 {
    SafeArrayCopyData(ctx, psaSource, psaTarget)
}

/// VariantCopy by name (the ordinal 10 export), for programs importing it by name.
// Wine: dlls/oleaut32/oleaut32.spec 10 VariantCopy
#[win32_derive::dllexport]
pub fn VariantCopy(ctx: &mut Context, pvargDest: u32, pvargSrc: u32) -> u32 {
    super::ordinal10(ctx, pvargDest, pvargSrc)
}

/// SysAllocStringLen by name (the ordinal 4 export), for programs importing it by name.
// Wine: dlls/oleaut32/oleaut32.spec 4 SysAllocStringLen
#[win32_derive::dllexport]
pub fn SysAllocStringLen(ctx: &mut Context, strIn: u32, ui: u32) -> u32 {
    super::ordinal4(ctx, strIn, ui)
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
