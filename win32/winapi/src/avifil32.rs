//! avifil32.dll: the AVI file API. The catalog's importers use it to record video (open a file
//! with OF_CREATE, compress, write) or play cutscene files their demos don't ship. winapi has no
//! RIFF AVI reader or writer (deusex-web BACKLOG: build one when a title plays an .avi): opening
//! a file that is missing fails as Wine's does; opening one that exists, or creating one, is
//! refused with AVIERR_UNSUPPORTED through faked!. No AVI object is ever handed out, so every
//! function taking one sees NULL (Wine's argument checks) or a pointer that isn't winapi's.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

const AVIERR_OK: u32 = 0;
const AVIERR_UNSUPPORTED: u32 = 0x8004_4065;
const AVIERR_BADPARAM: u32 = 0x8004_406a;
const AVIERR_BADSIZE: u32 = 0x8004_406b;
const AVIERR_BADHANDLE: u32 = 0x8004_406c;
const AVIERR_FILEOPEN: u32 = 0x8004_406f;
const OF_WRITE: u32 = 0x0001;
const OF_READWRITE: u32 = 0x0002;
const OF_CREATE: u32 = 0x1000;
const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
/// sizeof(AVIFILEINFOA): eleven DWORDs and szFileType[64].
const SIZEOF_AVIFILEINFOA: u32 = 108;
/// sizeof(AVISTREAMINFOA): through szName[64].
const SIZEOF_AVISTREAMINFOA: u32 = 140;

/// A non-NULL AVI object pointer: winapi never hands one out, so it isn't one of ours (a
/// program's own IAVIFile/IAVIStream implementation, or a stale value). Wine would call its
/// methods; this refuses, reported.
fn foreign(what: &str) {
    crate::faked::faked!(
        "avifil32",
        "an AVI object winapi didn't create (it creates none: no AVI reader or writer) was refused"
    );
    log::warn!("avifil32 {what}: not an object of winapi's, refused");
}

/// AVIFileInit: initializes COM for the thread, as Wine's (OleInitialize; winapi's ole32 has
/// its COM half, CoInitialize).
// Wine: dlls/avifil32/api.c AVIFileInit (OleInitialize(NULL))
#[win32_derive::dllexport]
pub fn AVIFileInit(ctx: &mut Context) {
    crate::ole32::CoInitialize(ctx, 0);
}

/// AVIFileExit: nothing, as Wine's.
// Wine: dlls/avifil32/api.c AVIFileExit (FIXME stub: OleUninitialize not called)
#[win32_derive::dllexport]
pub fn AVIFileExit(_ctx: &mut Context) {
    crate::faked::faked!(
        "avifil32",
        "AVIFileExit: COM left initialized (Wine FIXME: dlls/avifil32/api.c AVIFileExit)"
    );
}

/// AVIFileOpen's answer once the name is read: the file's attributes (INVALID_FILE_ATTRIBUTES
/// when missing) and the mode decide it.
// Wine: dlls/avifil32/api.c AVIFileOpenW (*ppfile = NULL; OF_CREATE implies OF_WRITE) and
// avifile.c IPersistFile_fnLoad (mmioOpenW failing, a missing file without OF_CREATE:
// AVIERR_FILEOPEN)
fn open(ctx: &mut Context, ppfile: u32, attributes: u32, uMode: u32, name: &str) -> u32 {
    ctx.memory.write::<u32>(ppfile, 0);
    // mmioOpen of a missing file fails unless OF_CREATE asks for it, writing or not.
    if uMode & OF_CREATE == 0 && attributes == INVALID_FILE_ATTRIBUTES {
        return AVIERR_FILEOPEN;
    }
    crate::faked::faked!(
        "avifil32",
        "AVIFileOpen of an existing file or with OF_CREATE/OF_WRITE refused (AVIERR_UNSUPPORTED): no RIFF AVI reader or writer; Wine opens it"
    );
    log::warn!("AVIFileOpen({name}, {uMode:#x}): no AVI reader or writer, refused");
    AVIERR_UNSUPPORTED
}

