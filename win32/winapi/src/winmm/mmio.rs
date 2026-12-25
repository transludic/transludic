//! MCI (mciSendCommandA). The mmio* file API is in mmio_wine.rs.

use runtime::Context;

const MCIERR_BASE: u32 = 256;
const MCIERR_NULL_PARAMETER_BLOCK: u32 = MCIERR_BASE + 41;
const MCI_ALL_DEVICE_ID: u32 = 0xffff;

// provenance: wine-informed dlls/winmm/mci.c MCI_Open (LGPL-2.1-or-later)
/// MCI_OPEN: the parameter checks Wine makes before it looks for the device's driver, then
/// MCIERR_CANNOT_LOAD_DRIVER: no MCI driver exists here (faked).
// Wine: dlls/winmm/mci.c MCI_Open (NULL parameters, a NULL type name or element name:
// MCIERR_NULL_PARAMETER_BLOCK; MCI_OPEN_TYPE_ID outside MCI_DEVTYPE_FIRST..=LAST:
// MCIERR_BAD_INTEGER; MCI_OPEN_ELEMENT_ID: MCIERR_UNRECOGNIZED_KEYWORD; an element without a
// type: MCI_GetDevTypeFromFileName, MCIERR_EXTENSION_NOT_FOUND unless the registry names it; no
// type then: MCIERR_INVALID_DEVICE_NAME; MCI_OPEN_ALIAS with a NULL alias:
// MCIERR_NULL_PARAMETER_BLOCK; then MCI_LoadMciDriver)
fn mci_open(ctx: &mut Context, flags: u32, parms: u32) -> u32 {
    // MCI_OPEN_PARMSA: dwCallback, wDeviceID, lpstrDeviceType, lpstrElementName, lpstrAlias.
    if parms == 0 {
        return MCIERR_NULL_PARAMETER_BLOCK;
    }
    let Some([_, _, dev_type, element, alias]) =
        crate::Ptr::<[u32; 5]>::new(parms).read(&ctx.memory)
    else {
        crate::guest::bad_pointer("mciSendCommandA MCI_OPEN", parms);
        return MCIERR_NULL_PARAMETER_BLOCK;
    };
    mci_open_fields(flags, dev_type, element, alias)
}

const MCI_OPEN_ELEMENT: u32 = 0x200;
const MCI_OPEN_TYPE: u32 = 0x2000;

/// MCI_OPEN's answer from MCI_OPEN_PARMSA's fields: `dev_type` is a type id under
/// MCI_OPEN_TYPE_ID, else, as `element` and `alias`, a string pointer of which only its
/// nullness is read (mciSendStringA passes 1 for a string it parsed).
// provenance: wine-informed dlls/winmm/mci.c MCI_Open (LGPL-2.1-or-later), as mci_open above
fn mci_open_fields(flags: u32, dev_type: u32, element: u32, alias: u32) -> u32 {
    const MCIERR_UNRECOGNIZED_KEYWORD: u32 = MCIERR_BASE + 3;
    const MCIERR_CANNOT_LOAD_DRIVER: u32 = MCIERR_BASE + 10;
    const MCIERR_BAD_INTEGER: u32 = MCIERR_BASE + 14;
    const MCIERR_INVALID_DEVICE_NAME: u32 = MCIERR_BASE + 7;
    const MCIERR_EXTENSION_NOT_FOUND: u32 = MCIERR_BASE + 25;
    const MCI_OPEN_ALIAS: u32 = 0x400;
    const MCI_OPEN_ELEMENT_ID: u32 = 0x800;
    const MCI_OPEN_TYPE_ID: u32 = 0x1000;
    const MCI_DEVTYPE_FIRST: u32 = 513;
    const MCI_DEVTYPE_LAST: u32 = 523;
    if flags & MCI_OPEN_TYPE != 0 {
        if flags & MCI_OPEN_TYPE_ID != 0 {
            if !(MCI_DEVTYPE_FIRST..=MCI_DEVTYPE_LAST).contains(&(dev_type & 0xffff)) {
                return MCIERR_BAD_INTEGER;
            }
        } else if dev_type == 0 {
            return MCIERR_NULL_PARAMETER_BLOCK;
        }
    }
    if flags & MCI_OPEN_ELEMENT != 0 {
        if flags & MCI_OPEN_ELEMENT_ID != 0 {
            return MCIERR_UNRECOGNIZED_KEYWORD;
        }
        if element == 0 {
            return MCIERR_NULL_PARAMETER_BLOCK;
        }
        if flags & MCI_OPEN_TYPE == 0 {
            // The device type from the element's extension, under HKLM's "MCI Extensions": that
            // key isn't in this registry, so no extension names a device (nor is any drive a
            // CD-ROM drive).
            crate::faked::faked!(
                "winmm",
                "mciSendCommand MCI_OPEN by element: no MCI Extensions registry key, MCIERR_EXTENSION_NOT_FOUND"
            );
            return MCIERR_EXTENSION_NOT_FOUND;
        }
    }
    if flags & (MCI_OPEN_TYPE | MCI_OPEN_ELEMENT) == 0 {
        return MCIERR_INVALID_DEVICE_NAME;
    }
    if flags & MCI_OPEN_ALIAS != 0 && alias == 0 {
        return MCIERR_NULL_PARAMETER_BLOCK;
    }
    crate::faked::faked!(
        "winmm",
        "mciSendCommand MCI_OPEN: no MCI drivers (CD audio, MIDI sequencer, AVI, wave): MCIERR_CANNOT_LOAD_DRIVER"
    );
    MCIERR_CANNOT_LOAD_DRIVER
}

