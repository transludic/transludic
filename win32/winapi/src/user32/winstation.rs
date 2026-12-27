//! Window stations: the process's own ("WinSta0"), plus the ones a program creates by name. They
//! are names and handles only. Atoms, the clipboard and desktops aren't kept per station, and
//! there are no desktops here.
// provenance-default: wine-informed (dlls/user32/winstation.c, dlls/win32u/winstation.c, server/winstation.c)

#![allow(non_snake_case)]

use std::collections::BTreeMap;
use std::sync::Mutex;

use runtime::Context;

use crate::kernel32::set_last_error;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
const ERROR_BUFFER_OVERFLOW: u32 = 111;
const CWF_CREATE_ONLY: u32 = 1;
const MAX_PATH: usize = 260;
const UOI_FLAGS: u32 = 1;
const UOI_NAME: u32 = 2;
const UOI_TYPE: u32 = 3;
const WSF_VISIBLE: u32 = 1;

/// The station CreateWindowStation/OpenWindowStation use for an empty or NULL name. Wine names it
/// "Service-0x<high>-<low>$" after the logon session's LUID
/// (dlls/user32/winstation.c winstation_default_name_once). There's no logon session here, so the
/// LUID is the well-known system one, 0x3e7.
const DEFAULT_NAME: &str = "Service-0x0-3e7$";

/// The first handle. Handles are multiples of 4, apart from kernel32's objects.
const FIRST_HANDLE: u32 = 0x00f0_0004;

struct Station {
    name: Vec<u16>,
    /// Open handles to it. It goes when the last one is closed, except the process's first one.
    handles: u32,
}

struct Stations {
    stations: BTreeMap<u32, Station>,
    /// handle -> station
    handles: BTreeMap<u32, u32>,
    next_handle: u32,
    next_station: u32,
    /// The process's window station handle (GetProcessWindowStation).
    process: u32,
}

static STATIONS: Mutex<Option<Stations>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Stations) -> R) -> R {
    let mut guard = STATIONS.lock().unwrap_or_else(|e| e.into_inner());
    let s = guard.get_or_insert_with(|| {
        let mut stations = BTreeMap::new();
        // The handle count starts at 2, so closing every handle never destroys WinSta0.
        stations.insert(
            0,
            Station {
                name: "WinSta0".encode_utf16().collect(),
                handles: 2,
            },
        );
        Stations {
            stations,
            handles: BTreeMap::from([(FIRST_HANDLE, 0)]),
            next_handle: FIRST_HANDLE + 4,
            next_station: 1,
            process: FIRST_HANDLE,
        }
    });
    f(s)
}

fn fold(c: u16) -> u16 {
    char::from_u32(c as u32)
        .and_then(|c| c.to_uppercase().next())
        .and_then(|c| u16::try_from(c as u32).ok())
        .unwrap_or(c)
}

fn same_name(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| fold(x) == fold(y))
}

impl Stations {
    fn find(&self, name: &[u16]) -> Option<u32> {
        self.stations
            .iter()
            .find(|(_, s)| same_name(&s.name, name))
            .map(|(&id, _)| id)
    }

    fn open_handle(&mut self, id: u32) -> u32 {
        let h = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(4);
        self.handles.insert(h, id);
        if let Some(s) = self.stations.get_mut(&id) {
            s.handles = s.handles.wrapping_add(1);
        }
        h
    }
}

/// The name a call is given: NULL or "" is the default station's (as Wine's
/// get_winstation_default_name). Err(error) for a name the call refuses.
fn station_name(ctx: &Context, addr: u32, ansi: bool) -> Result<Vec<u16>, u32> {
    let name = if addr == 0 {
        Vec::new()
    } else {
        super::guest_text(ctx, addr, ansi).unwrap_or_default()
    };
    // Wine: NtUserCreateWindowStation, and MultiByteToWideChar into a MAX_PATH buffer for the
    // A calls: ERROR_FILENAME_EXCED_RANGE.
    if name.len() >= MAX_PATH {
        return Err(ERROR_FILENAME_EXCED_RANGE);
    }
    if name.is_empty() {
        return Ok(DEFAULT_NAME.encode_utf16().collect());
    }
    // A name is one element of the window stations directory: one with a backslash names a path
    // there that doesn't exist (dlls/user32/tests/winstation.c test_handles: ERROR_PATH_NOT_FOUND).
    if name.contains(&(b'\\' as u16)) {
        return Err(ERROR_PATH_NOT_FOUND);
    }
    Ok(name)
}

