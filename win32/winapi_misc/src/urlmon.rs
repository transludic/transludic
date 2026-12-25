// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// CopyStgMedium follows Wine (found by the provenance review, issue 628 follow-up); the rest is
// this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/urlmon/urlmon_main.c:
//   Copyright (c) 2000 Patrik Stridvall
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! URL Moniker (urlmon.dll): the exports catalog titles import. There is no network: a download
//! fails as Wine's does on a machine without one, through the faked registry.
//! - Supreme Commander's BugSplat.dll: URLDownloadToFileA (it uploads and fetches crash reports).
//! - Machinarium: CopyStgMedium (a real copy, as Wine's).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::kernel32;

const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_POINTER: u32 = 0x8000_4003;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_OUTOFMEMORY: u32 = 0x8007_000E;
/// INET_E_DOWNLOAD_FAILURE.
const INET_E_DOWNLOAD_FAILURE: u32 = 0x800C_0008;

const TYMED_NULL: u32 = 0;
const TYMED_HGLOBAL: u32 = 1;
const TYMED_FILE: u32 = 2;
const TYMED_ISTREAM: u32 = 4;
const TYMED_ISTORAGE: u32 = 8;

/// HRESULT URLDownloadToFileA(pCaller, szURL, szFileName, dwReserved, lpfnCB).
// Wine: dlls/urlmon/download.c URLDownloadToFileA -> URLDownloadToFileW: CreateURLMoniker's
// E_INVALIDARG for a NULL URL (umon.c CreateURLMonikerEx), else the binding's result. Without
// a network, Wine's http protocol fails the request (http.c: a WinINet error other than the
// certificate and redirect ones is INET_E_DOWNLOAD_FAILURE), which the binding returns and
// reports to lpfnCB's OnStopBinding.
// Differs: no URL is fetched (not even file: URLs, which Wine copies), and lpfnCB is not
// called (Wine calls OnStartBinding/OnStopBinding); reported through the faked registry.
#[win32_derive::dllexport]
pub fn URLDownloadToFileA(
    ctx: &mut Context,
    pCaller: u32,
    szURL: u32,
    szFileName: u32,
    dwReserved: u32,
    lpfnCB: u32,
) -> u32 {
    let _ = (pCaller, dwReserved);
    if szURL == 0 {
        return E_INVALIDARG;
    }
    let url = ctx.memory.read_str(szURL).to_string();
    let file = if szFileName == 0 {
        String::new()
    } else {
        ctx.memory.read_str(szFileName).to_string()
    };
    log::warn!("URLDownloadToFileA({url:?} -> {file:?}, callback {lpfnCB:#x}): no network");
    crate::faked::faked!(
        "urlmon",
        "URLDownloadToFileA: no network, INET_E_DOWNLOAD_FAILURE (Wine's answer offline); the \
         callback isn't called"
    );
    INET_E_DOWNLOAD_FAILURE
}

/// AddRef on a guest COM object (its vtable's slot 1, stdcall).
fn add_ref(ctx: &mut Context, obj: u32) {
    let vtbl = ctx.memory.read::<u32>(obj);
    let f = ctx.memory.read::<u32>(vtbl.wrapping_add(4));
    let f = ctx.indirect32(f);
    ctx.call_guest(f, &[obj]);
}

