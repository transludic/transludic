//! shell32's shell link object (CoCreateInstance(CLSID_ShellLink)): IShellLinkA, IShellLinkW
//! and IPersistFile over one link, enough for an installer's "create a shortcut" step
//! (RollerCoaster Tycoon: SetPath, SetDescription, then IPersistFile::Save) and for reading a
//! .lnk back.
//!
//! The .lnk file is Microsoft's Shell Link Binary File Format ([MS-SHLLINK]): the header
//! (2.1), a LinkInfo with a VolumeID and a LocalBasePath (2.3), the StringData (2.4) as
//! Unicode, and the terminal block (2.5). Where Wine's writer and the specification differ,
//! the specification is followed:
//! - Wine writes the relative path string without setting HasRelativePath, so its own reader
//!   (and Windows') takes every later string as the one before it (recorded under Wine:
//!   tools/wineprobe/shelllink.c, "loaded probe1"); here the flag is set.
//! - Wine counts each string's terminating NUL and writes it; the specification's
//!   CountCharacters doesn't, and its strings aren't terminated.
//! - Wine's Load doesn't read ShowCommand (a loaded link keeps SW_SHOWNORMAL); here it is read,
//!   values other than SW_SHOWNORMAL, SW_SHOWMAXIMIZED and SW_SHOWMINNOACTIVE taken as
//!   SW_SHOWNORMAL, as 2.1 says.
//!
//! There are no item ID lists (pidls) here: a link written here has none (the specification
//! makes LinkTargetIDList optional; Windows and Wine write one), GetIDList gives none and
//! SetIDList is refused, each through faked!. Methods are registered under the DLL name
//! "shelllink" (a layout opts in with "dynamic shelllink"), so no shell32 importer's builtins
//! renumber.
// Wine: dlls/shell32/shelllink.c (IShellLinkA_fn*, IShellLinkW_fn*, IPersistFile_fn*,
// IPersistStream_fnLoad/Save, ShellLink_UpdatePath)
// provenance-default: wine-informed dlls/shell32/shelllink.c

#![allow(non_snake_case)]

use std::io::{Read, Seek, SeekFrom, Write};

use runtime::Context;

use crate::{
    com::{self, com_methods},
    fxhash::FxHashMap as HashMap,
};

const DLL: &str = "shelllink";

const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_POINTER: u32 = 0x8000_4003;
const E_FAIL: u32 = 0x8000_4005;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const E_INVALIDARG: u32 = 0x8007_0057;
const CLASS_E_NOAGGREGATION: u32 = 0x8004_0110;
/// HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND), (ERROR_PATH_NOT_FOUND), (ERROR_ACCESS_DENIED).
const HR_FILE_NOT_FOUND: u32 = 0x8007_0002;
const HR_PATH_NOT_FOUND: u32 = 0x8007_0003;
const HR_ACCESS_DENIED: u32 = 0x8007_0005;

const SW_SHOWNORMAL: i32 = 1;
const SW_SHOWMAXIMIZED: i32 = 3;
const SW_SHOWMINNOACTIVE: i32 = 7;

pub const CLSID_SHELLLINK: u128 = 0x00021401_0000_0000_c000_000000000046;
const IID_IUNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;
const IID_ISHELLLINKA: u128 = 0x000214ee_0000_0000_c000_000000000046;
const IID_ISHELLLINKW: u128 = 0x000214f9_0000_0000_c000_000000000046;
const IID_IPERSISTFILE: u128 = 0x0000010b_0000_0000_c000_000000000046;

/// [MS-SHLLINK] 2.1.1 LinkFlags.
const HAS_ID_LIST: u32 = 0x01;
const HAS_LINK_INFO: u32 = 0x02;
const HAS_NAME: u32 = 0x04;
const HAS_RELATIVE_PATH: u32 = 0x08;
const HAS_WORKING_DIR: u32 = 0x10;
const HAS_ARGUMENTS: u32 = 0x20;
const HAS_ICON_LOCATION: u32 = 0x40;
const IS_UNICODE: u32 = 0x80;
/// [MS-SHLLINK] 2.1: HeaderSize, and LinkInfo's header without the Unicode offsets (2.3).
const HEADER_SIZE: u32 = 0x4c;
/// The most of a link file Load reads (links are a few hundred bytes; ExtraData can add a few
/// kilobytes).
const MAX_LINK_FILE: u64 = 1 << 20;
const LINK_INFO_HEADER_SIZE: u32 = 0x1c;
const LINK_INFO_HEADER_SIZE_UNICODE: u32 = 0x24;
/// [MS-SHLLINK] 2.3.1 VolumeID: its fixed part (size, type, serial, label offset).
const VOLUME_ID_SIZE: u32 = 0x10;
/// GetDriveType: DRIVE_FIXED, DRIVE_CDROM.
const DRIVE_FIXED: u32 = 3;
const DRIVE_CDROM: u32 = 5;
/// WIN32_FIND_DATAA and WIN32_FIND_DATAW: their sizes and cFileName's offset.
const FIND_DATA_A_SIZE: usize = 320;
const FIND_DATA_W_SIZE: usize = 592;
const FIND_DATA_NAME: u32 = 44;
const INVALID_FILE_ATTRIBUTES: u32 = 0xffff_ffff;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// A GUID in memory as the number its text form spells.
fn guid_at(ctx: &Context, addr: u32) -> u128 {
    let b = ctx.memory.read::<[u8; 16]>(addr);
    guid_value(&b)
}

fn guid_value(b: &[u8; 16]) -> u128 {
    let data1 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u128;
    let data2 = u16::from_le_bytes([b[4], b[5]]) as u128;
    let data3 = u16::from_le_bytes([b[6], b[7]]) as u128;
    let data4 = u64::from_be_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]]) as u128;
    data1 << 96 | data2 << 80 | data3 << 64 | data4
}

fn guid_bytes(v: u128) -> [u8; 16] {
    let [a0, a1, a2, a3] = ((v >> 96) as u32).to_le_bytes();
    let [b0, b1] = ((v >> 80) as u16).to_le_bytes();
    let [c0, c1] = ((v >> 64) as u16).to_le_bytes();
    let [d0, d1, d2, d3, d4, d5, d6, d7] = (v as u64).to_be_bytes();
    [
        a0, a1, a2, a3, b0, b1, c0, c1, d0, d1, d2, d3, d4, d5, d6, d7,
    ]
}

/// One link: the strings as UTF-16, as Wine keeps them (IShellLinkImpl).
#[derive(Default, Clone, PartialEq, Debug)]
struct Link {
    path: Option<Vec<u16>>,
    description: Option<Vec<u16>>,
    relative: Option<Vec<u16>>,
    work_dir: Option<Vec<u16>>,
    args: Option<Vec<u16>>,
    icon_path: Option<Vec<u16>>,
    icon_index: i32,
    show_cmd: i32,
    hotkey: u16,
}

impl Link {
    fn new() -> Link {
        Link {
            show_cmd: SW_SHOWNORMAL,
            ..Default::default()
        }
    }
}

