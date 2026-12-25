//! The d3d8 interfaces' methods over d3d9's objects (see mod.rs). The interfaces' layouts and
//! argument counts were generated from Wine's include/d3d8.h (deusex-web hitmanbm/gen_com.py);
//! the bodies are written by hand. Most forward to the d3d9 method of the same object, and the
//! ones that differ from d3d9 cite Wine's dlls/d3d8.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case, unused_variables, clippy::too_many_arguments)]

use runtime::Context;

use super::*;
use crate::d3d9;

/// IDirect3D8: 16 methods.
pub mod IDirect3D8 {
    use super::*;

    crate::com::com_methods!(
        "IDirect3D8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "RegisterSoftwareDevice",
            "GetAdapterCount",
            "GetAdapterIdentifier",
            "GetAdapterModeCount",
            "EnumAdapterModes",
            "GetAdapterDisplayMode",
            "CheckDeviceType",
            "CheckDeviceFormat",
            "CheckDeviceMultiSampleType",
            "CheckDepthStencilMatch",
            "GetDeviceCaps",
            "GetAdapterMonitor",
            "CreateDevice",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        crate::com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d8/directx.c d3d8_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3D8::QueryInterface");
        qi(ctx, this, riid, ppvObject, "IDirect3D8", &[])
    }

    /// ULONG ()
    // Wine: dlls/d3d8/directx.c d3d8_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3D8::AddRef");
        d3d9::addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d8/directx.c d3d8_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3D8::Release");
        d3d9::release(ctx, this)
    }

    /// HRESULT (void * pInitializeFunction)
    #[win32_derive::dllexport]
    pub fn RegisterSoftwareDevice(ctx: &mut Context, this: u32, pInitializeFunction: u32) -> u32 {
        note("IDirect3D8::RegisterSoftwareDevice");
        // Wine: d3d8_RegisterSoftwareDevice (wined3d_register_software_device: a FIXME, D3D_OK).
        crate::faked::faked!(
            "d3d8",
            "IDirect3D8::RegisterSoftwareDevice: no software devices (ignored)"
        );
        S_OK
    }

    /// UINT ()
    // Wine: dlls/d3d8/directx.c d3d8_GetAdapterCount
    #[win32_derive::dllexport]
    pub fn GetAdapterCount(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3D8::GetAdapterCount");
        d3d9::IDirect3D9::GetAdapterCount(ctx, this)
    }

    /// HRESULT (UINT  Adapter; DWORD  Flags; D3DADAPTER_IDENTIFIER8 * pIdentifier)
    #[win32_derive::dllexport]
    pub fn GetAdapterIdentifier(
        ctx: &mut Context,
        this: u32,
        Adapter: u32,
        Flags: u32,
        pIdentifier: u32,
    ) -> u32 {
        note("IDirect3D8::GetAdapterIdentifier");
        // Wine: d3d8_GetAdapterIdentifier. D3DADAPTER_IDENTIFIER8 lacks d3d9's DeviceName.
        if pIdentifier == 0 {
            return D3DERR_INVALIDCALL;
        }
        let s = Scratch::new(ctx, translate::ADAPTER_IDENTIFIER9_SIZE as u32);
        let hr = d3d9::IDirect3D9::GetAdapterIdentifier(ctx, this, Adapter, Flags, s.addr);
        if hr == S_OK {
            let id9 = s.read(ctx, translate::ADAPTER_IDENTIFIER9_SIZE);
            write_bytes(ctx, pIdentifier, &translate::adapter_identifier_8(&id9));
        }
        s.free(ctx);
        hr
    }

    /// UINT (UINT  Adapter)
    #[win32_derive::dllexport]
    pub fn GetAdapterModeCount(ctx: &mut Context, this: u32, Adapter: u32) -> u32 {
        note("IDirect3D8::GetAdapterModeCount");
        // Wine: d3d8_GetAdapterModeCount: every mode of every format (WINED3DFMT_UNKNOWN).
        MODE_FORMATS
            .iter()
            .map(|&f| d3d9::IDirect3D9::GetAdapterModeCount(ctx, this, Adapter, f))
            .sum()
    }

    /// HRESULT (UINT  Adapter; UINT  Mode; D3DDISPLAYMODE * pMode)
    #[win32_derive::dllexport]
    pub fn EnumAdapterModes(
        ctx: &mut Context,
        this: u32,
        Adapter: u32,
        Mode: u32,
        pMode: u32,
    ) -> u32 {
        note("IDirect3D8::EnumAdapterModes");
        // Wine: d3d8_EnumAdapterModes (wined3d_output_get_mode with WINED3DFMT_UNKNOWN): the
        // modes of all formats, one format's after another's.
        let mut i = Mode;
        for &f in MODE_FORMATS {
            let n = d3d9::IDirect3D9::GetAdapterModeCount(ctx, this, Adapter, f);
            if i < n {
                return d3d9::IDirect3D9::EnumAdapterModes(ctx, this, Adapter, f, i, pMode);
            }
            i = i.saturating_sub(n);
        }
        D3DERR_INVALIDCALL
    }

    /// HRESULT (UINT  Adapter; D3DDISPLAYMODE * pMode)
    // Wine: dlls/d3d8/directx.c d3d8_GetAdapterDisplayMode
    #[win32_derive::dllexport]
    pub fn GetAdapterDisplayMode(ctx: &mut Context, this: u32, Adapter: u32, pMode: u32) -> u32 {
        note("IDirect3D8::GetAdapterDisplayMode");
        d3d9::IDirect3D9::GetAdapterDisplayMode(ctx, this, Adapter, pMode)
    }

    /// HRESULT (UINT  Adapter; D3DDEVTYPE  CheckType; D3DFORMAT  DisplayFormat; D3DFORMAT  BackBufferFormat; BOOL  Windowed)
    // Wine: dlls/d3d8/directx.c d3d8_CheckDeviceType
    #[win32_derive::dllexport]
    pub fn CheckDeviceType(
        ctx: &mut Context,
        this: u32,
        Adapter: u32,
        CheckType: u32,
        DisplayFormat: u32,
        BackBufferFormat: u32,
        Windowed: u32,
    ) -> u32 {
        note("IDirect3D8::CheckDeviceType");
        // Wine: dlls/d3d8/directx.c d3d8_CheckDeviceType: unlike D3D9, D3D8 does not allow
        // arbitrary format conversion in windowed mode; BackBufferFormat must match DisplayFormat
        // (or its alpha sibling, or UNKNOWN when windowed).
        if Adapter != 0 {
            return D3DERR_INVALIDCALL;
        }
        const D3DFMT_A8R8G8B8: u32 = 21;
        const D3DFMT_X8R8G8B8: u32 = 22;
        const D3DFMT_R5G6B5: u32 = 23;
        const D3DFMT_X1R5G5B5: u32 = 24;
        const D3DFMT_A1R5G5B5: u32 = 25;
        // Wine: dlls/d3d8/directx.c d3d8_CheckDeviceType, dlls/d3d8/tests/device.c
        // test_display_formats: unlike D3D9, D3D8 does not allow format conversion or
        // D3DFMT_UNKNOWN back buffers even in windowed mode; BackBufferFormat must match
        // DisplayFormat or its alpha sibling.
        let allowed = match DisplayFormat {
            D3DFMT_X8R8G8B8 => {
                BackBufferFormat == D3DFMT_X8R8G8B8 || BackBufferFormat == D3DFMT_A8R8G8B8
            }
            D3DFMT_R5G6B5 => BackBufferFormat == D3DFMT_R5G6B5,
            D3DFMT_X1R5G5B5 => {
                BackBufferFormat == D3DFMT_X1R5G5B5 || BackBufferFormat == D3DFMT_A1R5G5B5
            }
            _ => false,
        };
        if !allowed {
            return d3d9::D3DERR_NOTAVAILABLE;
        }
        d3d9::IDirect3D9::CheckDeviceType(
            ctx,
            this,
            Adapter,
            CheckType,
            DisplayFormat,
            BackBufferFormat,
            Windowed,
        )
    }

    /// HRESULT (UINT  Adapter; D3DDEVTYPE  DeviceType; D3DFORMAT  AdapterFormat; DWORD  Usage; D3DRESOURCETYPE  RType; D3DFORMAT  CheckFormat)
    // Wine: dlls/d3d8/directx.c d3d8_CheckDeviceFormat
    #[win32_derive::dllexport]
    pub fn CheckDeviceFormat(
        ctx: &mut Context,
        this: u32,
        Adapter: u32,
        DeviceType: u32,
        AdapterFormat: u32,
        Usage: u32,
        RType: u32,
        CheckFormat: u32,
    ) -> u32 {
        note("IDirect3D8::CheckDeviceFormat");
        d3d9::IDirect3D9::CheckDeviceFormat(
            ctx,
            this,
            Adapter,
            DeviceType,
            AdapterFormat,
            Usage,
            RType,
            CheckFormat,
        )
    }

    /// HRESULT (UINT  Adapter; D3DDEVTYPE  DeviceType; D3DFORMAT  SurfaceFormat; BOOL  Windowed; D3DMULTISAMPLE_TYPE  MultiSampleType)
    // Wine: dlls/d3d8/directx.c d3d8_CheckDeviceMultiSampleType
    #[win32_derive::dllexport]
    pub fn CheckDeviceMultiSampleType(
        ctx: &mut Context,
        this: u32,
        Adapter: u32,
        DeviceType: u32,
        SurfaceFormat: u32,
        Windowed: u32,
        MultiSampleType: u32,
    ) -> u32 {
        note("IDirect3D8::CheckDeviceMultiSampleType");
        // d3d8 has no quality levels (d3d9's pQualityLevels).
        d3d9::IDirect3D9::CheckDeviceMultiSampleType(
            ctx,
            this,
            Adapter,
            DeviceType,
            SurfaceFormat,
            Windowed,
            MultiSampleType,
            0,
        )
    }

    /// HRESULT (UINT  Adapter; D3DDEVTYPE  DeviceType; D3DFORMAT  AdapterFormat; D3DFORMAT  RenderTargetFormat; D3DFORMAT  DepthStencilFormat)
    // Wine: dlls/d3d8/directx.c d3d8_CheckDepthStencilMatch
    #[win32_derive::dllexport]
    pub fn CheckDepthStencilMatch(
        ctx: &mut Context,
        this: u32,
        Adapter: u32,
        DeviceType: u32,
        AdapterFormat: u32,
        RenderTargetFormat: u32,
        DepthStencilFormat: u32,
    ) -> u32 {
        note("IDirect3D8::CheckDepthStencilMatch");
        d3d9::IDirect3D9::CheckDepthStencilMatch(
            ctx,
            this,
            Adapter,
            DeviceType,
            AdapterFormat,
            RenderTargetFormat,
            DepthStencilFormat,
        )
    }

    /// HRESULT (UINT  Adapter; D3DDEVTYPE  DeviceType; D3DCAPS8 * pCaps)
    #[win32_derive::dllexport]
    pub fn GetDeviceCaps(
        ctx: &mut Context,
        this: u32,
        Adapter: u32,
        DeviceType: u32,
        pCaps: u32,
    ) -> u32 {
        note("IDirect3D8::GetDeviceCaps");
        // Wine: d3d8_GetDeviceCaps, d3dcaps_from_wined3dcaps.
        if pCaps == 0 {
            return D3DERR_INVALIDCALL;
        }
        device_caps(ctx, pCaps, |ctx, p| {
            d3d9::IDirect3D9::GetDeviceCaps(ctx, this, Adapter, DeviceType, p)
        })
    }

    /// HMONITOR (UINT  Adapter)
    // Wine: dlls/d3d8/directx.c d3d8_GetAdapterMonitor
    #[win32_derive::dllexport]
    pub fn GetAdapterMonitor(ctx: &mut Context, this: u32, Adapter: u32) -> u32 {
        note("IDirect3D8::GetAdapterMonitor");
        d3d9::IDirect3D9::GetAdapterMonitor(ctx, this, Adapter)
    }

    /// HRESULT (UINT  Adapter; D3DDEVTYPE  DeviceType; HWND  hFocusWindow; DWORD  BehaviorFlags; D3DPRESENT_PARAMETERS * pPresentationParameters; struct IDirect3DDevice8 ** ppReturnedDeviceInterface)
    // Wine: dlls/d3d8/directx.c d3d8_CreateDevice
    #[win32_derive::dllexport]
    pub fn CreateDevice(
        ctx: &mut Context,
        this: u32,
        Adapter: u32,
        DeviceType: u32,
        hFocusWindow: u32,
        BehaviorFlags: u32,
        pPresentationParameters: u32,
        ppReturnedDeviceInterface: u32,
    ) -> u32 {
        note("IDirect3D8::CreateDevice");
        create_device(
            ctx,
            this,
            Adapter,
            DeviceType,
            hFocusWindow,
            BehaviorFlags,
            pPresentationParameters,
            ppReturnedDeviceInterface,
        )
    }
}

/// IDirect3DDevice8: 97 methods.
pub mod IDirect3DDevice8 {
    use super::*;