// provenance: wine-port dlls/urlmon/urlmon_main.c CopyStgMedium (lines 584-636) (LGPL-2.1-or-later)
/// HRESULT CopyStgMedium(src, dst): STGMEDIUM { tymed, union (hGlobal, lpszFileName, pstm,
/// pstg, ...), pUnkForRelease }.
// Wine: dlls/urlmon/urlmon_main.c CopyStgMedium: E_POINTER for a NULL argument; *dst = *src;
// then by tymed: FILE copies the name (CoTaskMemAlloc; here the process heap, which CoTaskMem
// is in winapi) unless pUnkForRelease is set; ISTREAM/ISTORAGE AddRef the object; HGLOBAL copies
// the block (GlobalAlloc(GMEM_FIXED, GlobalSize)); other tymeds are copied as is (Wine's FIXME,
// reported here); pUnkForRelease is AddRef'd.
#[win32_derive::dllexport]
pub fn CopyStgMedium(ctx: &mut Context, src: u32, dst: u32) -> u32 {
    if src == 0 || dst == 0 {
        return E_POINTER;
    }
    let Some(medium) = crate::guest::bytes(&ctx.memory, src, 12).map(<[u8]>::to_vec) else {
        return E_POINTER;
    };
    if !crate::guest::write_bytes(&mut ctx.memory, dst, &medium) {
        return E_POINTER;
    }
    let tymed = ctx.memory.read::<u32>(src);
    let data = ctx.memory.read::<u32>(src.wrapping_add(4));
    let unk = ctx.memory.read::<u32>(src.wrapping_add(8));
    match tymed {
        TYMED_NULL => {}
        TYMED_FILE => {
            if data != 0 && unk == 0 {
                let units = ctx.memory.read_wstr(data).len() as u32;
                let size = units.wrapping_add(1).wrapping_mul(2);
                // Issue 1120: a heap that can't give the copy is E_OUTOFMEMORY, not a panic.
                let Some(copy) = kernel32::lock()
                    .process_heap
                    .try_alloc(&mut ctx.memory, size)
                else {
                    return E_OUTOFMEMORY;
                };
                let Some(name) =
                    crate::guest::bytes(&ctx.memory, data, size as usize).map(<[u8]>::to_vec)
                else {
                    kernel32::lock().process_heap.free(&mut ctx.memory, copy);
                    return E_POINTER;
                };
                crate::guest::write_bytes(&mut ctx.memory, copy, &name);
                ctx.memory.write::<u32>(dst.wrapping_add(4), copy);
            }
        }
        TYMED_ISTREAM | TYMED_ISTORAGE => {
            if data != 0 {
                add_ref(ctx, data);
            }
        }
        TYMED_HGLOBAL => {
            if data != 0 {
                let size = kernel32::GlobalSize(ctx, data);
                let Some(copy) = kernel32::lock()
                    .process_heap
                    .try_alloc(&mut ctx.memory, size)
                else {
                    return E_OUTOFMEMORY;
                };
                // A moveable HGLOBAL's memory is GlobalLock's (Wine: GlobalLock, memcpy).
                let from = kernel32::GlobalLock(ctx, data);
                let block =
                    crate::guest::bytes(&ctx.memory, from, size as usize).map(<[u8]>::to_vec);
                kernel32::GlobalUnlock(ctx, data);
                let Some(block) = block else {
                    return E_POINTER;
                };
                crate::guest::write_bytes(&mut ctx.memory, copy, &block);
                ctx.memory.write::<u32>(dst.wrapping_add(4), copy);
            }
        }
        _ => {
            log::warn!("CopyStgMedium: tymed {tymed:#x} copied as is");
            crate::faked::faked!(
                "urlmon",
                "CopyStgMedium: a tymed other than NULL/HGLOBAL/FILE/ISTREAM/ISTORAGE is copied \
                 as is (Wine's FIXME)"
            );
        }
    }
    if unk != 0 {
        add_ref(ctx, unk);
    }
    S_OK
}

/// CreateAsyncBindCtx: validates required arguments (`pBSCb`, `ppBC`), zeros `*ppBC`, and returns
/// `E_NOTIMPL` (asynchronous bind contexts are not implemented).
// provenance: wine-informed dlls/urlmon/bindctx.c CreateAsyncBindCtx
// Wine: dlls/urlmon/bindctx.c CreateAsyncBindCtx (!pbind || !callback -> E_INVALIDARG)
#[win32_derive::dllexport]
pub fn CreateAsyncBindCtx(
    ctx: &mut Context,
    reserved: u32,
    pBSCb: u32,
    pEFetc: u32,
    ppBC: u32,
) -> u32 {
    let _ = (reserved, pEFetc);
    if ppBC == 0 || pBSCb == 0 {
        return E_INVALIDARG;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, ppBC, &0u32.to_le_bytes());
    crate::faked::faked!(
        "urlmon",
        "CreateAsyncBindCtx: E_NOTIMPL (async bind contexts not implemented)"
    );
    E_NOTIMPL
}

