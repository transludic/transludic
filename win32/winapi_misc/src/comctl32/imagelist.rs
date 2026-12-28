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
const CLR_NONE: u32 = 0xffff_ffff;
const MAX_OVERLAY_INDEX: usize = 15;
const MAX_IMAGE_COUNT: usize = 65536;
const ILCF_SWAP: u32 = 0x0001;

#[derive(Clone)]
struct ImageList {
    handle: u32,
    cx: i32,
    cy: i32,
    flags: u32,
    _c_grow: i32,
    bk_color: u32,
    overlay_images: [i32; MAX_OVERLAY_INDEX],
    /// Icon/image slot handles; length is `cCurImage`.
    images: Vec<u32>,
}

impl ImageList {
    /// The image at `index`; 0, no picture, where there is none.
    fn image(&self, index: i32) -> u32 {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.images.get(i).copied())
            .unwrap_or(0)
    }

    /// A list (without a handle yet) of one image: image `i` of this list with image `j` of
    /// `other` over it at (dx, dy), as large as the two together. None for an empty size.
    fn merged(&self, i: i32, other: &Self, j: i32, (dx, dy): (i32, i32)) -> Option<Self> {
        let side = |own: i32, others: i32, at: i32| {
            let end = own.max(at.saturating_add(others));
            Some(end.saturating_sub(at.min(0))).filter(|&side| side > 0)
        };
        let picture = match self.image(i) {
            0 => other.image(j),
            image => image,
        };
        Some(Self {
            handle: 0,
            cx: side(self.cx, other.cx, dx)?,
            cy: side(self.cy, other.cy, dy)?,
            flags: self.flags | other.flags | 1, // ILC_MASK
            _c_grow: 1,
            bk_color: CLR_NONE,
            overlay_images: [-1; MAX_OVERLAY_INDEX],
            images: vec![picture],
        })
    }
}

/// The drag BeginDrag began. (Where both are locked, DRAG_STATE is locked before IMAGE_LISTS.)
struct DragState {
    /// The list GetDragImage gives: the tracked image, with the cursor image once there is one.
    himl: u32,
    /// The tracked image alone; every cursor image is merged with this one.
    tracked: ImageList,
    dx_hotspot: i32,
    dy_hotspot: i32,
    x: i32,
    y: i32,
    hwnd_lock: u32,
    visible: bool,
}

static IMAGE_LISTS: Mutex<Vec<ImageList>> = Mutex::new(Vec::new());
static DRAG_STATE: Mutex<Option<DragState>> = Mutex::new(None);
static NEXT_IMAGELIST: AtomicU32 = AtomicU32::new(0);

fn drag_state() -> std::sync::MutexGuard<'static, Option<DragState>> {
    DRAG_STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Query a GDI bitmap's `(width, height)` via `gdi32::GetObjectA` using a saved temporary guest
/// scratch slot so callers don't need extra guest memory.
fn query_bitmap_size(ctx: &mut Context, hbm: u32) -> Option<(i32, i32)> {
    if hbm == 0 {
        return None;
    }
    let candidates = [ctx.cpu.regs.esp.wrapping_sub(64) & !3, 0x1000];
    // sizeof(BITMAP): 24, in a 64-bit program 32 (the width and height at +4 and +8 in both).
    let size: u32 = if ctx.cpu.long_mode() { 32 } else { 24 };
    for scratch in candidates {
        let Some(saved) =
            crate::guest::bytes(&ctx.memory, scratch, size as usize).map(<[u8]>::to_vec)
        else {
            continue;
        };
        let hbitmap = crate::gdi32::HGDIOBJ::from_raw(hbm);
        let n = crate::gdi32::GetObjectA(ctx, hbitmap, size as i32, scratch);
        let dims = if n >= 12 {
            crate::guest::bytes(&ctx.memory, scratch, 12).map(|b| {
                let w = read_u32_le(b, 4) as i32;
                let h = read_u32_le(b, 8) as i32;
                (w, h)
            })
        } else {
            None
        };
        let _ = crate::guest::write_bytes(&mut ctx.memory, scratch, &saved);
        return dims;
    }
    None
}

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
        bk_color: CLR_NONE,
        overlay_images: [-1; MAX_OVERLAY_INDEX],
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
    let find = |himl: u32| guard.iter().find(|il| il.handle == himl);
    let (Some(first), Some(second)) = (find(himl1), find(himl2)) else {
        return 0;
    };
    let Some(merged) = first.merged(i1, second, i2, (dx, dy)) else {
        return 0;
    };
    let handle = alloc_handle();
    guard.push(ImageList { handle, ..merged });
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

