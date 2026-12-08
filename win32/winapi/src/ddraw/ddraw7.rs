use runtime::*;
use zerocopy::FromBytes;

use crate::{
    Ptr, RECT,
    com::{self, com_methods},
    ddraw::{GUID, state, types::*},
    gdi32,
    gdi32::HDC,
    stub,
    user32::HWND,
};

pub const IID_IDirectDraw7: GUID = GUID((
    0x15e65ec0,
    0x3b9c,
    0x11d2,
    [0xb9, 0x2f, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b],
));

pub mod IDirectDraw7 {
    use super::*;

    com_methods!(
        "IDirectDraw7",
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
            "GetAvailableVidMem",
            "GetSurfaceFromDC",
            "RestoreAllSurfaces",
            "TestCooperativeLevel",
            "GetDeviceIdentifier",
            "StartModeTest",
            "EvaluateMode",
        ]
    );

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, _this: u32, _riid: u32, _ppv: u32) -> DD {
        let iid = crate::Ptr::<GUID>::new(_riid).read(&ctx.memory);
        log::warn!("IDirectDraw7::QueryInterface({iid:?}): not supported");
        crate::faked::qi_refused(&ctx.memory, "ddraw", "IDirectDraw7", _riid);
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
    pub fn CreateClipper(
        _ctx: &mut Context,
        _this: u32,
        _flags: u32,
        _lplpClipper: u32,
        _pUnkOuter: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn CreatePalette(
        _ctx: &mut Context,
        _this: u32,
        _flags: u32,
        _lpColorTable: u32,
        _lplpPalette: u32,
        _pUnkOuter: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn CreateSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSurfaceDesc2: u32,
        lplpDDSurface: u32,
        _pUnkOuter: u32,
    ) -> DD {
        // Wine: dlls/ddraw/ddraw.c ddraw7_CreateSurface: a NULL descriptor is
        // DDERR_INVALIDPARAMS (a bad one faults: guest::bad_pointer, DDERR_INVALIDPARAMS too).
        let Some(desc) = crate::Ptr::<DDSURFACEDESC2>::new(lpDDSurfaceDesc2).read(&ctx.memory)
        else {
            if lpDDSurfaceDesc2 != 0 {
                crate::guest::bad_pointer("IDirectDraw7::CreateSurface", lpDDSurfaceDesc2);
            }
            return DD::ERR_INVALIDPARAMS;
        };
        let mut ddraw = state().get_ddraw(this);

        let surface = ddraw.create_surface(&desc, &mut || IDirectDrawSurface7::new(ctx));
        ctx.memory.write(lplpDDSurface, surface.borrow().addr);

        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn DuplicateSurface(
        _ctx: &mut Context,
        _this: u32,
        _lpDDSurface: u32,
        _lplpDupDDSurface: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EnumDisplayModes(
        _ctx: &mut Context,
        _this: u32,
        _flags: u32,
        _lpSurfaceDesc2: u32,
        _lpContext: u32,
        _lpEnumCallback: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EnumSurfaces(
        _ctx: &mut Context,
        _this: u32,
        _flags: u32,
        _lpSurfaceDesc2: u32,
        _lpContext: u32,
        _lpEnumCallback: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn FlipToGDISurface(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, _this: u32, _lpDDDriverCaps: u32, _lpDDEmulCaps: u32) -> DD {
        // Driver and emulation capabilities (DDCAPS, sized by its dwSize): blits, color fills
        // and 8 MB of video memory (surfaces actually live in guest memory).
        const DDCAPS_BLT: u32 = 0x40;
        const DDCAPS_PALETTE: u32 = 0x8000;
        const DDCAPS_BLTCOLORFILL: u32 = 0x0400_0000;
        for caps in [_lpDDDriverCaps, _lpDDEmulCaps] {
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
    pub fn GetDisplayMode(ctx: &mut Context, _this: u32, _lpDDSurfaceDesc2: u32) -> DD {
        let ddraw = state().get_ddraw(_this);
        // Before SetCooperativeLevel / SetDisplayMode: the host window's (or the desktop's)
        // size at 32 bpp (DirectDraw::display_mode).
        let (width, height, bytes_per_pixel) = ddraw.display_mode();
        let desc = DDSURFACEDESC2 {
            dwSize: std::mem::size_of::<DDSURFACEDESC2>() as u32,
            dwFlags: DDSD::WIDTH | DDSD::HEIGHT | DDSD::PITCH | DDSD::PIXELFORMAT,
            dwWidth: width,
            dwHeight: height,
            lPitch_dwLinearSize: width * bytes_per_pixel,
            ddpfPixelFormat: crate::ddraw::pixel_format(bytes_per_pixel * 8),
            ..DDSURFACEDESC2::default()
        };
        ctx.memory.write(_lpDDSurfaceDesc2, desc);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetFourCCCodes(_ctx: &mut Context, _this: u32, _lpNumCodes: u32, _lpCodes: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetGDISurface(_ctx: &mut Context, _this: u32, _lplpGDISurface: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetMonitorFrequency(_ctx: &mut Context, _this: u32, _lpdwFrequency: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetScanLine(_ctx: &mut Context, _this: u32, _lpdwScanLine: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetVerticalBlankStatus(ctx: &mut Context, _this: u32, _lpbIsInVB: u32) -> DD {
        ctx.memory.write::<u32>(_lpbIsInVB, 1);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, _this: u32, _lpGUID: u32) -> DD {
        todo!()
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

    #[win32_derive::dllexport(stub)]
    pub fn SetDisplayMode(
        _ctx: &mut Context,
        _this: u32,
        _width: u32,
        _height: u32,
        _bpp: u32,
        _refresh: u32,
        _flags: u32,
    ) -> DD {
        stub!(DD::OK)
    }

    #[win32_derive::dllexport]
    pub fn WaitForVerticalBlank(_ctx: &mut Context, _this: u32, _flags: u32, _hEvent: u32) -> DD {
        DD::OK // pretend the vblank already happened
    }

    #[win32_derive::dllexport]
    pub fn GetAvailableVidMem(
        ctx: &mut Context,
        _this: u32,
        _lpDDSCaps2: u32,
        lpdwTotal: u32,
        lpdwFree: u32,
    ) -> DD {
        // 256 MB of video memory, all free: what d3d9's GetAvailableTextureMem reports too
        // (Halo reads it here to choose its texture cache and detail).
        for p in [lpdwTotal, lpdwFree] {
            if p != 0 {
                ctx.memory.write::<u32>(p, 256 << 20);
            }
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetSurfaceFromDC(_ctx: &mut Context, _this: u32, _hdc: HDC, _lplpDDSurface: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn RestoreAllSurfaces(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn TestCooperativeLevel(_ctx: &mut Context, _this: u32) -> DD {
        DD::OK // we never lose the display mode or exclusive access
    }

    #[win32_derive::dllexport]
    pub fn GetDeviceIdentifier(
        ctx: &mut Context,
        _this: u32,
        lpDDDeviceIdentifier: u32,
        _flags: u32,
    ) -> DD {
        // DDDEVICEIDENTIFIER2 (1068 bytes): the adapter d3d9 reports (d3d9 adapter_identifier),
        // so a program matching its card tables sees one card.
        let id = lpDDDeviceIdentifier;
        ctx.memory[id..][..1068].fill(0);
        let put =
            |ctx: &mut Context, at: u32, s: &[u8]| ctx.memory[at..][..s.len()].copy_from_slice(s);
        put(ctx, id, b"theseus_d3d9.dll");
        put(ctx, id + 512, b"Theseus Direct3D 9");
        // liDriverVersion 6.14.10.6000; VendorId, DeviceId (GeForce 7800 GTX), SubSysId,
        // Revision; the device GUID; WHQL level 1.
        ctx.memory
            .write::<[u32; 2]>(id + 1024, [(10 << 16) | 6000, (6 << 16) | 14]);
        ctx.memory
            .write::<[u32; 4]>(id + 1032, [0x10de, 0x0091, 0, 0]);
        ctx.memory
            .write::<[u32; 4]>(id + 1048, [0x5448_4553, 0x5553, 0xd3d9, 0x1]);
        ctx.memory.write::<u32>(id + 1064, 1);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn StartModeTest(
        _ctx: &mut Context,
        _this: u32,
        _lpModesToTest: u32,
        _numEntries: u32,
        _flags: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EvaluateMode(
        _ctx: &mut Context,
        _this: u32,
        _flags: u32,
        _pSecondsUntilTimeout: u32,
    ) -> DD {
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

/// A method called with a `this` that isn't a live surface: the guest called through a
/// released object (Windows and Wine would use freed memory): DDERR_INVALIDOBJECT, not a panic.
fn unknown_surface(method: &str, this: u32) -> DD {
    log::warn!("IDirectDrawSurface7::{method}({this:#x}): not a live surface: DDERR_INVALIDOBJECT");
    DD::ERR_INVALIDOBJECT
}

pub mod IDirectDrawSurface7 {
    use super::*;

    com_methods!(
        "IDirectDrawSurface7",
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
            "GetDDInterface",
            "PageLock",
            "PageUnlock",
            "SetSurfaceDesc",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "GetUniquenessValue",
            "ChangeUniquenessValue",
            "SetPriority",
            "GetPriority",
            "SetLOD",
            "GetLOD",
        ]
    );

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, _this: u32, _riid: u32, _ppv: u32) -> DD {
        let iid = crate::Ptr::<GUID>::new(_riid).read(&ctx.memory);
        log::warn!("IDirectDrawSurface7::QueryInterface({iid:?}): not supported");
        crate::faked::qi_refused(&ctx.memory, "ddraw", "IDirectDrawSurface7", _riid);
        DD::E_NOINTERFACE
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, _this: u32) -> u32 {
        match state().surf.borrow_mut().get(&_this) {
            Some(surface) => {
                let mut surface = surface.borrow_mut();
                surface.refs += 1;
                surface.refs
            }
            None => 0,
        }
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, _this: u32) -> u32 {
        crate::ddraw::release_surface(&mut ctx.memory, _this)
    }

    #[win32_derive::dllexport]
    pub fn AddAttachedSurface(_ctx: &mut Context, _this: u32, _lpDDSAttachedSurface: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn AddOverlayDirtyRect(_ctx: &mut Context, _this: u32, _lpRect: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn Blt(
        ctx: &mut Context,
        this: u32,
        lpDestRect: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: u32,
        dwFlags: u32,
        lpDDBltFx: u32,
    ) -> DD {
        crate::ddraw::ddraw::blt(
            ctx,
            this,
            lpDestRect,
            lpDDSrcSurface,
            lpSrcRect,
            dwFlags,
            lpDDBltFx,
        )
    }

    #[win32_derive::dllexport]
    pub fn BltBatch(
        _ctx: &mut Context,
        _this: u32,
        _lpDDBltBatch: u32,
        _dwCount: u32,
        _dwFlags: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn BltFast(
        ctx: &mut Context,
        this: u32,
        dwX: u32,
        dwY: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: Ptr<RECT>,
        dwTrans: u32,
    ) -> DD {
        let result = crate::ddraw::ddraw::blt_fast(
            ctx,
            this,
            dwX,
            dwY,
            lpDDSrcSurface,
            lpSrcRect.addr,
            dwTrans,
        );
        // Apps on this interface draw to an offscreen surface and expect to see
        // the result without flipping, so refresh its texture here.
        let surfaces = state().surf.borrow();
        if let Some(surface) = surfaces.get(&this) {
            surface.borrow_mut().unlock(&mut ctx.memory);
        }
        result
    }

    #[win32_derive::dllexport]
    pub fn DeleteAttachedSurface(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        _lpDDSAttachedSurface: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EnumAttachedSurfaces(
        _ctx: &mut Context,
        _this: u32,
        _lpContext: u32,
        _lpEnumSurfacesCallback: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EnumOverlayZOrders(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        _lpContext: u32,
        _lpfnCallback: u32,
    ) -> DD {
        todo!()
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_Flip
    #[win32_derive::dllexport]
    pub fn Flip(
        ctx: &mut Context,
        this: u32,
        _lpDDSurfaceTargetOverride: u32,
        _dwFlags: u32,
    ) -> DD {
        {
            let surfaces = state().surf.borrow_mut();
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
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, _this: u32, _lpDDSCaps: u32) -> DD {
        let mut caps = DDSCAPS2::default();
        caps.dwCaps = DDSCAPS::BACKBUFFER | DDSCAPS::COMPLEX | DDSCAPS::FLIP | DDSCAPS::VIDEOMEMORY;
        ctx.memory.write(_lpDDSCaps, caps);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetClipper(_ctx: &mut Context, _this: u32, _lplpDDClipper: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::ddraw::get_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    #[win32_derive::dllexport]
    pub fn GetDC(ctx: &mut Context, this: u32, lphDC: u32) -> DD {
        let surfaces = state().surf.borrow_mut();
        let mut surface = surfaces.get(&this).unwrap().borrow_mut();
        let pixels = surface.lock(&mut ctx.memory);
        let dc = gdi32::lock().new_memory_dc(gdi32::Bitmap::new_simple(
            surface.width,
            surface.height,
            pixels,
        ));
        ctx.memory.write(lphDC, dc.to_raw());
        stub!(DD::OK)
    }

    #[win32_derive::dllexport]
    pub fn GetFlipStatus(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetOverlayPosition(_ctx: &mut Context, _this: u32, _lplX: u32, _lplY: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetPalette(_ctx: &mut Context, _this: u32, _lplpDDPalette: u32) -> DD {
        todo!()
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetPixelFormat
    #[win32_derive::dllexport]
    pub fn GetPixelFormat(ctx: &mut Context, _this: u32, _lpDDPixelFormat: u32) -> DD {
        let Some(bpp) = state()
            .surf
            .borrow()
            .get(&_this)
            .map(|s| s.borrow().bytes_per_pixel.saturating_mul(8))
        else {
            return unknown_surface("GetPixelFormat", _this);
        };
        ctx.memory
            .write(_lpDDPixelFormat, crate::ddraw::pixel_format(bpp));
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetSurfaceDesc(ctx: &mut Context, this: u32, lpDDSurfaceDesc2: u32) -> DD {
        // Wine: dlls/ddraw/surface.c ddraw_surface7_GetSurfaceDesc: NULL, or a dwSize other than
        // sizeof(DDSURFACEDESC2), is DDERR_INVALIDPARAMS (a bad pointer faults:
        // guest::bad_pointer, DDERR_INVALIDPARAMS too).
        if lpDDSurfaceDesc2 == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let ptr = crate::Ptr::<DDSURFACEDESC2>::new(lpDDSurfaceDesc2);
        if !ptr.valid(&ctx.memory) {
            crate::guest::bad_pointer("IDirectDrawSurface7::GetSurfaceDesc", lpDDSurfaceDesc2);
            return DD::ERR_INVALIDPARAMS;
        }
        let size = ctx.memory.read::<u32>(lpDDSurfaceDesc2);
        if size != std::mem::size_of::<DDSURFACEDESC2>() as u32 {
            return DD::ERR_INVALIDPARAMS;
        }
        let surfaces = state().surf.borrow_mut();
        let Some(surface) = surfaces.get(&this) else {
            return unknown_surface("GetSurfaceDesc", this);
        };
        let surface = surface.borrow();
        ctx.memory.write(
            lpDDSurfaceDesc2,
            DDSURFACEDESC2 {
                dwSize: std::mem::size_of::<DDSURFACEDESC2>() as u32,
                dwFlags: DDSD::WIDTH | DDSD::HEIGHT,
                dwWidth: surface.width,
                dwHeight: surface.height,
                ..Default::default()
            },
        );

        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, _this: u32, _lpDD: u32, _lpDDSurfaceDesc: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn IsLost(_ctx: &mut Context, _this: u32) -> DD {
        DD::OK // our surfaces are never lost
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_Lock
    #[win32_derive::dllexport]
    pub fn Lock(
        ctx: &mut Context,
        _this: u32,
        _lpDestRect: u32,
        _lpDDSurfaceDesc2: u32,
        _dwFlags: u32,
        _hEvent: u32,
    ) -> DD {
        let surfaces = state().surf.borrow_mut();
        let Some(surface) = surfaces.get(&_this) else {
            return unknown_surface("Lock", _this);
        };
        let mut surface = surface.borrow_mut();

        // With a rect, the pointer is to its top left pixel.
        let pitch = surface.width * surface.bytes_per_pixel;
        let offset = match crate::ddraw::ddraw::read_rect(ctx, _lpDestRect) {
            Some(r) => r.top as u32 * pitch + r.left as u32 * surface.bytes_per_pixel,
            None => 0,
        };
        let pixels = surface.lock(&mut ctx.memory) + offset;
        let desc = DDSURFACEDESC2 {
            dwSize: std::mem::size_of::<DDSURFACEDESC2>() as u32,
            dwFlags: DDSD::WIDTH | DDSD::HEIGHT | DDSD::PITCH | DDSD::PIXELFORMAT | DDSD::LPSURFACE,
            dwWidth: surface.width,
            dwHeight: surface.height,
            lPitch_dwLinearSize: pitch,
            lpSurface: pixels,
            ddpfPixelFormat: crate::ddraw::pixel_format(surface.bytes_per_pixel * 8),
            ..DDSURFACEDESC2::default()
        };
        ctx.memory.write(_lpDDSurfaceDesc2, desc);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn ReleaseDC(ctx: &mut Context, this: u32, hDC: HDC) -> DD {
        let surfaces = state().surf.borrow_mut();
        let mut surface = surfaces.get(&this).unwrap().borrow_mut();
        gdi32::lock().release_dc(hDC);
        surface.unlock(&mut ctx.memory);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Restore(_ctx: &mut Context, _this: u32) -> DD {
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetClipper(_ctx: &mut Context, _this: u32, _lpDDClipper: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::ddraw::set_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    #[win32_derive::dllexport]
    pub fn SetOverlayPosition(_ctx: &mut Context, _this: u32, _lX: i32, _lY: i32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetPalette(_ctx: &mut Context, _this: u32, _lpDDPalette: u32) -> DD {
        todo!()
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_Unlock
    #[win32_derive::dllexport]
    pub fn Unlock(ctx: &mut Context, _this: u32, _lpSurfaceData: u32) -> DD {
        let surfaces = state().surf.borrow_mut();
        let Some(surface) = surfaces.get(&_this) else {
            return unknown_surface("Unlock", _this);
        };
        let mut surface = surface.borrow_mut();
        // unlock presents window-backed surfaces itself.
        surface.unlock(&mut ctx.memory);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn UpdateOverlay(
        _ctx: &mut Context,
        _this: u32,
        _lpSrcRect: u32,
        _lpDDDestSurface: u32,
        _lpDestRect: u32,
        _dwFlags: u32,
        _lpDDOverlayFx: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn UpdateOverlayDisplay(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn UpdateOverlayZOrder(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        _lpDDSurfaceReference: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetDDInterface(_ctx: &mut Context, _this: u32, _lplpDD: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn PageLock(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn PageUnlock(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetSurfaceDesc(
        _ctx: &mut Context,
        _this: u32,
        _lpDDSurfaceDesc2: u32,
        _dwFlags: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guidTag: u32,
        _lpData: u32,
        _cbSize: u32,
        _dwFlags: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guidTag: u32,
        _lpBuffer: u32,
        _lpcbBufferSize: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn FreePrivateData(_ctx: &mut Context, _this: u32, _guidTag: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetUniquenessValue(_ctx: &mut Context, _this: u32, _lpValue: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn ChangeUniquenessValue(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetPriority(_ctx: &mut Context, _this: u32, _dwPriority: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetPriority(_ctx: &mut Context, _this: u32, _lpdwPriority: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetLOD(_ctx: &mut Context, _this: u32, _dwMaxLOD: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetLOD(_ctx: &mut Context, _this: u32, _lpdwMaxLOD: u32) -> DD {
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