/// CreateURLMoniker: validates `szURL` and `ppmk`, zeros `*ppmk`, and returns `E_NOTIMPL`
/// (URL monikers are not implemented).
// provenance: wine-informed dlls/urlmon/umon.c CreateURLMoniker
// Wine: dlls/urlmon/umon.c CreateURLMoniker -> CreateURLMonikerEx (!ppmk || !szURL -> E_INVALIDARG)
#[win32_derive::dllexport]
pub fn CreateURLMoniker(ctx: &mut Context, pMkCtx: u32, szURL: u32, ppmk: u32) -> u32 {
    let _ = pMkCtx;
    if ppmk == 0 {
        return E_INVALIDARG;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, ppmk, &0u32.to_le_bytes());
    if szURL == 0 {
        return E_INVALIDARG;
    }
    crate::faked::faked!(
        "urlmon",
        "CreateURLMoniker: E_NOTIMPL (URL monikers not implemented)"
    );
    E_NOTIMPL
}

/// IsAsyncMoniker: `E_INVALIDARG` for NULL moniker, else `S_FALSE` (no async moniker support).
// provenance: wine-informed dlls/urlmon/umon.c IsAsyncMoniker
// Wine: dlls/urlmon/umon.c IsAsyncMoniker (!pmk -> E_INVALIDARG; else QI IID_IAsyncMoniker -> S_OK/S_FALSE)
#[win32_derive::dllexport]
pub fn IsAsyncMoniker(_ctx: &mut Context, pmk: u32) -> u32 {
    if pmk == 0 {
        return E_INVALIDARG;
    }
    crate::faked::faked!(
        "urlmon",
        "IsAsyncMoniker: S_FALSE without QueryInterface(IID_IAsyncMoniker)"
    );
    S_FALSE
}

