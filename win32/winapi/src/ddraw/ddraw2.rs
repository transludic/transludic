//! IDirectDraw2 and IDirectDraw4. Generated once (the interface's methods in vtable order, each
//! calling the shared implementation in methods.rs), then kept by hand.

use runtime::Context;

use crate::{
    com::{self, com_methods},
    ddraw::DD,
};

pub mod IDirectDraw2 {
    use super::*;

    com_methods!(
        "IDirectDraw2",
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
        ]
    );

    // Wine: dlls/ddraw/ddraw.c ddraw2_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> DD {
        crate::ddraw::ddraw::ddraw_query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::ddraw_addref(this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::release_notify(ctx, this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_Compact
    #[win32_derive::dllexport(nolock)]
    pub fn Compact(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::methods::compact(this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_CreateClipper
    #[win32_derive::dllexport(nolock)]
    pub fn CreateClipper(
        ctx: &mut Context,
        this: u32,
        dwFlags: u32,
        lplpDDClipper: u32,
        pUnkOuter: u32,
    ) -> DD {
        if crate::ddraw::ddraw::ddraw_iface_of(this).is_none() {
            return DD::ERR_INVALIDOBJECT;
        }
        crate::ddraw::clipper::create_clipper(ctx, dwFlags, lplpDDClipper, pUnkOuter)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_CreatePalette
    #[win32_derive::dllexport(nolock)]
    pub fn CreatePalette(
        ctx: &mut Context,
        this: u32,
        dwFlags: u32,
        lpDDColorArray: u32,
        lplpDDPalette: u32,
        pUnkOuter: u32,
    ) -> DD {
        crate::ddraw::palette::create_palette(
            ctx,
            this,
            dwFlags,
            lpDDColorArray,
            lplpDDPalette,
            pUnkOuter,
            None,
        )
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_CreateSurface
    #[win32_derive::dllexport(nolock)]
    pub fn CreateSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSurfaceDesc: u32,
        lplpDDSurface: u32,
        pUnkOuter: u32,
    ) -> DD {
        crate::ddraw::methods::create_surface(ctx, this, lpDDSurfaceDesc, lplpDDSurface, pUnkOuter)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_DuplicateSurface
    #[win32_derive::dllexport(nolock)]
    pub fn DuplicateSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSurface: u32,
        lplpDupDDSurface: u32,
    ) -> DD {
        crate::ddraw::methods::duplicate_surface(ctx, this, lpDDSurface, lplpDupDDSurface)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_EnumDisplayModes
    #[win32_derive::dllexport(nolock)]
    pub fn EnumDisplayModes(
        ctx: &mut Context,
        this: u32,
        dwFlags: u32,
        lpDDSurfaceDesc: u32,
        lpContext: u32,
        lpEnumModesCallback: u32,
    ) -> DD {
        crate::ddraw::methods::enum_display_modes(
            ctx,
            this,
            dwFlags,
            lpDDSurfaceDesc,
            lpContext,
            lpEnumModesCallback,
        )
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_EnumSurfaces
    #[win32_derive::dllexport(nolock)]
    pub fn EnumSurfaces(
        ctx: &mut Context,
        this: u32,
        dwFlags: u32,
        lpDDSD: u32,
        lpContext: u32,
        lpEnumSurfacesCallback: u32,
    ) -> DD {
        crate::ddraw::methods::enum_surfaces(
            ctx,
            this,
            dwFlags,
            lpDDSD,
            lpContext,
            lpEnumSurfacesCallback,
        )
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_FlipToGDISurface
    #[win32_derive::dllexport(nolock)]
    pub fn FlipToGDISurface(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::methods::flip_to_gdi_surface(this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_GetCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDDDriverCaps: u32, lpDDHELCaps: u32) -> DD {
        crate::ddraw::methods::get_caps(ctx, this, lpDDDriverCaps, lpDDHELCaps)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_GetDisplayMode
    #[win32_derive::dllexport(nolock)]
    pub fn GetDisplayMode(ctx: &mut Context, this: u32, lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::methods::get_display_mode(ctx, this, lpDDSurfaceDesc)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_GetFourCCCodes
    #[win32_derive::dllexport(nolock)]
    pub fn GetFourCCCodes(ctx: &mut Context, this: u32, lpNumCodes: u32, lpCodes: u32) -> DD {
        crate::ddraw::methods::get_fourcc_codes(ctx, this, lpNumCodes, lpCodes)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_GetGDISurface
    #[win32_derive::dllexport(nolock)]
    pub fn GetGDISurface(ctx: &mut Context, this: u32, lplpGDIDDSurface: u32) -> DD {
        crate::ddraw::methods::get_gdi_surface(ctx, this, lplpGDIDDSurface)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_GetMonitorFrequency
    #[win32_derive::dllexport(nolock)]
    pub fn GetMonitorFrequency(ctx: &mut Context, this: u32, lpdwFrequency: u32) -> DD {
        crate::ddraw::methods::get_monitor_frequency(ctx, this, lpdwFrequency)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_GetScanLine
    #[win32_derive::dllexport(nolock)]
    pub fn GetScanLine(ctx: &mut Context, this: u32, lpdwScanLine: u32) -> DD {
        crate::ddraw::methods::get_scan_line(ctx, this, lpdwScanLine)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_GetVerticalBlankStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetVerticalBlankStatus(ctx: &mut Context, this: u32, lpbIsInVB: u32) -> DD {
        crate::ddraw::methods::get_vertical_blank_status(ctx, this, lpbIsInVB)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_Initialize
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(_ctx: &mut Context, this: u32, _lpGUID: u32) -> DD {
        crate::ddraw::methods::initialize(this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_RestoreDisplayMode
    #[win32_derive::dllexport(nolock)]
    pub fn RestoreDisplayMode(ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::methods::restore_display_mode(ctx, this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_SetCooperativeLevel
    #[win32_derive::dllexport(nolock)]
    pub fn SetCooperativeLevel(ctx: &mut Context, this: u32, hWnd: u32, dwFlags: u32) -> DD {
        crate::ddraw::methods::set_cooperative_level(ctx, this, hWnd, dwFlags)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_SetDisplayMode
    #[win32_derive::dllexport(nolock)]
    pub fn SetDisplayMode(
        ctx: &mut Context,
        this: u32,
        dwWidth: u32,
        dwHeight: u32,
        dwBPP: u32,
        dwRefreshRate: u32,
        dwFlags: u32,
    ) -> DD {
        crate::ddraw::methods::set_display_mode(
            ctx,
            this,
            dwWidth,
            dwHeight,
            dwBPP,
            dwRefreshRate,
            dwFlags,
        )
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_WaitForVerticalBlank
    #[win32_derive::dllexport(nolock)]
    pub fn WaitForVerticalBlank(ctx: &mut Context, this: u32, dwFlags: u32, _hEvent: u32) -> DD {
        crate::ddraw::methods::wait_for_vertical_blank(ctx, this, dwFlags)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw2_GetAvailableVidMem
    #[win32_derive::dllexport(nolock)]
    pub fn GetAvailableVidMem(
        ctx: &mut Context,
        this: u32,
        _lpDDSCaps: u32,
        lpdwTotal: u32,
        lpdwFree: u32,
    ) -> DD {
        crate::ddraw::methods::get_available_vid_mem(ctx, this, lpdwTotal, lpdwFree)
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, "ddraw", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }
}

pub mod IDirectDraw4 {
    use super::*;

    com_methods!(
        "IDirectDraw4",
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
        ]
    );

    // Wine: dlls/ddraw/ddraw.c ddraw4_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> DD {
        crate::ddraw::ddraw::ddraw_query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::ddraw_addref(this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::release_notify(ctx, this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_Compact
    #[win32_derive::dllexport(nolock)]
    pub fn Compact(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::methods::compact(this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_CreateClipper
    #[win32_derive::dllexport(nolock)]
    pub fn CreateClipper(
        ctx: &mut Context,
        this: u32,
        dwFlags: u32,
        lplpDDClipper: u32,
        pUnkOuter: u32,
    ) -> DD {
        if crate::ddraw::ddraw::ddraw_iface_of(this).is_none() {
            return DD::ERR_INVALIDOBJECT;
        }
        crate::ddraw::clipper::create_clipper(ctx, dwFlags, lplpDDClipper, pUnkOuter)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_CreatePalette
    #[win32_derive::dllexport(nolock)]
    pub fn CreatePalette(
        ctx: &mut Context,
        this: u32,
        dwFlags: u32,
        lpDDColorArray: u32,
        lplpDDPalette: u32,
        pUnkOuter: u32,
    ) -> DD {
        crate::ddraw::palette::create_palette(
            ctx,
            this,
            dwFlags,
            lpDDColorArray,
            lplpDDPalette,
            pUnkOuter,
            Some(this),
        )
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_CreateSurface
    #[win32_derive::dllexport(nolock)]
    pub fn CreateSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSurfaceDesc: u32,
        lplpDDSurface: u32,
        pUnkOuter: u32,
    ) -> DD {
        crate::ddraw::methods::create_surface(ctx, this, lpDDSurfaceDesc, lplpDDSurface, pUnkOuter)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_DuplicateSurface
    #[win32_derive::dllexport(nolock)]
    pub fn DuplicateSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSurface: u32,
        lplpDupDDSurface: u32,
    ) -> DD {
        crate::ddraw::methods::duplicate_surface(ctx, this, lpDDSurface, lplpDupDDSurface)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_EnumDisplayModes
    #[win32_derive::dllexport(nolock)]
    pub fn EnumDisplayModes(
        ctx: &mut Context,
        this: u32,
        dwFlags: u32,
        lpDDSurfaceDesc: u32,
        lpContext: u32,
        lpEnumModesCallback: u32,
    ) -> DD {
        crate::ddraw::methods::enum_display_modes(
            ctx,
            this,
            dwFlags,
            lpDDSurfaceDesc,
            lpContext,
            lpEnumModesCallback,
        )
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_EnumSurfaces
    #[win32_derive::dllexport(nolock)]
    pub fn EnumSurfaces(
        ctx: &mut Context,
        this: u32,
        dwFlags: u32,
        lpDDSD: u32,
        lpContext: u32,
        lpEnumSurfacesCallback: u32,
    ) -> DD {
        crate::ddraw::methods::enum_surfaces(
            ctx,
            this,
            dwFlags,
            lpDDSD,
            lpContext,
            lpEnumSurfacesCallback,
        )
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_FlipToGDISurface
    #[win32_derive::dllexport(nolock)]
    pub fn FlipToGDISurface(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::methods::flip_to_gdi_surface(this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_GetCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDDDriverCaps: u32, lpDDHELCaps: u32) -> DD {
        crate::ddraw::methods::get_caps(ctx, this, lpDDDriverCaps, lpDDHELCaps)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_GetDisplayMode
    #[win32_derive::dllexport(nolock)]
    pub fn GetDisplayMode(ctx: &mut Context, this: u32, lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::methods::get_display_mode(ctx, this, lpDDSurfaceDesc)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_GetFourCCCodes
    #[win32_derive::dllexport(nolock)]
    pub fn GetFourCCCodes(ctx: &mut Context, this: u32, lpNumCodes: u32, lpCodes: u32) -> DD {
        crate::ddraw::methods::get_fourcc_codes(ctx, this, lpNumCodes, lpCodes)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_GetGDISurface
    #[win32_derive::dllexport(nolock)]
    pub fn GetGDISurface(ctx: &mut Context, this: u32, lplpGDIDDSurface: u32) -> DD {
        crate::ddraw::methods::get_gdi_surface(ctx, this, lplpGDIDDSurface)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_GetMonitorFrequency
    #[win32_derive::dllexport(nolock)]
    pub fn GetMonitorFrequency(ctx: &mut Context, this: u32, lpdwFrequency: u32) -> DD {
        crate::ddraw::methods::get_monitor_frequency(ctx, this, lpdwFrequency)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_GetScanLine
    #[win32_derive::dllexport(nolock)]
    pub fn GetScanLine(ctx: &mut Context, this: u32, lpdwScanLine: u32) -> DD {
        crate::ddraw::methods::get_scan_line(ctx, this, lpdwScanLine)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_GetVerticalBlankStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetVerticalBlankStatus(ctx: &mut Context, this: u32, lpbIsInVB: u32) -> DD {
        crate::ddraw::methods::get_vertical_blank_status(ctx, this, lpbIsInVB)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_Initialize
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(_ctx: &mut Context, this: u32, _lpGUID: u32) -> DD {
        crate::ddraw::methods::initialize(this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_RestoreDisplayMode
    #[win32_derive::dllexport(nolock)]
    pub fn RestoreDisplayMode(ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::methods::restore_display_mode(ctx, this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_SetCooperativeLevel
    #[win32_derive::dllexport(nolock)]
    pub fn SetCooperativeLevel(ctx: &mut Context, this: u32, hWnd: u32, dwFlags: u32) -> DD {
        crate::ddraw::methods::set_cooperative_level(ctx, this, hWnd, dwFlags)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_SetDisplayMode
    #[win32_derive::dllexport(nolock)]
    pub fn SetDisplayMode(
        ctx: &mut Context,
        this: u32,
        dwWidth: u32,
        dwHeight: u32,
        dwBPP: u32,
        dwRefreshRate: u32,
        dwFlags: u32,
    ) -> DD {
        crate::ddraw::methods::set_display_mode(
            ctx,
            this,
            dwWidth,
            dwHeight,
            dwBPP,
            dwRefreshRate,
            dwFlags,
        )
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_WaitForVerticalBlank
    #[win32_derive::dllexport(nolock)]
    pub fn WaitForVerticalBlank(ctx: &mut Context, this: u32, dwFlags: u32, _hEvent: u32) -> DD {
        crate::ddraw::methods::wait_for_vertical_blank(ctx, this, dwFlags)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_GetAvailableVidMem
    #[win32_derive::dllexport(nolock)]
    pub fn GetAvailableVidMem(
        ctx: &mut Context,
        this: u32,
        _lpDDSCaps: u32,
        lpdwTotal: u32,
        lpdwFree: u32,
    ) -> DD {
        crate::ddraw::methods::get_available_vid_mem(ctx, this, lpdwTotal, lpdwFree)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_GetSurfaceFromDC
    #[win32_derive::dllexport(nolock)]
    pub fn GetSurfaceFromDC(ctx: &mut Context, this: u32, hdc: u32, lpDDS: u32) -> DD {
        crate::ddraw::methods::get_surface_from_dc(ctx, this, hdc, lpDDS)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_RestoreAllSurfaces
    #[win32_derive::dllexport(nolock)]
    pub fn RestoreAllSurfaces(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::methods::restore_all_surfaces(this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_TestCooperativeLevel
    #[win32_derive::dllexport(nolock)]
    pub fn TestCooperativeLevel(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::methods::test_cooperative_level(this)
    }

    // Wine: dlls/ddraw/ddraw.c ddraw4_GetDeviceIdentifier
    #[win32_derive::dllexport(nolock)]
    pub fn GetDeviceIdentifier(ctx: &mut Context, this: u32, lpdddi: u32, dwFlags: u32) -> DD {
        crate::ddraw::methods::get_device_identifier(ctx, this, lpdddi, dwFlags)
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, "ddraw", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }
}
