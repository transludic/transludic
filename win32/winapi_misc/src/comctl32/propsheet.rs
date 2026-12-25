//! comctl32 property sheet page lifecycle and drag-list helpers.
// provenance-default: wine-informed (behaviour from Wine's comctl32 propsheet.c and draglist.c)

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::Context;

/// `PROPSHEETPAGEA_V1_SIZE` / `PROPSHEETPAGEW_V1_SIZE` (10 DWORDs).
const PROPSHEETPAGE_V1_SIZE: u32 = 40;
/// `PROPSHEETHEADERA_V1_SIZE` / `PROPSHEETHEADERW_V1_SIZE` (10 DWORDs through `pfnCallback`).
const PROPSHEETHEADER_V1_SIZE: u32 = 40;
const PSP_USECALLBACK: u32 = 0x0000_0080;
const PSH_PROPSHEETPAGE: u32 = 0x0000_0008;
const MAX_PROPSHEET_PAGES: usize = 1024;

struct PropPage {
    handle: u32,
    _unicode: bool,
    flags: u32,
    pfn_callback: u32,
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
    let Some(full) = crate::guest::user_bytes(&ctx.memory, lp_psp, PROPSHEETPAGE_V1_SIZE as usize)
    else {
        crate::guest::bad_pointer("CreatePropertySheetPage", lp_psp);
        return 0;
    };
    let pfn_callback = read_u32_le(full, 36);
    let n = NEXT_PROP_PAGE.fetch_add(1, Ordering::Relaxed);
    let handle = 0x5053_0004u32.wrapping_add(n.wrapping_mul(4));
    prop_pages().push(PropPage {
        handle,
        _unicode: unicode,
        flags: dw_flags,
        pfn_callback,
    });
    let fn_name = if unicode {
        "CreatePropertySheetPageW"
    } else {
        "CreatePropertySheetPageA"
    };
    if dw_flags & PSP_USECALLBACK != 0 && pfn_callback != 0 {
        crate::faked::hit_dyn(
            "faked",
            "comctl32",
            &format!(
                "{fn_name}: PSPCB_ADDREF callback not invoked and page fields stored partially"
            ),
        );
    } else {
        crate::faked::hit_dyn(
            "faked",
            "comctl32",
            &format!(
                "{fn_name}: partial PROPSHEETPAGE storage (handle tracked without dialog template copy)"
            ),
        );
    }
    handle
}

fn destroy_page_handle(h_page: u32, caller: &str) -> bool {
    if h_page == 0 {
        return false;
    }
    let removed = {
        let mut guard = prop_pages();
        if let Some(pos) = guard.iter().position(|p| p.handle == h_page) {
            Some(guard.remove(pos))
        } else {
            None
        }
    };
    let Some(page) = removed else {
        return false;
    };
    if page.flags & PSP_USECALLBACK != 0 && page.pfn_callback != 0 {
        crate::faked::hit_dyn(
            "faked",
            "comctl32",
            &format!("{caller}: PSPCB_RELEASE callback not invoked when destroying page"),
        );
    }
    true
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
    destroy_page_handle(hPSPage, "DestroyPropertySheetPage")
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
    // Wine dlls/comctl32/propsheet.c: PropertySheet takes ownership of HPROPSHEETPAGE handles
    // passed via phpage (when PSH_PROPSHEETPAGE is clear) and destroys them on exit.
    if let Some(full) =
        crate::guest::user_bytes(&ctx.memory, lppsph, PROPSHEETHEADER_V1_SIZE as usize)
    {
        let dw_flags = read_u32_le(full, 4);
        let n_pages = usize::try_from(read_u32_le(full, 24))
            .unwrap_or(0)
            .min(MAX_PROPSHEET_PAGES);
        let phpage = read_u32_le(full, 32);
        if (dw_flags & PSH_PROPSHEETPAGE) == 0 && phpage != 0 && n_pages > 0 {
            let mut page_handles = Vec::with_capacity(n_pages);
            for i in 0..n_pages {
                let Some(off) = u32::try_from(i.saturating_mul(4)).ok() else {
                    break;
                };
                let Some(addr) = phpage.checked_add(off) else {
                    break;
                };
                let Some(bytes) = crate::guest::user_bytes(&ctx.memory, addr, 4) else {
                    break;
                };
                page_handles.push(read_u32_le(bytes, 0));
            }
            for h in page_handles {
                let _ = destroy_page_handle(h, name);
            }
        }
    }
    crate::faked::hit_dyn(
        "faked",
        "comctl32",
        &format!("{name}: no property sheet dialog UI (destroyed pages, returns 0 / cancelled)"),
    );
    0
}

/// PropertySheetA: validates header size, destroys caller-owned pages, and returns 0 (cancelled).
// provenance: wine-informed dlls/comctl32/propsheet.c PropertySheetA
// Wine: dlls/comctl32/propsheet.c PropertySheetA (-1 on invalid header; takes ownership of
// phpage handles and destroys them before returning 0 when cancelled)
#[win32_derive::dllexport]
pub fn PropertySheetA(ctx: &mut Context, lppsph: u32) -> i32 {
    property_sheet_common(ctx, lppsph, "PropertySheetA")
}

/// PropertySheetW: validates header size, destroys caller-owned pages, and returns 0 (cancelled).
// provenance: wine-informed dlls/comctl32/propsheet.c PropertySheetW
// Wine: dlls/comctl32/propsheet.c PropertySheetW (-1 on invalid header; takes ownership of
// phpage handles and destroys them before returning 0 when cancelled)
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
