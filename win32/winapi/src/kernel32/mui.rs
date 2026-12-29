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
const ERROR_FILE_NOT_FOUND: u32 = 2;

/// Whether the module file `path` carries a MUI resource (type "MUI", id 1), looked at as data
/// as Windows and Wine do (LoadLibraryExW with LOAD_LIBRARY_AS_DATAFILE |
/// LOAD_LIBRARY_AS_IMAGE_RESOURCE): nothing is loaded, mapped or run, and no module stays loaded
/// (a DLL not loaded yet ran its DllMain and stayed loaded through LoadLibraryW). An
/// already-loaded module is looked at in memory, a DLL file on disk is read (image_file), and
/// a builtin DLL has no MUI resource (Wine's carry none). Err: the error to set, as
/// LoadLibraryEx's (a file that isn't there: ERROR_FILE_NOT_FOUND, resource.c 669-672).
fn has_mui(ctx: &mut Context, path: &str) -> Result<bool, u32> {
    if super::image_file::datafile_missing(path) {
        return Err(ERROR_FILE_NOT_FOUND);
    }
    let name: Vec<u16> = "MUI".encode_utf16().collect();
    let typ = || exe::ResourceName::Name(kernel32::memory_wstr(&name));
    let is_exe = super::dll::module_path(0).is_some_and(|p| {
        p.eq_ignore_ascii_case(&super::extra::full_path(super::dll::trim_trailing_spaces(
            path,
        )))
    });
    let program = crate::program::find_by_name(path);
    let loaded = if is_exe {
        Some(0) // (find_resource_in: the exe's resources)
    } else if let Some(h) = super::image_file::module_handle(path) {
        Some(h)
    } else {
        program
            .filter(|d| crate::program::is_loaded(d))
            .map(|d| d.base)
    };
    if let Some(h) = loaded {
        let err = crate::last_error::read_last_error(ctx);
        let found = kernel32::find_resource_addr(ctx, h, exe::ResourceName::Id(1), typ());
        kernel32::set_last_error(err);
        return Ok(found != 0);
    }
    if program.is_some() {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "GetFileMUIInfo of a translated DLL not loaded yet: its resources aren't read without loading it (no MUI resource)"
        );
        return Ok(false);
    }
    if let Some(found) = super::image_file::file_has_resource(path, typ(), exe::ResourceName::Id(1))
    {
        return found;
    }
    if kernel32::lock().dlls.module_handle(path).is_some() {
        return Ok(false);
    }
    Err(ERROR_FILE_NOT_FOUND)
}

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

    let path = ctx.memory.read_wstr(pcwszFilePath.addr).to_string_lossy();
    let mui = match has_mui(ctx, &path) {
        Ok(mui) => mui,
        Err(err) => {
            kernel32::set_last_error(err);
            return false;
        }
    };
    if mui {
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

const MUI_LANGUAGE_ID: u32 = 0x4;
const MUI_LANGUAGE_NAME: u32 = 0x8;
const DEFAULT_UI_LANGID: u16 = 0x0409; // en-US

struct ThreadUiState {
    langid: u16,
    preferred: Vec<String>,
}

static THREAD_UI: std::sync::Mutex<Option<std::collections::HashMap<u32, ThreadUiState>>> =
    std::sync::Mutex::new(None);

fn read_multi_sz_w(ctx: &Context, mut addr: u32) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..64 {
        let s = ctx.memory.read_wstr(addr);
        if s.is_empty() {
            break;
        }
        let len = s.len();
        out.push(s.to_string_lossy());
        let step = u32::try_from(len.saturating_add(1))
            .unwrap_or(0)
            .saturating_mul(2);
        addr = addr.wrapping_add(step);
    }
    out
}

/// SetThreadPreferredUILanguages: stores or clears the calling thread's preferred UI language list.
// Wine: dlls/kernelbase/locale.c SetThreadPreferredUILanguages -> dlls/ntdll/locale.c
// RtlSetThreadPreferredUILanguages
#[win32_derive::dllexport]
pub fn SetThreadPreferredUILanguages(
    ctx: &mut Context,
    dwFlags: u32,
    pwszLanguagesBuffer: u32,
    pulNumLanguages: u32,
) -> bool {
    if dwFlags & (MUI_LANGUAGE_ID | MUI_LANGUAGE_NAME) == (MUI_LANGUAGE_ID | MUI_LANGUAGE_NAME) {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let tid = ctx.thread_id;
    let langs = if pwszLanguagesBuffer == 0 {
        Vec::new()
    } else {
        read_multi_sz_w(ctx, pwszLanguagesBuffer)
    };
    let count = langs.len() as u32;
    {
        let mut map = THREAD_UI.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map
            .get_or_insert_with(std::collections::HashMap::new)
            .entry(tid)
            .or_insert_with(|| ThreadUiState {
                langid: DEFAULT_UI_LANGID,
                preferred: Vec::new(),
            });
        entry.preferred = langs;
        if pwszLanguagesBuffer == 0 {
            entry.langid = DEFAULT_UI_LANGID;
        }
    }
    if pulNumLanguages != 0 {
        if !crate::guest::write_bytes(&mut ctx.memory, pulNumLanguages, &count.to_le_bytes()) {
            crate::guest::bad_pointer("SetThreadPreferredUILanguages", pulNumLanguages);
            return false;
        }
    }
    true
}

/// GetThreadUILanguage: returns the calling thread's UI language identifier (default en-US).
// Wine: dlls/kernelbase/locale.c GetThreadUILanguage
#[win32_derive::dllexport]
pub fn GetThreadUILanguage(ctx: &mut Context) -> u32 {
    let tid = ctx.thread_id;
    let map = THREAD_UI.lock().unwrap_or_else(|e| e.into_inner());
    u32::from(
        map.as_ref()
            .and_then(|m| m.get(&tid))
            .map_or(DEFAULT_UI_LANGID, |s| s.langid),
    )
}

/// SetThreadUILanguage: sets the calling thread's UI language identifier, or returns the current
/// one when `langid` is 0.
// Wine: dlls/kernelbase/locale.c SetThreadUILanguage
#[win32_derive::dllexport]
pub fn SetThreadUILanguage(ctx: &mut Context, langid: u32) -> u32 {
    let id = (langid & 0xffff) as u16;
    if id == 0 {
        return GetThreadUILanguage(ctx);
    }
    let tid = ctx.thread_id;
    let mut map = THREAD_UI.lock().unwrap_or_else(|e| e.into_inner());
    let entry = map
        .get_or_insert_with(std::collections::HashMap::new)
        .entry(tid)
        .or_insert_with(|| ThreadUiState {
            langid: DEFAULT_UI_LANGID,
            preferred: Vec::new(),
        });
    entry.langid = id;
    u32::from(id)
}