/// ImageList_GetImageCount: returns the number of images currently stored in `himl`, or 0 for an
/// invalid handle.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_GetImageCount
// Wine: dlls/comctl32/imagelist.c ImageList_GetImageCount
#[win32_derive::dllexport]
pub fn ImageList_GetImageCount(_ctx: &mut Context, himl: u32) -> i32 {
    if himl == 0 {
        return 0;
    }
    lists()
        .iter()
        .find(|il| il.handle == himl)
        .and_then(|il| i32::try_from(il.images.len()).ok())
        .unwrap_or(0)
}

/// ImageList_GetIconSize: writes `(cx, cy)` of `himl` into guest memory.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_GetIconSize
// Wine: dlls/comctl32/imagelist.c ImageList_GetIconSize
#[win32_derive::dllexport]
pub fn ImageList_GetIconSize(ctx: &mut Context, himl: u32, cx: u32, cy: u32) -> bool {
    if himl == 0 || cx == 0 || cy == 0 {
        return false;
    }
    let dims = lists()
        .iter()
        .find(|il| il.handle == himl)
        .map(|il| (il.cx, il.cy));
    let Some((w, h)) = dims else {
        return false;
    };
    if !crate::guest::write_user(&mut ctx.memory, cx, &w.to_le_bytes()) {
        crate::guest::bad_pointer("ImageList_GetIconSize", cx);
        return false;
    }
    if !crate::guest::write_user(&mut ctx.memory, cy, &h.to_le_bytes()) {
        crate::guest::bad_pointer("ImageList_GetIconSize", cy);
        return false;
    }
    true
}

/// ImageList_SetIconSize: changes the dimensions of `himl` and removes all existing images.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_SetIconSize
// Wine: dlls/comctl32/imagelist.c ImageList_SetIconSize
#[win32_derive::dllexport]
pub fn ImageList_SetIconSize(_ctx: &mut Context, himl: u32, cx: i32, cy: i32) -> bool {
    if himl == 0 || cx <= 0 || cy <= 0 {
        return false;
    }
    let mut guard = lists();
    let Some(il) = guard.iter_mut().find(|il| il.handle == himl) else {
        return false;
    };
    il.cx = cx;
    il.cy = cy;
    il.images.clear();
    il.overlay_images = [-1; MAX_OVERLAY_INDEX];
    true
}

/// ImageList_SetImageCount: resizes the image slot count of `himl`.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_SetImageCount
// Wine: dlls/comctl32/imagelist.c ImageList_SetImageCount
#[win32_derive::dllexport]
pub fn ImageList_SetImageCount(_ctx: &mut Context, himl: u32, uNewCount: u32) -> bool {
    if himl == 0 {
        return false;
    }
    let Ok(new_len) = usize::try_from(uNewCount) else {
        return false;
    };
    if new_len > MAX_IMAGE_COUNT {
        return false;
    }
    let mut guard = lists();
    let Some(il) = guard.iter_mut().find(|il| il.handle == himl) else {
        return false;
    };
    if new_len > il.images.len()
        && il
            .images
            .try_reserve(new_len.saturating_sub(il.images.len()))
            .is_err()
    {
        return false;
    }
    il.images.resize(new_len, 0);
    true
}