// provenance: wine-informed dlls/winmm/mci.c MCI_SysInfo (LGPL-2.1-or-later)
/// MCI_SYSINFO: Wine's checks; MCI_SYSINFO_QUANTITY counts no drivers, installed or open (Wine
/// counts the 7 it installs, and 1 of a CD audio, wave or sequencer type: faked); NAME finds
/// none to name (MCIERR_OUTOFRANGE; Wine names its drivers: faked), INSTALLNAME no open device.
// Wine: dlls/winmm/mci.c MCI_SysInfo (NULL parameters MCIERR_NULL_PARAMETER_BLOCK, a NULL
// lpstrReturn or a dwRetSize below a DWORD MCIERR_PARAM_OVERFLOW; the quantity written to
// lpstrReturn, the call's own answer MCI_INTEGER_RETURNED, which mciSendCommandA gives as 0;
// INSTALLNAME of no open device MCIERR_CANNOT_USE_ALL or MCIERR_INVALID_DEVICE_NAME; NAME past
// the drivers or aliases MCIERR_OUTOFRANGE; no query flag MCIERR_UNRECOGNIZED_KEYWORD)
fn mci_sysinfo(ctx: &mut Context, all: bool, flags: u32, parms: u32) -> u32 {
    const MCIERR_UNRECOGNIZED_KEYWORD: u32 = MCIERR_BASE + 3;
    const MCIERR_INVALID_DEVICE_NAME: u32 = MCIERR_BASE + 7;
    const MCIERR_CANNOT_USE_ALL: u32 = MCIERR_BASE + 23;
    const MCIERR_OUTOFRANGE: u32 = MCIERR_BASE + 26;
    const MCI_SYSINFO_NAME: u32 = 0x400;
    const MCI_SYSINFO_INSTALLNAME: u32 = 0x800;
    const MCIERR_PARAM_OVERFLOW: u32 = MCIERR_BASE + 12;
    const MCI_SYSINFO_QUANTITY: u32 = 0x100;
    const MCI_SYSINFO_OPEN: u32 = 0x200;
    const MCI_NOTIFY: u32 = 1;
    const MCI_WAIT: u32 = 2;
    // MCI_SYSINFO_PARMSA: dwCallback, lpstrReturn, dwRetSize, dwNumber, wDeviceType.
    if parms == 0 {
        return MCIERR_NULL_PARAMETER_BLOCK;
    }
    let Some([_, out, size]) = crate::Ptr::<[u32; 3]>::new(parms).read(&ctx.memory) else {
        crate::guest::bad_pointer("mciSendCommandA MCI_SYSINFO", parms);
        return MCIERR_NULL_PARAMETER_BLOCK;
    };
    if out == 0 {
        return MCIERR_PARAM_OVERFLOW;
    }
    match flags & !(MCI_SYSINFO_OPEN | MCI_NOTIFY | MCI_WAIT) {
        MCI_SYSINFO_QUANTITY => {}
        // No device is ever open: of MCI_ALL_DEVICE_ID MCIERR_CANNOT_USE_ALL, of a device id
        // MCIERR_INVALID_DEVICE_NAME.
        MCI_SYSINFO_INSTALLNAME if all => return MCIERR_CANNOT_USE_ALL,
        MCI_SYSINFO_INSTALLNAME => return MCIERR_INVALID_DEVICE_NAME,
        // The nth open alias: none open. The nth installed driver, or of a type: none here
        // (Wine names its registry's drivers, and its one of each known type: faked).
        MCI_SYSINFO_NAME => {
            if flags & MCI_SYSINFO_OPEN == 0 {
                crate::faked::faked!(
                    "winmm",
                    "mciSendCommand MCI_SYSINFO_NAME: no MCI drivers to name (MCIERR_OUTOFRANGE; Wine names its installed ones)"
                );
            }
            return MCIERR_OUTOFRANGE;
        }
        _ => return MCIERR_UNRECOGNIZED_KEYWORD,
    }
    if size < 4 {
        return MCIERR_PARAM_OVERFLOW;
    }
    if flags & MCI_SYSINFO_OPEN == 0 {
        crate::faked::faked!(
            "winmm",
            "mciSendCommand MCI_SYSINFO_QUANTITY: no MCI drivers installed (Wine counts its 7, or 1 of a CD/wave/sequencer type)"
        );
    }
    // Installed or open, of all types or of one: none.
    if !crate::guest::write_bytes(&mut ctx.memory, out, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("mciSendCommandA MCI_SYSINFO", out);
        return MCIERR_PARAM_OVERFLOW;
    }
    if flags & MCI_NOTIFY != 0 {
        // Wine posts MM_MCINOTIFY (MCI_NOTIFY_SUCCESSFUL) to dwCallback on success.
        crate::faked::faked!(
            "winmm",
            "mciSendCommand MCI_SYSINFO with MCI_NOTIFY: no MM_MCINOTIFY posted"
        );
    }
    0
}

