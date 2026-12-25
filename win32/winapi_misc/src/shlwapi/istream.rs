// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/shcore/main.c SHCreateStreamOnFileEx, SHCreateStreamOnFileW, SHCreateStreamOnFileA (LGPL-2.1-or-later)
// Wine 12.0-rc1 dlls/shcore/main.c:
//   Copyright 2002 Jon Griffiths
//   Copyright 2016 Sebastian Lackner
// This file is under the GNU Lesser General Public License, version 2.1 or (at your option)
// any later version, as Wine is (LICENSES/LGPL-2.1-or-later.txt).
//! `SHCreateStreamOnFileA/W/Ex` entry points for `shlwapi`, backed by `shlwapi_stream::FileStream`.

use runtime::Context;

use crate::kernel32;
use crate::shlwapi_stream::{E_INVALIDARG, E_OUTOFMEMORY, create_file_stream, hresult_from_win32};

const STGM_TRANSACTED: u32 = 0x0001_0000;
const STGM_CONVERT: u32 = 0x0002_0000;
const STGM_DELETEONRELEASE: u32 = 0x0400_0000;

fn read_wstr_checked(ctx: &Context, ptr: u32) -> Option<String> {
    let mut units = Vec::new();
    let mut at = ptr;
    loop {
        let b = crate::guest::bytes(&ctx.memory, at, 2)?;
        let u = u16::from_le_bytes([*b.first()?, *b.get(1)?]);
        if u == 0 {
            return Some(String::from_utf16_lossy(&units));
        }
        units.push(u);
        at = at.checked_add(2)?;
    }
}

fn read_cstr_checked(ctx: &Context, ptr: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = ptr;
    loop {
        let b = crate::guest::bytes(&ctx.memory, at, 1)?.first().copied()?;
        if b == 0 {
            return Some(out);
        }
        out.push(b);
        at = at.checked_add(1)?;
    }
}

/// SHCreateStreamOnFileEx: opens or creates a file and wraps it in a COM `IStream`.
// Wine: dlls/shcore/main.c SHCreateStreamOnFileEx
#[win32_derive::dllexport]
pub fn SHCreateStreamOnFileEx(
    ctx: &mut Context,
    pszFile: u32,
    grfMode: u32,
    dwAttributes: u32,
    fCreate: bool,
    pstmTemplate: u32,
    ppstm: u32,
) -> u32 {
    if pszFile == 0 || ppstm == 0 || pstmTemplate != 0 {
        return E_INVALIDARG;
    }
    let Some(path_str) = read_wstr_checked(ctx, pszFile) else {
        crate::guest::bad_pointer("SHCreateStreamOnFileEx", pszFile);
        return hresult_from_win32(crate::guest::ERROR_NOACCESS);
    };
    create_file_stream(
        ctx,
        pszFile,
        path_str,
        grfMode,
        dwAttributes,
        fCreate,
        pstmTemplate,
        ppstm,
    )
}

/// SHCreateStreamOnFileW: opens or creates a file-backed `IStream` (rejecting unsupported STGM flags).
// Wine: dlls/shcore/main.c SHCreateStreamOnFileW
#[win32_derive::dllexport]
pub fn SHCreateStreamOnFileW(ctx: &mut Context, pszFile: u32, grfMode: u32, ppstm: u32) -> u32 {
    if pszFile == 0 || ppstm == 0 {
        return E_INVALIDARG;
    }
    if grfMode & (STGM_CONVERT | STGM_DELETEONRELEASE | STGM_TRANSACTED) != 0 {
        return E_INVALIDARG;
    }
    SHCreateStreamOnFileEx(ctx, pszFile, grfMode, 0, false, 0, ppstm)
}

/// SHCreateStreamOnFileA: ANSI wrapper over SHCreateStreamOnFileW.
// Wine: dlls/shcore/main.c SHCreateStreamOnFileA (!path -> HRESULT_FROM_WIN32(ERROR_PATH_NOT_FOUND))
#[win32_derive::dllexport]
pub fn SHCreateStreamOnFileA(ctx: &mut Context, pszFile: u32, grfMode: u32, ppstm: u32) -> u32 {
    if pszFile == 0 {
        return hresult_from_win32(3); // ERROR_PATH_NOT_FOUND
    }
    if ppstm == 0 {
        return E_INVALIDARG;
    }
    if grfMode & (STGM_CONVERT | STGM_DELETEONRELEASE | STGM_TRANSACTED) != 0 {
        return E_INVALIDARG;
    }
    let Some(ansi) = read_cstr_checked(ctx, pszFile) else {
        crate::guest::bad_pointer("SHCreateStreamOnFileA", pszFile);
        return hresult_from_win32(crate::guest::ERROR_NOACCESS);
    };
    let w_bytes: Vec<u8> = ansi
        .iter()
        .map(|&b| kernel32::cp1252_to_unicode(b))
        .chain(std::iter::once(0u16))
        .flat_map(u16::to_le_bytes)
        .collect();
    let tmp = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, w_bytes.len() as u32)
        .unwrap_or(0);
    if tmp == 0 {
        return E_OUTOFMEMORY;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, tmp, &w_bytes);
    let hr = SHCreateStreamOnFileW(ctx, tmp, grfMode, ppstm);
    kernel32::lock().process_heap.free(&mut ctx.memory, tmp);
    hr
}

#[cfg(test)]
#[path = "tests_istream.rs"]
mod tests;