/// AVIFileOpenA: see the module: a missing file AVIERR_FILEOPEN, else AVIERR_UNSUPPORTED.
// Wine: dlls/avifil32/api.c AVIFileOpenA (ppfile or szFile NULL: AVIERR_BADPARAM; then
// AVIFileOpenW)
#[win32_derive::dllexport]
pub fn AVIFileOpenA(
    ctx: &mut Context,
    ppfile: u32,
    szFile: u32,
    uMode: u32,
    lpHandler: u32,
) -> u32 {
    let _ = lpHandler; // (Any handler: none can read or write here.)
    if ppfile == 0 || szFile == 0 {
        return AVIERR_BADPARAM;
    }
    let attributes = crate::kernel32::GetFileAttributesA(ctx, crate::Ptr::new(szFile));
    let name = ctx.memory.read_str(szFile);
    open(ctx, ppfile, attributes, uMode, &name)
}

/// AVIFileOpenW: AVIFileOpenA for a UTF-16 name.
// Wine: dlls/avifil32/api.c AVIFileOpenW (ppfile or szFile NULL: AVIERR_BADPARAM)
#[win32_derive::dllexport]
pub fn AVIFileOpenW(
    ctx: &mut Context,
    ppfile: u32,
    szFile: u32,
    uMode: u32,
    lpHandler: u32,
) -> u32 {
    let _ = lpHandler;
    if ppfile == 0 || szFile == 0 {
        return AVIERR_BADPARAM;
    }
    let attributes = crate::kernel32::GetFileAttributesW(ctx, crate::Ptr::new(szFile));
    let name = ctx.memory.read_wstr(szFile).to_string_lossy();
    open(ctx, ppfile, attributes, uMode, &name)
}

/// AVIFileRelease: 0 for NULL (Wine's "bad handle"), and for any other pointer (not ours).
// Wine: dlls/avifil32/api.c AVIFileRelease (NULL: ERR, 0; else IAVIFile_Release)
#[win32_derive::dllexport]
pub fn AVIFileRelease(_ctx: &mut Context, pfile: u32) -> u32 {
    if pfile != 0 {
        foreign("AVIFileRelease");
    }
    0
}

/// AVIStreamRelease: as AVIFileRelease.
// Wine: dlls/avifil32/api.c AVIStreamRelease (NULL: ERR, 0; else IAVIStream_Release)
#[win32_derive::dllexport]
pub fn AVIStreamRelease(_ctx: &mut Context, pstream: u32) -> u32 {
    if pstream != 0 {
        foreign("AVIStreamRelease");
    }
    0
}

/// AVIERR_BADHANDLE for an object pointer: NULL (Wine's check) or not winapi's (refused).
fn bad_handle(handle: u32, what: &str) -> u32 {
    if handle != 0 {
        foreign(what);
    }
    AVIERR_BADHANDLE
}

// Wine: dlls/avifil32/api.c AVIFileCreateStreamA (pfile NULL: AVIERR_BADHANDLE; else
// IAVIFile_CreateStream)
#[win32_derive::dllexport]
pub fn AVIFileCreateStreamA(_ctx: &mut Context, pfile: u32, ppavi: u32, psi: u32) -> u32 {
    let _ = (ppavi, psi);
    bad_handle(pfile, "AVIFileCreateStreamA")
}

// Wine: dlls/avifil32/api.c AVIFileCreateStreamW (as AVIFileCreateStreamA)
#[win32_derive::dllexport]
pub fn AVIFileCreateStreamW(_ctx: &mut Context, pfile: u32, ppavi: u32, psi: u32) -> u32 {
    let _ = (ppavi, psi);
    bad_handle(pfile, "AVIFileCreateStreamW")
}

// Wine: dlls/avifil32/api.c AVIFileGetStream (pfile NULL: AVIERR_BADHANDLE)
#[win32_derive::dllexport]
pub fn AVIFileGetStream(
    _ctx: &mut Context,
    pfile: u32,
    ppavi: u32,
    fccType: u32,
    lParam: u32,
) -> u32 {
    let _ = (ppavi, fccType, lParam);
    bad_handle(pfile, "AVIFileGetStream")
}

// Wine: dlls/avifil32/api.c AVIFileInfoA (pfile NULL: AVIERR_BADHANDLE; size below
// sizeof(AVIFILEINFOA): AVIERR_BADSIZE; then IAVIFile_Info)
#[win32_derive::dllexport]
pub fn AVIFileInfoA(_ctx: &mut Context, pfile: u32, pfi: u32, lSize: u32) -> u32 {
    let _ = pfi;
    if pfile == 0 {
        return AVIERR_BADHANDLE;
    }
    if lSize < SIZEOF_AVIFILEINFOA {
        return AVIERR_BADSIZE;
    }
    bad_handle(pfile, "AVIFileInfoA")
}

