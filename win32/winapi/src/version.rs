//! VERSION: the version resources of the program's own modules.

#![allow(non_snake_case)]

use runtime::Context;

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

/// The RT_VERSION resource of the program's module at `path` (the exe or a translated DLL):
/// what Windows reads from the file.
fn module_version_resource(ctx: &Context, name: &str) -> Option<Vec<u8>> {
    let module = crate::program::find_by_name(name)?;
    let state = crate::kernel32::lock();
    let res = state.find_resource_in(
        ctx,
        module.base,
        exe::ResourceName::Id(16), // RT_VERSION
        exe::ResourceName::Id(1),
    )?;
    Some(res.to_vec())
}

/// The VS_FIXEDFILEINFO file and product versions (MS, LS) of Wine 12's builtin DLLs: the
/// VERSIONINFO resource makedep generates from each DLL's VER_PRODUCTVERSION (Wine:
/// include/common.ver; e.g. dlls/d3d9/Makefile.in `VER_PRODUCTVERSION = 5,3,1,904`).
/// Expected values recorded under Wine 12 by tools/wineprobe/version_builtin_dlls.c.
const BUILTIN_VERSIONS: &[(&str, [u32; 4])] = &[
    ("d3d9", [0x0005_0003, 0x0001_0388, 0x0005_0003, 0x0001_0388]),
    ("d3d8", [0x0005_0003, 0x0001_0388, 0x0005_0003, 0x0001_0388]),
    (
        "ddraw",
        [0x0005_0003, 0x0001_0388, 0x0005_0003, 0x0001_0388],
    ),
    (
        "dsound",
        [0x0005_0003, 0x0001_0388, 0x0005_0003, 0x0001_0388],
    ),
    (
        "dinput8",
        [0x0005_0001, 0x0a28_0371, 0x0005_0001, 0x0a28_0371],
    ),
    (
        "dinput",
        [0x0005_0001, 0x0a28_0371, 0x0005_0001, 0x0a28_0371],
    ),
    (
        "kernel32",
        [0x000a_0000, 0x4a65_16a4, 0x000a_0000, 0x4a65_16a4],
    ),
    (
        "user32",
        [0x0005_0001, 0x0a28_0884, 0x0005_0001, 0x0a28_0884],
    ),
    (
        "msvcrt",
        [0x0007_0000, 0x0a28_0884, 0x0007_0000, 0x0a28_0884],
    ),
];

/// A builtin DLL's version resource, for a path in the system directory: a VS_VERSIONINFO
/// holding Wine's VS_FIXEDFILEINFO (signature 0xfeef04bd, structure version 1.0, flags mask
/// 0x3f, flags 0, VOS_NT_WINDOWS32, VFT_DLL). Wine's resource also has StringFileInfo and
/// VarFileInfo blocks; these have the root block only (VerQueryValueA answers only "\\" anyway).
fn builtin_version_resource(name: &str) -> Option<Vec<u8>> {
    let lower = name.to_ascii_lowercase();
    let dir = format!("{}\\", crate::kernel32::SYSTEM_DIR).to_ascii_lowercase();
    let file = lower.strip_prefix(&dir).unwrap_or(&lower);
    if file.contains('\\') {
        return None;
    }
    let stem = file.strip_suffix(".dll").unwrap_or(file);
    let Some((_, v)) = BUILTIN_VERSIONS.iter().find(|(n, _)| *n == stem) else {
        if lower.starts_with(&dir) && crate::kernel32::lock().dlls.module_handle(stem).is_some() {
            crate::faked::faked!(
                "version",
                "GetFileVersionInfo: a builtin DLL without a recorded Wine version reports no version resource (Wine's builtins have one)"
            );
        }
        return None;
    };
    crate::faked::faked!(
        "version",
        "GetFileVersionInfo: a builtin DLL's resource has only VS_FIXEDFILEINFO, not Wine's StringFileInfo/VarFileInfo"
    );
    let mut out: Vec<u8> = Vec::with_capacity(92);
    out.extend(92u16.to_le_bytes()); // wLength
    out.extend(52u16.to_le_bytes()); // wValueLength
    out.extend(0u16.to_le_bytes()); // wType (binary)
    for u in "VS_VERSION_INFO\0".encode_utf16() {
        out.extend(u.to_le_bytes());
    }
    out.extend([0u8; 2]); // padding to 4 bytes
    let fixed = [
        0xfeef_04bd,
        0x0001_0000,
        v[0],
        v[1],
        v[2],
        v[3],
        0x3f,
        0,
        0x0004_0004, // VOS_NT_WINDOWS32
        2,           // VFT_DLL
        0,
        0,
        0,
    ];
    for f in fixed {
        out.extend(u32::to_le_bytes(f));
    }
    Some(out)
}

