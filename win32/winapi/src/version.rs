//! VERSION: the version resources of the program's own modules.

#![allow(non_snake_case)]

use runtime::Context;

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

/// The RT_VERSION resource of the program's module at `path` (the exe or a translated DLL):
/// what Windows reads from the file. Other files have none.
fn version_resource(ctx: &Context, path: u32) -> Option<std::ops::Range<u32>> {
    let name = ctx.memory.read_str(path);
    let module = crate::program::find_by_name(&name)?;
    let state = crate::kernel32::lock();
    let res = state.find_resource_in(
        ctx,
        module.base,
        exe::ResourceName::Id(16), // RT_VERSION
        exe::ResourceName::Id(1),
    )?;
    let start = unsafe { res.as_ptr().byte_offset_from(ctx.memory.as_ptr()) } as u32;
    Some(start..start + res.len() as u32)
}

#[win32_derive::dllexport]
pub fn GetFileVersionInfoSizeA(ctx: &mut Context, lptstrFilename: u32, lpdwHandle: u32) -> u32 {
    if lpdwHandle != 0 {
        ctx.memory.write::<u32>(lpdwHandle, 0);
    }
    match version_resource(ctx, lptstrFilename) {
        Some(r) => r.len() as u32,
        None => {
            crate::kernel32::set_last_error(1813); // ERROR_RESOURCE_TYPE_NOT_FOUND
            0
        }
    }
}

#[win32_derive::dllexport]
pub fn GetFileVersionInfoA(
    ctx: &mut Context,
    lptstrFilename: u32,
    _dwHandle: u32,
    dwLen: u32,
    lpData: u32,
) -> bool {
    let Some(r) = version_resource(ctx, lptstrFilename) else {
        crate::kernel32::set_last_error(1813);
        return false;
    };
    let n = (r.len() as u32).min(dwLen) as usize;
    ctx.memory
        .bytes
        .copy_within(r.start as usize..r.start as usize + n, lpData as usize);
    true
}

/// The root block ("\\": the VS_FIXEDFILEINFO) only; any other path is not found.
#[win32_derive::dllexport]
pub fn VerQueryValueA(
    ctx: &mut Context,
    pBlock: u32,
    lpSubBlock: u32,
    lplpBuffer: u32,
    puLen: u32,
) -> bool {
    let sub = ctx.memory.read_str(lpSubBlock);
    if sub != "\\" {
        log::warn!("VerQueryValueA({sub:?}): only the root block is supported");
        return false;
    }
    // VS_VERSIONINFO: wLength, wValueLength, wType, L"VS_VERSION_INFO\0" (32 bytes), padding to
    // 4 bytes, then the value.
    let value_len = ctx.memory.read::<u16>(pBlock + 2) as u32;
    if value_len == 0 {
        return false;
    }
    ctx.memory.write::<u32>(lplpBuffer, pBlock + 40);
    ctx.memory.write::<u32>(puLen, value_len);
    true
}