// Wine: dlls/avifil32/api.c AVIStreamInfoA (pstream NULL: AVIERR_BADHANDLE; size below
// sizeof(AVISTREAMINFOA): AVIERR_BADSIZE; then IAVIStream_Info)
#[win32_derive::dllexport]
pub fn AVIStreamInfoA(_ctx: &mut Context, pstream: u32, psi: u32, lSize: u32) -> u32 {
    let _ = psi;
    if pstream == 0 {
        return AVIERR_BADHANDLE;
    }
    if lSize < SIZEOF_AVISTREAMINFOA {
        return AVIERR_BADSIZE;
    }
    bad_handle(pstream, "AVIStreamInfoA")
}

// Wine: dlls/avifil32/api.c AVIStreamRead (pstream NULL: AVIERR_BADHANDLE)
#[win32_derive::dllexport]
pub fn AVIStreamRead(
    _ctx: &mut Context,
    pstream: u32,
    lStart: u32,
    lSamples: u32,
    lpBuffer: u32,
    cbBuffer: u32,
    plBytes: u32,
    plSamples: u32,
) -> u32 {
    let _ = (lStart, lSamples, lpBuffer, cbBuffer, plBytes, plSamples);
    bad_handle(pstream, "AVIStreamRead")
}

// Wine: dlls/avifil32/api.c AVIStreamReadFormat (pstream NULL: AVIERR_BADHANDLE)
#[win32_derive::dllexport]
pub fn AVIStreamReadFormat(
    _ctx: &mut Context,
    pstream: u32,
    lPos: u32,
    lpFormat: u32,
    lpcbFormat: u32,
) -> u32 {
    let _ = (lPos, lpFormat, lpcbFormat);
    bad_handle(pstream, "AVIStreamReadFormat")
}

// Wine: dlls/avifil32/api.c AVIStreamSetFormat (pstream NULL: AVIERR_BADHANDLE)
#[win32_derive::dllexport]
pub fn AVIStreamSetFormat(
    _ctx: &mut Context,
    pstream: u32,
    lPos: u32,
    lpFormat: u32,
    cbFormat: u32,
) -> u32 {
    let _ = (lPos, lpFormat, cbFormat);
    bad_handle(pstream, "AVIStreamSetFormat")
}

// Wine: dlls/avifil32/api.c AVIStreamWrite (pstream NULL: AVIERR_BADHANDLE)
#[win32_derive::dllexport]
pub fn AVIStreamWrite(
    _ctx: &mut Context,
    pstream: u32,
    lStart: u32,
    lSamples: u32,
    lpBuffer: u32,
    cbBuffer: u32,
    dwFlags: u32,
    plSampWritten: u32,
    plBytesWritten: u32,
) -> u32 {
    let _ = (
        lStart,
        lSamples,
        lpBuffer,
        cbBuffer,
        dwFlags,
        plSampWritten,
        plBytesWritten,
    );
    bad_handle(pstream, "AVIStreamWrite")
}

/// AVIMakeCompressedStream: *ppsCompressed = NULL; no source stream can be ours.
// Wine: dlls/avifil32/api.c AVIMakeCompressedStream (ppsCompressed NULL: AVIERR_BADPARAM;
// psSource NULL: AVIERR_BADHANDLE; *ppsCompressed = NULL; then the compressor's IAVIStream)
#[win32_derive::dllexport]
pub fn AVIMakeCompressedStream(
    ctx: &mut Context,
    ppsCompressed: u32,
    psSource: u32,
    lpOptions: u32,
    pclsidHandler: u32,
) -> u32 {
    let _ = (lpOptions, pclsidHandler);
    if ppsCompressed == 0 {
        return AVIERR_BADPARAM;
    }
    if psSource == 0 {
        return AVIERR_BADHANDLE;
    }
    ctx.memory.write::<u32>(ppsCompressed, 0);
    bad_handle(psSource, "AVIMakeCompressedStream")
}

