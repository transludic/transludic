//! mmio*: the multimedia file I/O API, used to walk RIFF files (.wav), plus MCI.
//!
//! Files are read into memory whole on open and served from there, which keeps
//! seeking and the chunk walk trivial. Callers that read through MMIOINFO's
//! direct buffer instead of calling mmioRead get a pointer into a guest-side
//! copy of the same data.

use std::collections::HashMap;

use runtime::Context;
use zerocopy::FromBytes;

use crate::{dllexport::win32flags, heap::Heap, kernel32};

const MMSYSERR_NOERROR: u32 = 0;
// Wine: include/mmsystem.h (MMIOERR_BASE 256). This was 261 (MMIOERR_CANNOTREAD's value).
const MMIOERR_CHUNKNOTFOUND: u32 = 265;
const MMSYSERR_INVALPARAM: u32 = 11;
/// What mmioClose, mmioAscend, mmioGetInfo, mmioSetInfo and mmioAdvance return for a handle that
/// isn't open (Wine: dlls/winmm/mmio.c, MMIO_Get failing). Was MMIOERR_CANNOTOPEN.
const MMSYSERR_INVALHANDLE: u32 = 5;

/// mmioRead/mmioSeek report failure as -1.
const MMIO_FAILURE: i32 = -1;

win32flags! {
    pub struct MMIO {
        const FINDCHUNK = 0x0010;
        const FINDRIFF  = 0x0020;
        const FINDLIST  = 0x0040;
    }
}

const FOURCC_RIFF: u32 = u32::from_le_bytes(*b"RIFF");
const FOURCC_LIST: u32 = u32::from_le_bytes(*b"LIST");

/// MMCKINFO, the chunk descriptor mmioDescend fills in and mmioAscend reads.
#[repr(C)]
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
)]
struct MMCKINFO {
    ckid: u32,
    cksize: u32,
    fccType: u32,
    dwDataOffset: u32,
    dwFlags: u32,
}

/// MMIOINFO, the buffer descriptor mmioGetInfo fills in. Only the buffer
/// fields matter to us; the rest are here so the layout is right, and are left
/// as the caller had them.
#[repr(C)]
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
)]
struct MMIOINFO {
    dwFlags: u32,
    fccIOProc: u32,
    pIOProc: u32,
    wErrorRet: u32,
    htask: u32,
    cchBuffer: u32,
    pchBuffer: u32,
    pchNext: u32,
    pchEndRead: u32,
    pchEndWrite: u32,
    lBufOffset: u32,
    lDiskOffset: u32,
    adwInfo: [u32; 3],
    dwReserved1: u32,
    dwReserved2: u32,
    hmmio: u32,
}

struct File {
    data: Vec<u8>,
    pos: usize,
    /// The file's bytes in guest memory, for direct-buffer access (mmioGetInfo): a copy of
    /// `data` made on first use, or a memory file's own buffer (see `owned`).
    buffer: u32,
    /// `buffer` is our copy, freed at mmioClose. A memory file's buffer is the caller's: as on
    /// Windows, mmioGetInfo points into it, and pointers taken from it stay valid after the
    /// close (the Dark Engine keeps pchNext at a sound's 'data' chunk as the sound's samples;
    /// in a copy, the next sound's header parse overwrote them, and the menu's looping ambience
    /// played the other file's bytes as bursts of static).
    owned: bool,
}

impl File {
    fn read_u32(&self, at: usize) -> Option<u32> {
        let bytes = self.data.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().unwrap()))
    }
}

#[derive(Default)]
pub struct State {
    files: HashMap<u32, File>,
    next_handle: u32,
    /// Guest heap backing the direct-access buffers handed out by mmioGetInfo.
    heap: Option<Heap>,
}

impl State {
    /// The heap backing direct-access buffers, created on first use.
    fn heap(&mut self) -> &Heap {
        self.heap
            .get_or_insert_with(|| Heap::create("winmm mmio buffers", 1 << 20, 1 << 20))
    }
}

