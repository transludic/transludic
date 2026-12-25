// SPDX-License-Identifier: Apache-2.0
//! File-backed COM `IStream` for `SHCreateStreamOnFileA/W/Ex`.
// provenance-default: wine-informed

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::Context;

use crate::{com, kernel32};

const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_POINTER: u32 = 0x8000_4003;
const STG_E_INVALIDFUNCTION: u32 = 0x8003_0001;
const STG_E_INVALIDPOINTER: u32 = 0x8003_0009;
const STG_E_SEEKERROR: u32 = 0x8003_0019;

const STGM_READ: u32 = 0x0000_0000;
const STGM_WRITE: u32 = 0x0000_0001;
const STGM_READWRITE: u32 = 0x0000_0002;
const STGM_SHARE_EXCLUSIVE: u32 = 0x0000_0010;
const STGM_SHARE_DENY_WRITE: u32 = 0x0000_0020;
const STGM_SHARE_DENY_READ: u32 = 0x0000_0030;
const STGM_SHARE_DENY_NONE: u32 = 0x0000_0040;
const STGM_FAILIFTHERE: u32 = 0x0000_0000;
const STGM_CREATE: u32 = 0x0000_1000;
const STGM_TRANSACTED: u32 = 0x0001_0000;
const STGM_CONVERT: u32 = 0x0002_0000;
const STGM_DELETEONRELEASE: u32 = 0x0400_0000;

