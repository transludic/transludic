//! comctl32 entry points Crysis imports beside InitCommonControls: InitCommonControlsEx,
//! _TrackMouseEvent, DrawStatusText and ImageList_LoadImageA. winapi registers none of the
//! common control window classes and makes no image lists, so the ones that would need them say
//! so through faked!.
// provenance-default: wine-informed (behaviour from Wine's comctl32 commctrl.c and imagelist.c)

use runtime::Context;

/// sizeof(INITCOMMONCONTROLSEX).
const SIZEOF_INITCOMMONCONTROLSEX: u32 = 8;

/// InitCommonControlsEx: FALSE for a NULL argument or a dwSize other than 8, else TRUE (Wine
/// registers every class at load, so dwICC changes nothing).
// Wine: dlls/comctl32/commctrl.c InitCommonControlsEx (its NULL and dwSize checks are the
// expected values; Wine's tests only call it to set up)
#[win32_derive::dllexport]
pub fn InitCommonControlsEx(ctx: &mut Context, lpInitCtrls: u32) -> bool {
    if lpInitCtrls == 0 {
        return false;
    }
    let Some(b) = crate::guest::bytes(&ctx.memory, lpInitCtrls, 8) else {
        crate::guest::bad_pointer("InitCommonControlsEx", lpInitCtrls);
        return false;
    };
    let word = |i: usize| match b.get(i..i.saturating_add(4)) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    };
    let (size, icc) = (word(0), word(4));
    if size != SIZEOF_INITCOMMONCONTROLSEX {
        return false;
    }
    crate::faked::faked!(
        "comctl32",
        "InitCommonControlsEx: TRUE, but no common control window class (toolbar, status bar, list view...) is registered here"
    );
    log::debug!("InitCommonControlsEx(dwICC {icc:#x})");
    true
}

/// _TrackMouseEvent: user32's TrackMouseEvent.
// Wine: dlls/comctl32/commctrl.c _TrackMouseEvent (returns TrackMouseEvent(ptme))
#[win32_derive::dllexport]
pub fn _TrackMouseEvent(ctx: &mut Context, lpEventTrack: u32) -> u32 {
    crate::user32::TrackMouseEvent(ctx, lpEventTrack)
}

/// DrawStatusText (DrawStatusTextA): Wine draws the status bar edge (DrawEdge) and the
/// tab-separated text (DrawTextW); here nothing is drawn, since DrawEdge isn't implemented.
// Wine: dlls/comctl32/commctrl.c DrawStatusTextA -> COMCTL32_DrawStatusText (no return value)
#[win32_derive::dllexport]
pub fn DrawStatusText(_ctx: &mut Context, hdc: u32, lprc: u32, pszText: u32, uFlags: u32) {
    let _ = (hdc, lprc, pszText, uFlags);
    crate::faked::faked!(
        "comctl32",
        "DrawStatusText: nothing drawn (neither the edge nor the text)"
    );
}

/// ImageList_LoadImageA: NULL. Wine loads the bitmap and makes an image list of it; no image
/// list is ever made here (ImageList_Destroy treats every handle as none), so the load is
/// refused with Wine's failure answer, NULL.
// Wine: dlls/comctl32/imagelist.c ImageList_LoadImageA -> ImageList_LoadImageW (NULL when the
// image can't be loaded or the list can't be made)
#[win32_derive::dllexport]
pub fn ImageList_LoadImageA(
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
        "ImageList_LoadImageA: NULL (no image lists are made here)"
    );
    0
}

#[cfg(test)]
#[path = "tests_controls.rs"]
mod tests;