/// Ensure a guest-side copy of the file exists; returns (buffer, pos, len).
fn ensure_buffer(ctx: &mut Context, hmmio: u32) -> Option<(u32, u32, u32)> {
    let mut winmm = super::state();
    let mmio = winmm.mmio();
    let file = mmio.files.get(&hmmio)?;
    let (buffer, pos, len) = (file.buffer, file.pos as u32, file.data.len() as u32);
    if buffer != 0 {
        return Some((buffer, pos, len));
    }

    let addr = mmio.heap().alloc(&mut ctx.memory, len.max(1));
    let file = mmio.files.get_mut(&hmmio)?;
    ctx.memory[addr..][..file.data.len()].copy_from_slice(&file.data);
    file.buffer = addr;
    file.owned = true;
    Some((addr, pos, len))
}

// provenance: wine-informed dlls/winmm/mci.c mciSendCommandA, MCI_SendCommand (LGPL-2.1-or-later)
/// mciSendCommandA: no MCI device can be opened here (no CD audio, sequencer, AVI or wave
/// drivers), so it answers as Wine does when the device's driver won't load: MCI_OPEN is
/// MCIERR_CANNOT_LOAD_DRIVER (MCIERR_NULL_PARAMETER_BLOCK without parameters), a command to a
/// device id MCIERR_INVALID_DEVICE_ID (none is ever open), MCI_CLOSE of MCI_ALL_DEVICE_ID 0
/// (nothing to close), MCI_SYSINFO's quantity 0 (no drivers; Wine 12 counts the 7 it installs:
/// faked), any other command to MCI_ALL_DEVICE_ID MCIERR_CANNOT_USE_ALL.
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
    const MCIERR_CANNOT_LOAD_DRIVER: u32 = MCIERR_BASE + 10;
    const MCIERR_CANNOT_USE_ALL: u32 = MCIERR_BASE + 23;
    const MCIERR_NULL_PARAMETER_BLOCK: u32 = MCIERR_BASE + 41;
    const MCI_OPEN: u32 = 0x0803;
    const MCI_CLOSE: u32 = 0x0804;
    const MCI_SYSINFO: u32 = 0x0810;
    const MCI_ALL_DEVICE_ID: u32 = 0xffff;
    let all = mciId & 0xffff == MCI_ALL_DEVICE_ID;
    match uMsg & 0xffff {
        MCI_OPEN if dwParam2 == 0 => MCIERR_NULL_PARAMETER_BLOCK,
        MCI_OPEN => {
            crate::faked::faked!(
                "winmm",
                "mciSendCommand MCI_OPEN: no MCI drivers (CD audio, MIDI sequencer, AVI, wave): MCIERR_CANNOT_LOAD_DRIVER"
            );
            MCIERR_CANNOT_LOAD_DRIVER
        }
        MCI_CLOSE if all => 0,
        MCI_SYSINFO => {
            // MCI_SYSINFO_QUANTITY: the count of drivers, as a DWORD at lpstrReturn
            // (MCI_SYSINFO_PARMSA: dwCallback, lpstrReturn, dwRetSize, ...). Wine 12 counts the 7
            // MCI drivers it installs; there are none here: 0.
            const MCI_SYSINFO_QUANTITY: u32 = 0x100;
            crate::faked::faked!(
                "winmm",
                "mciSendCommand MCI_SYSINFO: no MCI drivers (a quantity of 0; Wine counts its 7)"
            );
            if dwParam1 & MCI_SYSINFO_QUANTITY != 0 && dwParam2 != 0 {
                let ret = crate::Ptr::<[u32; 3]>::new(dwParam2).read(&ctx.memory);
                if let Some([_, out, size]) = ret
                    && out != 0
                    && size >= 4
                {
                    crate::guest::write_bytes(&mut ctx.memory, out, &0u32.to_le_bytes());
                }
            }
            0
        }
        _ if all => MCIERR_CANNOT_USE_ALL,
        _ => MCIERR_INVALID_DEVICE_ID,
    }
}

