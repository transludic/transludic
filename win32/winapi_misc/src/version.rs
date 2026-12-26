// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// VerQueryValueW follows Wine's dlls/kernelbase/version.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/kernelbase/version.c:
//   Copyright 1996,1997 Marcus Meissner
//   Copyright 1997 David Cuthbert
//   Copyright 1999 Ulrich Weigand
//   Copyright 2005 Paul Vriens
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! VERSION: the version resources of the program's own modules.

#![allow(non_snake_case)]

use runtime::Context;

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

/// The RT_VERSION resource of the program's module at `path` (the exe or a translated DLL):
/// what Windows reads from the file.
fn module_version_resource(ctx: &Context, name: &str) -> Option<Vec<u8>> {
    let module = crate::modules::find_by_name(name)?;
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

fn pad4(v: &mut Vec<u8>) {
    while v.len() & 3 != 0 {
        v.push(0);
    }
}

/// Build one 32-bit VS_VERSIONINFO tree node (wLength, wValueLength, wType, UTF-16 key + NUL,
/// DWORD-aligned value, DWORD-aligned children).
fn build_version_node(
    key: &str,
    value: &[u8],
    value_len: u16,
    is_text: bool,
    children: &[Vec<u8>],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // wLength placeholder
    out.extend_from_slice(&value_len.to_le_bytes());
    out.extend_from_slice(&u16::from(is_text).to_le_bytes());
    for u in key.encode_utf16().chain(std::iter::once(0)) {
        out.extend_from_slice(&u.to_le_bytes());
    }
    if !value.is_empty() || !children.is_empty() {
        pad4(&mut out);
    }
    out.extend_from_slice(value);
    for child in children {
        pad4(&mut out);
        out.extend_from_slice(child);
    }
    let w_len = u16::try_from(out.len()).unwrap_or(u16::MAX);
    if let Some(hdr) = out.get_mut(0..2) {
        for (d, b) in hdr.iter_mut().zip(w_len.to_le_bytes()) {
            *d = b;
        }
    }
    out
}

fn build_string_node(key: &str, text: &str) -> Vec<u8> {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    let w_val_len = u16::try_from(units.len()).unwrap_or(u16::MAX);
    build_version_node(key, &bytes, w_val_len, true, &[])
}

/// A builtin DLL's version resource, for a path in the system directory: a VS_VERSIONINFO
/// holding Wine's VS_FIXEDFILEINFO plus StringFileInfo ("040904b0") and VarFileInfo\Translation
/// ([0x0409, 0x04b0], US English + Unicode 1200).
// Wine: include/common.ver, dlls/kernelbase/version.c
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
    let mut fixed_bytes = Vec::with_capacity(52);
    for f in fixed {
        fixed_bytes.extend_from_slice(&f.to_le_bytes());
    }
    let ver_str = format!(
        "{}.{}.{}.{}",
        v[0] >> 16,
        v[0] & 0xffff,
        v[1] >> 16,
        v[1] & 0xffff
    );
    let desc = format!("{stem}.dll");
    // Wine: include/ntverp.h.in VER_COMPANYNAME_STR ("GameGuard depends on this").
    crate::faked::faked!(
        "version",
        "GetFileVersionInfo(builtin DLL): StringFileInfo uses invented ProductName (\"Theseus\") and omits LegalCopyright"
    );
    let str_table = build_version_node(
        "040904b0",
        &[],
        0,
        true,
        &[
            build_string_node("CompanyName", "Microsoft Corporation"),
            build_string_node("FileDescription", &desc),
            build_string_node("FileVersion", &ver_str),
            build_string_node("InternalName", stem),
            build_string_node("OriginalFilename", &desc),
            build_string_node("ProductName", "Theseus"),
            build_string_node("ProductVersion", &ver_str),
        ],
    );
    let sfi = build_version_node("StringFileInfo", &[], 0, true, &[str_table]);
    // VarFileInfo\Translation: LANG_ENGLISH/SUBLANG_DEFAULT (0x0409), Unicode codepage (0x04b0 = 1200).
    let trans_bytes: [u8; 4] = [0x09, 0x04, 0xb0, 0x04];
    let trans = build_version_node("Translation", &trans_bytes, 4, false, &[]);
    let vfi = build_version_node("VarFileInfo", &[], 0, true, &[trans]);
    Some(build_version_node(
        "VS_VERSION_INFO",
        &fixed_bytes,
        52,
        false,
        &[sfi, vfi],
    ))
}