/// AVISaveOptions: the compression-options dialog, which winapi doesn't have: answered as the
/// user cancelling it (FALSE, the options unchanged).
// Wine: dlls/avifil32/api.c AVISaveOptions (nStreams <= 0, ppavi or ppOptions NULL:
// AVIERR_BADPARAM; else DialogBoxW(IDD_SAVEOPTIONS): FALSE on cancel, the options restored)
#[win32_derive::dllexport]
pub fn AVISaveOptions(
    _ctx: &mut Context,
    hwnd: u32,
    uiFlags: u32,
    nStreams: i32,
    ppavi: u32,
    plpOptions: u32,
) -> u32 {
    let _ = (hwnd, uiFlags);
    if nStreams <= 0 || ppavi == 0 || plpOptions == 0 {
        return AVIERR_BADPARAM;
    }
    crate::faked::faked!(
        "avifil32",
        "AVISaveOptions: no compression-options dialog, answered as cancelled (FALSE); Wine shows the dialog"
    );
    0 // FALSE
}

/// AVIStreamGetFrameOpen: NULL (no stream is ours; Wine faults on NULL).
// Wine: dlls/avifil32/api.c AVIStreamGetFrameOpen (IAVIStream_QueryInterface(pstream), else
// AVIFILE_CreateGetFrame; NULL if SetFormat fails)
#[win32_derive::dllexport]
pub fn AVIStreamGetFrameOpen(_ctx: &mut Context, pstream: u32, lpbiWanted: u32) -> u32 {
    let _ = lpbiWanted;
    if pstream != 0 {
        foreign("AVIStreamGetFrameOpen");
    }
    0
}

/// AVIStreamGetFrame: NULL.
// Wine: dlls/avifil32/api.c AVIStreamGetFrame (pg NULL: NULL; else IGetFrame_GetFrame)
#[win32_derive::dllexport]
pub fn AVIStreamGetFrame(_ctx: &mut Context, pg: u32, lPos: u32) -> u32 {
    let _ = lPos;
    if pg != 0 {
        foreign("AVIStreamGetFrame");
    }
    0
}

