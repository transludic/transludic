//! IDirectDrawSurface4, IDirectDrawSurface7 and IDirectDrawGammaControl. Generated once (the interface's methods in vtable order, each
//! calling the shared implementation in surface.rs), then kept by hand.

use runtime::Context;

use crate::{
    com::{self, com_methods},
    ddraw::DD,
};

pub mod IDirectDrawSurface4 {
    use super::*;

    com_methods!(
        "IDirectDrawSurface4",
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
        ]
    );

    // Wine: dlls/ddraw/surface.c ddraw_surface4_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> DD {
        crate::ddraw::ddraw::surface_query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::surface_addref(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::release_surface_notify(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_AddAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn AddAttachedSurface(ctx: &mut Context, this: u32, lpDDSAttachedSurface: u32) -> DD {
        crate::ddraw::surface::add_attached_surface(ctx, this, lpDDSAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_AddOverlayDirtyRect
    #[win32_derive::dllexport(nolock)]
    pub fn AddOverlayDirtyRect(_ctx: &mut Context, this: u32, _lpRect: u32) -> DD {
        crate::ddraw::surface::add_overlay_dirty_rect(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_Blt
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

    // Wine: dlls/ddraw/surface.c ddraw_surface4_BltBatch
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

    // Wine: dlls/ddraw/surface.c ddraw_surface4_BltFast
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

    // Wine: dlls/ddraw/surface.c ddraw_surface4_DeleteAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn DeleteAttachedSurface(
        ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        lpDDSAttachedSurface: u32,
    ) -> DD {
        crate::ddraw::surface::delete_attached_surface(ctx, this, lpDDSAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_EnumAttachedSurfaces
    #[win32_derive::dllexport(nolock)]
    pub fn EnumAttachedSurfaces(
        ctx: &mut Context,
        this: u32,
        lpContext: u32,
        lpEnumSurfacesCallback: u32,
    ) -> DD {
        crate::ddraw::surface::enum_attached_surfaces(ctx, this, lpContext, lpEnumSurfacesCallback)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_EnumOverlayZOrders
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

    // Wine: dlls/ddraw/surface.c ddraw_surface4_Flip
    #[win32_derive::dllexport(nolock)]
    pub fn Flip(ctx: &mut Context, this: u32, lpDDSurfaceTargetOverride: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::flip(ctx, this, lpDDSurfaceTargetOverride)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn GetAttachedSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSCaps: u32,
        lplpDDAttachedSurface: u32,
    ) -> DD {
        crate::ddraw::surface::get_attached_surface(ctx, this, lpDDSCaps, lplpDDAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetBltStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetBltStatus(_ctx: &mut Context, this: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::get_blt_status(this, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDDSCaps: u32) -> DD {
        crate::ddraw::surface::get_caps(ctx, this, lpDDSCaps)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetClipper
    #[win32_derive::dllexport(nolock)]
    pub fn GetClipper(ctx: &mut Context, this: u32, lplpDDClipper: u32) -> DD {
        crate::ddraw::surface::get_clipper(ctx, this, lplpDDClipper)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetColorKey
    #[win32_derive::dllexport(nolock)]
    pub fn GetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::surface::get_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetDC
    #[win32_derive::dllexport(nolock)]
    pub fn GetDC(ctx: &mut Context, this: u32, lphDC: u32) -> DD {
        crate::ddraw::ddraw::get_dc(ctx, this, lphDC)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetFlipStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetFlipStatus(_ctx: &mut Context, this: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::get_flip_status(this, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetOverlayPosition
    #[win32_derive::dllexport(nolock)]
    pub fn GetOverlayPosition(ctx: &mut Context, this: u32, lplX: u32, lplY: u32) -> DD {
        crate::ddraw::surface::get_overlay_position(ctx, this, lplX, lplY)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetPalette
    #[win32_derive::dllexport(nolock)]
    pub fn GetPalette(ctx: &mut Context, this: u32, lplpDDPalette: u32) -> DD {
        crate::ddraw::surface::get_palette(ctx, this, lplpDDPalette)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetPixelFormat
    #[win32_derive::dllexport(nolock)]
    pub fn GetPixelFormat(ctx: &mut Context, this: u32, lpDDPixelFormat: u32) -> DD {
        crate::ddraw::surface::get_pixel_format(ctx, this, lpDDPixelFormat)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetSurfaceDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetSurfaceDesc(ctx: &mut Context, this: u32, lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::surface::get_surface_desc(ctx, this, lpDDSurfaceDesc)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_Initialize
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(_ctx: &mut Context, this: u32, _lpDD: u32, _lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::surface::initialize(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_IsLost
    #[win32_derive::dllexport(nolock)]
    pub fn IsLost(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::is_lost(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_Lock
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

    // Wine: dlls/ddraw/surface.c ddraw_surface4_ReleaseDC
    #[win32_derive::dllexport(nolock)]
    pub fn ReleaseDC(ctx: &mut Context, this: u32, hDC: u32) -> DD {
        crate::ddraw::ddraw::release_dc(ctx, this, crate::gdi32::HDC::from_raw(hDC))
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_Restore
    #[win32_derive::dllexport(nolock)]
    pub fn Restore(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::restore(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_SetClipper
    #[win32_derive::dllexport(nolock)]
    pub fn SetClipper(_ctx: &mut Context, this: u32, lpDDClipper: u32) -> DD {
        crate::ddraw::surface::set_clipper(this, lpDDClipper)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_SetColorKey
    #[win32_derive::dllexport(nolock)]
    pub fn SetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::surface::set_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_SetOverlayPosition
    #[win32_derive::dllexport(nolock)]
    pub fn SetOverlayPosition(_ctx: &mut Context, this: u32, lX: u32, lY: u32) -> DD {
        crate::ddraw::surface::set_overlay_position(this, lX as i32, lY as i32)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_SetPalette
    #[win32_derive::dllexport(nolock)]
    pub fn SetPalette(ctx: &mut Context, this: u32, lpDDPalette: u32) -> DD {
        crate::ddraw::surface::set_palette(ctx, this, lpDDPalette)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_Unlock
    #[win32_derive::dllexport(nolock)]
    pub fn Unlock(ctx: &mut Context, this: u32, _lpRect: u32) -> DD {
        crate::ddraw::surface::unlock(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_UpdateOverlay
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

    // Wine: dlls/ddraw/surface.c ddraw_surface4_UpdateOverlayDisplay
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlayDisplay(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::update_overlay_display(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_UpdateOverlayZOrder
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlayZOrder(
        _ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        _lpDDSReference: u32,
    ) -> DD {
        crate::ddraw::surface::update_overlay_z_order(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetDDInterface
    #[win32_derive::dllexport(nolock)]
    pub fn GetDDInterface(ctx: &mut Context, this: u32, lplpDD: u32) -> DD {
        crate::ddraw::surface::get_dd_interface(ctx, this, lplpDD)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_PageLock
    #[win32_derive::dllexport(nolock)]
    pub fn PageLock(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::page_lock(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_PageUnlock
    #[win32_derive::dllexport(nolock)]
    pub fn PageUnlock(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::page_lock(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_SetSurfaceDesc
    #[win32_derive::dllexport(nolock)]
    pub fn SetSurfaceDesc(ctx: &mut Context, this: u32, lpDDSD: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::set_surface_desc(ctx, this, lpDDSD, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_SetPrivateData
    #[win32_derive::dllexport(nolock)]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        guidTag: u32,
        lpData: u32,
        cbSize: u32,
        dwFlags: u32,
    ) -> DD {
        crate::ddraw::surface::set_private_data(ctx, this, guidTag, lpData, cbSize, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetPrivateData
    #[win32_derive::dllexport(nolock)]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        guidTag: u32,
        lpBuffer: u32,
        lpcbBufferSize: u32,
    ) -> DD {
        crate::ddraw::surface::get_private_data(ctx, this, guidTag, lpBuffer, lpcbBufferSize)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_FreePrivateData
    #[win32_derive::dllexport(nolock)]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, guidTag: u32) -> DD {
        crate::ddraw::surface::free_private_data(ctx, this, guidTag)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_GetUniquenessValue
    #[win32_derive::dllexport(nolock)]
    pub fn GetUniquenessValue(ctx: &mut Context, this: u32, lpValue: u32) -> DD {
        crate::ddraw::surface::get_uniqueness_value(ctx, this, lpValue)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface4_ChangeUniquenessValue
    #[win32_derive::dllexport(nolock)]
    pub fn ChangeUniquenessValue(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::change_uniqueness_value(this)
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, "ddraw", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }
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

    // Wine: dlls/ddraw/surface.c ddraw_surface7_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> DD {
        crate::ddraw::ddraw::surface_query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::surface_addref(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::release_surface_notify(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_AddAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn AddAttachedSurface(ctx: &mut Context, this: u32, lpDDSAttachedSurface: u32) -> DD {
        crate::ddraw::surface::add_attached_surface(ctx, this, lpDDSAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_AddOverlayDirtyRect
    #[win32_derive::dllexport(nolock)]
    pub fn AddOverlayDirtyRect(_ctx: &mut Context, this: u32, _lpRect: u32) -> DD {
        crate::ddraw::surface::add_overlay_dirty_rect(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_Blt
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

    // Wine: dlls/ddraw/surface.c ddraw_surface7_BltBatch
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

    // Wine: dlls/ddraw/surface.c ddraw_surface7_BltFast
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

    // Wine: dlls/ddraw/surface.c ddraw_surface7_DeleteAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn DeleteAttachedSurface(
        ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        lpDDSAttachedSurface: u32,
    ) -> DD {
        crate::ddraw::surface::delete_attached_surface(ctx, this, lpDDSAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_EnumAttachedSurfaces
    #[win32_derive::dllexport(nolock)]
    pub fn EnumAttachedSurfaces(
        ctx: &mut Context,
        this: u32,
        lpContext: u32,
        lpEnumSurfacesCallback: u32,
    ) -> DD {
        crate::ddraw::surface::enum_attached_surfaces(ctx, this, lpContext, lpEnumSurfacesCallback)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_EnumOverlayZOrders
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

    // Wine: dlls/ddraw/surface.c ddraw_surface7_Flip
    #[win32_derive::dllexport(nolock)]
    pub fn Flip(ctx: &mut Context, this: u32, lpDDSurfaceTargetOverride: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::flip(ctx, this, lpDDSurfaceTargetOverride)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetAttachedSurface
    #[win32_derive::dllexport(nolock)]
    pub fn GetAttachedSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSCaps: u32,
        lplpDDAttachedSurface: u32,
    ) -> DD {
        crate::ddraw::surface::get_attached_surface(ctx, this, lpDDSCaps, lplpDDAttachedSurface)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetBltStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetBltStatus(_ctx: &mut Context, this: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::get_blt_status(this, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDDSCaps: u32) -> DD {
        crate::ddraw::surface::get_caps(ctx, this, lpDDSCaps)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetClipper
    #[win32_derive::dllexport(nolock)]
    pub fn GetClipper(ctx: &mut Context, this: u32, lplpDDClipper: u32) -> DD {
        crate::ddraw::surface::get_clipper(ctx, this, lplpDDClipper)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetColorKey
    #[win32_derive::dllexport(nolock)]
    pub fn GetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::surface::get_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetDC
    #[win32_derive::dllexport(nolock)]
    pub fn GetDC(ctx: &mut Context, this: u32, lphDC: u32) -> DD {
        crate::ddraw::ddraw::get_dc(ctx, this, lphDC)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetFlipStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetFlipStatus(_ctx: &mut Context, this: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::get_flip_status(this, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetOverlayPosition
    #[win32_derive::dllexport(nolock)]
    pub fn GetOverlayPosition(ctx: &mut Context, this: u32, lplX: u32, lplY: u32) -> DD {
        crate::ddraw::surface::get_overlay_position(ctx, this, lplX, lplY)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetPalette
    #[win32_derive::dllexport(nolock)]
    pub fn GetPalette(ctx: &mut Context, this: u32, lplpDDPalette: u32) -> DD {
        crate::ddraw::surface::get_palette(ctx, this, lplpDDPalette)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetPixelFormat
    #[win32_derive::dllexport(nolock)]
    pub fn GetPixelFormat(ctx: &mut Context, this: u32, lpDDPixelFormat: u32) -> DD {
        crate::ddraw::surface::get_pixel_format(ctx, this, lpDDPixelFormat)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetSurfaceDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetSurfaceDesc(ctx: &mut Context, this: u32, lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::surface::get_surface_desc(ctx, this, lpDDSurfaceDesc)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_Initialize
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(_ctx: &mut Context, this: u32, _lpDD: u32, _lpDDSurfaceDesc: u32) -> DD {
        crate::ddraw::surface::initialize(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_IsLost
    #[win32_derive::dllexport(nolock)]
    pub fn IsLost(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::is_lost(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_Lock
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

    // Wine: dlls/ddraw/surface.c ddraw_surface7_ReleaseDC
    #[win32_derive::dllexport(nolock)]
    pub fn ReleaseDC(ctx: &mut Context, this: u32, hDC: u32) -> DD {
        crate::ddraw::ddraw::release_dc(ctx, this, crate::gdi32::HDC::from_raw(hDC))
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_Restore
    #[win32_derive::dllexport(nolock)]
    pub fn Restore(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::restore(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_SetClipper
    #[win32_derive::dllexport(nolock)]
    pub fn SetClipper(_ctx: &mut Context, this: u32, lpDDClipper: u32) -> DD {
        crate::ddraw::surface::set_clipper(this, lpDDClipper)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_SetColorKey
    #[win32_derive::dllexport(nolock)]
    pub fn SetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::surface::set_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_SetOverlayPosition
    #[win32_derive::dllexport(nolock)]
    pub fn SetOverlayPosition(_ctx: &mut Context, this: u32, lX: u32, lY: u32) -> DD {
        crate::ddraw::surface::set_overlay_position(this, lX as i32, lY as i32)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_SetPalette
    #[win32_derive::dllexport(nolock)]
    pub fn SetPalette(ctx: &mut Context, this: u32, lpDDPalette: u32) -> DD {
        crate::ddraw::surface::set_palette(ctx, this, lpDDPalette)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_Unlock
    #[win32_derive::dllexport(nolock)]
    pub fn Unlock(ctx: &mut Context, this: u32, _lpRect: u32) -> DD {
        crate::ddraw::surface::unlock(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_UpdateOverlay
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

    // Wine: dlls/ddraw/surface.c ddraw_surface7_UpdateOverlayDisplay
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlayDisplay(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::update_overlay_display(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_UpdateOverlayZOrder
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateOverlayZOrder(
        _ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        _lpDDSReference: u32,
    ) -> DD {
        crate::ddraw::surface::update_overlay_z_order(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetDDInterface
    #[win32_derive::dllexport(nolock)]
    pub fn GetDDInterface(ctx: &mut Context, this: u32, lplpDD: u32) -> DD {
        crate::ddraw::surface::get_dd_interface(ctx, this, lplpDD)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_PageLock
    #[win32_derive::dllexport(nolock)]
    pub fn PageLock(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::page_lock(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_PageUnlock
    #[win32_derive::dllexport(nolock)]
    pub fn PageUnlock(_ctx: &mut Context, this: u32, _dwFlags: u32) -> DD {
        crate::ddraw::surface::page_lock(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_SetSurfaceDesc
    #[win32_derive::dllexport(nolock)]
    pub fn SetSurfaceDesc(ctx: &mut Context, this: u32, lpDDSD: u32, dwFlags: u32) -> DD {
        crate::ddraw::surface::set_surface_desc(ctx, this, lpDDSD, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_SetPrivateData
    #[win32_derive::dllexport(nolock)]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        guidTag: u32,
        lpData: u32,
        cbSize: u32,
        dwFlags: u32,
    ) -> DD {
        crate::ddraw::surface::set_private_data(ctx, this, guidTag, lpData, cbSize, dwFlags)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetPrivateData
    #[win32_derive::dllexport(nolock)]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        guidTag: u32,
        lpBuffer: u32,
        lpcbBufferSize: u32,
    ) -> DD {
        crate::ddraw::surface::get_private_data(ctx, this, guidTag, lpBuffer, lpcbBufferSize)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_FreePrivateData
    #[win32_derive::dllexport(nolock)]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, guidTag: u32) -> DD {
        crate::ddraw::surface::free_private_data(ctx, this, guidTag)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetUniquenessValue
    #[win32_derive::dllexport(nolock)]
    pub fn GetUniquenessValue(ctx: &mut Context, this: u32, lpValue: u32) -> DD {
        crate::ddraw::surface::get_uniqueness_value(ctx, this, lpValue)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_ChangeUniquenessValue
    #[win32_derive::dllexport(nolock)]
    pub fn ChangeUniquenessValue(_ctx: &mut Context, this: u32) -> DD {
        crate::ddraw::surface::change_uniqueness_value(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_SetPriority
    #[win32_derive::dllexport(nolock)]
    pub fn SetPriority(_ctx: &mut Context, this: u32, dwPriority: u32) -> DD {
        crate::ddraw::surface::set_priority(this, dwPriority)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetPriority
    #[win32_derive::dllexport(nolock)]
    pub fn GetPriority(ctx: &mut Context, this: u32, lpdwPriority: u32) -> DD {
        crate::ddraw::surface::get_priority(ctx, this, lpdwPriority)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_SetLOD
    #[win32_derive::dllexport(nolock)]
    pub fn SetLOD(_ctx: &mut Context, this: u32, dwMaxLOD: u32) -> DD {
        crate::ddraw::surface::set_lod(this, dwMaxLOD)
    }

    // Wine: dlls/ddraw/surface.c ddraw_surface7_GetLOD
    #[win32_derive::dllexport(nolock)]
    pub fn GetLOD(ctx: &mut Context, this: u32, lpdwMaxLOD: u32) -> DD {
        crate::ddraw::surface::get_lod(ctx, this, lpdwMaxLOD)
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, "ddraw", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }
}

pub mod IDirectDrawGammaControl {
    use super::*;

    com_methods!(
        "IDirectDrawGammaControl",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetGammaRamp",
            "SetGammaRamp",
        ]
    );

    // Wine: dlls/ddraw/surface.c ddraw_gamma_control_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> DD {
        crate::ddraw::ddraw::surface_query_interface(ctx, this, riid, ppvObject)
    }

    // Wine: dlls/ddraw/surface.c ddraw_gamma_control_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::surface_addref(this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_gamma_control_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        crate::ddraw::ddraw::release_surface_notify(ctx, this)
    }

    // Wine: dlls/ddraw/surface.c ddraw_gamma_control_GetGammaRamp
    #[win32_derive::dllexport(nolock)]
    pub fn GetGammaRamp(ctx: &mut Context, this: u32, _dwFlags: u32, lpRampData: u32) -> DD {
        crate::ddraw::surface::get_gamma_ramp(ctx, this, lpRampData)
    }

    // Wine: dlls/ddraw/surface.c ddraw_gamma_control_SetGammaRamp
    #[win32_derive::dllexport(nolock)]
    pub fn SetGammaRamp(ctx: &mut Context, this: u32, _dwFlags: u32, lpRampData: u32) -> DD {
        crate::ddraw::surface::set_gamma_ramp(ctx, this, lpRampData)
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, "ddraw", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }
}