fn add_bitmap_slots(ctx: &mut Context, himl: u32, hbm_image: u32, what: &'static str) -> i32 {
    if himl == 0 || hbm_image == 0 {
        return -1;
    }
    let Some((bm_w, bm_h)) = query_bitmap_size(ctx, hbm_image) else {
        return -1;
    };
    if bm_w <= 0 || bm_h <= 0 {
        return -1;
    }
    let mut guard = lists();
    let Some(il) = guard.iter_mut().find(|il| il.handle == himl) else {
        return -1;
    };
    if il.cx <= 0 {
        return -1;
    }
    let count = bm_w.checked_div(il.cx).unwrap_or(0);
    if count <= 0 {
        return -1;
    }
    let Ok(add_len) = usize::try_from(count) else {
        return -1;
    };
    if il.images.len().saturating_add(add_len) > MAX_IMAGE_COUNT {
        return -1;
    }
    if il.images.try_reserve(add_len).is_err() {
        return -1;
    }
    let Ok(first_idx) = i32::try_from(il.images.len()) else {
        return -1;
    };
    for _ in 0..add_len {
        il.images.push(hbm_image);
    }
    drop(guard);
    crate::faked::faked!(
        "comctl32",
        "ImageList_Add/AddMasked: tracked bitmap slots without blitting into a GDI bitmap strip"
    );
    log::debug!("comctl32::{what}: added {add_len} image(s) at index {first_idx}");
    first_idx
}

/// ImageList_Add: appends one or more images from a GDI bitmap (`bmWidth / cx` tiles).
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Add
// Wine: dlls/comctl32/imagelist.c ImageList_Add
#[win32_derive::dllexport]
pub fn ImageList_Add(ctx: &mut Context, himl: u32, hbmImage: u32, hbmMask: u32) -> i32 {
    let _ = hbmMask;
    add_bitmap_slots(ctx, himl, hbmImage, "ImageList_Add")
}

/// ImageList_AddMasked: appends images from a GDI bitmap using `crMask` as transparency key.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_AddMasked
// Wine: dlls/comctl32/imagelist.c ImageList_AddMasked
#[win32_derive::dllexport]
pub fn ImageList_AddMasked(ctx: &mut Context, himl: u32, hbmImage: u32, crMask: u32) -> i32 {
    let _ = crMask;
    add_bitmap_slots(ctx, himl, hbmImage, "ImageList_AddMasked")
}

/// ImageList_Remove: removes image `i`, or all images when `i == -1`.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Remove
// Wine: dlls/comctl32/imagelist.c ImageList_Remove
#[win32_derive::dllexport]
pub fn ImageList_Remove(_ctx: &mut Context, himl: u32, i: i32) -> bool {
    if himl == 0 {
        return false;
    }
    let mut guard = lists();
    let Some(il) = guard.iter_mut().find(|il| il.handle == himl) else {
        return false;
    };
    if i == -1 {
        il.images.clear();
        return true;
    }
    let Ok(slot) = usize::try_from(i) else {
        return false;
    };
    if slot >= il.images.len() {
        return false;
    }
    il.images.remove(slot);
    true
}

/// ImageList_Replace: replaces image slot `i` with a GDI bitmap.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Replace
// Wine: dlls/comctl32/imagelist.c ImageList_Replace
#[win32_derive::dllexport]
pub fn ImageList_Replace(
    ctx: &mut Context,
    himl: u32,
    i: i32,
    hbmImage: u32,
    hbmMask: u32,
) -> bool {
    let _ = hbmMask;
    if himl == 0 || hbmImage == 0 || i < 0 {
        return false;
    }
    let Ok(slot) = usize::try_from(i) else {
        return false;
    };
    if query_bitmap_size(ctx, hbmImage).is_none() {
        return false;
    }
    let mut guard = lists();
    let Some(il) = guard.iter_mut().find(|il| il.handle == himl) else {
        return false;
    };
    let Some(entry) = il.images.get_mut(slot) else {
        return false;
    };
    *entry = hbmImage;
    drop(guard);
    crate::faked::faked!(
        "comctl32",
        "ImageList_Replace: updated image slot without blitting into a GDI bitmap strip"
    );
    true
}

