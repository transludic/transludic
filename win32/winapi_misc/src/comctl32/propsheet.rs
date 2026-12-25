//! comctl32 property sheet page lifecycle and drag-list helpers.
// provenance-default: wine-informed (behaviour from Wine's comctl32 propsheet.c and draglist.c)

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::Context;

/// `PROPSHEETPAGEA_V1_SIZE` / `PROPSHEETPAGEW_V1_SIZE` (10 DWORDs).
const PROPSHEETPAGE_V1_SIZE: u32 = 40;
/// `PROPSHEETHEADERA_V1_SIZE` / `PROPSHEETHEADERW_V1_SIZE` (10 DWORDs through `pfnCallback`).
const PROPSHEETHEADER_V1_SIZE: u32 = 40;

struct PropPage {
    handle: u32,
    _unicode: bool,
    _flags: u32,
}

static PROP_PAGES: Mutex<Vec<PropPage>> = Mutex::new(Vec::new());
static NEXT_PROP_PAGE: AtomicU32 = AtomicU32::new(0);

fn prop_pages() -> std::sync::MutexGuard<'static, Vec<PropPage>> {
    PROP_PAGES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn read_u32_le(bytes: &[u8], off: usize) -> u32 {
    match bytes.get(off..off.saturating_add(4)) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    }
}

fn create_prop_page(ctx: &mut Context, lp_psp: u32, unicode: bool) -> u32 {
    if lp_psp == 0 {
        return 0;
    }
    let Some(hdr) = crate::guest::user_bytes(&ctx.memory, lp_psp, 8) else {
        crate::guest::bad_pointer("CreatePropertySheetPage", lp_psp);
        return 0;
    };
    let dw_size = read_u32_le(hdr, 0);
    let dw_flags = read_u32_le(hdr, 4);
    if dw_size < PROPSHEETPAGE_V1_SIZE {
        return 0;
    }
    let n = NEXT_PROP_PAGE.fetch_add(1, Ordering::Relaxed);
    let handle = 0x5053_0004u32.wrapping_add(n.wrapping_mul(4));
    prop_pages().push(PropPage {
        handle,
        _unicode: unicode,
        _flags: dw_flags,
    });
    handle
}

/// CreatePropertySheetPageA: validates `dwSize >= PROPSHEETPAGEA_V1_SIZE` and returns a page handle.
// provenance: wine-informed dlls/comctl32/propsheet.c CreatePropertySheetPageA
// Wine: dlls/comctl32/propsheet.c CreatePropertySheetPageA (NULL if dwSize < V1_SIZE;
// allocates an HPROPSHEETPAGE handle otherwise)
#[win32_derive::dllexport]
pub fn CreatePropertySheetPageA(ctx: &mut Context, lpPropSheetPage: u32) -> u32 {
    create_prop_page(ctx, lpPropSheetPage, false)
}

/// CreatePropertySheetPageW: validates `dwSize >= PROPSHEETPAGEW_V1_SIZE` and returns a page handle.
// provenance: wine-informed dlls/comctl32/propsheet.c CreatePropertySheetPageW
// Wine: dlls/comctl32/propsheet.c CreatePropertySheetPageW (NULL if dwSize < V1_SIZE;
// allocates an HPROPSHEETPAGE handle otherwise)
#[win32_derive::dllexport]
pub fn CreatePropertySheetPageW(ctx: &mut Context, lpPropSheetPage: u32) -> u32 {
    create_prop_page(ctx, lpPropSheetPage, true)
}

/// DestroyPropertySheetPage: destroys a page created by CreatePropertySheetPageA/W.
// provenance: wine-informed dlls/comctl32/propsheet.c DestroyPropertySheetPage
// Wine: dlls/comctl32/propsheet.c DestroyPropertySheetPage (FALSE if NULL or unknown;
// frees handle and returns TRUE if valid)
#[win32_derive::dllexport]
pub fn DestroyPropertySheetPage(_ctx: &mut Context, hPSPage: u32) -> bool {
    if hPSPage == 0 {
        return false;
    }
    let mut guard = prop_pages();
    let before = guard.len();
    guard.retain(|p| p.handle != hPSPage);
    guard.len() != before
}