/// A link object: its interfaces (IShellLinkA, IShellLinkW, IPersistFile), one count for all.
struct Object {
    ifaces: [u32; 3],
    refs: u32,
    link: Link,
    dirty: bool,
    /// The file IPersistFile last loaded or saved with fRemember.
    file: Option<Vec<u16>>,
}

#[derive(Default)]
struct State {
    /// Objects by their IShellLinkA pointer.
    objects: HashMap<u32, Object>,
    /// Each interface pointer's object.
    object_of: HashMap<u32, u32>,
}

static STATE: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Default::default))
}

/// Run `f` on the object `this` (any of its interfaces) is part of.
fn with<R>(this: u32, f: impl FnOnce(&mut Object) -> R) -> Option<R> {
    state(|s| {
        let key = *s.object_of.get(&this)?;
        s.objects.get_mut(&key).map(f)
    })
}

/// Run `f` on `this`'s link and mark the object changed; S_OK, or E_FAIL for no object.
fn set(this: u32, f: impl FnOnce(&mut Link)) -> u32 {
    with(this, |o| {
        f(&mut o.link);
        o.dirty = true;
        S_OK
    })
    .unwrap_or(E_FAIL)
}

fn link(this: u32) -> Link {
    with(this, |o| o.link.clone()).unwrap_or_else(Link::new)
}

/// A new link object for CoCreateInstance, as the interface `riid` asks.
// Wine: dlls/shell32/shelllink.c IShellLink_Constructor
// provenance: wine-informed dlls/shell32/shelllink.c IShellLink_Constructor
pub fn create(ctx: &mut Context, outer: u32, riid: u32) -> Result<u32, u32> {
    if outer != 0 {
        return Err(CLASS_E_NOAGGREGATION);
    }
    // Without "dynamic shelllink" in a layout: REGDB_E_CLASSNOTREG, faked (issue 302).
    let ifaces = [
        IShellLinkA::try_new(ctx)?,
        IShellLinkW::try_new(ctx)?,
        IPersistFile::try_new(ctx)?,
    ];
    state(|s| {
        for p in ifaces {
            s.object_of.insert(p, ifaces[0]);
        }
        s.objects.insert(
            ifaces[0],
            Object {
                ifaces,
                refs: 1,
                link: Link::new(),
                dirty: false,
                file: None,
            },
        );
    });
    let iid = guid_at(ctx, riid);
    let obj = interface(ifaces[0], iid);
    release(ifaces[0]);
    obj.ok_or(E_NOINTERFACE)
}

/// CoCreateInstance handler registered in `crate::com_classes`.
// Wine: dlls/shell32/shellole.c InterfaceTable (DllGetClassObject) -> IShellLink_Constructor
// provenance: wine-informed dlls/shell32/shelllink.c IShellLink_Constructor
pub fn com_create_instance(
    ctx: &mut Context,
    _rclsid: u32,
    clsid: u128,
    pUnkOuter: u32,
    riid: u32,
    ppv: u32,
) -> Option<u32> {
    if clsid != CLSID_SHELLLINK {
        return None;
    }
    Some(match create(ctx, pUnkOuter, riid) {
        Ok(obj) => {
            ctx.memory.write::<u32>(ppv, obj);
            if obj == 0 {
                crate::com::REGDB_E_CLASSNOTREG
            } else {
                0
            }
        }
        Err(hr) => {
            ctx.memory.write::<u32>(ppv, 0);
            hr
        }
    })
}

/// The interface `iid` of `this`'s object, referenced, or None (refused through faked! for an
/// interface Wine's object has).
// Wine: dlls/shell32/shelllink.c IShellLinkW_fnQueryInterface
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnQueryInterface
fn interface(this: u32, iid: u128) -> Option<u32> {
    let slot = match iid {
        IID_IUNKNOWN | IID_ISHELLLINKA => 0,
        IID_ISHELLLINKW => 1,
        IID_IPERSISTFILE => 2,
        _ => {
            let g = guid_bytes(iid);
            let known = crate::faked::guid_name(&g).is_some();
            crate::faked::hit_dyn(
                if known { "qi" } else { "qi-unknown" },
                "shell32",
                &format!(
                    "ShellLink::QueryInterface({}) refused (Wine: IPersistStream, IShellLinkDataList, IShellExtInit, IContextMenu, IObjectWithSite, IPropertyStore)",
                    crate::faked::guid_text(&g)
                ),
            );
            return None;
        }
    };
    with(this, |o| {
        o.refs = o.refs.saturating_add(1);
        o.ifaces.get(slot).copied()
    })
    .flatten()
}

fn query_interface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
    if ppv == 0 {
        return E_POINTER;
    }
    let iid = guid_at(ctx, riid);
    match interface(this, iid) {
        Some(p) => {
            ctx.memory.write::<u32>(ppv, p);
            S_OK
        }
        None => {
            ctx.memory.write::<u32>(ppv, 0);
            E_NOINTERFACE
        }
    }
}

// Wine: dlls/shell32/shelllink.c IShellLinkW_fnAddRef
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnAddRef
fn add_ref(this: u32) -> u32 {
    with(this, |o| {
        o.refs = o.refs.saturating_add(1);
        o.refs
    })
    .unwrap_or(0)
}

/// The count drops; at 0 the object's state goes (its few guest words stay, as other COM
/// objects here).
// Wine: dlls/shell32/shelllink.c IShellLinkW_fnRelease
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnRelease
fn release(this: u32) -> u32 {
    state(|s| {
        let Some(&key) = s.object_of.get(&this) else {
            return 0;
        };
        let Some(o) = s.objects.get_mut(&key) else {
            return 0;
        };
        o.refs = o.refs.saturating_sub(1);
        let refs = o.refs;
        if refs == 0
            && let Some(o) = s.objects.remove(&key)
        {
            for p in o.ifaces {
                s.object_of.remove(&p);
            }
        }
        refs
    })
}

// ---- strings

/// A program's ANSI string (code page 1252, GetACP) as UTF-16.
fn read_a(ctx: &Context, addr: u32) -> Vec<u16> {
    ctx.memory
        .read_cstr(addr)
        .iter()
        .map(|&b| crate::kernel32::cp1252_to_unicode(b))
        .collect()
}

fn read_w(ctx: &Context, addr: u32) -> Vec<u16> {
    ctx.memory.read_wstr(addr).into_vec()
}

fn opt_a(ctx: &Context, addr: u32) -> Option<Vec<u16>> {
    (addr != 0).then(|| read_a(ctx, addr))
}

fn opt_w(ctx: &Context, addr: u32) -> Option<Vec<u16>> {
    (addr != 0).then(|| read_w(ctx, addr))
}