/// Shared dispatch for mciSendCommandA and mciSendCommandW.
// provenance: wine-informed dlls/winmm/mci.c mciSendCommandA, mciSendCommandW, MCI_SendCommand (LGPL-2.1-or-later)
fn mci_send_command(ctx: &mut Context, mciId: u32, uMsg: u32, dwParam1: u32, dwParam2: u32) -> u32 {
    const MCIERR_BASE: u32 = 256;
    const MCIERR_INVALID_DEVICE_ID: u32 = MCIERR_BASE + 1;
    const MCIERR_CANNOT_USE_ALL: u32 = MCIERR_BASE + 23;
    const MCI_OPEN: u32 = 0x0803;
    const MCI_CLOSE: u32 = 0x0804;
    const MCI_STOP: u32 = 0x0808;
    const MCI_PAUSE: u32 = 0x0809;
    const MCI_SYSINFO: u32 = 0x0810;
    let all = mciId & 0xffff == MCI_ALL_DEVICE_ID;
    match uMsg & 0xffff {
        MCI_OPEN => mci_open(ctx, dwParam1, dwParam2),
        // Wine: dlls/winmm/mci.c MCI_SendCommand: MCI_CLOSE, MCI_STOP and MCI_PAUSE iterate
        // open devices for MCI_ALL_DEVICE_ID and succeed (0) when none are open (mcicda.c:606).
        MCI_CLOSE | MCI_STOP | MCI_PAUSE if all => 0,
        MCI_SYSINFO => mci_sysinfo(ctx, all, dwParam1, dwParam2),
        _ if all => MCIERR_CANNOT_USE_ALL,
        _ => MCIERR_INVALID_DEVICE_ID,
    }
}