const IID_IUNKNOWN: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const IID_ISTREAM: [u8; 16] = [
    0x0c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const IID_ISEQUENTIALSTREAM: [u8; 16] = [
    0x30, 0x3a, 0x73, 0x0c, 0x1c, 0x2a, 0xce, 0x11, 0xad, 0xe5, 0x00, 0xaa, 0x00, 0x44, 0x77, 0x3d,
];

fn hresult_from_win32(err: u32) -> u32 {
    if err == 0 {
        0
    } else if err & 0x8000_0000 != 0 {
        err
    } else {
        0x8007_0000 | (err & 0xffff)
    }
}

struct FileStreamObj {
    refs: u32,
    handle: crate::HANDLE,
    mode: u32,
    path: String,
}

static STREAMS: Mutex<Option<HashMap<u32, FileStreamObj>>> = Mutex::new(None);
static VTABLE: AtomicU32 = AtomicU32::new(0);

fn with_streams<T>(f: impl FnOnce(&mut HashMap<u32, FileStreamObj>) -> T) -> T {
    let mut guard = STREAMS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(guard.get_or_insert_with(HashMap::new))
}

/// COM `IStream` vtable for file-backed streams created by `SHCreateStreamOnFile*`.
// Wine: dlls/shcore/main.c filestreamvtbl
pub mod FileStream {
    use super::*;

    com::com_methods!(
        "FileStream",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Read",
            "Write",
            "Seek",
            "SetSize",
            "CopyTo",
            "Commit",
            "Revert",
            "LockRegion",
            "UnlockRegion",
            "Stat",
            "Clone",
        ]
    );

    // Wine: dlls/shcore/main.c shstream_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            return E_POINTER;
        }
        let _ = crate::guest::write_user(&mut ctx.memory, ppv, &0u32.to_le_bytes());
        let Some(iid) =
            crate::guest::bytes(&ctx.memory, riid, 16).and_then(|b| <[u8; 16]>::try_from(b).ok())
        else {
            return E_NOINTERFACE;
        };
        if iid == IID_IUNKNOWN || iid == IID_ISTREAM || iid == IID_ISEQUENTIALSTREAM {
            AddRef(ctx, this);
            let _ = crate::guest::write_user(&mut ctx.memory, ppv, &this.to_le_bytes());
            S_OK
        } else {
            E_NOINTERFACE
        }
    }

    // Wine: dlls/shcore/main.c shstream_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        with_streams(|m| {
            if let Some(s) = m.get_mut(&this) {
                s.refs = s.refs.saturating_add(1);
                s.refs
            } else {
                0
            }
        })
    }

    // Wine: dlls/shcore/main.c filestream_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let drop_obj = with_streams(|m| {
            let s = m.get_mut(&this)?;
            s.refs = s.refs.saturating_sub(1);
            if s.refs == 0 { m.remove(&this) } else { None }
        });
        if let Some(obj) = drop_obj {
            kernel32::CloseHandle(ctx, obj.handle);
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
            0
        } else {
            with_streams(|m| m.get(&this).map_or(0, |s| s.refs))
        }
    }

    // Wine: dlls/shcore/main.c filestream_Read
    #[win32_derive::dllexport]
    pub fn Read(ctx: &mut Context, this: u32, pv: u32, cb: u32, pcbRead: u32) -> u32 {
        if pv == 0 && cb != 0 {
            return STG_E_INVALIDPOINTER;
        }
        let Some(handle) = with_streams(|m| m.get(&this).map(|s| s.handle)) else {
            return E_INVALIDARG;
        };
        if cb == 0 {
            if pcbRead != 0 {
                let _ = crate::guest::write_user(&mut ctx.memory, pcbRead, &0u32.to_le_bytes());
            }
            return S_OK;
        }
        let tmp = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, 4)
            .unwrap_or(0);
        if tmp == 0 {
            return 0x8007_000e; // E_OUTOFMEMORY
        }
        let ok = kernel32::ReadFile(
            ctx,
            handle,
            crate::Ptr::new(pv),
            cb,
            crate::Ptr::new(tmp),
            crate::Ptr::new(0),
        );
        let read = ctx.memory.read::<u32>(tmp);
        kernel32::lock().process_heap.free(&mut ctx.memory, tmp);
        if pcbRead != 0 {
            let _ = crate::guest::write_user(&mut ctx.memory, pcbRead, &read.to_le_bytes());
        }
        if !ok {
            return hresult_from_win32(kernel32::last_error());
        }
        if read < cb { S_FALSE } else { S_OK }
    }

    // Wine: dlls/shcore/main.c filestream_Write
    #[win32_derive::dllexport]
    pub fn Write(ctx: &mut Context, this: u32, pv: u32, cb: u32, pcbWritten: u32) -> u32 {
        if pv == 0 && cb != 0 {
            return STG_E_INVALIDPOINTER;
        }
        let Some((handle, mode)) = with_streams(|m| m.get(&this).map(|s| (s.handle, s.mode)))
        else {
            return E_INVALIDARG;
        };
        if (mode & 0xf) == STGM_READ {
            return 0x8003_0005; // STG_E_ACCESSDENIED
        }
        if cb == 0 {
            if pcbWritten != 0 {
                let _ = crate::guest::write_user(&mut ctx.memory, pcbWritten, &0u32.to_le_bytes());
            }
            return S_OK;
        }
        let tmp = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, 4)
            .unwrap_or(0);
        if tmp == 0 {
            return 0x8007_000e;
        }
        let ok = kernel32::WriteFile(
            ctx,
            handle.to_raw(),
            crate::Ptr::new(pv),
            cb,
            crate::Ptr::new(tmp),
            crate::Ptr::new(0),
        ) != 0;
        let written = ctx.memory.read::<u32>(tmp);
        kernel32::lock().process_heap.free(&mut ctx.memory, tmp);
        if pcbWritten != 0 {
            let _ = crate::guest::write_user(&mut ctx.memory, pcbWritten, &written.to_le_bytes());
        }
        if !ok {
            hresult_from_win32(kernel32::last_error())
        } else {
            S_OK
        }
    }

    // Wine: dlls/shcore/main.c filestream_Seek
    #[win32_derive::dllexport]
    pub fn Seek(
        ctx: &mut Context,
        this: u32,
        dlibMove: u64,
        dwOrigin: u32,
        plibNewPosition: u32,
    ) -> u32 {
        let method = match dwOrigin {
            0 => kernel32::MoveMethod::FILE_BEGIN,
            1 => kernel32::MoveMethod::FILE_CURRENT,
            2 => kernel32::MoveMethod::FILE_END,
            _ => return STG_E_INVALIDFUNCTION,
        };
        let Some(handle) = with_streams(|m| m.get(&this).map(|s| s.handle)) else {
            return E_INVALIDARG;
        };
        let high_ptr = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, 4)
            .unwrap_or(0);
        if high_ptr == 0 {
            return 0x8007_000e;
        }
        let dlibMove = dlibMove as i64;
        let low = dlibMove as i32;
        let high = (dlibMove >> 32) as i32;
        ctx.memory.write::<i32>(high_ptr, high);
        kernel32::set_last_error(0);
        let new_low =
            kernel32::SetFilePointer(ctx, handle, low, crate::Ptr::new(high_ptr), Ok(method));
        let new_high = ctx.memory.read::<u32>(high_ptr);
        kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, high_ptr);
        if new_low == u32::MAX && kernel32::last_error() != 0 {
            return STG_E_SEEKERROR;
        }
        if plibNewPosition != 0 {
            let pos = (u64::from(new_high) << 32) | u64::from(new_low);
            let _ = crate::guest::write_user(&mut ctx.memory, plibNewPosition, &pos.to_le_bytes());
        }
        S_OK
    }

    // Wine: dlls/shcore/main.c filestream_SetSize
    #[win32_derive::dllexport]
    pub fn SetSize(ctx: &mut Context, this: u32, libNewSize: u64) -> u32 {
        let Some(handle) = with_streams(|m| m.get(&this).map(|s| s.handle)) else {
            return E_INVALIDARG;
        };
        let cur = kernel32::SetFilePointer(
            ctx,
            handle,
            0,
            crate::Ptr::new(0),
            Ok(kernel32::MoveMethod::FILE_CURRENT),
        );
        let _ = kernel32::SetFilePointer(
            ctx,
            handle,
            libNewSize as i32,
            crate::Ptr::new(0),
            Ok(kernel32::MoveMethod::FILE_BEGIN),
        );
        let ok = kernel32::SetEndOfFile(ctx, handle);
        let _ = kernel32::SetFilePointer(
            ctx,
            handle,
            cur as i32,
            crate::Ptr::new(0),
            Ok(kernel32::MoveMethod::FILE_BEGIN),
        );
        if ok {
            S_OK
        } else {
            hresult_from_win32(kernel32::last_error())
        }
    }

    // Wine: dlls/shcore/main.c filestream_CopyTo
    #[win32_derive::dllexport]
    pub fn CopyTo(
        _ctx: &mut Context,
        _this: u32,
        _pstm: u32,
        _cb: u64,
        _pcbRead: u32,
        _pcbWritten: u32,
    ) -> u32 {
        E_NOTIMPL
    }

    // Wine: dlls/shcore/main.c filestream_Commit
    #[win32_derive::dllexport]
    pub fn Commit(_ctx: &mut Context, _this: u32, _grfCommitFlags: u32) -> u32 {
        S_OK
    }

    // Wine: dlls/shcore/main.c shstream_Revert
    #[win32_derive::dllexport]
    pub fn Revert(_ctx: &mut Context, _this: u32) -> u32 {
        E_NOTIMPL
    }

    // Wine: dlls/shcore/main.c shstream_LockRegion
    #[win32_derive::dllexport]
    pub fn LockRegion(
        _ctx: &mut Context,
        _this: u32,
        _libOffset: u64,
        _cb: u64,
        _dwLockType: u32,
    ) -> u32 {
        E_NOTIMPL
    }

    // Wine: dlls/shcore/main.c shstream_UnlockRegion
    #[win32_derive::dllexport]
    pub fn UnlockRegion(
        _ctx: &mut Context,
        _this: u32,
        _libOffset: u64,
        _cb: u64,
        _dwLockType: u32,
    ) -> u32 {
        E_NOTIMPL
    }

    // Wine: dlls/shcore/main.c filestream_Stat
    #[win32_derive::dllexport]
    pub fn Stat(ctx: &mut Context, this: u32, pstatstg: u32, grfStatFlag: u32) -> u32 {
        if pstatstg == 0 {
            return STG_E_INVALIDPOINTER;
        }
        let Some((handle, mode, path)) =
            with_streams(|m| m.get(&this).map(|s| (s.handle, s.mode, s.path.clone())))
        else {
            return E_INVALIDARG;
        };
        // STATSTG is 72 bytes on i386.
        let _ = crate::guest::write_user(&mut ctx.memory, pstatstg, &[0u8; 72]);
        // pwcsName (offset 0) unless STATFLAG_NONAME (1).
        if grfStatFlag & 1 == 0 {
            let w: Vec<u8> = path
                .encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect();
            let p = crate::ole32::CoTaskMemAlloc(ctx, w.len() as u32);
            if p != 0 {
                let _ = crate::guest::write_user(&mut ctx.memory, p, &w);
                let _ = crate::guest::write_user(&mut ctx.memory, pstatstg, &p.to_le_bytes());
            }
        }
        // type = STGTY_STREAM (2) at offset 4.
        let _ = crate::guest::write_user(
            &mut ctx.memory,
            pstatstg.wrapping_add(4),
            &2u32.to_le_bytes(),
        );
        // cbSize at offset 8.
        let size = u64::from(kernel32::GetFileSize(ctx, handle, crate::Ptr::new(0)));
        let _ = crate::guest::write_user(
            &mut ctx.memory,
            pstatstg.wrapping_add(8),
            &size.to_le_bytes(),
        );
        // grfMode at offset 40.
        let _ = crate::guest::write_user(
            &mut ctx.memory,
            pstatstg.wrapping_add(40),
            &mode.to_le_bytes(),
        );
        S_OK
    }

    // Wine: dlls/shcore/main.c shstream_Clone
    #[win32_derive::dllexport]
    pub fn Clone(_ctx: &mut Context, _this: u32, ppstm: u32) -> u32 {
        if ppstm != 0 {
            let _ = crate::guest::write_user(&mut _ctx.memory, ppstm, &0u32.to_le_bytes());
        }
        E_NOTIMPL
    }
}