    crate::com::com_methods!(
        "IDirect3DDevice8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "TestCooperativeLevel",
            "GetAvailableTextureMem",
            "ResourceManagerDiscardBytes",
            "GetDirect3D",
            "GetDeviceCaps",
            "GetDisplayMode",
            "GetCreationParameters",
            "SetCursorProperties",
            "SetCursorPosition",
            "ShowCursor",
            "CreateAdditionalSwapChain",
            "Reset",
            "Present",
            "GetBackBuffer",
            "GetRasterStatus",
            "SetGammaRamp",
            "GetGammaRamp",
            "CreateTexture",
            "CreateVolumeTexture",
            "CreateCubeTexture",
            "CreateVertexBuffer",
            "CreateIndexBuffer",
            "CreateRenderTarget",
            "CreateDepthStencilSurface",
            "CreateImageSurface",
            "CopyRects",
            "UpdateTexture",
            "GetFrontBuffer",
            "SetRenderTarget",
            "GetRenderTarget",
            "GetDepthStencilSurface",
            "BeginScene",
            "EndScene",
            "Clear",
            "SetTransform",
            "GetTransform",
            "MultiplyTransform",
            "SetViewport",
            "GetViewport",
            "SetMaterial",
            "GetMaterial",
            "SetLight",
            "GetLight",
            "LightEnable",
            "GetLightEnable",
            "SetClipPlane",
            "GetClipPlane",
            "SetRenderState",
            "GetRenderState",
            "BeginStateBlock",
            "EndStateBlock",
            "ApplyStateBlock",
            "CaptureStateBlock",
            "DeleteStateBlock",
            "CreateStateBlock",
            "SetClipStatus",
            "GetClipStatus",
            "GetTexture",
            "SetTexture",
            "GetTextureStageState",
            "SetTextureStageState",
            "ValidateDevice",
            "GetInfo",
            "SetPaletteEntries",
            "GetPaletteEntries",
            "SetCurrentTexturePalette",
            "GetCurrentTexturePalette",
            "DrawPrimitive",
            "DrawIndexedPrimitive",
            "DrawPrimitiveUP",
            "DrawIndexedPrimitiveUP",
            "ProcessVertices",
            "CreateVertexShader",
            "SetVertexShader",
            "GetVertexShader",
            "DeleteVertexShader",
            "SetVertexShaderConstant",
            "GetVertexShaderConstant",
            "GetVertexShaderDeclaration",
            "GetVertexShaderFunction",
            "SetStreamSource",
            "GetStreamSource",
            "SetIndices",
            "GetIndices",
            "CreatePixelShader",
            "SetPixelShader",
            "GetPixelShader",
            "DeletePixelShader",
            "SetPixelShaderConstant",
            "GetPixelShaderConstant",
            "GetPixelShaderFunction",
            "DrawRectPatch",
            "DrawTriPatch",
            "DeletePatch",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        crate::com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d8/device.c d3d8_device_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DDevice8::QueryInterface");
        qi(ctx, this, riid, ppvObject, "IDirect3DDevice8", &[])
    }

