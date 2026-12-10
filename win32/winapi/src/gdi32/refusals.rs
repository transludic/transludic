//! gdi32 functions refused here, each logged with faked! and exercised by a test (the strict
//! import gate: tools/import_gate.py STRICT), with Wine's behaviour cited for what isn't done.
// provenance-default: wine-informed

use runtime::Context;

use crate::gdi32::{self, HDC};

/// Wine: dlls/win32u/painting.c NtGdiRectangle (the pen's outline, the brush's fill). Neither is
/// drawn here (faked); an unknown DC is FALSE. Strict import gate
/// (StarCraft's storm.dll): it was unimplemented.
#[win32_derive::dllexport]
pub fn Rectangle(
    _ctx: &mut Context,
    hdc: HDC,
    _left: i32,
    _top: i32,
    _right: i32,
    _bottom: i32,
) -> bool {
    if gdi32::lock().dcs.get(hdc).is_none() {
        return false;
    }
    crate::faked::faked!(
        "gdi32",
        "Rectangle: nothing drawn (neither the pen's outline nor the brush's fill)"
    );
    true
}

/// Wine: dlls/win32u/dib.c NtGdiGetDIBitsInternal (a bitmap's bits, or its BITMAPINFO with NULL
/// bits). Not done here: 0, the failure value (faked). Strict import gate (StarCraft's
/// smackw32.dll and storm.dll, Blood Money's binkw32.dll): it was unimplemented.
#[win32_derive::dllexport]
pub fn GetDIBits(
    _ctx: &mut Context,
    _hdc: HDC,
    _hbm: u32,
    _start: u32,
    _cLines: u32,
    _lpvBits: u32,
    _lpbmi: u32,
    _usage: u32,
) -> i32 {
    crate::faked::faked!("gdi32", "GetDIBits: not done (0, the failure value)");
    0
}

/// Wine: dlls/win32u/dib.c NtGdiStretchDIBitsInternal (a DIB stretched onto the DC). Not done
/// here: 0, the failure value (faked; programs fall back to SetDIBitsToDevice or DirectDraw).
/// Strict import gate (StarCraft's smackw32.dll): it was unimplemented.
#[win32_derive::dllexport]
pub fn StretchDIBits(
    _ctx: &mut Context,
    _hdc: HDC,
    _xDest: i32,
    _yDest: i32,
    _wDest: i32,
    _hDest: i32,
    _xSrc: i32,
    _ySrc: i32,
    _wSrc: i32,
    _hSrc: i32,
    _lpBits: u32,
    _lpbmi: u32,
    _iUsage: u32,
    _rop: u32,
) -> i32 {
    crate::faked::faked!(
        "gdi32",
        "StretchDIBits: nothing drawn (0, the failure value)"
    );
    0
}