fn create_file_stream(
    ctx: &mut Context,
    path_w_ptr: u32,
    path_str: String,
    mode: u32,
    attributes: u32,
    create: bool,
    template: u32,
    ret: u32,
) -> u32 {
    if path_w_ptr == 0 || ret == 0 || template != 0 {
        return E_INVALIDARG;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, ret, &0u32.to_le_bytes());

    let access = match mode & 0xf {
        STGM_WRITE | STGM_READWRITE => 0x8000_0000u32 | 0x4000_0000u32, // GENERIC_READ | GENERIC_WRITE
        STGM_READ => 0x8000_0000u32,                                    // GENERIC_READ
        _ => return E_INVALIDARG,
    };
    let share = match mode & 0xf0 {
        0 | STGM_SHARE_DENY_NONE => 1 | 2, // FILE_SHARE_READ | FILE_SHARE_WRITE
        STGM_SHARE_DENY_READ => 2,
        STGM_SHARE_DENY_WRITE => 1,
        STGM_SHARE_EXCLUSIVE => 0,
        _ => return E_INVALIDARG,
    };
    let disp = match mode & 0xf000 {
        STGM_FAILIFTHERE => {
            if create {
                kernel32::CreationDisposition::CREATE_NEW
            } else {
                kernel32::CreationDisposition::OPEN_EXISTING
            }
        }
        STGM_CREATE => kernel32::CreationDisposition::CREATE_ALWAYS,
        _ => return E_INVALIDARG,
    };

    let h = kernel32::CreateFileW(
        ctx,
        crate::Ptr::new(path_w_ptr),
        access,
        share,
        crate::Ptr::new(0),
        Ok(disp),
        attributes,
        0,
    );
    if h.is_invalid() {
        return hresult_from_win32(kernel32::last_error());
    }

    let mut vt = VTABLE.load(Ordering::Relaxed);
    let obj = match com::try_new_object(ctx, "shlwapi", &mut vt, FileStream::EXPORTS) {
        Ok(o) => {
            VTABLE.store(vt, Ordering::Relaxed);
            o
        }
        Err(hr) => {
            kernel32::CloseHandle(ctx, h);
            return hr;
        }
    };
    with_streams(|m| {
        m.insert(
            obj,
            FileStreamObj {
                refs: 1,
                handle: h,
                mode,
                path: path_str,
            },
        );
    });
    let _ = crate::guest::write_user(&mut ctx.memory, ret, &obj.to_le_bytes());
    S_OK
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
    let path_str = ctx.memory.read_wstr(pszFile).to_string_lossy();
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
    let ansi = ctx.memory.read_cstr(pszFile).to_vec();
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
        return 0x8007_000e; // E_OUTOFMEMORY
    }
    let _ = crate::guest::write_user(&mut ctx.memory, tmp, &w_bytes);
    let hr = SHCreateStreamOnFileW(ctx, tmp, grfMode, ppstm);
    kernel32::lock().process_heap.free(&mut ctx.memory, tmp);
    hr
}

#[cfg(test)]
#[path = "tests_istream.rs"]
mod tests;
