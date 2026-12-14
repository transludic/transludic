// provenance-default: wine-informed dlls/kernelbase/locale.c GetFileMUIInfo

//! GetFileMUIInfo (Vista's MUI files): what kind of MUI file a module is. A module without a
//! MUI resource is MUI_FILETYPE_NOT_LANGUAGE_NEUTRAL; the language-neutral kinds (a MUI
//! resource, which no game of the release era carries) are refused, reported.

#![allow(non_snake_case)]

use runtime::Context;

use crate::{Ptr, kernel32};

/// sizeof(FILEMUIINFO): dwSize, dwVersion, dwFileType, two 16-byte checksums, seven DWORD
/// offsets and sizes, abBuffer[8] (Wine include/winnls.h).
const FILEMUIINFO_SIZE: u32 = 80;
const MUI_FILEINFO_VERSION: u32 = 1;
const MUI_FILETYPE_NOT_LANGUAGE_NEUTRAL: u32 = 1;
const MUI_QUERY_TYPE: u32 = 1;
const MUI_QUERY_CHECKSUM: u32 = 2;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;
/// LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE, as Wine loads the file.
const AS_DATAFILE_IMAGE_RESOURCE: u32 = 0x2 | 0x20;

fn read_u32(ctx: &Context, addr: u32) -> Option<u32> {
    let b = crate::guest::bytes(&ctx.memory, addr, 4)?;
    Some(u32::from_le_bytes(b.try_into().ok()?))
}

/// GetFileMUIInfo: with no FILEMUIINFO (and *pcbFileMUIInfo 0), the size it takes; with one,
/// zeroed and filled (dwSize kept, dwVersion, dwFileType when MUI_QUERY_TYPE, which with
/// MUI_QUERY_CHECKSUM is what flags 0 means). A NULL path or size, a buffer without a size, or a
/// FILEMUIINFO whose dwSize isn't *pcbFileMUIInfo, is under sizeof(FILEMUIINFO) or whose
/// dwVersion isn't MUI_FILEINFO_VERSION: FALSE, ERROR_INVALID_PARAMETER, *pcbFileMUIInfo 0. A
/// file that doesn't load: FALSE with the loader's error (kernel32 tests resource.c 669-710).
// Wine: dlls/kernelbase/locale.c GetFileMUIInfo
#[win32_derive::dllexport]
pub fn GetFileMUIInfo(
    ctx: &mut Context,
    dwFlags: u32,
    pcwszFilePath: Ptr<u16>,
    pFileMUIInfo: u32,
    pcbFileMUIInfo: u32,
) -> bool {
    let size = if pcbFileMUIInfo == 0 {
        None
    } else {
        read_u32(ctx, pcbFileMUIInfo)
    };
    let valid = match size {
        _ if pcwszFilePath.addr == 0 => false,
        None => false,
        Some(size) if pFileMUIInfo == 0 => size == 0,
        Some(size) => {
            size >= FILEMUIINFO_SIZE
                && read_u32(ctx, pFileMUIInfo) == Some(size)
                && read_u32(ctx, pFileMUIInfo.wrapping_add(4)) == Some(MUI_FILEINFO_VERSION)
        }
    };
    let Some(size) = size.filter(|_| valid) else {
        if pcbFileMUIInfo != 0 {
            let _ = crate::guest::write_bytes(&mut ctx.memory, pcbFileMUIInfo, &[0; 4]);
        }
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let flags = if dwFlags == 0 {
        MUI_QUERY_TYPE | MUI_QUERY_CHECKSUM
    } else {
        dwFlags
    };

    let hmod = kernel32::LoadLibraryExW(ctx, pcwszFilePath, 0, AS_DATAFILE_IMAGE_RESOURCE);
    if hmod == 0 {
        return false;
    }
    let mui = {
        let err = kernel32::last_error();
        let name: Vec<u16> = "MUI".encode_utf16().collect();
        let found = kernel32::find_resource_addr(
            ctx,
            hmod,
            exe::ResourceName::Id(1),
            exe::ResourceName::Name(kernel32::memory_wstr(&name)),
        );
        kernel32::set_last_error(err);
        found
    };
    kernel32::FreeLibrary(ctx, hmod);
    if mui != 0 {
        crate::faked::faked!(
            "kernel32",
            "GetFileMUIInfo of a language-neutral file (a MUI resource): not read, FALSE with ERROR_CALL_NOT_IMPLEMENTED"
        );
        kernel32::set_last_error(ERROR_CALL_NOT_IMPLEMENTED);
        return false;
    }

    if pFileMUIInfo == 0 {
        return crate::guest::write_bytes(
            &mut ctx.memory,
            pcbFileMUIInfo,
            &FILEMUIINFO_SIZE.to_le_bytes(),
        );
    }
    // (Wine checks info->dwSize < sizeof(FILEMUIINFO) here too: the validation above has.)
    let file_type = if flags & MUI_QUERY_TYPE != 0 {
        MUI_FILETYPE_NOT_LANGUAGE_NEUTRAL
    } else {
        0
    };
    let mut info = Vec::with_capacity(FILEMUIINFO_SIZE as usize);
    for field in [size, MUI_FILEINFO_VERSION, file_type] {
        info.extend_from_slice(&field.to_le_bytes());
    }
    info.resize(FILEMUIINFO_SIZE as usize, 0);
    if !crate::guest::write_bytes(&mut ctx.memory, pFileMUIInfo, &info) {
        crate::guest::bad_pointer("GetFileMUIInfo", pFileMUIInfo);
        return false;
    }
    true
}
