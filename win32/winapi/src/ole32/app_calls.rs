// provenance: clean (the recorded rows of ticket 3625, probes doom30.c and more.c)
//! IsAccelerator, OleTranslateAccelerator, OleDuplicateData, the menu descriptors,
//! OleLockRunning and CoDisconnectObject. A COM object's vtable has 4-byte slots in a 32-bit
//! program and 8-byte slots in a 64-bit one; the pointers we hand it are below 4 GB.

#![allow(non_snake_case)]

use runtime::Context;

use crate::gdi32::{self, HGDIOBJ, Object};
use crate::guest::{ptr_size, read_ptr, user_bytes, write_bytes};
use crate::kernel32::{self, GMEM, set_last_error};

const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const ERROR_INVALID_HANDLE: u32 = 6;

const WM_KEYDOWN: u32 = 0x100;
const WM_CHAR: u32 = 0x102;
const WM_SYSKEYDOWN: u32 = 0x104;
const WM_SYSCHAR: u32 = 0x106;
const FVIRTKEY: u16 = 0x01;
const FSHIFT: u16 = 0x04;
const FCONTROL: u16 = 0x08;
const FALT: u16 = 0x10;

const IID_IUNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const IID_IMARSHAL: [u8; 16] = [3, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const IID_IRUNNABLEOBJECT: [u8; 16] = [0x26, 1, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];

fn dword(ctx: &Context, at: u32) -> Option<u32> {
    let bytes = user_bytes(&ctx.memory, at, 4)?;
    <[u8; 4]>::try_from(bytes).ok().map(u32::from_le_bytes)
}

/// Call method `slot` of the program's COM object `obj` with `args` after `this`; None if the
/// object, its vtable or the method isn't there to call.
fn method(ctx: &mut Context, obj: u32, slot: u32, args: &[u32]) -> Option<u32> {
    let vtable = u32::try_from(read_ptr(ctx, obj)?).ok()?;
    let at = vtable.checked_add(slot.checked_mul(ptr_size(ctx))?)?;
    let f = u32::try_from(read_ptr(ctx, at)?).ok()?;
    let f = ctx.try_indirect32(f)?;
    let all: Vec<u32> = std::iter::once(obj).chain(args.iter().copied()).collect();
    Some(ctx.call_guest(f, &all))
}

/// obj->QueryInterface(iid): the interface, or 0 if it hasn't that one; None if it can't be
/// asked. The IID and the out pointer live below the program's stack pointer meanwhile.
fn query_interface(ctx: &mut Context, obj: u32, iid: &[u8; 16]) -> Option<u32> {
    let esp = ctx.cpu.regs.esp;
    #[cfg(feature = "x64")]
    let top = if ctx.cpu.long_mode() {
        u32::try_from(ctx.cpu64.regs.rsp).ok()?
    } else {
        esp
    };
    #[cfg(not(feature = "x64"))]
    let top = esp;
    let scratch = top.checked_sub(48)? & !15;
    let out = scratch.checked_add(16)?;
    if !write_bytes(&mut ctx.memory, scratch, iid) || !write_bytes(&mut ctx.memory, out, &[0; 8]) {
        return None;
    }
    ctx.cpu.regs.esp = scratch;
    let hr = method(ctx, obj, 0, &[scratch, out]);
    ctx.cpu.regs.esp = esp;
    let found = crate::guest::bytes(&ctx.memory, out, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes);
    Some(if hr? & 0x8000_0000 != 0 { 0 } else { found })
}

/// The command of the first of the table's first `count` entries that the key message `msg`
/// types; None for a table with fewer entries than that.
///
/// A virtual key entry matches WM_KEYDOWN, WM_SYSKEYDOWN and WM_SYSCHAR when Shift, Ctrl and Alt
/// are down in the key state exactly as it says. A character entry without FALT matches
/// WM_CHAR, whatever Alt does; one with FALT matches WM_SYSCHAR and WM_SYSKEYDOWN whose lParam
/// has the context code (bit 29) and isn't an extended key (bit 24). The recorded rows
/// "IsAccelerator ..." of doom_rev2.wine.txt.
fn accelerator(ctx: &mut Context, table: u32, count: u32, msg: u32) -> Option<u16> {
    // MSG: hwnd (pointer size), message, then wParam at the next pointer boundary.
    let (message_at, wparam_at, lparam_at) = if ptr_size(ctx) == 8 {
        (8, 16, 24)
    } else {
        (4, 8, 12)
    };
    let message = dword(ctx, msg.checked_add(message_at)?)?;
    let wparam = dword(ctx, msg.checked_add(wparam_at)?)?;
    if table == 0 || !matches!(message, WM_KEYDOWN | WM_CHAR | WM_SYSKEYDOWN | WM_SYSCHAR) {
        return None;
    }
    let sys = matches!(message, WM_SYSKEYDOWN | WM_SYSCHAR);
    let alt_typed = sys && dword(ctx, msg.checked_add(lparam_at)?)? >> 24 & 0x21 == 0x20;
    let entries = crate::user32::accelerator_entries(ctx, table);
    let count = usize::try_from(count).ok()?;
    let entries = entries.get(..count)?;
    let mut mask = 0;
    for (vk, flag) in [(0x10, FSHIFT), (0x11, FCONTROL), (0x12, FALT)] {
        if crate::user32::GetKeyState(ctx, vk) as u16 & 0x8000 != 0 {
            mask |= flag;
        }
    }
    entries.iter().find_map(|&(flags, key, command)| {
        let typed = if flags & FVIRTKEY != 0 {
            message != WM_CHAR && flags & (FSHIFT | FCONTROL | FALT) == mask
        } else if message == WM_CHAR {
            flags & FALT == 0
        } else {
            flags & FALT != 0 && alt_typed
        };
        (typed && wparam == u32::from(key)).then_some(command)
    })
}

/// Whether the key message is one of the accelerators, and its command in *lpwCmd (which may
/// be NULL). More entries asked for than the table has match nothing.
///
/// Wine: the recorded rows "IsAccelerator ...".
#[win32_derive::dllexport]
pub fn IsAccelerator(
    ctx: &mut Context,
    hAccel: u32,
    cAccelEntries: i32,
    lpMsg: u32,
    lpwCmd: u32,
) -> bool {
    let count = u32::try_from(cAccelEntries).unwrap_or(0);
    let Some(command) = accelerator(ctx, hAccel, count, lpMsg) else {
        return false;
    };
    if lpwCmd != 0 && !crate::guest::write_user(&mut ctx.memory, lpwCmd, &command.to_le_bytes()) {
        crate::guest::bad_pointer("IsAccelerator", lpwCmd);
        return false;
    }
    true
}

/// A key message that is one of the container's accelerators goes to its frame's
/// TranslateAccelerator, whose result is returned; S_FALSE for any other.
///
/// Wine: the recorded rows of more.c.
#[win32_derive::dllexport]
pub fn OleTranslateAccelerator(
    ctx: &mut Context,
    lpFrame: u32,
    lpFrameInfo: u32,
    lpmsg: u32,
) -> u32 {
    /// IOleInPlaceFrame: IUnknown, IOleWindow's two, IOleInPlaceUIWindow's four,
    /// InsertMenus, SetMenu, RemoveMenus, SetStatusText, EnableModeless, then this.
    const TRANSLATE_ACCELERATOR: u32 = 14;
    // OLEINPLACEFRAMEINFO: cb, fMDIApp, hwndFrame, haccel, cAccelEntries.
    let (table_at, count_at) = if ptr_size(ctx) == 8 {
        (16, 24)
    } else {
        (12, 16)
    };
    let info = |ctx: &Context, at: u32| dword(ctx, lpFrameInfo.checked_add(at)?);
    let (Some(table), Some(count)) = (info(ctx, table_at), info(ctx, count_at)) else {
        return E_INVALIDARG;
    };
    let Some(command) = accelerator(ctx, table, count, lpmsg) else {
        return S_FALSE;
    };
    method(
        ctx,
        lpFrame,
        TRANSLATE_ACCELERATOR,
        &[lpmsg, u32::from(command)],
    )
    .unwrap_or(E_INVALIDARG)
}

/// A copy of a global memory block, allocated with `flags` (GMEM_MOVEABLE if 0); 0 if `handle`
/// is no block with a size.
fn duplicate_global(ctx: &mut Context, handle: u32, flags: u32) -> u32 {
    let size = kernel32::GlobalSize(ctx, handle);
    if size == 0 {
        set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    let from = kernel32::GlobalLock(ctx, handle);
    let data = crate::guest::bytes(&ctx.memory, from, size as usize).map(<[u8]>::to_vec);
    kernel32::GlobalUnlock(ctx, handle);
    let Some(data) = data else {
        set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    let flags = if flags == 0 {
        GMEM::MOVEABLE
    } else {
        GMEM::from_bits_retain(flags)
    };
    let copy = kernel32::GlobalAlloc(ctx, flags, size);
    if copy == 0 {
        return 0;
    }
    let to = kernel32::GlobalLock(ctx, copy);
    write_bytes(&mut ctx.memory, to, &data);
    kernel32::GlobalUnlock(ctx, copy);
    set_last_error(0);
    copy
}

/// A copy of clipboard data: a bitmap, palette or enhanced metafile is copied as such,
/// anything else as a global memory block. A metafile picture isn't copied.
///
/// Microsoft: "OleDuplicateData function". Wine: the recorded rows "OleDuplicateData ...".
#[win32_derive::dllexport]
pub fn OleDuplicateData(ctx: &mut Context, hSrc: u32, cfFormat: u32, uiFlags: u32) -> u32 {
    const CF_BITMAP: u32 = 2;
    const CF_METAFILEPICT: u32 = 3;
    const CF_PALETTE: u32 = 9;
    const CF_ENHMETAFILE: u32 = 14;
    if hSrc == 0 {
        set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    match cfFormat & 0xffff {
        CF_BITMAP => {
            // The last error stays as it was.
            let error = crate::last_error::read_last_error(ctx);
            let copy = crate::user32::CopyImage(ctx, hSrc, 0, 0, 0, 0);
            set_last_error(error);
            copy
        }
        CF_PALETTE => {
            let mut state = gdi32::lock();
            let entries = match state.objects.get(HGDIOBJ::from_raw(hSrc)) {
                Some(Object::Palette(entries)) => entries.clone(),
                _ => return 0,
            };
            state.objects.add(Object::Palette(entries)).to_raw()
        }
        CF_ENHMETAFILE => {
            let mut state = gdi32::lock();
            let picture = match state.objects.get(HGDIOBJ::from_raw(hSrc)) {
                Some(Object::Metafile(picture)) if picture.enhanced => picture.clone(),
                _ => return 0,
            };
            state.objects.add(Object::Metafile(picture)).to_raw()
        }
        CF_METAFILEPICT => {
            crate::faked::faked!(
                kind: "refuses",
                "ole32",
                "OleDuplicateData(CF_METAFILEPICT): a metafile picture isn't copied"
            );
            0
        }
        _ => duplicate_global(ctx, hSrc, uiFlags),
    }
}

/// The descriptor of a container's menu bar for OleSetMenuDescriptor: a global block of
/// Wine's size (40 bytes, 56 for a 64-bit program) holding the menu and the six group widths;
/// NULL without both.
///
/// Wine: the recorded rows "OleCreateMenuDescriptor ...".
#[win32_derive::dllexport]
pub fn OleCreateMenuDescriptor(ctx: &mut Context, hmenuCombined: u32, lpMenuWidths: u32) -> u32 {
    let widths = user_bytes(&ctx.memory, lpMenuWidths, 24).map(<[u8]>::to_vec);
    let Some(widths) = widths.filter(|_| hmenuCombined != 0) else {
        return 0;
    };
    let size = if ptr_size(ctx) == 8 { 56 } else { 40 };
    let handle = kernel32::GlobalAlloc(ctx, GMEM::MOVEABLE | GMEM::ZEROINIT, size);
    if handle == 0 {
        return 0;
    }
    let at = kernel32::GlobalLock(ctx, handle);
    let mut data = hmenuCombined.to_le_bytes().to_vec();
    data.extend_from_slice(&widths);
    write_bytes(&mut ctx.memory, at, &data);
    kernel32::GlobalUnlock(ctx, handle);
    handle
}

/// Frees a menu descriptor (NULL is fine).
///
/// Wine: the recorded rows "OleDestroyMenuDescriptor ...".
#[win32_derive::dllexport]
pub fn OleDestroyMenuDescriptor(ctx: &mut Context, holemenu: u32) -> u32 {
    if holemenu != 0 {
        kernel32::GlobalFree(ctx, crate::Ptr::new(holemenu));
    }
    S_OK
}

/// Locks or unlocks an object's running state through its IRunnableObject::LockRunning; S_OK
/// for an object without that interface.
///
/// Microsoft: "OleLockRunning function". Wine: the recorded rows "OleLockRunning ...".
#[win32_derive::dllexport]
pub fn OleLockRunning(ctx: &mut Context, pUnknown: u32, fLock: u32, fLastUnlockCloses: u32) -> u32 {
    /// IRunnableObject: IUnknown, GetRunningClass, Run, IsRunning, then this.
    const LOCK_RUNNING: u32 = 6;
    const RELEASE: u32 = 2;
    if pUnknown == 0 {
        return E_INVALIDARG;
    }
    let Some(runnable) = query_interface(ctx, pUnknown, &IID_IRUNNABLEOBJECT) else {
        return E_INVALIDARG;
    };
    if runnable == 0 {
        return S_OK;
    }
    let hr = method(ctx, runnable, LOCK_RUNNING, &[fLock, fLastUnlockCloses]);
    method(ctx, runnable, RELEASE, &[]);
    hr.unwrap_or(E_OUTOFMEMORY)
}

/// Tells an object that marshals itself (IMarshal) to drop its remote connections, and returns
/// what it says. We marshal nothing to other processes, so another object has none to drop.
///
/// Microsoft: "CoDisconnectObject function". Wine: the recorded rows "CoDisconnectObject ...".
#[win32_derive::dllexport]
pub fn CoDisconnectObject(ctx: &mut Context, pUnk: u32, dwReserved: u32) -> u32 {
    /// IMarshal: IUnknown, five methods up to ReleaseMarshalData, then this.
    const DISCONNECT_OBJECT: u32 = 8;
    const RELEASE: u32 = 2;
    if pUnk == 0 {
        return E_INVALIDARG;
    }
    let Some(marshal) = query_interface(ctx, pUnk, &IID_IMARSHAL) else {
        return E_INVALIDARG;
    };
    if marshal != 0 {
        let hr = method(ctx, marshal, DISCONNECT_OBJECT, &[dwReserved]);
        method(ctx, marshal, RELEASE, &[]);
        return hr.unwrap_or(E_INVALIDARG);
    }
    if let Some(unknown) = query_interface(ctx, pUnk, &IID_IUNKNOWN)
        && unknown != 0
    {
        method(ctx, unknown, RELEASE, &[]);
    }
    S_OK
}