fn create(ctx: &Context, addr: u32, ansi: bool, flags: u32) -> u32 {
    let name = match station_name(ctx, addr, ansi) {
        Ok(name) => name,
        Err(e) => {
            set_last_error(e);
            return 0;
        }
    };
    with(|s| match s.find(&name) {
        // Without CWF_CREATE_ONLY the existing one is opened (OBJ_OPENIF, STATUS_OBJECT_NAME_EXISTS).
        Some(_) if flags & CWF_CREATE_ONLY != 0 => {
            set_last_error(ERROR_ALREADY_EXISTS);
            0
        }
        Some(id) => {
            set_last_error(ERROR_ALREADY_EXISTS);
            s.open_handle(id)
        }
        None => {
            let id = s.next_station;
            s.next_station = s.next_station.wrapping_add(1);
            s.stations.insert(id, Station { name, handles: 0 });
            set_last_error(0);
            s.open_handle(id)
        }
    })
}

fn open(ctx: &Context, addr: u32, ansi: bool) -> u32 {
    let name = match station_name(ctx, addr, ansi) {
        Ok(name) => name,
        Err(e) => {
            set_last_error(e);
            return 0;
        }
    };
    with(|s| match s.find(&name) {
        Some(id) => s.open_handle(id),
        None => {
            set_last_error(ERROR_FILE_NOT_FOUND);
            0
        }
    })
}

/// Wine: dlls/user32/winstation.c CreateWindowStationA -> CreateWindowStationW
/// (NtUserCreateWindowStation): a NULL or empty name is the default station's; an existing
/// station is opened (ERROR_ALREADY_EXISTS) unless CWF_CREATE_ONLY.
#[win32_derive::dllexport(nolock)]
pub fn CreateWindowStationA(
    ctx: &mut Context,
    lpwinsta: u32,
    dwFlags: u32,
    _dwDesiredAccess: u32,
    _lpsa: u32,
) -> u32 {
    create(ctx, lpwinsta, true, dwFlags)
}

/// Wine: dlls/user32/winstation.c CreateWindowStationW.
#[win32_derive::dllexport(nolock)]
pub fn CreateWindowStationW(
    ctx: &mut Context,
    lpwinsta: u32,
    dwFlags: u32,
    _dwDesiredAccess: u32,
    _lpsa: u32,
) -> u32 {
    create(ctx, lpwinsta, false, dwFlags)
}

/// Wine: dlls/user32/winstation.c OpenWindowStationA -> OpenWindowStationW
/// (NtUserOpenWindowStation): a new handle to a station by name; ERROR_FILE_NOT_FOUND when there's
/// none.
#[win32_derive::dllexport(nolock)]
pub fn OpenWindowStationA(
    ctx: &mut Context,
    lpszWinSta: u32,
    _fInherit: bool,
    _dwDesiredAccess: u32,
) -> u32 {
    open(ctx, lpszWinSta, true)
}

/// Wine: dlls/user32/winstation.c OpenWindowStationW.
#[win32_derive::dllexport(nolock)]
pub fn OpenWindowStationW(
    ctx: &mut Context,
    lpszWinSta: u32,
    _fInherit: bool,
    _dwDesiredAccess: u32,
) -> u32 {
    open(ctx, lpszWinSta, false)
}

/// Wine: dlls/win32u/winstation.c NtUserCloseWindowStation and server/winstation.c
/// (close_winstation; winstation_close_handle refuses the process's station handle:
/// ERROR_ACCESS_DENIED). A handle that isn't a station's is ERROR_INVALID_HANDLE. A station goes
/// with its last handle.
#[win32_derive::dllexport(nolock)]
pub fn CloseWindowStation(_ctx: &mut Context, hWinSta: u32) -> bool {
    with(|s| {
        let Some(&id) = s.handles.get(&hWinSta) else {
            set_last_error(ERROR_INVALID_HANDLE);
            return false;
        };
        if hWinSta == s.process {
            set_last_error(ERROR_ACCESS_DENIED);
            return false;
        }
        s.handles.remove(&hWinSta);
        if let Some(st) = s.stations.get_mut(&id) {
            st.handles = st.handles.saturating_sub(1);
            if st.handles == 0 {
                s.stations.remove(&id);
            }
        }
        true
    })
}

/// Wine: dlls/win32u/winstation.c NtUserGetProcessWindowStation: the process's station handle,
/// the same one on every call.
#[win32_derive::dllexport(nolock)]
pub fn GetProcessWindowStation(_ctx: &mut Context) -> u32 {
    with(|s| s.process)
}

/// Wine: dlls/win32u/winstation.c NtUserSetProcessWindowStation (server set_process_winstation):
/// any station handle becomes the process's; another handle is ERROR_INVALID_HANDLE.
#[win32_derive::dllexport(nolock)]
pub fn SetProcessWindowStation(_ctx: &mut Context, hWinSta: u32) -> bool {
    with(|s| {
        if !s.handles.contains_key(&hWinSta) {
            set_last_error(ERROR_INVALID_HANDLE);
            return false;
        }
        s.process = hWinSta;
        true
    })
}

/// Writes to guest memory; a bad pointer is ERROR_NOACCESS (FALSE), as the call faulting would be
/// caught by Wine's syscall layer.
fn put(ctx: &mut Context, addr: u32, bytes: &[u8]) -> bool {
    if addr != 0 && crate::guest::write_bytes(&mut ctx.memory, addr, bytes) {
        return true;
    }
    set_last_error(998); // ERROR_NOACCESS
    false
}

