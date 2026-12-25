//! comctl32 ImageList handle store and operations.
//!
//! Tracks created image lists and icon slots in memory so callers can create, populate, query,
//! duplicate, merge, and destroy image lists cleanly without backing GDI DIB strips. Drawing and
//! stream serialization report their omission through `faked!`.
// provenance-default: wine-informed (behaviour from Wine's comctl32 imagelist.c)

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::Context;

/// Minimum `IMAGELISTDRAWPARAMS::cbSize` (V3: through `dwRop`, 14 DWORDs).
const IMAGELISTDRAWPARAMS_V3_SIZE: u32 = 56;
/// `sizeof(IMAGEINFO)` (4 DWORDs + RECT).
const SIZEOF_IMAGEINFO: usize = 32;
/// Wine `dlls/comctl32/imagelist.c:160`: `TILE_COUNT = 4` images per bitmap row.
const TILE_COUNT: i32 = 4;
const IMAGE_ICON: u32 = 1;

#[derive(Clone)]
struct ImageList {
    handle: u32,
    cx: i32,
    cy: i32,
    flags: u32,
    _c_grow: i32,
    /// Icon/image slot handles; length is `cCurImage`.
    images: Vec<u32>,
}

static IMAGE_LISTS: Mutex<Vec<ImageList>> = Mutex::new(Vec::new());
static NEXT_IMAGELIST: AtomicU32 = AtomicU32::new(0);

fn lists() -> std::sync::MutexGuard<'static, Vec<ImageList>> {
    IMAGE_LISTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn alloc_handle() -> u32 {
    let n = NEXT_IMAGELIST.fetch_add(1, Ordering::Relaxed);
    0x494c_0004u32.wrapping_add(n.wrapping_mul(4))
}

fn read_u32_le(bytes: &[u8], off: usize) -> u32 {
    match bytes.get(off..off.saturating_add(4)) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    }
}

/// Remove an image list handle from the store. Returns `true` if `himl` was a live handle.
pub(super) fn destroy(himl: u32) -> bool {
    if himl == 0 {
        return false;
    }
    let mut guard = lists();
    let before = guard.len();
    guard.retain(|il| il.handle != himl);
    guard.len() != before
}

/// ImageList_Create: creates an in-memory image list handle.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Create
// Wine: dlls/comctl32/imagelist.c ImageList_Create (rejects non-positive dimensions or
// negative initial/grow counts, returns handle on success)
#[win32_derive::dllexport]
pub fn ImageList_Create(
    _ctx: &mut Context,
    cx: i32,
    cy: i32,
    flags: u32,
    cInitial: i32,
    cGrow: i32,
) -> u32 {
    if cx <= 0 || cy <= 0 || cInitial < 0 || cGrow < 0 {
        return 0;
    }
    let handle = alloc_handle();
    let cap = usize::try_from(cInitial).unwrap_or(0).min(1024);
    lists().push(ImageList {
        handle,
        cx,
        cy,
        flags,
        _c_grow: cGrow,
        images: Vec::with_capacity(cap),
    });
    handle
}

/// ImageList_ReplaceIcon: appends (`i == -1`) or replaces an icon slot in an image list.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_ReplaceIcon
// Wine: dlls/comctl32/imagelist.c:2505-2532 ImageList_ReplaceIcon (validates himl, index, and
// verifies hicon can be copied via CopyImage(IMAGE_ICON); returns -1 on failure)
#[win32_derive::dllexport]
pub fn ImageList_ReplaceIcon(ctx: &mut Context, himl: u32, i: i32, hicon: u32) -> i32 {
    if himl == 0 || hicon == 0 || i < -1 {
        return -1;
    }
    let dims = {
        let guard = lists();
        guard.iter().find(|il| il.handle == himl).and_then(|il| {
            if i == -1 {
                Some((il.cx, il.cy))
            } else {
                let slot = usize::try_from(i).ok()?;
                if slot < il.images.len() {
                    Some((il.cx, il.cy))
                } else {
                    None
                }
            }
        })
    };
    let Some((cx, cy)) = dims else {
        return -1;
    };
    // Wine dlls/comctl32/imagelist.c:2520-2532: reject invalid/destroyed icon handles that
    // CopyImage(IMAGE_ICON) cannot resolve. LR_COPYRETURNORG validates via user32 without
    // allocating a temporary copy that we would immediately discard.
    const LR_COPYRETURNORG: u32 = 0x0004;
    let _ = (cx, cy);
    if crate::user32::CopyImage(ctx, hicon, IMAGE_ICON, 0, 0, LR_COPYRETURNORG) == 0 {
        return -1;
    }

    let mut guard = lists();
    let Some(il) = guard.iter_mut().find(|il| il.handle == himl) else {
        return -1;
    };
    let idx = if i == -1 {
        let new_idx = il.images.len();
        let Ok(ret) = i32::try_from(new_idx) else {
            return -1;
        };
        il.images.push(hicon);
        ret
    } else {
        let Ok(slot) = usize::try_from(i) else {
            return -1;
        };
        let Some(entry) = il.images.get_mut(slot) else {
            return -1;
        };
        *entry = hicon;
        i
    };
    drop(guard);
    crate::faked::faked!(
        "comctl32",
        "ImageList_ReplaceIcon: tracked icon slot without blitting into a GDI bitmap strip"
    );
    idx
}

