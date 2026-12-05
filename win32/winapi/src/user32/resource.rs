use runtime::*;

use super::*;
use crate::{Ptr, dllexport::win32flags, gdi32, handle::HANDLE, kernel32, stub};

#[win32_derive::dllexport]
pub fn LoadCursorA(_ctx: &mut Context, _hInstance: HINSTANCE, lpCursorName: Ptr<u8>) -> HCURSOR {
    // Cursors and icons aren't drawn; a stable non-null handle per resource is enough.
    0xc_0000 | (lpCursorName.addr & 0xffff)
}

#[win32_derive::dllexport]
pub fn LoadIconA(_ctx: &mut Context, _hInstance: HINSTANCE, lpIconName: Ptr<u8>) -> HICON {
    // Cursors and icons aren't drawn; a stable non-null handle per resource is enough.
    0xc_0000 | (lpIconName.addr & 0xffff)
}

#[derive(Debug, PartialEq, Eq, win32_derive::ABIEnum)]
pub enum IMAGE {
    BITMAP = 0,
    ICON = 1,
    CURSOR = 2,
}

win32flags! {
    pub struct LR {
        // TODO: add flags
    }
}

fn is_intresource(x: u32) -> bool {
    x >> 16 == 0
}

#[win32_derive::dllexport]
pub fn LoadImageA(
    ctx: &mut Context,
    hInst: HINSTANCE,
    name: Ptr<u8>,
    typ: IMAGE,
    cx: u32,
    cy: u32,
    fuLoad: LR,
) -> HANDLE {
    assert!(hInst == 0 || hInst == kernel32::lock().image_base);

    assert!(is_intresource(name.addr));
    let name = exe::ResourceName::Id(name.addr);

    assert!(typ == IMAGE::BITMAP);
    let typ = exe::ResourceName::Id(match typ {
        IMAGE::CURSOR => exe::RT::CURSOR,
        IMAGE::BITMAP => exe::RT::BITMAP,
        IMAGE::ICON => exe::RT::ICON,
    } as u32);

    // assert!(cx == 0);
    // assert!(cy == 0);
    assert!(fuLoad.is_empty());

    let Some(buf) = kernel32::lock().find_resource(ctx, typ, name) else {
        log::warn!("LoadImage: resource not found");
        return HANDLE::null();
    };
    let (mut bitmap, pixels) = gdi32::Bitmap::parse(buf);
    assert_eq!(bitmap.width, cx);
    assert_eq!(bitmap.height, cy);

    let pixels = unsafe { pixels.as_ptr().offset_from_unsigned(ctx.memory.as_ptr()) };
    bitmap.pixels = pixels as u32;

    gdi32::lock().new_bitmap_handle(bitmap).0
}

pub type HCURSOR = u32;
pub type HICON = u32;
pub type HMENU = u32;

/// The string in the ANSI code page (characters above 0xff become '?'), cut to fit
/// `cchBufferMax` with its terminator; its length, or 0 if there is no such string.
#[win32_derive::dllexport]
pub fn LoadStringA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    uID: u32,
    lpBuffer: Ptr<u8>, /* STR */
    cchBufferMax: i32,
) -> i32 {
    let Some(bytes) = find_string_in(ctx, hInstance, uID) else {
        if cchBufferMax > 0 {
            ctx.memory.write::<u8>(lpBuffer.addr, 0);
        }
        return 0;
    };
    let text: Vec<u8> = bytes
        .chunks_exact(2)
        .map(|c| match u16::from_le_bytes([c[0], c[1]]) {
            u @ 0..=0xff => u as u8,
            _ => b'?',
        })
        .collect();
    if cchBufferMax <= 0 {
        return 0;
    }
    let n = text.len().min(cchBufferMax as usize - 1);
    let out = &mut ctx.memory[lpBuffer.addr..][..n + 1];
    out[..n].copy_from_slice(&text[..n]);
    out[n] = 0;
    n as i32
}