/// The version resource for `path`: a module of the program's, else a builtin DLL's. Other
/// files have none.
fn version_resource(ctx: &Context, path: u32) -> Option<Vec<u8>> {
    let name = ctx.memory.read_str(path);
    module_version_resource(ctx, &name).or_else(|| builtin_version_resource(&name))
}

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_BAD_PATHNAME: u32 = 161;
const ERROR_RESOURCE_DATA_NOT_FOUND: u32 = 1812;

/// Wine: dlls/kernelbase/version.c GetFileVersionInfoSizeExW: *handle = 0; a NULL name is
/// ERROR_INVALID_PARAMETER, an empty one ERROR_BAD_PATHNAME; a 32-bit resource's size is
/// `len * 2 + 4` (room for the A calls' conversions and the "FE2X" signature) with the last
/// error cleared; no resource is ERROR_RESOURCE_DATA_NOT_FOUND. Wine reads any file on disk;
/// here only the program's modules and the builtins in BUILTIN_VERSIONS have one (faked there).
#[win32_derive::dllexport]
pub fn GetFileVersionInfoSizeA(ctx: &mut Context, lptstrFilename: u32, lpdwHandle: u32) -> u32 {
    if lpdwHandle != 0 && !crate::guest::write_bytes(&mut ctx.memory, lpdwHandle, &[0; 4]) {
        crate::guest::bad_pointer("GetFileVersionInfoSizeA", lpdwHandle);
        return 0;
    }
    if lptstrFilename == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if ctx.memory.read::<u8>(lptstrFilename) == 0 {
        crate::kernel32::set_last_error(ERROR_BAD_PATHNAME);
        return 0;
    }
    match version_resource(ctx, lptstrFilename) {
        Some(r) => {
            crate::kernel32::set_last_error(0);
            (r.len() as u32).wrapping_mul(2).wrapping_add(4)
        }
        None => {
            crate::kernel32::set_last_error(ERROR_RESOURCE_DATA_NOT_FOUND);
            0
        }
    }
}