#[win32_derive::dllexport]
pub fn mmioOpenA(ctx: &mut Context, szFilename: u32, lpmmioinfo: u32, _dwOpenFlags: u32) -> u32 {
    let mut buffer = 0;
    let data = if szFilename == 0 {
        // A memory file: MMIOINFO's fccIOProc is FOURCC_MEM and pchBuffer/cchBuffer the data
        // (the Dark Engine parses its sounds' WAVE headers this way, from resource memory).
        // Read only: reads take a copy of the data; direct access is to the caller's buffer.
        const FOURCC_MEM: u32 = u32::from_le_bytes(*b"MEM ");
        let info = (lpmmioinfo != 0).then(|| ctx.memory.read::<MMIOINFO>(lpmmioinfo));
        match info {
            Some(info) if info.fccIOProc == FOURCC_MEM && info.pchBuffer != 0 => {
                buffer = info.pchBuffer;
                ctx.memory[info.pchBuffer..][..info.cchBuffer as usize].to_vec()
            }
            _ => {
                log::warn!("mmioOpenA: no filename, and not a memory file");
                return 0;
            }
        }
    } else {
        let name = ctx.memory.read_str(szFilename);
        let path = kernel32::resolve_path(&name);
        match host::fs::read(&path) {
            Ok(data) => data,
            Err(err) => {
                log::warn!("mmioOpenA({name:?}): {err}");
                return 0; // a null HMMIO means the open failed
            }
        }
    };

    let mut winmm = super::state();
    let mmio = winmm.mmio();
    // Handle 0 is reserved for failure.
    mmio.next_handle += 1;
    let handle = mmio.next_handle;
    mmio.files.insert(
        handle,
        File {
            data,
            pos: 0,
            buffer,
            owned: false,
        },
    );
    handle
}

// Wine: dlls/winmm/mmio.c mmioClose
#[win32_derive::dllexport]
pub fn mmioClose(ctx: &mut Context, hmmio: u32, _wFlags: u32) -> u32 {
    let mut winmm = super::state();
    let mmio = winmm.mmio();
    let Some(file) = mmio.files.remove(&hmmio) else {
        return MMSYSERR_INVALHANDLE;
    };
    if file.owned {
        mmio.heap().free(&mut ctx.memory, file.buffer);
    }
    MMSYSERR_NOERROR
}

#[win32_derive::dllexport]
pub fn mmioRead(ctx: &mut Context, hmmio: u32, pch: u32, cch: u32) -> i32 {
    let mut winmm = super::state();
    let Some(file) = winmm.mmio().files.get_mut(&hmmio) else {
        return MMIO_FAILURE;
    };
    // Wine: dlls/winmm/mmio.c mmioRead copies what is left of the buffer or file into pch (a
    // bad pointer faults: guest::bad_pointer, -1 as its read errors). The position is at most
    // the data's length (mmioSeek, mmioDescend clamp it); taken as such here too.
    let data = file.data.get(file.pos..).unwrap_or(&[]);
    let chunk = data.get(..cch as usize).unwrap_or(data);
    if !crate::guest::write_bytes(&mut ctx.memory, pch, chunk) {
        crate::guest::bad_pointer("mmioRead", pch);
        return -1;
    }
    file.pos = file.pos.saturating_add(chunk.len());
    chunk.len() as i32
}

#[win32_derive::dllexport]
pub fn mmioSeek(_ctx: &mut Context, hmmio: u32, lOffset: i32, iOrigin: i32) -> i32 {
    let mut winmm = super::state();
    let Some(file) = winmm.mmio().files.get_mut(&hmmio) else {
        return MMIO_FAILURE;
    };
    let base = match iOrigin {
        0 => 0,                      // SEEK_SET
        1 => file.pos as i64,        // SEEK_CUR
        2 => file.data.len() as i64, // SEEK_END
        _ => return MMIO_FAILURE,
    };
    let pos = base + lOffset as i64;
    if pos < 0 || pos as usize > file.data.len() {
        return MMIO_FAILURE;
    }
    file.pos = pos as usize;
    file.pos as i32
}