fn read_wide_str(ctx: &Context, addr: u32) -> Option<String> {
    let mut units = Vec::new();
    let mut at = addr;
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

/// The version resource for `name`: a loaded module of the program's, else a builtin DLL's.
/// Arbitrary PE files on disk that are neither loaded modules nor builtin DLLs are not read;
/// when such a file exists on disk, we report the gap via `faked!`.
fn version_resource_by_name(ctx: &Context, name: &str) -> Option<Vec<u8>> {
    if let Some(r) = module_version_resource(ctx, name).or_else(|| builtin_version_resource(name)) {
        return Some(r);
    }
    let p = crate::kernel32::resolve_path(name);
    if host::fs::exists(&p) && !host::fs::is_dir(&p) {
        crate::faked::faked!(
            "version",
            "GetFileVersionInfo: on-disk file is not a loaded module or builtin DLL; RT_VERSION not read from disk"
        );
    }
    None
}

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_BAD_PATHNAME: u32 = 161;
const ERROR_RESOURCE_DATA_NOT_FOUND: u32 = 1812;

fn get_file_version_info_size(
    ctx: &mut Context,
    call: &str,
    name: Option<String>,
    lpdwHandle: u32,
) -> u32 {
    if lpdwHandle != 0 && !crate::guest::write_bytes(&mut ctx.memory, lpdwHandle, &[0; 4]) {
        crate::guest::bad_pointer(call, lpdwHandle);
        return 0;
    }
    let Some(name) = name else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    if name.is_empty() {
        crate::kernel32::set_last_error(ERROR_BAD_PATHNAME);
        return 0;
    }
    match version_resource_by_name(ctx, &name) {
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

fn get_file_version_info(
    ctx: &mut Context,
    call: &str,
    name: Option<String>,
    dwLen: u32,
    lpData: u32,
) -> bool {
    let res = name.and_then(|n| version_resource_by_name(ctx, &n));
    let Some(r) = res else {
        crate::kernel32::set_last_error(ERROR_RESOURCE_DATA_NOT_FOUND);
        return false;
    };
    let n = r.len().min(dwLen as usize);
    if !crate::guest::write_bytes(&mut ctx.memory, lpData, r.get(..n).unwrap_or(&r)) {
        crate::guest::bad_pointer(call, lpData);
        return false;
    }
    let w_length = u16::from_le_bytes([
        r.first().copied().unwrap_or(0),
        r.get(1).copied().unwrap_or(0),
    ]) as u32;
    if dwLen >= w_length.wrapping_add(4)
        && !crate::guest::write_bytes(&mut ctx.memory, lpData.wrapping_add(w_length), b"FE2X")
    {
        crate::guest::bad_pointer(call, lpData);
        return false;
    }
    crate::kernel32::set_last_error(0);
    true
}

/// Wine: dlls/kernelbase/version.c GetFileVersionInfoSizeA
#[win32_derive::dllexport]
pub fn GetFileVersionInfoSizeA(ctx: &mut Context, lptstrFilename: u32, lpdwHandle: u32) -> u32 {
    let name = (lptstrFilename != 0).then(|| ctx.memory.read_str(lptstrFilename));
    get_file_version_info_size(ctx, "GetFileVersionInfoSizeA", name, lpdwHandle)
}

/// Wine: dlls/kernelbase/version.c GetFileVersionInfoSizeW
#[win32_derive::dllexport]
pub fn GetFileVersionInfoSizeW(ctx: &mut Context, lptstrFilename: u32, lpdwHandle: u32) -> u32 {
    let name =
        (lptstrFilename != 0).then(|| read_wide_str(ctx, lptstrFilename).unwrap_or_default());
    get_file_version_info_size(ctx, "GetFileVersionInfoSizeW", name, lpdwHandle)
}

/// Wine: dlls/kernelbase/version.c GetFileVersionInfoSizeExA
#[win32_derive::dllexport]
pub fn GetFileVersionInfoSizeExA(
    ctx: &mut Context,
    dwFlags: u32,
    lpcstrFilename: u32,
    lpdwHandle: u32,
) -> u32 {
    if dwFlags != 0 {
        crate::faked::faked!("version", "GetFileVersionInfoSizeExA: dwFlags is ignored");
    }
    GetFileVersionInfoSizeA(ctx, lpcstrFilename, lpdwHandle)
}

/// Wine: dlls/kernelbase/version.c GetFileVersionInfoSizeExW
#[win32_derive::dllexport]
pub fn GetFileVersionInfoSizeExW(
    ctx: &mut Context,
    dwFlags: u32,
    lpcwstrFilename: u32,
    lpdwHandle: u32,
) -> u32 {
    if dwFlags != 0 {
        crate::faked::faked!("version", "GetFileVersionInfoSizeExW: dwFlags is ignored");
    }
    GetFileVersionInfoSizeW(ctx, lpcwstrFilename, lpdwHandle)
}

/// Wine: dlls/kernelbase/version.c GetFileVersionInfoA
#[win32_derive::dllexport]
pub fn GetFileVersionInfoA(
    ctx: &mut Context,
    lptstrFilename: u32,
    _dwHandle: u32,
    dwLen: u32,
    lpData: u32,
) -> bool {
    let name = (lptstrFilename != 0).then(|| ctx.memory.read_str(lptstrFilename));
    get_file_version_info(ctx, "GetFileVersionInfoA", name, dwLen, lpData)
}

/// Wine: dlls/kernelbase/version.c GetFileVersionInfoW
#[win32_derive::dllexport]
pub fn GetFileVersionInfoW(
    ctx: &mut Context,
    lptstrFilename: u32,
    _dwHandle: u32,
    dwLen: u32,
    lpData: u32,
) -> bool {
    let name =
        (lptstrFilename != 0).then(|| read_wide_str(ctx, lptstrFilename).unwrap_or_default());
    get_file_version_info(ctx, "GetFileVersionInfoW", name, dwLen, lpData)
}

/// Wine: dlls/kernelbase/version.c GetFileVersionInfoExA
#[win32_derive::dllexport]
pub fn GetFileVersionInfoExA(
    ctx: &mut Context,
    dwFlags: u32,
    lpcstrFilename: u32,
    dwHandle: u32,
    dwLen: u32,
    lpData: u32,
) -> bool {
    if dwFlags != 0 {
        crate::faked::faked!("version", "GetFileVersionInfoExA: dwFlags is ignored");
    }
    GetFileVersionInfoA(ctx, lpcstrFilename, dwHandle, dwLen, lpData)
}

/// Wine: dlls/kernelbase/version.c GetFileVersionInfoExW
#[win32_derive::dllexport]
pub fn GetFileVersionInfoExW(
    ctx: &mut Context,
    dwFlags: u32,
    lpcwstrFilename: u32,
    dwHandle: u32,
    dwLen: u32,
    lpData: u32,
) -> bool {
    if dwFlags != 0 {
        crate::faked::faked!("version", "GetFileVersionInfoExW: dwFlags is ignored");
    }
    GetFileVersionInfoW(ctx, lpcwstrFilename, dwHandle, dwLen, lpData)
}

/// One node of a 32-bit version block, at `at` (an offset into `b`): wLength, wValueLength,
/// wType, and where its value and its children start.
struct Node {
    at: usize,
    length: usize,
    value_len: usize,
    text: bool,
    key_end: usize,
    value: usize,
    children: usize,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([
        *b.get(at)?,
        *b.get(at.checked_add(1)?)?,
    ]))
}

/// The node at `at`, its key read up to its terminator (VersionInfo32_Value/_Children's
/// layout: the value DWORD-aligned after the key, the children DWORD-aligned after a value of
/// wValueLength WCHARs, or bytes for a binary one).
// provenance: wine-informed dlls/kernelbase/version.c VersionInfo32_Value VersionInfo32_Children
// Wine: dlls/kernelbase/version.c VersionInfo32_Value, VersionInfo32_Children
fn node(b: &[u8], at: usize) -> Option<Node> {
    // Offsets stay within the block (at most 64 KB), so the checked steps only guard nonsense.
    let length = u16_at(b, at)? as usize;
    let value_len = u16_at(b, at.checked_add(2)?)? as usize;
    let text = u16_at(b, at.checked_add(4)?)? != 0;
    let mut key_end = at.checked_add(6)?;
    while u16_at(b, key_end)? != 0 {
        key_end = key_end.checked_add(2)?;
    }
    let align = |p: usize| Some(at.checked_add((p.checked_sub(at)?.checked_add(3)?) & !3)?);
    let value = align(key_end.checked_add(2)?)?;
    let value_bytes = value_len.checked_mul(if text { 2 } else { 1 })?;
    let children = value.checked_add((value_bytes.checked_add(3)?) & !3)?;
    Some(Node {
        at,
        length,
        value_len,
        text,
        key_end,
        value,
        children,
    })
}

/// The child of `parent` whose key is `key` (case-insensitive), as VersionInfo32_FindChild.
// provenance: wine-informed dlls/kernelbase/version.c VersionInfo32_FindChild
// Wine: dlls/kernelbase/version.c VersionInfo32_FindChild
fn find_child(b: &[u8], parent: &Node, key: &[u16]) -> Option<Node> {
    let mut at = parent.children;
    let end = parent.at.saturating_add(parent.length);
    while at < end {
        let child = node(b, at)?;
        let name = (child.at.saturating_add(6)..child.key_end)
            .step_by(2)
            .map(|i| u16_at(b, i).unwrap_or(0));
        let lower = |c: u16| char::from_u32(c as u32).map_or(c, |c| c.to_ascii_lowercase() as u16);
        if name.map(lower).eq(key.iter().copied().map(lower)) {
            return Some(child);
        }
        if child.length == 0 {
            return None;
        }
        at = at.saturating_add((child.length.saturating_add(3)) & !3);
    }
    None
}

/// VerQueryValueA on a 32-bit (Unicode) version block, as GetFileVersionInfoA returns it: the
/// path's components (backslashes between them, empty ones skipped; NULL or "" is the root)
/// name nested children. The value's address and wValueLength come back; a text value is
/// converted to the code page into the block's second half (pBlock + wLength + 4 + its
/// offset), its length then the bytes written (0 for an empty one, which leaves
/// ERROR_INVALID_PARAMETER, as WideCharToMultiByte of nothing). A missing component is FALSE,
/// ERROR_RESOURCE_TYPE_NOT_FOUND, *puLen 0. A 16-bit (NE) block isn't supported (refused,
/// registered as faked).
// provenance: wine-informed dlls/kernelbase/version.c VerQueryValueA VersionInfo32_QueryValue
// Wine: dlls/kernelbase/version.c VerQueryValueA, VersionInfo32_QueryValue
#[win32_derive::dllexport]
pub fn VerQueryValueA(
    ctx: &mut Context,
    pBlock: u32,
    lpSubBlock: u32,
    lplpBuffer: u32,
    puLen: u32,
) -> bool {
    if pBlock == 0 {
        return false;
    }
    let Some(head) = crate::guest::bytes(&ctx.memory, pBlock, 6) else {
        crate::guest::bad_pointer("VerQueryValueA", pBlock);
        return false;
    };
    // VersionInfoIs16: a 16-bit block's key starts where a 32-bit one has its wType.
    if head.get(4).is_some_and(|&c| c >= b' ') {
        crate::faked::faked!(
            "version",
            "VerQueryValueA: 16-bit (NE) version blocks refused"
        );
        return false;
    }
    let total = u16_at(head, 0).unwrap_or(0) as usize;
    let Some(b) = crate::guest::bytes(&ctx.memory, pBlock, total).map(<[u8]>::to_vec) else {
        crate::guest::bad_pointer("VerQueryValueA", pBlock);
        return false;
    };
    let path: Vec<u8> = if lpSubBlock == 0 {
        Vec::new()
    } else {
        (lpSubBlock..)
            .map_while(|a| crate::guest::bytes(&ctx.memory, a, 1).and_then(|c| c.first().copied()))
            .take_while(|&c| c != 0)
            .collect()
    };
    let Some(mut info) = node(&b, 0) else {
        return false;
    };
    for component in path.split(|&c| c == b'\\').filter(|c| !c.is_empty()) {
        let key: Vec<u16> = component
            .iter()
            .map(|&c| crate::kernel32::cp1252_to_unicode(c))
            .collect();
        match find_child(&b, &info, &key) {
            Some(child) => info = child,
            None => {
                if puLen != 0 {
                    ctx.memory.write::<u32>(puLen, 0);
                }
                crate::kernel32::set_last_error(1813); // ERROR_RESOURCE_TYPE_NOT_FOUND
                return false;
            }
        }
    }
    // An empty value points at the key's terminator.
    let value = if info.value >= info.at.saturating_add(info.length) {
        info.key_end
    } else {
        info.value
    };
    let mut ptr = pBlock.wrapping_add(value as u32);
    let mut len = info.value_len as u32;
    if info.text {
        // WideCharToMultiByte(CP_ACP, value_len chars) into the second half.
        let units: Vec<u16> = (0..info.value_len)
            .map(|i| {
                let at = i.checked_mul(2).and_then(|o| o.checked_add(value));
                at.and_then(|at| u16_at(&b, at)).unwrap_or(0)
            })
            .collect();
        let out: Vec<u8> = units
            .iter()
            .map(|&u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
            .take(total.saturating_sub(value))
            .collect();
        ptr = pBlock.wrapping_add(total.saturating_add(4).saturating_add(value) as u32);
        if out.is_empty() {
            crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        } else if !crate::guest::write_bytes(&mut ctx.memory, ptr, &out) {
            crate::guest::bad_pointer("VerQueryValueA", ptr);
            return false;
        }
        len = out.len() as u32;
    }
    ctx.memory.write::<u32>(lplpBuffer, ptr);
    if puLen != 0 {
        ctx.memory.write::<u32>(puLen, len);
    }
    true
}

/// VerQueryValueW: Unicode variant of VerQueryValueA. Returns direct pointers into the 32-bit
/// resource block (no ANSI conversion; text lengths are in WCHARs).
// provenance: wine-port dlls/kernelbase/version.c VersionInfo32_QueryValue (LGPL-2.1-or-later)
// Wine: dlls/kernelbase/version.c VerQueryValueW, VersionInfo32_QueryValue
#[win32_derive::dllexport]
pub fn VerQueryValueW(
    ctx: &mut Context,
    pBlock: u32,
    lpSubBlock: u32,
    lplpBuffer: u32,
    puLen: u32,
) -> bool {
    if pBlock == 0 {
        return false;
    }
    let Some(head) = crate::guest::bytes(&ctx.memory, pBlock, 6) else {
        crate::guest::bad_pointer("VerQueryValueW", pBlock);
        return false;
    };
    if head.get(4).is_some_and(|&c| c >= b' ') {
        crate::faked::faked!(
            "version",
            "VerQueryValueW: 16-bit (NE) version blocks refused"
        );
        return false;
    }
    let total = u16_at(head, 0).unwrap_or(0) as usize;
    let Some(b) = crate::guest::bytes(&ctx.memory, pBlock, total).map(<[u8]>::to_vec) else {
        crate::guest::bad_pointer("VerQueryValueW", pBlock);
        return false;
    };
    let mut path_units = Vec::new();
    if lpSubBlock != 0 {
        let mut at = lpSubBlock;
        while let Some(u) = crate::guest::bytes(&ctx.memory, at, 2)
            .and_then(|s| Some(u16::from_le_bytes([*s.first()?, *s.get(1)?])))
        {
            if u == 0 {
                break;
            }
            path_units.push(u);
            at = at.wrapping_add(2);
        }
    }
    let Some(mut info) = node(&b, 0) else {
        return false;
    };
    for component in path_units
        .split(|&c| c == b'\\' as u16)
        .filter(|c| !c.is_empty())
    {
        match find_child(&b, &info, component) {
            Some(child) => info = child,
            None => {
                if puLen != 0 {
                    ctx.memory.write::<u32>(puLen, 0);
                }
                crate::kernel32::set_last_error(1813); // ERROR_RESOURCE_TYPE_NOT_FOUND
                return false;
            }
        }
    }
    let value = if info.value >= info.at.saturating_add(info.length) {
        info.key_end
    } else {
        info.value
    };
    let ptr = pBlock.wrapping_add(value as u32);
    let len = info.value_len as u32;
    ctx.memory.write::<u32>(lplpBuffer, ptr);
    if puLen != 0 {
        ctx.memory.write::<u32>(puLen, len);
    }
    true
}

#[cfg(test)]
#[path = "version_wide_tests.rs"]
mod wide_tests;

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
                [
                    0xfeef04bd, 0x10000, v[0], v[1], v[2], v[3], 0x3f, 0, 0x40004, 2, 0, 0, 0
                ],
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

    /// VerQueryValueA over the block tools/wineprobe/version_query.c builds (its hex is the
    /// probe's "block 352:" lines), laid out as GetFileVersionInfoA returns it: the block,
    /// "FE2X", then the half the A call converts strings into (0xcc). Expected values: that
    /// probe's "query ..." lines under Wine 12 (version_query.wine.txt).
    // provenance: clean tools/wineprobe/version_query.c (Wine 12 run outputs)
    #[test]
    fn query_value_as_wine() {
        const HEX: [&str; 11] = [
            "600134000000560053005f00560045005200530049004f004e005f0049004e00",
            "46004f0000000000bd04effe0000010002000100040003000200010004000300",
            "3f000000000000000400040001000000000000000000000000000000c0000000",
            "010053007400720069006e006700460069006c00650049006e0066006f000000",
            "9c00000001003000340030003900300034006200300000003000080001004600",
            "69006c006500560065007200730069006f006e000000000031002e0032002e00",
            "33002e00340000003c000e000100500072006f0064007500630074004e006100",
            "6d00650000000000500072006f00620065002000500072006f00640075006300",
            "7400000018000000010043006f006d006d0065006e0074007300000044000000",
            "0100560061007200460069006c00650049006e0066006f000000000024000400",
            "00005400720061006e0073006c006100740069006f006e00000000000904b004",
        ];
        const BLOCK: u32 = 0x4000;
        const OUT: u32 = 0x3000;
        const LEN: u32 = 0x3004;
        const PATH: u32 = 0x3100;
        let bytes: Vec<u8> = HEX
            .concat()
            .as_bytes()
            .chunks(2)
            .map(|h| u8::from_str_radix(std::str::from_utf8(h).unwrap(), 16).unwrap())
            .collect();
        assert_eq!(bytes.len(), 352);
        let mut ctx = context();
        // (path, ret, error, offset of the pointer, length, text at it)
        let cases: &[(Option<&str>, bool, u32, i64, u32, &[u8])] = &[
            (Some("\\"), true, 0xdeadbeef, 40, 52, b""),
            (Some(""), true, 0xdeadbeef, 40, 52, b""),
            (None, true, 0xdeadbeef, 40, 52, b""),
            (
                Some("\\VarFileInfo\\Translation"),
                true,
                0xdeadbeef,
                348,
                4,
                b"",
            ),
            (
                Some("\\StringFileInfo\\040904b0\\FileVersion"),
                true,
                0xdeadbeef,
                540,
                8,
                b"1.2.3.4\0\xcc\xcc",
            ),
            (
                Some("\\StringFileInfo\\040904B0\\fileversion"),
                true,
                0xdeadbeef,
                540,
                8,
                b"1.2.3.4\0\xcc\xcc",
            ),
            (
                Some("\\StringFileInfo\\040904b0\\ProductName"),
                true,
                0xdeadbeef,
                588,
                14,
                b"Probe Product\0\xcc\xcc",
            ),
            (
                Some("\\StringFileInfo\\040904b0\\Comments"),
                true,
                0x57,
                638,
                0,
                b"\xcc\xcc",
            ),
            (
                Some("\\StringFileInfo\\040904b0\\Missing"),
                false,
                0x715,
                -1,
                0,
                b"",
            ),
            (
                Some("\\\\StringFileInfo\\\\040904b0\\\\FileVersion"),
                true,
                0xdeadbeef,
                540,
                8,
                b"1.2.3.4\0\xcc\xcc",
            ),
            (
                Some("StringFileInfo\\040904b0\\FileVersion"),
                true,
                0xdeadbeef,
                540,
                8,
                b"1.2.3.4\0\xcc\xcc",
            ),
            (Some("\\StringFileInfo"), true, 0x57, 484, 0, b"\xcc\xcc"),
            (
                Some("\\StringFileInfo\\040904b0"),
                true,
                0x57,
                508,
                0,
                b"\xcc\xcc",
            ),
            (Some("\\VarFileInfo"), true, 0x57, 672, 0, b"\xcc\xcc"),
            (Some("\\Nope"), false, 0x715, -1, 0, b""),
            (
                Some("\\StringFileInfo\\040904b0\\FileVersion\\"),
                true,
                0xdeadbeef,
                540,
                8,
                b"1.2.3.4\0\xcc\xcc",
            ),
            (Some("\\StringFileInfo\\0409"), false, 0x715, -1, 0, b""),
            (Some("\\VS_VERSION_INFO"), false, 0x715, -1, 0, b""),
            (
                Some("\\StringFileInfo\\040904b0\\FileVersio"),
                false,
                0x715,
                -1,
                0,
                b"",
            ),
        ];
        for &(path, ret, err, off, len, text) in cases {
            ctx.memory[BLOCK..][..0x1000].fill(0xcc);
            ctx.memory[BLOCK..][..352].copy_from_slice(&bytes);
            ctx.memory[BLOCK + 352..][..4].copy_from_slice(b"FE2X");
            let sub = match path {
                Some(p) => {
                    let mut z = p.as_bytes().to_vec();
                    z.push(0);
                    assert!(crate::guest::write_bytes(&mut ctx.memory, PATH, &z));
                    PATH
                }
                None => 0,
            };
            ctx.memory.write::<u32>(OUT, 0x1111_1111);
            ctx.memory.write::<u32>(LEN, 0x2222);
            crate::kernel32::set_last_error(0xdeadbeef);
            let r = VerQueryValueA(&mut ctx, BLOCK, sub, OUT, LEN);
            let e = crate::kernel32::GetLastError(&mut ctx);
            let p = ctx.memory.read::<u32>(OUT);
            let got_off = if p == 0x1111_1111 {
                -1
            } else {
                p as i64 - BLOCK as i64
            };
            let got_len = ctx.memory.read::<u32>(LEN);
            assert_eq!((r, e, got_off, got_len), (ret, err, off, len), "{path:?}");
            if !text.is_empty() {
                assert_eq!(&ctx.memory[p..][..text.len()], text, "{path:?}");
            }
        }
        // "query NULL len: ret 1 off 540", "query NULL block: ret 0".
        ctx.memory[BLOCK..][..352].copy_from_slice(&bytes);
        let p = b"\\StringFileInfo\\040904b0\\FileVersion\0";
        ctx.memory[PATH..][..p.len()].copy_from_slice(p);
        assert!(VerQueryValueA(&mut ctx, BLOCK, PATH, OUT, 0));
        assert_eq!(ctx.memory.read::<u32>(OUT) - BLOCK, 540);
        assert!(!VerQueryValueA(&mut ctx, 0, PATH, OUT, 0));
    }
}