/// ImageList_GetIcon: returns a newly created icon handle for image `i` in `himl`.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_GetIcon
// Wine: dlls/comctl32/imagelist.c ImageList_GetIcon
#[win32_derive::dllexport]
pub fn ImageList_GetIcon(ctx: &mut Context, himl: u32, i: i32, flags: u32) -> u32 {
    let _ = flags;
    if himl == 0 || i < 0 {
        return 0;
    }
    let Ok(slot) = usize::try_from(i) else {
        return 0;
    };
    let stored = lists()
        .iter()
        .find(|il| il.handle == himl)
        .and_then(|il| il.images.get(slot).copied());
    let Some(handle) = stored else {
        return 0;
    };
    if handle != 0 {
        let copied = crate::user32::CopyImage(ctx, handle, IMAGE_ICON, 0, 0, 0);
        if copied != 0 {
            return copied;
        }
    }
    crate::faked::faked!(
        "comctl32",
        "ImageList_GetIcon: returning stand-in icon handle (no GDI bitmap-to-icon conversion)"
    );
    let fallback = crate::user32::LoadIconA(ctx, 0, crate::Ptr::new(32512));
    crate::user32::CopyImage(ctx, fallback, IMAGE_ICON, 0, 0, 0)
}

/// ImageList_SetBkColor: sets the background color for `himl` and returns the previous color.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_SetBkColor
// Wine: dlls/comctl32/imagelist.c ImageList_SetBkColor
#[win32_derive::dllexport]
pub fn ImageList_SetBkColor(_ctx: &mut Context, himl: u32, clrBk: u32) -> u32 {
    if himl == 0 {
        return CLR_NONE;
    }
    let mut guard = lists();
    let Some(il) = guard.iter_mut().find(|il| il.handle == himl) else {
        return CLR_NONE;
    };
    let prev = il.bk_color;
    il.bk_color = clrBk;
    prev
}

/// ImageList_GetBkColor: returns the current background color of `himl`, or `CLR_NONE`.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_GetBkColor
// Wine: dlls/comctl32/imagelist.c ImageList_GetBkColor
#[win32_derive::dllexport]
pub fn ImageList_GetBkColor(_ctx: &mut Context, himl: u32) -> u32 {
    if himl == 0 {
        return CLR_NONE;
    }
    lists()
        .iter()
        .find(|il| il.handle == himl)
        .map_or(CLR_NONE, |il| il.bk_color)
}

/// ImageList_SetOverlayImage: maps a 1-based overlay slot (`1..=15`) to an image index. Image -1
/// (none) and the index one past the last image are taken too (Wine run of the probe
/// imagelist.c; Microsoft's page says nothing of either).
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_SetOverlayImage
// Wine: dlls/comctl32/imagelist.c ImageList_SetOverlayImage
#[win32_derive::dllexport]
pub fn ImageList_SetOverlayImage(
    _ctx: &mut Context,
    himl: u32,
    iImage: i32,
    iOverlay: i32,
) -> bool {
    if himl == 0 || !(1..=MAX_OVERLAY_INDEX as i32).contains(&iOverlay) || iImage < -1 {
        return false;
    }
    let Ok(ov_idx) = usize::try_from(iOverlay.saturating_sub(1)) else {
        return false;
    };
    let mut guard = lists();
    let Some(il) = guard.iter_mut().find(|il| il.handle == himl) else {
        return false;
    };
    if usize::try_from(iImage).is_ok_and(|image| image > il.images.len()) {
        return false;
    }
    if let Some(ov) = il.overlay_images.get_mut(ov_idx) {
        *ov = iImage;
        return true;
    }
    false
}

/// ImageList_DrawEx: validates image list, index, and DC; draws nothing (no GDI strip).
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_DrawEx
// Wine: dlls/comctl32/imagelist.c ImageList_DrawEx
#[win32_derive::dllexport]
pub fn ImageList_DrawEx(
    _ctx: &mut Context,
    himl: u32,
    i: i32,
    hdcDst: u32,
    x: i32,
    y: i32,
    dx: i32,
    dy: i32,
    rgbBk: u32,
    rgbFg: u32,
    fStyle: u32,
) -> bool {
    let _ = (x, y, dx, dy, rgbBk, rgbFg, fStyle);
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
        "ImageList_DrawEx: validated image slot, nothing blitted to hdcDst"
    );
    true
}

