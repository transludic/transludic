// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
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
            ctx.memory.write::<u32>(ppszPath, 0);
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
        ctx.memory.write::<u32>(ppszPath, 0);
        return 0x8007_000e; // E_OUTOFMEMORY
    };
    crate::guest::write_bytes(&mut ctx.memory, buf, &bytes);
    ctx.memory.write::<u32>(ppszPath, buf);
    0 // S_OK
}

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

// Wine: dlls/shell32/iconcache.c ExtractIconExW (not implemented here: unimplemented_call reports it)
#[win32_derive::dllexport]
pub fn ExtractIconExW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("shell32!ExtractIconExW", 0x0u32, a0, a1, a2, a3, a4)
}

// Wine: dlls/shell32/shlexec.c FindExecutableA (not implemented here: unimplemented_call reports it)
#[win32_derive::dllexport]
pub fn FindExecutableA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("shell32!FindExecutableA", 0x2u32, a0, a1, a2)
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

// Wine: dlls/shell32/pidl.c SHGetPathFromIDListA (not implemented here: unimplemented_call reports it)
#[win32_derive::dllexport]
pub fn SHGetPathFromIDListA(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("shell32!SHGetPathFromIDListA", 0x0u32, a0, a1)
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
}
