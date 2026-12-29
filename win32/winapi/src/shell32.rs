// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// sh_get_file_info follows Wine's dlls/shell32/shell32_main.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/shell32/shell32_main.c:
//   Copyright 1998 Marcus Meissner
//   Copyright 1998 Juergen Schmied (jsch)  *  <juergen.schmied@metronet.de>
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
mod appbar;
pub use appbar::*;

use runtime::Context;

use crate::user32::{HICON, HWND};

/// Wine: dlls/shell32/shell32_main.c ShellAboutW shows an About dialog (DialogBoxParamW).
/// There are no dialogs from shell32 here: FALSE, as when the dialog can't be created,
/// reported.
// provenance: wine-informed dlls/shell32/shell32_main.c ShellAboutW
#[win32_derive::dllexport]
pub fn ShellAboutW(
    _ctx: &mut Context,
    _hWnd: HWND,
    _szApp: u32,        /* WSTR */
    _szOtherStuff: u32, /* WSTR */
    _hIcon: HICON,
) -> i32 {
    crate::faked::faked!("shell32", "ShellAboutW: no About dialog (FALSE)");
    0
}

/// ShellAboutA: ShellAboutW with the strings in the ANSI code page. ShellAboutW reads neither
/// string here (it shows no dialog), so they aren't converted: the result is ShellAboutW's.
// Wine: dlls/shell32/shell32_main.c ShellAboutA (MultiByteToWideChar CP_ACP, then ShellAboutW)
#[win32_derive::dllexport]
pub fn ShellAboutA(
    ctx: &mut Context,
    hWnd: HWND,
    szApp: u32,        /* STR */
    szOtherStuff: u32, /* STR */
    hIcon: HICON,
) -> i32 {
    ShellAboutW(ctx, hWnd, szApp, szOtherStuff, hIcon)
}

/// CommandLineToArgvW: split a command line the way the Microsoft C runtime does (quotes
/// group, backslashes escape quotes) into one LocalFree-able block: the argument pointers
/// (pointer-sized), then the strings.
#[win32_derive::dllexport]
pub fn CommandLineToArgvW(ctx: &mut Context, lpCmdLine: u32, pNumArgs: u32) -> u32 {
    let line = ctx.memory.read_wstr(lpCmdLine);
    let line: Vec<u16> = line.as_slice().to_vec();
    let mut args: Vec<Vec<u16>> = vec![];
    let (mut i, q, bs) = (0, b'"' as u16, b'\\' as u16);
    let space = |c: u16| c == b' ' as u16 || c == b'\t' as u16;
    while i < line.len() {
        while i < line.len() && space(line[i]) {
            i += 1;
        }
        if i == line.len() {
            break;
        }
        let (mut arg, mut quoted) = (vec![], false);
        while i < line.len() && (quoted || !space(line[i])) {
            let mut n = 0;
            while i < line.len() && line[i] == bs {
                n += 1;
                i += 1;
            }
            if i < line.len() && line[i] == q {
                arg.extend(std::iter::repeat_n(bs, n / 2));
                if n % 2 == 1 {
                    arg.push(q);
                } else {
                    quoted = !quoted;
                }
                i += 1;
            } else if n > 0 {
                // Backslashes not before a quote are literal; the next character is looked at
                // again (it may end the argument).
                arg.extend(std::iter::repeat_n(bs, n));
            } else {
                arg.push(line[i]);
                i += 1;
            }
        }
        args.push(arg);
    }
    let ptr = if ctx.cpu.long_mode() { 8 } else { 4 };
    let table = (args.len() as u32 + 1) * ptr;
    let chars: u32 = args.iter().map(|a| a.len() as u32 + 1).sum();
    // Wine: dlls/shcore/main.c CommandLineToArgvW: the table and the strings in one LocalAlloc;
    // NULL when it fails (LocalAlloc's ERROR_NOT_ENOUGH_MEMORY; it panicked here).
    let Some(block) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, table + 2 * chars)
    else {
        crate::kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        return 0;
    };
    // (The heap's block is guest memory: a range outside it is a heap bug.)
    if !crate::guest::fill(&mut ctx.memory, block, table as usize, 0) {
        log::error!("CommandLineToArgvW: block {block:#x} isn't guest memory");
        crate::kernel32::set_last_error(8);
        return 0;
    }
    let mut s = block + table;
    for (k, arg) in args.iter().enumerate() {
        ctx.memory.write::<u32>(block + k as u32 * ptr, s);
        for &c in arg.iter().chain(&[0]) {
            ctx.memory.write::<u16>(s, c);
            s += 2;
        }
    }
    if pNumArgs != 0 {
        ctx.memory.write::<i32>(pNumArgs, args.len() as i32);
    }
    block
}

/// ShellExecute refused: there are no other programs to open a document or URL in. SE_ERR_FNF
/// (2), Wine's answer for a file it can't find, registered through faked! (issue 1126: it was
/// only logged).
// provenance: wine-informed dlls/shell32/shlexec.c ShellExecuteA (SE_ERR_FNF)
fn shell_execute_refused(file: &str) -> u32 {
    log::warn!("ShellExecute({file:?}): no other programs");
    crate::faked::faked!(
        "shell32",
        "ShellExecute refused (SE_ERR_FNF): no other programs to open documents or URLs in"
    );
    2
}

/// Opening documents and URLs (a web page from a menu, say) in other programs: there are none.
/// Values up to 32 are errors; 2 is SE_ERR_FNF.
// Wine: dlls/shell32/shlexec.c ShellExecuteA
#[win32_derive::dllexport]
pub fn ShellExecuteA(
    ctx: &mut Context,
    _hwnd: HWND,
    _lpOperation: u32,
    lpFile: u32,
    _lpParameters: u32,
    _lpDirectory: u32,
    _nShowCmd: i32,
) -> u32 {
    let file = if lpFile == 0 {
        String::new()
    } else {
        ctx.memory.read_str(lpFile)
    };
    shell_execute_refused(&file)
}

// Wine: dlls/shell32/shlexec.c ShellExecuteW
#[win32_derive::dllexport]
pub fn ShellExecuteW(
    ctx: &mut Context,
    _hwnd: HWND,
    _lpOperation: u32,
    lpFile: u32,
    _lpParameters: u32,
    _lpDirectory: u32,
    _nShowCmd: i32,
) -> u32 {
    let file = if lpFile == 0 {
        String::new()
    } else {
        ctx.memory.read_wstr(lpFile).to_string_lossy()
    };
    shell_execute_refused(&file)
}

