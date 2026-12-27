//! IDirectDrawSurface, IDirectDrawSurface2 and IDirectDrawSurface3. Generated once (the interface's methods in vtable order, each
//! calling the shared implementation in surface.rs), then kept by hand.

use runtime::Context;

use crate::{
    com::{self, com_methods},
    ddraw::DD,
};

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

    // Wine: dlls/ddraw/surface.c ddraw_surface1_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> DD {
        crate::ddraw::ddraw::surface_query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::surface_addref(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::release_surface_notify(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_AddAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn AddAttachedSurface(ctx: &mut Context, this: u32, lpDDSAttachedSurface: u32) -> DD {
        crate::ddraw::surface::add_attached_surface(ctx, this, lpDDSAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_AddOverlayDirtyRect
    #[win32_derive::dllexport(nolock)]
    pub fn AddOverlayDirtyRect(_ctx: &mut Context, this: u32, _lpRect: u32) -> DD {
        crate::ddraw::surface::add_overlay_dirty_rect(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_Blt
    #[win32_derive::dllexport(nolock)]
    pub fn Blt(
        ctx: &mut Context,
        this: u32,
        lpDestRect: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: u32,
        dwFlags: u32,
        lpDDBltFx: u32,
    ) -> DD {
        crate::ddraw::surface::blt(
            ctx,
            this,
            lpDestRect,
            lpDDSrcSurface,
            lpSrcRect,
            dwFlags,
            lpDDBltFx,
        )
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_BltBatch
    #[win32_derive::dllexport(nolock)]
    pub fn BltBatch(
        _ctx: &mut Context,
        this: u32,
        _lpDDBltBatch: u32,
        _dwCount: u32,
        _dwFlags: u32,
    ) -> DD {
        crate::ddraw::surface::blt_batch(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_BltFast
    #[win32_derive::dllexport(nolock)]
    pub fn BltFast(
        ctx: &mut Context,
        this: u32,
        dwX: u32,
        dwY: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: u32,
        dwTrans: u32,
    ) -> DD {
        crate::ddraw::surface::blt_fast(ctx, this, dwX, dwY, lpDDSrcSurface, lpSrcRect, dwTrans)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_DeleteAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn DeleteAttachedSurface(
        ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        lpDDSAttachedSurface: u32,
    ) -> DD {
        crate::ddraw::surface::delete_attached_surface(ctx, this, lpDDSAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_EnumAttachedSurfaces
    #[win32_derive::dllexport(nolock)]
    pub fn EnumAttachedSurfaces(
        ctx: &mut Context,
        this: u32,
        lpContext: u32,
        lpEnumSurfacesCallback: u32,
    ) -> DD {
        crate::ddraw::surface::enum_attached_surfaces(ctx, this, lpContext, lpEnumSurfacesCallback)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_EnumOverlayZOrders
    #[win32_derive::dllexport(nolock)]
    pub fn EnumOverlayZOrders(
        _ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        _lpContext: u32,
        _lpfnCallback: u32,
    ) -> DD {
        crate::ddraw::surface::enum_overlay_z_orders(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_Flip
    #[win32_derive::dllexport(nolock)]
    pub fn Flip(ctx: &mut Context, this: u32, lpDDSurfaceTargetOverride: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::flip(ctx, this, lpDDSurfaceTargetOverride)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn GetAttachedSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSCaps: u32,
        lplpDDAttachedSurface: u32,
    ) -> DD {
        crate::ddraw::surface::get_attached_surface(ctx, this, lpDDSCaps, lplpDDAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetBltStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetBltStatus(_ctx: &mut Context, this: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::get_blt_status(this, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDDSCaps: u32) -> DD {
        crate::ddraw::surface::get_caps(ctx, this, lpDDSCaps)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetClipper
    #[win32_derive::dllexport(nolock)]
    pub fn GetClipper(ctx: &mut Context, this: u32, lplpDDClipper: u32) -> DD {
        crate::ddraw::surface::get_clipper(ctx, this, lplpDDClipper)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetColorKey
    #[win32_derive::dllexport(nolock)]
    pub fn GetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::surface::get_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetDC
    #[win32_derive::dllexport(nolock)]
    pub fn GetDC(ctx: &mut Context, this: u32, lphDC: u32) -> DD {
        crate::ddraw::ddraw::get_dc(ctx, this, lphDC)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetFlipStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetFlipStatus(_ctx: &mut Context, this: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::get_flip_status(this, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetOverlayPosition
    #[win32_derive::dllexport(nolock)]
    pub fn GetOverlayPosition(ctx: &mut Context, this: u32, lplX: u32, lplY: u32) -> DD {
        crate::ddraw::surface::get_overlay_position(ctx, this, lplX, lplY)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetPalette
    #[win32_derive::dllexport(nolock)]
    pub fn GetPalette(ctx: &mut Context, this: u32, lplpDDPalette: u32) -> DD {
        crate::ddraw::surface::get_palette(ctx, this, lplpDDPalette)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetPixelFormat
    #[win32_derive::dllexport(nolock)]
    pub fn GetPixelFormat(ctx: &mut Context, this: u32, lpDDPixelFormat: u32) -> DD {
        crate::ddraw::surface::get_pixel_format(ctx, this, lpDDPixelFormat)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_GetSurfaceDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetSurfaceDesc(ctx: &mut Context, this: u32, lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::surface::get_surface_desc(ctx, this, lpDDSurfaceDesc)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_Initialize
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(_ctx: &mut Context, this: u32, _lpDD: u32, _lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::surface::initialize(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_IsLost
    #[win32_derive::dllexport(nolock)]
    pub fn IsLost(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::is_lost(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_Lock
    #[win32_derive::dllexport(nolock)]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        lpDestRect: u32,
        lpDDSurfaceDesc: u32,
        dwFlags: u32,
        _hEvent: u32,
    ) -> DD {
        crate::ddraw::surface::lock(ctx, this, lpDestRect, lpDDSurfaceDesc, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_ReleaseDC
    #[win32_derive::dllexport(nolock)]
    pub fn ReleaseDC(ctx: &mut Context, this: u32, hDC: u32) -> DD {
        crate::ddraw::ddraw::release_dc(ctx, this, crate::gdi32::HDC::from_raw(hDC))
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_Restore
    #[win32_derive::dllexport(nolock)]
    pub fn Restore(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::restore(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_SetClipper
    #[win32_derive::dllexport(nolock)]
    pub fn SetClipper(_ctx: &mut Context, this: u32, lpDDClipper: u32) -> DD {
        crate::ddraw::surface::set_clipper(this, lpDDClipper)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_SetColorKey
    #[win32_derive::dllexport(nolock)]
    pub fn SetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::surface::set_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_SetOverlayPosition
    #[win32_derive::dllexport(nolock)]
    pub fn SetOverlayPosition(_ctx: &mut Context, this: u32, lX: u32, lY: u32) -> DD {
        crate::ddraw::surface::set_overlay_position(this, lX as i32, lY as i32)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_SetPalette
    #[win32_derive::dllexport(nolock)]
    pub fn SetPalette(ctx: &mut Context, this: u32, lpDDPalette: u32) -> DD {
        crate::ddraw::surface::set_palette(ctx, this, lpDDPalette)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_Unlock
    #[win32_derive::dllexport(nolock)]
    pub fn Unlock(ctx: &mut Context, this: u32, _lpSurfaceData: u32) -> DD {
        crate::ddraw::surface::unlock(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_UpdateOverlay
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlay(
        ctx: &mut Context,
        this: u32,
        lpSrcRect: u32,
        lpDDDestSurface: u32,
        lpDestRect: u32,
        dwFlags: u32,
        _lpDDOverlayFx: u32,
    ) -> DD {
        crate::ddraw::surface::update_overlay(
            ctx,
            this,
            lpSrcRect,
            lpDDDestSurface,
            lpDestRect,
            dwFlags,
        )
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_UpdateOverlayDisplay
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlayDisplay(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::update_overlay_display(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface1_UpdateOverlayZOrder
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlayZOrder(
        _ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        _lpDDSReference: u32,
    ) -> DD {
        crate::ddraw::surface::update_overlay_z_order(this)
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, "ddraw", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }
}

pub mod IDirectDrawSurface2 {
    use super::*;

    com_methods!(
        "IDirectDrawSurface2",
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
        ]
    );

    // Wine: dlls/ddraw/surface.c ddraw_surface2_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> DD {
        crate::ddraw::ddraw::surface_query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::surface_addref(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::release_surface_notify(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_AddAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn AddAttachedSurface(ctx: &mut Context, this: u32, lpDDSAttachedSurface: u32) -> DD {
        crate::ddraw::surface::add_attached_surface(ctx, this, lpDDSAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_AddOverlayDirtyRect
    #[win32_derive::dllexport(nolock)]
    pub fn AddOverlayDirtyRect(_ctx: &mut Context, this: u32, _lpRect: u32) -> DD {
        crate::ddraw::surface::add_overlay_dirty_rect(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_Blt
    #[win32_derive::dllexport(nolock)]
    pub fn Blt(
        ctx: &mut Context,
        this: u32,
        lpDestRect: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: u32,
        dwFlags: u32,
        lpDDBltFx: u32,
    ) -> DD {
        crate::ddraw::surface::blt(
            ctx,
            this,
            lpDestRect,
            lpDDSrcSurface,
            lpSrcRect,
            dwFlags,
            lpDDBltFx,
        )
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_BltBatch
    #[win32_derive::dllexport(nolock)]
    pub fn BltBatch(
        _ctx: &mut Context,
        this: u32,
        _lpDDBltBatch: u32,
        _dwCount: u32,
        _dwFlags: u32,
    ) -> DD {
        crate::ddraw::surface::blt_batch(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_BltFast
    #[win32_derive::dllexport(nolock)]
    pub fn BltFast(
        ctx: &mut Context,
        this: u32,
        dwX: u32,
        dwY: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: u32,
        dwTrans: u32,
    ) -> DD {
        crate::ddraw::surface::blt_fast(ctx, this, dwX, dwY, lpDDSrcSurface, lpSrcRect, dwTrans)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_DeleteAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn DeleteAttachedSurface(
        ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        lpDDSAttachedSurface: u32,
    ) -> DD {
        crate::ddraw::surface::delete_attached_surface(ctx, this, lpDDSAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_EnumAttachedSurfaces
    #[win32_derive::dllexport(nolock)]
    pub fn EnumAttachedSurfaces(
        ctx: &mut Context,
        this: u32,
        lpContext: u32,
        lpEnumSurfacesCallback: u32,
    ) -> DD {
        crate::ddraw::surface::enum_attached_surfaces(ctx, this, lpContext, lpEnumSurfacesCallback)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_EnumOverlayZOrders
    #[win32_derive::dllexport(nolock)]
    pub fn EnumOverlayZOrders(
        _ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        _lpContext: u32,
        _lpfnCallback: u32,
    ) -> DD {
        crate::ddraw::surface::enum_overlay_z_orders(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_Flip
    #[win32_derive::dllexport(nolock)]
    pub fn Flip(ctx: &mut Context, this: u32, lpDDSurfaceTargetOverride: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::flip(ctx, this, lpDDSurfaceTargetOverride)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn GetAttachedSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSCaps: u32,
        lplpDDAttachedSurface: u32,
    ) -> DD {
        crate::ddraw::surface::get_attached_surface(ctx, this, lpDDSCaps, lplpDDAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetBltStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetBltStatus(_ctx: &mut Context, this: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::get_blt_status(this, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDDSCaps: u32) -> DD {
        crate::ddraw::surface::get_caps(ctx, this, lpDDSCaps)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetClipper
    #[win32_derive::dllexport(nolock)]
    pub fn GetClipper(ctx: &mut Context, this: u32, lplpDDClipper: u32) -> DD {
        crate::ddraw::surface::get_clipper(ctx, this, lplpDDClipper)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetColorKey
    #[win32_derive::dllexport(nolock)]
    pub fn GetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::surface::get_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetDC
    #[win32_derive::dllexport(nolock)]
    pub fn GetDC(ctx: &mut Context, this: u32, lphDC: u32) -> DD {
        crate::ddraw::ddraw::get_dc(ctx, this, lphDC)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetFlipStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetFlipStatus(_ctx: &mut Context, this: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::get_flip_status(this, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetOverlayPosition
    #[win32_derive::dllexport(nolock)]
    pub fn GetOverlayPosition(ctx: &mut Context, this: u32, lplX: u32, lplY: u32) -> DD {
        crate::ddraw::surface::get_overlay_position(ctx, this, lplX, lplY)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetPalette
    #[win32_derive::dllexport(nolock)]
    pub fn GetPalette(ctx: &mut Context, this: u32, lplpDDPalette: u32) -> DD {
        crate::ddraw::surface::get_palette(ctx, this, lplpDDPalette)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetPixelFormat
    #[win32_derive::dllexport(nolock)]
    pub fn GetPixelFormat(ctx: &mut Context, this: u32, lpDDPixelFormat: u32) -> DD {
        crate::ddraw::surface::get_pixel_format(ctx, this, lpDDPixelFormat)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetSurfaceDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetSurfaceDesc(ctx: &mut Context, this: u32, lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::surface::get_surface_desc(ctx, this, lpDDSurfaceDesc)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_Initialize
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(_ctx: &mut Context, this: u32, _lpDD: u32, _lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::surface::initialize(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_IsLost
    #[win32_derive::dllexport(nolock)]
    pub fn IsLost(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::is_lost(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_Lock
    #[win32_derive::dllexport(nolock)]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        lpDestRect: u32,
        lpDDSurfaceDesc: u32,
        dwFlags: u32,
        _hEvent: u32,
    ) -> DD {
        crate::ddraw::surface::lock(ctx, this, lpDestRect, lpDDSurfaceDesc, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_ReleaseDC
    #[win32_derive::dllexport(nolock)]
    pub fn ReleaseDC(ctx: &mut Context, this: u32, hDC: u32) -> DD {
        crate::ddraw::ddraw::release_dc(ctx, this, crate::gdi32::HDC::from_raw(hDC))
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_Restore
    #[win32_derive::dllexport(nolock)]
    pub fn Restore(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::restore(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_SetClipper
    #[win32_derive::dllexport(nolock)]
    pub fn SetClipper(_ctx: &mut Context, this: u32, lpDDClipper: u32) -> DD {
        crate::ddraw::surface::set_clipper(this, lpDDClipper)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_SetColorKey
    #[win32_derive::dllexport(nolock)]
    pub fn SetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::surface::set_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_SetOverlayPosition
    #[win32_derive::dllexport(nolock)]
    pub fn SetOverlayPosition(_ctx: &mut Context, this: u32, lX: u32, lY: u32) -> DD {
        crate::ddraw::surface::set_overlay_position(this, lX as i32, lY as i32)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_SetPalette
    #[win32_derive::dllexport(nolock)]
    pub fn SetPalette(ctx: &mut Context, this: u32, lpDDPalette: u32) -> DD {
        crate::ddraw::surface::set_palette(ctx, this, lpDDPalette)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_Unlock
    #[win32_derive::dllexport(nolock)]
    pub fn Unlock(ctx: &mut Context, this: u32, _lpSurfaceData: u32) -> DD {
        crate::ddraw::surface::unlock(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_UpdateOverlay
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlay(
        ctx: &mut Context,
        this: u32,
        lpSrcRect: u32,
        lpDDDestSurface: u32,
        lpDestRect: u32,
        dwFlags: u32,
        _lpDDOverlayFx: u32,
    ) -> DD {
        crate::ddraw::surface::update_overlay(
            ctx,
            this,
            lpSrcRect,
            lpDDDestSurface,
            lpDestRect,
            dwFlags,
        )
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_UpdateOverlayDisplay
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlayDisplay(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::update_overlay_display(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_UpdateOverlayZOrder
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlayZOrder(
        _ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        _lpDDSReference: u32,
    ) -> DD {
        crate::ddraw::surface::update_overlay_z_order(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_GetDDInterface
    #[win32_derive::dllexport(nolock)]
    pub fn GetDDInterface(ctx: &mut Context, this: u32, lplpDD: u32) -> DD {
        crate::ddraw::surface::get_dd_interface(ctx, this, lplpDD)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_PageLock
    #[win32_derive::dllexport(nolock)]
    pub fn PageLock(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::page_lock(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface2_PageUnlock
    #[win32_derive::dllexport(nolock)]
    pub fn PageUnlock(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::page_lock(this)
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, "ddraw", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }
}

pub mod IDirectDrawSurface3 {
    use super::*;

    com_methods!(
        "IDirectDrawSurface3",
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
        ]
    );

    // Wine: dlls/ddraw/surface.c ddraw_surface3_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> DD {
        crate::ddraw::ddraw::surface_query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::surface_addref(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::release_surface_notify(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_AddAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn AddAttachedSurface(ctx: &mut Context, this: u32, lpDDSAttachedSurface: u32) -> DD {
        crate::ddraw::surface::add_attached_surface(ctx, this, lpDDSAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_AddOverlayDirtyRect
    #[win32_derive::dllexport(nolock)]
    pub fn AddOverlayDirtyRect(_ctx: &mut Context, this: u32, _lpRect: u32) -> DD {
        crate::ddraw::surface::add_overlay_dirty_rect(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_Blt
    #[win32_derive::dllexport(nolock)]
    pub fn Blt(
        ctx: &mut Context,
        this: u32,
        lpDestRect: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: u32,
        dwFlags: u32,
        lpDDBltFx: u32,
    ) -> DD {
        crate::ddraw::surface::blt(
            ctx,
            this,
            lpDestRect,
            lpDDSrcSurface,
            lpSrcRect,
            dwFlags,
            lpDDBltFx,
        )
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_BltBatch
    #[win32_derive::dllexport(nolock)]
    pub fn BltBatch(
        _ctx: &mut Context,
        this: u32,
        _lpDDBltBatch: u32,
        _dwCount: u32,
        _dwFlags: u32,
    ) -> DD {
        crate::ddraw::surface::blt_batch(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_BltFast
    #[win32_derive::dllexport(nolock)]
    pub fn BltFast(
        ctx: &mut Context,
        this: u32,
        dwX: u32,
        dwY: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: u32,
        dwTrans: u32,
    ) -> DD {
        crate::ddraw::surface::blt_fast(ctx, this, dwX, dwY, lpDDSrcSurface, lpSrcRect, dwTrans)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_DeleteAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn DeleteAttachedSurface(
        ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        lpDDSAttachedSurface: u32,
    ) -> DD {
        crate::ddraw::surface::delete_attached_surface(ctx, this, lpDDSAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_EnumAttachedSurfaces
    #[win32_derive::dllexport(nolock)]
    pub fn EnumAttachedSurfaces(
        ctx: &mut Context,
        this: u32,
        lpContext: u32,
        lpEnumSurfacesCallback: u32,
    ) -> DD {
        crate::ddraw::surface::enum_attached_surfaces(ctx, this, lpContext, lpEnumSurfacesCallback)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_EnumOverlayZOrders
    #[win32_derive::dllexport(nolock)]
    pub fn EnumOverlayZOrders(
        _ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        _lpContext: u32,
        _lpfnCallback: u32,
    ) -> DD {
        crate::ddraw::surface::enum_overlay_z_orders(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_Flip
    #[win32_derive::dllexport(nolock)]
    pub fn Flip(ctx: &mut Context, this: u32, lpDDSurfaceTargetOverride: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::flip(ctx, this, lpDDSurfaceTargetOverride)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn GetAttachedSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSCaps: u32,
        lplpDDAttachedSurface: u32,
    ) -> DD {
        crate::ddraw::surface::get_attached_surface(ctx, this, lpDDSCaps, lplpDDAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetBltStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetBltStatus(_ctx: &mut Context, this: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::get_blt_status(this, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDDSCaps: u32) -> DD {
        crate::ddraw::surface::get_caps(ctx, this, lpDDSCaps)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetClipper
    #[win32_derive::dllexport(nolock)]
    pub fn GetClipper(ctx: &mut Context, this: u32, lplpDDClipper: u32) -> DD {
        crate::ddraw::surface::get_clipper(ctx, this, lplpDDClipper)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetColorKey
    #[win32_derive::dllexport(nolock)]
    pub fn GetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::surface::get_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetDC
    #[win32_derive::dllexport(nolock)]
    pub fn GetDC(ctx: &mut Context, this: u32, lphDC: u32) -> DD {
        crate::ddraw::ddraw::get_dc(ctx, this, lphDC)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetFlipStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetFlipStatus(_ctx: &mut Context, this: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::get_flip_status(this, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetOverlayPosition
    #[win32_derive::dllexport(nolock)]
    pub fn GetOverlayPosition(ctx: &mut Context, this: u32, lplX: u32, lplY: u32) -> DD {
        crate::ddraw::surface::get_overlay_position(ctx, this, lplX, lplY)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetPalette
    #[win32_derive::dllexport(nolock)]
    pub fn GetPalette(ctx: &mut Context, this: u32, lplpDDPalette: u32) -> DD {
        crate::ddraw::surface::get_palette(ctx, this, lplpDDPalette)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetPixelFormat
    #[win32_derive::dllexport(nolock)]
    pub fn GetPixelFormat(ctx: &mut Context, this: u32, lpDDPixelFormat: u32) -> DD {
        crate::ddraw::surface::get_pixel_format(ctx, this, lpDDPixelFormat)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetSurfaceDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetSurfaceDesc(ctx: &mut Context, this: u32, lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::surface::get_surface_desc(ctx, this, lpDDSurfaceDesc)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_Initialize
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(_ctx: &mut Context, this: u32, _lpDD: u32, _lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::surface::initialize(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_IsLost
    #[win32_derive::dllexport(nolock)]
    pub fn IsLost(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::is_lost(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_Lock
    #[win32_derive::dllexport(nolock)]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        lpDestRect: u32,
        lpDDSurfaceDesc: u32,
        dwFlags: u32,
        _hEvent: u32,
    ) -> DD {
        crate::ddraw::surface::lock(ctx, this, lpDestRect, lpDDSurfaceDesc, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_ReleaseDC
    #[win32_derive::dllexport(nolock)]
    pub fn ReleaseDC(ctx: &mut Context, this: u32, hDC: u32) -> DD {
        crate::ddraw::ddraw::release_dc(ctx, this, crate::gdi32::HDC::from_raw(hDC))
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_Restore
    #[win32_derive::dllexport(nolock)]
    pub fn Restore(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::restore(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_SetClipper
    #[win32_derive::dllexport(nolock)]
    pub fn SetClipper(_ctx: &mut Context, this: u32, lpDDClipper: u32) -> DD {
        crate::ddraw::surface::set_clipper(this, lpDDClipper)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_SetColorKey
    #[win32_derive::dllexport(nolock)]
    pub fn SetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::surface::set_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_SetOverlayPosition
    #[win32_derive::dllexport(nolock)]
    pub fn SetOverlayPosition(_ctx: &mut Context, this: u32, lX: u32, lY: u32) -> DD {
        crate::ddraw::surface::set_overlay_position(this, lX as i32, lY as i32)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_SetPalette
    #[win32_derive::dllexport(nolock)]
    pub fn SetPalette(ctx: &mut Context, this: u32, lpDDPalette: u32) -> DD {
        crate::ddraw::surface::set_palette(ctx, this, lpDDPalette)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_Unlock
    #[win32_derive::dllexport(nolock)]
    pub fn Unlock(ctx: &mut Context, this: u32, _lpSurfaceData: u32) -> DD {
        crate::ddraw::surface::unlock(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_UpdateOverlay
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlay(
        ctx: &mut Context,
        this: u32,
        lpSrcRect: u32,
        lpDDDestSurface: u32,
        lpDestRect: u32,
        dwFlags: u32,
        _lpDDOverlayFx: u32,
    ) -> DD {
        crate::ddraw::surface::update_overlay(
            ctx,
            this,
            lpSrcRect,
            lpDDDestSurface,
            lpDestRect,
            dwFlags,
        )
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_UpdateOverlayDisplay
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlayDisplay(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::update_overlay_display(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_UpdateOverlayZOrder
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlayZOrder(
        _ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        _lpDDSReference: u32,
    ) -> DD {
        crate::ddraw::surface::update_overlay_z_order(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_GetDDInterface
    #[win32_derive::dllexport(nolock)]
    pub fn GetDDInterface(ctx: &mut Context, this: u32, lplpDD: u32) -> DD {
        crate::ddraw::surface::get_dd_interface(ctx, this, lplpDD)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_PageLock
    #[win32_derive::dllexport(nolock)]
    pub fn PageLock(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::page_lock(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_PageUnlock
    #[win32_derive::dllexport(nolock)]
    pub fn PageUnlock(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::page_lock(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface3_SetSurfaceDesc
    #[win32_derive::dllexport(nolock)]
    pub fn SetSurfaceDesc(ctx: &mut Context, this: u32, lpDDSD: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::set_surface_desc(ctx, this, lpDDSD, dwFlags)
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, "ddraw", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }
}