fn to_ansi(s: &[u16]) -> Vec<u8> {
    s.iter()
        .map(|&u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
        .collect()
}

fn text(s: &[u16]) -> String {
    String::from_utf16_lossy(s)
}

/// WideCharToMultiByte(CP_ACP, s, -1, buf, cch) as Wine's getters call it: the string and its
/// NUL, cut at `cch` bytes (then unterminated: recorded under Wine, "GetDescription cch 5").
fn put_a(ctx: &mut Context, buf: u32, cch: i32, s: &[u16]) {
    let Ok(cch) = usize::try_from(cch) else {
        return;
    };
    let mut bytes = to_ansi(s);
    bytes.push(0);
    bytes.truncate(cch);
    crate::guest::write_user(&mut ctx.memory, buf, &bytes);
}

/// lstrcpynW(buf, s, cch): at most cch - 1 characters, then a NUL; nothing for cch 0, the whole
/// string for a negative cch (Wine's lstrcpynW counts in a UINT).
fn put_w(ctx: &mut Context, buf: u32, cch: i32, s: &[u16]) {
    // lstrcpynW takes the count as a UINT: a negative one is no limit.
    let cch = usize::try_from(cch).unwrap_or(usize::MAX);
    let Some(max) = cch.checked_sub(1) else {
        return;
    };
    let mut bytes: Vec<u8> = s.iter().take(max).flat_map(|u| u.to_le_bytes()).collect();
    bytes.extend([0, 0]);
    crate::guest::write_user(&mut ctx.memory, buf, &bytes);
}

/// The first unit of a buffer: Wine's `buf[0] = 0` before copying.
fn clear_a(ctx: &mut Context, buf: u32) {
    crate::guest::write_user(&mut ctx.memory, buf, &[0]);
}

fn clear_w(ctx: &mut Context, buf: u32) {
    crate::guest::write_user(&mut ctx.memory, buf, &[0, 0]);
}

/// A string getter of the A interface (GetDescription, GetWorkingDirectory, GetArguments).
// Wine: dlls/shell32/shelllink.c IShellLinkA_fnGetDescription (and GetWorkingDirectory,
// GetArguments: the same)
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnGetDescription
fn get_a(ctx: &mut Context, buf: u32, cch: i32, s: Option<Vec<u16>>) -> u32 {
    if cch != 0 {
        clear_a(ctx, buf);
    }
    if let Some(s) = s {
        put_a(ctx, buf, cch, &s);
    }
    S_OK
}

// Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetWorkingDirectory (and GetArguments)
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetWorkingDirectory
fn get_w(ctx: &mut Context, buf: u32, cch: i32, s: Option<Vec<u16>>) -> u32 {
    if cch != 0 {
        clear_w(ctx, buf);
    }
    if let Some(s) = s {
        put_w(ctx, buf, cch, &s);
    }
    S_OK
}

// ---- paths

const BACKSLASH: u16 = b'\\' as u16;
const QUOTE: u16 = b'"' as u16;

/// The file name part of a path (PathFindFileName: after the last '\' or ':').
fn file_name(path: &[u16]) -> &[u16] {
    let start = path
        .iter()
        .rposition(|&c| c == BACKSLASH || c == b':' as u16)
        .map_or(0, |i| i.saturating_add(1));
    path.get(start..).unwrap_or(&[])
}

fn exists(path: &str) -> bool {
    crate::kernel32::file_attributes(path) != INVALID_FILE_ATTRIBUTES
}

/// SetPath's work on a path: quotes, GetFullPathName, no trailing '\'. S_FALSE (and no change)
/// for a quote inside it.
// Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetPath
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetPath
fn set_path(this: u32, file: &[u16]) -> u32 {
    // Quotes at both ends are stripped; any other is invalid.
    let file = match file {
        [QUOTE, inner @ .., QUOTE] => inner,
        _ => file,
    };
    if file.contains(&QUOTE) {
        return S_FALSE;
    }
    let name = text(file);
    if name.starts_with("::") {
        crate::faked::faked!(
            "shell32",
            "ShellLink::SetPath: advertised (Darwin) shortcut strings are taken as a path"
        );
    }
    let path = if name.is_empty() {
        String::new()
    } else {
        let full = crate::kernel32::full_path(&name);
        if !exists(&full) && !name.contains(['\\', '/', ':']) {
            crate::faked::faked!(
                "shell32",
                "ShellLink::SetPath: a bare name that isn't in the current directory isn't searched for (SearchPath)"
            );
        }
        full
    };
    let path = path.strip_suffix('\\').unwrap_or(&path);
    set(this, |l| l.path = Some(path.encode_utf16().collect()))
}

/// The target from a relative path, when there is no path: the link file's directory or the
/// working directory joined with it if that exists, else the relative path itself.
// Wine: dlls/shell32/shelllink.c ShellLink_UpdatePath
// provenance: wine-informed dlls/shell32/shelllink.c ShellLink_UpdatePath
fn update_path(l: &mut Link, base: &[u16]) {
    let (None, Some(rel)) = (&l.path, &l.relative) else {
        return;
    };
    let rel = text(rel);
    let base = crate::kernel32::full_path(&text(base));
    let dir = base.rsplit_once('\\').map_or("", |(d, _)| d);
    let mut found = crate::kernel32::full_path(&format!("{dir}\\{rel}"));
    if !exists(&found) {
        found = match &l.work_dir {
            Some(w) => {
                let w = text(w);
                let joined = format!("{}\\{rel}", w.trim_end_matches('\\'));
                if exists(&joined) {
                    crate::kernel32::full_path(&joined)
                } else {
                    rel.clone()
                }
            }
            None => rel.clone(),
        };
    }
    l.path = Some(found.encode_utf16().collect());
}

/// GetPath's WIN32_FIND_DATA: zeroed, then for a path the target's attributes and size (file
/// times aren't kept: zero, as GetFileAttributesEx) and its file name. Its short name stays
/// empty (Wine: GetShortPathName's; none for a missing target).
// Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetPath
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetPath
fn find_data(ctx: &mut Context, pfd: u32, path: Option<&[u16]>, wide: bool) {
    if pfd == 0 {
        return;
    }
    let size = if wide {
        FIND_DATA_W_SIZE
    } else {
        FIND_DATA_A_SIZE
    };
    let mut data = vec![0u8; size];
    if let Some(path) = path {
        let host = text(path);
        let attrs = crate::kernel32::file_attributes(&host);
        if attrs != INVALID_FILE_ATTRIBUTES {
            crate::faked::faked!(
                "shell32",
                "ShellLink::GetPath: WIN32_FIND_DATA without file times or a short name"
            );
            let mut len = 0u64;
            if attrs & FILE_ATTRIBUTE_DIRECTORY == 0
                && let Ok(mut f) = host::fs::OpenOptions::new()
                    .read(true)
                    .open(crate::kernel32::resolve_path(&host))
            {
                len = f.seek(SeekFrom::End(0)).unwrap_or(0);
            }
            put_le(&mut data, 0, attrs);
            put_le(&mut data, 28, (len >> 32) as u32);
            put_le(&mut data, 32, len as u32);
        }
        let name = file_name(path);
        let bytes: Vec<u8> = if wide {
            name.iter()
                .take(259)
                .flat_map(|u| u.to_le_bytes())
                .collect()
        } else {
            to_ansi(name).into_iter().take(259).collect()
        };
        let dst = data.iter_mut().skip(FIND_DATA_NAME as usize);
        for (d, s) in dst.zip(&bytes) {
            *d = *s;
        }
    }
    crate::guest::write_user(&mut ctx.memory, pfd, &data);
}

fn put_le(data: &mut [u8], at: usize, v: u32) {
    for (d, s) in data.iter_mut().skip(at).zip(v.to_le_bytes()) {
        *d = s;
    }
}

// ---- the file format

/// The .lnk bytes of a link ([MS-SHLLINK] 2.1-2.5): header, LinkInfo for a path on a drive,
/// StringData, terminal block. The header's FileAttributes, times and FileSize are 0 (Windows
/// records the target's; reported through faked! by Save).
// provenance: clean [MS-SHLLINK] 2.1 ShellLinkHeader, 2.3 LinkInfo, 2.3.1 VolumeID, 2.4 StringData, 2.5 ExtraData
fn to_bytes(l: &Link) -> Vec<u8> {
    let mut flags = IS_UNICODE;
    let link_info = l.path.as_deref().and_then(link_info);
    let strings = [
        (HAS_NAME, &l.description),
        (HAS_RELATIVE_PATH, &l.relative),
        (HAS_WORKING_DIR, &l.work_dir),
        (HAS_ARGUMENTS, &l.args),
        (HAS_ICON_LOCATION, &l.icon_path),
    ];
    if link_info.is_some() {
        flags |= HAS_LINK_INFO;
    }
    for (flag, s) in &strings {
        if s.is_some() {
            flags |= flag;
        }
    }
    let mut out = Vec::new();
    out.extend(HEADER_SIZE.to_le_bytes());
    out.extend(guid_bytes(CLSID_SHELLLINK));
    out.extend(flags.to_le_bytes());
    // FileAttributes, CreationTime, AccessTime, WriteTime, FileSize.
    out.extend([0u8; 4 + 8 * 3 + 4]);
    out.extend(l.icon_index.to_le_bytes());
    out.extend(l.show_cmd.to_le_bytes());
    out.extend(l.hotkey.to_le_bytes());
    // Reserved1-3.
    out.extend([0u8; 2 + 4 + 4]);
    if let Some(info) = link_info {
        out.extend(info);
    }
    for (_, s) in strings {
        if let Some(s) = s {
            // CountCharacters, no terminating NUL (2.4).
            let n = u16::try_from(s.len()).unwrap_or(u16::MAX);
            out.extend(n.to_le_bytes());
            for u in s.iter().take(n as usize) {
                out.extend(u.to_le_bytes());
            }
        }
    }
    // TerminalBlock (2.5).
    out.extend([0u8; 4]);
    out
}

/// The LinkInfo for a path "X:\...": a VolumeID for drive X (as GetDriveType and
/// GetVolumeInformation answer for it) and the path as LocalBasePath, with an empty
/// CommonPathSuffix; also as LocalBasePathUnicode when code page 1252 can't hold it. None for a
/// path not on a drive.
// provenance: clean [MS-SHLLINK] 2.3 LinkInfo, 2.3.1 VolumeID
fn link_info(path: &[u16]) -> Option<Vec<u8>> {
    let letter = match path {
        [d, c, ..] if *c == b':' as u16 => u8::try_from(*d).ok()?.to_ascii_uppercase(),
        _ => return None,
    };
    let (drive_type, serial, label) = match crate::kernel32::cdrom() {
        Some(cd) if cd.letter == letter => (DRIVE_CDROM, 0x1996_1108u32, cd.label.as_bytes()),
        _ => (DRIVE_FIXED, 0x1234_5678u32, &b""[..]),
    };
    let base = to_ansi(path);
    // A path code page 1252 can't hold also goes in as LocalBasePathUnicode, which needs the
    // longer header (0x24: the two Unicode offsets).
    let unicode = path
        .iter()
        .any(|&u| crate::kernel32::unicode_to_cp1252(u).is_none());
    let header = if unicode {
        LINK_INFO_HEADER_SIZE_UNICODE
    } else {
        LINK_INFO_HEADER_SIZE
    };
    let volume_size = u32::try_from(label.len())
        .ok()?
        .checked_add(VOLUME_ID_SIZE + 1)?;
    let base_offset = header.checked_add(volume_size)?;
    let suffix_offset = base_offset.checked_add(u32::try_from(base.len()).ok()?.checked_add(1)?)?;
    let mut size = suffix_offset.checked_add(1)?;
    let mut fields = vec![
        0, // LinkInfoSize, below
        header,
        1, // VolumeIDAndLocalBasePath
        header,
        base_offset,
        0, // CommonNetworkRelativeLinkOffset
        suffix_offset,
    ];
    if unicode {
        let base_unicode = size;
        let suffix_unicode = base_unicode.checked_add(
            u32::try_from(path.len())
                .ok()?
                .checked_add(1)?
                .checked_mul(2)?,
        )?;
        size = suffix_unicode.checked_add(2)?;
        fields.extend([base_unicode, suffix_unicode]);
    }
    if let Some(first) = fields.first_mut() {
        *first = size;
    }
    fields.extend([volume_size, drive_type, serial, VOLUME_ID_SIZE]);
    let mut out = Vec::new();
    for v in fields {
        out.extend(v.to_le_bytes());
    }
    out.extend(label);
    out.push(0);
    out.extend(base);
    out.push(0);
    out.push(0); // CommonPathSuffix ""
    if unicode {
        for u in path {
            out.extend(u.to_le_bytes());
        }
        out.extend([0, 0]);
        out.extend([0, 0]); // CommonPathSuffixUnicode ""
    }
    Some(out)
}

/// A cursor over a file's bytes; every read checks the length.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.data.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
    }
    fn u32(&mut self) -> Option<u32> {
        let b = self.take(4)?;
        Some(u32::from_le_bytes(b.try_into().ok()?))
    }
}