/// ShellExecuteExA: validates SHELLEXECUTEINFOA and refuses launching external programs
/// (SE_ERR_FNF, ERROR_FILE_NOT_FOUND), consistent with ShellExecuteA/W.
// Wine: dlls/shell32/shlexec.c ShellExecuteExA
#[win32_derive::dllexport]
pub fn ShellExecuteExA(ctx: &mut Context, pExecInfo: u32) -> bool {
    // SHELLEXECUTEINFOA's size and the places of lpFile, hInstApp and hProcess: 112 bytes and
    // 8-byte pointers and handles in a 64-bit program.
    let (size, lp_file_at, inst_app_at, process_at): (u32, usize, u32, u32) = if ctx.cpu.long_mode()
    {
        (112, 24, 56, 104)
    } else {
        (60, 16, 32, 56)
    };
    let pointer = crate::guest::ptr_size(ctx) as usize;
    const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    const SE_ERR_FNF: u32 = 2;
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_INVALID_PARAMETER: u32 = 87;

    if pExecInfo == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let header_len = lp_file_at.saturating_add(pointer);
    let Some(header) = crate::guest::user_bytes(&ctx.memory, pExecInfo, header_len) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let read_u32 = |off: usize| {
        header
            .get(off..off.saturating_add(4))
            .and_then(|s| <[u8; 4]>::try_from(s).ok())
            .map(u32::from_le_bytes)
    };
    // cbSize isn't checked (testdata/w64_review1.w64.wine.txt, "ShellExecuteExA cbSize 0" to
    // "120": all the same).
    let (Some(f_mask), Some(lp_file), Some(lp_file_high)) = (
        read_u32(4),
        read_u32(lp_file_at),
        if pointer == 8 {
            read_u32(lp_file_at.saturating_add(4))
        } else {
            Some(0)
        },
    ) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if crate::guest::user_bytes(&ctx.memory, pExecInfo, size as usize).is_none() {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let file = if lp_file == 0 && lp_file_high == 0 {
        String::new()
    } else {
        // An address above 4 GB is none of ours.
        let Some(s) = read_user_cstr(&ctx.memory, lp_file).filter(|_| lp_file_high == 0) else {
            crate::guest::bad_pointer("ShellExecuteExA", lp_file);
            return false;
        };
        s
    };
    let _ = shell_execute_refused(&file);
    crate::guest::write_ptr(ctx, pExecInfo.wrapping_add(inst_app_at), SE_ERR_FNF.into());
    if f_mask & SEE_MASK_NOCLOSEPROCESS != 0 {
        crate::guest::write_ptr(ctx, pExecInfo.wrapping_add(process_at), 0);
    }
    crate::kernel32::set_last_error(ERROR_FILE_NOT_FOUND);
    false
}

/// Read a NUL-terminated ANSI string from checked user memory (None on null page or OOB).
fn read_user_cstr(mem: &runtime::Memory, addr: u32) -> Option<String> {
    if addr < crate::guest::NULL_PAGE_END {
        return None;
    }
    let mut bytes = Vec::new();
    let mut at = addr;
    for _ in 0..0x1_0000usize {
        let b = crate::guest::user_bytes(mem, at, 1)?.first().copied()?;
        if b == 0 {
            return Some(String::from_utf8_lossy(&bytes).into_owned());
        }
        bytes.push(b);
        at = at.wrapping_add(1);
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Read a NUL-terminated UTF-16LE string from checked user memory (None on null page or OOB).
fn read_user_wstr(mem: &runtime::Memory, addr: u32) -> Option<String> {
    if addr < crate::guest::NULL_PAGE_END {
        return None;
    }
    let mut units = Vec::new();
    let mut at = addr;
    for _ in 0..0x1_0000usize {
        let raw = crate::guest::user_bytes(mem, at, 2)?;
        let pair = <[u8; 2]>::try_from(raw).ok()?;
        let u = u16::from_le_bytes(pair);
        if u == 0 {
            return Some(String::from_utf16_lossy(&units));
        }
        units.push(u);
        at = at.wrapping_add(2);
    }
    Some(String::from_utf16_lossy(&units))
}

/// Write a NUL-terminated ASCII/CP-1252 or UTF-16 string into a fixed-capacity guest buffer.
fn write_fixed_str(mem: &mut runtime::Memory, addr: u32, cap_chars: usize, text: &str, wide: bool) {
    if cap_chars == 0 {
        return;
    }
    let max_chars = cap_chars.saturating_sub(1);
    if wide {
        let mut bytes: Vec<u8> = text
            .encode_utf16()
            .take(max_chars)
            .flat_map(u16::to_le_bytes)
            .collect();
        bytes.extend([0, 0]);
        crate::guest::write_user(mem, addr, &bytes);
    } else {
        let mut bytes: Vec<u8> = text
            .encode_utf16()
            .take(max_chars)
            .map(|u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
            .collect();
        bytes.push(0);
        crate::guest::write_user(mem, addr, &bytes);
    }
}

/// Shared implementation of SHGetFileInfoA and SHGetFileInfoW.
// Wine: dlls/shell32/shell32_main.c SHGetFileInfoW, SHGetFileInfoA
// provenance: wine-port dlls/shell32/shell32_main.c SHGetFileInfoW (LGPL-2.1-or-later)
fn sh_get_file_info(
    ctx: &mut Context,
    psz_path: u32,
    dw_file_attributes: u32,
    psfi: u32,
    cb_file_info: u32,
    u_flags: u32,
    wide: bool,
) -> u32 {
    const SHGFI_PIDL: u32 = 0x0000_0008;
    const SHGFI_USEFILEATTRIBUTES: u32 = 0x0000_0010;
    const SHGFI_ICON: u32 = 0x0000_0100;
    const SHGFI_DISPLAYNAME: u32 = 0x0000_0200;
    const SHGFI_TYPENAME: u32 = 0x0000_0400;
    const SHGFI_ATTRIBUTES: u32 = 0x0000_0800;
    const SHGFI_ICONLOCATION: u32 = 0x0000_1000;
    const SHGFI_EXETYPE: u32 = 0x0000_2000;
    const SHGFI_SYSICONINDEX: u32 = 0x0000_4000;
    const SHGFI_ATTR_SPECIFIED: u32 = 0x0002_0000;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
    const SFGAO_FOLDER: u32 = 0x2000_0000;
    const SFGAO_FILESYSTEM: u32 = 0x4000_0000;

    if psz_path == 0 {
        return 0;
    }
    if u_flags & SHGFI_PIDL != 0 {
        crate::faked::faked!(
            "shell32",
            "SHGetFileInfo(SHGFI_PIDL): PIDL shell namespace lookup not supported (0)"
        );
        return 0;
    }
    let Some(path) = (if wide {
        read_user_wstr(&ctx.memory, psz_path)
    } else {
        read_user_cstr(&ctx.memory, psz_path)
    }) else {
        crate::guest::bad_pointer(
            if wide {
                "SHGetFileInfoW"
            } else {
                "SHGetFileInfoA"
            },
            psz_path,
        );
        return 0;
    };
    let expected_size: u32 = if wide { 692 } else { 352 };
    let display_off: u32 = 12;
    let type_off: u32 = if wide { 12 + 260 * 2 } else { 12 + 260 };

    if psfi != 0 && cb_file_info >= expected_size {
        crate::guest::write_user(&mut ctx.memory, psfi.wrapping_add(4), &0u32.to_le_bytes());
        write_fixed_str(
            &mut ctx.memory,
            psfi.wrapping_add(display_off),
            260,
            "",
            wide,
        );
        write_fixed_str(&mut ctx.memory, psfi.wrapping_add(type_off), 80, "", wide);
    }

    if u_flags & SHGFI_EXETYPE != 0 {
        if u_flags != SHGFI_EXETYPE {
            return 0;
        }
        let host_path = crate::kernel32::resolve_path(&path);
        let Ok(bytes) = host::fs::read(&host_path) else {
            return 0;
        };
        if bytes.get(0..2) == Some(b"MZ") {
            let pe_off = bytes
                .get(0x3c..0x40)
                .and_then(|s| <[u8; 4]>::try_from(s).ok())
                .map(u32::from_le_bytes)
                .unwrap_or(0) as usize;
            if bytes.get(pe_off..pe_off.saturating_add(4)) == Some(b"PE\0\0") {
                return 0x0000_4550; // PE executable
            }
            return 0x0000_5a4d; // DOS MZ executable
        }
        return 0;
    }

    if psfi == 0 || cb_file_info < expected_size {
        return 0;
    }
    if crate::guest::user_bytes(&ctx.memory, psfi, expected_size as usize).is_none() {
        return 0;
    }

    let is_dir = if u_flags & SHGFI_USEFILEATTRIBUTES != 0 {
        dw_file_attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    } else {
        let host_path = crate::kernel32::resolve_path(&path);
        if !host::fs::exists(&host_path) {
            return 0;
        }
        host::fs::is_dir(&host_path)
    };

    if u_flags & SHGFI_ATTRIBUTES != 0 {
        let mut attrs = SFGAO_FILESYSTEM | if is_dir { SFGAO_FOLDER } else { 0 };
        if u_flags & SHGFI_ATTR_SPECIFIED != 0
            && let Some(mask_bytes) = crate::guest::user_bytes(&ctx.memory, psfi.wrapping_add(8), 4)
            && let Ok(arr) = <[u8; 4]>::try_from(mask_bytes)
        {
            attrs &= u32::from_le_bytes(arr);
        }
        crate::guest::write_user(&mut ctx.memory, psfi.wrapping_add(8), &attrs.to_le_bytes());
    }

    if u_flags & SHGFI_DISPLAYNAME != 0 {
        let trimmed = path.trim_end_matches(['\\', '/']);
        let name = trimmed
            .rsplit(['\\', '/'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(&path);
        write_fixed_str(
            &mut ctx.memory,
            psfi.wrapping_add(display_off),
            260,
            name,
            wide,
        );
    }

    if u_flags & SHGFI_TYPENAME != 0 {
        let type_name = if is_dir {
            "File Folder".to_string()
        } else {
            let trimmed = path.trim_end_matches(['\\', '/']);
            let base = trimmed.rsplit(['\\', '/']).next().unwrap_or("");
            match base.rsplit_once('.') {
                Some((_, ext)) if !ext.is_empty() => format!("{} File", ext.to_ascii_uppercase()),
                _ => "File".to_string(),
            }
        };
        write_fixed_str(
            &mut ctx.memory,
            psfi.wrapping_add(type_off),
            80,
            &type_name,
            wide,
        );
    }

    if u_flags & SHGFI_ICON != 0 {
        let icon = crate::user32::LoadIconA(ctx, 0, crate::Ptr::new(32512));
        crate::guest::write_user(&mut ctx.memory, psfi, &icon.to_le_bytes());
        crate::faked::faked!(
            "shell32",
            "SHGetFileInfo(SHGFI_ICON): returns stand-in application icon handle"
        );
    }

    if u_flags & SHGFI_SYSICONINDEX != 0 {
        crate::guest::write_user(&mut ctx.memory, psfi.wrapping_add(4), &0u32.to_le_bytes());
        crate::faked::faked!(
            "shell32",
            "SHGetFileInfo(SHGFI_SYSICONINDEX): no system image list (returns stand-in handle 1)"
        );
    }

    if u_flags & SHGFI_ICONLOCATION != 0 {
        crate::faked::faked!(
            "shell32",
            "SHGetFileInfo(SHGFI_ICONLOCATION): icon location path not populated"
        );
    }

    1
}

/// SHGetFileInfo for a 64-bit program, whose SHFILEINFO has an 8-byte hIcon: the members after
/// it are 4 bytes further on, and the whole is 360 (A) or 696 (W) bytes. The work is done on a
/// 32-bit SHFILEINFO holding the program's values, and the members it changed are copied back.
/// Recording: gdi32/testdata/layouts3.w64.wine.txt, "SHFILEINFOA", "SHFILEINFOW".
fn sh_get_file_info64(
    ctx: &mut Context,
    path: u32,
    attributes: u32,
    psfi: u32,
    cb: u32,
    flags: u32,
    wide: bool,
) -> u32 {
    if psfi == 0 {
        return sh_get_file_info(ctx, path, attributes, psfi, cb, flags, wide);
    }
    // sizeof in a 64-bit and a 32-bit program, and szTypeName's place in the latter.
    let (size64, size32, type_at): (u32, u32, usize) = if wide {
        (696, 692, 532)
    } else {
        (360, 352, 272)
    };
    // The null page is refused, as for a 32-bit program.
    let Some(theirs) = crate::guest::user_bytes(&ctx.memory, psfi, size64 as usize) else {
        crate::guest::bad_pointer("SHGetFileInfo", psfi);
        return 0;
    };
    let mut before = theirs.get(..4).unwrap_or_default().to_vec();
    before.extend_from_slice(
        theirs
            .get(8..(size32 as usize).saturating_add(4))
            .unwrap_or_default(),
    );
    // With SHGFI_ICON hIcon is an output: from zero, an icon given is a change, whose 8 bytes are
    // written even where the program's low half already held it.
    const SHGFI_ICON: u32 = 0x100;
    if flags & SHGFI_ICON != 0 {
        before.iter_mut().take(4).for_each(|b| *b = 0);
    }
    let Some(scratch) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, size32)
    else {
        return 0;
    };
    let mut ret = 0;
    if crate::guest::write_bytes(&mut ctx.memory, scratch, &before) {
        let cb32 = if cb >= size64 {
            size32
        } else {
            cb.min(size32.saturating_sub(1))
        };
        ret = sh_get_file_info(ctx, path, attributes, scratch, cb32, flags, wide);
        let after = crate::guest::bytes(&ctx.memory, scratch, size32 as usize)
            .unwrap_or_default()
            .to_vec();
        // hIcon (8 bytes there), iIcon, dwAttributes, szDisplayName, szTypeName.
        for (from, to) in [
            (0, 4),
            (4, 8),
            (8, 12),
            (12, type_at),
            (type_at, size32 as usize),
        ] {
            let new = after.get(from..to).unwrap_or_default();
            if new.is_empty() || before.get(from..to) == Some(new) {
                continue;
            }
            let mut new = new.to_vec();
            let at = if from == 0 {
                new.resize(8, 0);
                0
            } else {
                (from as u32).saturating_add(4)
            };
            crate::guest::write_bytes(&mut ctx.memory, psfi.wrapping_add(at), &new);
        }
    }
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, scratch);
    ret
}

// Wine: dlls/shell32/shell32_main.c SHGetFileInfoA
#[win32_derive::dllexport]
pub fn SHGetFileInfoA(
    ctx: &mut Context,
    pszPath: u32,
    dwFileAttributes: u32,
    psfi: u32,
    cbFileInfo: u32,
    uFlags: u32,
) -> u32 {
    let get = if ctx.cpu.long_mode() {
        sh_get_file_info64
    } else {
        sh_get_file_info
    };
    get(
        ctx,
        pszPath,
        dwFileAttributes,
        psfi,
        cbFileInfo,
        uFlags,
        false,
    )
}

// Wine: dlls/shell32/shell32_main.c SHGetFileInfoW
#[win32_derive::dllexport]
pub fn SHGetFileInfoW(
    ctx: &mut Context,
    pszPath: u32,
    dwFileAttributes: u32,
    psfi: u32,
    cbFileInfo: u32,
    uFlags: u32,
) -> u32 {
    let get = if ctx.cpu.long_mode() {
        sh_get_file_info64
    } else {
        sh_get_file_info
    };
    get(
        ctx,
        pszPath,
        dwFileAttributes,
        psfi,
        cbFileInfo,
        uFlags,
        true,
    )
}

/// Shared implementation of ExtractIconA/W.
// Wine: dlls/shell32/shell32_main.c ExtractIconW
fn extract_icon(ctx: &mut Context, _h_inst: u32, path: &str, icon_index: u32) -> HICON {
    if path.is_empty() {
        return 0;
    }
    let host_path = crate::kernel32::resolve_path(path);
    if !host::fs::exists(&host_path) {
        return 0;
    }
    if icon_index == u32::MAX {
        crate::faked::faked!(
            "shell32",
            "ExtractIcon(-1): reports 1 stand-in icon for existing file without parsing PE icon resources"
        );
        return 1;
    }
    if icon_index == 0 {
        crate::faked::faked!(
            "shell32",
            "ExtractIcon: returns stand-in application icon for existing file"
        );
        return crate::user32::LoadIconA(ctx, 0, crate::Ptr::new(32512));
    }
    0
}

// Wine: dlls/shell32/shell32_main.c ExtractIconA
#[win32_derive::dllexport]
pub fn ExtractIconA(ctx: &mut Context, hInst: u32, pszExeFileName: u32, nIconIndex: u32) -> HICON {
    if pszExeFileName == 0 {
        return 0;
    }
    let Some(path) = read_user_cstr(&ctx.memory, pszExeFileName) else {
        crate::guest::bad_pointer("ExtractIconA", pszExeFileName);
        return 0;
    };
    extract_icon(ctx, hInst, &path, nIconIndex)
}

// Wine: dlls/shell32/shell32_main.c ExtractIconW
#[win32_derive::dllexport]
pub fn ExtractIconW(ctx: &mut Context, hInst: u32, pszExeFileName: u32, nIconIndex: u32) -> HICON {
    if pszExeFileName == 0 {
        return 0;
    }
    let Some(path) = read_user_wstr(&ctx.memory, pszExeFileName) else {
        crate::guest::bad_pointer("ExtractIconW", pszExeFileName);
        return 0;
    };
    extract_icon(ctx, hInst, &path, nIconIndex)
}

/// Shell_NotifyIconA: as Shell_NotifyIconW.
// Wine: dlls/shell32/systray.c Shell_NotifyIconA (converts and calls Shell_NotifyIconW)
#[win32_derive::dllexport]
pub fn Shell_NotifyIconA(ctx: &mut Context, dwMessage: u32, lpData: u32) -> bool {
    Shell_NotifyIconW(ctx, dwMessage, lpData)
}

/// Shell_NotifyIconW: there is no taskbar notification area (a tray icon means nothing in a
/// browser tab), so it fails as Wine's does without a tray window: FALSE, last error E_FAIL.
/// Windows has a tray: faked.
// Wine: dlls/shell32/systray.c Shell_NotifyIconW (no "Shell_TrayWnd": SetLastError(E_FAIL))
#[win32_derive::dllexport]
pub fn Shell_NotifyIconW(_ctx: &mut Context, _dwMessage: u32, _lpData: u32) -> bool {
    crate::faked::faked!("shell32", "Shell_NotifyIcon: no notification area (FALSE)");
    crate::kernel32::set_last_error(0x8000_4005); // E_FAIL
    false
}

/// Create `path` (C:\...) and its parents in the guest's tree.
fn create_dirs(path: &str) {
    let mut prefix = String::from("C:");
    for part in path[3..].split('\\') {
        prefix = format!("{prefix}\\{part}");
        let host_path = crate::kernel32::resolve_path(&prefix);
        if !host::fs::exists(&host_path) {
            if let Err(err) = host::fs::create_dir(&host_path) {
                log::warn!("creating {prefix}: {err}");
            }
        }
    }
}

const S_FALSE: u32 = 1;
const E_INVALIDARG: u32 = 0x8007_0057;
/// The user's profile directory.
const PROFILE: &str = "C:\\Users\\Player";

/// What a CSIDL names.
enum Folder {
    Path(String),
    /// A folder with no file system path (S_FALSE and an empty path under Wine).
    Virtual,
}

/// The folder of each CSIDL as Wine 12 answers SHGetFolderPathA (deusex-web
/// tools/wineprobe/shfolder_csidl.wine.txt), the user's profile at PROFILE; None for a CSIDL that
/// isn't one (E_INVALIDARG). Issue 1123: only three were known, the rest refused.
// provenance: wine-data/fact dlls/shell32/shellpath.c CSIDL_Data (folder paths, as Wine 12 reports them)
fn csidl_folder(csidl: u32) -> Option<Folder> {
    let profile = |rel: &str| {
        if rel.is_empty() {
            PROFILE.to_string()
        } else {
            format!("{PROFILE}\\{rel}")
        }
    };
    let roaming = |rel: &str| profile(&format!("AppData\\Roaming\\Microsoft\\Windows\\{rel}"));
    let local = |rel: &str| profile(&format!("AppData\\Local\\Microsoft\\Windows\\{rel}"));
    let fixed = |p: &str| p.to_string();
    // The Windows and system folders are kernel32's (GetWindowsDirectory, GetSystemDirectory), as
    // on Windows where both read the same place; Wine's prefix (C:\windows, ...\system32) differs.
    let windows = |rel: &str| format!("{}{rel}", crate::kernel32::WINDOWS_DIR);
    let system = |rel: &str| format!("{}{rel}", crate::kernel32::SYSTEM_DIR);
    let path = match csidl {
        0x00 | 0x10 => profile("Desktop"),
        0x02 => roaming("Start Menu\\Programs"),
        0x03 => system("\\::{21EC2020-3AEA-1069-A2DD-08002B30309D}"),
        0x04 | 0x25 => system(""),
        0x05 => profile("Documents"),
        0x06 | 0x1f => profile("Favorites"),
        0x07 => roaming("Start Menu\\Programs\\StartUp"),
        0x08 => roaming("Recent"),
        0x09 => roaming("SendTo"),
        0x0b => roaming("Start Menu"),
        0x0d => profile("Music"),
        0x0e => profile("Videos"),
        0x13 => roaming("Network Shortcuts"),
        0x14 => windows("\\Fonts"),
        0x15 => roaming("Templates"),
        0x16 => fixed("C:\\ProgramData\\Microsoft\\Windows\\Start Menu"),
        0x17 => fixed("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs"),
        0x18 => fixed("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\StartUp"),
        0x19 => fixed("C:\\users\\Public\\Desktop"),
        0x1a => profile("AppData\\Roaming"),
        0x1b => roaming("Printer Shortcuts"),
        0x1c => profile("AppData\\Local"),
        0x1d | 0x1e | 0x39 => return Some(Folder::Virtual),
        0x20 => local("INetCache"),
        0x21 => local("INetCookies"),
        0x22 => local("History"),
        0x23 => fixed("C:\\ProgramData"),
        0x24 => windows(""),
        // A 32-bit Windows' tree, as 0x29 (Wine's WoW64 prefix: "Program Files (x86)").
        0x26 | 0x2a => fixed("C:\\Program Files"),
        0x27 => profile("Pictures"),
        0x28 => profile(""),
        // CSIDL_SYSTEMX86: the system folder of a 32-bit Windows (Wine's WoW64 prefix: syswow64).
        0x29 => system(""),
        0x2b | 0x2c => fixed("C:\\Program Files\\Common Files"),
        0x2d => fixed("C:\\ProgramData\\Microsoft\\Windows\\Templates"),
        0x2e => fixed("C:\\users\\Public\\Documents"),
        0x2f => {
            fixed("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Administrative Tools")
        }
        0x30 => roaming("Start Menu\\Programs\\Administrative Tools"),
        0x35 => fixed("C:\\users\\Public\\Music"),
        0x36 => fixed("C:\\users\\Public\\Pictures"),
        0x37 => fixed("C:\\users\\Public\\Videos"),
        0x38 => windows("\\Resources"),
        0x3a => fixed("C:\\ProgramData\\OEM Links"),
        0x3b => local("Burn\\Burn"),
        _ => return None,
    };
    Some(Folder::Path(path))
}

/// SHGetFolderPathA (shell32, and shfolder.dll's for older programs: Halo): the CSIDL's folder
/// (csidl_folder), created with CSIDL_FLAG_CREATE. The buffer is emptied first, so a failure
/// leaves "" (Wine: SHGetFolderPathAndSubDirW empties it before anything else).
// Wine: dlls/shell32/shellpath.c SHGetFolderPathA (SHGetFolderPathAndSubDirW's folders)
#[win32_derive::dllexport]
pub fn SHGetFolderPathA(
    ctx: &mut Context,
    _hwnd: u32,
    csidl: u32,
    _hToken: u32,
    dwFlags: u32,
    pszPath: u32,
) -> u32 /* HRESULT */ {
    // Wine: SHGetFolderPathAndSubDirA converts the path into the buffer only when there is one
    // ("if (SUCCEEDED(hr) && pszPath)"): NULL is S_OK. WideCharToMultiByte's store into a buffer
    // outside the memory faults (guest::bad_pointer, and HRESULT_FROM_WIN32(ERROR_NOACCESS)).
    if pszPath != 0 {
        crate::guest::write_user(&mut ctx.memory, pszPath, &[0]);
    }
    // SHGFP_TYPE_CURRENT (0) or SHGFP_TYPE_DEFAULT (1); anything else E_INVALIDARG (Wine 12,
    // shfolder_flags probe: dwFlags 2 and 0x10, the buffer emptied).
    if dwFlags > 1 {
        return E_INVALIDARG;
    }
    match folder_path(csidl) {
        Ok(path) => {
            let mut text = path.into_bytes();
            text.push(0);
            if pszPath != 0 && !crate::guest::write_user(&mut ctx.memory, pszPath, &text) {
                crate::guest::bad_pointer("SHGetFolderPathA", pszPath);
                return 0x8007_03E6; // HRESULT_FROM_WIN32(ERROR_NOACCESS)
            }
            0 // S_OK
        }
        Err(hr) => hr,
    }
}

/// SHGetFolderPathW: SHGetFolderPathA's folders, as UTF-16.
// Wine: dlls/shell32/shellpath.c SHGetFolderPathW
#[win32_derive::dllexport]
pub fn SHGetFolderPathW(
    ctx: &mut Context,
    _hwnd: u32,
    csidl: u32,
    _hToken: u32,
    dwFlags: u32,
    pszPath: u32,
) -> u32 /* HRESULT */ {
    // Wine writes the path only when there is a buffer (SHGetFolderPathAndSubDirW: "if
    // (SUCCEEDED(hr) && pszPath)"), a MAX_PATH one the caller provides; emptied first.
    if pszPath != 0 {
        crate::guest::write_user(&mut ctx.memory, pszPath, &[0, 0]);
    }
    if dwFlags > 1 {
        return E_INVALIDARG;
    }
    match folder_path(csidl) {
        Ok(path) => {
            let text: Vec<u8> = path
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect();
            if pszPath != 0 && !crate::guest::write_user(&mut ctx.memory, pszPath, &text) {
                crate::guest::bad_pointer("SHGetFolderPathW", pszPath);
                return 0x8007_03E6; // HRESULT_FROM_WIN32(ERROR_NOACCESS)
            }
            0 // S_OK
        }
        Err(hr) => hr,
    }
}

/// The folder a CSIDL names (created with CSIDL_FLAG_CREATE), or the HRESULT for one this
/// doesn't have.
fn folder_path(csidl: u32) -> Result<String, u32> {
    let path = match csidl_folder(csidl & 0xff) {
        Some(Folder::Path(path)) => path,
        // A virtual folder has no path; Wine's S_FALSE isn't FAILED, so it goes on to the
        // verify step: only CSIDL_FLAG_DONT_VERIFY keeps S_FALSE, CSIDL_FLAG_CREATE is E_FAIL
        // and a verify of "" is ERROR_FILE_NOT_FOUND (deusex-web tools/wineprobe/shfolder_flags).
        Some(Folder::Virtual) => {
            log::warn!("SHGetFolderPath({csidl:#x}): a virtual folder, no path");
            return Err(if csidl & 0x4000 != 0 {
                S_FALSE
            } else if csidl & 0x8000 != 0 {
                0x8000_4005 // E_FAIL
            } else {
                0x8007_0002 // HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)
            });
        }
        None => {
            log::warn!("SHGetFolderPath({csidl:#x}): no such folder");
            return Err(E_INVALIDARG);
        }
    };
    if csidl & 0x8000 != 0 {
        create_dirs(&path); // CSIDL_FLAG_CREATE
    } else if csidl & 0x4000 == 0 && !host::fs::exists(&crate::kernel32::resolve_path(&path)) {
        // provenance: wine-informed dlls/shell32/shellpath.c SHGetFolderPathAndSubDirW
        // Wine (SHGetFolderPathAndSubDirW): a missing folder without CSIDL_FLAG_CREATE (or
        // CSIDL_FLAG_DONT_VERIFY) is HRESULT_FROM_WIN32(ERROR_PATH_NOT_FOUND), the path still
        // written. On Windows and in a Wine prefix these folders always exist; a game's tree may
        // lack them, so the path is answered with S_OK, reported (issue: mutation run 2026-12-08).
        crate::faked::faked!(
            kind: "differs",
            "shell32",
            "SHGetFolderPath: the folder is missing and CSIDL_FLAG_CREATE isn't given: S_OK where Wine answers ERROR_PATH_NOT_FOUND"
        );
    }
    Ok(path)
}

/// SHGetSpecialFolderPathW: SHGetFolderPathW's folder, TRUE if there is one; `fCreate` is
/// CSIDL_FLAG_CREATE.
// Wine: dlls/shell32/shellpath.c SHGetSpecialFolderPathW
#[win32_derive::dllexport]
pub fn SHGetSpecialFolderPathW(
    ctx: &mut Context,
    hwndOwner: u32,
    lpszPath: u32,
    nFolder: u32,
    fCreate: bool,
) -> bool {
    let csidl = nFolder.wrapping_add(if fCreate { 0x8000 } else { 0 });
    SHGetFolderPathW(ctx, hwndOwner, csidl, 0, 0, lpszPath) == 0
}

/// SHGetSpecialFolderPathA: as SHGetSpecialFolderPathW.
// Wine: dlls/shell32/shellpath.c SHGetSpecialFolderPathA
#[win32_derive::dllexport]
pub fn SHGetSpecialFolderPathA(
    ctx: &mut Context,
    hwndOwner: u32,
    lpszPath: u32,
    nFolder: u32,
    fCreate: bool,
) -> bool {
    let csidl = nFolder.wrapping_add(if fCreate { 0x8000 } else { 0 });
    SHGetFolderPathA(ctx, hwndOwner, csidl, 0, 0, lpszPath) == 0
}

/// The user's known folders, as directories of C:\Users\Player (created with KF_FLAG_CREATE).
/// The path is returned in memory the caller frees with CoTaskMemFree (the process heap here).
// Wine: dlls/shell32/shellpath.c SHGetKnownFolderPath (its KNOWNFOLDER table is much larger)
#[win32_derive::dllexport]
pub fn SHGetKnownFolderPath(
    ctx: &mut Context,
    rfid: u32,
    dwFlags: u32,
    _hToken: u32,
    ppszPath: u32,
) -> u32 /* HRESULT */ {
    let Some(guid) = crate::guest::bytes(&ctx.memory, rfid, 16).map(<[u8]>::to_vec) else {
        crate::guest::bad_pointer("SHGetKnownFolderPath", rfid);
        return 0x80070057; // E_INVALIDARG
    };
    let data1 = ctx.memory.read::<u32>(rfid);
    let dir = match data1 {
        0x4c5c32ff => "Saved Games",      // FOLDERID_SavedGames
        0xfdd39ad0 => "Documents",        // FOLDERID_Documents
        0xf1b32785 => "AppData\\Local",   // FOLDERID_LocalAppData
        0x3eb685db => "AppData\\Roaming", // FOLDERID_RoamingAppData
        _ => {
            log::warn!("SHGetKnownFolderPath({guid:02x?}): unknown folder");
            crate::faked::faked!(
                "shell32",
                "SHGetKnownFolderPath: a folder other than Saved Games, Documents, Local and Roaming AppData is ERROR_FILE_NOT_FOUND (Wine knows them all)"
            );
            crate::guest::write_ptr(ctx, ppszPath, 0);
            return 0x80070002; // HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)
        }
    };
    let path = format!("C:\\Users\\Player\\{dir}");
    if dwFlags & 0x8000 != 0 {
        create_dirs(&path); // KF_FLAG_CREATE
    }
    let units: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    // Issue 1120: a heap that can't give the string is E_OUTOFMEMORY (and a NULL path), as
    // Wine's CoTaskMemAlloc failing, not a panic.
    let Some(buf) = u32::try_from(bytes.len()).ok().and_then(|n| {
        crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, n)
    }) else {
        crate::guest::write_ptr(ctx, ppszPath, 0);
        return 0x8007_000e; // E_OUTOFMEMORY
    };
    crate::guest::write_bytes(&mut ctx.memory, buf, &bytes);
    crate::guest::write_ptr(ctx, ppszPath, buf.into());
    0 // S_OK
}

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

/// ExtractIconExA and ExtractIconExW. The file is looked for as SearchPath does; one that isn't
/// there is UINT_MAX (ERROR_FILE_NOT_FOUND), a directory has no icons (ERROR_PATH_NOT_FOUND):
/// Wine run extracticon.c. A file stands for one icon, the application icon, as its resources
/// aren't read; it counts once with both arrays too (our choice: Wine counts 2).
// Microsoft: ExtractIconExW, "Return value"
// provenance: wine-informed dlls/shell32/iconcache.c ExtractIconExW
fn extract_icon_ex(
    ctx: &mut Context,
    path: &str,
    n_icon_index: i32,
    phicon_large: u32,
    phicon_small: u32,
    n_icons: u32,
) -> u32 {
    if path.is_empty() {
        return 0;
    }
    let arrays = [phicon_large, phicon_small];
    let count_only = arrays == [0, 0];
    if n_icons != 0 {
        for array in arrays.into_iter().filter(|&a| a != 0) {
            if !crate::guest::write_ptr(ctx, array, 0) {
                crate::guest::bad_pointer("ExtractIconEx", array);
                return 0;
            }
        }
    }
    let Some(found) = crate::kernel32::search_path(None, path, None) else {
        crate::kernel32::set_last_error(2); // ERROR_FILE_NOT_FOUND
        return u32::MAX;
    };
    if is_directory(&found) {
        crate::kernel32::set_last_error(3); // ERROR_PATH_NOT_FOUND
        return 0;
    }
    if n_icon_index == -1 && count_only {
        crate::faked::faked!(
            "shell32",
            "ExtractIconEx(-1): reports 1 stand-in icon for existing file without parsing PE icon resources"
        );
        return 1;
    }
    if n_icons == 0 || count_only {
        return 0;
    }
    if n_icon_index > 0 {
        crate::faked::faked!(
            "shell32",
            "ExtractIconEx: no icon for an index above 0 (the file's icon resources aren't read)"
        );
        return 0;
    }
    if n_icons > 1 {
        crate::faked::faked!(
            "shell32",
            "ExtractIconEx: one icon for nIcons above 1 (the file's icon resources aren't read)"
        );
    }
    crate::faked::faked!(
        "shell32",
        "ExtractIconEx: returns stand-in application icon handle for existing file"
    );
    let icon = crate::user32::LoadIconA(ctx, 0, crate::Ptr::new(32512));
    for array in arrays.into_iter().filter(|&a| a != 0) {
        crate::guest::write_ptr(ctx, array, icon.into());
    }
    1
}

/// Whether a guest path names a directory.
fn is_directory(path: &str) -> bool {
    let attributes = crate::kernel32::file_attributes(path);
    attributes != u32::MAX && attributes & 0x10 != 0 // FILE_ATTRIBUTE_DIRECTORY
}

/// ExtractIconExW: extracts large and/or small icons from an executable, DLL, or icon file.
// Source: Wine run extracticon.c; Microsoft, ExtractIconExW.
// provenance: wine-informed dlls/shell32/iconcache.c ExtractIconExW
// Wine: dlls/shell32/iconcache.c ExtractIconExW
#[win32_derive::dllexport]
pub fn ExtractIconExW(
    ctx: &mut Context,
    lpszFile: u32,
    nIconIndex: i32,
    phiconLarge: u32,
    phiconSmall: u32,
    nIcons: u32,
) -> u32 {
    if lpszFile == 0 {
        return 0;
    }
    let Some(path) = read_user_wstr(&ctx.memory, lpszFile) else {
        crate::guest::bad_pointer("ExtractIconExW", lpszFile);
        return 0;
    };
    extract_icon_ex(ctx, &path, nIconIndex, phiconLarge, phiconSmall, nIcons)
}

/// ExtractIconExA: ANSI counterpart to `ExtractIconExW`.
// Source: Wine run extracticon.c; Microsoft, ExtractIconExW.
// provenance: wine-informed dlls/shell32/iconcache.c ExtractIconExA
// Wine: dlls/shell32/iconcache.c ExtractIconExA
#[win32_derive::dllexport]
pub fn ExtractIconExA(
    ctx: &mut Context,
    lpszFile: u32,
    nIconIndex: i32,
    phiconLarge: u32,
    phiconSmall: u32,
    nIcons: u32,
) -> u32 {
    if lpszFile == 0 {
        return 0;
    }
    let Some(path) = read_user_cstr(&ctx.memory, lpszFile) else {
        crate::guest::bad_pointer("ExtractIconExA", lpszFile);
        return 0;
    };
    extract_icon_ex(ctx, &path, nIconIndex, phiconLarge, phiconSmall, nIcons)
}

/// Where FindExecutable's file is, in full. A name with a directory is looked for there and nowhere
/// else (a relative one from `base`), any other in `base`, the system and Windows directories and
/// PATH's; the program's own directory isn't searched. A name without an extension is tried with
/// .pif, .com, .exe, .bat, .lnk and .cmd in each directory in turn, and as it is only when no
/// directory has any of those.
// Source: Wine runs shell32_find_executable.c (shell32/testdata/find_executable.wine.txt), shellfind.c,
// shellfind2.c and shellfind3.c (Microsoft names no order)
fn locate_program(name: &str, base: &str) -> Option<String> {
    let inside = |dir: &str| format!("{}\\{name}", dir.trim_end_matches(['\\', '/']));
    let is_rooted = name.starts_with(['\\', '/']) || name.as_bytes().get(1) == Some(&b':');
    let places: Vec<String> = if is_rooted {
        vec![name.to_string()]
    } else if name.contains(['\\', '/']) {
        vec![inside(base)]
    } else {
        std::iter::once(inside(base))
            .chain(
                crate::kernel32::system_search_path()
                    .iter()
                    .map(|dir| inside(dir)),
            )
            .collect()
    };
    let first_with = |extensions: &[&str]| {
        places.iter().find_map(|place| {
            extensions.iter().find_map(|ext| {
                let candidate = crate::kernel32::full_path(&format!("{place}{ext}"));
                (crate::kernel32::file_attributes(&candidate) != u32::MAX).then_some(candidate)
            })
        })
    };
    let last = name.rsplit(['\\', '/']).next().unwrap_or(name);
    if last.is_empty() || last.contains('.') {
        return first_with(&[""]);
    }
    first_with(&[".pif", ".com", ".exe", ".bat", ".lnk", ".cmd"]).or_else(|| first_with(&[""]))
}

/// FindExecutableA and FindExecutableW: the full path of a program, or SE_ERR_NOASSOC for a file
/// of another type or a directory.
// Source: Wine test dlls/shell32/tests/shlexec.c test_find_executable; Wine run shellfind.c
// provenance: wine-informed dlls/shell32/shlexec.c FindExecutableW
fn find_executable(
    ctx: &mut Context,
    file: Option<String>,
    dir: Option<String>,
    lp_result: u32,
    wide: bool,
) -> u32 {
    const SE_ERR_FNF: u32 = 2;
    const SE_ERR_NOASSOC: u32 = 31;
    const SUCCESS_HINSTANCE: u32 = 42;

    if lp_result != 0 {
        write_fixed_str(&mut ctx.memory, lp_result, 260, "", wide);
    }
    let Some(file) = file.filter(|f| !f.is_empty() && lp_result != 0) else {
        return SE_ERR_FNF;
    };
    // The directory given stands in for the current one if it is there.
    let base = dir
        .filter(|d| !d.is_empty() && is_directory(d))
        .unwrap_or_else(|| ".".to_string());
    let Some(found) = locate_program(&file, &base) else {
        return SE_ERR_FNF;
    };
    if is_directory(&found) {
        return SE_ERR_NOASSOC;
    }
    let is_program = found.rsplit_once('.').is_some_and(|(_, ext)| {
        ["exe", "com", "bat", "cmd", "pif", "scr"]
            .iter()
            .any(|program| ext.eq_ignore_ascii_case(program))
    });
    if is_program {
        write_fixed_str(&mut ctx.memory, lp_result, 260, &found, wide);
        return SUCCESS_HINSTANCE;
    }
    crate::faked::faked!(
        "shell32",
        "FindExecutable: no shell file-type associations registered (SE_ERR_NOASSOC)"
    );
    SE_ERR_NOASSOC
}

/// FindExecutableA: resolves the executable associated with `lpFile`.
// Source: Wine test dlls/shell32/tests/shlexec.c test_find_executable; Wine run shellfind.c.
// provenance: wine-informed dlls/shell32/shlexec.c FindExecutableA
// Wine: dlls/shell32/shlexec.c FindExecutableA
#[win32_derive::dllexport]
pub fn FindExecutableA(ctx: &mut Context, lpFile: u32, lpDirectory: u32, lpResult: u32) -> u32 {
    let file = if lpFile != 0 {
        let Some(s) = read_user_cstr(&ctx.memory, lpFile) else {
            crate::guest::bad_pointer("FindExecutableA", lpFile);
            return 2;
        };
        Some(s)
    } else {
        None
    };
    let dir = if lpDirectory != 0 {
        read_user_cstr(&ctx.memory, lpDirectory)
    } else {
        None
    };
    find_executable(ctx, file, dir, lpResult, false)
}

/// FindExecutableW: wide counterpart to `FindExecutableA`.
// Source: Wine test dlls/shell32/tests/shlexec.c test_find_executable; Wine run shellfind.c.
// provenance: wine-informed dlls/shell32/shlexec.c FindExecutableW
// Wine: dlls/shell32/shlexec.c FindExecutableW
#[win32_derive::dllexport]
pub fn FindExecutableW(ctx: &mut Context, lpFile: u32, lpDirectory: u32, lpResult: u32) -> u32 {
    let file = if lpFile != 0 {
        let Some(s) = read_user_wstr(&ctx.memory, lpFile) else {
            crate::guest::bad_pointer("FindExecutableW", lpFile);
            return 2;
        };
        Some(s)
    } else {
        None
    };
    let dir = if lpDirectory != 0 {
        read_user_wstr(&ctx.memory, lpDirectory)
    } else {
        None
    };
    find_executable(ctx, file, dir, lpResult, true)
}

/// SHBrowseForFolderA: NULL, the answer when the user cancels the folder browser. Wine shows
/// its folder-browser dialog; there is no shell namespace to browse here, so the dialog is
/// refused as if cancelled (CryScriptSystem.dll imports it).
// Wine: dlls/shell32/brsfolder.c SHBrowseForFolderA -> SHBrowseForFolderW (NULL when cancelled)
#[win32_derive::dllexport]
pub fn SHBrowseForFolderA(_ctx: &mut Context, lpbi: u32) -> u32 {
    let _ = lpbi;
    crate::faked::faked!(
        "shell32",
        "SHBrowseForFolderA: NULL as if cancelled (no folder-browser dialog or shell namespace here)"
    );
    0
}

#[cfg(test)]
#[path = "shell32_browse_tests.rs"]
mod browse_tests;

#[cfg(test)]
mod tests_w64;

#[cfg(test)]
mod tests_w64_review1;

/// Tag placed inside `SHITEMID::abID` by `SHGetSpecialFolderLocation` so `SHGetPathFromIDList*`
/// can decode the file-system path cleanly while still being a valid `ITEMIDLIST` terminated by a
/// zero `cb` word and freed via `IMalloc::Free` / `CoTaskMemFree`.
const PIDL_MAGIC: &[u8; 4] = b"THSP";

/// SHGetMalloc: returns the shell task allocator (`IMalloc`) via `ole32::CoGetMalloc`.
// provenance: wine-informed dlls/shell32/shellole.c SHGetMalloc
// Wine: dlls/shell32/shellole.c SHGetMalloc (CoGetMalloc(MEMCTX_TASK, lpmal))
#[win32_derive::dllexport]
pub fn SHGetMalloc(ctx: &mut Context, ppMalloc: u32) -> u32 {
    crate::ole32::CoGetMalloc(ctx, 1 /* MEMCTX_TASK */, ppMalloc)
}

/// SHGetDesktopFolder: E_NOTIMPL and a NULL folder; there is no shell namespace here.
// provenance: clean (Microsoft's SHGetDesktopFolder page: an HRESULT; ppshf receives the folder)
#[win32_derive::dllexport]
pub fn SHGetDesktopFolder(ctx: &mut Context, ppshf: u32) -> u32 {
    const E_NOTIMPL: u32 = 0x8000_4001;
    crate::faked::faked!(
        "shell32",
        "SHGetDesktopFolder: E_NOTIMPL, no desktop folder object (no shell namespace here)"
    );
    if ppshf != 0 && !crate::guest::write_ptr(ctx, ppshf, 0) {
        crate::guest::bad_pointer("SHGetDesktopFolder", ppshf);
    }
    E_NOTIMPL
}

/// The item list of a folder that isn't part of the file system: its GUID's item, for the control
/// panel and the printers after My Computer's. None for any other CSIDL.
///
/// An item is its size (20), a type, a zero byte and the GUID; an empty item ends the list (Wine
/// run shellfind2.c). The types are PT_GUID and PT_SHELLEXT of Wine test
/// dlls/shell32/tests/shellpath.c (test_PidlTypes), the GUIDs the CLSID_* of include/shlguid.h.
fn virtual_item_list(csidl: u32) -> Option<Vec<u8>> {
    const PT_GUID: u8 = 0x1f;
    const PT_SHELLEXT: u8 = 0x2e;
    const MY_COMPUTER: (u8, u128) = (PT_GUID, 0x20d04fe0_3aea_1069_a2d8_08002b30309d);
    let internet = (PT_GUID, 0x871c5380_42a0_1069_a2ea_08002b30309d);
    let control_panel = (PT_SHELLEXT, 0x21ec2020_3aea_1069_a2dd_08002b30309d);
    let printers = (PT_SHELLEXT, 0x2227a280_3aea_1069_a2de_08002b30309d);
    let recycle_bin = (PT_GUID, 0x645ff040_5081_101b_9f08_00aa002f954e);
    let network = (PT_GUID, 0x208d2c60_3aea_1069_a2d7_08002b30309d);
    let items = match csidl {
        0x01 => vec![internet],                   // CSIDL_INTERNET
        0x03 => vec![MY_COMPUTER, control_panel], // CSIDL_CONTROLS
        0x04 => vec![MY_COMPUTER, printers],      // CSIDL_PRINTERS
        0x0a => vec![recycle_bin],                // CSIDL_BITBUCKET
        0x11 => vec![MY_COMPUTER],                // CSIDL_DRIVES
        0x12 => vec![network],                    // CSIDL_NETWORK
        _ => return None,
    };
    let mut list = Vec::new();
    for (kind, guid) in items {
        list.extend_from_slice(&[20, 0, kind, 0]);
        // In memory a GUID's first three groups are little-endian.
        list.extend_from_slice(&((guid >> 96) as u32).to_le_bytes());
        list.extend_from_slice(&((guid >> 80) as u16).to_le_bytes());
        list.extend_from_slice(&((guid >> 64) as u16).to_le_bytes());
        list.extend_from_slice(&(guid as u64).to_be_bytes());
    }
    list.extend_from_slice(&[0, 0]);
    Some(list)
}

/// Whether the item list at `pidl` is one that `virtual_item_list` makes.
fn is_virtual_item_list(mem: &runtime::Memory, pidl: u32) -> bool {
    [0x01, 0x03, 0x04, 0x0a, 0x11, 0x12]
        .into_iter()
        .filter_map(virtual_item_list)
        .any(|list| crate::guest::user_bytes(mem, pidl, list.len()) == Some(&list[..]))
}

/// SHGetSpecialFolderLocation: the folder's item list, freed with CoTaskMemFree. A folder that is
/// no directory (My Computer, the recycle bin, ...) has one too; CSIDL_ALTSTARTUP,
/// CSIDL_COMMON_ALTSTARTUP and CSIDL_RESOURCES_LOCALIZED are E_FAIL (Wine run shellfind.c).
// Wine: dlls/shell32/tests/shellpath.c requiredShellValues, test_PidlTypes, test_GUIDs
// provenance: wine-informed dlls/shell32/shellpath.c SHGetSpecialFolderLocation
#[win32_derive::dllexport]
pub fn SHGetSpecialFolderLocation(
    ctx: &mut Context,
    _hwndOwner: u32,
    nFolder: i32,
    ppidl: u32,
) -> u32 {
    const E_OUTOFMEMORY: u32 = 0x8007_000e;
    if ppidl == 0 {
        return E_INVALIDARG;
    }
    if !crate::guest::write_ptr(ctx, ppidl, 0) {
        crate::guest::bad_pointer("SHGetSpecialFolderLocation", ppidl);
        return E_INVALIDARG;
    }
    let csidl = nFolder as u32;
    let pidl_bytes = match virtual_item_list(csidl & 0xff) {
        Some(list) => list,
        None => {
            let path = match csidl_folder(csidl & 0xff) {
                Some(Folder::Path(path)) => path,
                Some(Folder::Virtual) => return 0x8000_4005, // E_FAIL
                None => return E_INVALIDARG,
            };
            if csidl & 0x8000 != 0 {
                create_dirs(&path);
            }
            let item_cb = path
                .len()
                .saturating_add(PIDL_MAGIC.len())
                .saturating_add(2);
            let Ok(item_cb) = u16::try_from(item_cb) else {
                return E_INVALIDARG;
            };
            let mut list = item_cb.to_le_bytes().to_vec();
            list.extend_from_slice(PIDL_MAGIC);
            list.extend_from_slice(path.as_bytes());
            list.extend_from_slice(&[0, 0]); // terminator
            list
        }
    };
    let Ok(alloc_len) = u32::try_from(pidl_bytes.len()) else {
        return E_OUTOFMEMORY;
    };
    let buf = crate::ole32::CoTaskMemAlloc(ctx, alloc_len);
    if buf == 0 {
        return E_OUTOFMEMORY;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, buf, &pidl_bytes) {
        crate::ole32::CoTaskMemFree(ctx, buf);
        return E_OUTOFMEMORY;
    }
    let _ = crate::guest::write_ptr(ctx, ppidl, buf.into());
    0 // S_OK
}

fn sh_get_path_from_id_list(ctx: &mut Context, pidl: u32, psz_path: u32, wide: bool) -> bool {
    if psz_path != 0 {
        write_fixed_str(&mut ctx.memory, psz_path, 260, "", wide);
    }
    if pidl == 0 || psz_path == 0 {
        return false;
    }
    let Some(cb_bytes) = crate::guest::user_bytes(&ctx.memory, pidl, 2) else {
        crate::guest::bad_pointer("SHGetPathFromIDList", pidl);
        return false;
    };
    let Ok(cb_arr) = <[u8; 2]>::try_from(cb_bytes) else {
        return false;
    };
    let cb = u16::from_le_bytes(cb_arr) as usize;
    if cb == 0 {
        // Empty PIDL names the Desktop folder (Wine: dlls/shell32/pidl.c SHGetPathFromIDListA).
        write_fixed_str(
            &mut ctx.memory,
            psz_path,
            260,
            &format!("{PROFILE}\\Desktop"),
            wide,
        );
        return true;
    }
    if cb < 6 {
        return false;
    }
    let Some(item) = crate::guest::user_bytes(&ctx.memory, pidl, cb) else {
        crate::guest::bad_pointer("SHGetPathFromIDList", pidl);
        return false;
    };
    if item.get(2..6) == Some(PIDL_MAGIC.as_slice()) {
        if let Some(raw_path) = item.get(6..cb) {
            let text = String::from_utf8_lossy(raw_path).into_owned();
            write_fixed_str(&mut ctx.memory, psz_path, 260, &text, wide);
            return true;
        }
        return false;
    }
    if is_virtual_item_list(&ctx.memory, pidl) {
        // Microsoft, SHGetPathFromIDList: FALSE for a location outside the file system. (Wine run
        // shellfind.c: Wine gives "::{guid}" and TRUE for CSIDL_INTERNET and CSIDL_NETWORK.)
        return false;
    }
    crate::faked::faked!(
        "shell32",
        "SHGetPathFromIDList: unrecognized external PIDL layout (FALSE)"
    );
    false
}

/// SHGetPathFromIDListA: converts an `ITEMIDLIST` to an ANSI file-system path.
// Source: Microsoft, SHGetPathFromIDList (FALSE outside the file system).
// provenance: wine-informed dlls/shell32/pidl.c SHGetPathFromIDListA
// Wine: dlls/shell32/pidl.c SHGetPathFromIDListA
#[win32_derive::dllexport]
pub fn SHGetPathFromIDListA(ctx: &mut Context, pidl: u32, pszPath: u32) -> bool {
    sh_get_path_from_id_list(ctx, pidl, pszPath, false)
}

/// SHGetPathFromIDListW: converts an `ITEMIDLIST` to a UTF-16 file-system path.
// Source: Microsoft, SHGetPathFromIDList (FALSE outside the file system).
// provenance: wine-informed dlls/shell32/pidl.c SHGetPathFromIDListW
// Wine: dlls/shell32/pidl.c SHGetPathFromIDListW
#[win32_derive::dllexport]
pub fn SHGetPathFromIDListW(ctx: &mut Context, pidl: u32, pszPath: u32) -> bool {
    sh_get_path_from_id_list(ctx, pidl, pszPath, true)
}

// ---- drag and drop (an HDROP is a global block holding a DROPFILES)

const WS_EX_ACCEPTFILES: u32 = 0x10;
const GWL_EXSTYLE: i32 = -20;

/// The file names of the HDROP `h`: the DROPFILES' list (pFiles, fWide), each name ending at
/// its NUL, the list at an empty name. None for no block.
// provenance: wine-informed dlls/shell32/shellole.c DragQueryFileW
fn drop_names(ctx: &mut Context, h: u32) -> Option<Vec<Vec<u16>>> {
    let base = crate::kernel32::GlobalLock(ctx, h);
    if base == 0 {
        return None;
    }
    let files = ctx.memory.read::<u32>(base);
    let wide = ctx.memory.read::<u32>(base.wrapping_add(16)) != 0;
    let mut at = base.wrapping_add(files);
    let mut names = Vec::new();
    loop {
        let name: Vec<u16> = if wide {
            ctx.memory.read_wstr(at).into_vec()
        } else {
            ctx.memory
                .read_cstr(at)
                .iter()
                .map(|&b| crate::kernel32::cp1252_to_unicode(b))
                .collect()
        };
        if name.is_empty() {
            break;
        }
        let units = u32::try_from(name.len()).ok()?.checked_add(1)?;
        at = at.wrapping_add(if wide { units.wrapping_mul(2) } else { units });
        names.push(name);
    }
    crate::kernel32::GlobalUnlock(ctx, h);
    Some(names)
}

/// DragQueryFile's choice: the count for 0xFFFFFFFF, else the name at `index` (None past the
/// last: 0, the buffer untouched).
fn drop_name(ctx: &mut Context, h: u32, index: u32) -> Result<Vec<u16>, u32> {
    let names = drop_names(ctx, h).ok_or(0u32)?;
    if index == u32::MAX {
        return Err(u32::try_from(names.len()).unwrap_or(u32::MAX));
    }
    names.into_iter().nth(index as usize).ok_or(0)
}

/// DragQueryFileW: the count (index 0xFFFFFFFF), a name's length (no buffer), or the name
/// copied as lstrcpynW and the characters copied.
// provenance: wine-informed dlls/shell32/shellole.c DragQueryFileW
// Wine: dlls/shell32/shellole.c DragQueryFileW (expected values: deusex-web tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn DragQueryFileW(ctx: &mut Context, hDrop: u32, iFile: u32, lpszFile: u32, cch: u32) -> u32 {
    let name = match drop_name(ctx, hDrop, iFile) {
        Ok(n) => n,
        Err(n) => return n,
    };
    let len = u32::try_from(name.len()).unwrap_or(u32::MAX);
    if lpszFile == 0 || cch == 0 {
        return len;
    }
    let n = len.min(cch.saturating_sub(1));
    let mut bytes: Vec<u8> = name
        .iter()
        .take(n as usize)
        .flat_map(|u| u.to_le_bytes())
        .collect();
    bytes.extend([0, 0]);
    crate::guest::write_user(&mut ctx.memory, lpszFile, &bytes);
    n
}

/// DragQueryFileA: DragQueryFileW's name in the ANSI code page: its length without the NUL (no
/// buffer), or lstrcpynA into the buffer and min(length + 1, cch) - 1.
// provenance: wine-informed dlls/shell32/shellole.c DragQueryFileA
// Wine: dlls/shell32/shellole.c DragQueryFileA (expected values: deusex-web tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn DragQueryFileA(ctx: &mut Context, hDrop: u32, iFile: u32, lpszFile: u32, cch: u32) -> u32 {
    let name = match drop_name(ctx, hDrop, iFile) {
        Ok(n) => n,
        Err(n) => return n,
    };
    let mut ansi: Vec<u8> = name
        .iter()
        .map(|&u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
        .collect();
    let len = u32::try_from(ansi.len()).unwrap_or(u32::MAX);
    if lpszFile == 0 || cch == 0 {
        return len;
    }
    let n = len.min(cch.saturating_sub(1));
    ansi.truncate(n as usize);
    ansi.push(0);
    crate::guest::write_user(&mut ctx.memory, lpszFile, &ansi);
    n
}

/// DragFinish: the HDROP's block freed.
// provenance: wine-informed dlls/shell32/shellole.c DragFinish
// Wine: dlls/shell32/shellole.c DragFinish (GlobalFree)
#[win32_derive::dllexport]
pub fn DragFinish(ctx: &mut Context, hDrop: u32) {
    crate::kernel32::GlobalFree(ctx, crate::Ptr::new(hDrop));
}

/// DragAcceptFiles: WS_EX_ACCEPTFILES set or cleared on a window; nothing for a handle that
/// isn't one. (No files are ever dropped here: there is no host drag and drop.)
// provenance: wine-informed dlls/shell32/shellole.c DragAcceptFiles
// Wine: dlls/shell32/shellole.c DragAcceptFiles (expected values: deusex-web tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn DragAcceptFiles(ctx: &mut Context, hWnd: HWND, fAccept: bool) {
    if !crate::user32::IsWindow(ctx, hWnd) {
        return;
    }
    let style = crate::user32::GetWindowLongA(ctx, hWnd, GWL_EXSTYLE);
    let style = if fAccept {
        style | WS_EX_ACCEPTFILES
    } else {
        style & !WS_EX_ACCEPTFILES
    };
    crate::user32::SetWindowLongA(ctx, hWnd, GWL_EXSTYLE, style);
}

#[cfg(test)]
#[path = "shell32_drag_tests.rs"]
mod drag_tests;

#[cfg(test)]
mod shell_execute_tests {
    /// ShellExecuteA/W: SE_ERR_FNF (2), the refusal a faked site.
    #[test]
    fn shell_execute_refused_as_faked() {
        let mut ctx = crate::test_util::context();
        crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"http://example.invalid/\0");
        let w: Vec<u8> = "readme.txt\0"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        crate::guest::write_bytes(&mut ctx.memory, 0x2100, &w);
        let none = crate::user32::HWND::from_raw(0);
        assert_eq!(super::ShellExecuteA(&mut ctx, none, 0, 0x2000, 0, 0, 1), 2);
        assert_eq!(super::ShellExecuteW(&mut ctx, none, 0, 0x2100, 0, 0, 1), 2);
        assert!(crate::faked::snapshot().iter().any(
            |(_, area, what, _)| *area == "shell32" && what.starts_with("ShellExecute refused")
        ));
    }
}

