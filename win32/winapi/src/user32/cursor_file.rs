//! LoadCursorFromFileA/W: a cursor from a .cur or .ani file of the guest's file system. Cursors
//! aren't drawn here (the host shows its own), so a file that would load gets a handle of its own
//! and one that wouldn't gets NULL, with Wine's last errors.
// provenance: wine-informed dlls/user32/cursoricon.c CURSORICON_LoadFromFile (LGPL-2.1-or-later)

use runtime::Context;

use super::HCURSOR;

const ERROR_SUCCESS: u32 = 0;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_FILE_INVALID: u32 = 1006;

/// Cursor handles from files: their own range.
static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const FILE_CURSOR_BASE: u32 = 0x00d0_0004;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    let s = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(s.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(s.try_into().ok()?))
}

/// A .cur (or .ico) file's directory and its first image (cursoricon.c CURSORICON_LoadFromFile):
/// the directory and its entries in the file, an entry, its image inside the file, and the image
/// a DIB with a header (CreateIconFromResourceEx's check). None: no cursor.
fn cur_image(b: &[u8]) -> Option<()> {
    let count = usize::from(u16_at(b, 4)?);
    if b.len() < 6usize.saturating_add(count.saturating_mul(16)) || count == 0 {
        return None;
    }
    // (CURSORICON_FindBestCursorFile picks among the entries by size; any one shows whether the
    // file loads: the first.)
    let size = u32_at(b, 6 + 8)? as usize;
    let offset = u32_at(b, 6 + 12)? as usize;
    if offset > b.len() || offset.checked_add(size)? > b.len() {
        return None;
    }
    let header = u32_at(b, offset)?;
    (header >= 12 && (header as usize) <= size).then_some(())
}

/// An animated cursor (RIFF ACON): its first frame, an "icon" chunk in the "fram" list, as a .cur
/// (cursoricon.c CURSORICON_CreateIconFromANI). The animation itself isn't kept (faked).
fn ani_first_frame(b: &[u8]) -> Option<&[u8]> {
    if b.get(8..12)? != b"ACON" {
        return None;
    }
    let mut at = 12usize;
    while at.checked_add(8)? <= b.len() {
        let id = b.get(at..at.saturating_add(4))?;
        let len = u32_at(b, at.saturating_add(4))? as usize;
        let body = at.saturating_add(8);
        if id == b"LIST" && b.get(body..body.checked_add(4)?)? == b"fram" {
            let mut f = body.saturating_add(4);
            let end = body.checked_add(len)?.min(b.len());
            while f.checked_add(8)? <= end {
                let fid = b.get(f..f.saturating_add(4))?;
                let flen = u32_at(b, f.saturating_add(4))? as usize;
                if fid == b"icon" {
                    return b.get(f.saturating_add(8)..f.saturating_add(8).checked_add(flen)?);
                }
                f = f.checked_add(8)?.checked_add(flen)?.checked_add(flen & 1)?;
            }
            return None;
        }
        at = body.checked_add(len)?.checked_add(len & 1)?;
    }
    None
}

fn load_cursor_from_file(name: &str) -> HCURSOR {
    let path = crate::kernel32::resolve_path(name);
    let Ok(bytes) = host::fs::read(&path) else {
        crate::kernel32::set_last_error(ERROR_FILE_NOT_FOUND);
        return 0;
    };
    // (Wine maps the file: an empty one can't be mapped.)
    if bytes.is_empty() {
        crate::kernel32::set_last_error(ERROR_FILE_INVALID);
        return 0;
    }
    crate::kernel32::set_last_error(ERROR_SUCCESS);
    let ok = if bytes.starts_with(b"RIFF") {
        let frame = ani_first_frame(&bytes);
        if frame.is_some() {
            crate::faked::faked!(
                "user32",
                "LoadCursorFromFile(.ani): a handle for its first frame; the animation isn't kept"
            );
        }
        frame.and_then(cur_image).is_some()
    } else {
        cur_image(&bytes).is_some()
    };
    if !ok {
        log::warn!("LoadCursorFromFile({name:?}): not a cursor");
        return 0;
    }
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    FILE_CURSOR_BASE.wrapping_add(n.wrapping_mul(4))
}

/// Wine: dlls/user32/cursoricon.c LoadCursorFromFileA (LoadImageA(IMAGE_CURSOR,
/// LR_LOADFROMFILE | LR_DEFAULTSIZE), CURSORICON_LoadFromFile). A missing file: NULL,
/// ERROR_FILE_NOT_FOUND; an empty one: NULL, ERROR_FILE_INVALID; a file that isn't a cursor
/// (no entries, an image outside the file, a RIFF that isn't ACON): NULL; a cursor: its handle.
#[win32_derive::dllexport]
pub fn LoadCursorFromFileA(ctx: &mut Context, lpFileName: u32) -> HCURSOR {
    let Some(name) = super::guest_text(ctx, lpFileName, true).filter(|_| lpFileName != 0) else {
        crate::kernel32::set_last_error(ERROR_FILE_NOT_FOUND);
        return 0;
    };
    load_cursor_from_file(&String::from_utf16_lossy(&name))
}

/// Wine: dlls/user32/cursoricon.c LoadCursorFromFileW (as LoadCursorFromFileA).
#[win32_derive::dllexport]
pub fn LoadCursorFromFileW(ctx: &mut Context, lpFileName: u32) -> HCURSOR {
    let Some(name) = super::guest_text(ctx, lpFileName, false).filter(|_| lpFileName != 0) else {
        crate::kernel32::set_last_error(ERROR_FILE_NOT_FOUND);
        return 0;
    };
    load_cursor_from_file(&String::from_utf16_lossy(&name))
}