    /// ULONG ()
    // Wine: dlls/d3d8/device.c d3d8_device_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice8::AddRef");
        d3d9::addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d8/device.c d3d8_device_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice8::Release");
        release_device(ctx, this)
    }

    /// HRESULT ()
    // Wine: dlls/d3d8/device.c d3d8_device_TestCooperativeLevel
    #[win32_derive::dllexport]
    pub fn TestCooperativeLevel(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice8::TestCooperativeLevel");
        d3d9::IDirect3DDevice9::TestCooperativeLevel(ctx, this)
    }

    /// UINT ()
    // Wine: dlls/d3d8/device.c d3d8_device_GetAvailableTextureMem
    #[win32_derive::dllexport]
    pub fn GetAvailableTextureMem(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice8::GetAvailableTextureMem");
        d3d9::IDirect3DDevice9::GetAvailableTextureMem(ctx, this)
    }

    /// HRESULT (DWORD  Bytes)
    #[win32_derive::dllexport]
    pub fn ResourceManagerDiscardBytes(ctx: &mut Context, this: u32, Bytes: u32) -> u32 {
        note("IDirect3DDevice8::ResourceManagerDiscardBytes");
        // Wine: d3d8_device_ResourceManagerDiscardBytes: the byte count is ignored (a FIXME), all
        // managed resources are evicted.
        if Bytes != 0 {
            crate::faked::faked!(kind: "flag", "d3d8", "ResourceManagerDiscardBytes: byte count ignored (all evicted)");
        }
        d3d9::IDirect3DDevice9::EvictManagedResources(ctx, this)
    }

    /// HRESULT (IDirect3D8 ** ppD3D8)
    #[win32_derive::dllexport]
    pub fn GetDirect3D(ctx: &mut Context, this: u32, ppD3D8: u32) -> u32 {
        note("IDirect3DDevice8::GetDirect3D");
        // Wine: d3d8_device_GetDirect3D.
        if ppD3D8 == 0 {
            return D3DERR_INVALIDCALL;
        }
        let d3d = d3d9::lock().d3d;
        d3d9::addref(d3d);
        ctx.memory.write::<u32>(ppD3D8, d3d);
        S_OK
    }

    /// HRESULT (D3DCAPS8 * pCaps)
    #[win32_derive::dllexport]
    pub fn GetDeviceCaps(ctx: &mut Context, this: u32, pCaps: u32) -> u32 {
        note("IDirect3DDevice8::GetDeviceCaps");
        // Wine: d3d8_device_GetDeviceCaps.
        if pCaps == 0 {
            return D3DERR_INVALIDCALL;
        }
        device_caps(ctx, pCaps, |ctx, p| {
            d3d9::IDirect3DDevice9::GetDeviceCaps(ctx, this, p)
        })
    }

    /// HRESULT (D3DDISPLAYMODE * pMode)
    // Wine: dlls/d3d8/device.c d3d8_device_GetDisplayMode
    #[win32_derive::dllexport]
    pub fn GetDisplayMode(ctx: &mut Context, this: u32, pMode: u32) -> u32 {
        note("IDirect3DDevice8::GetDisplayMode");
        d3d9::IDirect3DDevice9::GetDisplayMode(ctx, this, 0, pMode)
    }

    /// HRESULT (D3DDEVICE_CREATION_PARAMETERS  * pParameters)
    // Wine: dlls/d3d8/device.c d3d8_device_GetCreationParameters
    #[win32_derive::dllexport]
    pub fn GetCreationParameters(ctx: &mut Context, this: u32, pParameters: u32) -> u32 {
        note("IDirect3DDevice8::GetCreationParameters");
        d3d9::IDirect3DDevice9::GetCreationParameters(ctx, this, pParameters)
    }

    /// HRESULT (UINT  XHotSpot; UINT  YHotSpot; IDirect3DSurface8 * pCursorBitmap)
    #[win32_derive::dllexport]
    pub fn SetCursorProperties(
        ctx: &mut Context,
        this: u32,
        XHotSpot: u32,
        YHotSpot: u32,
        pCursorBitmap: u32,
    ) -> u32 {
        note("IDirect3DDevice8::SetCursorProperties");
        // Wine: d3d8_device_SetCursorProperties: no bitmap is D3DERR_INVALIDCALL.
        if pCursorBitmap == 0 {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::SetCursorProperties(ctx, this, XHotSpot, YHotSpot, pCursorBitmap)
    }

    /// void (UINT  XScreenSpace; UINT  YScreenSpace; DWORD  Flags)
    // Wine: dlls/d3d8/device.c d3d8_device_SetCursorPosition
    #[win32_derive::dllexport]
    pub fn SetCursorPosition(
        ctx: &mut Context,
        this: u32,
        XScreenSpace: u32,
        YScreenSpace: u32,
        Flags: u32,
    ) -> u32 {
        note("IDirect3DDevice8::SetCursorPosition");
        d3d9::IDirect3DDevice9::SetCursorPosition(ctx, this, XScreenSpace, YScreenSpace, Flags);
        0
    }

    /// BOOL (BOOL  bShow)
    // Wine: dlls/d3d8/device.c d3d8_device_ShowCursor
    #[win32_derive::dllexport]
    pub fn ShowCursor(ctx: &mut Context, this: u32, bShow: u32) -> u32 {
        note("IDirect3DDevice8::ShowCursor");
        d3d9::IDirect3DDevice9::ShowCursor(ctx, this, bShow)
    }

    /// HRESULT (D3DPRESENT_PARAMETERS * pPresentationParameters; IDirect3DSwapChain8 ** pSwapChain)
    #[win32_derive::dllexport]
    pub fn CreateAdditionalSwapChain(
        ctx: &mut Context,
        this: u32,
        pPresentationParameters: u32,
        pSwapChain: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CreateAdditionalSwapChain");
        // Wine: d3d8_device_CreateAdditionalSwapChain: windowed only, d3d8's present parameters
        // checked and written back.
        if pPresentationParameters == 0 || pSwapChain == 0 {
            return D3DERR_INVALIDCALL;
        }
        let p: [u32; 13] = ctx.memory.read(pPresentationParameters);
        if p[7] == 0 || d3d9::lock().present_params[8] == 0 || !translate::present_params_valid(&p)
        {
            return D3DERR_INVALIDCALL;
        }
        with_present_params(ctx, pPresentationParameters, false, |ctx, pp9| {
            d3d9::IDirect3DDevice9::CreateAdditionalSwapChain(ctx, this, pp9, pSwapChain)
        })
    }

    /// HRESULT (D3DPRESENT_PARAMETERS * pPresentationParameters)
    #[win32_derive::dllexport]
    pub fn Reset(ctx: &mut Context, this: u32, pPresentationParameters: u32) -> u32 {
        note("IDirect3DDevice8::Reset");
        // Wine: d3d8_device_Reset.
        if pPresentationParameters == 0 {
            return D3DERR_INVALIDCALL;
        }
        let p: [u32; 13] = ctx.memory.read(pPresentationParameters);
        if !translate::present_params_valid(&p) {
            return D3DERR_INVALIDCALL;
        }
        let hr = with_present_params(ctx, pPresentationParameters, true, |ctx, pp9| {
            d3d9::IDirect3DDevice9::Reset(ctx, this, pp9)
        });
        if hr == S_OK {
            d3d8_defaults();
        }
        hr
    }

    /// HRESULT (const RECT *src_rect; const RECT *dst_rect; HWND dst_window_override; const RGNDATA *dirty_region)
    // Wine: dlls/d3d8/device.c d3d8_device_Present
    #[win32_derive::dllexport]
    pub fn Present(
        ctx: &mut Context,
        this: u32,
        src_rect: u32,
        dst_rect: u32,
        dst_window_override: u32,
        dirty_region: u32,
    ) -> u32 {
        note("IDirect3DDevice8::Present");
        // Wine: dlls/d3d8/tests/device.c test_destroyed_window: presenting to a destroyed window
        // returns D3DERR_INVALIDCALL in D3D8 (D3D9 succeeds).
        let hwnd = if dst_window_override != 0 {
            dst_window_override
        } else {
            let st = d3d9::lock();
            if st.present_params[7] != 0 {
                st.present_params[7]
            } else {
                st.creation[2]
            }
        };
        if hwnd != 0 && !crate::user32::IsWindow(ctx, crate::user32::HWND::from_raw(hwnd)) {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::Present(
            ctx,
            this,
            src_rect,
            dst_rect,
            dst_window_override,
            dirty_region,
        )
    }

    /// HRESULT (UINT  BackBuffer; D3DBACKBUFFER_TYPE  Type; IDirect3DSurface8 ** ppBackBuffer)
    #[win32_derive::dllexport]
    pub fn GetBackBuffer(
        ctx: &mut Context,
        this: u32,
        BackBuffer: u32,
        Type: u32,
        ppBackBuffer: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetBackBuffer");
        // Wine: d3d8_device_GetBackBuffer: one implicit swap chain; an index past its back buffers
        // is D3DERR_INVALIDCALL with a null pointer.
        if BackBuffer >= d3d9::lock().present_params[3].max(1) {
            if ppBackBuffer != 0 {
                ctx.memory.write::<u32>(ppBackBuffer, 0);
            }
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::GetBackBuffer(ctx, this, 0, BackBuffer, Type, ppBackBuffer)
    }

    /// HRESULT (D3DRASTER_STATUS * pRasterStatus)
    // Wine: dlls/d3d8/device.c d3d8_device_GetRasterStatus
    #[win32_derive::dllexport]
    pub fn GetRasterStatus(ctx: &mut Context, this: u32, pRasterStatus: u32) -> u32 {
        note("IDirect3DDevice8::GetRasterStatus");
        d3d9::IDirect3DDevice9::GetRasterStatus(ctx, this, 0, pRasterStatus)
    }

    /// void (DWORD flags; const D3DGAMMARAMP *ramp)
    // Wine: dlls/d3d8/device.c d3d8_device_SetGammaRamp
    #[win32_derive::dllexport]
    pub fn SetGammaRamp(ctx: &mut Context, this: u32, flags: u32, ramp: u32) -> u32 {
        note("IDirect3DDevice8::SetGammaRamp");
        d3d9::IDirect3DDevice9::SetGammaRamp(ctx, this, 0, flags, ramp);
        0
    }

    /// void (D3DGAMMARAMP * pRamp)
    // Wine: dlls/d3d8/device.c d3d8_device_GetGammaRamp
    #[win32_derive::dllexport]
    pub fn GetGammaRamp(ctx: &mut Context, this: u32, pRamp: u32) -> u32 {
        note("IDirect3DDevice8::GetGammaRamp");
        d3d9::IDirect3DDevice9::GetGammaRamp(ctx, this, 0, pRamp);
        0
    }

    /// HRESULT (UINT  Width; UINT  Height; UINT  Levels; DWORD  Usage; D3DFORMAT  Format; D3DPOOL  Pool; IDirect3DTexture8 ** ppTexture)
    #[win32_derive::dllexport]
    pub fn CreateTexture(
        ctx: &mut Context,
        this: u32,
        Width: u32,
        Height: u32,
        Levels: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppTexture: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CreateTexture");
        // Wine: d3d8_device_CreateTexture, dlls/d3d8/tests/device.c test_format_unknown:
        // D3DFMT_UNKNOWN returns D3DERR_INVALIDCALL without overwriting *ppTexture.
        if Format == 0 {
            return D3DERR_INVALIDCALL;
        }
        if ppTexture != 0 {
            ctx.memory.write::<u32>(ppTexture, 0);
        }
        if Usage & D3DUSAGE_WRITEONLY != 0 {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::CreateTexture(
            ctx, this, Width, Height, Levels, Usage, Format, Pool, ppTexture, 0,
        )
    }

    /// HRESULT (UINT  Width; UINT  Height; UINT  Depth; UINT  Levels; DWORD  Usage; D3DFORMAT  Format; D3DPOOL  Pool; IDirect3DVolumeTexture8 ** ppVolumeTexture)
    #[win32_derive::dllexport]
    pub fn CreateVolumeTexture(
        ctx: &mut Context,
        this: u32,
        Width: u32,
        Height: u32,
        Depth: u32,
        Levels: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppVolumeTexture: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CreateVolumeTexture");
        // Wine: d3d8_device_CreateVolumeTexture, dlls/d3d8/tests/device.c test_format_unknown:
        // D3DFMT_UNKNOWN returns D3DERR_INVALIDCALL without overwriting *ppVolumeTexture.
        if Format == 0 {
            return D3DERR_INVALIDCALL;
        }
        if ppVolumeTexture != 0 {
            ctx.memory.write::<u32>(ppVolumeTexture, 0);
        }
        if Usage & (D3DUSAGE_WRITEONLY | D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL) != 0 {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::CreateVolumeTexture(
            ctx,
            this,
            Width,
            Height,
            Depth,
            Levels,
            Usage,
            Format,
            Pool,
            ppVolumeTexture,
            0,
        )
    }

    /// HRESULT (UINT  EdgeLength; UINT  Levels; DWORD  Usage; D3DFORMAT  Format; D3DPOOL  Pool; IDirect3DCubeTexture8 ** ppCubeTexture)
    #[win32_derive::dllexport]
    pub fn CreateCubeTexture(
        ctx: &mut Context,
        this: u32,
        EdgeLength: u32,
        Levels: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppCubeTexture: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CreateCubeTexture");
        // Wine: d3d8_device_CreateCubeTexture, dlls/d3d8/tests/device.c test_format_unknown:
        // D3DFMT_UNKNOWN returns D3DERR_INVALIDCALL without overwriting *ppCubeTexture.
        if Format == 0 {
            return D3DERR_INVALIDCALL;
        }
        if ppCubeTexture != 0 {
            ctx.memory.write::<u32>(ppCubeTexture, 0);
        }
        if Usage & D3DUSAGE_WRITEONLY != 0 {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::CreateCubeTexture(
            ctx,
            this,
            EdgeLength,
            Levels,
            Usage,
            Format,
            Pool,
            ppCubeTexture,
            0,
        )
    }

    /// HRESULT (UINT  Length; DWORD  Usage; DWORD  FVF; D3DPOOL  Pool; IDirect3DVertexBuffer8 ** ppVertexBuffer)
    #[win32_derive::dllexport]
    pub fn CreateVertexBuffer(
        ctx: &mut Context,
        this: u32,
        Length: u32,
        Usage: u32,
        FVF: u32,
        Pool: u32,
        ppVertexBuffer: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CreateVertexBuffer");
        // Wine: dlls/d3d8/buffer.c vertexbuffer_init: D3DPOOL_SCRATCH, or a render target or depth
        // stencil usage, is D3DERR_INVALIDCALL.
        if Pool == D3DPOOL_SCRATCH || Usage & (D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL) != 0 {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::CreateVertexBuffer(
            ctx,
            this,
            Length,
            Usage,
            FVF,
            Pool,
            ppVertexBuffer,
            0,
        )
    }

    /// HRESULT (UINT  Length; DWORD  Usage; D3DFORMAT  Format; D3DPOOL  Pool; IDirect3DIndexBuffer8 ** ppIndexBuffer)
    #[win32_derive::dllexport]
    pub fn CreateIndexBuffer(
        ctx: &mut Context,
        this: u32,
        Length: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppIndexBuffer: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CreateIndexBuffer");
        // Wine: dlls/d3d8/buffer.c indexbuffer_init.
        if Pool == D3DPOOL_SCRATCH || Usage & (D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL) != 0 {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::CreateIndexBuffer(
            ctx,
            this,
            Length,
            Usage,
            Format,
            Pool,
            ppIndexBuffer,
            0,
        )
    }

    /// HRESULT (UINT  Width; UINT  Height; D3DFORMAT  Format; D3DMULTISAMPLE_TYPE  MultiSample; BOOL  Lockable; IDirect3DSurface8 ** ppSurface)
    #[win32_derive::dllexport]
    pub fn CreateRenderTarget(
        ctx: &mut Context,
        this: u32,
        Width: u32,
        Height: u32,
        Format: u32,
        MultiSample: u32,
        Lockable: u32,
        ppSurface: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CreateRenderTarget");
        // Wine: d3d8_device_CreateRenderTarget, dlls/d3d8/tests/device.c test_format_unknown:
        // D3DFMT_UNKNOWN returns D3DERR_INVALIDCALL without overwriting *ppSurface.
        if Format == 0 {
            return D3DERR_INVALIDCALL;
        }
        if ppSurface != 0 {
            ctx.memory.write::<u32>(ppSurface, 0);
        }
        // No multisample type is available (CheckDeviceMultiSampleType), and d3d8 returns
        // wined3d's refusal unmapped: D3DERR_NOTAVAILABLE after *ppSurface = NULL (Wine:
        // d3d8/device.c d3d8_device_create_surface; tests/device.c test_invalid_multisample),
        // where d3d9 maps it to D3DERR_INVALIDCALL.
        if MultiSample != 0 {
            crate::faked::faked!(
                "d3d8",
                "IDirect3DDevice8::CreateRenderTarget: multisampled surfaces refused with D3DERR_NOTAVAILABLE (no multisample type is available; Wine on GL would make one)"
            );
            if ppSurface != 0 {
                ctx.memory.write::<u32>(ppSurface, 0);
            }
            return d3d9::D3DERR_NOTAVAILABLE;
        }
        d3d9::IDirect3DDevice9::CreateRenderTarget(
            ctx,
            this,
            Width,
            Height,
            Format,
            MultiSample,
            0,
            Lockable,
            ppSurface,
            0,
        )
    }

    /// HRESULT (UINT  Width; UINT  Height; D3DFORMAT  Format; D3DMULTISAMPLE_TYPE  MultiSample; IDirect3DSurface8 ** ppSurface)
    #[win32_derive::dllexport]
    pub fn CreateDepthStencilSurface(
        ctx: &mut Context,
        this: u32,
        Width: u32,
        Height: u32,
        Format: u32,
        MultiSample: u32,
        ppSurface: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CreateDepthStencilSurface");
        // Wine: d3d8_device_CreateDepthStencilSurface, dlls/d3d8/tests/device.c
        // test_format_unknown: D3DFMT_UNKNOWN returns D3DERR_INVALIDCALL without overwriting *ppSurface.
        if Format == 0 {
            return D3DERR_INVALIDCALL;
        }
        if ppSurface != 0 {
            ctx.memory.write::<u32>(ppSurface, 0);
        }
        // No multisample type is available (CheckDeviceMultiSampleType), and d3d8 returns
        // wined3d's refusal unmapped: D3DERR_NOTAVAILABLE after *ppSurface = NULL (Wine:
        // d3d8/device.c d3d8_device_create_surface; tests/device.c test_invalid_multisample),
        // where d3d9 maps it to D3DERR_INVALIDCALL.
        if MultiSample != 0 {
            crate::faked::faked!(
                "d3d8",
                "IDirect3DDevice8::CreateDepthStencilSurface: multisampled surfaces refused with D3DERR_NOTAVAILABLE (no multisample type is available; Wine on GL would make one)"
            );
            if ppSurface != 0 {
                ctx.memory.write::<u32>(ppSurface, 0);
            }
            return d3d9::D3DERR_NOTAVAILABLE;
        }
        d3d9::IDirect3DDevice9::CreateDepthStencilSurface(
            ctx,
            this,
            Width,
            Height,
            Format,
            MultiSample,
            0,
            0,
            ppSurface,
            0,
        )
    }

    /// HRESULT (UINT  Width; UINT  Height; D3DFORMAT  Format; IDirect3DSurface8 ** ppSurface)
    #[win32_derive::dllexport]
    pub fn CreateImageSurface(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Format: u32,
        ppSurface: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CreateImageSurface");
        // Wine: dlls/d3d8/device.c d3d8_device_CreateImageSurface, dlls/d3d8/tests/device.c
        // test_surface_alignment: image surfaces report Pool == D3DPOOL_SYSTEMMEM, but format
        // creation checks behave like D3DPOOL_SCRATCH (core D3D8 formats including YUY2/UYVY
        // succeed regardless of driver texture support; unknown extension FOURCCs fail).
        if ppSurface == 0 {
            return D3DERR_INVALIDCALL;
        }
        ctx.memory.write::<u32>(ppSurface, 0);
        const D3DFMT_YUY2: u32 = u32::from_le_bytes(*b"YUY2");
        const D3DFMT_UYVY: u32 = u32::from_le_bytes(*b"UYVY");
        const D3DFMT_DXT1: u32 = u32::from_le_bytes(*b"DXT1");
        const D3DFMT_DXT2: u32 = u32::from_le_bytes(*b"DXT2");
        const D3DFMT_DXT3: u32 = u32::from_le_bytes(*b"DXT3");
        const D3DFMT_DXT4: u32 = u32::from_le_bytes(*b"DXT4");
        const D3DFMT_DXT5: u32 = u32::from_le_bytes(*b"DXT5");
        // Core D3D8 non-depth image surface formats (d3d8types.h): color, palette, luminance,
        // bump, YUV, and DXT1-5. Depth-stencil, index/vertex, and unknown formats are rejected.
        let core_fmt = matches!(
            Format,
            20..=36
                | 40
                | 41
                | 50..=52
                | 60..=65
                | 67
                | 81
                | D3DFMT_YUY2
                | D3DFMT_UYVY
                | D3DFMT_DXT1
                | D3DFMT_DXT2
                | D3DFMT_DXT3
                | D3DFMT_DXT4
                | D3DFMT_DXT5
        );
        let dxt_misaligned = matches!(
            Format,
            D3DFMT_DXT1 | D3DFMT_DXT2 | D3DFMT_DXT3 | D3DFMT_DXT4 | D3DFMT_DXT5
        ) && (Width & 3 != 0 || Height & 3 != 0);
        if Width == 0
            || Height == 0
            || !core_fmt
            || dxt_misaligned
            || !d3d9::image_fits(Format, Width, Height, 1)
        {
            return D3DERR_INVALIDCALL;
        }
        let s = d3d9::create(
            ctx,
            Kind::Surface,
            d3d9::surface(Width, Height, Format, 0, D3DPOOL_SYSTEMMEM, 0),
        );
        ctx.memory.write::<u32>(ppSurface, s);
        S_OK
    }

    /// HRESULT (IDirect3DSurface8 *src_surface; const RECT *src_rects; UINT rect_count; IDirect3DSurface8 *dst_surface; const POINT *dst_points)
    // Wine: dlls/d3d8/device.c d3d8_device_CopyRects
    #[win32_derive::dllexport]
    pub fn CopyRects(
        ctx: &mut Context,
        this: u32,
        src_surface: u32,
        src_rects: u32,
        rect_count: u32,
        dst_surface: u32,
        dst_points: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CopyRects");
        copy_rects(
            ctx,
            src_surface,
            src_rects,
            rect_count,
            dst_surface,
            dst_points,
        )
    }

    /// HRESULT (IDirect3DBaseTexture8 * pSourceTexture; IDirect3DBaseTexture8 * pDestinationTexture)
    #[win32_derive::dllexport]
    pub fn UpdateTexture(
        ctx: &mut Context,
        this: u32,
        pSourceTexture: u32,
        pDestinationTexture: u32,
    ) -> u32 {
        note("IDirect3DDevice8::UpdateTexture");
        // Wine: d3d8_device_UpdateTexture: a managed source or destination is D3DERR_INVALIDCALL.
        let managed = |t: u32| {
            d3d9::lock()
                .objects
                .get(&t)
                .is_some_and(|o| o.pool == D3DPOOL_MANAGED)
        };
        if managed(pSourceTexture) || managed(pDestinationTexture) {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::UpdateTexture(ctx, this, pSourceTexture, pDestinationTexture)
    }

    /// HRESULT (IDirect3DSurface8 * pDestSurface)
    // Wine: dlls/d3d8/device.c d3d8_device_GetFrontBuffer
    #[win32_derive::dllexport]
    pub fn GetFrontBuffer(ctx: &mut Context, this: u32, pDestSurface: u32) -> u32 {
        note("IDirect3DDevice8::GetFrontBuffer");
        get_front_buffer(ctx, pDestSurface)
    }

    /// HRESULT (IDirect3DSurface8 * pRenderTarget; IDirect3DSurface8 * pNewZStencil)
    // Wine: dlls/d3d8/device.c d3d8_device_SetRenderTarget
    #[win32_derive::dllexport]
    pub fn SetRenderTarget(
        ctx: &mut Context,
        this: u32,
        pRenderTarget: u32,
        pNewZStencil: u32,
    ) -> u32 {
        note("IDirect3DDevice8::SetRenderTarget");
        set_render_target(ctx, this, pRenderTarget, pNewZStencil)
    }

    /// HRESULT (IDirect3DSurface8 ** ppRenderTarget)
    #[win32_derive::dllexport]
    pub fn GetRenderTarget(ctx: &mut Context, this: u32, ppRenderTarget: u32) -> u32 {
        note("IDirect3DDevice8::GetRenderTarget");
        // Wine: d3d8_device_GetRenderTarget.
        if ppRenderTarget == 0 {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::GetRenderTarget(ctx, this, 0, ppRenderTarget)
    }

    /// HRESULT (IDirect3DSurface8 ** ppZStencilSurface)
    #[win32_derive::dllexport]
    pub fn GetDepthStencilSurface(ctx: &mut Context, this: u32, ppZStencilSurface: u32) -> u32 {
        note("IDirect3DDevice8::GetDepthStencilSurface");
        // Wine: d3d8_device_GetDepthStencilSurface: none is D3DERR_NOTFOUND and a null pointer.
        if ppZStencilSurface == 0 {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::GetDepthStencilSurface(ctx, this, ppZStencilSurface)
    }

    /// HRESULT ()
    // Wine: dlls/d3d8/device.c d3d8_device_BeginScene
    #[win32_derive::dllexport]
    pub fn BeginScene(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice8::BeginScene");
        d3d9::IDirect3DDevice9::BeginScene(ctx, this)
    }

    /// HRESULT ()
    // Wine: dlls/d3d8/device.c d3d8_device_EndScene
    #[win32_derive::dllexport]
    pub fn EndScene(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice8::EndScene");
        d3d9::IDirect3DDevice9::EndScene(ctx, this)
    }

    /// HRESULT (DWORD rect_count; const D3DRECT *rects; DWORD flags; D3DCOLOR color; float z; DWORD stencil)
    #[win32_derive::dllexport]
    pub fn Clear(
        ctx: &mut Context,
        this: u32,
        rect_count: u32,
        rects: u32,
        flags: u32,
        color: u32,
        z: f32,
        stencil: u32,
    ) -> u32 {
        note("IDirect3DDevice8::Clear");
        // Wine: d3d8_device_Clear: a rect count without rects clears everything.
        let rect_count = if rects == 0 { 0 } else { rect_count };
        d3d9::IDirect3DDevice9::Clear(ctx, this, rect_count, rects, flags, color, z, stencil)
    }

    /// HRESULT (D3DTRANSFORMSTATETYPE state; const D3DMATRIX *matrix)
    // Wine: dlls/d3d8/device.c d3d8_device_SetTransform
    #[win32_derive::dllexport]
    pub fn SetTransform(ctx: &mut Context, this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice8::SetTransform");
        d3d9::IDirect3DDevice9::SetTransform(ctx, this, state, matrix)
    }

    /// HRESULT (D3DTRANSFORMSTATETYPE  State; D3DMATRIX * pMatrix)
    // Wine: dlls/d3d8/device.c d3d8_device_GetTransform
    #[win32_derive::dllexport]
    pub fn GetTransform(ctx: &mut Context, this: u32, State: u32, pMatrix: u32) -> u32 {
        note("IDirect3DDevice8::GetTransform");
        d3d9::IDirect3DDevice9::GetTransform(ctx, this, State, pMatrix)
    }

    /// HRESULT (D3DTRANSFORMSTATETYPE state; const D3DMATRIX *matrix)
    // Wine: dlls/d3d8/device.c d3d8_device_MultiplyTransform
    #[win32_derive::dllexport]
    pub fn MultiplyTransform(ctx: &mut Context, this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice8::MultiplyTransform");
        d3d9::IDirect3DDevice9::MultiplyTransform(ctx, this, state, matrix)
    }

    /// HRESULT (const D3DVIEWPORT8 *viewport)
    // Wine: dlls/d3d8/device.c d3d8_device_SetViewport
    #[win32_derive::dllexport]
    pub fn SetViewport(ctx: &mut Context, this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice8::SetViewport");
        set_viewport(ctx, this, viewport)
    }

    /// HRESULT (D3DVIEWPORT8 * pViewport)
    // Wine: dlls/d3d8/device.c d3d8_device_GetViewport
    #[win32_derive::dllexport]
    pub fn GetViewport(ctx: &mut Context, this: u32, pViewport: u32) -> u32 {
        note("IDirect3DDevice8::GetViewport");
        d3d9::IDirect3DDevice9::GetViewport(ctx, this, pViewport)
    }

    /// HRESULT (const D3DMATERIAL8 *material)
    // Wine: dlls/d3d8/device.c d3d8_device_SetMaterial
    #[win32_derive::dllexport]
    pub fn SetMaterial(ctx: &mut Context, this: u32, material: u32) -> u32 {
        note("IDirect3DDevice8::SetMaterial");
        d3d9::IDirect3DDevice9::SetMaterial(ctx, this, material)
    }

    /// HRESULT (D3DMATERIAL8 *pMaterial)
    // Wine: dlls/d3d8/device.c d3d8_device_GetMaterial
    #[win32_derive::dllexport]
    pub fn GetMaterial(ctx: &mut Context, this: u32, pMaterial: u32) -> u32 {
        note("IDirect3DDevice8::GetMaterial");
        d3d9::IDirect3DDevice9::GetMaterial(ctx, this, pMaterial)
    }

    /// HRESULT (DWORD index; const D3DLIGHT8 *light)
    // Wine: dlls/d3d8/device.c d3d8_device_SetLight
    #[win32_derive::dllexport]
    pub fn SetLight(ctx: &mut Context, this: u32, index: u32, light: u32) -> u32 {
        note("IDirect3DDevice8::SetLight");
        d3d9::IDirect3DDevice9::SetLight(ctx, this, index, light)
    }

    /// HRESULT (DWORD  Index; D3DLIGHT8 * pLight)
    // Wine: dlls/d3d8/device.c d3d8_device_GetLight
    #[win32_derive::dllexport]
    pub fn GetLight(ctx: &mut Context, this: u32, Index: u32, pLight: u32) -> u32 {
        note("IDirect3DDevice8::GetLight");
        d3d9::IDirect3DDevice9::GetLight(ctx, this, Index, pLight)
    }

    /// HRESULT (DWORD  Index; BOOL  Enable)
    // Wine: dlls/d3d8/device.c d3d8_device_LightEnable
    #[win32_derive::dllexport]
    pub fn LightEnable(ctx: &mut Context, this: u32, Index: u32, Enable: u32) -> u32 {
        note("IDirect3DDevice8::LightEnable");
        d3d9::IDirect3DDevice9::LightEnable(ctx, this, Index, Enable)
    }

    /// HRESULT (DWORD  Index; BOOL * pEnable)
    // Wine: dlls/d3d8/device.c d3d8_device_GetLightEnable
    #[win32_derive::dllexport]
    pub fn GetLightEnable(ctx: &mut Context, this: u32, Index: u32, pEnable: u32) -> u32 {
        note("IDirect3DDevice8::GetLightEnable");
        d3d9::IDirect3DDevice9::GetLightEnable(ctx, this, Index, pEnable)
    }

    /// HRESULT (DWORD index; const float *plane)
    // Wine: dlls/d3d8/device.c d3d8_device_SetClipPlane
    #[win32_derive::dllexport]
    pub fn SetClipPlane(ctx: &mut Context, this: u32, index: u32, plane: u32) -> u32 {
        note("IDirect3DDevice8::SetClipPlane");
        d3d9::IDirect3DDevice9::SetClipPlane(ctx, this, index, plane)
    }

    /// HRESULT (DWORD  Index; float * pPlane)
    // Wine: dlls/d3d8/device.c d3d8_device_GetClipPlane
    #[win32_derive::dllexport]
    pub fn GetClipPlane(ctx: &mut Context, this: u32, Index: u32, pPlane: u32) -> u32 {
        note("IDirect3DDevice8::GetClipPlane");
        d3d9::IDirect3DDevice9::GetClipPlane(ctx, this, Index, pPlane)
    }

    /// HRESULT (D3DRENDERSTATETYPE  State; DWORD  Value)
    // Wine: dlls/d3d8/device.c d3d8_device_SetRenderState
    #[win32_derive::dllexport]
    pub fn SetRenderState(ctx: &mut Context, this: u32, State: u32, Value: u32) -> u32 {
        note("IDirect3DDevice8::SetRenderState");
        set_render_state(ctx, this, State, Value)
    }

    /// HRESULT (D3DRENDERSTATETYPE  State; DWORD * pValue)
    #[win32_derive::dllexport]
    pub fn GetRenderState(ctx: &mut Context, this: u32, State: u32, pValue: u32) -> u32 {
        note("IDirect3DDevice8::GetRenderState");
        // Wine: d3d8_device_GetRenderState.
        if pValue == 0 {
            return D3DERR_INVALIDCALL;
        }
        let s = match translate::render_state(State) {
            translate::RenderState::Same(s) | translate::RenderState::Moved(s) => s,
        };
        d3d9::IDirect3DDevice9::GetRenderState(ctx, this, s, pValue)
    }

    /// HRESULT ()
    // Wine: dlls/d3d8/device.c d3d8_device_BeginStateBlock
    #[win32_derive::dllexport]
    pub fn BeginStateBlock(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice8::BeginStateBlock");
        begin_state_block(ctx, this)
    }

    /// HRESULT (DWORD * pToken)
    // Wine: dlls/d3d8/device.c d3d8_device_EndStateBlock
    #[win32_derive::dllexport]
    pub fn EndStateBlock(ctx: &mut Context, this: u32, pToken: u32) -> u32 {
        note("IDirect3DDevice8::EndStateBlock");
        end_state_block(ctx, this, pToken)
    }

    /// HRESULT (DWORD  Token)
    // Wine: dlls/d3d8/device.c d3d8_device_ApplyStateBlock
    #[win32_derive::dllexport]
    pub fn ApplyStateBlock(ctx: &mut Context, this: u32, Token: u32) -> u32 {
        note("IDirect3DDevice8::ApplyStateBlock");
        apply_state_block(ctx, Token, false)
    }

    /// HRESULT (DWORD  Token)
    // Wine: dlls/d3d8/device.c d3d8_device_CaptureStateBlock
    #[win32_derive::dllexport]
    pub fn CaptureStateBlock(ctx: &mut Context, this: u32, Token: u32) -> u32 {
        note("IDirect3DDevice8::CaptureStateBlock");
        apply_state_block(ctx, Token, true)
    }

    /// HRESULT (DWORD  Token)
    // Wine: dlls/d3d8/device.c d3d8_device_DeleteStateBlock
    #[win32_derive::dllexport]
    pub fn DeleteStateBlock(ctx: &mut Context, this: u32, Token: u32) -> u32 {
        note("IDirect3DDevice8::DeleteStateBlock");
        delete_state_block(ctx, Token)
    }

    /// HRESULT (D3DSTATEBLOCKTYPE  Type; DWORD * pToken)
    // Wine: dlls/d3d8/device.c d3d8_device_CreateStateBlock
    #[win32_derive::dllexport]
    pub fn CreateStateBlock(ctx: &mut Context, this: u32, Type: u32, pToken: u32) -> u32 {
        note("IDirect3DDevice8::CreateStateBlock");
        create_state_block(ctx, this, Type, pToken)
    }

    /// HRESULT (const D3DCLIPSTATUS8 *clip_status)
    // Wine: dlls/d3d8/device.c d3d8_device_SetClipStatus
    #[win32_derive::dllexport]
    pub fn SetClipStatus(ctx: &mut Context, this: u32, clip_status: u32) -> u32 {
        note("IDirect3DDevice8::SetClipStatus");
        d3d9::IDirect3DDevice9::SetClipStatus(ctx, this, clip_status)
    }

    /// HRESULT (D3DCLIPSTATUS8 * pClipStatus)
    // Wine: dlls/d3d8/device.c d3d8_device_GetClipStatus
    #[win32_derive::dllexport]
    pub fn GetClipStatus(ctx: &mut Context, this: u32, pClipStatus: u32) -> u32 {
        note("IDirect3DDevice8::GetClipStatus");
        d3d9::IDirect3DDevice9::GetClipStatus(ctx, this, pClipStatus)
    }

    /// HRESULT (DWORD  Stage; IDirect3DBaseTexture8 ** ppTexture)
    #[win32_derive::dllexport]
    pub fn GetTexture(ctx: &mut Context, this: u32, Stage: u32, ppTexture: u32) -> u32 {
        note("IDirect3DDevice8::GetTexture");
        // Wine: d3d8_device_GetTexture: a stage past the samplers answers NULL and D3D_OK.
        if ppTexture == 0 {
            return D3DERR_INVALIDCALL;
        }
        if Stage >= 16 {
            ctx.memory.write::<u32>(ppTexture, 0);
            return S_OK;
        }
        d3d9::IDirect3DDevice9::GetTexture(ctx, this, Stage, ppTexture)
    }

    /// HRESULT (DWORD  Stage; IDirect3DBaseTexture8 * pTexture)
    // Wine: dlls/d3d8/device.c d3d8_device_SetTexture
    #[win32_derive::dllexport]
    pub fn SetTexture(ctx: &mut Context, this: u32, Stage: u32, pTexture: u32) -> u32 {
        note("IDirect3DDevice8::SetTexture");
        d3d9::IDirect3DDevice9::SetTexture(ctx, this, Stage, pTexture)
    }

    /// HRESULT (DWORD  Stage; D3DTEXTURESTAGESTATETYPE  Type; DWORD * pValue)
    #[win32_derive::dllexport]
    pub fn GetTextureStageState(
        ctx: &mut Context,
        this: u32,
        Stage: u32,
        Type: u32,
        pValue: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetTextureStageState");
        // Wine: d3d8_device_GetTextureStageState, tss_lookup.
        if pValue == 0 {
            return D3DERR_INVALIDCALL;
        }
        match translate::stage_state(Type) {
            translate::StageState::Texture(t) => {
                d3d9::IDirect3DDevice9::GetTextureStageState(ctx, this, Stage, t, pValue)
            }
            translate::StageState::Sampler(t) => {
                d3d9::IDirect3DDevice9::GetSamplerState(ctx, this, Stage, t, pValue)
            }
            translate::StageState::Invalid => S_OK,
        }
    }

    /// HRESULT (DWORD  Stage; D3DTEXTURESTAGESTATETYPE  Type; DWORD  Value)
    #[win32_derive::dllexport]
    pub fn SetTextureStageState(
        ctx: &mut Context,
        this: u32,
        Stage: u32,
        Type: u32,
        Value: u32,
    ) -> u32 {
        note("IDirect3DDevice8::SetTextureStageState");
        // Wine: d3d8_device_SetTextureStageState, tss_lookup.
        match translate::stage_state(Type) {
            translate::StageState::Texture(t) => {
                d3d9::IDirect3DDevice9::SetTextureStageState(ctx, this, Stage, t, Value)
            }
            translate::StageState::Sampler(t) => {
                d3d9::IDirect3DDevice9::SetSamplerState(ctx, this, Stage, t, Value)
            }
            translate::StageState::Invalid => S_OK,
        }
    }

    /// HRESULT (DWORD * pNumPasses)
    // Wine: dlls/d3d8/device.c d3d8_device_ValidateDevice: in d3d8, texture filters are not
    // validated, so D3DERR_UNSUPPORTEDTEXTUREFILTER is ignored and *pNumPasses is set to 1.
    #[win32_derive::dllexport]
    pub fn ValidateDevice(ctx: &mut Context, this: u32, pNumPasses: u32) -> u32 {
        const D3DERR_UNSUPPORTEDTEXTUREFILTER: u32 = 0x8876_0822;
        note("IDirect3DDevice8::ValidateDevice");
        let hr = d3d9::IDirect3DDevice9::ValidateDevice(ctx, this, pNumPasses);
        if hr == D3DERR_UNSUPPORTEDTEXTUREFILTER {
            if pNumPasses != 0 {
                ctx.memory.write::<u32>(pNumPasses, 1);
            }
            return S_OK;
        }
        hr
    }

    /// HRESULT (DWORD  DevInfoID; void * pDevInfoStruct; DWORD  DevInfoStructSize)
    #[win32_derive::dllexport]
    pub fn GetInfo(
        ctx: &mut Context,
        this: u32,
        DevInfoID: u32,
        pDevInfoStruct: u32,
        DevInfoStructSize: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetInfo");
        // Wine: d3d8_device_GetInfo: the ids below 4 are E_FAIL, the others S_FALSE (no information).
        crate::faked::faked!(
            "d3d8",
            "IDirect3DDevice8::GetInfo: no device information (as Wine)"
        );
        if DevInfoID < 4 { E_FAIL } else { S_FALSE }
    }

    /// HRESULT (UINT palette_idx; const PALETTEENTRY *entries)
    // Wine: dlls/d3d8/device.c d3d8_device_SetPaletteEntries
    #[win32_derive::dllexport]
    pub fn SetPaletteEntries(ctx: &mut Context, this: u32, palette_idx: u32, entries: u32) -> u32 {
        note("IDirect3DDevice8::SetPaletteEntries");
        d3d9::IDirect3DDevice9::SetPaletteEntries(ctx, this, palette_idx, entries)
    }

    /// HRESULT (UINT  PaletteNumber; PALETTEENTRY * pEntries)
    // Wine: dlls/d3d8/device.c d3d8_device_GetPaletteEntries
    #[win32_derive::dllexport]
    pub fn GetPaletteEntries(
        ctx: &mut Context,
        this: u32,
        PaletteNumber: u32,
        pEntries: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetPaletteEntries");
        d3d9::IDirect3DDevice9::GetPaletteEntries(ctx, this, PaletteNumber, pEntries)
    }

    /// HRESULT (UINT  PaletteNumber)
    // Wine: dlls/d3d8/device.c d3d8_device_SetCurrentTexturePalette
    #[win32_derive::dllexport]
    pub fn SetCurrentTexturePalette(ctx: &mut Context, this: u32, PaletteNumber: u32) -> u32 {
        note("IDirect3DDevice8::SetCurrentTexturePalette");
        d3d9::IDirect3DDevice9::SetCurrentTexturePalette(ctx, this, PaletteNumber)
    }

    /// HRESULT (UINT  * PaletteNumber)
    // Wine: dlls/d3d8/device.c d3d8_device_GetCurrentTexturePalette
    #[win32_derive::dllexport]
    pub fn GetCurrentTexturePalette(ctx: &mut Context, this: u32, PaletteNumber: u32) -> u32 {
        note("IDirect3DDevice8::GetCurrentTexturePalette");
        d3d9::IDirect3DDevice9::GetCurrentTexturePalette(ctx, this, PaletteNumber)
    }

    /// HRESULT (D3DPRIMITIVETYPE  PrimitiveType; UINT  StartVertex; UINT  PrimitiveCount)
    // Wine: dlls/d3d8/device.c d3d8_device_DrawPrimitive
    #[win32_derive::dllexport]
    pub fn DrawPrimitive(
        ctx: &mut Context,
        this: u32,
        PrimitiveType: u32,
        StartVertex: u32,
        PrimitiveCount: u32,
    ) -> u32 {
        note("IDirect3DDevice8::DrawPrimitive");
        let hr = d3d9::IDirect3DDevice9::DrawPrimitive(
            ctx,
            this,
            PrimitiveType,
            StartVertex,
            PrimitiveCount,
        );
        super::draw_done(false);
        hr
    }

    /// HRESULT (D3DPRIMITIVETYPE  PrimitiveType; UINT  minIndex; UINT  NumVertices; UINT  startIndex; UINT  primCount)
    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitive(
        ctx: &mut Context,
        this: u32,
        PrimitiveType: u32,
        minIndex: u32,
        NumVertices: u32,
        startIndex: u32,
        primCount: u32,
    ) -> u32 {
        note("IDirect3DDevice8::DrawIndexedPrimitive");
        // Wine: d3d8_device_DrawIndexedPrimitive: the base vertex index is SetIndices'; no index
        // buffer is D3D_OK and nothing drawn.
        let (ib, base) = {
            let st = d3d9::lock();
            (st.indices, st.base_vertex_index)
        };
        if ib == 0 {
            return S_OK;
        }
        let hr = d3d9::IDirect3DDevice9::DrawIndexedPrimitive(
            ctx,
            this,
            PrimitiveType,
            base,
            minIndex,
            NumVertices,
            startIndex,
            primCount,
        );
        super::draw_done(true);
        hr
    }

    /// HRESULT (D3DPRIMITIVETYPE primitive_type; UINT primitive_count; const void *data; UINT stride)
    // Wine: dlls/d3d8/device.c d3d8_device_DrawPrimitiveUP
    #[win32_derive::dllexport]
    pub fn DrawPrimitiveUP(
        ctx: &mut Context,
        this: u32,
        primitive_type: u32,
        primitive_count: u32,
        data: u32,
        stride: u32,
    ) -> u32 {
        note("IDirect3DDevice8::DrawPrimitiveUP");
        d3d9::IDirect3DDevice9::DrawPrimitiveUP(
            ctx,
            this,
            primitive_type,
            primitive_count,
            data,
            stride,
        )
    }

    /// HRESULT (D3DPRIMITIVETYPE primitive_type; UINT min_vertex_idx; UINT vertex_count; UINT primitive_count; const void *index_data; D3DFORMAT index_format; const void *data; UINT stride)
    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitiveUP(
        ctx: &mut Context,
        this: u32,
        primitive_type: u32,
        min_vertex_idx: u32,
        vertex_count: u32,
        primitive_count: u32,
        index_data: u32,
        index_format: u32,
        data: u32,
        stride: u32,
    ) -> u32 {
        note("IDirect3DDevice8::DrawIndexedPrimitiveUP");
        let hr = d3d9::IDirect3DDevice9::DrawIndexedPrimitiveUP(
            ctx,
            this,
            primitive_type,
            min_vertex_idx,
            vertex_count,
            primitive_count,
            index_data,
            index_format,
            data,
            stride,
        );
        // Wine: d3d8_device_DrawIndexedPrimitiveUP: after drawing, stream 0, the indices and the
        // base vertex index are unset on the device's state, not the one being recorded.
        if hr == S_OK && primitive_count != 0 && stride != 0 {
            d3d9::lock().base_vertex_index = 0;
        }
        hr
    }

    /// HRESULT (UINT  SrcStartIndex; UINT  DestIndex; UINT  VertexCount; IDirect3DVertexBuffer8 * pDestBuffer; DWORD  Flags)
    // Wine: dlls/d3d8/device.c d3d8_device_ProcessVertices
    #[win32_derive::dllexport]
    pub fn ProcessVertices(
        ctx: &mut Context,
        this: u32,
        SrcStartIndex: u32,
        DestIndex: u32,
        VertexCount: u32,
        pDestBuffer: u32,
        Flags: u32,
    ) -> u32 {
        note("IDirect3DDevice8::ProcessVertices");
        d3d9::IDirect3DDevice9::ProcessVertices(
            ctx,
            this,
            SrcStartIndex,
            DestIndex,
            VertexCount,
            pDestBuffer,
            0,
            Flags,
        )
    }

    /// HRESULT (const DWORD *declaration; const DWORD *byte_code; DWORD *shader; DWORD usage)
    // Wine: dlls/d3d8/device.c d3d8_device_CreateVertexShader
    #[win32_derive::dllexport]
    pub fn CreateVertexShader(
        ctx: &mut Context,
        this: u32,
        declaration: u32,
        byte_code: u32,
        shader: u32,
        usage: u32,
    ) -> u32 {
        note("IDirect3DDevice8::CreateVertexShader");
        create_vertex_shader(ctx, this, declaration, byte_code, shader, usage)
    }

    /// HRESULT (DWORD  Handle)
    // Wine: dlls/d3d8/device.c d3d8_device_SetVertexShader
    #[win32_derive::dllexport]
    pub fn SetVertexShader(ctx: &mut Context, this: u32, Handle: u32) -> u32 {
        note("IDirect3DDevice8::SetVertexShader");
        set_vertex_shader(ctx, this, Handle)
    }

    /// HRESULT (DWORD * pHandle)
    #[win32_derive::dllexport]
    pub fn GetVertexShader(ctx: &mut Context, this: u32, pHandle: u32) -> u32 {
        note("IDirect3DDevice8::GetVertexShader");
        // Wine: d3d8_device_GetVertexShader: from the bound declaration (so a state block's too).
        if pHandle == 0 {
            return D3DERR_INVALIDCALL;
        }
        let h = bound_vertex_shader();
        ctx.memory.write::<u32>(pHandle, h);
        S_OK
    }

    /// HRESULT (DWORD  Handle)
    // Wine: dlls/d3d8/device.c d3d8_device_DeleteVertexShader
    #[win32_derive::dllexport]
    pub fn DeleteVertexShader(ctx: &mut Context, this: u32, Handle: u32) -> u32 {
        note("IDirect3DDevice8::DeleteVertexShader");
        delete_vertex_shader(ctx, this, Handle)
    }

    /// HRESULT (DWORD reg_idx; const void *data; DWORD count)
    #[win32_derive::dllexport]
    pub fn SetVertexShaderConstant(
        ctx: &mut Context,
        this: u32,
        reg_idx: u32,
        data: u32,
        count: u32,
    ) -> u32 {
        note("IDirect3DDevice8::SetVertexShaderConstant");
        // Wine: d3d8_device_SetVertexShaderConstant: 256 constants at most.
        if reg_idx.checked_add(count).is_none_or(|end| end > 256) {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::SetVertexShaderConstantF(ctx, this, reg_idx, data, count)
    }

    /// HRESULT (DWORD  Register; void * pConstantData; DWORD  ConstantCount)
    // Wine: dlls/d3d8/device.c d3d8_device_GetVertexShaderConstant
    #[win32_derive::dllexport]
    pub fn GetVertexShaderConstant(
        ctx: &mut Context,
        this: u32,
        Register: u32,
        pConstantData: u32,
        ConstantCount: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetVertexShaderConstant");
        if Register
            .checked_add(ConstantCount)
            .is_none_or(|end| end > 256)
        {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::GetVertexShaderConstantF(
            ctx,
            this,
            Register,
            pConstantData,
            ConstantCount,
        )
    }

    /// HRESULT (DWORD  Handle; void * pData; DWORD * pSizeOfData)
    // Wine: dlls/d3d8/device.c d3d8_device_GetVertexShaderDeclaration
    #[win32_derive::dllexport]
    pub fn GetVertexShaderDeclaration(
        ctx: &mut Context,
        this: u32,
        Handle: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetVertexShaderDeclaration");
        vertex_shader_declaration(ctx, Handle, pData, pSizeOfData)
    }

    /// HRESULT (DWORD  Handle; void * pData; DWORD * pSizeOfData)
    // Wine: dlls/d3d8/device.c d3d8_device_GetVertexShaderFunction
    #[win32_derive::dllexport]
    pub fn GetVertexShaderFunction(
        ctx: &mut Context,
        this: u32,
        Handle: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetVertexShaderFunction");
        shader_function(ctx, Handle, pData, pSizeOfData, true)
    }

    /// HRESULT (UINT  StreamNumber; IDirect3DVertexBuffer8 * pStreamData; UINT  Stride)
    #[win32_derive::dllexport]
    pub fn SetStreamSource(
        ctx: &mut Context,
        this: u32,
        StreamNumber: u32,
        pStreamData: u32,
        Stride: u32,
    ) -> u32 {
        note("IDirect3DDevice8::SetStreamSource");
        // Wine: d3d8_device_SetStreamSource: 16 streams; no buffer keeps the stride; no offset in
        // d3d8.
        if StreamNumber >= 16 {
            return D3DERR_INVALIDCALL;
        }
        let stride = if pStreamData == 0 {
            d3d9::lock().streams.get(&StreamNumber).map_or(0, |s| s.2)
        } else {
            Stride
        };
        d3d9::IDirect3DDevice9::SetStreamSource(ctx, this, StreamNumber, pStreamData, 0, stride)
    }

    /// HRESULT (UINT  StreamNumber; IDirect3DVertexBuffer8 ** ppStreamData; UINT * pStride)
    #[win32_derive::dllexport]
    pub fn GetStreamSource(
        ctx: &mut Context,
        this: u32,
        StreamNumber: u32,
        ppStreamData: u32,
        pStride: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetStreamSource");
        // Wine: d3d8_device_GetStreamSource.
        if ppStreamData == 0 || pStride == 0 || StreamNumber >= 16 {
            return D3DERR_INVALIDCALL;
        }
        let s = Scratch::new(ctx, 4);
        let hr = d3d9::IDirect3DDevice9::GetStreamSource(
            ctx,
            this,
            StreamNumber,
            ppStreamData,
            s.addr,
            pStride,
        );
        s.free(ctx);
        hr
    }

    /// HRESULT (IDirect3DIndexBuffer8 * pIndexData; UINT  BaseVertexIndex)
    #[win32_derive::dllexport]
    pub fn SetIndices(ctx: &mut Context, this: u32, pIndexData: u32, BaseVertexIndex: u32) -> u32 {
        note("IDirect3DDevice8::SetIndices");
        // Wine: d3d8_device_SetIndices: the base vertex index goes with the index buffer (d3d9
        // passes it to DrawIndexedPrimitive).
        set_indices(ctx, this, pIndexData, BaseVertexIndex)
    }

    /// HRESULT (IDirect3DIndexBuffer8 ** ppIndexData; UINT * pBaseVertexIndex)
    #[win32_derive::dllexport]
    pub fn GetIndices(
        ctx: &mut Context,
        this: u32,
        ppIndexData: u32,
        pBaseVertexIndex: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetIndices");
        // Wine: d3d8_device_GetIndices.
        if ppIndexData == 0 || pBaseVertexIndex == 0 {
            return D3DERR_INVALIDCALL;
        }
        let base = d3d9::lock().base_vertex_index;
        ctx.memory.write::<u32>(pBaseVertexIndex, base);
        d3d9::IDirect3DDevice9::GetIndices(ctx, this, ppIndexData)
    }

    /// HRESULT (const DWORD *byte_code; DWORD *shader)
    // Wine: dlls/d3d8/device.c d3d8_device_CreatePixelShader
    #[win32_derive::dllexport]
    pub fn CreatePixelShader(ctx: &mut Context, this: u32, byte_code: u32, shader: u32) -> u32 {
        note("IDirect3DDevice8::CreatePixelShader");
        create_pixel_shader(ctx, this, byte_code, shader)
    }

    /// HRESULT (DWORD  Handle)
    // Wine: dlls/d3d8/device.c d3d8_device_SetPixelShader
    #[win32_derive::dllexport]
    pub fn SetPixelShader(ctx: &mut Context, this: u32, Handle: u32) -> u32 {
        note("IDirect3DDevice8::SetPixelShader");
        set_pixel_shader(ctx, this, Handle)
    }

    /// HRESULT (DWORD * pHandle)
    #[win32_derive::dllexport]
    pub fn GetPixelShader(ctx: &mut Context, this: u32, pHandle: u32) -> u32 {
        note("IDirect3DDevice8::GetPixelShader");
        // Wine: d3d8_device_GetPixelShader.
        if pHandle == 0 {
            return D3DERR_INVALIDCALL;
        }
        let h = bound_pixel_shader();
        ctx.memory.write::<u32>(pHandle, h);
        S_OK
    }

    /// HRESULT (DWORD  Handle)
    // Wine: dlls/d3d8/device.c d3d8_device_DeletePixelShader
    #[win32_derive::dllexport]
    pub fn DeletePixelShader(ctx: &mut Context, this: u32, Handle: u32) -> u32 {
        note("IDirect3DDevice8::DeletePixelShader");
        delete_pixel_shader(ctx, this, Handle)
    }

    /// HRESULT (DWORD reg_idx; const void *data; DWORD count)
    // Wine: dlls/d3d8/device.c d3d8_device_SetPixelShaderConstant
    #[win32_derive::dllexport]
    pub fn SetPixelShaderConstant(
        ctx: &mut Context,
        this: u32,
        reg_idx: u32,
        data: u32,
        count: u32,
    ) -> u32 {
        note("IDirect3DDevice8::SetPixelShaderConstant");
        d3d9::IDirect3DDevice9::SetPixelShaderConstantF(ctx, this, reg_idx, data, count)
    }

    /// HRESULT (DWORD  Register; void * pConstantData; DWORD  ConstantCount)
    #[win32_derive::dllexport]
    pub fn GetPixelShaderConstant(
        ctx: &mut Context,
        this: u32,
        Register: u32,
        pConstantData: u32,
        ConstantCount: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetPixelShaderConstant");
        // Wine: d3d8_device_GetPixelShaderConstant: 8 constants.
        if Register
            .checked_add(ConstantCount)
            .is_none_or(|end| end > 8)
        {
            return D3DERR_INVALIDCALL;
        }
        d3d9::IDirect3DDevice9::GetPixelShaderConstantF(
            ctx,
            this,
            Register,
            pConstantData,
            ConstantCount,
        )
    }

    /// HRESULT (DWORD  Handle; void * pData; DWORD * pSizeOfData)
    // Wine: dlls/d3d8/device.c d3d8_device_GetPixelShaderFunction
    #[win32_derive::dllexport]
    pub fn GetPixelShaderFunction(
        ctx: &mut Context,
        this: u32,
        Handle: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DDevice8::GetPixelShaderFunction");
        shader_function(ctx, Handle, pData, pSizeOfData, false)
    }

    /// HRESULT (UINT handle; const float *segment_count; const D3DRECTPATCH_INFO *patch_info)
    #[win32_derive::dllexport]
    pub fn DrawRectPatch(
        ctx: &mut Context,
        this: u32,
        handle: u32,
        segment_count: u32,
        patch_info: u32,
    ) -> u32 {
        note("IDirect3DDevice8::DrawRectPatch");
        // Wine: d3d8_device_DrawRectPatch: a FIXME that answers D3D_OK and draws nothing.
        crate::faked::faked!(
            "d3d8",
            "DrawRectPatch: no N-patches (nothing drawn, D3D_OK as Wine)"
        );
        S_OK
    }

    /// HRESULT (UINT handle; const float *segment_count; const D3DTRIPATCH_INFO *patch_info)
    #[win32_derive::dllexport]
    pub fn DrawTriPatch(
        ctx: &mut Context,
        this: u32,
        handle: u32,
        segment_count: u32,
        patch_info: u32,
    ) -> u32 {
        note("IDirect3DDevice8::DrawTriPatch");
        // Wine: d3d8_device_DrawTriPatch.
        crate::faked::faked!(
            "d3d8",
            "DrawTriPatch: no N-patches (nothing drawn, D3D_OK as Wine)"
        );
        S_OK
    }

    /// HRESULT (UINT  Handle)
    #[win32_derive::dllexport]
    pub fn DeletePatch(ctx: &mut Context, this: u32, Handle: u32) -> u32 {
        note("IDirect3DDevice8::DeletePatch");
        // Wine: d3d8_device_DeletePatch: D3DERR_INVALIDCALL.
        crate::faked::faked!(
            "d3d8",
            "DeletePatch: no N-patches (D3DERR_INVALIDCALL as Wine)"
        );
        D3DERR_INVALIDCALL
    }
}

/// IDirect3DSwapChain8: 5 methods.
pub mod IDirect3DSwapChain8 {
    use super::*;

    crate::com::com_methods!(
        "IDirect3DSwapChain8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Present",
            "GetBackBuffer",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        crate::com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d8/swapchain.c d3d8_swapchain_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DSwapChain8::QueryInterface");
        qi(ctx, this, riid, ppvObject, "IDirect3DSwapChain8", &[])
    }

    /// ULONG ()
    // Wine: dlls/d3d8/swapchain.c d3d8_swapchain_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSwapChain8::AddRef");
        d3d9::addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d8/swapchain.c d3d8_swapchain_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSwapChain8::Release");
        d3d9::release(ctx, this)
    }

    /// HRESULT (const RECT *src_rect; const RECT *dst_rect; HWND dst_window_override; const RGNDATA *dirty_region)
    // Wine: dlls/d3d8/swapchain.c d3d8_swapchain_Present
    #[win32_derive::dllexport]
    pub fn Present(
        ctx: &mut Context,
        this: u32,
        src_rect: u32,
        dst_rect: u32,
        dst_window_override: u32,
        dirty_region: u32,
    ) -> u32 {
        note("IDirect3DSwapChain8::Present");
        d3d9::IDirect3DSwapChain9::Present(
            ctx,
            this,
            src_rect,
            dst_rect,
            dst_window_override,
            dirty_region,
            0,
        )
    }

    /// HRESULT (UINT  BackBuffer; D3DBACKBUFFER_TYPE  Type; struct IDirect3DSurface8 ** ppBackBuffer)
    // Wine: dlls/d3d8/swapchain.c d3d8_swapchain_GetBackBuffer
    #[win32_derive::dllexport]
    pub fn GetBackBuffer(
        ctx: &mut Context,
        this: u32,
        BackBuffer: u32,
        Type: u32,
        ppBackBuffer: u32,
    ) -> u32 {
        note("IDirect3DSwapChain8::GetBackBuffer");
        d3d9::IDirect3DSwapChain9::GetBackBuffer(ctx, this, BackBuffer, Type, ppBackBuffer)
    }
}

/// IDirect3DSurface8: 11 methods.
pub mod IDirect3DSurface8 {
    use super::*;

    crate::com::com_methods!(
        "IDirect3DSurface8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "GetContainer",
            "GetDesc",
            "LockRect",
            "UnlockRect",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        crate::com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d8/surface.c d3d8_surface_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DSurface8::QueryInterface");
        qi(
            ctx,
            this,
            riid,
            ppvObject,
            "IDirect3DSurface8",
            &["IDirect3DResource8"],
        )
    }

    /// ULONG ()
    // Wine: dlls/d3d8/surface.c d3d8_surface_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSurface8::AddRef");
        d3d9::addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d8/surface.c d3d8_surface_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSurface8::Release");
        d3d9::release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice8 ** ppDevice)
    // Wine: dlls/d3d8/surface.c d3d8_surface_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DSurface8::GetDevice");
        d3d9::IDirect3DSurface9::GetDevice(ctx, this, ppDevice)
    }

    /// HRESULT (REFGUID refguid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d8/surface.c d3d8_surface_SetPrivateData
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DSurface8::SetPrivateData");
        d3d9::IDirect3DSurface9::SetPrivateData(ctx, this, refguid, data, data_size, flags)
    }

    /// HRESULT (REFGUID  refguid; void * pData; DWORD * pSizeOfData)
    // Wine: dlls/d3d8/surface.c d3d8_surface_GetPrivateData
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DSurface8::GetPrivateData");
        d3d9::IDirect3DSurface9::GetPrivateData(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID  refguid)
    // Wine: dlls/d3d8/surface.c d3d8_surface_FreePrivateData
    #[win32_derive::dllexport]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DSurface8::FreePrivateData");
        d3d9::IDirect3DSurface9::FreePrivateData(ctx, this, refguid)
    }

    /// HRESULT (REFIID  riid; void ** ppContainer)
    // Wine: dlls/d3d8/surface.c d3d8_surface_GetContainer
    #[win32_derive::dllexport]
    pub fn GetContainer(ctx: &mut Context, this: u32, riid: u32, ppContainer: u32) -> u32 {
        note("IDirect3DSurface8::GetContainer");
        super::get_container(ctx, this, riid, ppContainer)
    }

    /// HRESULT (D3DSURFACE_DESC * pDesc)
    // Wine: dlls/d3d8/surface.c d3d8_surface_GetDesc
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DSurface8::GetDesc");
        surface_desc(ctx, this, pDesc)
    }

    /// HRESULT (D3DLOCKED_RECT *locked_rect; const RECT *rect; DWORD flags)
    // Wine: dlls/d3d8/surface.c d3d8_surface_LockRect
    #[win32_derive::dllexport]
    pub fn LockRect(ctx: &mut Context, this: u32, locked_rect: u32, rect: u32, flags: u32) -> u32 {
        note("IDirect3DSurface8::LockRect");
        lock_rect(ctx, this, locked_rect, rect, flags)
    }

    /// HRESULT ()
    // Wine: dlls/d3d8/surface.c d3d8_surface_UnlockRect
    #[win32_derive::dllexport]
    pub fn UnlockRect(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSurface8::UnlockRect");
        d3d9::IDirect3DSurface9::UnlockRect(ctx, this)
    }
}

/// IDirect3DVolume8: 11 methods.
pub mod IDirect3DVolume8 {
    use super::*;

    crate::com::com_methods!(
        "IDirect3DVolume8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "GetContainer",
            "GetDesc",
            "LockBox",
            "UnlockBox",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        crate::com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d8/volume.c d3d8_volume_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVolume8::QueryInterface");
        qi(ctx, this, riid, ppvObject, "IDirect3DVolume8", &[])
    }

    /// ULONG ()
    // Wine: dlls/d3d8/volume.c d3d8_volume_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolume8::AddRef");
        d3d9::addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d8/volume.c d3d8_volume_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolume8::Release");
        d3d9::release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice8 ** ppDevice)
    // Wine: dlls/d3d8/volume.c d3d8_volume_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVolume8::GetDevice");
        d3d9::IDirect3DVolume9::GetDevice(ctx, this, ppDevice)
    }

    /// HRESULT (REFGUID refguid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d8/volume.c d3d8_volume_SetPrivateData
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DVolume8::SetPrivateData");
        d3d9::IDirect3DVolume9::SetPrivateData(ctx, this, refguid, data, data_size, flags)
    }

    /// HRESULT (REFGUID   refguid; void * pData; DWORD * pSizeOfData)
    // Wine: dlls/d3d8/volume.c d3d8_volume_GetPrivateData
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DVolume8::GetPrivateData");
        d3d9::IDirect3DVolume9::GetPrivateData(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID  refguid)
    // Wine: dlls/d3d8/volume.c d3d8_volume_FreePrivateData
    #[win32_derive::dllexport]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DVolume8::FreePrivateData");
        d3d9::IDirect3DVolume9::FreePrivateData(ctx, this, refguid)
    }

    /// HRESULT (REFIID  riid; void ** ppContainer)
    // Wine: dlls/d3d8/volume.c d3d8_volume_GetContainer
    #[win32_derive::dllexport]
    pub fn GetContainer(ctx: &mut Context, this: u32, riid: u32, ppContainer: u32) -> u32 {
        note("IDirect3DVolume8::GetContainer");
        super::get_container(ctx, this, riid, ppContainer)
    }

    /// HRESULT (D3DVOLUME_DESC * pDesc)
    // Wine: dlls/d3d8/volume.c d3d8_volume_GetDesc
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DVolume8::GetDesc");
        volume_desc(ctx, this, pDesc)
    }

    /// HRESULT (D3DLOCKED_BOX *locked_box; const D3DBOX *box; DWORD flags)
    // Wine: dlls/d3d8/volume.c d3d8_volume_LockBox
    #[win32_derive::dllexport]
    pub fn LockBox(ctx: &mut Context, this: u32, locked_box: u32, box_: u32, flags: u32) -> u32 {
        note("IDirect3DVolume8::LockBox");
        d3d9::IDirect3DVolume9::LockBox(ctx, this, locked_box, box_, flags)
    }

    /// HRESULT ()
    // Wine: dlls/d3d8/volume.c d3d8_volume_UnlockBox
    #[win32_derive::dllexport]
    pub fn UnlockBox(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolume8::UnlockBox");
        d3d9::IDirect3DVolume9::UnlockBox(ctx, this)
    }
}

/// IDirect3DVertexBuffer8: 14 methods.
pub mod IDirect3DVertexBuffer8 {
    use super::*;

    crate::com::com_methods!(
        "IDirect3DVertexBuffer8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "Lock",
            "Unlock",
            "GetDesc",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        crate::com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVertexBuffer8::QueryInterface");
        qi(
            ctx,
            this,
            riid,
            ppvObject,
            "IDirect3DVertexBuffer8",
            &["IDirect3DResource8"],
        )
    }

    /// ULONG ()
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer8::AddRef");
        d3d9::addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer8::Release");
        super::release_buffer(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice8 ** ppDevice)
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVertexBuffer8::GetDevice");
        d3d9::IDirect3DVertexBuffer9::GetDevice(ctx, this, ppDevice)
    }

    /// HRESULT (REFGUID refguid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_SetPrivateData
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DVertexBuffer8::SetPrivateData");
        d3d9::IDirect3DVertexBuffer9::SetPrivateData(ctx, this, refguid, data, data_size, flags)
    }

    /// HRESULT (REFGUID  refguid; void * pData; DWORD * pSizeOfData)
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_GetPrivateData
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DVertexBuffer8::GetPrivateData");
        d3d9::IDirect3DVertexBuffer9::GetPrivateData(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID  refguid)
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_FreePrivateData
    #[win32_derive::dllexport]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DVertexBuffer8::FreePrivateData");
        d3d9::IDirect3DVertexBuffer9::FreePrivateData(ctx, this, refguid)
    }

    /// DWORD (DWORD  PriorityNew)
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_SetPriority
    #[win32_derive::dllexport]
    pub fn SetPriority(ctx: &mut Context, this: u32, PriorityNew: u32) -> u32 {
        note("IDirect3DVertexBuffer8::SetPriority");
        d3d9::IDirect3DVertexBuffer9::SetPriority(ctx, this, PriorityNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_GetPriority
    #[win32_derive::dllexport]
    pub fn GetPriority(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer8::GetPriority");
        d3d9::IDirect3DVertexBuffer9::GetPriority(ctx, this)
    }

    /// void ()
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_PreLoad
    #[win32_derive::dllexport]
    pub fn PreLoad(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer8::PreLoad");
        d3d9::IDirect3DVertexBuffer9::PreLoad(ctx, this);
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_GetType
    #[win32_derive::dllexport]
    pub fn GetType(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer8::GetType");
        d3d9::IDirect3DVertexBuffer9::GetType(ctx, this)
    }

    /// HRESULT (UINT  OffsetToLock; UINT  SizeToLock; BYTE ** ppbData; DWORD  Flags)
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_Lock
    #[win32_derive::dllexport]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        OffsetToLock: u32,
        SizeToLock: u32,
        ppbData: u32,
        Flags: u32,
    ) -> u32 {
        note("IDirect3DVertexBuffer8::Lock");
        let Flags = super::filter_discard(this, Flags);
        d3d9::IDirect3DVertexBuffer9::Lock(ctx, this, OffsetToLock, SizeToLock, ppbData, Flags)
    }

    /// HRESULT ()
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_Unlock
    #[win32_derive::dllexport]
    pub fn Unlock(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer8::Unlock");
        d3d9::IDirect3DVertexBuffer9::Unlock(ctx, this)
    }

    /// HRESULT (D3DVERTEXBUFFER_DESC  * pDesc)
    // Wine: dlls/d3d8/buffer.c d3d8_vertexbuffer_GetDesc
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DVertexBuffer8::GetDesc");
        d3d9::IDirect3DVertexBuffer9::GetDesc(ctx, this, pDesc)
    }
}