/// ImageList_GetImageInfo: fills `IMAGEINFO` with the image's tile rectangle (4 tiles per row).
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_GetImageInfo
// Wine: dlls/comctl32/imagelist.c:160, 1815 ImageList_GetImageInfo (validates himl, pImageInfo,
// and 0 <= i < cCurImage; rcImage uses TILE_COUNT = 4 images per row)
#[win32_derive::dllexport]
pub fn ImageList_GetImageInfo(ctx: &mut Context, himl: u32, i: i32, pImageInfo: u32) -> bool {
    if himl == 0 || pImageInfo == 0 || i < 0 {
        return false;
    }
    let Some(slot) = usize::try_from(i).ok() else {
        return false;
    };
    let dims = {
        let guard = lists();
        guard.iter().find(|il| il.handle == himl).and_then(|il| {
            if slot < il.images.len() {
                Some((il.cx, il.cy))
            } else {
                None
            }
        })
    };
    let Some((cx, cy)) = dims else {
        return false;
    };
    let col = i.checked_rem(TILE_COUNT).unwrap_or(0);
    let row = i.checked_div(TILE_COUNT).unwrap_or(0);
    let left = col.saturating_mul(cx);
    let top = row.saturating_mul(cy);
    let right = left.saturating_add(cx);
    let bottom = top.saturating_add(cy);
    let mut out = [0u8; SIZEOF_IMAGEINFO];
    let fields: [u32; 8] = [
        0, // hbmImage
        0, // hbmMask
        0, // Unused1
        0, // Unused2
        left as u32,
        top as u32,
        right as u32,
        bottom as u32,
    ];
    for (idx, val) in fields.iter().enumerate() {
        let off = idx.saturating_mul(4);
        if let Some(dst) = out.get_mut(off..off.saturating_add(4)) {
            for (d, s) in dst.iter_mut().zip(val.to_le_bytes().iter()) {
                *d = *s;
            }
        }
    }
    if !crate::guest::write_user(&mut ctx.memory, pImageInfo, &out) {
        crate::guest::bad_pointer("ImageList_GetImageInfo", pImageInfo);
        return false;
    }
    crate::faked::faked!(
        "comctl32",
        "ImageList_GetImageInfo: hbmImage/hbmMask are NULL (no GDI bitmap strip)"
    );
    true
}

/// ImageList_Draw: validates the image list and image index; draws nothing (no GDI strip).
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Draw
// Wine: dlls/comctl32/imagelist.c ImageList_Draw -> ImageList_DrawIndirect (FALSE for
// invalid himl, invalid index, or NULL hdc)
#[win32_derive::dllexport]
pub fn ImageList_Draw(
    _ctx: &mut Context,
    himl: u32,
    i: i32,
    hdcDst: u32,
    x: i32,
    y: i32,
    fStyle: u32,
) -> bool {
    let _ = (x, y, fStyle);
    if himl == 0 || hdcDst == 0 || i < 0 {
        return false;
    }
    let Ok(slot) = usize::try_from(i) else {
        return false;
    };
    let valid = lists()
        .iter()
        .find(|il| il.handle == himl)
        .is_some_and(|il| slot < il.images.len());
    if !valid {
        return false;
    }
    crate::faked::faked!(
        "comctl32",
        "ImageList_Draw: validated image slot, nothing blitted to hdcDst"
    );
    true
}

/// ImageList_DrawIndirect: validates `IMAGELISTDRAWPARAMS`; draws nothing (no GDI strip).
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_DrawIndirect
// Wine: dlls/comctl32/imagelist.c ImageList_DrawIndirect (checks pimldp, cbSize >= V3,
// valid himl, 0 <= i < cCurImage, and non-NULL hdcDst)
#[win32_derive::dllexport]
pub fn ImageList_DrawIndirect(ctx: &mut Context, pimldp: u32) -> bool {
    if pimldp == 0 {
        return false;
    }
    let Some(bytes) =
        crate::guest::user_bytes(&ctx.memory, pimldp, IMAGELISTDRAWPARAMS_V3_SIZE as usize)
    else {
        crate::guest::bad_pointer("ImageList_DrawIndirect", pimldp);
        return false;
    };
    let cb_size = read_u32_le(bytes, 0);
    if cb_size < IMAGELISTDRAWPARAMS_V3_SIZE {
        return false;
    }
    let himl = read_u32_le(bytes, 4);
    let i = read_u32_le(bytes, 8) as i32;
    let hdc_dst = read_u32_le(bytes, 12);
    if himl == 0 || hdc_dst == 0 || i < 0 {
        return false;
    }
    let Ok(slot) = usize::try_from(i) else {
        return false;
    };
    let valid = lists()
        .iter()
        .find(|il| il.handle == himl)
        .is_some_and(|il| slot < il.images.len());
    if !valid {
        return false;
    }
    crate::faked::faked!(
        "comctl32",
        "ImageList_DrawIndirect: validated IMAGELISTDRAWPARAMS, nothing blitted"
    );
    true
}

