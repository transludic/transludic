// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/shcore/main.c filestream_Read, filestream_Write, filestream_SetSize, filestream_CopyTo, filestream_Stat, SHCreateStreamOnFileEx (LGPL-2.1-or-later)
// Wine 12.0-rc1 dlls/shcore/main.c:
//   Copyright 2002 Jon Griffiths
//   Copyright 2016 Sebastian Lackner
// This file is under the GNU Lesser General Public License, version 2.1 or (at your option)
// any later version, as Wine is (LICENSES/LGPL-2.1-or-later.txt).
//! File-backed COM `IStream` for `shlwapi`'s `SHCreateStreamOnFileA/W/Ex`, under its own
//! pseudo-DLL `"shlwapi_stream"` so existing `shlwapi` importers keep their builtin numbering
//! (layouts opt in with `"dynamic shlwapi_stream"`, matching `ole32_stg`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::Context;

use crate::{com, kernel32};

pub const DLL: &str = "shlwapi_stream";

pub(crate) const S_OK: u32 = 0;
pub(crate) const S_FALSE: u32 = 1;
pub(crate) const E_FAIL: u32 = 0x8000_4005;
pub(crate) const E_INVALIDARG: u32 = 0x8007_0057;
pub(crate) const E_NOINTERFACE: u32 = 0x8000_4002;
pub(crate) const E_NOTIMPL: u32 = 0x8000_4001;
pub(crate) const E_POINTER: u32 = 0x8000_4003;
pub(crate) const E_OUTOFMEMORY: u32 = 0x8007_000e;
pub(crate) const STG_E_ACCESSDENIED: u32 = 0x8003_0005;
pub(crate) const STG_E_INVALIDPOINTER: u32 = 0x8003_0009;

pub(crate) const STGM_READ: u32 = 0x0000_0000;
pub(crate) const STGM_WRITE: u32 = 0x0000_0001;
pub(crate) const STGM_READWRITE: u32 = 0x0000_0002;
pub(crate) const STGM_SHARE_EXCLUSIVE: u32 = 0x0000_0010;
pub(crate) const STGM_SHARE_DENY_WRITE: u32 = 0x0000_0020;
pub(crate) const STGM_SHARE_DENY_READ: u32 = 0x0000_0030;
pub(crate) const STGM_SHARE_DENY_NONE: u32 = 0x0000_0040;
pub(crate) const STGM_FAILIFTHERE: u32 = 0x0000_0000;
pub(crate) const STGM_CREATE: u32 = 0x0000_1000;

