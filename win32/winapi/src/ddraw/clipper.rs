//! IDirectDrawClipper. Wine: dlls/ddraw/clipper.c.

use std::collections::HashMap;

use runtime::Context;

use crate::{
    RECT,
    com::{self, com_methods},
    ddraw::{DD, state},
    region::{Region, RgnOp},
    user32::HWND,
};

#[derive(Default)]
pub struct Clipper {
    /// COM references (Wine: ddraw_clipper.ref).
    pub refs: u32,
    /// SetHWnd's window (0: none): the clip list is then the window's visible region.
    pub window: u32,
    /// SetClipList's region (None: no clip list).
    pub region: Option<Region>,
    /// Initialize was called (Wine: clipper->initialized; a clipper from CreateClipper isn't).
    pub initialized: bool,
}

/// The live clippers, by COM pointer.
pub fn clippers() -> std::cell::RefMut<'static, HashMap<u32, Clipper>> {
    state().clipper.borrow_mut()
}

fn new_clipper_iface(ctx: &mut Context) -> Option<u32> {
    let vtable = unsafe { &mut *std::ptr::addr_of_mut!(IDirectDrawClipper::VTABLE) };
    com::try_new_object(ctx, "ddraw", vtable, IDirectDrawClipper::EXPORTS).ok()
}

/// DirectDrawCreateClipper and IDirectDraw*::CreateClipper (which call it). Wine:
/// dlls/ddraw/main.c DirectDrawCreateClipper: aggregation is CLASS_E_NOAGGREGATION; the new
/// clipper has one reference, no window and no clip list. The flags are unused.
pub fn create_clipper(ctx: &mut Context, _flags: u32, out: u32, outer: u32) -> DD {
    if outer != 0 {
        return DD::CLASS_E_NOAGGREGATION;
    }
    let Some(addr) = new_clipper_iface(ctx) else {
        return DD::ERR_GENERIC;
    };
    clippers().insert(
        addr,
        Clipper {
            refs: 1,
            ..Default::default()
        },
    );
    if !crate::guest::write_bytes(&mut ctx.memory, out, &addr.to_le_bytes()) {
        crate::guest::bad_pointer("CreateClipper", out);
    }
    DD::OK
}

/// A reference on the clipper (SetClipper's, AddRef's); 0 for one that isn't live (Wine:
/// ddraw_clipper_is_valid fails, 0).
pub fn clipper_addref(addr: u32) -> u32 {
    match clippers().get_mut(&addr) {
        Some(c) => {
            c.refs = c.refs.saturating_add(1);
            c.refs
        }
        None => 0,
    }
}

/// Drop a reference on the clipper; at 0 it is freed. Wine: dlls/ddraw/clipper.c
/// ddraw_clipper_Release.
pub fn clipper_release(addr: u32) -> u32 {
    let mut all = clippers();
    let Some(c) = all.get_mut(&addr) else {
        return 0;
    };
    c.refs = c.refs.saturating_sub(1);
    let left = c.refs;
    if left == 0 {
        all.remove(&addr);
    }
    left
}

/// The window's visible region in screen coordinates (Wine: clipper.c get_window_region,
/// GetRandomRgn(SYSRGN)), or None when it isn't a window (E_FAIL): the window's client area at
/// its screen origin (user32 ClientToScreen; ddraw7.c test_clipper_blt: rcBound is the
/// MapWindowPoints'd client rect), nothing covering it. A window not in user32's table (the
/// legacy host window): the host window's rect, as before.
fn window_region(ctx: &mut Context, window: u32) -> Option<Region> {
    if !crate::user32::IsWindow(ctx, HWND::from_raw(window)) {
        return None;
    }
    if let (Some((x, y)), Some((w, h))) = (
        crate::user32::client_offset(window),
        crate::user32::client_size(window),
    ) && crate::user32::with_window(HWND::from_raw(window), |_| ()).is_some()
    {
        return Some(Region::from_rect(RECT {
            left: x,
            top: y,
            right: x.wrapping_add(w),
            bottom: y.wrapping_add(h),
        }));
    }
    let rect = crate::user32::state()
        .window
        .borrow()
        .as_ref()
        .map_or(RECT::from_size(640, 480), |w| w.borrow().rect());
    Some(Region::from_rect(rect))
}