/// RegisterBindStatusCallback: validates `pBC` and `pBSCb`, zeros `*ppBSCBPrev` if provided, and
/// returns `E_NOTIMPL`.
// provenance: wine-informed dlls/urlmon/bindctx.c RegisterBindStatusCallback
// Wine: dlls/urlmon/bindctx.c RegisterBindStatusCallback (!pbc || !pbsc -> E_INVALIDARG)
#[win32_derive::dllexport]
pub fn RegisterBindStatusCallback(
    ctx: &mut Context,
    pBC: u32,
    pBSCb: u32,
    ppBSCBPrev: u32,
    dwReserved: u32,
) -> u32 {
    let _ = dwReserved;
    if pBC == 0 || pBSCb == 0 {
        return E_INVALIDARG;
    }
    if ppBSCBPrev != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, ppBSCBPrev, &0u32.to_le_bytes());
    }
    crate::faked::faked!(
        "urlmon",
        "RegisterBindStatusCallback: E_NOTIMPL (bind status callbacks not implemented)"
    );
    E_NOTIMPL
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::in_own_process;

    fn setup() -> Context {
        let mut ctx = crate::test_util::context();
        kernel32::init_state(0, 0..0);
        kernel32::lock().process_heap = crate::Heap::new(0x9000, 0x6000);
        ctx
    }

    fn medium(ctx: &mut Context, at: u32, tymed: u32, data: u32) {
        let mut b = Vec::new();
        for v in [tymed, data, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        assert!(crate::guest::write_bytes(&mut ctx.memory, at, &b));
    }

    /// Wine's CopyStgMedium (urlmon_main.c; checks after dlls/urlmon/tests/misc.c
    /// test_CopyStgMedium): NULL arguments are E_POINTER; TYMED_NULL copies the struct; a
    /// TYMED_HGLOBAL block and a TYMED_FILE name are duplicated, not shared; a NULL hGlobal or
    /// file name stays NULL.
    #[test]
    fn copy_stg_medium() {
        in_own_process(concat!(module_path!(), "::copy_stg_medium"), || {
            let mut ctx = setup();
            assert_eq!(CopyStgMedium(&mut ctx, 0, 0x1100), E_POINTER);
            assert_eq!(CopyStgMedium(&mut ctx, 0x1000, 0), E_POINTER);

            medium(&mut ctx, 0x1000, TYMED_NULL, 0);
            medium(&mut ctx, 0x1100, 7, 7);
            assert_eq!(CopyStgMedium(&mut ctx, 0x1000, 0x1100), S_OK);
            assert_eq!(ctx.memory.read::<u32>(0x1100), TYMED_NULL);
            assert_eq!(ctx.memory.read::<u32>(0x1104), 0);

            let h = kernel32::lock().process_heap.alloc(&mut ctx.memory, 6);
            assert!(crate::guest::write_bytes(&mut ctx.memory, h, b"hello\0"));
            medium(&mut ctx, 0x1000, TYMED_HGLOBAL, h);
            assert_eq!(CopyStgMedium(&mut ctx, 0x1000, 0x1100), S_OK);
            let copy = ctx.memory.read::<u32>(0x1104);
            assert!(copy != 0 && copy != h, "a new block");
            assert_eq!(ctx.memory.read_str(copy), "hello");

            // misc.c: TYMED_NULL keeps the union as is; TYMED_ISTREAM with no stream is S_OK.
            medium(&mut ctx, 0x1000, TYMED_NULL, 0x1234);
            assert_eq!(CopyStgMedium(&mut ctx, 0x1000, 0x1100), S_OK);
            assert_eq!(ctx.memory.read::<u32>(0x1104), 0x1234);
            medium(&mut ctx, 0x1000, TYMED_ISTREAM, 0);
            assert_eq!(CopyStgMedium(&mut ctx, 0x1000, 0x1100), S_OK);
            assert_eq!(ctx.memory.read::<u32>(0x1100), TYMED_ISTREAM);
            assert_eq!(ctx.memory.read::<u32>(0x1104), 0);

            medium(&mut ctx, 0x1000, TYMED_HGLOBAL, 0);
            assert_eq!(CopyStgMedium(&mut ctx, 0x1000, 0x1100), S_OK);
            assert_eq!(ctx.memory.read::<u32>(0x1104), 0);

            let name: Vec<u8> = "a.txt\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            assert!(crate::guest::write_bytes(&mut ctx.memory, 0x2000, &name));
            medium(&mut ctx, 0x1000, TYMED_FILE, 0x2000);
            assert_eq!(CopyStgMedium(&mut ctx, 0x1000, 0x1100), S_OK);
            let copy = ctx.memory.read::<u32>(0x1104);
            assert!(copy != 0 && copy != 0x2000, "a new name");
            assert_eq!(ctx.memory.read_wstr(copy).to_string_lossy(), "a.txt");
        });
    }

    /// No network: an http URL fails with Wine's offline INET_E_DOWNLOAD_FAILURE, and a NULL
    /// URL is CreateURLMoniker's E_INVALIDARG; nothing is written.
    #[test]
    fn download_offline() {
        let mut ctx = crate::test_util::context();
        assert_eq!(
            URLDownloadToFileA(&mut ctx, 0, 0, 0x1000, 0, 0),
            E_INVALIDARG
        );
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            0x1000,
            b"http://www.bugsplatsoftware.com/x\0"
        ));
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            0x1100,
            b"C:\\out.txt\0"
        ));
        assert_eq!(
            URLDownloadToFileA(&mut ctx, 0, 0x1000, 0x1100, 0, 0),
            INET_E_DOWNLOAD_FAILURE
        );
    }

    #[test]
    fn bind_ctx_and_moniker_helpers() {
        let mut ctx = crate::test_util::context();
        let out = 0x2000;

        assert_eq!(CreateAsyncBindCtx(&mut ctx, 0, 0, 0, out), E_INVALIDARG);
        assert_eq!(CreateAsyncBindCtx(&mut ctx, 0, 0x1000, 0, 0), E_INVALIDARG);
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(CreateAsyncBindCtx(&mut ctx, 0, 0x1000, 0, out), E_NOTIMPL);
        assert_eq!(ctx.memory.read::<u32>(out), 0);

        assert_eq!(CreateURLMoniker(&mut ctx, 0, 0x1000, 0), E_INVALIDARG);
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(CreateURLMoniker(&mut ctx, 0, 0, out), E_INVALIDARG);
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(CreateURLMoniker(&mut ctx, 0, 0x1000, out), E_NOTIMPL);
        assert_eq!(ctx.memory.read::<u32>(out), 0);

        assert_eq!(IsAsyncMoniker(&mut ctx, 0), E_INVALIDARG);
        assert_eq!(IsAsyncMoniker(&mut ctx, 0x1000), S_FALSE);

        assert_eq!(
            RegisterBindStatusCallback(&mut ctx, 0, 0x1000, out, 0),
            E_INVALIDARG
        );
        assert_eq!(
            RegisterBindStatusCallback(&mut ctx, 0x1000, 0, out, 0),
            E_INVALIDARG
        );
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(
            RegisterBindStatusCallback(&mut ctx, 0x1000, 0x1100, out, 0),
            E_NOTIMPL
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);
    }
}
