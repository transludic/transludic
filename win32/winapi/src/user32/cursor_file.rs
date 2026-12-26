//! LoadCursorFromFileA/W: a cursor from a .cur or .ani file of the guest's file system. Cursors
//! aren't drawn here (the host shows its own), so a file that would load gets a handle of its own
//! and one that wouldn't gets NULL, with Wine's last errors.
// provenance: wine-informed dlls/user32/cursoricon.c CURSORICON_LoadFromFile (LGPL-2.1-or-later)

use runtime::Context;

use super::HCURSOR;

const ERROR_SUCCESS: u32 = 0;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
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

/// Whether a cursor image at the start of `b` (its bytes to the end of the file: `maxsize`)
/// would load: a PNG that decodes, or a DIB whose header is BITMAPCOREHEADER, or
/// BITMAPINFOHEADER with BI_RGB or BI_BITFIELDS, inside the bytes there are. Wine:
/// cursoricon.c create_icon_frame (PNG_SIGN: load_png; the header checks).
fn image_loads(b: &[u8]) -> bool {
    const PNG_SIGN: u32 = 0x474e_5089;
    let Some(size) = u32_at(b, 0) else {
        return false;
    };
    if size == PNG_SIGN {
        return png_loads(b);
    }
    if b.len() < 12 || b.len() < size as usize {
        return false;
    }
    let compression = u32_at(b, 16).unwrap_or(u32::MAX);
    if !(size == 12 || (size == 40 && (compression == 0 || compression == 3))) {
        return false;
    }
    // The header with its colour table, then the colour image (half the height: the other half
    // is the mask) must be inside the bytes there are (create_icon_frame's "truncated file").
    dib_sizes(b, size, compression)
        .is_some_and(|(info, color)| info.checked_add(color).is_some_and(|n| n <= b.len() as u64))
}

/// (bitmap_info_size, the colour image's size) of a DIB header: Wine's bitmap_info_size,
/// DIB_GetBitmapInfo and get_dib_image_size(width, height / 2, bpp).
fn dib_sizes(b: &[u8], size: u32, compression: u32) -> Option<(u64, u64)> {
    let (width, height, bpp, info) = if size == 12 {
        let bpp = u16_at(b, 10)?;
        let colors: u64 = if bpp <= 8 {
            1u64.checked_shl(u32::from(bpp))?
        } else {
            0
        };
        let w = i64::from(u16_at(b, 4)?);
        let h = i64::from(u16_at(b, 6)?);
        (w, h, bpp, 12u64.checked_add(colors.checked_mul(3)?)?)
    } else {
        let bpp = u16_at(b, 14)?;
        let w = i64::from(u32_at(b, 4)? as i32);
        let h = i64::from(u32_at(b, 8)? as i32);
        let mut colors = u64::from(u32_at(b, 32)?).min(256);
        if colors == 0 && bpp <= 8 {
            colors = 1u64.checked_shl(u32::from(bpp))?;
        }
        let masks: u64 = if compression == 3 { 3 } else { 0 };
        let head = u64::from(size).max(40u64.checked_add(masks.checked_mul(4)?)?);
        (w, h, bpp, head.checked_add(colors.checked_mul(4)?)?)
    };
    // ((width * bpp + 31) / 8 & ~3) * |height / 2|
    let stride = width
        .checked_mul(i64::from(bpp))?
        .checked_add(31)?
        .checked_div(8)?
        & !3;
    let rows = height.checked_div(2)?.checked_abs()?;
    let color = u64::try_from(stride.checked_mul(rows)?).ok()?;
    Some((info, color))
}

/// The most a PNG cursor image may decode to here (a cursor is at most 256x256; this leaves room
/// while keeping a small file claiming a huge image from asking for gigabytes).
const MAX_PNG_DECODED: usize = 16 << 20;

/// Whether a PNG image decodes (create_icon_frame's PNG_SIGN case: load_png with libpng, which
/// warns about a bad chunk CRC rather than failing).
fn png_loads(b: &[u8]) -> bool {
    let mut d = png::Decoder::new(std::io::Cursor::new(b));
    d.ignore_checksums(true);
    let Ok(mut r) = d.read_info() else {
        return false;
    };
    let n = r.output_buffer_size();
    if n > MAX_PNG_DECODED {
        crate::faked::faked!(
            "user32",
            "LoadCursorFromFile: a PNG image over 16 MB decoded isn't loaded (no cursor)"
        );
        return false;
    }
    let mut buf = Vec::new();
    if buf.try_reserve_exact(n).is_err() {
        return false;
    }
    buf.resize(n, 0);
    r.next_frame(&mut buf).is_ok()
}

/// A .cur (or .ico) file's directory and its first image (cursoricon.c CURSORICON_LoadFromFile):
/// the directory and its entries in the file, the entry's image inside the file (dwDIBOffset and
/// dwDIBOffset + dwDIBSize at most the file's size), and the image as create_icon_from_bmi takes
/// it (its bytes run to the end of the file). None: no cursor.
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
    image_loads(b.get(offset..)?).then_some(())
}

