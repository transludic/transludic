// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::{cell::RefCell, rc::Rc};

use runtime::Context;
use zerocopy::{FromBytes, IntoBytes};

use crate::{
    com::{self, com_methods},
    ddraw::{DD, GUID, Palette, pixel_format, state, types::*},
    kernel32, stub,
    user32::HWND,
};

pub mod IDirectDraw {
    use super::*;

    com_methods!(
        "IDirectDraw",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Compact",
            "CreateClipper",
            "CreatePalette",
            "CreateSurface",
            "DuplicateSurface",
            "EnumDisplayModes",
            "EnumSurfaces",
            "FlipToGDISurface",
            "GetCaps",
            "GetDisplayMode",
            "GetFourCCCodes",
            "GetGDISurface",
            "GetMonitorFrequency",
            "GetScanLine",
            "GetVerticalBlankStatus",
            "Initialize",
            "RestoreDisplayMode",
            "SetCooperativeLevel",
            "SetDisplayMode",
            "WaitForVerticalBlank",
        ]
    );

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, _this: u32, riid: u32, _ppvObject: u32) -> DD {
        let iid = crate::Ptr::<GUID>::new(riid).read(&ctx.memory);
        log::warn!("IDirectDraw::QueryInterface({iid:?}): not supported");
        crate::faked::qi_refused(&ctx.memory, "ddraw", "IDirectDraw", riid);
        DD::E_NOINTERFACE
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, _this: u32) -> u32 {
        // We don't reference count; the single DirectDraw object lives as long
        // as the process.
        1
    }

    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, _this: u32) -> u32 {
        0
    }

    #[win32_derive::dllexport]
    pub fn Compact(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn CreateClipper(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn CreatePalette(
        ctx: &mut Context,
        _this: u32,
        flags: DDPCAPS,
        lpEntries: u32,
        lplpPal: u32,
        pUnkOuter: u32,
    ) -> DD {
        assert_eq!(pUnkOuter, 0);
        assert!(flags.contains(DDPCAPS::_8BIT));

        // Wine: dlls/ddraw/palette.c ddraw_palette_init -> wined3d_palette_create copies the
        // 256 entries (a bad pointer faults: guest::bad_pointer, DDERR_INVALIDPARAMS). Read
        // before the palette object exists, so a failed call makes none.
        let Some(entries) = crate::guest::bytes(&ctx.memory, lpEntries, 256 * 4)
            .filter(|_| lpEntries >= 0x1000)
            .and_then(|b| <[PALETTEENTRY]>::ref_from_bytes_with_elems(b, 256).ok())
            .map(|e| e.to_vec())
        else {
            crate::guest::bad_pointer("IDirectDraw::CreatePalette", lpEntries);
            return DD::ERR_INVALIDPARAMS;
        };
        let ptr = IDirectDrawPalette::new(ctx);
        state()
            .palette
            .borrow_mut()
            .insert(ptr, Rc::new(RefCell::new(Palette { entries })));
        ctx.memory.write::<u32>(lplpPal, ptr);

        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn CreateSurface(
        ctx: &mut Context,
        this: u32,
        desc: u32,
        lplpDDSurface: u32,
        _pUnkOuter: u32,
    ) -> DD {
        // Wine: dlls/ddraw/ddraw.c ddraw1_CreateSurface: a NULL descriptor is
        // DDERR_INVALIDPARAMS (a bad one faults: guest::bad_pointer, DDERR_INVALIDPARAMS too).
        let Some(desc) = crate::Ptr::<DDSURFACEDESC>::new(desc).read(&ctx.memory) else {
            if desc != 0 {
                crate::guest::bad_pointer("IDirectDraw::CreateSurface", desc);
            }
            return DD::ERR_INVALIDPARAMS;
        };
        let mut ddraw = state().get_ddraw(this);
        let desc2 = DDSURFACEDESC2::from_desc(&desc);
        let surface = ddraw.create_surface(&desc2, &mut || IDirectDrawSurface::new(ctx));
        ctx.memory.write(lplpDDSurface, surface.borrow().addr);

        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn DuplicateSurface(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EnumDisplayModes(
        ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        lpSurfaceDesc: u32,
        lpContext: u32,
        lpEnumCallback: u32,
    ) -> DD {
        if lpSurfaceDesc != 0 {
            todo!("EnumDisplayModes with a filter desc");
        }

        // Report the standard display modes; games match these against their
        // internal mode tables by width/height/bit count.
        const RESOLUTIONS: &[(u32, u32)] = &[(640, 480), (800, 600), (1024, 768)];
        // Only depths the surface code can actually convert to rgba.
        const BIT_DEPTHS: &[u32] = &[8, 16, 32];

        for &(width, height) in RESOLUTIONS {
            for &bpp in BIT_DEPTHS {
                let mut desc = DDSURFACEDESC::default();
                desc.dwSize = std::mem::size_of::<DDSURFACEDESC>() as u32;
                desc.dwFlags = DDSD::WIDTH | DDSD::HEIGHT | DDSD::PIXELFORMAT | DDSD::PITCH;
                desc.dwWidth = width;
                desc.dwHeight = height;
                desc.lPitch_dwLinearSize = width * bpp.div_ceil(8);

                // DDPF_RGB = 0x40, DDPF_PALETTEINDEXED8 = 0x20.
                let (flags, r, g, b) = match bpp {
                    8 => (0x40 | 0x20, 0, 0, 0),
                    16 => (0x40, 0xF800, 0x07E0, 0x001F), // 5-6-5
                    _ => (0x40, 0xFF0000, 0x00FF00, 0x0000FF), // 24/32
                };
                desc.ddpfPixelFormat = DDPIXELFORMAT {
                    dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
                    dwFlags: flags,
                    dwFourCC: 0,
                    dwRGBBitCount: bpp,
                    dwRBitMask: r,
                    dwGBitMask: g,
                    dwBBitMask: b,
                    dwRGBAlphaBitMask: 0,
                };

                let desc_addr = kernel32::lock()
                    .process_heap
                    .alloc(&mut ctx.memory, desc.dwSize);
                ctx.memory.write(desc_addr, desc);
                let callback = ctx.indirect32(lpEnumCallback);
                let ret = ctx.call_guest(callback, &[desc_addr, lpContext]);
                kernel32::lock()
                    .process_heap
                    .free(&mut ctx.memory, desc_addr);

                // DDENUMRET_CANCEL (0) means stop enumerating.
                if ret == 0 {
                    return DD::OK;
                }
            }
        }

        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn EnumSurfaces(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn FlipToGDISurface(_ctx: &mut Context, _this: u32) -> DD {
        DD::OK // the window always shows the primary surface
    }

    /// Driver and emulation capabilities (DDCAPS, sized by its dwSize): blits, color fills and
    /// 8 MB of video memory (surfaces actually live in guest memory).
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, _this: u32, lpDDDriverCaps: u32, lpDDHELCaps: u32) -> DD {
        const DDCAPS_BLT: u32 = 0x40;
        const DDCAPS_PALETTE: u32 = 0x8000;
        const DDCAPS_BLTCOLORFILL: u32 = 0x0400_0000;
        for caps in [lpDDDriverCaps, lpDDHELCaps] {
            if caps == 0 {
                continue;
            }
            let size = ctx.memory.read::<u32>(caps).clamp(68, 0x200);
            ctx.memory[caps + 4..][..size as usize - 4].fill(0);
            ctx.memory
                .write::<u32>(caps + 4, DDCAPS_BLT | DDCAPS_PALETTE | DDCAPS_BLTCOLORFILL);
            ctx.memory.write::<u32>(caps + 60, 8 << 20); // dwVidMemTotal
            ctx.memory.write::<u32>(caps + 64, 8 << 20); // dwVidMemFree
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetDisplayMode(ctx: &mut Context, this: u32, lpDDSurfaceDesc: u32) -> DD {
        let ddraw = state().get_ddraw(this);
        // Before SetCooperativeLevel / SetDisplayMode: the host window's (or the desktop's)
        // size at 32 bpp (DirectDraw::display_mode).
        let (width, height, bytes_per_pixel) = ddraw.display_mode();
        let desc = DDSURFACEDESC {
            dwSize: std::mem::size_of::<DDSURFACEDESC>() as u32,
            dwFlags: DDSD::WIDTH | DDSD::HEIGHT | DDSD::PITCH | DDSD::PIXELFORMAT,
            dwWidth: width,
            dwHeight: height,
            lPitch_dwLinearSize: width * bytes_per_pixel,
            ddpfPixelFormat: pixel_format(bytes_per_pixel * 8),
            ..DDSURFACEDESC::default()
        };
        // Wine: dlls/ddraw/ddraw.c ddraw1_GetDisplayMode (ddraw7_GetDisplayMode): NULL is DDERR_INVALIDPARAMS; it
        // stores the description (a bad pointer faults: guest::bad_pointer).
        if lpDDSurfaceDesc == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        if !crate::guest::write_bytes(&mut ctx.memory, lpDDSurfaceDesc, desc.as_bytes()) {
            crate::guest::bad_pointer("IDirectDraw::GetDisplayMode", lpDDSurfaceDesc);
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetFourCCCodes(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetGDISurface(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetMonitorFrequency(ctx: &mut Context, _this: u32, lpdwFrequency: u32) -> DD {
        ctx.memory.write::<u32>(lpdwFrequency, 60);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetScanLine(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetVerticalBlankStatus(ctx: &mut Context, _this: u32, lpbIsInVB: u32) -> DD {
        ctx.memory.write::<u32>(lpbIsInVB, 1);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Initialize(
        _ctx: &mut Context,
        _this: u32,
        _lpDD: u32,
        _dwFlags: u32,
        _lpDDColorTable: u32,
    ) -> DD {
        // Nothing to do: the object is fully constructed when it's created.
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn RestoreDisplayMode(_ctx: &mut Context, _this: u32) -> DD {
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetCooperativeLevel(_ctx: &mut Context, this: u32, hwnd: HWND, flags: u32) -> DD {
        state().get_ddraw(this).set_cooperative_level(hwnd, flags);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetDisplayMode(ctx: &mut Context, this: u32, width: u32, height: u32, bpp: u32) -> DD {
        let mut ddraw = state().get_ddraw(this);
        // Wine: dlls/ddraw/ddraw.c ddraw7_SetDisplayMode sets the output's mode whether or not
        // SetCooperativeLevel gave the object a window: without one there is nothing to resize.
        if let Some(window) = ddraw.window.as_ref() {
            window.borrow_mut().resize(ctx, width, height);
        }
        assert!(bpp % 8 == 0);
        ddraw.bytes_per_pixel = bpp / 8;
        stub!(DD::OK)
    }

    #[win32_derive::dllexport]
    pub fn WaitForVerticalBlank(_ctx: &mut Context, _this: u32, _dwFlags: u32, _hEvent: u32) -> DD {
        DD::OK // pretend the vblank already happened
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

/// A method called with a `this` that isn't a live surface: the guest called through a
/// released object (Windows and Wine would use freed memory): DDERR_INVALIDOBJECT, not a panic.
fn unknown_surface(method: &str, this: u32) -> DD {
    log::warn!("IDirectDrawSurface::{method}({this:#x}): not a live surface: DDERR_INVALIDOBJECT");
    DD::ERR_INVALIDOBJECT
}

pub mod IDirectDrawSurface {
    use super::*;

    com_methods!(
        "IDirectDrawSurface",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "AddAttachedSurface",
            "AddOverlayDirtyRect",
            "Blt",
            "BltBatch",
            "BltFast",
            "DeleteAttachedSurface",
            "EnumAttachedSurfaces",
            "EnumOverlayZOrders",
            "Flip",
            "GetAttachedSurface",
            "GetBltStatus",
            "GetCaps",
            "GetClipper",
            "GetColorKey",
            "GetDC",
            "GetFlipStatus",
            "GetOverlayPosition",
            "GetPalette",
            "GetPixelFormat",
            "GetSurfaceDesc",
            "Initialize",
            "IsLost",
            "Lock",
            "ReleaseDC",
            "Restore",
            "SetClipper",
            "SetColorKey",
            "SetOverlayPosition",
            "SetPalette",
            "Unlock",
            "UpdateOverlay",
            "UpdateOverlayDisplay",
            "UpdateOverlayZOrder",
        ]
    );

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, _this: u32, riid: u32, _ppvObject: u32) -> DD {
        let iid = crate::Ptr::<GUID>::new(riid).read(&ctx.memory);
        log::warn!("IDirectDrawSurface::QueryInterface({iid:?}): not supported");
        crate::faked::qi_refused(&ctx.memory, "ddraw", "IDirectDrawSurface", riid);
        DD::E_NOINTERFACE
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        match state().surf.borrow_mut().get(&this) {
            Some(surface) => {
                let mut surface = surface.borrow_mut();
                surface.refs += 1;
                surface.refs
            }
            None => 0,
        }
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::release_surface(&mut ctx.memory, this)
    }

    #[win32_derive::dllexport]
    pub fn AddAttachedSurface(ctx: &mut Context, this: u32, lpDDSAttachedSurface: u32) -> DD {
        crate::ddraw::add_attached_surface(&mut ctx.memory, this, lpDDSAttachedSurface)
    }

    #[win32_derive::dllexport]
    pub fn AddOverlayDirtyRect(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn Blt(
        ctx: &mut Context,
        this: u32,
        lpDstRect: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: u32,
        dwFlags: u32,
        lpDDBLTFX: u32,
    ) -> DD {
        crate::ddraw::ddraw::blt(
            ctx,
            this,
            lpDstRect,
            lpDDSrcSurface,
            lpSrcRect,
            dwFlags,
            lpDDBLTFX,
        )
    }

    #[win32_derive::dllexport]
    pub fn BltBatch(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn BltFast(
        ctx: &mut Context,
        this: u32,
        dwX: u32,
        dwY: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: u32,
        dwTrans: u32,
    ) -> DD {
        crate::ddraw::ddraw::blt_fast(ctx, this, dwX, dwY, lpDDSrcSurface, lpSrcRect, dwTrans)
    }

    #[win32_derive::dllexport]
    pub fn DeleteAttachedSurface(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EnumAttachedSurfaces(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EnumOverlayZOrders(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_Flip
    #[win32_derive::dllexport]
    pub fn Flip(
        ctx: &mut Context,
        this: u32,
        _lpDDSurfaceTargetOverride: u32,
        _dwFlags: u32,
    ) -> DD {
        {
            let surfaces = state().surf.borrow_mut();
            // (An unknown `this`: see unknown_surface.)
            let Some(surface) = surfaces.get(&this) else {
                return unknown_surface("Flip", this);
            };
            surface.borrow_mut().flip(&mut ctx.memory);
        }
        // A frame flip is the one thing a game does every frame no matter what
        // it's doing, so it's where we keep the audio mixer fed.
        crate::dsound::pump(ctx);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetAttachedSurface(
        ctx: &mut Context,
        this: u32,
        _lpDDSCaps: u32,
        lplpDDAttachedSurface: u32,
    ) -> DD {
        // The caller gets a reference of its own, which it releases (real DirectDraw AddRefs
        // here); the chain keeps the one the back buffer was created with.
        // Nothing attached: DDERR_NOTFOUND with a NULL surface, as Wine's ddraw does.
        let attached = crate::ddraw::get_attached_surface(this);
        ctx.memory
            .write::<u32>(lplpDDAttachedSurface, attached.unwrap_or(0));
        match attached {
            Some(_) => DD::OK,
            None => DD::ERR_NOTFOUND,
        }
    }

    #[win32_derive::dllexport]
    pub fn GetBltStatus(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        DD::OK // blits complete immediately
    }

    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, _this: u32, lpDDSCaps: u32) -> DD {
        let caps = DDSCAPS::BACKBUFFER | DDSCAPS::COMPLEX | DDSCAPS::FLIP | DDSCAPS::VIDEOMEMORY;
        ctx.memory.write::<u32>(lpDDSCaps, caps.bits());
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetClipper(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::ddraw::get_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    #[win32_derive::dllexport]
    pub fn SetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::ddraw::set_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetDC (ddraw_surface7_GetDC)
    #[win32_derive::dllexport]
    pub fn GetDC(ctx: &mut Context, this: u32, lphDC: u32) -> DD {
        crate::ddraw::ddraw::get_dc(ctx, this, lphDC)
    }

    #[win32_derive::dllexport]
    pub fn GetFlipStatus(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        DD::OK // flips complete immediately
    }

    #[win32_derive::dllexport]
    pub fn GetOverlayPosition(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetPalette(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetPixelFormat
    #[win32_derive::dllexport]
    pub fn GetPixelFormat(ctx: &mut Context, this: u32, lpDDPixelFormat: u32) -> DD {
        let Some(bpp) = state()
            .surf
            .borrow()
            .get(&this)
            .map(|s| s.borrow().bytes_per_pixel.saturating_mul(8))
        else {
            return unknown_surface("GetPixelFormat", this);
        };
        ctx.memory.write(lpDDPixelFormat, pixel_format(bpp));
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetSurfaceDesc(ctx: &mut Context, this: u32, lpDDSurfaceDesc: u32) -> DD {
        let desc = {
            let surfaces = state().surf.borrow_mut();
            let Some(surface) = surfaces.get(&this) else {
                return unknown_surface("GetSurfaceDesc", this);
            };
            let surface = surface.borrow();
            let pixel_format = pixel_format(surface.bytes_per_pixel * 8);
            DDSURFACEDESC {
                dwSize: std::mem::size_of::<DDSURFACEDESC>() as u32,
                dwFlags: DDSD::WIDTH | DDSD::HEIGHT | DDSD::PITCH | DDSD::PIXELFORMAT,
                dwWidth: surface.width,
                dwHeight: surface.height,
                lPitch_dwLinearSize: surface.width * surface.bytes_per_pixel,
                ddpfPixelFormat: pixel_format,
                ..DDSURFACEDESC::default()
            }
        };
        // Wine: dlls/ddraw/surface.c ddraw_surface1_GetSurfaceDesc: NULL is DDERR_INVALIDPARAMS; it
        // stores the description (a bad pointer faults: guest::bad_pointer).
        if lpDDSurfaceDesc == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        if !crate::guest::write_bytes(&mut ctx.memory, lpDDSurfaceDesc, desc.as_bytes()) {
            crate::guest::bad_pointer("IDirectDrawSurface::GetSurfaceDesc", lpDDSurfaceDesc);
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Initialize(
        _ctx: &mut Context,
        _this: u32,
        _lpDD: u32,
        _dwFlags: u32,
        _lpDDColorTable: u32,
    ) -> DD {
        // Nothing to do: the object is fully constructed when it's created.
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn IsLost(_ctx: &mut Context, _this: u32) -> DD {
        DD::OK // our surfaces are never lost
    }

    #[win32_derive::dllexport]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        rect: u32,
        lpDesc: u32,
        _flags: u32,
        _unused: u32,
    ) -> DD {
        // Wine: dlls/ddraw/surface.c surface_lock: a NULL desc is DDERR_INVALIDPARAMS; it
        // stores the description (a bad pointer faults: guest::bad_pointer). Checked before
        // the surface is locked.
        if lpDesc == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        if lpDesc < 0x1000
            || crate::guest::bytes(&ctx.memory, lpDesc, std::mem::size_of::<DDSURFACEDESC>())
                .is_none()
        {
            crate::guest::bad_pointer("IDirectDrawSurface::Lock", lpDesc);
            return DD::ERR_INVALIDPARAMS;
        }
        let surfaces = state().surf.borrow_mut();
        let Some(surface) = surfaces.get(&this) else {
            return unknown_surface("Lock", this);
        };
        let mut surface = surface.borrow_mut();

        // With a rect, the pointer is to its top left pixel.
        let pitch = surface.width * surface.bytes_per_pixel;
        let offset = match crate::ddraw::ddraw::read_rect(ctx, rect) {
            Some(r) => r.top as u32 * pitch + r.left as u32 * surface.bytes_per_pixel,
            None => 0,
        };
        let pixels = surface.lock(&mut ctx.memory) + offset;
        let desc = DDSURFACEDESC {
            dwSize: std::mem::size_of::<DDSURFACEDESC>() as u32,
            dwFlags: DDSD::WIDTH | DDSD::HEIGHT | DDSD::PITCH | DDSD::PIXELFORMAT | DDSD::LPSURFACE,
            dwWidth: surface.width,
            dwHeight: surface.height,
            lPitch_dwLinearSize: pitch,
            lpSurface: pixels,
            ddpfPixelFormat: pixel_format(surface.bytes_per_pixel * 8),
            ..DDSURFACEDESC::default()
        };
        crate::guest::write_bytes(&mut ctx.memory, lpDesc, desc.as_bytes()); // (checked above)
        DD::OK
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_ReleaseDC (ddraw_surface7_ReleaseDC)
    #[win32_derive::dllexport]
    pub fn ReleaseDC(ctx: &mut Context, this: u32, hDC: u32) -> DD {
        crate::ddraw::ddraw::release_dc(ctx, this, crate::gdi32::HDC::from_raw(hDC))
    }

    #[win32_derive::dllexport]
    pub fn Restore(_ctx: &mut Context, _this: u32) -> DD {
        DD::OK // our surfaces are never lost
    }

    #[win32_derive::dllexport]
    pub fn SetClipper(_ctx: &mut Context, _this: u32, _lpDDClipper: u32) -> DD {
        DD::OK // blits are clipped to the surface regardless
    }

    #[win32_derive::dllexport]
    pub fn SetOverlayPosition(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    // Wine: dlls/ddraw/surface.c ddraw_surface_set_palette: a NULL palette detaches the
    // surface's; an object that isn't a palette (unsafe_impl_from_IDirectDrawPalette) is
    // DDERR_INVALIDOBJECT here rather than a use of a wrong object.
    pub fn SetPalette(_ctx: &mut Context, this: u32, lpPalette: u32) -> DD {
        let state = state();
        let surfaces = state.surf.borrow_mut();
        let Some(surface) = surfaces.get(&this) else {
            return unknown_surface("SetPalette", this);
        };
        let palette = if lpPalette == 0 {
            None
        } else {
            let palettes = state.palette.borrow_mut();
            let Some(palette) = palettes.get(&lpPalette) else {
                log::warn!(
                    "IDirectDrawSurface::SetPalette({this:#x}, {lpPalette:#x}): not a palette"
                );
                return DD::ERR_INVALIDOBJECT;
            };
            Some(palette.clone())
        };
        surface.borrow_mut().palette = palette;
        DD::OK
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_Unlock
    #[win32_derive::dllexport]
    pub fn Unlock(ctx: &mut Context, this: u32, _lpRect: u32) -> DD {
        let surfaces = state().surf.borrow_mut();
        let Some(surface) = surfaces.get(&this) else {
            return unknown_surface("Unlock", this);
        };
        let mut surface = surface.borrow_mut();
        // unlock presents window-backed surfaces itself.
        surface.unlock(&mut ctx.memory);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn UpdateOverlay(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn UpdateOverlayDisplay(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn UpdateOverlayZOrder(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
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

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, _this: u32, riid: u32, _ppvObject: u32) -> DD {
        let iid = crate::Ptr::<GUID>::new(riid).read(&ctx.memory);
        log::warn!("IDirectDrawPalette::QueryInterface({iid:?}): not supported");
        crate::faked::qi_refused(&ctx.memory, "ddraw", "IDirectDrawPalette", riid);
        DD::E_NOINTERFACE
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, _this: u32) -> u32 {
        1
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        // Surfaces hold their own reference to the palette, so dropping it from
        // the table doesn't disturb anything still displaying it.
        state().palette.borrow_mut().remove(&this);
        kernel32::lock().process_heap.free(&mut ctx.memory, this);
        0
    }

    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, _this: u32, lpdwCaps: u32) -> DD {
        // We only ever create 8-bit palettes with all 256 entries settable.
        let caps = DDPCAPS::_8BIT | DDPCAPS::ALLOW256;
        ctx.memory.write::<u32>(lpdwCaps, caps.bits());
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetEntries(
        ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        dwBase: u32,
        dwNumEntries: u32,
        lpEntries: u32,
    ) -> DD {
        let palettes = state().palette.borrow();
        let Some(palette) = palettes.get(&this) else {
            return DD::ERR_GENERIC;
        };
        let palette = palette.borrow();
        for i in 0..dwNumEntries {
            let Some(entry) = palette.entries.get((dwBase + i) as usize) else {
                break;
            };
            ctx.memory.write(lpEntries + i * 4, entry.clone());
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Initialize(
        _ctx: &mut Context,
        _this: u32,
        _lpDD: u32,
        _dwFlags: u32,
        _lpDDColorTable: u32,
    ) -> DD {
        // Nothing to do: the object is fully constructed when it's created.
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetEntries(
        ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        dwStartingEntry: u32,
        dwCount: u32,
        lpEntries: u32,
    ) -> DD {
        // Wine: dlls/ddraw/palette.c ddraw_palette_SetEntries: NULL entries are
        // DDERR_INVALIDPARAMS; wined3d_palette_set_entries reads count of them from start (a bad
        // pointer faults: guest::bad_pointer; past the 256 Wine overruns its table, we take
        // only the entries that land in it).
        if lpEntries == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let Some(palette) = state().palette.borrow().get(&this).cloned() else {
            log::warn!(
                "IDirectDrawPalette::SetEntries({this:#x}): not a live palette: DDERR_INVALIDOBJECT"
            );
            return DD::ERR_INVALIDOBJECT;
        };
        let len = palette.borrow().entries.len();
        let count = (dwCount as usize).min(len.saturating_sub(dwStartingEntry as usize));
        let Some(new_entries) =
            crate::guest::bytes(&ctx.memory, lpEntries, count.saturating_mul(4))
                .filter(|_| lpEntries >= 0x1000)
                .and_then(|b| <[PALETTEENTRY]>::ref_from_bytes_with_elems(b, count).ok())
                .map(|e| e.to_vec())
        else {
            crate::guest::bad_pointer("IDirectDrawPalette::SetEntries", lpEntries);
            return DD::ERR_INVALIDPARAMS;
        };
        for (i, entry) in new_entries.into_iter().enumerate() {
            let index = dwStartingEntry as usize + i;
            if index < palette.borrow().entries.len() {
                palette.borrow_mut().entries[index] = entry;
            }
        }
        // The screen shows the new colors (palette fades change nothing else).
        for surface in state().surf.borrow().values() {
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