// provenance: wine-informed dlls/winmm/mci.c mciSendCommandA, MCI_SendCommand (LGPL-2.1-or-later)
/// mciSendCommandA: no MCI device can be opened here (no CD audio, sequencer, AVI or wave
/// drivers), so it answers as Wine does when the device's driver won't load: MCI_OPEN is
/// MCIERR_CANNOT_LOAD_DRIVER (MCIERR_NULL_PARAMETER_BLOCK without parameters), a command to a
/// device id MCIERR_INVALID_DEVICE_ID (none is ever open), MCI_CLOSE/MCI_STOP/MCI_PAUSE of
/// MCI_ALL_DEVICE_ID 0 (nothing open), MCI_SYSINFO as mci_sysinfo, any other command to
/// MCI_ALL_DEVICE_ID MCIERR_CANNOT_USE_ALL.
// Wine: dlls/winmm/mci.c mciSendCommandA -> MCI_SendCommand
#[win32_derive::dllexport]
pub fn mciSendCommandA(
    ctx: &mut Context,
    mciId: u32,
    uMsg: u32,
    dwParam1: u32,
    dwParam2: u32,
) -> u32 {
    mci_send_command(ctx, mciId, uMsg, dwParam1, dwParam2)
}

/// mciSendCommandW: wide counterpart of mciSendCommandA (same 32-bit parameter block layouts for
/// MCI_OPEN and MCI_SYSINFO).
// Wine: dlls/winmm/mci.c mciSendCommandW -> MCI_SendCommand
#[win32_derive::dllexport]
pub fn mciSendCommandW(
    ctx: &mut Context,
    mciId: u32,
    uMsg: u32,
    dwParam1: u32,
    dwParam2: u32,
) -> u32 {
    mci_send_command(ctx, mciId, uMsg, dwParam1, dwParam2)
}

/// mciGetDeviceIDA: returns MCI_ALL_DEVICE_ID (0xffff) for "all" (case-insensitive), and 0 for
/// any other name since no MCI devices are open.
// Wine: dlls/winmm/mci.c mciGetDeviceIDA -> mciGetDeviceIDW
#[win32_derive::dllexport]
pub fn mciGetDeviceIDA(ctx: &mut Context, lpstrName: u32) -> u32 {
    if lpstrName == 0 {
        return 0;
    }
    let Some(name) = crate::guest::cstr(&ctx.memory, lpstrName) else {
        crate::guest::bad_pointer("mciGetDeviceIDA lpstrName", lpstrName);
        return 0;
    };
    if name.eq_ignore_ascii_case(b"all") {
        MCI_ALL_DEVICE_ID
    } else {
        0
    }
}