/// IDirect3DIndexBuffer8: 14 methods.
pub mod IDirect3DIndexBuffer8 {
    use super::*;

    crate::com::com_methods!(
        "IDirect3DIndexBuffer8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "Lock",
            "Unlock",
            "GetDesc",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        crate::com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DIndexBuffer8::QueryInterface");
        qi(
            ctx,
            this,
            riid,
            ppvObject,
            "IDirect3DIndexBuffer8",
            &["IDirect3DResource8"],
        )
    }

    /// ULONG ()
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer8::AddRef");
        d3d9::addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer8::Release");
        super::release_buffer(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice8 ** ppDevice)
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DIndexBuffer8::GetDevice");
        d3d9::IDirect3DIndexBuffer9::GetDevice(ctx, this, ppDevice)
    }

    /// HRESULT (REFGUID refguid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_SetPrivateData
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DIndexBuffer8::SetPrivateData");
        d3d9::IDirect3DIndexBuffer9::SetPrivateData(ctx, this, refguid, data, data_size, flags)
    }

    /// HRESULT (REFGUID  refguid; void * pData; DWORD * pSizeOfData)
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_GetPrivateData
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DIndexBuffer8::GetPrivateData");
        d3d9::IDirect3DIndexBuffer9::GetPrivateData(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID  refguid)
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_FreePrivateData
    #[win32_derive::dllexport]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DIndexBuffer8::FreePrivateData");
        d3d9::IDirect3DIndexBuffer9::FreePrivateData(ctx, this, refguid)
    }

    /// DWORD (DWORD  PriorityNew)
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_SetPriority
    #[win32_derive::dllexport]
    pub fn SetPriority(ctx: &mut Context, this: u32, PriorityNew: u32) -> u32 {
        note("IDirect3DIndexBuffer8::SetPriority");
        d3d9::IDirect3DIndexBuffer9::SetPriority(ctx, this, PriorityNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_GetPriority
    #[win32_derive::dllexport]
    pub fn GetPriority(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer8::GetPriority");
        d3d9::IDirect3DIndexBuffer9::GetPriority(ctx, this)
    }

    /// void ()
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_PreLoad
    #[win32_derive::dllexport]
    pub fn PreLoad(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer8::PreLoad");
        d3d9::IDirect3DIndexBuffer9::PreLoad(ctx, this);
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_GetType
    #[win32_derive::dllexport]
    pub fn GetType(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer8::GetType");
        d3d9::IDirect3DIndexBuffer9::GetType(ctx, this)
    }

    /// HRESULT (UINT  OffsetToLock; UINT  SizeToLock; BYTE ** ppbData; DWORD  Flags)
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_Lock
    #[win32_derive::dllexport]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        OffsetToLock: u32,
        SizeToLock: u32,
        ppbData: u32,
        Flags: u32,
    ) -> u32 {
        note("IDirect3DIndexBuffer8::Lock");
        let Flags = super::filter_discard(this, Flags);
        d3d9::IDirect3DIndexBuffer9::Lock(ctx, this, OffsetToLock, SizeToLock, ppbData, Flags)
    }

    /// HRESULT ()
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_Unlock
    #[win32_derive::dllexport]
    pub fn Unlock(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer8::Unlock");
        d3d9::IDirect3DIndexBuffer9::Unlock(ctx, this)
    }

    /// HRESULT (D3DINDEXBUFFER_DESC * pDesc)
    // Wine: dlls/d3d8/buffer.c d3d8_indexbuffer_GetDesc
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DIndexBuffer8::GetDesc");
        d3d9::IDirect3DIndexBuffer9::GetDesc(ctx, this, pDesc)
    }
}