/// ImageList_Duplicate: creates an independent copy of an existing image list.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Duplicate
// Wine: dlls/comctl32/imagelist.c ImageList_Duplicate (NULL for invalid handle; clones
// dimensions, flags, and images into a new handle)
#[win32_derive::dllexport]
pub fn ImageList_Duplicate(_ctx: &mut Context, himl: u32) -> u32 {
    if himl == 0 {
        return 0;
    }
    let mut guard = lists();
    let Some(cloned) = guard.iter().find(|il| il.handle == himl).cloned() else {
        return 0;
    };
    let handle = alloc_handle();
    guard.push(ImageList { handle, ..cloned });
    handle
}

/// ImageList_Merge: creates a 1-image list combining the bounding box of two image lists.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Merge
// Wine: dlls/comctl32/imagelist.c:2025-2088 ImageList_Merge (validates himl1 and himl2;
// out-of-range i1/i2 are treated as blank images and still produce a 1-image list)
#[win32_derive::dllexport]
pub fn ImageList_Merge(
    _ctx: &mut Context,
    himl1: u32,
    i1: i32,
    himl2: u32,
    i2: i32,
    dx: i32,
    dy: i32,
) -> u32 {
    if himl1 == 0 || himl2 == 0 {
        return 0;
    }
    let mut guard = lists();
    let info1 = guard.iter().find(|il| il.handle == himl1).map(|il| {
        let img = usize::try_from(i1)
            .ok()
            .and_then(|s| il.images.get(s).copied())
            .unwrap_or(0);
        (il.cx, il.cy, il.flags, img)
    });
    let info2 = guard.iter().find(|il| il.handle == himl2).map(|il| {
        let img = usize::try_from(i2)
            .ok()
            .and_then(|s| il.images.get(s).copied())
            .unwrap_or(0);
        (il.cx, il.cy, il.flags, img)
    });
    let (Some((cx1, cy1, flags1, img1)), Some((cx2, cy2, flags2, img2))) = (info1, info2) else {
        return 0;
    };
    let min_x = 0i32.min(dx);
    let max_x = cx1.max(dx.saturating_add(cx2));
    let min_y = 0i32.min(dy);
    let max_y = cy1.max(dy.saturating_add(cy2));
    let cx_dst = max_x.saturating_sub(min_x);
    let cy_dst = max_y.saturating_sub(min_y);
    if cx_dst <= 0 || cy_dst <= 0 {
        return 0;
    }
    let handle = alloc_handle();
    guard.push(ImageList {
        handle,
        cx: cx_dst,
        cy: cy_dst,
        flags: flags1 | flags2 | 1, // ILC_MASK
        _c_grow: 1,
        images: vec![if img1 != 0 { img1 } else { img2 }],
    });
    drop(guard);
    crate::faked::faked!(
        "comctl32",
        "ImageList_Merge: created merged image list handle without compositing pixels"
    );
    handle
}

/// ImageList_Read: no IStream image-list deserialization here; returns NULL.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Read
// Wine: dlls/comctl32/imagelist.c ImageList_Read (NULL on invalid/unreadable stream)
#[win32_derive::dllexport]
pub fn ImageList_Read(_ctx: &mut Context, pstm: u32) -> u32 {
    if pstm == 0 {
        return 0;
    }
    crate::faked::faked!(
        "comctl32",
        "ImageList_Read: NULL (IStream deserialization not implemented)"
    );
    0
}

/// ImageList_Write: no IStream image-list serialization here; returns FALSE.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Write
// Wine: dlls/comctl32/imagelist.c ImageList_Write (FALSE on invalid himl/pstm or write failure)
#[win32_derive::dllexport]
pub fn ImageList_Write(_ctx: &mut Context, himl: u32, pstm: u32) -> bool {
    if himl == 0 || pstm == 0 {
        return false;
    }
    let valid = lists().iter().any(|il| il.handle == himl);
    if !valid {
        return false;
    }
    crate::faked::faked!(
        "comctl32",
        "ImageList_Write: FALSE (IStream serialization not implemented)"
    );
    false
}

/// ImageList_LoadImageW: refuses image resource loading with NULL, matching ImageList_LoadImageA.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_LoadImageW
// Wine: dlls/comctl32/imagelist.c ImageList_LoadImageW (NULL when image cannot be loaded)
#[win32_derive::dllexport]
pub fn ImageList_LoadImageW(
    _ctx: &mut Context,
    hi: u32,
    lpbmp: u32,
    cx: i32,
    cGrow: i32,
    crMask: u32,
    uType: u32,
    uFlags: u32,
) -> u32 {
    let _ = (hi, lpbmp, cx, cGrow, crMask, uType, uFlags);
    crate::faked::faked!(
        "comctl32",
        "ImageList_LoadImageW: NULL (resource bitmap loading not implemented)"
    );
    0
}