/// mciSendStringA: the command string's verb and device, answered as mciSendCommandA answers
/// the command (no MCI driver exists here, so no device is ever open).
/// - an empty string: MCIERR_MISSING_COMMAND_STRING; a known verb without a device:
///   MCIERR_MISSING_DEVICE_NAME; an unknown verb: MCIERR_UNRECOGNIZED_COMMAND (faked: no
///   driver command tables are parsed);
/// - `sysinfo <device> <quantity|name <n>|installname> [open] [wait] [notify]`: parsed per
///   Wine's MCI_SYSINFO rules; `quantity` writes `"0"` to the return buffer;
/// - a device name that isn't an installed type (MCI_INSTALLED_TYPES) or a file name:
///   MCIERR_INVALID_DEVICE_NAME;
/// - `open <device>`: MCI_OPEN by type name, or by element for a file name (a '.', '\\' or
///   ':' in it), so MCIERR_CANNOT_LOAD_DRIVER (CD audio included) or MCIERR_EXTENSION_NOT_FOUND;
/// - `close/stop/pause all`: 0 (nothing open); another core verb to `all`: MCIERR_CANNOT_USE_ALL,
///   a device type's verb (cue, put, ...): MCIERR_UNRECOGNIZED_COMMAND;
/// - `close <device>`: MCIERR_INVALID_DEVICE_NAME (not open; faked: no oracle);
/// - any other verb to a device: the device is auto-opened first, which with `notify` is
///   MCIERR_NOTIFY_ON_AUTO_OPEN (native, before the open is tried), and otherwise fails as
///   `open <device>` does (CD audio: the "set cdaudio audio all on|off" of Abe's Oddysee).
/// A non-NULL return buffer of non-zero length holds "" when no text was returned.
// provenance: wine-informed dlls/winmm/tests/mci.c and mcicda.c expectations (LGPL-2.1-or-later)
// Wine: dlls/winmm/mci.c mciSendStringA
#[win32_derive::dllexport]
pub fn mciSendStringA(
    ctx: &mut Context,
    lpstrCommand: u32,
    lpstrReturnString: u32,
    uReturnLength: u32,
    hwndCallback: u32,
) -> u32 {
    let _ = hwndCallback;
    let (err, wrote) = mci_string(ctx, lpstrCommand, lpstrReturnString, uReturnLength);
    if !wrote && lpstrReturnString != 0 && uReturnLength != 0 {
        if !crate::guest::write_bytes(&mut ctx.memory, lpstrReturnString, &[0]) {
            crate::guest::bad_pointer("mciSendStringA lpstrReturnString", lpstrReturnString);
        }
    }
    err
}

/// The first of the verbs only device types' command tables have (mmsystem.h's MCI_CUE on); the
/// ones before it, and MCI_LOAD and MCI_RESUME, are the core table's.
const MCI_FIRST_DEVICE_VERB: u32 = 0x830;
const MCI_LOAD: u32 = 0x850;
const MCI_RESUME: u32 = 0x855;

/// The command strings' verbs: mmsystem.h's MCI_* commands.
const MCI_VERBS: &[(&str, u32)] = &[
    ("open", 0x803),
    ("close", 0x804),
    ("escape", 0x805),
    ("play", 0x806),
    ("seek", 0x807),
    ("stop", 0x808),
    ("pause", 0x809),
    ("info", 0x80a),
    ("capability", 0x80b),
    ("spin", 0x80c),
    ("set", 0x80d),
    ("step", 0x80e),
    ("record", 0x80f),
    ("sysinfo", 0x810),
    ("break", 0x811),
    ("sound", 0x812),
    ("save", 0x813),
    ("status", 0x814),
    ("cue", 0x830),
    ("realize", 0x840),
    ("window", 0x841),
    ("put", 0x842),
    ("where", 0x843),
    ("freeze", 0x844),
    ("unfreeze", 0x845),
    ("load", 0x850),
    ("cut", 0x851),
    ("copy", 0x852),
    ("paste", 0x853),
    ("update", 0x854),
    ("resume", 0x855),
    ("delete", 0x856),
];

/// The installed MCI device types (Windows' system.ini [mci], Wine's loader/wine.inf [MCI]).
const MCI_INSTALLED_TYPES: &[&str] = &[
    "avivideo",
    "cdaudio",
    "sequencer",
    "waveaudio",
    "mpegvideo",
    "mpegvideo2",
    "vcr",
];

/// The words of a command string: blank-separated, a "quoted" word whole without its quotes.
fn mci_words(s: &[u8]) -> Vec<&[u8]> {
    let mut words = Vec::new();
    let mut rest = s;
    loop {
        let start = rest.iter().position(|c| !c.is_ascii_whitespace());
        let Some(start) = start else { break };
        rest = rest.get(start..).unwrap_or_default();
        if let Some(quoted) = rest.strip_prefix(b"\"") {
            let end = quoted
                .iter()
                .position(|&c| c == b'"')
                .unwrap_or(quoted.len());
            words.push(quoted.get(..end).unwrap_or_default());
            rest = quoted.get(end.saturating_add(1)..).unwrap_or_default();
        } else {
            let end = rest
                .iter()
                .position(|c| c.is_ascii_whitespace())
                .unwrap_or(rest.len());
            words.push(rest.get(..end).unwrap_or_default());
            rest = rest.get(end..).unwrap_or_default();
        }
    }
    words
}