#[cfg(test)]
#[path = "shell32_csidl_tests.rs"]
mod csidl_tests;

#[cfg(test)]
#[path = "shell32_extra_tests.rs"]
mod extra_tests;

#[cfg(test)]
#[path = "shell32_program_search_tests.rs"]
mod program_search_tests;

#[cfg(test)]
mod folder_tests {
    use super::*;

    /// Wine's dlls/shell32/tests/shellpath.c: SHGetSpecialFolderPathW gives the folder
    /// SHGetFolderPathW does, TRUE; an unknown folder is FALSE. Shell_NotifyIconW without a tray
    /// is FALSE with E_FAIL (dlls/shell32/tests/systray.c accepts it).
    #[test]
    fn special_folder_and_tray() {
        let mut ctx = crate::test_util::context();
        let out = 0x2000;
        assert!(SHGetSpecialFolderPathW(&mut ctx, 0, out, 0x1a, false)); // CSIDL_APPDATA
        let path: String = (0..)
            .map(|i| ctx.memory.read::<u16>(out + 2 * i))
            .take_while(|&u| u != 0)
            .map(|u| char::from_u32(u as u32).unwrap_or('?'))
            .collect();
        assert_eq!(path, "C:\\Users\\Player\\AppData\\Roaming");
        assert!(!SHGetSpecialFolderPathW(&mut ctx, 0, out, 0x7f, false));
        // No buffer: the folder's result, nothing written.
        assert_eq!(SHGetFolderPathW(&mut ctx, 0, 0x1c, 0, 0, 0), 0);
        assert!(!Shell_NotifyIconW(&mut ctx, 0, 0x3000));
        assert_eq!(crate::kernel32::last_error(), 0x8000_4005);
    }