/// ImageList_Copy: copies or swaps two image slots within the same image list.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_Copy
// Wine: dlls/comctl32/imagelist.c ImageList_Copy (requires himlDst == himlSrc)
#[win32_derive::dllexport]
pub fn ImageList_Copy(
    _ctx: &mut Context,
    himlDst: u32,
    iDst: i32,
    himlSrc: u32,
    iSrc: i32,
    uFlags: u32,
) -> bool {
    if himlDst == 0 || himlDst != himlSrc || iDst < 0 || iSrc < 0 {
        return false;
    }
    let (Ok(dst), Ok(src)) = (usize::try_from(iDst), usize::try_from(iSrc)) else {
        return false;
    };
    let mut guard = lists();
    let Some(il) = guard.iter_mut().find(|il| il.handle == himlDst) else {
        return false;
    };
    if dst >= il.images.len() || src >= il.images.len() {
        return false;
    }
    if uFlags & ILCF_SWAP != 0 {
        il.images.swap(dst, src);
    } else if let Some(&val) = il.images.get(src)
        && let Some(slot) = il.images.get_mut(dst)
    {
        *slot = val;
    }
    true
}

/// ImageList_BeginDrag: begins a drag with image `iTrack`, in a list of its own. FALSE while
/// another drag is on, which stays as it is, and for an index past the images; a negative index
/// is a drag without a picture. The drag's list has no background colour, whatever `himlTrack`'s.
// Wine: dlls/comctl32/tests/imagelist.c test_begindrag; runs of the probes imagelist.c and
// comctl32_drag_colour.c (testdata/drag_colour.wine.txt)
// provenance: clean
#[win32_derive::dllexport]
pub fn ImageList_BeginDrag(
    _ctx: &mut Context,
    himlTrack: u32,
    iTrack: i32,
    dxHotspot: i32,
    dyHotspot: i32,
) -> bool {
    let mut drag = drag_state();
    if drag.is_some() {
        return false;
    }
    let mut guard = lists();
    let Some(list) = guard.iter().find(|il| il.handle == himlTrack) else {
        return false;
    };
    if usize::try_from(iTrack).is_ok_and(|image| image >= list.images.len()) {
        return false;
    }
    let himl = alloc_handle();
    let tracked = ImageList {
        handle: himl,
        cx: list.cx,
        cy: list.cy,
        flags: list.flags,
        _c_grow: 1,
        bk_color: CLR_NONE,
        overlay_images: [-1; MAX_OVERLAY_INDEX],
        images: vec![list.image(iTrack)],
    };
    guard.push(tracked.clone());
    drop(guard);
    *drag = Some(DragState {
        himl,
        tracked,
        dx_hotspot: dxHotspot,
        dy_hotspot: dyHotspot,
        x: 0,
        y: 0,
        hwnd_lock: 0,
        visible: false,
    });
    drop(drag);
    crate::faked::faked!(
        "comctl32",
        "ImageList_BeginDrag: tracked drag state without rendering drag overlay"
    );
    true
}

/// ImageList_EndDrag: ends the current drag; its image list goes.
// Wine: dlls/comctl32/tests/imagelist.c test_begindrag (GetDragImage is NULL after)
// provenance: clean
#[win32_derive::dllexport]
pub fn ImageList_EndDrag(_ctx: &mut Context) {
    if let Some(state) = drag_state().take() {
        destroy(state.himl);
    }
}

/// ImageList_DragEnter: locks updates to `hwndLock` and records the initial drag position.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_DragEnter
// Wine: dlls/comctl32/imagelist.c ImageList_DragEnter
#[win32_derive::dllexport]
pub fn ImageList_DragEnter(_ctx: &mut Context, hwndLock: u32, x: i32, y: i32) -> bool {
    let mut drag = drag_state();
    let Some(state) = drag.as_mut() else {
        return false;
    };
    state.hwnd_lock = hwndLock;
    state.x = x;
    state.y = y;
    state.visible = true;
    true
}

/// ImageList_DragLeave: unlocks `hwndLock` and hides the drag image. TRUE without a drag too
/// (Wine run of the probe imagelist.c).
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_DragLeave
// Wine: dlls/comctl32/imagelist.c ImageList_DragLeave
#[win32_derive::dllexport]
pub fn ImageList_DragLeave(_ctx: &mut Context, hwndLock: u32) -> bool {
    let _ = hwndLock;
    if let Some(state) = drag_state().as_mut() {
        state.hwnd_lock = 0;
        state.visible = false;
    }
    true
}

