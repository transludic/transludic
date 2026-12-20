//! IDirectDrawPalette. Wine: dlls/ddraw/palette.c, with the entries kept as
//! dlls/wined3d/palette.c keeps them.

use std::{cell::RefCell, rc::Rc};

use runtime::Context;
use zerocopy::IntoBytes;

use crate::{
    com::{self, com_methods},
    ddraw::{DD, ddraw::release_by_holder, state, types::*},
};

/// DDPCAPS_ flags (Wine include/ddraw.h).
pub const DDPCAPS_4BIT: u32 = 0x0000_0001;
pub const DDPCAPS_8BITENTRIES: u32 = 0x0000_0002;
pub const DDPCAPS_8BIT: u32 = 0x0000_0004;
pub const DDPCAPS_PRIMARYSURFACE: u32 = 0x0000_0010;
pub const DDPCAPS_ALLOW256: u32 = 0x0000_0040;
pub const DDPCAPS_1BIT: u32 = 0x0000_0100;
pub const DDPCAPS_2BIT: u32 = 0x0000_0200;
pub const DDPCAPS_ALPHA: u32 = 0x0000_0400;

pub struct Palette {
    /// The COM pointer.
    pub addr: u32,
    /// COM references (Wine: ddraw_palette.ref).
    pub refs: u32,
    /// The DDPCAPS_ flags it was created with (GetCaps answers them).
    pub flags: u32,
    /// 2, 4, 16 or 256 entries, by the flags' bit depth.
    pub entries: Vec<PALETTEENTRY>,
    /// The DirectDraw interface the palette holds a reference on, released with it (Wine:
    /// ifaceToRelease: IDirectDraw7's for IDirectDraw7::CreatePalette, IDirectDraw4's for
    /// IDirectDraw4's, none for the older interfaces').
    pub holder: Option<u32>,
}

/// Entries of a palette with these flags. Wine: dlls/ddraw/palette.c palette_size: exactly one
/// of DDPCAPS_1BIT, 2BIT, 4BIT and 8BIT, else None (DDERR_INVALIDPARAMS).
pub fn palette_size(flags: u32) -> Option<usize> {
    match flags & (DDPCAPS_1BIT | DDPCAPS_2BIT | DDPCAPS_4BIT | DDPCAPS_8BIT) {
        DDPCAPS_1BIT => Some(2),
        DDPCAPS_2BIT => Some(4),
        DDPCAPS_4BIT => Some(16),
        DDPCAPS_8BIT => Some(256),
        _ => None,
    }
}

impl Palette {
    /// Set `count` entries from `start` out of `src` (PALETTEENTRYs, or one byte each, the red,
    /// with DDPCAPS_8BITENTRIES). Wine: dlls/wined3d/palette.c wined3d_palette_set_entries:
    /// without DDPCAPS_ALLOW256 entry 0 is then black and entry 255 white (only the colors; their
    /// flags stay).
    fn set(&mut self, start: usize, count: usize, src: &[u8]) {
        if self.flags & DDPCAPS_8BITENTRIES != 0 {
            let to = self.entries.iter_mut().skip(start).take(count);
            for (e, &b) in to.zip(src) {
                e.peRed = b;
            }
        } else {
            let to = self.entries.iter_mut().skip(start).take(count);
            for (e, &[r, g, b, f]) in to.zip(src.as_chunks::<4>().0) {
                *e = PALETTEENTRY {
                    peRed: r,
                    peGreen: g,
                    peBlue: b,
                    peFlags: f,
                };
            }
            // wined3d keeps a 256-entry table whatever the palette's size: entry 0 is black and
            // entry 255 white for any size (255 past a smaller palette's end: `white_255`).
            if self.flags & DDPCAPS_ALLOW256 == 0 {
                if let Some(e) = self.entries.first_mut() {
                    (e.peRed, e.peGreen, e.peBlue) = (0, 0, 0);
                }
                if self.entries.len() == 256
                    && let Some(e) = self.entries.last_mut()
                {
                    (e.peRed, e.peGreen, e.peBlue) = (255, 255, 255);
                }
            }
        }
    }