/// A station's UOI_NAME or UOI_TYPE text (with its NUL), or Err(error).
fn object_text(handle: u32, index: u32) -> Result<Vec<u16>, u32> {
    with(|s| {
        let id = s.handles.get(&handle).ok_or(ERROR_INVALID_HANDLE)?;
        let mut text = match index {
            UOI_NAME => s
                .stations
                .get(id)
                .map(|st| st.name.clone())
                .unwrap_or_default(),
            _ => "WindowStation".encode_utf16().collect(),
        };
        text.push(0);
        Ok(text)
    })
}

/// UOI_FLAGS: a USEROBJECTFLAGS (fInherit, fReserved, dwFlags); WinSta0 is the visible one
/// (WSF_VISIBLE).
fn object_flags(
    ctx: &mut Context,
    handle: u32,
    pvInfo: u32,
    nLength: u32,
    lpnLengthNeeded: u32,
) -> bool {
    let Some(visible) = with(|s| s.handles.get(&handle).map(|&id| id == 0)) else {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    if lpnLengthNeeded != 0 {
        put(ctx, lpnLengthNeeded, &12u32.to_le_bytes());
    }
    if nLength < 12 {
        set_last_error(ERROR_BUFFER_OVERFLOW);
        return false;
    }
    let flags = if visible { WSF_VISIBLE } else { 0 };
    let mut info = vec![0u8; 8];
    info.extend_from_slice(&flags.to_le_bytes());
    put(ctx, pvInfo, &info)
}

/// Wine: dlls/user32/winstation.c GetUserObjectInformationA: UOI_NAME and UOI_TYPE converted to
/// ANSI; too small a buffer is ERROR_INSUFFICIENT_BUFFER with the needed size in UTF-16 bytes.
/// Other indexes as dlls/win32u/winstation.c NtUserGetObjectInformation (UOI_FLAGS, else
/// ERROR_INVALID_PARAMETER). Only window stations are user objects here.
#[win32_derive::dllexport(nolock)]
pub fn GetUserObjectInformationA(
    ctx: &mut Context,
    hObj: u32,
    nIndex: u32,
    pvInfo: u32,
    nLength: u32,
    lpnLengthNeeded: u32,
) -> bool {
    match nIndex {
        UOI_NAME | UOI_TYPE => {
            let text = match object_text(hObj, nIndex) {
                Ok(text) => text,
                Err(e) => {
                    set_last_error(e);
                    return false;
                }
            };
            let ansi: Vec<u8> = text
                .iter()
                .map(|&c| crate::kernel32::unicode_to_cp1252(c).unwrap_or(b'?'))
                .collect();
            if lpnLengthNeeded != 0 {
                let needed = if ansi.len() as u32 > nLength {
                    (text.len() as u32).saturating_mul(2)
                } else {
                    ansi.len() as u32
                };
                put(ctx, lpnLengthNeeded, &needed.to_le_bytes());
            }
            if ansi.len() as u32 > nLength {
                set_last_error(ERROR_INSUFFICIENT_BUFFER);
                return false;
            }
            pvInfo == 0 || put(ctx, pvInfo, &ansi)
        }
        UOI_FLAGS => object_flags(ctx, hObj, pvInfo, nLength, lpnLengthNeeded),
        _ => {
            set_last_error(ERROR_INVALID_PARAMETER);
            false
        }
    }
}

/// Wine: dlls/win32u/winstation.c NtUserGetObjectInformation: the needed size in bytes is set
/// first; a smaller buffer is ERROR_INSUFFICIENT_BUFFER.
#[win32_derive::dllexport(nolock)]
pub fn GetUserObjectInformationW(
    ctx: &mut Context,
    hObj: u32,
    nIndex: u32,
    pvInfo: u32,
    nLength: u32,
    lpnLengthNeeded: u32,
) -> bool {
    match nIndex {
        UOI_NAME | UOI_TYPE => {
            let text = match object_text(hObj, nIndex) {
                Ok(text) => text,
                Err(e) => {
                    set_last_error(e);
                    return false;
                }
            };
            let size = (text.len() as u32).saturating_mul(2);
            if lpnLengthNeeded != 0 {
                put(ctx, lpnLengthNeeded, &size.to_le_bytes());
            }
            if nLength < size {
                set_last_error(ERROR_INSUFFICIENT_BUFFER);
                return false;
            }
            let bytes: Vec<u8> = text.iter().flat_map(|c| c.to_le_bytes()).collect();
            put(ctx, pvInfo, &bytes)
        }
        UOI_FLAGS => object_flags(ctx, hObj, pvInfo, nLength, lpnLengthNeeded),
        _ => {
            set_last_error(ERROR_INVALID_PARAMETER);
            false
        }
    }
}