/// IDirect3DTexture8: 19 methods.
pub mod IDirect3DTexture8 {
    use super::*;

    crate::com::com_methods!(
        "IDirect3DTexture8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "SetLOD",
            "GetLOD",
            "GetLevelCount",
            "GetLevelDesc",
            "GetSurfaceLevel",
            "LockRect",
            "UnlockRect",
            "AddDirtyRect",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        crate::com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DTexture8::QueryInterface");
        qi(
            ctx,
            this,
            riid,
            ppvObject,
            "IDirect3DTexture8",
            &["IDirect3DBaseTexture8", "IDirect3DResource8"],
        )
    }

    /// ULONG ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture8::AddRef");
        d3d9::addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture8::Release");
        d3d9::release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice8 ** ppDevice)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DTexture8::GetDevice");
        d3d9::IDirect3DTexture9::GetDevice(ctx, this, ppDevice)
    }

    /// HRESULT (REFGUID refguid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_SetPrivateData
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DTexture8::SetPrivateData");
        d3d9::IDirect3DTexture9::SetPrivateData(ctx, this, refguid, data, data_size, flags)
    }

    /// HRESULT (REFGUID  refguid; void * pData; DWORD * pSizeOfData)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_GetPrivateData
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DTexture8::GetPrivateData");
        d3d9::IDirect3DTexture9::GetPrivateData(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID  refguid)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_FreePrivateData
    #[win32_derive::dllexport]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DTexture8::FreePrivateData");
        d3d9::IDirect3DTexture9::FreePrivateData(ctx, this, refguid)
    }

    /// DWORD (DWORD  PriorityNew)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_SetPriority
    #[win32_derive::dllexport]
    pub fn SetPriority(ctx: &mut Context, this: u32, PriorityNew: u32) -> u32 {
        note("IDirect3DTexture8::SetPriority");
        d3d9::IDirect3DTexture9::SetPriority(ctx, this, PriorityNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_GetPriority
    #[win32_derive::dllexport]
    pub fn GetPriority(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture8::GetPriority");
        d3d9::IDirect3DTexture9::GetPriority(ctx, this)
    }

    /// void ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_PreLoad
    #[win32_derive::dllexport]
    pub fn PreLoad(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture8::PreLoad");
        d3d9::IDirect3DTexture9::PreLoad(ctx, this);
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_GetType
    #[win32_derive::dllexport]
    pub fn GetType(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture8::GetType");
        d3d9::IDirect3DTexture9::GetType(ctx, this)
    }

    /// DWORD (DWORD  LODNew)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_SetLOD
    #[win32_derive::dllexport]
    pub fn SetLOD(ctx: &mut Context, this: u32, LODNew: u32) -> u32 {
        note("IDirect3DTexture8::SetLOD");
        d3d9::IDirect3DTexture9::SetLOD(ctx, this, LODNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_GetLOD
    #[win32_derive::dllexport]
    pub fn GetLOD(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture8::GetLOD");
        d3d9::IDirect3DTexture9::GetLOD(ctx, this)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_GetLevelCount
    #[win32_derive::dllexport]
    pub fn GetLevelCount(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture8::GetLevelCount");
        d3d9::IDirect3DTexture9::GetLevelCount(ctx, this)
    }

    /// HRESULT (UINT  Level; D3DSURFACE_DESC * pDesc)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_GetLevelDesc
    #[win32_derive::dllexport]
    pub fn GetLevelDesc(ctx: &mut Context, this: u32, Level: u32, pDesc: u32) -> u32 {
        note("IDirect3DTexture8::GetLevelDesc");
        // D3DSURFACE_DESC8 has Size.
        let mut s = 0;
        let level = d3d9::lock()
            .objects
            .get(&this)
            .map(|o| o.children.clone())
            .unwrap_or_default();
        if let Some(&l) = level.get(Level as usize) {
            s = l;
        }
        if s == 0 {
            return D3DERR_INVALIDCALL;
        }
        surface_desc(ctx, s, pDesc)
    }

    /// HRESULT (UINT  Level; IDirect3DSurface8 ** ppSurfaceLevel)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_GetSurfaceLevel
    #[win32_derive::dllexport]
    pub fn GetSurfaceLevel(ctx: &mut Context, this: u32, Level: u32, ppSurfaceLevel: u32) -> u32 {
        note("IDirect3DTexture8::GetSurfaceLevel");
        d3d9::IDirect3DTexture9::GetSurfaceLevel(ctx, this, Level, ppSurfaceLevel)
    }

    /// HRESULT (UINT level; D3DLOCKED_RECT *locked_rect; const RECT *rect; DWORD flags)
    #[win32_derive::dllexport]
    pub fn LockRect(
        ctx: &mut Context,
        this: u32,
        level: u32,
        locked_rect: u32,
        rect: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DTexture8::LockRect");
        // Wine: dlls/d3d8/texture.c d3d8_texture_2d_LockRect: the level's surface's LockRect.
        let s = d3d9::lock()
            .objects
            .get(&this)
            .and_then(|o| o.children.get(level as usize).copied());
        let Some(s) = s else {
            return D3DERR_INVALIDCALL;
        };
        lock_rect(ctx, s, locked_rect, rect, flags)
    }

    /// HRESULT (UINT  Level)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_UnlockRect
    #[win32_derive::dllexport]
    pub fn UnlockRect(ctx: &mut Context, this: u32, Level: u32) -> u32 {
        note("IDirect3DTexture8::UnlockRect");
        d3d9::IDirect3DTexture9::UnlockRect(ctx, this, Level)
    }

    /// HRESULT (const RECT *dirty_rect)
    // Wine: dlls/d3d8/texture.c d3d8_texture_2d_AddDirtyRect
    #[win32_derive::dllexport]
    pub fn AddDirtyRect(ctx: &mut Context, this: u32, dirty_rect: u32) -> u32 {
        note("IDirect3DTexture8::AddDirtyRect");
        d3d9::IDirect3DTexture9::AddDirtyRect(ctx, this, dirty_rect)
    }
}

/// IDirect3DCubeTexture8: 19 methods.
pub mod IDirect3DCubeTexture8 {
    use super::*;

    crate::com::com_methods!(
        "IDirect3DCubeTexture8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "SetLOD",
            "GetLOD",
            "GetLevelCount",
            "GetLevelDesc",
            "GetCubeMapSurface",
            "LockRect",
            "UnlockRect",
            "AddDirtyRect",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        crate::com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DCubeTexture8::QueryInterface");
        qi(
            ctx,
            this,
            riid,
            ppvObject,
            "IDirect3DCubeTexture8",
            &["IDirect3DBaseTexture8", "IDirect3DResource8"],
        )
    }

    /// ULONG ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture8::AddRef");
        d3d9::addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture8::Release");
        d3d9::release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice8 ** ppDevice)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DCubeTexture8::GetDevice");
        d3d9::IDirect3DCubeTexture9::GetDevice(ctx, this, ppDevice)
    }

    /// HRESULT (REFGUID refguid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_SetPrivateData
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture8::SetPrivateData");
        d3d9::IDirect3DCubeTexture9::SetPrivateData(ctx, this, refguid, data, data_size, flags)
    }

    /// HRESULT (REFGUID  refguid; void * pData; DWORD * pSizeOfData)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_GetPrivateData
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture8::GetPrivateData");
        d3d9::IDirect3DCubeTexture9::GetPrivateData(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID  refguid)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_FreePrivateData
    #[win32_derive::dllexport]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DCubeTexture8::FreePrivateData");
        d3d9::IDirect3DCubeTexture9::FreePrivateData(ctx, this, refguid)
    }

    /// DWORD (DWORD  PriorityNew)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_SetPriority
    #[win32_derive::dllexport]
    pub fn SetPriority(ctx: &mut Context, this: u32, PriorityNew: u32) -> u32 {
        note("IDirect3DCubeTexture8::SetPriority");
        d3d9::IDirect3DCubeTexture9::SetPriority(ctx, this, PriorityNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_GetPriority
    #[win32_derive::dllexport]
    pub fn GetPriority(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture8::GetPriority");
        d3d9::IDirect3DCubeTexture9::GetPriority(ctx, this)
    }

    /// void ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_PreLoad
    #[win32_derive::dllexport]
    pub fn PreLoad(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture8::PreLoad");
        d3d9::IDirect3DCubeTexture9::PreLoad(ctx, this);
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_GetType
    #[win32_derive::dllexport]
    pub fn GetType(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture8::GetType");
        d3d9::IDirect3DCubeTexture9::GetType(ctx, this)
    }

    /// DWORD (DWORD  LODNew)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_SetLOD
    #[win32_derive::dllexport]
    pub fn SetLOD(ctx: &mut Context, this: u32, LODNew: u32) -> u32 {
        note("IDirect3DCubeTexture8::SetLOD");
        d3d9::IDirect3DCubeTexture9::SetLOD(ctx, this, LODNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_GetLOD
    #[win32_derive::dllexport]
    pub fn GetLOD(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture8::GetLOD");
        d3d9::IDirect3DCubeTexture9::GetLOD(ctx, this)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_GetLevelCount
    #[win32_derive::dllexport]
    pub fn GetLevelCount(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture8::GetLevelCount");
        d3d9::IDirect3DCubeTexture9::GetLevelCount(ctx, this)
    }

    /// HRESULT (UINT  Level; D3DSURFACE_DESC * pDesc)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_GetLevelDesc
    #[win32_derive::dllexport]
    pub fn GetLevelDesc(ctx: &mut Context, this: u32, Level: u32, pDesc: u32) -> u32 {
        note("IDirect3DCubeTexture8::GetLevelDesc");
        // Wine: wined3d_texture_get_sub_resource of level `Level` of the first face; a level
        // past the texture's levels is D3DERR_INVALIDCALL (the children hold every face's
        // levels, face by face, so a plain index ran into the other faces; issue 1041).
        // D3DSURFACE_DESC8 has Size.
        match d3d9::level(this, 0, Level) {
            Some(s) => surface_desc(ctx, s, pDesc),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (D3DCUBEMAP_FACES  FaceType; UINT  Level; IDirect3DSurface8 ** ppCubeMapSurface)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_GetCubeMapSurface
    #[win32_derive::dllexport]
    pub fn GetCubeMapSurface(
        ctx: &mut Context,
        this: u32,
        FaceType: u32,
        Level: u32,
        ppCubeMapSurface: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture8::GetCubeMapSurface");
        d3d9::IDirect3DCubeTexture9::GetCubeMapSurface(ctx, this, FaceType, Level, ppCubeMapSurface)
    }

    /// HRESULT (D3DCUBEMAP_FACES face; UINT level; D3DLOCKED_RECT *locked_rect; const RECT *rect; DWORD flags)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_LockRect
    #[win32_derive::dllexport]
    pub fn LockRect(
        ctx: &mut Context,
        this: u32,
        face: u32,
        level: u32,
        locked_rect: u32,
        rect: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture8::LockRect");
        match d3d9::level(this, face, level) {
            Some(surface) => super::lock_rect(ctx, surface, locked_rect, rect, flags),
            None => {
                if locked_rect != 0 {
                    ctx.memory.write::<[u32; 2]>(locked_rect, [0, 0]);
                }
                D3DERR_INVALIDCALL
            }
        }
    }

    /// HRESULT (D3DCUBEMAP_FACES  FaceType; UINT  Level)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_UnlockRect
    #[win32_derive::dllexport]
    pub fn UnlockRect(ctx: &mut Context, this: u32, FaceType: u32, Level: u32) -> u32 {
        note("IDirect3DCubeTexture8::UnlockRect");
        d3d9::IDirect3DCubeTexture9::UnlockRect(ctx, this, FaceType, Level)
    }

    /// HRESULT (D3DCUBEMAP_FACES face; const RECT *dirty_rect)
    // Wine: dlls/d3d8/texture.c d3d8_texture_cube_AddDirtyRect
    #[win32_derive::dllexport]
    pub fn AddDirtyRect(ctx: &mut Context, this: u32, face: u32, dirty_rect: u32) -> u32 {
        note("IDirect3DCubeTexture8::AddDirtyRect");
        d3d9::IDirect3DCubeTexture9::AddDirtyRect(ctx, this, face, dirty_rect)
    }
}

/// IDirect3DVolumeTexture8: 19 methods.
pub mod IDirect3DVolumeTexture8 {
    use super::*;

    crate::com::com_methods!(
        "IDirect3DVolumeTexture8",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "SetLOD",
            "GetLOD",
            "GetLevelCount",
            "GetLevelDesc",
            "GetVolumeLevel",
            "LockBox",
            "UnlockBox",
            "AddDirtyBox",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        crate::com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVolumeTexture8::QueryInterface");
        qi(
            ctx,
            this,
            riid,
            ppvObject,
            "IDirect3DVolumeTexture8",
            &["IDirect3DBaseTexture8", "IDirect3DResource8"],
        )
    }

    /// ULONG ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture8::AddRef");
        d3d9::addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture8::Release");
        d3d9::release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice8 ** ppDevice)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVolumeTexture8::GetDevice");
        d3d9::IDirect3DVolumeTexture9::GetDevice(ctx, this, ppDevice)
    }

    /// HRESULT (REFGUID refguid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_SetPrivateData
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DVolumeTexture8::SetPrivateData");
        d3d9::IDirect3DVolumeTexture9::SetPrivateData(ctx, this, refguid, data, data_size, flags)
    }

    /// HRESULT (REFGUID  refguid; void * pData; DWORD * pSizeOfData)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_GetPrivateData
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DVolumeTexture8::GetPrivateData");
        d3d9::IDirect3DVolumeTexture9::GetPrivateData(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID  refguid)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_FreePrivateData
    #[win32_derive::dllexport]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DVolumeTexture8::FreePrivateData");
        d3d9::IDirect3DVolumeTexture9::FreePrivateData(ctx, this, refguid)
    }

    /// DWORD (DWORD  PriorityNew)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_SetPriority
    #[win32_derive::dllexport]
    pub fn SetPriority(ctx: &mut Context, this: u32, PriorityNew: u32) -> u32 {
        note("IDirect3DVolumeTexture8::SetPriority");
        d3d9::IDirect3DVolumeTexture9::SetPriority(ctx, this, PriorityNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_GetPriority
    #[win32_derive::dllexport]
    pub fn GetPriority(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture8::GetPriority");
        d3d9::IDirect3DVolumeTexture9::GetPriority(ctx, this)
    }

    /// void ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_PreLoad
    #[win32_derive::dllexport]
    pub fn PreLoad(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture8::PreLoad");
        d3d9::IDirect3DVolumeTexture9::PreLoad(ctx, this);
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_GetType
    #[win32_derive::dllexport]
    pub fn GetType(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture8::GetType");
        d3d9::IDirect3DVolumeTexture9::GetType(ctx, this)
    }

    /// DWORD (DWORD  LODNew)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_SetLOD
    #[win32_derive::dllexport]
    pub fn SetLOD(ctx: &mut Context, this: u32, LODNew: u32) -> u32 {
        note("IDirect3DVolumeTexture8::SetLOD");
        d3d9::IDirect3DVolumeTexture9::SetLOD(ctx, this, LODNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_GetLOD
    #[win32_derive::dllexport]
    pub fn GetLOD(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture8::GetLOD");
        d3d9::IDirect3DVolumeTexture9::GetLOD(ctx, this)
    }

    /// DWORD ()
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_GetLevelCount
    #[win32_derive::dllexport]
    pub fn GetLevelCount(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture8::GetLevelCount");
        d3d9::IDirect3DVolumeTexture9::GetLevelCount(ctx, this)
    }

    /// HRESULT (UINT  Level; D3DVOLUME_DESC * pDesc)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_GetLevelDesc
    #[win32_derive::dllexport]
    pub fn GetLevelDesc(ctx: &mut Context, this: u32, Level: u32, pDesc: u32) -> u32 {
        note("IDirect3DVolumeTexture8::GetLevelDesc");
        let level = d3d9::lock()
            .objects
            .get(&this)
            .and_then(|o| o.children.get(Level as usize).copied());
        let Some(v) = level else {
            return D3DERR_INVALIDCALL;
        };
        volume_desc(ctx, v, pDesc)
    }

    /// HRESULT (UINT  Level; IDirect3DVolume8 ** ppVolumeLevel)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_GetVolumeLevel
    #[win32_derive::dllexport]
    pub fn GetVolumeLevel(ctx: &mut Context, this: u32, Level: u32, ppVolumeLevel: u32) -> u32 {
        note("IDirect3DVolumeTexture8::GetVolumeLevel");
        d3d9::IDirect3DVolumeTexture9::GetVolumeLevel(ctx, this, Level, ppVolumeLevel)
    }

    /// HRESULT (UINT level; D3DLOCKED_BOX *locked_box; const D3DBOX *box; DWORD flags)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_LockBox
    #[win32_derive::dllexport]
    pub fn LockBox(
        ctx: &mut Context,
        this: u32,
        level: u32,
        locked_box: u32,
        box_: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DVolumeTexture8::LockBox");
        d3d9::IDirect3DVolumeTexture9::LockBox(ctx, this, level, locked_box, box_, flags)
    }

    /// HRESULT (UINT  Level)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_UnlockBox
    #[win32_derive::dllexport]
    pub fn UnlockBox(ctx: &mut Context, this: u32, Level: u32) -> u32 {
        note("IDirect3DVolumeTexture8::UnlockBox");
        d3d9::IDirect3DVolumeTexture9::UnlockBox(ctx, this, Level)
    }

    /// HRESULT (const D3DBOX *dirty_box)
    // Wine: dlls/d3d8/texture.c d3d8_texture_3d_AddDirtyBox
    #[win32_derive::dllexport]
    pub fn AddDirtyBox(ctx: &mut Context, this: u32, dirty_box: u32) -> u32 {
        note("IDirect3DVolumeTexture8::AddDirtyBox");
        d3d9::IDirect3DVolumeTexture9::AddDirtyBox(ctx, this, dirty_box)
    }
}