    // provenance: wine-informed dlls/wined3d/palette.c wined3d_palette_set_entries (LGPL-2.1-or-later)
    /// The color index `i` shows: the entry, or past a smaller palette's end wined3d's table
    /// (zeroed: black; entry 255 white without DDPCAPS_ALLOW256, wined3d_palette_set_entries).
    pub fn color(&self, i: usize) -> (u8, u8, u8) {
        match self.entries.get(i) {
            Some(e) => (e.peRed, e.peGreen, e.peBlue),
            None if i == 255 && self.flags & (DDPCAPS_ALLOW256 | DDPCAPS_8BITENTRIES) == 0 => {
                (255, 255, 255)
            }
            None => (0, 0, 0),
        }
    }

    /// The bytes `count` entries from `start` take in a caller's buffer.
    fn entry_bytes(&self, count: usize) -> usize {
        if self.flags & DDPCAPS_8BITENTRIES != 0 {
            count
        } else {
            count.saturating_mul(4)
        }
    }
}

/// IDirectDraw*::CreatePalette. Wine: dlls/ddraw/ddraw.c ddraw7_CreatePalette and
/// palette.c ddraw_palette_init: aggregation is CLASS_E_NOAGGREGATION; without a cooperative
/// level DDERR_NOCOOPERATIVELEVELSET; flags with no single bit depth DDERR_INVALIDPARAMS; the
/// entries are read (all of the palette's) as wined3d_palette_create does. `holder` is the
/// DirectDraw interface the palette keeps a reference on (see Palette::holder).
pub fn create_palette(
    ctx: &mut Context,
    this: u32,
    flags: u32,
    entries: u32,
    out: u32,
    outer: u32,
    holder: Option<u32>,
) -> DD {
    if outer != 0 {
        return DD::CLASS_E_NOAGGREGATION;
    }
    let Some(coop) = state().get_ddraw(this).map(|dd| dd.cooperative_level) else {
        return DD::ERR_INVALIDOBJECT;
    };
    if coop == 0 {
        return DD::ERR_NOCOOPERATIVELEVELSET;
    }
    let Some(size) = palette_size(flags) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let mut palette = Palette {
        addr: 0,
        refs: 1,
        flags,
        entries: vec![
            PALETTEENTRY {
                peRed: 0,
                peGreen: 0,
                peBlue: 0,
                peFlags: 0,
            };
            size
        ],
        holder,
    };
    let len = palette.entry_bytes(size);
    let Some(src) = crate::guest::bytes(&ctx.memory, entries, len)
        .filter(|_| entries >= 0x1000)
        .map(|b| b.to_vec())
    else {
        // (Wine reads the caller's table: a bad one faults there.)
        crate::guest::bad_pointer("IDirectDraw::CreatePalette", entries);
        return DD::ERR_INVALIDPARAMS;
    };
    palette.set(0, size, &src);
    let Some(addr) = new_palette_iface(ctx) else {
        return DD::ERR_GENERIC;
    };
    if let Some(h) = holder {
        crate::ddraw::ddraw::ddraw_addref(h);
    }
    palette.addr = addr;
    state()
        .palette
        .borrow_mut()
        .insert(addr, Rc::new(RefCell::new(palette)));
    if !crate::guest::write_bytes(&mut ctx.memory, out, &addr.to_le_bytes()) {
        crate::guest::bad_pointer("IDirectDraw::CreatePalette", out);
    }
    DD::OK
}

fn new_palette_iface(ctx: &mut Context) -> Option<u32> {
    let vtable = unsafe { &mut *std::ptr::addr_of_mut!(IDirectDrawPalette::VTABLE) };
    com::try_new_object(ctx, "ddraw", vtable, IDirectDrawPalette::EXPORTS).ok()
}

/// The live palette at `addr`.
pub fn palette_of(addr: u32) -> Option<Rc<RefCell<Palette>>> {
    state().palette.borrow().get(&addr).cloned()
}

