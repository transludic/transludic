//! IP helper: no network adapters are reported (id Tech 4 asks for MAC addresses for its
//! network identity).

use runtime::Context;

/// GetAdaptersInfo: ERROR_NO_DATA, no adapters.
#[win32_derive::dllexport]
pub fn GetAdaptersInfo(_ctx: &mut Context, _AdapterInfo: u32, _SizePointer: u32) -> u32 {
    232
}
