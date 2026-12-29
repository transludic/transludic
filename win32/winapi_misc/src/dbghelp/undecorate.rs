// provenance: clean (the recorded rows of ticket 3625, probe undec.c)
//! UnDecorateSymbolName.

#![allow(non_snake_case)]

use runtime::Context;

const ERROR_INVALID_PARAMETER: u32 = 87;

/// The undecorated form of the C++ name `name` (the name itself if it isn't a decorated one),
/// as msvcrt's __unDName makes it with the same UNDNAME_* flags. As much of it as fits in
/// `maxStringLength` bytes with a NUL is written; the result is the length written.
///
/// Wine: the recorded rows of undec.c.
#[win32_derive::dllexport]
pub fn UnDecorateSymbolName(
    ctx: &mut Context,
    name: u32,
    outputString: u32,
    maxStringLength: u32,
    flags: u32,
) -> u32 {
    let text = crate::guest::cstr(&ctx.memory, name)
        .and_then(|mangled| msvcrt_leaf::msvcrt::undname(mangled, flags));
    let Some(text) = text else {
        crate::guest::bad_pointer("UnDecorateSymbolName", name);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let Some(room) = usize::try_from(maxStringLength)
        .ok()
        .and_then(|n| n.checked_sub(1))
    else {
        return 0;
    };
    let mut out = text.get(..text.len().min(room)).unwrap_or(&text).to_vec();
    let written = u32::try_from(out.len()).unwrap_or(0);
    out.push(0);
    if !crate::guest::write_user(&mut ctx.memory, outputString, &out) {
        crate::guest::bad_pointer("UnDecorateSymbolName", outputString);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    written
}
