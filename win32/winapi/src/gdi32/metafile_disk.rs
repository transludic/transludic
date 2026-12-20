//! Disk metafiles: a WMF DC recording into a file (CreateMetaFile with a name: the bits are
//! written at CloseMetaFile), GetMetaFile reading one back, and CopyMetaFile to a file. The
//! file goes through kernel32's CreateFile/ReadFile/WriteFile, so it lands where the guest's
//! paths resolve and its sharing rules hold.
// provenance-default: wine-informed dlls/gdi32/metadc.c CreateMetaFileW, CloseMetaFile, dlls/gdi32/metafile.c MF_ReadMetaFile, GetMetaFileW, CopyMetaFileW

use runtime::Context;

use crate::Ptr;
use crate::gdi32::HDC;
use crate::kernel32::{self, CreationDisposition};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 1;
/// sizeof(METAHEADER).
const METAHEADER_SIZE: u32 = 18;

/// A disk metafile DC's file: the kernel32 handle (Wine: struct metadc hFile) and its full
/// path as CreateMetaFile resolved it (terminator included; UTF-16 when `wide`), so a later
/// SetCurrentDirectory doesn't move the file reopened at CloseMetaFile.
pub(crate) struct Disk {
    h: u32,
    name: Vec<u8>,
    wide: bool,
}

/// Disk metafile DCs, by DC.
static META_FILES: std::sync::Mutex<Vec<(u32, Disk)>> = std::sync::Mutex::new(Vec::new());

fn meta_files() -> std::sync::MutexGuard<'static, Vec<(u32, Disk)>> {
    META_FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Closed disk metafiles whose file stays open, by HMETAFILE: Windows keeps the file locked
/// against writers until DeleteMetaFile (gdi32 tests metafile.c 3638-3640, todo_wine in Wine,
/// which closes it at CloseMetaFile; readers may still open it, 3641-3644).
static HELD: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());

fn held() -> std::sync::MutexGuard<'static, Vec<(u32, u32)>> {
    HELD.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The guest name at `name`, terminator included (at most MAX_PATH characters).
fn name_bytes(ctx: &Context, name: u32, wide: bool) -> Vec<u8> {
    let unit = if wide { 2 } else { 1 };
    let mut out = Vec::new();
    for i in 0..261u32 {
        let at = name.wrapping_add(i.wrapping_mul(unit));
        let Some(c) = crate::guest::bytes(&ctx.memory, at, unit as usize) else {
            break;
        };
        out.extend_from_slice(c);
        if c.iter().all(|&b| b == 0) {
            break;
        }
    }
    out
}

/// CreateFileA or CreateFileW of the guest name at `name`; None for INVALID_HANDLE_VALUE (the
/// last error is CreateFile's).
fn open(
    ctx: &mut Context,
    name: u32,
    wide: bool,
    access: u32,
    share: u32,
    disp: CreationDisposition,
) -> Option<u32> {
    let h = if wide {
        kernel32::CreateFileW(
            ctx,
            Ptr::new(name),
            access,
            share,
            Ptr::new(0),
            Ok(disp),
            0,
            0,
        )
    } else {
        kernel32::CreateFileA(
            ctx,
            Ptr::new(name),
            access,
            share,
            Ptr::new(0),
            Ok(disp),
            0,
            0,
        )
    };
    (h != crate::HANDLE::invalid()).then(|| h.to_raw())
}

fn close_handle(ctx: &mut Context, h: u32) {
    kernel32::CloseHandle(ctx, crate::HANDLE::from_raw(h));
}

/// A guest scratch block of `len` bytes (from the process heap), holding `data` if given; None
/// when the heap has no room.
fn scratch(ctx: &mut Context, len: u32, data: Option<&[u8]>) -> Option<u32> {
    let p = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, len.max(1).checked_add(4)?)?;
    if let Some(d) = data {
        crate::guest::write_bytes(&mut ctx.memory, p, d);
    }
    Some(p)
}

fn free(ctx: &mut Context, p: u32) {
    kernel32::lock().process_heap.free(&mut ctx.memory, p);
}