// Wine: dlls/winmm/mmio.c mmioDescend: a NULL chunk is MMSYSERR_INVALPARAM; with a parent, the
// position must be inside the parent's data (the search itself isn't bounded by it). Each chunk
// header (ckid, cksize and the next dword as fccType) is read into *lpck as it is examined; a
// short read is MMIOERR_CHUNKNOTFOUND, with the position put back. FINDCHUNK matches ckid (0: any
// chunk), FINDRIFF and FINDLIST a RIFF or LIST chunk whose fccType is lpck's (0: any). The found
// chunk's dwFlags is 0; the position is past the form type of a RIFF or LIST, else at the data,
// and fccType 0.
#[win32_derive::dllexport]
pub fn mmioDescend(ctx: &mut Context, hmmio: u32, lpck: u32, lpckParent: u32, wFlags: MMIO) -> u32 {
    if lpck == 0 {
        return MMSYSERR_INVALPARAM;
    }
    let mut ck = ctx.memory.read::<MMCKINFO>(lpck);
    let parent = (lpckParent != 0).then(|| ctx.memory.read::<MMCKINFO>(lpckParent));

    let mut winmm = super::state();
    let Some(file) = winmm.mmio().files.get_mut(&hmmio) else {
        return MMIOERR_CHUNKNOTFOUND;
    };
    let start = file.pos;
    if let Some(parent) = parent {
        let begin = parent.dwDataOffset as usize;
        if start < begin || start >= begin.saturating_add(parent.cksize as usize) {
            return MMIOERR_CHUNKNOTFOUND;
        }
    }
    let (mut find_id, mut find_type) = (0, 0);
    if wFlags.contains(MMIO::FINDCHUNK) {
        find_id = ck.ckid;
    }
    if wFlags.contains(MMIO::FINDLIST) {
        (find_id, find_type) = (FOURCC_LIST, ck.fccType);
    }
    if wFlags.contains(MMIO::FINDRIFF) {
        (find_id, find_type) = (FOURCC_RIFF, ck.fccType);
    }

    let mut pos = start;
    loop {
        // mmioRead of three dwords into *lpck: what is there of them.
        let Some(ckid) = file.read_u32(pos) else {
            file.pos = start;
            ctx.memory.write(lpck, ck);
            return MMIOERR_CHUNKNOTFOUND;
        };
        ck.ckid = ckid;
        let Some(cksize) = file.read_u32(pos.saturating_add(4)) else {
            file.pos = start;
            ctx.memory.write(lpck, ck);
            return MMIOERR_CHUNKNOTFOUND;
        };
        ck.cksize = cksize;
        if let Some(fcc) = file.read_u32(pos.saturating_add(8)) {
            ck.fccType = fcc;
        }
        ck.dwDataOffset = pos.saturating_add(8) as u32;
        if (find_id == 0 || find_id == ck.ckid) && (find_type == 0 || find_type == ck.fccType) {
            break;
        }
        pos = pos
            .saturating_add(8)
            .saturating_add((cksize as usize).saturating_add(1) & !1);
    }
    ck.dwFlags = 0;
    file.pos = if ck.ckid == FOURCC_RIFF || ck.ckid == FOURCC_LIST {
        (ck.dwDataOffset as usize).saturating_add(4)
    } else {
        ck.fccType = 0;
        ck.dwDataOffset as usize
    };
    // (mmioSeek past the end of the data clamps here: a chunk cut short reads as empty.)
    file.pos = file.pos.min(file.data.len());
    ctx.memory.write(lpck, ck);
    MMSYSERR_NOERROR
}

// Wine: dlls/winmm/mmio.c mmioAscend
#[win32_derive::dllexport]
pub fn mmioAscend(ctx: &mut Context, hmmio: u32, lpck: u32, _wFlags: u32) -> u32 {
    let chunk = ctx.memory.read::<MMCKINFO>(lpck);
    let mut end = chunk.dwDataOffset.saturating_add(chunk.cksize) as usize;
    end += end % 2;
    let mut winmm = super::state();
    let Some(file) = winmm.mmio().files.get_mut(&hmmio) else {
        return MMSYSERR_INVALHANDLE;
    };
    file.pos = end.min(file.data.len());
    MMSYSERR_NOERROR
}