/// The chunks of a RIFF list's body: (id, data).
fn chunks(mut b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let id = b.get(..4)?;
        let len = u32_at(b, 4)? as usize;
        let data = b.get(8..8usize.checked_add(len)?)?;
        let next = 8usize.checked_add(len)?.checked_add(len & 1)?;
        b = b.get(next..).unwrap_or(&[]);
        Some((id, data))
    })
}

/// An animated cursor (RIFF ACON): it needs an "anih" header with ANI_FLAG_ICON (frames that are
/// icons; raw frames aren't supported, as in Wine), and its first frame, the first "icon" chunk in
/// the "fram" list, loading as a .cur. Wine: cursoricon.c CURSORICON_CreateIconFromANI. The
/// animation itself isn't kept (faked).
fn ani_first_frame(b: &[u8]) -> Option<&[u8]> {
    const ANI_FLAG_ICON: u32 = 1;
    if b.get(8..12)? != b"ACON" {
        return None;
    }
    let body = b.get(12..)?;
    let anih = chunks(body).find(|(id, _)| *id == b"anih")?.1;
    if u32_at(anih, 32)? & ANI_FLAG_ICON == 0 {
        return None;
    }
    let fram = chunks(body)
        .find(|(id, d)| *id == b"LIST" && d.get(..4) == Some(b"fram"))?
        .1;
    chunks(fram.get(4..)?)
        .find(|(id, _)| *id == b"icon")
        .map(|(_, d)| d)
}

/// Larger files aren't cursors anyone ships; they aren't read whole into memory (on wasm32 that
/// could exhaust it).
const MAX_CURSOR_FILE: u64 = 16 << 20;

/// Whether `h` is a handle LoadCursorFromFile gave, or CopyIcon for one of those.
pub(crate) fn is_file_cursor(h: u32) -> bool {
    let n = NEXT.load(std::sync::atomic::Ordering::Relaxed);
    h.checked_sub(FILE_CURSOR_BASE)
        .is_some_and(|d| d & 3 == 0 && d >> 2 < n)
}

fn load_cursor_from_file(name: &str) -> HCURSOR {
    use std::io::{Read, Seek, SeekFrom};
    let path = crate::kernel32::resolve_path(name);
    let Ok(mut file) = host::fs::OpenOptions::new().read(true).open(&path) else {
        crate::kernel32::set_last_error(ERROR_FILE_NOT_FOUND);
        return 0;
    };
    let len = file.seek(SeekFrom::End(0)).unwrap_or(0);
    // (Wine maps the file: an empty one can't be mapped.)
    if len == 0 {
        crate::kernel32::set_last_error(ERROR_FILE_INVALID);
        return 0;
    }
    if len > MAX_CURSOR_FILE {
        crate::faked::faked!(
            "user32",
            "LoadCursorFromFile: a file over 16 MB isn't read (no cursor)"
        );
        crate::kernel32::set_last_error(ERROR_SUCCESS);
        return 0;
    }
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(0)).is_err() || file.read_to_end(&mut bytes).is_err() {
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
    // (Said here because CopyImage itself fails without a line; "differs", as a program that never
    // copies the cursor this way loses nothing.)
    crate::faked::faked!(
        kind: "differs",
        "user32",
        "LoadCursorFromFile: CopyImage doesn't take the cursor (NULL, ERROR_INVALID_CURSOR_HANDLE), only CopyIcon copies it"
    );
    next_handle()
}

fn next_handle() -> HCURSOR {
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    FILE_CURSOR_BASE.wrapping_add(n.wrapping_mul(4))
}

/// CopyIcon of a cursor from a file: a handle of its own, as good as the first (a file's cursor is
/// no more than its handle here). None for any other handle.
pub(super) fn copy(h: u32) -> Option<HCURSOR> {
    is_file_cursor(h).then(next_handle)
}

/// Wine: dlls/user32/cursoricon.c LoadCursorFromFileA (LoadImageA(IMAGE_CURSOR,
/// LR_LOADFROMFILE | LR_DEFAULTSIZE), CURSORICON_LoadFromFile). A missing file: NULL,
/// ERROR_FILE_NOT_FOUND; an empty one: NULL, ERROR_FILE_INVALID; a file that isn't a cursor
/// (no entries, an image outside the file, a RIFF that isn't ACON): NULL; a cursor: its handle.
#[win32_derive::dllexport]
pub fn LoadCursorFromFileA(ctx: &mut Context, lpFileName: u32) -> HCURSOR {
    let Some(name) =
        super::guest_text(ctx, lpFileName, true).filter(|n| lpFileName != 0 && !n.is_empty())
    else {
        crate::kernel32::set_last_error(ERROR_PATH_NOT_FOUND);
        return 0;
    };
    load_cursor_from_file(&String::from_utf16_lossy(&name))
}

/// Wine: dlls/user32/cursoricon.c LoadCursorFromFileW (as LoadCursorFromFileA).
#[win32_derive::dllexport]
pub fn LoadCursorFromFileW(ctx: &mut Context, lpFileName: u32) -> HCURSOR {
    let Some(name) =
        super::guest_text(ctx, lpFileName, false).filter(|n| lpFileName != 0 && !n.is_empty())
    else {
        crate::kernel32::set_last_error(ERROR_PATH_NOT_FOUND);
        return 0;
    };
    load_cursor_from_file(&String::from_utf16_lossy(&name))
}
