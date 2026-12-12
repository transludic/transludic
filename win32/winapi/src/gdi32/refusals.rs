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