/// Expose the file's contents as a buffer the caller can read from directly.
// Wine: dlls/winmm/mmio.c mmioGetInfo (our buffer is the whole resident file, not an
// MMIO_ALLOCBUF window: issue 219)
#[win32_derive::dllexport]
pub fn mmioGetInfo(ctx: &mut Context, hmmio: u32, lpmmioinfo: u32, _wFlags: u32) -> u32 {
    let Some((buffer, pos, len)) = ensure_buffer(ctx, hmmio) else {
        return MMSYSERR_INVALHANDLE;
    };
    let Ok(info) = <MMIOINFO>::mut_from_prefix(&mut ctx.memory[lpmmioinfo..]) else {
        return MMSYSERR_INVALHANDLE;
    };
    let info = info.0;
    // MMIO_DIRTY is for writing, which we don't support; report a plain
    // readable buffer covering the whole file.
    info.dwFlags = 0;
    info.cchBuffer = len;
    info.pchBuffer = buffer;
    info.pchNext = buffer + pos;
    info.pchEndRead = buffer + len;
    info.pchEndWrite = buffer + len;
    // The buffer covers the file from its start, so buffer offsets and file
    // offsets coincide.
    info.lBufOffset = 0;
    info.lDiskOffset = len;
    info.hmmio = hmmio;
    MMSYSERR_NOERROR
}

/// Take back the file position the caller advanced through pchNext.
// Wine: dlls/winmm/mmio.c mmioSetInfo (buffer model as mmioGetInfo, issue 219)
#[win32_derive::dllexport]
pub fn mmioSetInfo(ctx: &mut Context, hmmio: u32, lpmmioinfo: u32, _wFlags: u32) -> u32 {
    let Ok((info, _)) = <MMIOINFO>::ref_from_prefix(&ctx.memory[lpmmioinfo..]) else {
        return MMSYSERR_INVALHANDLE;
    };
    let (next, buffer) = (info.pchNext, info.pchBuffer);
    let mut winmm = super::state();
    let Some(file) = winmm.mmio().files.get_mut(&hmmio) else {
        return MMSYSERR_INVALHANDLE;
    };
    file.pos = (next.saturating_sub(buffer) as usize).min(file.data.len());
    MMSYSERR_NOERROR
}

/// Refill the caller's buffer window. The whole file is already resident, so
/// this only syncs the position; pchNext == pchEndRead then signals EOF.
// Wine: dlls/winmm/mmio.c mmioAdvance (buffer model as mmioGetInfo, issue 219)
#[win32_derive::dllexport]
pub fn mmioAdvance(ctx: &mut Context, hmmio: u32, lpmmioinfo: u32, _wFlags: u32) -> u32 {
    let Some((buffer, _, len)) = ensure_buffer(ctx, hmmio) else {
        return MMSYSERR_INVALHANDLE;
    };
    let Ok((info, _)) = <MMIOINFO>::ref_from_prefix(&ctx.memory[lpmmioinfo..]) else {
        return MMSYSERR_INVALHANDLE;
    };
    let pos = info.pchNext.saturating_sub(buffer).min(len);
    {
        let mut winmm = super::state();
        let Some(file) = winmm.mmio().files.get_mut(&hmmio) else {
            return MMSYSERR_INVALHANDLE;
        };
        file.pos = pos as usize;
    }

    let Ok(info) = <MMIOINFO>::mut_from_prefix(&mut ctx.memory[lpmmioinfo..]) else {
        return MMSYSERR_INVALHANDLE;
    };
    let info = info.0;
    info.pchNext = buffer + pos;
    info.pchEndRead = buffer + len;
    MMSYSERR_NOERROR
}
