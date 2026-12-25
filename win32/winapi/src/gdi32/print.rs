//! Printing calls on a DC. No printer is installed, so no DC is a printer's (Wine's
//! print-spooling path is never taken) and every DC is a display or memory one, whose driver
//! (Wine's null driver under the DIB engine) does nothing: StartDoc 0 (no print job), EndDoc 0,
//! StartPage 1, EndPage 0, AbortDoc 0. A handle that isn't a DC is SP_ERROR.

#![allow(non_snake_case)]

use runtime::Context;

use crate::gdi32::HDC;

const SP_ERROR: i32 = -1;

/// The null driver's answer `ret` for a DC, SP_ERROR for anything else.
fn on_dc(hdc: HDC, ret: i32) -> i32 {
    if super::lock().dcs.get(hdc).is_some() {
        ret
    } else {
        SP_ERROR
    }
}

/// StartDocA: 0 on a DC (no job started), SP_ERROR on a handle that isn't one. The DOCINFOA
/// isn't read (Wine converts it and passes it to a driver that ignores it).
// provenance: wine-informed dlls/gdi32/dc.c StartDocA
// Wine: dlls/gdi32/dc.c StartDocA -> StartDocW (get_dc_attr fails: SP_ERROR; no print data:
// NtGdiStartDoc), dlls/win32u/driver.c nulldrv_StartDoc (0)
#[win32_derive::dllexport(nolock)]
pub fn StartDocA(_ctx: &mut Context, hdc: HDC, _lpdi: u32) -> i32 {
    on_dc(hdc, 0)
}

// provenance: wine-informed dlls/gdi32/dc.c EndDoc
// Wine: dlls/gdi32/dc.c EndDoc -> NtGdiEndDoc, dlls/win32u/driver.c nulldrv_EndDoc (0)
#[win32_derive::dllexport(nolock)]
pub fn EndDoc(_ctx: &mut Context, hdc: HDC) -> i32 {
    on_dc(hdc, 0)
}

// provenance: wine-informed dlls/gdi32/dc.c StartPage
// Wine: dlls/gdi32/dc.c StartPage -> NtGdiStartPage, dlls/win32u/driver.c nulldrv_StartPage (1)
#[win32_derive::dllexport(nolock)]
pub fn StartPage(_ctx: &mut Context, hdc: HDC) -> i32 {
    on_dc(hdc, 1)
}

// provenance: wine-informed dlls/gdi32/dc.c EndPage
// Wine: dlls/gdi32/dc.c EndPage -> NtGdiEndPage, dlls/win32u/driver.c nulldrv_EndPage (0)
#[win32_derive::dllexport(nolock)]
pub fn EndPage(_ctx: &mut Context, hdc: HDC) -> i32 {
    on_dc(hdc, 0)
}

// provenance: wine-informed dlls/gdi32/dc.c AbortDoc
// Wine: dlls/gdi32/dc.c AbortDoc (get_dc_attr fails: SP_ERROR; no print data: NtGdiAbortDoc),
// dlls/win32u/printdrv.c NtGdiAbortDoc, dlls/win32u/driver.c nulldrv_AbortDoc (0)
#[win32_derive::dllexport(nolock)]
pub fn AbortDoc(_ctx: &mut Context, hdc: HDC) -> i32 {
    on_dc(hdc, 0)
}

/// SetAbortProc: TRUE on a DC, FALSE (ERROR_INVALID_HANDLE) otherwise. Wine keeps the proc in
/// the DC for its print-spooling path, which calls it between pages; no DC here is a
/// printer's, so it is never called and isn't kept.
// provenance: wine-informed dlls/gdi32/dc.c SetAbortProc
// Wine: dlls/gdi32/dc.c SetAbortProc (get_dc_attr fails: FALSE)
#[win32_derive::dllexport(nolock)]
pub fn SetAbortProc(_ctx: &mut Context, hdc: HDC, _abrtprc: u32) -> bool {
    if super::lock().dcs.get(hdc).is_some() {
        true
    } else {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE (get_dc_attr)
        false
    }
}

#[cfg(test)]
#[path = "print_tests.rs"]
mod tests;