/// WriteFile of all of `data` to `h`: whether it all went.
fn write_all(ctx: &mut Context, h: u32, data: &[u8]) -> bool {
    let Ok(n) = u32::try_from(data.len()) else {
        return false;
    };
    let Some(p) = scratch(ctx, n, Some(data)) else {
        return false;
    };
    let done = p.wrapping_add(n);
    let ok = kernel32::WriteFile(ctx, h, Ptr::new(p), n, Ptr::new(done), Ptr::new(0)) != 0
        && ctx.memory.read::<u32>(done) == n;
    free(ctx, p);
    ok
}

/// ReadFile of exactly `n` bytes from `h`; None when fewer came.
fn read_exact(ctx: &mut Context, h: u32, n: u32) -> Option<Vec<u8>> {
    let p = scratch(ctx, n, None)?;
    let done = p.wrapping_add(n);
    let ok = kernel32::ReadFile(
        ctx,
        crate::HANDLE::from_raw(h),
        Ptr::new(p),
        n,
        Ptr::new(done),
        Ptr::new(0),
    ) && ctx.memory.read::<u32>(done) == n;
    let bytes = ok
        .then(|| crate::guest::bytes(&ctx.memory, p, n as usize).map(<[u8]>::to_vec))
        .flatten();
    free(ctx, p);
    bytes
}

/// CreateMetaFile with a file name: the file, created now (Wine: CreateFileW GENERIC_WRITE, no
/// sharing, CREATE_ALWAYS); None when it can't be (the DC is then NULL).
pub(crate) fn create_file(ctx: &mut Context, name: u32, wide: bool) -> Option<u32> {
    open(
        ctx,
        name,
        wide,
        GENERIC_WRITE,
        0,
        CreationDisposition::CREATE_ALWAYS,
    )
}

/// The new metafile DC `hdc` records into the file `h` (closed with the DC when there is none).
pub(crate) fn attach(ctx: &mut Context, hdc: HDC, h: u32, name: u32, wide: bool) {
    if hdc.is_null() {
        close_handle(ctx, h);
    } else {
        let name = full_name(ctx, name, wide).unwrap_or_else(|| name_bytes(ctx, name, wide));
        meta_files().push((hdc.to_raw(), Disk { h, name, wide }));
    }
}

/// GetFullPathNameA/W of the guest name at `name` (MAX_PATH + 1 characters at most),
/// terminator included; None when it doesn't resolve or fit.
fn full_name(ctx: &mut Context, name: u32, wide: bool) -> Option<Vec<u8>> {
    const CHARS: u32 = 261;
    let unit = if wide { 2 } else { 1 };
    let buf = scratch(ctx, CHARS.saturating_mul(unit), None)?;
    let n = if wide {
        kernel32::GetFullPathNameW(ctx, Ptr::new(name), CHARS, buf, 0)
    } else {
        kernel32::GetFullPathNameA(ctx, Ptr::new(name), CHARS, buf, 0)
    };
    let full = (n != 0 && n < CHARS).then(|| name_bytes(ctx, buf, wide));
    free(ctx, buf);
    full
}

/// The file `hdc` records into, no longer the DC's.
pub(crate) fn detach(hdc: HDC) -> Option<Disk> {
    let mut files = meta_files();
    let (hit, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *files)
        .into_iter()
        .partition(|(d, _)| *d == hdc.to_raw());
    *files = rest;
    hit.into_iter().next().map(|(_, disk)| disk)
}

/// DeleteDC of a disk metafile DC: its file is closed, nothing written (Wine: metadc_free).
pub(crate) fn forget(ctx: &mut Context, hdc: HDC) {
    if let Some(disk) = detach(hdc) {
        close_handle(ctx, disk.h);
    }
}