/// A reference on the palette (SetPalette's, IDirectDrawPalette::AddRef's).
pub fn palette_addref(palette: &Rc<RefCell<Palette>>) -> u32 {
    let mut p = palette.borrow_mut();
    p.refs = p.refs.saturating_add(1);
    p.refs
}

/// Drop a reference on the palette; at 0 it is freed and releases its DirectDraw interface.
/// Wine: dlls/ddraw/palette.c ddraw_palette_Release.
pub fn palette_unref(palette: &Rc<RefCell<Palette>>) -> u32 {
    let (left, addr, holder) = {
        let mut p = palette.borrow_mut();
        p.refs = p.refs.saturating_sub(1);
        (p.refs, p.addr, p.holder)
    };
    if left == 0 {
        // Wine: ddraw_palette_Release: a freed DDPCAPS_PRIMARYSURFACE palette is taken off the
        // primary (ddraw->primary->palette = NULL), so its GetPalette is DDERR_NOPALETTEATTACHED.
        if palette.borrow().flags & DDPCAPS_PRIMARYSURFACE != 0 {
            // (try_borrow: a surface being torn down holds its own borrow and drops the palette
            // itself.)
            if let Ok(surfaces) = crate::ddraw::state().surf.try_borrow() {
                for s in surfaces.values() {
                    if let Ok(mut s) = s.try_borrow_mut() {
                        if s.palette.as_ref().is_some_and(|p| Rc::ptr_eq(p, palette)) {
                            s.palette = None;
                        }
                    }
                }
            }
        }
        state().palette.borrow_mut().remove(&addr);
        if let Some(h) = holder {
            release_by_holder(h);
        }
    }
    left
}

pub mod IDirectDrawPalette {
    use super::*;