fn property_sheet_common(ctx: &mut Context, lppsph: u32, name: &str) -> i32 {
    if lppsph == 0 {
        return -1;
    }
    let Some(hdr) = crate::guest::user_bytes(&ctx.memory, lppsph, 8) else {
        crate::guest::bad_pointer(name, lppsph);
        return -1;
    };
    let dw_size = read_u32_le(hdr, 0);
    if dw_size < PROPSHEETHEADER_V1_SIZE {
        return -1;
    }
    crate::faked::hit_dyn(
        "faked",
        "comctl32",
        &format!("{name}: no property sheet dialog UI (returns 0 / cancelled)"),
    );
    0
}

/// PropertySheetA: validates header size; no property sheet dialog UI is shown (returns 0).
// provenance: wine-informed dlls/comctl32/propsheet.c PropertySheetA
// Wine: dlls/comctl32/propsheet.c PropertySheetA (-1 on invalid header; 0 when modal
// property sheet is cancelled without changes)
#[win32_derive::dllexport]
pub fn PropertySheetA(ctx: &mut Context, lppsph: u32) -> i32 {
    property_sheet_common(ctx, lppsph, "PropertySheetA")
}

/// PropertySheetW: validates header size; no property sheet dialog UI is shown (returns 0).
// provenance: wine-informed dlls/comctl32/propsheet.c PropertySheetW
// Wine: dlls/comctl32/propsheet.c PropertySheetW (-1 on invalid header; 0 when modal
// property sheet is cancelled without changes)
#[win32_derive::dllexport]
pub fn PropertySheetW(ctx: &mut Context, lppsph: u32) -> i32 {
    property_sheet_common(ctx, lppsph, "PropertySheetW")
}

/// MakeDragList: drag-list subclassing is not available here; returns FALSE.
// provenance: wine-informed dlls/comctl32/draglist.c MakeDragList
// Wine: dlls/comctl32/draglist.c MakeDragList (COMCTL32.13: FALSE when subclassing fails)
#[win32_derive::dllexport]
pub fn MakeDragList(_ctx: &mut Context, hLB: u32) -> bool {
    if hLB == 0 {
        return false;
    }
    crate::faked::faked!(
        "comctl32",
        "MakeDragList: FALSE (drag-list subclassing not implemented)"
    );
    false
}

/// COMCTL32 ordinal 13 (`MakeDragList`).
// provenance: wine-informed dlls/comctl32/draglist.c MakeDragList
// Wine: dlls/comctl32/comctl32.spec ordinal 13 -> MakeDragList
#[win32_derive::dllexport]
pub fn ordinal13(ctx: &mut Context, hLB: u32) -> bool {
    MakeDragList(ctx, hLB)
}

/// LBItemFromPt: no drag-list item matches the point; returns -1.
// provenance: wine-informed dlls/comctl32/draglist.c LBItemFromPt
// Wine: dlls/comctl32/draglist.c LBItemFromPt (COMCTL32.14: POINT passed by value as x, y;
// returns -1 when no item is under the point)
#[win32_derive::dllexport]
pub fn LBItemFromPt(_ctx: &mut Context, hLB: u32, x: i32, y: i32, bAutoScroll: u32) -> i32 {
    let _ = (x, y, bAutoScroll);
    if hLB != 0 {
        crate::faked::faked!("comctl32", "LBItemFromPt: -1 (no listbox item hit-test)");
    }
    -1
}

/// COMCTL32 ordinal 14 (`LBItemFromPt`).
// provenance: wine-informed dlls/comctl32/draglist.c LBItemFromPt
// Wine: dlls/comctl32/comctl32.spec ordinal 14 -> LBItemFromPt
#[win32_derive::dllexport]
pub fn ordinal14(ctx: &mut Context, hLB: u32, x: i32, y: i32, bAutoScroll: u32) -> i32 {
    LBItemFromPt(ctx, hLB, x, y, bAutoScroll)
}