/// ImageList_DragMove: updates the tracked drag image coordinates.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_DragMove
// Wine: dlls/comctl32/imagelist.c ImageList_DragMove
#[win32_derive::dllexport]
pub fn ImageList_DragMove(_ctx: &mut Context, x: i32, y: i32) -> bool {
    let mut drag = drag_state();
    let Some(state) = drag.as_mut() else {
        return false;
    };
    state.x = x;
    state.y = y;
    true
}

/// ImageList_DragShowNolock: toggles drag image visibility without locking the window.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_DragShowNolock
// Wine: dlls/comctl32/imagelist.c ImageList_DragShowNolock
#[win32_derive::dllexport]
pub fn ImageList_DragShowNolock(_ctx: &mut Context, fShow: bool) -> bool {
    let mut drag = drag_state();
    let Some(state) = drag.as_mut() else {
        return false;
    };
    state.visible = fShow;
    true
}

/// ImageList_GetDragImage: returns the active drag image list handle and optional position/hotspot.
// provenance: wine-informed dlls/comctl32/imagelist.c ImageList_GetDragImage
// Wine: dlls/comctl32/imagelist.c ImageList_GetDragImage
#[win32_derive::dllexport]
pub fn ImageList_GetDragImage(ctx: &mut Context, ppt: u32, pptHotspot: u32) -> u32 {
    let (himl, at, hotspot) = match &*drag_state() {
        Some(s) => (s.himl, (s.x, s.y), (s.dx_hotspot, s.dy_hotspot)),
        None => return 0,
    };
    if ppt != 0 {
        let mut buf = [0u8; 8];
        for (d, s) in buf.iter_mut().take(4).zip(at.0.to_le_bytes()) {
            *d = s;
        }
        for (d, s) in buf.iter_mut().skip(4).zip(at.1.to_le_bytes()) {
            *d = s;
        }
        let _ = crate::guest::write_user(&mut ctx.memory, ppt, &buf);
    }
    if pptHotspot != 0 {
        let mut buf = [0u8; 8];
        for (d, s) in buf.iter_mut().take(4).zip(hotspot.0.to_le_bytes()) {
            *d = s;
        }
        for (d, s) in buf.iter_mut().skip(4).zip(hotspot.1.to_le_bytes()) {
            *d = s;
        }
        let _ = crate::guest::write_user(&mut ctx.memory, pptHotspot, &buf);
    }
    himl
}

/// ImageList_SetDragCursorImage: merges image `iDrag` of `himlDrag`, at (dxHotspot, dyHotspot),
/// into the drag image; the drag's own hotspot stays. A later cursor image takes the place of
/// the one before. An index without an image is merged as an empty one. FALSE without a drag or
/// for a list that isn't there.
// Wine: dlls/comctl32/tests/imagelist.c test_hotspot (size and hotspot); run of the probe
// imagelist.c (a second call, the indexes, the bad list)
// provenance: clean
#[win32_derive::dllexport]
pub fn ImageList_SetDragCursorImage(
    _ctx: &mut Context,
    himlDrag: u32,
    iDrag: i32,
    dxHotspot: i32,
    dyHotspot: i32,
) -> bool {
    let drag = drag_state();
    let Some(state) = drag.as_ref() else {
        return false;
    };
    let mut guard = lists();
    let Some(merged) = guard
        .iter()
        .find(|il| il.handle == himlDrag)
        .and_then(|cursor| {
            state
                .tracked
                .merged(0, cursor, iDrag, (dxHotspot, dyHotspot))
        })
    else {
        return false;
    };
    let handle = state.himl;
    guard.retain(|il| il.handle != handle);
    guard.push(ImageList { handle, ..merged });
    drop(guard);
    drop(drag);
    crate::faked::faked!(
        "comctl32",
        "ImageList_SetDragCursorImage: the drag image grows for the cursor image, but their pixels aren't composited"
    );
    true
}