    com_methods!(
        "IDirectDrawPalette",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetCaps",
            "GetEntries",
            "Initialize",
            "SetEntries",
        ]
    );

    /// Wine: dlls/ddraw/palette.c ddraw_palette_QueryInterface: IUnknown and
    /// IDirectDrawPalette are the palette itself, with a reference added; else E_NOINTERFACE
    /// with *obj cleared.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> DD {
        let name = crate::guest::bytes(&ctx.memory, riid, 16)
            .filter(|_| riid != 0)
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
            .and_then(|g| crate::faked::guid_name(&g));
        let (hr, obj) = match (name, palette_of(this)) {
            (Some("IID_IUnknown" | "IID_IDirectDrawPalette"), Some(p)) => {
                palette_addref(&p);
                (DD::OK, this)
            }
            (Some("IID_IUnknown" | "IID_IDirectDrawPalette"), None) => (DD::ERR_INVALIDOBJECT, 0),
            _ => {
                crate::faked::qi_refused(&ctx.memory, "ddraw", "IDirectDrawPalette", riid);
                (DD::E_NOINTERFACE, 0)
            }
        };
        if !crate::guest::write_bytes(&mut ctx.memory, ppvObject, &obj.to_le_bytes()) {
            crate::guest::bad_pointer("IDirectDrawPalette::QueryInterface", ppvObject);
        }
        hr
    }

    /// Wine: dlls/ddraw/palette.c ddraw_palette_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        palette_of(this).map_or(0, |p| palette_addref(&p))
    }

    /// Wine: dlls/ddraw/palette.c ddraw_palette_Release. (Surfaces it is set on hold their own
    /// references: it outlives the program's last one while it is set.)
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let left = palette_of(this).map_or(0, |p| palette_unref(&p));
        crate::ddraw::ddraw::send_pending_display_change(ctx);
        left
    }

    /// Wine: dlls/ddraw/palette.c ddraw_palette_GetCaps: the flags it was created with.
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpdwCaps: u32) -> DD {
        let Some(p) = palette_of(this) else {
            return DD::ERR_INVALIDOBJECT;
        };
        let flags = p.borrow().flags;
        if !crate::guest::write_bytes(&mut ctx.memory, lpdwCaps, &flags.to_le_bytes()) {
            crate::guest::bad_pointer("IDirectDrawPalette::GetCaps", lpdwCaps);
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    /// Wine: dlls/ddraw/palette.c ddraw_palette_GetEntries and wined3d_palette_get_entries:
    /// NULL entries are DDERR_INVALIDPARAMS; any flags, or a range past the palette's entries,
    /// is wined3d's WINED3DERR_INVALIDCALL, which ddraw passes on as it is; 8-bit-entry palettes
    /// give one byte each, the red.
    #[win32_derive::dllexport]
    pub fn GetEntries(
        ctx: &mut Context,
        this: u32,
        dwFlags: u32,
        dwBase: u32,
        dwNumEntries: u32,
        lpEntries: u32,
    ) -> DD {
        if lpEntries == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let Some(p) = palette_of(this) else {
            return DD::ERR_INVALIDOBJECT;
        };
        let p = p.borrow();
        let (start, count) = (dwBase as usize, dwNumEntries as usize);
        if dwFlags != 0
            || start
                .checked_add(count)
                .is_none_or(|end| end > p.entries.len())
        {
            return DD::D3DERR_INVALIDCALL;
        }
        let bytes: Vec<u8> = if p.flags & DDPCAPS_8BITENTRIES != 0 {
            p.entries
                .iter()
                .skip(start)
                .take(count)
                .map(|e| e.peRed)
                .collect()
        } else {
            p.entries
                .get(start..start.saturating_add(count))
                .unwrap_or_default()
                .as_bytes()
                .to_vec()
        };
        if !crate::guest::write_bytes(&mut ctx.memory, lpEntries, &bytes) {
            crate::guest::bad_pointer("IDirectDrawPalette::GetEntries", lpEntries);
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    /// Wine: dlls/ddraw/palette.c ddraw_palette_Initialize: DDERR_ALREADYINITIALIZED (every
    /// palette is made initialized).
    #[win32_derive::dllexport]
    pub fn Initialize(
        _ctx: &mut Context,
        _this: u32,
        _lpDD: u32,
        _dwFlags: u32,
        _lpDDColorTable: u32,
    ) -> DD {
        DD::ERR_ALREADYINITIALIZED
    }

    /// Wine: dlls/ddraw/palette.c ddraw_palette_SetEntries and wined3d_palette_set_entries:
    /// NULL entries are DDERR_INVALIDPARAMS. wined3d checks neither the flags nor the range (it
    /// writes past its table); here only the entries that land in the palette are taken, DD_OK.
    /// A surface showing the palette is shown again with the new colors.
    #[win32_derive::dllexport]
    pub fn SetEntries(
        ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        dwStartingEntry: u32,
        dwCount: u32,
        lpEntries: u32,
    ) -> DD {
        if lpEntries == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let Some(palette) = palette_of(this) else {
            log::warn!(
                "IDirectDrawPalette::SetEntries({this:#x}): not a live palette: DDERR_INVALIDOBJECT"
            );
            return DD::ERR_INVALIDOBJECT;
        };
        let size = palette.borrow().entries.len();
        let start = (dwStartingEntry as usize).min(size);
        let count = (dwCount as usize).min(size.saturating_sub(start));
        let len = palette.borrow().entry_bytes(count);
        let Some(src) = crate::guest::bytes(&ctx.memory, lpEntries, len)
            .filter(|_| lpEntries >= 0x1000)
            .map(|b| b.to_vec())
        else {
            crate::guest::bad_pointer("IDirectDrawPalette::SetEntries", lpEntries);
            return DD::ERR_INVALIDPARAMS;
        };
        palette.borrow_mut().set(start, count, &src);
        // The screen shows the new colors (palette fades change nothing else).
        // Each surface once: the table has it under each of its interfaces (issue 0927).
        let surfaces: Vec<_> = state()
            .surf
            .borrow()
            .iter()
            .filter(|(a, s)| **a == s.borrow().addr)
            .map(|(_, s)| s.clone())
            .collect();
        for surface in surfaces {
            let mut surface = surface.borrow_mut();
            if surface
                .palette
                .as_ref()
                .is_some_and(|p| Rc::ptr_eq(p, &palette))
            {
                surface.present(&mut ctx.memory);
            }
        }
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
