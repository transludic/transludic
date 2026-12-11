//! QueryDosDeviceA/W: the DOS device names (the \DosDevices object directory) and the NT
//! device each one is a symbolic link to (issue 1388).

use super::set_last_error;
use runtime::Context;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

/// The DOS devices: GetLogicalDrives' drives, C: a hard disk volume and the CD-ROM drive
/// (file::cdrom) a CD-ROM device, as Wine's mount manager names them. Windows and Wine also
/// list COM ports, NUL, CON, PIPE, ...; winapi has only the drives.
fn dos_devices() -> Vec<(String, &'static str)> {
    let cd = super::file::cdrom().map(|cd| cd.letter);
    let mut out = vec![("C:".to_string(), "\\Device\\HarddiskVolume1")];
    if let Some(letter) = cd.filter(|&l| l != b'C') {
        out.push((format!("{}:", char::from(letter)), "\\Device\\CdRom0"));
    }
    out
}

/// The UTF-16 units QueryDosDeviceW stores in a buffer of `bufsize` WCHARs, or the error.
/// Wine: dlls/kernelbase/volume.c QueryDosDeviceW: a zero-sized buffer is
/// ERROR_INSUFFICIENT_BUFFER. A name is looked up (case-insensitively) as \DosDevices\<name>:
/// a missing one is ERROR_FILE_NOT_FOUND, a target that doesn't fit in bufsize - 1 WCHARs
/// ERROR_INSUFFICIENT_BUFFER; otherwise the target, its NUL, and a second NUL when it fits.
/// NULL lists every device, each NUL-terminated, then a final NUL; a name that leaves no room
/// for that final NUL is ERROR_INSUFFICIENT_BUFFER (Wine has stored the names before it then;
/// here the buffer is left untouched).
// provenance: wine-informed dlls/kernelbase/volume.c QueryDosDeviceW, read_nt_symlink
fn query_dos_device(devname: Option<&str>, bufsize: u32) -> Result<Vec<u16>, u32> {
    if bufsize == 0 {
        return Err(ERROR_INSUFFICIENT_BUFFER);
    }
    let bufsize = bufsize as usize;
    let devices = dos_devices();
    match devname {
        Some(name) => {
            let Some((_, target)) = devices.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))
            else {
                let is_drive = matches!(name.as_bytes(), [l, b':'] if l.is_ascii_alphabetic());
                if !is_drive {
                    crate::faked::faked!(
                        "kernel32",
                        "QueryDosDevice: only drive letters are DOS devices (no COMn, NUL, CON, ...)"
                    );
                }
                return Err(ERROR_FILE_NOT_FOUND);
            };
            let mut units: Vec<u16> = target.encode_utf16().collect();
            if units.len() >= bufsize {
                return Err(ERROR_INSUFFICIENT_BUFFER);
            }
            units.push(0);
            if units.len() < bufsize {
                units.push(0);
            }
            Ok(units)
        }
        None => {
            let mut units: Vec<u16> = Vec::new();
            for (name, _) in &devices {
                let name: Vec<u16> = name.encode_utf16().collect();
                if units.len().saturating_add(name.len()).saturating_add(1) >= bufsize {
                    return Err(ERROR_INSUFFICIENT_BUFFER);
                }
                units.extend_from_slice(&name);
                units.push(0);
            }
            units.push(0);
            Ok(units)
        }
    }
}

/// Stores `bytes` at `addr` and returns `count`, or 0 with the error set.
fn store(
    ctx: &mut Context,
    call: &str,
    addr: u32,
    result: Result<Vec<u8>, u32>,
    count: u32,
) -> u32 {
    match result {
        Ok(bytes) => {
            if !crate::guest::write_bytes(&mut ctx.memory, addr, &bytes) {
                crate::guest::bad_pointer(call, addr);
                return 0;
            }
            count
        }
        Err(code) => {
            set_last_error(code);
            0
        }
    }
}

/// Wine: dlls/kernel32/volume.c QueryDosDeviceA: QueryDosDeviceW into a WCHAR buffer of
/// `ucchMax` units, converted to ANSI (the names and targets are ASCII, one byte per unit).
#[win32_derive::dllexport]
pub fn QueryDosDeviceA(
    ctx: &mut Context,
    lpDeviceName: u32,
    lpTargetPath: u32,
    ucchMax: u32,
) -> u32 {
    let name = (lpDeviceName != 0).then(|| ctx.memory.read_str(lpDeviceName));
    let units = query_dos_device(name.as_deref(), ucchMax);
    let count = units.as_ref().map_or(0, |u| u.len() as u32);
    let bytes = units.map(|u| u.iter().map(|&c| c as u8).collect());
    store(ctx, "QueryDosDeviceA", lpTargetPath, bytes, count)
}

/// Wine: dlls/kernelbase/volume.c QueryDosDeviceW (query_dos_device).
#[win32_derive::dllexport]
pub fn QueryDosDeviceW(
    ctx: &mut Context,
    lpDeviceName: u32,
    lpTargetPath: u32,
    ucchMax: u32,
) -> u32 {
    let name = (lpDeviceName != 0).then(|| ctx.memory.read_wstr(lpDeviceName).to_string_lossy());
    let units = query_dos_device(name.as_deref(), ucchMax);
    let count = units.as_ref().map_or(0, |u| u.len() as u32);
    let bytes = units.map(|u| u.iter().flat_map(|c| c.to_le_bytes()).collect());
    store(ctx, "QueryDosDeviceW", lpTargetPath, bytes, count)
}