/// A UTF-16 unit from a two-byte chunk.
fn le16(c: &[u8]) -> u16 {
    match c {
        [lo, hi] => u16::from_le_bytes([*lo, *hi]),
        _ => 0,
    }
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let b = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(b.try_into().ok()?))
}

/// The NUL-terminated string at `at` of `data` (ANSI, code page 1252).
fn ansi_at(data: &[u8], at: usize) -> Option<Vec<u16>> {
    let s = data.get(at..)?;
    let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
    Some(
        s.get(..end)?
            .iter()
            .map(|&b| crate::kernel32::cp1252_to_unicode(b))
            .collect(),
    )
}

fn unicode_at(data: &[u8], at: usize) -> Option<Vec<u16>> {
    let s = data.get(at..)?;
    Some(
        s.chunks_exact(2)
            .map(|c| le16(c))
            .take_while(|&u| u != 0)
            .collect(),
    )
}

/// The target path of a LinkInfo (LocalBasePath, or its Unicode form for a header of 0x24
/// bytes or more, then CommonPathSuffix), None when it has none. Err for a LinkInfo shorter
/// than its header (Wine: E_FAIL, "Load linkinfo cut").
// provenance: clean [MS-SHLLINK] 2.3 LinkInfo
fn parse_link_info(info: &[u8]) -> Result<Option<Vec<u16>>, ()> {
    let header = u32_at(info, 4).ok_or(())? as usize;
    let flags = u32_at(info, 8).ok_or(())?;
    if header < LINK_INFO_HEADER_SIZE as usize || info.len() < header {
        return Err(());
    }
    if flags & 2 != 0 {
        crate::faked::faked!(
            "shell32",
            "ShellLink::Load: a network target (CommonNetworkRelativeLink) isn't read"
        );
    }
    if flags & 1 == 0 {
        return Ok(None);
    }
    let unicode = |field: usize| {
        (header >= 0x24)
            .then(|| u32_at(info, field))
            .flatten()
            .filter(|&o| o != 0)
            .and_then(|o| unicode_at(info, o as usize))
    };
    let base = unicode(0x1c).or_else(|| ansi_at(info, u32_at(info, 16)? as usize));
    let suffix = unicode(0x20)
        .or_else(|| ansi_at(info, u32_at(info, 24)? as usize))
        .unwrap_or_default();
    Ok(base.map(|mut b| {
        b.extend(suffix);
        b
    }))
}