/// CloseMetaFile's bits go to the DC's file, which is then closed (Wine: CloseMetaFile writes
/// mtSize words, metadc_free closes it): whether the write worked.
/// The file is then opened again for reading, sharing reads only, and stays open with the
/// metafile (Windows: `held`): that handle, None when the write failed.
/// The name's scratch is taken before the write, so nothing fails after a successful one.
pub(crate) fn write_and_close(ctx: &mut Context, disk: Disk, bits: &[u8]) -> Option<u32> {
    let name = u32::try_from(disk.name.len())
        .ok()
        .and_then(|n| scratch(ctx, n, Some(&disk.name)));
    let ok = write_all(ctx, disk.h, bits);
    close_handle(ctx, disk.h);
    let h = name.and_then(|p| {
        let h = ok
            .then(|| {
                open(
                    ctx,
                    p,
                    disk.wide,
                    GENERIC_READ,
                    FILE_SHARE_READ,
                    CreationDisposition::OPEN_EXISTING,
                )
            })
            .flatten();
        free(ctx, p);
        h
    });
    // (A file that won't open again, or whose name had no room, isn't held; the metafile is
    // still good.)
    ok.then_some(h.unwrap_or(0))
}

/// The closed metafile `hmf` holds its file open (`h` from write_and_close; 0: none).
pub(crate) fn hold(hmf: u32, h: u32) {
    if h != 0 {
        held().push((hmf, h));
    }
}

/// DeleteMetaFile: the file `hmf` held is closed.
pub(crate) fn release(ctx: &mut Context, hmf: u32) {
    let hs: Vec<u32> = {
        let mut all = held();
        let (hit, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *all)
            .into_iter()
            .partition(|&(m, _)| m == hmf);
        *all = rest;
        hit.into_iter().map(|(_, h)| h).collect()
    };
    for h in hs {
        close_handle(ctx, h);
    }
}

/// Wine: dlls/gdi32/metafile.c GetMetaFileW / MF_ReadMetaFile: the file opened for reading
/// (FILE_SHARE_READ, OPEN_EXISTING); a METAHEADER that isn't a memory metafile's (mtType 1,
/// mtVersion 0x300, mtHeaderSize 9) or a file shorter than mtSize words is None.
pub(crate) fn read_metafile(ctx: &mut Context, name: u32, wide: bool) -> Option<Vec<u8>> {
    if name == 0 {
        return None;
    }
    let h = open(
        ctx,
        name,
        wide,
        GENERIC_READ,
        FILE_SHARE_READ,
        CreationDisposition::OPEN_EXISTING,
    )?;
    let bits = read_body(ctx, h);
    close_handle(ctx, h);
    bits
}

fn read_body(ctx: &mut Context, h: u32) -> Option<Vec<u8>> {
    let mut bits = read_exact(ctx, h, METAHEADER_SIZE)?;
    let word = |i: usize| {
        bits.get(i..i.saturating_add(2))
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map(u16::from_le_bytes)
    };
    if word(0) != Some(1) || word(2) != Some(9) || word(4) != Some(0x300) {
        return None;
    }
    let mt_size = bits
        .get(6..10)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)?;
    // Wine reallocates to mtSize words and reads the rest; a size short of the header reads
    // past it and fails.
    let rest = mt_size.checked_mul(2)?.checked_sub(METAHEADER_SIZE)?;
    // More than the file holds would come up short anyway: refused before any allocation (Wine
    // allocates mtSize words first, NULL when that fails).
    let size = kernel32::GetFileSize(ctx, crate::HANDLE::from_raw(h), Ptr::new(0));
    if size == u32::MAX || rest > size.saturating_sub(METAHEADER_SIZE) {
        return None;
    }
    if rest > 0 {
        bits.extend(read_exact(ctx, h, rest)?);
    }
    Some(bits)
}

/// Wine: dlls/gdi32/metafile.c CopyMetaFileW: the bits written to a new file (GENERIC_WRITE,
/// no sharing, CREATE_ALWAYS; the WriteFile's result isn't checked); false when the file
/// can't be created.
pub(crate) fn copy_to_file(ctx: &mut Context, name: u32, wide: bool, bits: &[u8]) -> bool {
    let Some(h) = create_file(ctx, name, wide) else {
        return false;
    };
    write_all(ctx, h, bits);
    close_handle(ctx, h);
    true
}
