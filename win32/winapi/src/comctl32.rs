use runtime::Context;

/// InitCommonControls, imported by ordinal: nothing to register.
#[win32_derive::dllexport]
pub fn ordinal17(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn InitCommonControls(_ctx: &mut Context) {}