/// Wine: dlls/kernelbase/version.c GetFileVersionInfoA (GetFileVersionInfoExW): copies
/// min(resource size, datasize) bytes; when datasize reaches wLength + 4, "FE2X" goes right
/// after the resource; the last error is cleared. No resource is ERROR_RESOURCE_DATA_NOT_FOUND.
#[win32_derive::dllexport]
pub fn GetFileVersionInfoA(
    ctx: &mut Context,
    lptstrFilename: u32,
    _dwHandle: u32,
    dwLen: u32,
    lpData: u32,
) -> bool {
    let res = if lptstrFilename == 0 {
        None
    } else {
        version_resource(ctx, lptstrFilename)
    };
    let Some(r) = res else {
        crate::kernel32::set_last_error(ERROR_RESOURCE_DATA_NOT_FOUND);
        return false;
    };
    let n = r.len().min(dwLen as usize);
    if !crate::guest::write_bytes(&mut ctx.memory, lpData, r.get(..n).unwrap_or(&r)) {
        crate::guest::bad_pointer("GetFileVersionInfoA", lpData);
        return false;
    }
    let w_length = u16::from_le_bytes([
        r.first().copied().unwrap_or(0),
        r.get(1).copied().unwrap_or(0),
    ]) as u32;
    if dwLen >= w_length.wrapping_add(4)
        && !crate::guest::write_bytes(&mut ctx.memory, lpData.wrapping_add(w_length), b"FE2X")
    {
        crate::guest::bad_pointer("GetFileVersionInfoA", lpData);
        return false;
    }
    crate::kernel32::set_last_error(0);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::context;

    /// Wine 12's builtin DLL version resources, as tools/wineprobe/version_builtin_dlls.c
    /// recorded them under Wine 12 (version_builtin_dlls.wine.txt): GetFileVersionInfoSizeA is
    /// nonzero with *handle 0, and VerQueryValueA("\\") gives a 52-byte VS_FIXEDFILEINFO.
    /// Halo Trial refuses to start on d3d9.dll's build number below its minimum (issue 0566).
    #[test]
    fn builtin_dll_versions_match_wine() {
        let wine: &[(&str, [u32; 4])] = &[
            ("d3d9.dll", [0x00050003, 0x00010388, 0x00050003, 0x00010388]),
            ("d3d8.dll", [0x00050003, 0x00010388, 0x00050003, 0x00010388]),
            (
                "ddraw.dll",
                [0x00050003, 0x00010388, 0x00050003, 0x00010388],
            ),
            (
                "dsound.dll",
                [0x00050003, 0x00010388, 0x00050003, 0x00010388],
            ),
            (
                "dinput8.dll",
                [0x00050001, 0x0a280371, 0x00050001, 0x0a280371],
            ),
            (
                "dinput.dll",
                [0x00050001, 0x0a280371, 0x00050001, 0x0a280371],
            ),
            (
                "kernel32.dll",
                [0x000a0000, 0x4a6516a4, 0x000a0000, 0x4a6516a4],
            ),
            (
                "user32.dll",
                [0x00050001, 0x0a280884, 0x00050001, 0x0a280884],
            ),
            (
                "msvcrt.dll",
                [0x00070000, 0x0a280884, 0x00070000, 0x0a280884],
            ),
        ];
        let mut ctx = context();
        let (path, handle, data, ptr, len) =
            (0x1000u32, 0x1200u32, 0x2000u32, 0x1300u32, 0x1304u32);
        for (dll, v) in wine {
            let p = format!("{}\\{dll}\0", crate::kernel32::SYSTEM_DIR);
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                path,
                p.as_bytes()
            ));
            ctx.memory.write::<u32>(handle, 0xdead);
            crate::kernel32::set_last_error(5);
            let n = GetFileVersionInfoSizeA(&mut ctx, path, handle);
            assert!(n > 0, "{dll}: size");
            assert_eq!(
                crate::kernel32::last_error(),
                0,
                "{dll}: size clears the error"
            );
            assert_eq!(ctx.memory.read::<u32>(handle), 0, "{dll}: handle");
            assert!(GetFileVersionInfoA(&mut ctx, path, 0, n, data), "{dll}");
            ctx.memory
                .write::<u32>(0x1400, u32::from_le_bytes(*b"\\\0\0\0"));
            assert!(
                VerQueryValueA(&mut ctx, data, 0x1400, ptr, len),
                "{dll}: query"
            );
            assert_eq!(ctx.memory.read::<u32>(len), 52, "{dll}: len");
            let f = ctx.memory.read::<u32>(ptr);
            let field = |i: u32| ctx.memory.read::<u32>(f + 4 * i);
            assert_eq!(
                (0..13).map(field).collect::<Vec<_>>(),
                [0xfeef04bd, 0x10000, v[0], v[1], v[2], v[3], 0x3f, 0, 0x40004, 2, 0, 0, 0],
                "{dll}"
            );
        }
    }

    /// Wine: dlls/version/tests/info.c test_info_size 77-108 (Wine's own answers): a NULL
    /// name is ERROR_INVALID_PARAMETER and an empty one ERROR_BAD_PATHNAME, both returning 0
    /// with *handle set to 0.
    #[test]
    fn info_size_bad_names() {
        let mut ctx = context();
        let (empty, hdl) = (0x1000u32, 0x1100u32);
        ctx.memory.write::<u8>(empty, 0);
        for (name, err) in [(0u32, ERROR_INVALID_PARAMETER), (empty, ERROR_BAD_PATHNAME)] {
            for h in [0u32, hdl] {
                ctx.memory.write::<u32>(hdl, 0x5555_5555);
                crate::kernel32::set_last_error(0xdeadbeef);
                assert_eq!(GetFileVersionInfoSizeA(&mut ctx, name, h), 0);
                assert_eq!(crate::kernel32::last_error(), err);
                if h != 0 {
                    assert_eq!(ctx.memory.read::<u32>(hdl), 0);
                }
            }
        }
    }
}