/// A link from .lnk bytes ([MS-SHLLINK]), or E_FAIL for a file that isn't one (a short or
/// unknown header) or is cut short in the parts its flags announce, as Wine's
/// IPersistStream_fnLoad. ExtraData blocks are skipped.
// provenance: clean [MS-SHLLINK] 2.1-2.5 (results for broken files: Wine 12 run outputs, tools/wineprobe/shelllink.c)
fn parse(data: &[u8]) -> Result<Link, (u32, bool)> {
    let l = parse_header(data).map_err(|hr| (hr, false))?;
    parse_rest(data, l).map_err(|hr| (hr, true))
}

/// The header's fields, or E_FAIL for a file that isn't a link.
fn parse_header(data: &[u8]) -> Result<Link, u32> {
    if u32_at(data, 0) != Some(HEADER_SIZE) {
        return Err(E_FAIL);
    }
    let header = data.get(..HEADER_SIZE as usize).ok_or(E_FAIL)?;
    if header.get(4..20) != Some(&guid_bytes(CLSID_SHELLLINK)[..]) {
        return Err(E_FAIL);
    }
    let show = u32_at(header, 0x3c).ok_or(E_FAIL)? as i32;
    let l = Link {
        icon_index: u32_at(header, 0x38).ok_or(E_FAIL)? as i32,
        // 2.1: "All other values MUST be treated as SW_SHOWNORMAL".
        show_cmd: match show {
            SW_SHOWMAXIMIZED | SW_SHOWMINNOACTIVE => show,
            _ => SW_SHOWNORMAL,
        },
        hotkey: u16::from_le_bytes([
            *header.get(0x40).ok_or(E_FAIL)?,
            *header.get(0x41).ok_or(E_FAIL)?,
        ]),
        ..Link::new()
    };
    Ok(l)
}

/// The parts after the header that its flags announce; E_FAIL where the file is cut short.
fn parse_rest(data: &[u8], mut l: Link) -> Result<Link, u32> {
    let flags = u32_at(data, 0x14).ok_or(E_FAIL)?;
    let mut r = Reader {
        data,
        at: HEADER_SIZE as usize,
    };
    if flags & HAS_ID_LIST != 0 {
        crate::faked::faked!(
            "shell32",
            "ShellLink::Load: the LinkTargetIDList is skipped (no item ID lists)"
        );
        let n = r.u16().ok_or(E_FAIL)?;
        r.take(n as usize).ok_or(E_FAIL)?;
    }
    if flags & HAS_LINK_INFO != 0 {
        let start = r.at;
        let size = r.u32().ok_or(E_FAIL)? as usize;
        r.at = start;
        let info = r.take(size).ok_or(E_FAIL)?;
        l.path = parse_link_info(info).map_err(|()| E_FAIL)?;
    }
    let unicode = flags & IS_UNICODE != 0;
    for (flag, field) in [
        (HAS_NAME, &mut l.description),
        (HAS_RELATIVE_PATH, &mut l.relative),
        (HAS_WORKING_DIR, &mut l.work_dir),
        (HAS_ARGUMENTS, &mut l.args),
        (HAS_ICON_LOCATION, &mut l.icon_path),
    ] {
        if flags & flag == 0 {
            continue;
        }
        let n = r.u16().ok_or(E_FAIL)? as usize;
        let mut s: Vec<u16> = if unicode {
            r.take(n.checked_mul(2).ok_or(E_FAIL)?)
                .ok_or(E_FAIL)?
                .chunks_exact(2)
                .map(|c| le16(c))
                .collect()
        } else {
            r.take(n)
                .ok_or(E_FAIL)?
                .iter()
                .map(|&b| crate::kernel32::cp1252_to_unicode(b))
                .collect()
        };
        // Wine's writer counts and writes each string's NUL: not part of the string.
        if s.last() == Some(&0) {
            s.pop();
        }
        *field = Some(s);
    }
    if r.u32().is_some_and(|v| v != 0) {
        crate::faked::faked!(
            "shell32",
            "ShellLink::Load: ExtraData blocks (environment, known folder, console...) are skipped"
        );
    }
    Ok(l)
}

/// An I/O error as the HRESULT SHCreateStreamOnFile gives for it.
fn io_hresult(e: &std::io::Error, path: &std::path::Path) -> u32 {
    match e.kind() {
        std::io::ErrorKind::NotFound => {
            if path.parent().is_some_and(|d| host::fs::is_dir(d)) {
                HR_FILE_NOT_FOUND
            } else {
                HR_PATH_NOT_FOUND
            }
        }
        std::io::ErrorKind::PermissionDenied => HR_ACCESS_DENIED,
        _ => E_FAIL,
    }
}

// Wine: dlls/shell32/shelllink.c IPersistFile_fnLoad
// provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnLoad
fn load(this: u32, name: &[u16]) -> u32 {
    let path = crate::kernel32::resolve_path(&text(name));
    let mut file = match host::fs::OpenOptions::new().read(true).open(&path) {
        Ok(f) => f,
        Err(e) => return io_hresult(&e, &path),
    };
    // The header first: a file that isn't a link is refused without reading the rest (a large
    // data file named by mistake); a link is read up to MAX_LINK_FILE bytes.
    let mut data = Vec::new();
    let header_ok = (&mut file)
        .take(u64::from(HEADER_SIZE))
        .read_to_end(&mut data)
        .is_ok()
        && parse_header(&data).is_ok();
    if header_ok {
        let _ = file.take(MAX_LINK_FILE).read_to_end(&mut data);
    }
    let parsed = parse(&data);
    with(this, |o| {
        // Wine keeps the file name and clears the dirty flag whenever the file opened, also
        // when what's in it isn't a link (recorded: "GetCurFile after failed save").
        o.file = Some(name.to_vec());
        o.dirty = false;
        match parsed {
            Ok(mut l) => {
                update_path(&mut l, name);
                o.link = l;
                S_OK
            }
            Err((hr, reset)) => {
                // After a good header Wine has already cleared the old fields.
                if reset {
                    o.link = Link::new();
                }
                hr
            }
        }
    })
    .unwrap_or(E_FAIL)
}