    /// CSIDL_FLAG_CREATE makes the folder: afterwards CreateDirectoryA on the path fails with
    /// ERROR_ALREADY_EXISTS (Wine's dlls/shell32/tests/shellpath.c, CSIDL_FAVORITES |
    /// CSIDL_FLAG_CREATE). Found by: mutation (create_dirs could be dropped unnoticed).
    // provenance: wine-data dlls/shell32/tests/shellpath.c (CSIDL_FLAG_CREATE check)
    #[test]
    fn flag_create_makes_the_folder() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::flag_create_makes_the_folder"),
            || {
                let root =
                    std::env::temp_dir().join(format!("winapi-shfolder-{}", std::process::id()));
                std::fs::create_dir_all(&root).unwrap();
                // The initial cwd is the root of C: (kernel32 resolve_real).
                std::env::set_current_dir(&root).unwrap();
                let mut ctx = crate::test_util::context();
                let out = 0x2000;
                for i in 0..0x100 {
                    ctx.memory.write::<u8>(out + i, 0xaa);
                }
                // CSIDL_APPDATA | CSIDL_FLAG_CREATE
                assert_eq!(SHGetFolderPathA(&mut ctx, 0, 0x1a | 0x8000, 0, 0, out), 0);
                let path = ctx.memory.read_str(out);
                // A C string: terminated right after the folder's name.
                assert!(path.ends_with("\\AppData\\Roaming"), "{path}");
                assert!(
                    !crate::kernel32::CreateDirectoryA(&mut ctx, crate::Ptr::new(out), 0),
                    "{path} exists"
                );
                assert_eq!(crate::kernel32::last_error(), 183); // ERROR_ALREADY_EXISTS
                // Without CSIDL_FLAG_CREATE nothing is made (Wine creates only with the flag).
                assert_eq!(SHGetFolderPathA(&mut ctx, 0, 0x1c, 0, 0, out), 0); // CSIDL_LOCAL_APPDATA
                let local = ctx.memory.read_str(out);
                assert!(
                    !host::fs::exists(&crate::kernel32::resolve_path(&local)),
                    "{local} was created without CSIDL_FLAG_CREATE"
                );
                let _ = std::fs::remove_dir_all(&root);
            },
        );
    }

    /// SHGetFolderPathA: Wine's SHGetFolderPathAndSubDirA converts into the buffer only when
    /// there is one (NULL: S_OK); a buffer past the guest memory, or one the path runs past the
    /// end of, fails (Windows faults: guest::bad_pointer) instead of slicing past the memory.
    #[test]
    fn folder_path_a_buffers() {
        let mut ctx = crate::test_util::context();
        assert_eq!(SHGetFolderPathA(&mut ctx, 0, 0x1a, 0, 0, 0), 0);
        let end = ctx.memory.bytes.len() as u32;
        for bad in [end - 8, 0x10] {
            crate::kernel32::set_last_error(0);
            assert_eq!(SHGetFolderPathA(&mut ctx, 0, 0x1a, 0, 0, bad), 0x8007_03E6);
            assert_eq!(crate::kernel32::last_error(), 998);
        }
        assert_eq!(SHGetFolderPathA(&mut ctx, 0, 0x1a, 0, 0, 0x2000), 0);
        let want = b"C:\\Users\\Player\\AppData\\Roaming\0";
        assert_eq!(ctx.memory.read::<[u8; 32]>(0x2000), *want);
    }

    #[test]
    fn sh_get_file_info_extract_icon_and_shell_execute_ex() {
        crate::test_util::in_own_process(
            concat!(
                module_path!(),
                "::sh_get_file_info_extract_icon_and_shell_execute_ex"
            ),
            || {
                let root = std::env::temp_dir()
                    .join(format!("winapi-shell32-civ4-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&root);
                std::fs::create_dir_all(&root).unwrap();
                std::fs::write(root.join("sample.txt"), b"hello").unwrap();
                std::env::set_current_dir(&root).unwrap();

                let mut ctx = crate::test_util::context_of(0x20_0000);
                crate::kernel32::init_state(0, 0..0);
                let ctx = &mut ctx;

                // SHGetFileInfoA with SHGFI_USEFILEATTRIBUTES | DISPLAYNAME | TYPENAME | ATTRIBUTES.
                let path_a = 0x1_0000;
                let sfi_a = 0x1_1000;
                crate::guest::write_bytes(&mut ctx.memory, path_a, b"C:\\dir\\readme.txt\0");
                let flags = 0x10 | 0x200 | 0x400 | 0x800;
                assert_ne!(SHGetFileInfoA(ctx, path_a, 0x80, sfi_a, 352, flags), 0);
                assert_eq!(ctx.memory.read_str(sfi_a + 12), "readme.txt");
                assert_eq!(ctx.memory.read_str(sfi_a + 272), "TXT File");
                assert_eq!(ctx.memory.read::<u32>(sfi_a + 8), 0x4000_0000);

                // SHGetFileInfoW on existing file without SHGFI_USEFILEATTRIBUTES.
                let path_w = 0x1_2000;
                let sfi_w = 0x1_3000;
                let wide_bytes: Vec<u8> = "sample.txt"
                    .encode_utf16()
                    .chain([0])
                    .flat_map(u16::to_le_bytes)
                    .collect();
                crate::guest::write_bytes(&mut ctx.memory, path_w, &wide_bytes);
                assert_ne!(
                    SHGetFileInfoW(ctx, path_w, 0, sfi_w, 692, 0x200 | 0x400 | 0x100),
                    0
                );
                assert_ne!(ctx.memory.read::<u32>(sfi_w), 0); // stand-in hIcon
                assert_eq!(
                    ctx.memory.read_wstr(sfi_w + 12).to_string_lossy(),
                    "sample.txt"
                );
                assert_eq!(
                    ctx.memory.read_wstr(sfi_w + 532).to_string_lossy(),
                    "TXT File"
                );

                // Missing file without SHGFI_USEFILEATTRIBUTES returns 0.
                crate::guest::write_bytes(&mut ctx.memory, path_a, b"missing_xyz.bin\0");
                assert_eq!(SHGetFileInfoA(ctx, path_a, 0, sfi_a, 352, 0x200), 0);

                // ExtractIconA/W: missing returns 0; existing returns count 1 for -1 and stand-in for 0.
                assert_eq!(ExtractIconA(ctx, 0, path_a, 0), 0);
                crate::guest::write_bytes(&mut ctx.memory, path_a, b"sample.txt\0");
                assert_eq!(ExtractIconA(ctx, 0, path_a, u32::MAX), 1);
                assert_ne!(ExtractIconA(ctx, 0, path_a, 0), 0);
                assert_ne!(ExtractIconW(ctx, 0, path_w, 0), 0);

                // ShellExecuteExA: whatever cbSize says -> FALSE + SE_ERR_FNF (2).
                let sei = 0x1_4000;
                crate::guest::fill(&mut ctx.memory, sei, 60, 0);
                ctx.memory.write::<u32>(sei, 12);
                assert!(!ShellExecuteExA(ctx, sei));
                assert_eq!(crate::kernel32::last_error(), 2);

                crate::guest::fill(&mut ctx.memory, sei, 60, 0);
                ctx.memory.write::<u32>(sei, 60); // cbSize
                ctx.memory.write::<u32>(sei + 4, 0x40); // SEE_MASK_NOCLOSEPROCESS
                ctx.memory.write::<u32>(sei + 16, path_a); // lpFile
                ctx.memory.write::<u32>(sei + 56, 0xdead_beef);
                assert!(!ShellExecuteExA(ctx, sei));
                assert_eq!(ctx.memory.read::<u32>(sei + 32), 2); // SE_ERR_FNF
                assert_eq!(ctx.memory.read::<u32>(sei + 56), 0); // hProcess cleared
                assert_eq!(crate::kernel32::last_error(), 2);

                // Null-page path pointers are rejected cleanly without bypassing null-page checks.
                assert_eq!(SHGetFileInfoA(ctx, 0x100, 0x80, sfi_a, 352, flags), 0);
                assert_eq!(SHGetFileInfoW(ctx, 0x100, 0x80, sfi_w, 692, flags), 0);
                assert_eq!(ExtractIconA(ctx, 0, 0x100, 0), 0);
                assert_eq!(ExtractIconW(ctx, 0, 0x100, 0), 0);
                ctx.memory.write::<u32>(sei + 16, 0x100);
                assert!(!ShellExecuteExA(ctx, sei));
                assert_eq!(crate::kernel32::last_error(), 998);

                let _ = std::fs::remove_dir_all(&root);
            },
        );
    }
}

#[cfg(test)]
#[path = "shell32/tests_appbar.rs"]
mod tests_appbar;
#[cfg(test)]
#[path = "shell32/tests_doom_rev1.rs"]
mod tests_doom_rev1;