/// Known MCI_DEVTYPE_* resource names accepted by `sysinfo <type> quantity|name`
/// (Wine: dlls/winmm/winmm_res.rc MCI_DEVTYPE_VCR..MCI_DEVTYPE_SEQUENCER). Note that
/// `"avivideo"` is intentionally absent (returns MCIERR_DEVICE_TYPE_REQUIRED, mci.c:325).
const MCI_DEVTYPE_NAMES: &[&str] = &[
    "vcr",
    "videodisc",
    "overlay",
    "cdaudio",
    "dat",
    "scanner",
    "animation",
    "digitalvideo",
    "other",
    "waveaudio",
    "sequencer",
];

/// Parse and answer `sysinfo <device> <keywords...>` for `mciSendStringA`.
// Wine: dlls/winmm/mci.c MCI_SysInfo, mciSendStringW (sysinfo keywords), tests/mci.c
fn mci_sysinfo_string(
    ctx: &mut Context,
    device: &[u8],
    args: &[&[u8]],
    ret_buf: u32,
    ret_len: u32,
) -> (u32, bool) {
    const MCIERR_UNRECOGNIZED_KEYWORD: u32 = MCIERR_BASE + 3;
    const MCIERR_INVALID_DEVICE_NAME: u32 = MCIERR_BASE + 7;
    const MCIERR_PARAM_OVERFLOW: u32 = MCIERR_BASE + 12;
    const MCIERR_BAD_INTEGER: u32 = MCIERR_BASE + 14;
    const MCIERR_CANNOT_USE_ALL: u32 = MCIERR_BASE + 23;
    const MCIERR_OUTOFRANGE: u32 = MCIERR_BASE + 26;
    const MCIERR_FLAGS_NOT_COMPATIBLE: u32 = MCIERR_BASE + 28;
    const MCIERR_DEVICE_TYPE_REQUIRED: u32 = MCIERR_BASE + 29;
    const MCIERR_DUPLICATE_FLAGS: u32 = MCIERR_BASE + 39;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Quantity,
        Name,
        InstallName,
    }

    let mut open = false;
    let mut notify = false;
    let mut wait = false;
    let mut kind: Option<Kind> = None;
    let mut i = 0usize;
    while let Some(&w) = args.get(i) {
        i = i.saturating_add(1);
        if w.eq_ignore_ascii_case(b"open") {
            if open {
                return (MCIERR_DUPLICATE_FLAGS, false);
            }
            open = true;
        } else if w.eq_ignore_ascii_case(b"notify") {
            if notify {
                return (MCIERR_DUPLICATE_FLAGS, false);
            }
            notify = true;
        } else if w.eq_ignore_ascii_case(b"wait") {
            if wait {
                return (MCIERR_DUPLICATE_FLAGS, false);
            }
            wait = true;
        } else if w.eq_ignore_ascii_case(b"quantity") {
            match kind {
                None => kind = Some(Kind::Quantity),
                Some(Kind::Quantity) => return (MCIERR_DUPLICATE_FLAGS, false),
                Some(_) => return (MCIERR_FLAGS_NOT_COMPATIBLE, false),
            }
        } else if w.eq_ignore_ascii_case(b"installname") {
            match kind {
                None => kind = Some(Kind::InstallName),
                Some(Kind::InstallName) => return (MCIERR_DUPLICATE_FLAGS, false),
                Some(_) => return (MCIERR_FLAGS_NOT_COMPATIBLE, false),
            }
        } else if w.eq_ignore_ascii_case(b"name") {
            match kind {
                None => kind = Some(Kind::Name),
                Some(Kind::Name) => return (MCIERR_DUPLICATE_FLAGS, false),
                Some(_) => return (MCIERR_FLAGS_NOT_COMPATIBLE, false),
            }
            let Some(&num) = args.get(i) else {
                return (MCIERR_BAD_INTEGER, false);
            };
            i = i.saturating_add(1);
            let ok_int = !num.is_empty()
                && num.iter().all(u8::is_ascii_digit)
                && std::str::from_utf8(num)
                    .ok()
                    .and_then(|s| s.parse::<u32>().ok())
                    .is_some();
            if !ok_int {
                return (MCIERR_BAD_INTEGER, false);
            }
        } else {
            return (MCIERR_UNRECOGNIZED_KEYWORD, false);
        }
    }

    let Some(kind) = kind else {
        return (MCIERR_UNRECOGNIZED_KEYWORD, false);
    };
    let is_all = device.eq_ignore_ascii_case(b"all");
    match kind {
        Kind::InstallName => {
            if open {
                return (MCIERR_FLAGS_NOT_COMPATIBLE, false);
            }
            if is_all {
                (MCIERR_CANNOT_USE_ALL, false)
            } else {
                (MCIERR_INVALID_DEVICE_NAME, false)
            }
        }
        Kind::Name => {
            let is_devtype = MCI_DEVTYPE_NAMES
                .iter()
                .any(|t| device.eq_ignore_ascii_case(t.as_bytes()));
            if !is_all && !is_devtype {
                return (MCIERR_DEVICE_TYPE_REQUIRED, false);
            }
            if !open {
                crate::faked::faked!(
                    "winmm",
                    "mciSendStringA sysinfo name: no MCI drivers to name (MCIERR_OUTOFRANGE)"
                );
            }
            (MCIERR_OUTOFRANGE, false)
        }
        Kind::Quantity => {
            let is_devtype = MCI_DEVTYPE_NAMES
                .iter()
                .any(|t| device.eq_ignore_ascii_case(t.as_bytes()));
            if !is_all && !is_devtype {
                return (MCIERR_DEVICE_TYPE_REQUIRED, false);
            }
            if !open {
                crate::faked::faked!(
                    "winmm",
                    "mciSendStringA sysinfo quantity: no MCI drivers installed (returns 0)"
                );
            }
            if ret_buf != 0 {
                if ret_len < 2 {
                    return (MCIERR_PARAM_OVERFLOW, false);
                }
                if !crate::guest::write_bytes(&mut ctx.memory, ret_buf, b"0\0") {
                    crate::guest::bad_pointer("mciSendStringA lpstrReturnString", ret_buf);
                    return (MCIERR_PARAM_OVERFLOW, false);
                }
                if notify {
                    crate::faked::faked!(
                        "winmm",
                        "mciSendStringA sysinfo: notify flag (MM_MCINOTIFY) is ignored"
                    );
                }
                return (0, true);
            }
            if notify {
                crate::faked::faked!(
                    "winmm",
                    "mciSendStringA sysinfo: notify flag (MM_MCINOTIFY) is ignored"
                );
            }
            (0, false)
        }
    }
}