/// The module's RT_ACCELERATOR resource (its address is the handle; TranslateAccelerator doesn't
/// translate yet), or null with ERROR_RESOURCE_NAME_NOT_FOUND.
#[win32_derive::dllexport]
pub fn LoadAcceleratorsA(ctx: &mut Context, hInstance: HINSTANCE, lpTableName: u32) -> HACCEL {
    let name_s;
    let name = if lpTableName >> 16 == 0 {
        exe::ResourceName::Id(lpTableName)
    } else {
        name_s = ctx
            .memory
            .read_str(lpTableName)
            .encode_utf16()
            .collect::<Vec<u16>>();
        exe::ResourceName::Name(crate::kernel32::memory_wstr(&name_s))
    };
    let at = kernel32::find_resource_addr_in(ctx, hInstance, name, exe::ResourceName::Id(9));
    if at == 0 {
        kernel32::set_last_error(1814);
    }
    at
}

#[win32_derive::dllexport(stub)]
pub fn LoadAcceleratorsW(
    _ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpTableName: Ptr<u16>, /* WSTR */
) -> HACCEL {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn LoadCursorW(_ctx: &mut Context, _hInstance: HINSTANCE, lpCursorName: Ptr<u16>) -> HCURSOR {
    // Cursors and icons aren't drawn; a stable non-null handle per resource is enough.
    0xc_0000 | (lpCursorName.addr & 0xffff)
}

#[win32_derive::dllexport]
pub fn LoadIconW(_ctx: &mut Context, _hInstance: HINSTANCE, lpIconName: Ptr<u16>) -> HICON {
    // Cursors and icons aren't drawn; a stable non-null handle per resource is enough.
    0xc_0000 | (lpIconName.addr & 0xffff)
}

#[win32_derive::dllexport(stub)]
pub fn LoadMenuW(
    _ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpMenuName: Ptr<u16>, /* WSTR */
) -> HMENU {
    stub!(0)
}

fn find_string(ctx: &Context, uID: u32) -> Option<&[u8]> {
    find_string_in(ctx, 0, uID)
}

/// String `uID` (UTF-16, not terminated) of the module at `hmodule` (0: the exe).
fn find_string_in(ctx: &Context, hmodule: u32, uID: u32) -> Option<&[u8]> {
    // Strings are stored as blocks of 16 consecutive strings.
    let (resource_id, index) = ((uID >> 4) + 1, uID & 0xF);

    let mut block = kernel32::lock().find_resource_in(
        ctx,
        hmodule,
        exe::ResourceName::Id(exe::RT::STRING as u32),
        exe::ResourceName::Id(resource_id),
    )?;

    use zerocopy::FromBytes;
    // Each block is a sequence of two byte length-prefixed strings.
    // Iterate through them to find the requested index.
    for i in 0.. {
        let (len, rest) = <u16>::read_from_prefix(block).unwrap();
        let (cur, next) = rest.split_at(len as usize * 2);
        if i == index {
            return Some(cur);
        }
        block = next;
    }
    unreachable!()
}

#[win32_derive::dllexport]
pub fn LoadStringW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    uID: u32,
    lpBuffer: Ptr<u16>, /* WSTR */
    cchBufferMax: i32,
) -> i32 {
    // GetModuleHandle(null) hands back the image base, so a program asking for
    // its own resources passes either that or null.
    assert!(hInstance == 0 || hInstance == kernel32::lock().image_base);
    assert!(cchBufferMax > 0);
    let Some(bytes) = find_string(ctx, uID) else {
        panic!();
    };
    let buf = Vec::from(bytes);
    let out = &mut ctx.memory[lpBuffer.addr..][..cchBufferMax as usize * 2];
    // TODO: handle case where buf.len() > cchBufferMax
    out[..buf.len()].copy_from_slice(&buf);
    buf.len() as i32 / 2
}
