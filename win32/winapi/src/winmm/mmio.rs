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
    const MCIERR_UNRECOGNIZED_KEYWORD: u32 = MCIERR_BASE + 3;
    const MCIERR_CANNOT_LOAD_DRIVER: u32 = MCIERR_BASE + 10;
    const MCIERR_BAD_INTEGER: u32 = MCIERR_BASE + 14;
    const MCIERR_INVALID_DEVICE_NAME: u32 = MCIERR_BASE + 7;
    const MCIERR_EXTENSION_NOT_FOUND: u32 = MCIERR_BASE + 25;
    const MCI_OPEN_ELEMENT: u32 = 0x200;
    const MCI_OPEN_ALIAS: u32 = 0x400;
    const MCI_OPEN_ELEMENT_ID: u32 = 0x800;
    const MCI_OPEN_TYPE_ID: u32 = 0x1000;
    const MCI_OPEN_TYPE: u32 = 0x2000;
    const MCI_DEVTYPE_FIRST: u32 = 513;
    const MCI_DEVTYPE_LAST: u32 = 523;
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

// provenance: wine-informed dlls/winmm/mci.c mciSendCommandA, MCI_SendCommand (LGPL-2.1-or-later)
/// mciSendCommandA: no MCI device can be opened here (no CD audio, sequencer, AVI or wave
/// drivers), so it answers as Wine does when the device's driver won't load: MCI_OPEN is
/// MCIERR_CANNOT_LOAD_DRIVER (MCIERR_NULL_PARAMETER_BLOCK without parameters), a command to a
/// device id MCIERR_INVALID_DEVICE_ID (none is ever open), MCI_CLOSE of MCI_ALL_DEVICE_ID 0
/// (nothing to close), MCI_SYSINFO as mci_sysinfo, any other command to MCI_ALL_DEVICE_ID
/// MCIERR_CANNOT_USE_ALL.
// Wine: dlls/winmm/mci.c mciSendCommandA -> MCI_SendCommand (MCI_Open: NULL parameters
// MCIERR_NULL_PARAMETER_BLOCK; MCI_Close: no such device MCIERR_INVALID_DEVICE_ID; other
// commands to MCI_ALL_DEVICE_ID MCIERR_CANNOT_USE_ALL, to a device MCI_SendCommandFrom32's
// MCIERR_INVALID_DEVICE_ID); the answers recorded by deusex-web's tools/wineprobe/jksw_misc.c
#[win32_derive::dllexport]
pub fn mciSendCommandA(
    ctx: &mut Context,
    mciId: u32,
    uMsg: u32,
    dwParam1: u32,
    dwParam2: u32,
) -> u32 {
    const MCIERR_BASE: u32 = 256;
    const MCIERR_INVALID_DEVICE_ID: u32 = MCIERR_BASE + 1;
    const MCIERR_CANNOT_USE_ALL: u32 = MCIERR_BASE + 23;
    const MCI_OPEN: u32 = 0x0803;
    const MCI_CLOSE: u32 = 0x0804;
    const MCI_SYSINFO: u32 = 0x0810;
    let all = mciId & 0xffff == MCI_ALL_DEVICE_ID;
    match uMsg & 0xffff {
        MCI_OPEN => mci_open(ctx, dwParam1, dwParam2),
        MCI_CLOSE if all => 0,
        MCI_SYSINFO => mci_sysinfo(ctx, all, dwParam1, dwParam2),
        _ if all => MCIERR_CANNOT_USE_ALL,
        _ => MCIERR_INVALID_DEVICE_ID,
    }
}