// Wine: dlls/shell32/shelllink.c IPersistFile_fnSave (IPersistStream_fnSave writes the file)
// provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnSave
fn save(this: u32, name: Option<Vec<u16>>, remember: bool) -> u32 {
    let Some((l, file)) = with(this, |o| (o.link.clone(), o.file.clone())) else {
        return E_FAIL;
    };
    let (name, remember) = match name {
        Some(n) => (n, remember),
        // No name: the current file, if any (S_OK and nothing written without one).
        None => match file {
            Some(f) => (f, false),
            None => return S_OK,
        },
    };
    crate::faked::faked!(
        "shell32",
        "ShellLink::Save: no LinkTargetIDList, and the header's target attributes, times and size are 0"
    );
    let bytes = to_bytes(&l);
    let path = crate::kernel32::resolve_path(&text(&name));
    let mut f = match host::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) => return io_hresult(&e, &path),
    };
    if let Err(e) = f.write_all(&bytes) {
        // Wine deletes a link it couldn't write whole.
        drop(f);
        let _ = host::fs::remove_file(&path);
        return io_hresult(&e, &path);
    }
    with(this, |o| {
        if remember {
            o.file = Some(name);
        }
        o.dirty = false;
    });
    S_OK
}

/// IShellLinkA. Wine's A methods convert and call the W ones; these share the helpers above.
pub mod IShellLinkA {
    use super::*;

    com_methods!(
        "IShellLinkA",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetPath",
            "GetIDList",
            "SetIDList",
            "GetDescription",
            "SetDescription",
            "GetWorkingDirectory",
            "SetWorkingDirectory",
            "GetArguments",
            "SetArguments",
            "GetHotkey",
            "SetHotkey",
            "GetShowCmd",
            "SetShowCmd",
            "GetIconLocation",
            "SetIconLocation",
            "SetRelativePath",
            "Resolve",
            "SetPath",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn try_new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnQueryInterface
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnQueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnAddRef
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnAddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnRelease
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnRelease
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        release(this)
    }