/// The clipper's clip list (its window's region, or its own), or the error GetClipList
/// answers. Wine: dlls/ddraw/clipper.c ddraw_clipper_GetClipList.
pub fn clip_region(ctx: &mut Context, addr: u32) -> Result<Region, DD> {
    let (window, region) = {
        let all = clippers();
        let Some(c) = all.get(&addr) else {
            return Err(DD::ERR_INVALIDPARAMS);
        };
        (c.window, c.region.clone())
    };
    if window != 0 {
        return window_region(ctx, window).ok_or(DD::ERR_GENERIC);
    }
    region.ok_or(DD::ERR_NOCLIPLIST)
}

pub mod IDirectDrawClipper {
    use super::*;

    com_methods!(
        "IDirectDrawClipper",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetClipList",
            "GetHWnd",
            "Initialize",
            "IsClipListChanged",
            "SetClipList",
            "SetHWnd",
        ]
    );

    /// Wine: dlls/ddraw/clipper.c ddraw_clipper_QueryInterface: not a clipper is
    /// DDERR_INVALIDPARAMS; IDirectDrawClipper and IUnknown are the clipper itself with a
    /// reference added; else E_NOINTERFACE with *object cleared.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> DD {
        if !clippers().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        let name = crate::guest::bytes(&ctx.memory, riid, 16)
            .filter(|_| riid != 0)
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
            .and_then(|g| crate::faked::guid_name(&g));
        let (hr, obj) = match name {
            Some("IID_IDirectDrawClipper" | "IID_IUnknown") => {
                clipper_addref(this);
                (DD::OK, this)
            }
            _ => {
                crate::faked::qi_refused(&ctx.memory, "ddraw", "IDirectDrawClipper", riid);
                (DD::E_NOINTERFACE, 0)
            }
        };
        if !crate::guest::write_bytes(&mut ctx.memory, ppvObject, &obj.to_le_bytes()) {
            crate::guest::bad_pointer("IDirectDrawClipper::QueryInterface", ppvObject);
        }
        hr
    }

    /// Wine: dlls/ddraw/clipper.c ddraw_clipper_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        clipper_addref(this)
    }

    /// Wine: dlls/ddraw/clipper.c ddraw_clipper_Release. Windows goes through the object's
    /// vtable: with its vtable pointer overwritten, Release returns 0 and leaves the clipper
    /// (ddraw/tests ddraw1.c test_clipper_refcount, "with the exception of Release"; Wine's
    /// todo_wine there). The program's own Release only; surfaces drop theirs directly.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let vtable = unsafe { *std::ptr::addr_of!(VTABLE) };
        if crate::guest::bytes(&ctx.memory, this, 4).is_some()
            && ctx.memory.read::<u32>(this) != vtable
            && clippers().contains_key(&this)
        {
            return 0;
        }
        clipper_release(this)
    }

    /// Wine: dlls/ddraw/clipper.c ddraw_clipper_GetClipList: with a window, its visible region
    /// (E_FAIL when it is gone); else the clip list (DDERR_NOCLIPLIST without one); `rect`
    /// intersects it; *size becomes GetRegionData's answer for the caller's buffer (the size
    /// needed when `clip_list` is NULL, 0 when *size is too small, else the size written).
    #[win32_derive::dllexport]
    pub fn GetClipList(
        ctx: &mut Context,
        this: u32,
        lpRect: u32,
        lpClipList: u32,
        lpdwSize: u32,
    ) -> DD {
        let mut region = match clip_region(ctx, this) {
            Ok(r) => r,
            Err(e) => return e,
        };
        if lpRect != 0 {
            let Some(rect) = crate::Ptr::<RECT>::new(lpRect).read(&ctx.memory) else {
                crate::guest::bad_pointer("IDirectDrawClipper::GetClipList", lpRect);
                return DD::ERR_INVALIDPARAMS;
            };
            region = region.combine(&Region::from_rect_ordered(rect), RgnOp::And);
        }
        let data = region.rgndata();
        let Some(have) = crate::guest::bytes(&ctx.memory, lpdwSize, 4)
            .filter(|_| lpdwSize != 0)
            .map(crate::ddraw::methods::le32)
        else {
            crate::guest::bad_pointer("IDirectDrawClipper::GetClipList", lpdwSize);
            return DD::ERR_INVALIDPARAMS;
        };
        // Wine: dlls/win32u/region.c NtGdiGetRegionData.
        let answer = if lpClipList == 0 {
            data.len() as u32
        } else if (have as usize) < data.len() {
            0
        } else if crate::guest::write_bytes(&mut ctx.memory, lpClipList, &data) {
            data.len() as u32
        } else {
            crate::guest::bad_pointer("IDirectDrawClipper::GetClipList", lpClipList);
            0
        };
        crate::guest::write_bytes(&mut ctx.memory, lpdwSize, &answer.to_le_bytes());
        DD::OK
    }

    /// Wine: dlls/ddraw/clipper.c ddraw_clipper_GetHWnd.
    #[win32_derive::dllexport]
    pub fn GetHWnd(ctx: &mut Context, this: u32, lphWnd: u32) -> DD {
        let Some(window) = clippers().get(&this).map(|c| c.window) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if !crate::guest::write_bytes(&mut ctx.memory, lphWnd, &window.to_le_bytes()) {
            crate::guest::bad_pointer("IDirectDrawClipper::GetHWnd", lphWnd);
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    /// Wine: dlls/ddraw/clipper.c ddraw_clipper_Initialize: DDERR_ALREADYINITIALIZED the
    /// second time.
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, this: u32, _lpDD: u32, _dwFlags: u32) -> DD {
        let mut all = clippers();
        let Some(c) = all.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if c.initialized {
            return DD::ERR_ALREADYINITIALIZED;
        }
        c.initialized = true;
        DD::OK
    }

    /// Wine: dlls/ddraw/clipper.c ddraw_clipper_IsClipListChanged (a stub there too): FALSE.
    #[win32_derive::dllexport]
    pub fn IsClipListChanged(ctx: &mut Context, this: u32, lpbChanged: u32) -> DD {
        if !clippers().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        crate::faked::faked!(
            "ddraw",
            "IDirectDrawClipper::IsClipListChanged answers FALSE (as Wine's stub)"
        );
        if !crate::guest::write_bytes(&mut ctx.memory, lpbChanged, &0u32.to_le_bytes()) {
            crate::guest::bad_pointer("IDirectDrawClipper::IsClipListChanged", lpbChanged);
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    /// Wine: dlls/ddraw/clipper.c ddraw_clipper_SetClipList: DDERR_CLIPPERISUSINGHWND while a
    /// window is set; NULL clears the list; else ExtCreateRegion's region of the RGNDATA (E_FAIL
    /// when it can't make one).
    #[win32_derive::dllexport]
    pub fn SetClipList(ctx: &mut Context, this: u32, lpClipList: u32, _dwFlags: u32) -> DD {
        match clippers().get(&this) {
            None => return DD::ERR_INVALIDPARAMS,
            Some(c) if c.window != 0 => return DD::ERR_CLIPPERISUSINGHWND,
            Some(_) => {}
        }
        let region = if lpClipList == 0 {
            None
        } else {
            let count = crate::guest::bytes(&ctx.memory, lpClipList.wrapping_add(8), 4)
                .map(|b| crate::ddraw::methods::le32(b) as usize);
            let data = count.and_then(|n| {
                crate::guest::bytes(
                    &ctx.memory,
                    lpClipList,
                    32usize.saturating_add(n.saturating_mul(16)),
                )
            });
            match data.and_then(Region::from_rgndata) {
                Some(r) => Some(r),
                None => {
                    // Wine deletes the old region before ExtCreateRegion fails, leaving none.
                    if let Some(c) = clippers().get_mut(&this) {
                        c.region = None;
                    }
                    return DD::ERR_GENERIC;
                }
            }
        };
        if let Some(c) = clippers().get_mut(&this) {
            c.region = region;
        }
        DD::OK
    }

    /// Wine: dlls/ddraw/clipper.c ddraw_clipper_SetHWnd: any flags are DDERR_INVALIDPARAMS.
    #[win32_derive::dllexport]
    pub fn SetHWnd(_ctx: &mut Context, this: u32, dwFlags: u32, hWnd: u32) -> DD {
        let mut all = clippers();
        let Some(c) = all.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if dwFlags != 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        c.window = hWnd;
        DD::OK
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            "ddraw",
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }
}