fn mci_string(ctx: &mut Context, command: u32, ret_buf: u32, ret_len: u32) -> (u32, bool) {
    const MCIERR_UNRECOGNIZED_COMMAND: u32 = MCIERR_BASE + 5;
    const MCIERR_INVALID_DEVICE_NAME: u32 = MCIERR_BASE + 7;
    const MCIERR_MISSING_COMMAND_STRING: u32 = MCIERR_BASE + 11;
    const MCIERR_MISSING_DEVICE_NAME: u32 = MCIERR_BASE + 36;
    const MCIERR_NOTIFY_ON_AUTO_OPEN: u32 = MCIERR_BASE + 44;
    const MCIERR_CANNOT_USE_ALL: u32 = MCIERR_BASE + 23;
    const MCI_CLOSE: u32 = 0x804;
    const MCI_OPEN: u32 = 0x803;
    const MCI_SYSINFO: u32 = 0x810;
    if command == 0 {
        return (MCIERR_MISSING_COMMAND_STRING, false);
    }
    let Some(text) = crate::guest::cstr(&ctx.memory, command) else {
        crate::guest::bad_pointer("mciSendStringA lpstrCommand", command);
        return (MCIERR_MISSING_COMMAND_STRING, false);
    };
    let words = mci_words(text);
    let Some(verb) = words.first() else {
        return (MCIERR_MISSING_COMMAND_STRING, false);
    };
    let Some(&(_, msg)) = MCI_VERBS
        .iter()
        .find(|(v, _)| verb.eq_ignore_ascii_case(v.as_bytes()))
    else {
        crate::faked::faked!(
            "winmm",
            "mciSendStringA: a verb outside the core MCI commands (no driver command tables): MCIERR_UNRECOGNIZED_COMMAND"
        );
        return (MCIERR_UNRECOGNIZED_COMMAND, false);
    };
    let Some(&device) = words.get(1) else {
        return (MCIERR_MISSING_DEVICE_NAME, false);
    };
    let rest = words.get(2..).unwrap_or_default();
    let has = |w: &[u8]| rest.iter().any(|x| x.eq_ignore_ascii_case(w));
    if msg == MCI_SYSINFO {
        let device = device.to_vec();
        let owned_rest: Vec<Vec<u8>> = rest.iter().map(|s| s.to_vec()).collect();
        let arg_slices: Vec<&[u8]> = owned_rest.iter().map(Vec::as_slice).collect();
        return mci_sysinfo_string(ctx, &device, &arg_slices, ret_buf, ret_len);
    }
    if device.eq_ignore_ascii_case(b"all") {
        // Only the core table's verbs take "all" (mci.c: "cue all" MCIERR_UNRECOGNIZED_COMMAND,
        // "open all" MCIERR_CANNOT_USE_ALL, "status all ..." MCIERR_CANNOT_USE_ALL); then
        // mciSendCommandA's answers to MCI_ALL_DEVICE_ID (MCI_CLOSE/STOP/PAUSE 0: nothing open).
        if msg >= MCI_FIRST_DEVICE_VERB && msg != MCI_LOAD && msg != MCI_RESUME {
            return (MCIERR_UNRECOGNIZED_COMMAND, false);
        }
        if msg == MCI_OPEN {
            return (MCIERR_CANNOT_USE_ALL, false);
        }
        return (mciSendCommandA(ctx, MCI_ALL_DEVICE_ID, msg, 0, 0), false);
    }
    let is_file = device.iter().any(|&c| c == b'.' || c == b'\\' || c == b':');
    // A device name (not a file) must be an installed MCI type (Windows' system.ini [mci], Wine's
    // wine.inf [MCI]); any other is MCIERR_INVALID_DEVICE_NAME (mci.c "play x", "open notify").
    let installed = is_file
        || MCI_INSTALLED_TYPES
            .iter()
            .any(|t| device.eq_ignore_ascii_case(t.as_bytes()));
    let open = || {
        if !installed {
            MCIERR_INVALID_DEVICE_NAME
        } else if is_file {
            let typed = if has(b"type") { MCI_OPEN_TYPE } else { 0 };
            mci_open_fields(MCI_OPEN_ELEMENT | typed, 1, 1, 0)
        } else {
            mci_open_fields(MCI_OPEN_TYPE, 1, 0, 0)
        }
    };
    if msg == MCI_OPEN {
        return (open(), false);
    }
    if msg == MCI_CLOSE {
        crate::faked::faked!(
            "winmm",
            "mciSendStringA close <device>: none is open, MCIERR_INVALID_DEVICE_NAME"
        );
        return (MCIERR_INVALID_DEVICE_NAME, false);
    }
    // Not an open alias (none is), so the device is auto-opened for the command.
    if !installed {
        return (MCIERR_INVALID_DEVICE_NAME, false);
    }
    if has(b"notify") {
        return (MCIERR_NOTIFY_ON_AUTO_OPEN, false);
    }
    crate::faked::faked!(
        "winmm",
        "mciSendStringA <verb> <device>: the auto-open fails (no MCI drivers: CD audio, MIDI sequencer, AVI, wave)"
    );
    (open(), false)
}