    /// The path, S_FALSE for none or an empty one.
    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnGetPath
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnGetPath
    #[win32_derive::dllexport]
    pub fn GetPath(
        ctx: &mut Context,
        this: u32,
        pszFile: u32,
        cch: i32,
        pfd: u32,
        _fFlags: u32,
    ) -> u32 {
        let path = link(this).path.filter(|p| !p.is_empty());
        if cch != 0 {
            clear_a(ctx, pszFile);
        }
        if let Some(p) = &path {
            put_a(ctx, pszFile, cch, p);
        }
        find_data(ctx, pfd, path.as_deref(), false);
        if path.is_some() { S_OK } else { S_FALSE }
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnGetIDList
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnGetIDList
    #[win32_derive::dllexport]
    pub fn GetIDList(ctx: &mut Context, this: u32, ppidl: u32) -> u32 {
        get_id_list(ctx, this, ppidl)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnSetIDList
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnSetIDList
    #[win32_derive::dllexport]
    pub fn SetIDList(_ctx: &mut Context, _this: u32, _pidl: u32) -> u32 {
        set_id_list()
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnGetDescription
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnGetDescription
    #[win32_derive::dllexport]
    pub fn GetDescription(ctx: &mut Context, this: u32, pszName: u32, cch: i32) -> u32 {
        get_a(ctx, pszName, cch, link(this).description)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnSetDescription
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnSetDescription
    #[win32_derive::dllexport]
    pub fn SetDescription(ctx: &mut Context, this: u32, pszName: u32) -> u32 {
        let s = opt_a(ctx, pszName);
        set(this, |l| l.description = s)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnGetWorkingDirectory
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnGetWorkingDirectory
    #[win32_derive::dllexport]
    pub fn GetWorkingDirectory(ctx: &mut Context, this: u32, pszDir: u32, cch: i32) -> u32 {
        get_a(ctx, pszDir, cch, link(this).work_dir)
    }

    /// NULL: E_OUTOFMEMORY, as Wine (its strdupAtoW of NULL).
    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnSetWorkingDirectory
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnSetWorkingDirectory
    #[win32_derive::dllexport]
    pub fn SetWorkingDirectory(ctx: &mut Context, this: u32, pszDir: u32) -> u32 {
        match opt_a(ctx, pszDir) {
            Some(s) => set(this, |l| l.work_dir = Some(s)),
            None => E_OUTOFMEMORY,
        }
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnGetArguments
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnGetArguments
    #[win32_derive::dllexport]
    pub fn GetArguments(ctx: &mut Context, this: u32, pszArgs: u32, cch: i32) -> u32 {
        get_a(ctx, pszArgs, cch, link(this).args)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnSetArguments
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnSetArguments
    #[win32_derive::dllexport]
    pub fn SetArguments(ctx: &mut Context, this: u32, pszArgs: u32) -> u32 {
        let s = opt_a(ctx, pszArgs);
        set(this, |l| l.args = s)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnGetHotkey
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnGetHotkey
    #[win32_derive::dllexport]
    pub fn GetHotkey(ctx: &mut Context, this: u32, pwHotkey: u32) -> u32 {
        get_hotkey(ctx, this, pwHotkey)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnSetHotkey
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnSetHotkey
    #[win32_derive::dllexport]
    pub fn SetHotkey(_ctx: &mut Context, this: u32, wHotkey: u16) -> u32 {
        set(this, |l| l.hotkey = wHotkey)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnGetShowCmd
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnGetShowCmd
    #[win32_derive::dllexport]
    pub fn GetShowCmd(ctx: &mut Context, this: u32, piShowCmd: u32) -> u32 {
        get_show_cmd(ctx, this, piShowCmd)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnSetShowCmd
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnSetShowCmd
    #[win32_derive::dllexport]
    pub fn SetShowCmd(_ctx: &mut Context, this: u32, iShowCmd: i32) -> u32 {
        set(this, |l| l.show_cmd = iShowCmd)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnGetIconLocation
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnGetIconLocation
    #[win32_derive::dllexport]
    pub fn GetIconLocation(
        ctx: &mut Context,
        this: u32,
        pszIconPath: u32,
        cch: i32,
        piIcon: u32,
    ) -> u32 {
        let l = link(this);
        if piIcon == 0 {
            return E_POINTER;
        }
        ctx.memory.write::<i32>(piIcon, l.icon_index);
        match l.icon_path {
            Some(p) => put_a(ctx, pszIconPath, cch, &p),
            None => clear_a(ctx, pszIconPath),
        }
        S_OK
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnSetIconLocation
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnSetIconLocation
    #[win32_derive::dllexport]
    pub fn SetIconLocation(ctx: &mut Context, this: u32, pszIconPath: u32, iIcon: i32) -> u32 {
        let s = opt_a(ctx, pszIconPath);
        set(this, |l| {
            l.icon_path = s;
            l.icon_index = iIcon;
        })
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnSetRelativePath
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnSetRelativePath
    #[win32_derive::dllexport]
    pub fn SetRelativePath(ctx: &mut Context, this: u32, pszPathRel: u32, _dwReserved: u32) -> u32 {
        let s = opt_a(ctx, pszPathRel);
        set_relative_path(this, s)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnResolve
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnResolve
    #[win32_derive::dllexport]
    pub fn Resolve(_ctx: &mut Context, this: u32, _hwnd: u32, _fFlags: u32) -> u32 {
        resolve(this)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkA_fnSetPath
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkA_fnSetPath
    #[win32_derive::dllexport]
    pub fn SetPath(ctx: &mut Context, this: u32, pszFile: u32) -> u32 {
        match opt_a(ctx, pszFile) {
            Some(s) => set_path(this, &s),
            None => E_INVALIDARG,
        }
    }
}

/// GetIDList: none (no item ID lists here; Wine and Windows give the path's after SetPath).
// Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetIDList
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetIDList
fn get_id_list(ctx: &mut Context, this: u32, ppidl: u32) -> u32 {
    if ppidl == 0 {
        return E_POINTER;
    }
    ctx.memory.write::<u32>(ppidl, 0);
    if link(this).path.is_some() {
        crate::faked::faked!(
            "shell32",
            "ShellLink::GetIDList: no item ID list for the path (S_FALSE, NULL)"
        );
    }
    S_FALSE
}

/// SetIDList: refused (E_NOTIMPL; Wine and Windows take the list and its path).
// Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetIDList
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetIDList
fn set_id_list() -> u32 {
    crate::faked::faked!(
        "shell32",
        "ShellLink::SetIDList refused (E_NOTIMPL): no item ID lists"
    );
    E_NOTIMPL
}

// Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetHotkey
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetHotkey
fn get_hotkey(ctx: &mut Context, this: u32, out: u32) -> u32 {
    if out == 0 {
        return E_POINTER;
    }
    ctx.memory.write::<u16>(out, link(this).hotkey);
    S_OK
}

// Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetShowCmd
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetShowCmd
fn get_show_cmd(ctx: &mut Context, this: u32, out: u32) -> u32 {
    if out == 0 {
        return E_POINTER;
    }
    ctx.memory.write::<i32>(out, link(this).show_cmd);
    S_OK
}

/// NULL: E_OUTOFMEMORY (Wine's wcsdup of NULL); with no path to update, E_INVALIDARG after
/// keeping it (ShellLink_UpdatePath's check).
// Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetRelativePath, ShellLink_UpdatePath
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetRelativePath
fn set_relative_path(this: u32, rel: Option<Vec<u16>>) -> u32 {
    let Some(rel) = rel else {
        return E_OUTOFMEMORY;
    };
    let has_path = with(this, |o| {
        o.link.relative = Some(rel);
        o.dirty = true;
        o.link.path.is_some()
    });
    match has_path {
        Some(true) => S_OK,
        Some(false) => E_INVALIDARG,
        None => E_FAIL,
    }
}

/// Resolve: an empty icon location becomes the path's first icon, as Wine's; a missing target
/// isn't searched for (Windows' link tracking).
// Wine: dlls/shell32/shelllink.c IShellLinkW_fnResolve
// provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnResolve
fn resolve(this: u32) -> u32 {
    let l = link(this);
    if let Some(p) = &l.path
        && !exists(&text(p))
    {
        crate::faked::faked!(
            "shell32",
            "ShellLink::Resolve: a missing target isn't searched for"
        );
    }
    if l.icon_path.is_none()
        && let Some(p) = l.path
    {
        return set(this, |l| {
            l.icon_path = Some(p);
            l.icon_index = 0;
        });
    }
    S_OK
}

/// IShellLinkW.
pub mod IShellLinkW {
    use super::*;

    com_methods!(
        "IShellLinkW",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetPath",
            "GetIDList",
            "SetIDList",
            "GetDescription",
            "SetDescription",
            "GetWorkingDirectory",
            "SetWorkingDirectory",
            "GetArguments",
            "SetArguments",
            "GetHotkey",
            "SetHotkey",
            "GetShowCmd",
            "SetShowCmd",
            "GetIconLocation",
            "SetIconLocation",
            "SetRelativePath",
            "Resolve",
            "SetPath",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn try_new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnQueryInterface
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnQueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnAddRef
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnAddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnRelease
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnRelease
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        release(this)
    }

    /// The path, S_FALSE for none (an empty one is S_OK here, unlike the A method's).
    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetPath
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetPath
    #[win32_derive::dllexport]
    pub fn GetPath(
        ctx: &mut Context,
        this: u32,
        pszFile: u32,
        cch: i32,
        pfd: u32,
        _fFlags: u32,
    ) -> u32 {
        let path = link(this).path;
        if cch != 0 {
            clear_w(ctx, pszFile);
        }
        if let Some(p) = &path {
            put_w(ctx, pszFile, cch, p);
        }
        // An empty path is S_OK, but there is nothing to look up (Wine's GetFileAttributesEx
        // of "" fails, PathFindFileName is ""): the structure stays zeroed.
        find_data(ctx, pfd, path.as_deref().filter(|p| !p.is_empty()), true);
        if path.is_some() { S_OK } else { S_FALSE }
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetIDList
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetIDList
    #[win32_derive::dllexport]
    pub fn GetIDList(ctx: &mut Context, this: u32, ppidl: u32) -> u32 {
        get_id_list(ctx, this, ppidl)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetIDList
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetIDList
    #[win32_derive::dllexport]
    pub fn SetIDList(_ctx: &mut Context, _this: u32, _pidl: u32) -> u32 {
        set_id_list()
    }

    /// Wine clears the buffer's first character even for cch 0.
    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetDescription
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetDescription
    #[win32_derive::dllexport]
    pub fn GetDescription(ctx: &mut Context, this: u32, pszName: u32, cch: i32) -> u32 {
        clear_w(ctx, pszName);
        if let Some(s) = link(this).description {
            put_w(ctx, pszName, cch, &s);
        }
        S_OK
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetDescription
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetDescription
    #[win32_derive::dllexport]
    pub fn SetDescription(ctx: &mut Context, this: u32, pszName: u32) -> u32 {
        let s = opt_w(ctx, pszName);
        set(this, |l| l.description = s)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetWorkingDirectory
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetWorkingDirectory
    #[win32_derive::dllexport]
    pub fn GetWorkingDirectory(ctx: &mut Context, this: u32, pszDir: u32, cch: i32) -> u32 {
        get_w(ctx, pszDir, cch, link(this).work_dir)
    }

    /// NULL: the directory cleared, then E_OUTOFMEMORY, as Wine (free, then its wcsdup of
    /// NULL fails). The A method keeps the old one (it fails before calling this).
    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetWorkingDirectory
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetWorkingDirectory
    #[win32_derive::dllexport]
    pub fn SetWorkingDirectory(ctx: &mut Context, this: u32, pszDir: u32) -> u32 {
        match opt_w(ctx, pszDir) {
            Some(s) => set(this, |l| l.work_dir = Some(s)),
            None => {
                with(this, |o| o.link.work_dir = None);
                E_OUTOFMEMORY
            }
        }
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetArguments
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetArguments
    #[win32_derive::dllexport]
    pub fn GetArguments(ctx: &mut Context, this: u32, pszArgs: u32, cch: i32) -> u32 {
        get_w(ctx, pszArgs, cch, link(this).args)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetArguments
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetArguments
    #[win32_derive::dllexport]
    pub fn SetArguments(ctx: &mut Context, this: u32, pszArgs: u32) -> u32 {
        let s = opt_w(ctx, pszArgs);
        set(this, |l| l.args = s)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetHotkey
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetHotkey
    #[win32_derive::dllexport]
    pub fn GetHotkey(ctx: &mut Context, this: u32, pwHotkey: u32) -> u32 {
        get_hotkey(ctx, this, pwHotkey)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetHotkey
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetHotkey
    #[win32_derive::dllexport]
    pub fn SetHotkey(_ctx: &mut Context, this: u32, wHotkey: u16) -> u32 {
        set(this, |l| l.hotkey = wHotkey)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetShowCmd
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetShowCmd
    #[win32_derive::dllexport]
    pub fn GetShowCmd(ctx: &mut Context, this: u32, piShowCmd: u32) -> u32 {
        get_show_cmd(ctx, this, piShowCmd)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetShowCmd
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetShowCmd
    #[win32_derive::dllexport]
    pub fn SetShowCmd(_ctx: &mut Context, this: u32, iShowCmd: i32) -> u32 {
        set(this, |l| l.show_cmd = iShowCmd)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnGetIconLocation
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnGetIconLocation
    #[win32_derive::dllexport]
    pub fn GetIconLocation(
        ctx: &mut Context,
        this: u32,
        pszIconPath: u32,
        cch: i32,
        piIcon: u32,
    ) -> u32 {
        let l = link(this);
        if piIcon == 0 {
            return E_POINTER;
        }
        ctx.memory.write::<i32>(piIcon, l.icon_index);
        match l.icon_path {
            Some(p) => put_w(ctx, pszIconPath, cch, &p),
            None => clear_w(ctx, pszIconPath),
        }
        S_OK
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetIconLocation
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetIconLocation
    #[win32_derive::dllexport]
    pub fn SetIconLocation(ctx: &mut Context, this: u32, pszIconPath: u32, iIcon: i32) -> u32 {
        let s = opt_w(ctx, pszIconPath);
        set(this, |l| {
            l.icon_path = s;
            l.icon_index = iIcon;
        })
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetRelativePath
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetRelativePath
    #[win32_derive::dllexport]
    pub fn SetRelativePath(ctx: &mut Context, this: u32, pszPathRel: u32, _dwReserved: u32) -> u32 {
        let s = opt_w(ctx, pszPathRel);
        if s.is_none() {
            // Wine's W method frees the old path before its wcsdup of NULL fails.
            with(this, |o| o.link.relative = None);
        }
        set_relative_path(this, s)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnResolve
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnResolve
    #[win32_derive::dllexport]
    pub fn Resolve(_ctx: &mut Context, this: u32, _hwnd: u32, _fFlags: u32) -> u32 {
        resolve(this)
    }

    // Wine: dlls/shell32/shelllink.c IShellLinkW_fnSetPath
    // provenance: wine-informed dlls/shell32/shelllink.c IShellLinkW_fnSetPath
    #[win32_derive::dllexport]
    pub fn SetPath(ctx: &mut Context, this: u32, pszFile: u32) -> u32 {
        match opt_w(ctx, pszFile) {
            Some(s) => set_path(this, &s),
            None => E_INVALIDARG,
        }
    }
}

/// IPersistFile on the link: the .lnk file.
pub mod IPersistFile {
    use super::*;

    com_methods!(
        "IPersistFile",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetClassID",
            "IsDirty",
            "Load",
            "Save",
            "SaveCompleted",
            "GetCurFile",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn try_new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/shell32/shelllink.c IPersistFile_fnQueryInterface
    // provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnQueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/shell32/shelllink.c IPersistFile_fnAddRef
    // provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnAddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }

    // Wine: dlls/shell32/shelllink.c IPersistFile_fnRelease
    // provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnRelease
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        release(this)
    }

    // Wine: dlls/shell32/shelllink.c IPersistFile_fnGetClassID
    // provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnGetClassID
    #[win32_derive::dllexport]
    pub fn GetClassID(ctx: &mut Context, _this: u32, pClassID: u32) -> u32 {
        if pClassID == 0 {
            return E_POINTER;
        }
        ctx.memory.write(pClassID, guid_bytes(CLSID_SHELLLINK));
        S_OK
    }

    // Wine: dlls/shell32/shelllink.c IPersistFile_fnIsDirty
    // provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnIsDirty
    #[win32_derive::dllexport]
    pub fn IsDirty(_ctx: &mut Context, this: u32) -> u32 {
        if with(this, |o| o.dirty).unwrap_or(false) {
            S_OK
        } else {
            S_FALSE
        }
    }

    // Wine: dlls/shell32/shelllink.c IPersistFile_fnLoad
    // provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnLoad
    #[win32_derive::dllexport]
    pub fn Load(ctx: &mut Context, this: u32, pszFileName: u32, dwMode: u32) -> u32 {
        // STGM_WRITE, STGM_READWRITE, STGM_CREATE: the file is opened for reading only.
        if dwMode & 0x1003 != 0 {
            crate::faked::faked!(
                "shell32",
                "ShellLink IPersistFile::Load: a write or create mode is ignored (read only)"
            );
        }
        match opt_w(ctx, pszFileName) {
            Some(name) => load(this, &name),
            None => E_INVALIDARG,
        }
    }

    /// Writes the .lnk file. Wine then runs winemenubuilder on it (a desktop entry for the
    /// host); Windows doesn't, and neither does this.
    // Wine: dlls/shell32/shelllink.c IPersistFile_fnSave
    // provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnSave
    #[win32_derive::dllexport]
    pub fn Save(ctx: &mut Context, this: u32, pszFileName: u32, fRemember: bool) -> u32 {
        let name = opt_w(ctx, pszFileName);
        save(this, name, fRemember)
    }

    /// Nothing to do: S_OK, as Wine's (a FIXME stub there) and as the method's contract
    /// allows (the object isn't kept from writing its file between Save and SaveCompleted).
    // Wine: dlls/shell32/shelllink.c IPersistFile_fnSaveCompleted
    // provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnSaveCompleted
    #[win32_derive::dllexport]
    pub fn SaveCompleted(_ctx: &mut Context, _this: u32, _pszFileName: u32) -> u32 {
        S_OK
    }

    /// The current file in task memory (CoTaskMemAlloc: the process heap), S_FALSE and NULL
    /// for none.
    // Wine: dlls/shell32/shelllink.c IPersistFile_fnGetCurFile
    // provenance: wine-informed dlls/shell32/shelllink.c IPersistFile_fnGetCurFile
    #[win32_derive::dllexport]
    pub fn GetCurFile(ctx: &mut Context, this: u32, ppszFileName: u32) -> u32 {
        if ppszFileName == 0 {
            return E_POINTER;
        }
        let Some(file) = with(this, |o| o.file.clone()).flatten() else {
            ctx.memory.write::<u32>(ppszFileName, 0);
            return S_FALSE;
        };
        let mut bytes: Vec<u8> = file.iter().flat_map(|u| u.to_le_bytes()).collect();
        bytes.extend([0, 0]);
        let Ok(len) = u32::try_from(bytes.len()) else {
            return E_OUTOFMEMORY;
        };
        let Some(p) = crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, len)
        else {
            ctx.memory.write::<u32>(ppszFileName, 0);
            return E_OUTOFMEMORY;
        };
        crate::guest::write_bytes(&mut ctx.memory, p, &bytes);
        ctx.memory.write::<u32>(ppszFileName, p);
        S_OK
    }
}

#[cfg(test)]
#[path = "shelllink_tests.rs"]
mod tests;