/// AVIStreamGetFrameClose: 0.
// Wine: dlls/avifil32/api.c AVIStreamGetFrameClose (pg NULL: 0; else IGetFrame_Release)
#[win32_derive::dllexport]
pub fn AVIStreamGetFrameClose(_ctx: &mut Context, pg: u32) -> u32 {
    if pg != 0 {
        foreign("AVIStreamGetFrameClose");
    }
    AVIERR_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AVIFileOpen: NULL arguments AVIERR_BADPARAM; a missing file AVIERR_FILEOPEN with
    /// *ppfile = NULL (Wine's tests/api.c test_default_data opens files it wrote; a missing one
    /// fails in IPersistFile::Load); an existing file or OF_CREATE AVIERR_UNSUPPORTED, nothing
    /// created.
    #[test]
    fn file_open() {
        crate::test_util::in_own_process(concat!(module_path!(), "::file_open"), || {
            let dir = std::env::temp_dir().join(format!("avifil32-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            std::fs::write(dir.join("intro.avi"), b"RIFF....AVI ").unwrap();
            let mut ctx = crate::test_util::context();
            AVIFileInit(&mut ctx);
            let put = |ctx: &mut Context, s: &str| {
                let mut b = s.as_bytes().to_vec();
                b.push(0);
                crate::guest::write_bytes(&mut ctx.memory, 0x3000, &b);
                let w: Vec<u8> = s
                    .encode_utf16()
                    .chain([0])
                    .flat_map(u16::to_le_bytes)
                    .collect();
                crate::guest::write_bytes(&mut ctx.memory, 0x3200, &w);
            };
            assert_eq!(AVIFileOpenA(&mut ctx, 0, 0x3000, 0, 0), AVIERR_BADPARAM);
            assert_eq!(AVIFileOpenA(&mut ctx, 0x2000, 0, 0, 0), AVIERR_BADPARAM);
            assert_eq!(AVIFileOpenW(&mut ctx, 0, 0x3200, 0, 0), AVIERR_BADPARAM);
            put(&mut ctx, "C:\\missing.avi");
            for (mode, want) in [
                (0, AVIERR_FILEOPEN),
                (OF_WRITE, AVIERR_FILEOPEN),
                (OF_READWRITE, AVIERR_FILEOPEN),
                (OF_CREATE, AVIERR_UNSUPPORTED),
            ] {
                ctx.memory.write::<u32>(0x2000, 0xdead);
                assert_eq!(AVIFileOpenA(&mut ctx, 0x2000, 0x3000, mode, 0), want);
                assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
                ctx.memory.write::<u32>(0x2000, 0xdead);
                assert_eq!(AVIFileOpenW(&mut ctx, 0x2000, 0x3200, mode, 0), want);
                assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
            }
            assert!(!dir.join("missing.avi").exists(), "nothing created");
            put(&mut ctx, "C:\\intro.avi");
            assert_eq!(
                AVIFileOpenA(&mut ctx, 0x2000, 0x3000, 0, 0),
                AVIERR_UNSUPPORTED
            );
            assert_eq!(
                AVIFileOpenW(&mut ctx, 0x2000, 0x3200, 0, 0),
                AVIERR_UNSUPPORTED
            );
            AVIFileExit(&mut ctx);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    /// Every function taking an AVI object: Wine's NULL checks, and the same refusal for a
    /// pointer that isn't winapi's.
    #[test]
    fn object_functions() {
        let mut ctx = crate::test_util::context();
        for h in [0, 0x5000] {
            assert_eq!(AVIFileRelease(&mut ctx, h), 0);
            assert_eq!(AVIStreamRelease(&mut ctx, h), 0);
            assert_eq!(
                AVIFileCreateStreamA(&mut ctx, h, 0x2000, 0x2100),
                AVIERR_BADHANDLE
            );
            assert_eq!(
                AVIFileCreateStreamW(&mut ctx, h, 0x2000, 0x2100),
                AVIERR_BADHANDLE
            );
            assert_eq!(
                AVIFileGetStream(&mut ctx, h, 0x2000, 0, 0),
                AVIERR_BADHANDLE
            );
            assert_eq!(AVIFileInfoA(&mut ctx, h, 0x2000, 108), AVIERR_BADHANDLE);
            assert_eq!(AVIStreamInfoA(&mut ctx, h, 0x2000, 140), AVIERR_BADHANDLE);
            assert_eq!(
                AVIStreamRead(&mut ctx, h, 0, 1, 0x2000, 4, 0, 0),
                AVIERR_BADHANDLE
            );
            assert_eq!(
                AVIStreamReadFormat(&mut ctx, h, 0, 0x2000, 0x2100),
                AVIERR_BADHANDLE
            );
            assert_eq!(
                AVIStreamSetFormat(&mut ctx, h, 0, 0x2000, 4),
                AVIERR_BADHANDLE
            );
            assert_eq!(
                AVIStreamWrite(&mut ctx, h, 0, 1, 0x2000, 4, 0, 0, 0),
                AVIERR_BADHANDLE
            );
            assert_eq!(AVIStreamGetFrameOpen(&mut ctx, h, 0), 0);
            assert_eq!(AVIStreamGetFrame(&mut ctx, h, 0), 0);
            assert_eq!(AVIStreamGetFrameClose(&mut ctx, h), 0);
        }
        // Size checks come after the NULL check, before the object is used.
        assert_eq!(AVIFileInfoA(&mut ctx, 0x5000, 0x2000, 107), AVIERR_BADSIZE);
        assert_eq!(
            AVIStreamInfoA(&mut ctx, 0x5000, 0x2000, 139),
            AVIERR_BADSIZE
        );
        // AVIMakeCompressedStream.
        assert_eq!(
            AVIMakeCompressedStream(&mut ctx, 0, 0x5000, 0, 0),
            AVIERR_BADPARAM
        );
        assert_eq!(
            AVIMakeCompressedStream(&mut ctx, 0x2000, 0, 0, 0),
            AVIERR_BADHANDLE
        );
        ctx.memory.write::<u32>(0x2000, 0xdead);
        assert_eq!(
            AVIMakeCompressedStream(&mut ctx, 0x2000, 0x5000, 0, 0),
            AVIERR_BADHANDLE
        );
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
        // AVISaveOptions: bad arguments, else cancelled.
        assert_eq!(
            AVISaveOptions(&mut ctx, 0, 0, 0, 0x2000, 0x2100),
            AVIERR_BADPARAM
        );
        assert_eq!(
            AVISaveOptions(&mut ctx, 0, 0, 1, 0, 0x2100),
            AVIERR_BADPARAM
        );
        assert_eq!(
            AVISaveOptions(&mut ctx, 0, 0, 1, 0x2000, 0),
            AVIERR_BADPARAM
        );
        assert_eq!(AVISaveOptions(&mut ctx, 0, 0, 1, 0x2000, 0x2100), 0);
    }
}