const IID_IUNKNOWN: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const IID_ISTREAM: [u8; 16] = [
    0x0c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const IID_ISEQUENTIALSTREAM: [u8; 16] = [
    0x30, 0x3a, 0x73, 0x0c, 0x1c, 0x2a, 0xce, 0x11, 0xad, 0xe5, 0x00, 0xaa, 0x00, 0x44, 0x77, 0x3d,
];

pub(crate) fn hresult_from_win32(err: u32) -> u32 {
    if err == 0 {
        0
    } else if err & 0x8000_0000 != 0 {
        err
    } else {
        0x8007_0000 | (err & 0xffff)
    }
}

fn read_u32(mem: &runtime::Memory, addr: u32) -> Option<u32> {
    crate::guest::bytes(mem, addr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

struct FileStreamObj {
    refs: u32,
    handle: crate::HANDLE,
    mode: u32,
    path: String,
}

static STREAMS: Mutex<Option<HashMap<u32, FileStreamObj>>> = Mutex::new(None);
pub(crate) static VTABLE: AtomicU32 = AtomicU32::new(0);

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
        if !crate::guest::write_user(&mut ctx.memory, ppv, &0u32.to_le_bytes()) {
            crate::guest::bad_pointer("FileStream::QueryInterface", ppv);
            return E_POINTER;
        }
        let Some(iid) = crate::guest::user_bytes(&ctx.memory, riid, 16)
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
        else {
            crate::guest::bad_pointer("FileStream::QueryInterface", riid);
            return E_NOINTERFACE;
        };
        if iid == IID_IUNKNOWN || iid == IID_ISTREAM || iid == IID_ISEQUENTIALSTREAM {
            AddRef(ctx, this);
            if !crate::guest::write_user(&mut ctx.memory, ppv, &this.to_le_bytes()) {
                Release(ctx, this);
                crate::guest::bad_pointer("FileStream::QueryInterface", ppv);
                return E_POINTER;
            }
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
        // The count that this call left: another thread may release the last one right after.
        let (left, drop_obj) = with_streams(|m| {
            let Some(s) = m.get_mut(&this) else {
                return (0, None);
            };
            s.refs = s.refs.saturating_sub(1);
            let left = s.refs;
            (left, if left == 0 { m.remove(&this) } else { None })
        });
        #[cfg(test)]
        {
            let hook = TEST_RELEASED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(hook) = hook {
                hook();
            }
        }
        if let Some(obj) = drop_obj {
            kernel32::CloseHandle(ctx, obj.handle);
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        left
    }

    /// Run once, when Release has counted its reference out.
    #[cfg(test)]
    pub(crate) static TEST_RELEASED: Mutex<Option<Box<dyn FnOnce() + Send>>> = Mutex::new(None);

    // Wine: dlls/shcore/main.c filestream_Read
    #[win32_derive::dllexport]
    pub fn Read(ctx: &mut Context, this: u32, pv: u32, cb: u32, pcbRead: u32) -> u32 {
        let Some(handle) = with_streams(|m| m.get(&this).map(|s| s.handle)) else {
            return E_INVALIDARG;
        };
        if cb == 0 {
            if pcbRead != 0
                && !crate::guest::write_user(&mut ctx.memory, pcbRead, &0u32.to_le_bytes())
            {
                crate::guest::bad_pointer("FileStream::Read", pcbRead);
                return STG_E_INVALIDPOINTER;
            }
            return S_OK;
        }
        // Wine calls ReadFile directly; a NULL or unreadable user buffer fails ReadFile and
        // filestream_Read returns S_FALSE without touching *pcbRead.
        if crate::guest::user_bytes(&ctx.memory, pv, cb as usize).is_none() {
            if pv != 0 {
                crate::guest::bad_pointer("FileStream::Read", pv);
            }
            return S_FALSE;
        }
        let tmp = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, 4)
            .unwrap_or(0);
        if tmp == 0 {
            return E_OUTOFMEMORY;
        }
        let ok = kernel32::ReadFile(
            ctx,
            handle,
            crate::Ptr::new(pv),
            cb,
            crate::Ptr::new(tmp),
            crate::Ptr::new(0),
        );
        let read = read_u32(&ctx.memory, tmp).unwrap_or(0);
        kernel32::lock().process_heap.free(&mut ctx.memory, tmp);
        if !ok {
            // Wine: dlls/shcore/main.c filestream_Read returns S_FALSE on ReadFile error
            // without writing *pcbRead.
            return S_FALSE;
        }
        if pcbRead != 0 && !crate::guest::write_user(&mut ctx.memory, pcbRead, &read.to_le_bytes())
        {
            crate::guest::bad_pointer("FileStream::Read", pcbRead);
            return STG_E_INVALIDPOINTER;
        }
        if read < cb { S_FALSE } else { S_OK }
    }

    // Wine: dlls/shcore/main.c filestream_Write
    #[win32_derive::dllexport]
    pub fn Write(ctx: &mut Context, this: u32, pv: u32, cb: u32, pcbWritten: u32) -> u32 {
        let Some((handle, mode)) = with_streams(|m| m.get(&this).map(|s| (s.handle, s.mode)))
        else {
            return E_INVALIDARG;
        };
        if (mode & 0xf) == STGM_READ {
            return STG_E_ACCESSDENIED;
        }
        if cb == 0 {
            if pcbWritten != 0
                && !crate::guest::write_user(&mut ctx.memory, pcbWritten, &0u32.to_le_bytes())
            {
                crate::guest::bad_pointer("FileStream::Write", pcbWritten);
                return STG_E_INVALIDPOINTER;
            }
            return S_OK;
        }
        // Wine calls WriteFile directly; a NULL or unreadable user buffer fails WriteFile with
        // ERROR_NOACCESS and returns HRESULT_FROM_WIN32 without touching *pcbWritten.
        if crate::guest::user_bytes(&ctx.memory, pv, cb as usize).is_none() {
            if pv != 0 {
                crate::guest::bad_pointer("FileStream::Write", pv);
            }
            return hresult_from_win32(crate::guest::ERROR_NOACCESS);
        }
        let tmp = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, 4)
            .unwrap_or(0);
        if tmp == 0 {
            return E_OUTOFMEMORY;
        }
        let ok = kernel32::WriteFile(
            ctx,
            handle.to_raw(),
            crate::Ptr::new(pv),
            cb,
            crate::Ptr::new(tmp),
            crate::Ptr::new(0),
        ) != 0;
        let written = read_u32(&ctx.memory, tmp).unwrap_or(0);
        kernel32::lock().process_heap.free(&mut ctx.memory, tmp);
        if !ok {
            return hresult_from_win32(kernel32::last_error());
        }
        if pcbWritten != 0
            && !crate::guest::write_user(&mut ctx.memory, pcbWritten, &written.to_le_bytes())
        {
            crate::guest::bad_pointer("FileStream::Write", pcbWritten);
            return STG_E_INVALIDPOINTER;
        }
        S_OK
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
            _ => return E_INVALIDARG,
        };
        let Some(handle) = with_streams(|m| m.get(&this).map(|s| s.handle)) else {
            return E_INVALIDARG;
        };
        let high_ptr = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, 4)
            .unwrap_or(0);
        if high_ptr == 0 {
            return E_OUTOFMEMORY;
        }
        let dlibMove = dlibMove as i64;
        let low = dlibMove as i32;
        let high = (dlibMove >> 32) as i32;
        let _ = crate::guest::write_user(&mut ctx.memory, high_ptr, &high.to_le_bytes());
        kernel32::set_last_error(0);
        let new_low =
            kernel32::SetFilePointer(ctx, handle, low, crate::Ptr::new(high_ptr), Ok(method));
        let new_high = read_u32(&ctx.memory, high_ptr).unwrap_or(0);
        kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, high_ptr);
        if new_low == u32::MAX && kernel32::last_error() != 0 {
            // Wine: dlls/shcore/main.c filestream_Seek returns HRESULT_FROM_WIN32(GetLastError()).
            return hresult_from_win32(kernel32::last_error());
        }
        if plibNewPosition != 0 {
            let pos = (u64::from(new_high) << 32) | u64::from(new_low);
            if !crate::guest::write_user(&mut ctx.memory, plibNewPosition, &pos.to_le_bytes()) {
                crate::guest::bad_pointer("FileStream::Seek", plibNewPosition);
                return STG_E_INVALIDPOINTER;
            }
        }
        S_OK
    }

    // Wine: dlls/shcore/main.c filestream_SetSize
    #[win32_derive::dllexport]
    pub fn SetSize(ctx: &mut Context, this: u32, libNewSize: u64) -> u32 {
        let Some((handle, mode)) = with_streams(|m| m.get(&this).map(|s| (s.handle, s.mode)))
        else {
            return E_INVALIDARG;
        };
        let high_ptr = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, 4)
            .unwrap_or(0);
        if high_ptr == 0 {
            return E_OUTOFMEMORY;
        }
        // Save current 64-bit position.
        let _ = crate::guest::write_user(&mut ctx.memory, high_ptr, &0i32.to_le_bytes());
        kernel32::set_last_error(0);
        let cur_lo = kernel32::SetFilePointer(
            ctx,
            handle,
            0,
            crate::Ptr::new(high_ptr),
            Ok(kernel32::MoveMethod::FILE_CURRENT),
        );
        let cur_hi = read_u32(&ctx.memory, high_ptr).unwrap_or(0) as i32;
        if cur_lo == u32::MAX && kernel32::last_error() != 0 {
            kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, high_ptr);
            return E_FAIL;
        }

        // Seek to 64-bit libNewSize.
        let new_lo = libNewSize as i32;
        let new_hi = (libNewSize >> 32) as i32;
        let _ = crate::guest::write_user(&mut ctx.memory, high_ptr, &new_hi.to_le_bytes());
        kernel32::set_last_error(0);
        let set_lo = kernel32::SetFilePointer(
            ctx,
            handle,
            new_lo,
            crate::Ptr::new(high_ptr),
            Ok(kernel32::MoveMethod::FILE_BEGIN),
        );
        if set_lo == u32::MAX && kernel32::last_error() != 0 {
            kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, high_ptr);
            return E_FAIL;
        }

        // Wine: dlls/shcore/main.c filestream_SetSize only calls SetEndOfFile and restores the
        // original position when mode != STGM_READ; STGM_READ returns S_OK.
        let mut hr = S_OK;
        if mode != STGM_READ {
            if !kernel32::SetEndOfFile(ctx, handle) {
                hr = E_FAIL;
            } else {
                let _ = crate::guest::write_user(&mut ctx.memory, high_ptr, &cur_hi.to_le_bytes());
                kernel32::set_last_error(0);
                let restore_lo = kernel32::SetFilePointer(
                    ctx,
                    handle,
                    cur_lo as i32,
                    crate::Ptr::new(high_ptr),
                    Ok(kernel32::MoveMethod::FILE_BEGIN),
                );
                if restore_lo == u32::MAX && kernel32::last_error() != 0 {
                    hr = E_FAIL;
                }
            }
        }
        kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, high_ptr);
        hr
    }

    // Wine: dlls/shcore/main.c filestream_CopyTo
    #[win32_derive::dllexport]
    pub fn CopyTo(
        ctx: &mut Context,
        this: u32,
        pstm: u32,
        cb: u64,
        pcbRead: u32,
        pcbWritten: u32,
    ) -> u32 {
        if !with_streams(|m| m.contains_key(&this)) {
            return E_INVALIDARG;
        }
        if pcbRead != 0 && !crate::guest::write_user(&mut ctx.memory, pcbRead, &0u64.to_le_bytes())
        {
            crate::guest::bad_pointer("FileStream::CopyTo", pcbRead);
            return STG_E_INVALIDPOINTER;
        }
        if pcbWritten != 0
            && !crate::guest::write_user(&mut ctx.memory, pcbWritten, &0u64.to_le_bytes())
        {
            crate::guest::bad_pointer("FileStream::CopyTo", pcbWritten);
            return STG_E_INVALIDPOINTER;
        }
        // Wine: dlls/shcore/main.c filestream_CopyTo zeroes counts and returns S_OK for NULL dest.
        if pstm == 0 || cb == 0 {
            return S_OK;
        }
        const CHUNK: u32 = 1024;
        let scratch = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, CHUNK + 8)
            .unwrap_or(0);
        if scratch == 0 {
            return E_OUTOFMEMORY;
        }
        let cnt_read = scratch.wrapping_add(CHUNK);
        let cnt_written = scratch.wrapping_add(CHUNK + 4);
        let mut remaining = cb;
        let mut total_read = 0u64;
        let mut total_written = 0u64;
        let mut hr = S_OK;
        while remaining > 0 {
            let want = remaining.min(u64::from(CHUNK)) as u32;
            let _ = crate::guest::write_user(&mut ctx.memory, cnt_read, &0u32.to_le_bytes());
            let rhr = Read(ctx, this, scratch, want, cnt_read);
            let n_read = read_u32(&ctx.memory, cnt_read).unwrap_or(0);
            if rhr & 0x8000_0000 != 0 || n_read == 0 {
                hr = rhr;
                break;
            }
            total_read = total_read.saturating_add(u64::from(n_read));
            let _ = crate::guest::write_user(&mut ctx.memory, cnt_written, &0u32.to_le_bytes());
            let whr = if with_streams(|m| m.contains_key(&pstm)) {
                Write(ctx, pstm, scratch, n_read, cnt_written)
            } else {
                crate::ole32_stg::stream_write(ctx, pstm, scratch, n_read, cnt_written)
            };
            let n_written = read_u32(&ctx.memory, cnt_written).unwrap_or(0);
            total_written = total_written.saturating_add(u64::from(n_written));
            hr = whr;
            // Wine: dlls/shcore/main.c filestream_CopyTo stops on write error or short write.
            if (whr & 0x8000_0000 != 0) || n_written != want {
                break;
            }
            remaining = remaining.saturating_sub(u64::from(want));
        }
        kernel32::lock().process_heap.free(&mut ctx.memory, scratch);
        if pcbRead != 0
            && !crate::guest::write_user(&mut ctx.memory, pcbRead, &total_read.to_le_bytes())
        {
            crate::guest::bad_pointer("FileStream::CopyTo", pcbRead);
            return STG_E_INVALIDPOINTER;
        }
        if pcbWritten != 0
            && !crate::guest::write_user(&mut ctx.memory, pcbWritten, &total_written.to_le_bytes())
        {
            crate::guest::bad_pointer("FileStream::CopyTo", pcbWritten);
            return STG_E_INVALIDPOINTER;
        }
        hr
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
        let copy_into = |dst: &mut [u8], src: &[u8]| {
            for (d, &s) in dst.iter_mut().zip(src) {
                *d = s;
            }
        };
        let fi_ptr = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, 52)
            .unwrap_or(0);
        let mut fi_bytes = [0u8; 52];
        if fi_ptr != 0 {
            let _ = crate::guest::write_user(&mut ctx.memory, fi_ptr, &fi_bytes);
            if kernel32::GetFileInformationByHandle(ctx, handle, crate::Ptr::new(fi_ptr)) {
                if let Some(src) = crate::guest::bytes(&ctx.memory, fi_ptr, 52) {
                    copy_into(&mut fi_bytes, src);
                }
            }
            kernel32::lock().process_heap.free(&mut ctx.memory, fi_ptr);
        }

        // STATSTG is 72 bytes on i386:
        //   0: pwcsName, 4: type (0 in Wine), 8: cbSize, 16: mtime, 24: ctime, 32: atime,
        //   40: grfMode, 44: grfLocksSupported, 48: clsid (IID_IStream in Wine),
        //   64: grfStateBits, 68: reserved.
        let mut stat = [0u8; 72];
        if grfStatFlag & 1 == 0 {
            let w: Vec<u8> = path
                .encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect();
            let p = crate::ole32::CoTaskMemAlloc(ctx, w.len() as u32);
            if p != 0 {
                let _ = crate::guest::write_user(&mut ctx.memory, p, &w);
                if let Some(dst) = stat.get_mut(0..4) {
                    copy_into(dst, &p.to_le_bytes());
                }
            }
        }
        // BY_HANDLE_FILE_INFORMATION: ctime @ 4..12, atime @ 12..20, mtime @ 20..28,
        // nFileSizeHigh @ 32..36, nFileSizeLow @ 36..40.
        let size_hi = fi_bytes
            .get(32..36)
            .and_then(|s| <[u8; 4]>::try_from(s).ok())
            .map_or(0, u32::from_le_bytes);
        let size_lo = fi_bytes
            .get(36..40)
            .and_then(|s| <[u8; 4]>::try_from(s).ok())
            .map_or(0, u32::from_le_bytes);
        let size = (u64::from(size_hi) << 32) | u64::from(size_lo);
        if let Some(dst) = stat.get_mut(8..16) {
            copy_into(dst, &size.to_le_bytes());
        }
        if let (Some(dst), Some(src)) = (stat.get_mut(16..24), fi_bytes.get(20..28)) {
            copy_into(dst, src);
        }
        if let (Some(dst), Some(src)) = (stat.get_mut(24..32), fi_bytes.get(4..12)) {
            copy_into(dst, src);
        }
        if let (Some(dst), Some(src)) = (stat.get_mut(32..40), fi_bytes.get(12..20)) {
            copy_into(dst, src);
        }
        if let Some(dst) = stat.get_mut(40..44) {
            copy_into(dst, &mode.to_le_bytes());
        }
        if let Some(dst) = stat.get_mut(48..64) {
            copy_into(dst, &IID_ISTREAM);
        }
        if !crate::guest::write_user(&mut ctx.memory, pstatstg, &stat) {
            crate::guest::bad_pointer("FileStream::Stat", pstatstg);
            return STG_E_INVALIDPOINTER;
        }
        S_OK
    }

    // Wine: dlls/shcore/main.c shstream_Clone
    #[win32_derive::dllexport]
    pub fn Clone(ctx: &mut Context, _this: u32, ppstm: u32) -> u32 {
        if ppstm != 0 && !crate::guest::write_user(&mut ctx.memory, ppstm, &0u32.to_le_bytes()) {
            crate::guest::bad_pointer("FileStream::Clone", ppstm);
            return E_POINTER;
        }
        E_NOTIMPL
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn create_file_stream(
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
    if !crate::guest::write_user(&mut ctx.memory, ret, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("SHCreateStreamOnFile", ret);
        return E_POINTER;
    }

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

    // Check our COM vtable opt-in before opening/truncating any file on disk so an unopted
    // layout never destroys an existing file with STGM_CREATE.
    let mut vt = VTABLE.load(Ordering::Relaxed);
    // A 64-bit program's table is kept by the slot's address: the static's, not the copy's.
    let slot = if ctx.cpu.long_mode() {
        VTABLE.as_ptr()
    } else {
        std::ptr::addr_of_mut!(vt)
    };
    if !com::can_make(DLL, vt, FileStream::EXPORTS) {
        // SAFETY: a static (which a 64-bit program's table leaves alone) or a local of this call.
        if let Err(hr) = unsafe { com::try_new_object_at(ctx, DLL, slot, FileStream::EXPORTS) } {
            return hr;
        }
        return com::REGDB_E_CLASSNOTREG;
    }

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

    // SAFETY: as above.
    let obj = match unsafe { com::try_new_object_at(ctx, DLL, slot, FileStream::EXPORTS) } {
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
    if !crate::guest::write_user(&mut ctx.memory, ret, &obj.to_le_bytes()) {
        FileStream::Release(ctx, obj);
        crate::guest::bad_pointer("SHCreateStreamOnFile", ret);
        return E_POINTER;
    }
    S_OK
}
