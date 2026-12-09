//! Types defined in the DirectDraw API.

use crate::{ABIReturn, dllexport::win32flags};

/// DirectDraw's HRESULTs: DD_OK, the COM codes it shares (DDERR_INVALIDPARAMS is E_INVALIDARG,
/// DDERR_UNSUPPORTED E_NOTIMPL, DDERR_GENERIC E_FAIL), and every DDERR_ code of Wine's
/// include/ddraw.h (MAKE_DDHRESULT(n) = 0x88760000 + n).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[repr(u32)]
pub enum DD {
    OK = 0,
    E_NOINTERFACE = 0x80004002,
    CLASS_E_NOAGGREGATION = 0x80040110,
    ERR_INVALIDPARAMS = 0x80070057,
    ERR_UNSUPPORTED = 0x80004001,
    ERR_GENERIC = 0x80004005,
    ERR_OUTOFMEMORY = 0x8007000e,
    /// wined3d's WINED3DERR_INVALIDCALL, which some ddraw methods pass on.
    D3DERR_INVALIDCALL = 0x8876086c,
    ERR_ALREADYINITIALIZED = 0x88760005,
    ERR_CANNOTATTACHSURFACE = 0x8876000a,
    ERR_CANNOTDETACHSURFACE = 0x88760014,
    ERR_CURRENTLYNOTAVAIL = 0x88760028,
    ERR_EXCEPTION = 0x88760037,
    ERR_HEIGHTALIGN = 0x8876005a,
    ERR_INCOMPATIBLEPRIMARY = 0x8876005f,
    ERR_INVALIDCAPS = 0x88760064,
    ERR_INVALIDCLIPLIST = 0x8876006e,
    ERR_INVALIDMODE = 0x88760078,
    ERR_INVALIDOBJECT = 0x88760082,
    ERR_INVALIDPIXELFORMAT = 0x88760091,
    ERR_INVALIDRECT = 0x88760096,
    ERR_LOCKEDSURFACES = 0x887600a0,
    ERR_NOALPHAHW = 0x887600b4,
    ERR_NOSTEREOHARDWARE = 0x887600b5,
    ERR_NOSURFACELEFT = 0x887600b6,
    ERR_NOCLIPLIST = 0x887600cd,
    ERR_NOCOLORCONVHW = 0x887600d2,
    ERR_NOCOOPERATIVELEVELSET = 0x887600d4,
    ERR_NOCOLORKEY = 0x887600d7,
    ERR_NOCOLORKEYHW = 0x887600dc,
    ERR_NODIRECTDRAWSUPPORT = 0x887600de,
    ERR_NOEXCLUSIVEMODE = 0x887600e1,
    ERR_NOFLIPHW = 0x887600e6,
    ERR_NOGDI = 0x887600f0,
    ERR_NOMIRRORHW = 0x887600fa,
    ERR_NOTFOUND = 0x887600ff,
    ERR_NOOVERLAYHW = 0x88760104,
    ERR_OVERLAPPINGRECTS = 0x8876010e,
    ERR_NORASTEROPHW = 0x88760118,
    ERR_NOROTATIONHW = 0x88760122,
    ERR_NOSTRETCHHW = 0x88760136,
    ERR_NOTEXTUREHW = 0x8876014a,
    ERR_NOVSYNCHW = 0x8876014f,
    ERR_NOZBUFFERHW = 0x88760154,
    ERR_NOZOVERLAYHW = 0x8876015e,
    ERR_OUTOFCAPS = 0x88760168,
    ERR_OUTOFVIDEOMEMORY = 0x8876017c,
    ERR_OVERLAYCANTCLIP = 0x8876017e,
    ERR_OVERLAYCOLORKEYONLYONEACTIVE = 0x88760180,
    ERR_PALETTEBUSY = 0x88760183,
    ERR_COLORKEYNOTSET = 0x88760190,
    ERR_SURFACEALREADYATTACHED = 0x8876019a,
    ERR_SURFACEALREADYDEPENDENT = 0x887601a4,
    ERR_SURFACEBUSY = 0x887601ae,
    ERR_CANTLOCKSURFACE = 0x887601b3,
    ERR_SURFACEISOBSCURED = 0x887601b8,
    ERR_SURFACELOST = 0x887601c2,
    ERR_SURFACENOTATTACHED = 0x887601cc,
    ERR_TOOBIGHEIGHT = 0x887601d6,
    ERR_TOOBIGSIZE = 0x887601e0,
    ERR_TOOBIGWIDTH = 0x887601ea,
    ERR_UNSUPPORTEDFORMAT = 0x887601fe,
    ERR_UNSUPPORTEDMASK = 0x88760208,
    ERR_INVALIDSTREAM = 0x88760209,
    ERR_VERTICALBLANKINPROGRESS = 0x88760219,
    ERR_WASSTILLDRAWING = 0x8876021c,
    ERR_DDSCAPSCOMPLEXREQUIRED = 0x8876021e,
    ERR_XALIGN = 0x88760230,
    ERR_INVALIDDIRECTDRAWGUID = 0x88760231,
    ERR_DIRECTDRAWALREADYCREATED = 0x88760232,
    ERR_NODIRECTDRAWHW = 0x88760233,
    ERR_PRIMARYSURFACEALREADYEXISTS = 0x88760234,
    ERR_NOEMULATION = 0x88760235,
    ERR_REGIONTOOSMALL = 0x88760236,
    ERR_CLIPPERISUSINGHWND = 0x88760237,
    ERR_NOCLIPPERATTACHED = 0x88760238,
    ERR_NOHWND = 0x88760239,
    ERR_HWNDSUBCLASSED = 0x8876023a,
    ERR_HWNDALREADYSET = 0x8876023b,
    ERR_NOPALETTEATTACHED = 0x8876023c,
    // provenance: wine-data include/d3d.h D3DERR_SURFACENOTINVIDMEM (LGPL-2.1-or-later)
    /// Direct3D's D3DERR_SURFACENOTINVIDMEM (a HAL device on a surface not in video memory),
    /// which surface QueryInterface for a device GUID passes on (d3dim).
    D3DERR_SURFACENOTINVIDMEM = 0x887602eb,
    ERR_NOPALETTEHW = 0x8876023d,
    ERR_BLTFASTCANTCLIP = 0x8876023e,
    ERR_NOBLTHW = 0x8876023f,
    ERR_NODDROPSHW = 0x88760240,
    ERR_OVERLAYNOTVISIBLE = 0x88760241,
    ERR_NOOVERLAYDEST = 0x88760242,
    ERR_INVALIDPOSITION = 0x88760243,
    ERR_NOTAOVERLAYSURFACE = 0x88760244,
    ERR_EXCLUSIVEMODEALREADYSET = 0x88760245,
    ERR_NOTFLIPPABLE = 0x88760246,
    ERR_CANTDUPLICATE = 0x88760247,
    ERR_NOTLOCKED = 0x88760248,
    ERR_CANTCREATEDC = 0x88760249,
    ERR_NODC = 0x8876024a,
    ERR_WRONGMODE = 0x8876024b,
    ERR_IMPLICITLYCREATED = 0x8876024c,
    ERR_NOTPALETTIZED = 0x8876024d,
    ERR_UNSUPPORTEDMODE = 0x8876024e,
    ERR_NOMIPMAPHW = 0x8876024f,
    ERR_INVALIDSURFACETYPE = 0x88760250,
    ERR_NOOPTIMIZEHW = 0x88760258,
    ERR_NOTLOADED = 0x88760259,
    ERR_NOFOCUSWINDOW = 0x8876025a,
    ERR_NOTONMIPMAPSUBLEVEL = 0x8876025b,
    ERR_DCALREADYCREATED = 0x8876026c,
    ERR_NONONLOCALVIDMEM = 0x88760276,
    ERR_CANTPAGELOCK = 0x88760280,
    ERR_CANTPAGEUNLOCK = 0x88760294,
    ERR_NOTPAGELOCKED = 0x887602a8,
    ERR_MOREDATA = 0x887602b2,
    ERR_EXPIRED = 0x887602b3,
    ERR_TESTFINISHED = 0x887602b4,
    ERR_NEWMODE = 0x887602b5,
    ERR_VIDEONOTACTIVE = 0x887602b7,
    ERR_NOMONITORINFORMATION = 0x887602b8,
    ERR_NODRIVERSUPPORT = 0x887602b9,
    ERR_DEVICEDOESNTOWNSURFACE = 0x887602bb,
}

/// DDCKEY_* flags, selecting which of a surface's color keys an operation
/// refers to.
pub const DDCKEY_DESTOVERLAY: u32 = 0x0001;
pub const DDCKEY_DESTBLT: u32 = 0x0002;
pub const DDCKEY_SRCOVERLAY: u32 = 0x0004;
pub const DDCKEY_SRCBLT: u32 = 0x0008;

impl Into<ABIReturn> for DD {
    fn into(self) -> ABIReturn {
        (self as u32).into()
    }
}

#[repr(C)]
#[derive(
    Clone,
    Debug,
    Default,
    zerocopy::FromBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
    zerocopy::IntoBytes,
)]
pub struct DDSCAPS2 {
    pub dwCaps: DDSCAPS,
    pub dwCaps2: u32,
    pub dwCaps3: u32,
    pub dwCaps4: u32,
}

win32flags! {
    pub struct DDSCAPS {
        const ALPHA = 0x00000002;
        const BACKBUFFER = 0x00000004;
        const COMPLEX = 0x00000008;
        const FLIP = 0x00000010;
        const FRONTBUFFER = 0x00000020;
        const OFFSCREENPLAIN = 0x00000040;
        const OVERLAY = 0x00000080;
        const PALETTE = 0x00000100;
        const PRIMARYSURFACE = 0x00000200;
        const PRIMARYSURFACELEFT = 0x00000400;
        const SYSTEMMEMORY = 0x00000800;
        const TEXTURE = 0x00001000;
        const _3DDEVICE = 0x00002000;
        const VIDEOMEMORY = 0x00004000;
        const VISIBLE = 0x00008000;
        const WRITEONLY = 0x00010000;
        const ZBUFFER = 0x00020000;
        const OWNDC = 0x00040000;
        const LIVEVIDEO = 0x00080000;
        const HWCODEC = 0x00100000;
        const MODEX = 0x00200000;
        const MIPMAP = 0x00400000;
        const ALLOCONLOAD = 0x04000000;
        const VIDEOPORT = 0x08000000;
        const LOCALVIDMEM = 0x10000000;
        const NONLOCALVIDMEM = 0x20000000;
        const STANDARDVGAMODE = 0x40000000;
    }
}

win32flags! {
    pub struct DDSD {
        const CAPS = 0x00000001;
        const HEIGHT = 0x00000002;
        const WIDTH = 0x00000004;
        const PITCH = 0x00000008;
        const BACKBUFFERCOUNT = 0x00000020;
        const ZBUFFERBITDEPTH = 0x00000040;
        const ALPHABITDEPTH = 0x00000080;
        const LPSURFACE = 0x00000800;
        const PIXELFORMAT = 0x00001000;
        const CKDESTOVERLAY = 0x00002000;
        const CKDESTBLT = 0x00004000;
        const CKSRCOVERLAY= 0x00008000;
        const CKSRCBLT = 0x00010000;
        const MIPMAPCOUNT = 0x00020000;
        const REFRESHRATE = 0x00040000;
        const LINEARSIZE = 0x00080000;
        const TEXTURESTAGE = 0x00100000;
        const FVF = 0x00200000;
        const SRCVBHANDLE = 0x00400000;
        const DEPTH = 0x00800000;
    }
}

win32flags! {
    pub struct DDPCAPS {
        const _4BIT = 0x00000001;
        const _8BITENTRIES = 0x00000002;
        const _8BIT = 0x00000004;
        const INITIALIZE = 0x00000008;
        const PRIMARYSURFACE = 0x00000010;
        const PRIMARYSURFACELEFT = 0x00000020;
        const ALLOW256 = 0x00000040;
        const VSYNC = 0x00000080;
        const _1BIT = 0x00000100;
        const _2BIT = 0x00000200;
        const ALPHA =  0x00000400;
    }
}

win32flags! {
    pub struct DDLOCK {
        const SURFACEMEMORYPTR = 0x00000000;
        const WAIT = 0x00000001;
        const EVENT = 0x00000002;
        const READONLY = 0x00000010;
        const WRITEONLY = 0x00000020;
        const NOSYSLOCK = 0x00000800;
        const NOOVERWRITE = 0x00001000;
        const DISCARDCONTENTS = 0x00002000;
        const OKTOSWAP = 0x00002000;
        const DONOTWAIT = 0x00004000;
        const HASVOLUMETEXTUREBOXRECT = 0x00008000;
        const NODIRTYUPDATE = 0x00010000;
    }
}

#[repr(C)]
#[derive(
    Clone,
    Debug,
    Default,
    zerocopy::FromBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
    zerocopy::IntoBytes,
)]
pub struct DDCOLORKEY {
    pub dwColorSpaceLowValue: u32,
    pub dwColorSpaceHighValue: u32,
}

#[repr(C)]
#[derive(
    Clone,
    Default,
    zerocopy::FromBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
    zerocopy::IntoBytes,
)]
pub struct DDSURFACEDESC {
    pub dwSize: u32,
    pub dwFlags: DDSD,
    pub dwHeight: u32,
    pub dwWidth: u32,

    pub lPitch_dwLinearSize: u32,
    pub dwBackBufferCount: u32,
    pub dwMipMapCount_dwZBufferBitDepth_dwRefreshRate: u32,
    pub dwAlphaBitDepth: u32,
    pub dwReserved: u32,
    pub lpSurface: u32,
    pub ddckCKDestOverlay: DDCOLORKEY,
    pub ddckCKDestBlt: DDCOLORKEY,
    pub ddckCKSrcOverlay: DDCOLORKEY,
    pub ddckCKSrcBlt: DDCOLORKEY,
    pub ddpfPixelFormat: DDPIXELFORMAT,
    pub ddsCaps: DDSCAPS,
}

/// Custom implementation of Debug that only displays the fields that have been marked present in the flags member.
impl std::fmt::Debug for DDSURFACEDESC {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut st = f.debug_struct("DDSURFACEDESC");
        st.field("dwSize", &self.dwSize);
        st.field("dwFlags", &self.dwFlags);
        if self.dwFlags.contains(DDSD::HEIGHT) {
            st.field("dwHeight", &self.dwHeight);
        }
        if self.dwFlags.contains(DDSD::WIDTH) {
            st.field("dwWidth", &self.dwWidth);
        }
        if self.dwFlags.contains(DDSD::PITCH) {
            st.field("lPitch", &self.lPitch_dwLinearSize);
        }
        if self.dwFlags.contains(DDSD::LINEARSIZE) {
            st.field("dwLinearSize", &self.lPitch_dwLinearSize);
        }
        if self.dwFlags.contains(DDSD::BACKBUFFERCOUNT) {
            st.field("dwBackBufferCount", &self.dwBackBufferCount);
        }
        if self.dwFlags.contains(DDSD::MIPMAPCOUNT) {
            st.field(
                "dwMipMapCount_dwZBufferBitDepth_dwRefreshRate",
                &self.dwMipMapCount_dwZBufferBitDepth_dwRefreshRate,
            );
        }
        if self.dwFlags.contains(DDSD::ALPHABITDEPTH) {
            st.field("dwAlphaBitDepth", &self.dwAlphaBitDepth);
        }
        if self.dwFlags.contains(DDSD::LPSURFACE) {
            st.field("lpSurface", &self.lpSurface);
        }
        if self.dwFlags.contains(DDSD::CKDESTOVERLAY) {
            st.field("ddckCKDestOverlay", &self.ddckCKDestOverlay);
        }
        if self.dwFlags.contains(DDSD::CKDESTBLT) {
            st.field("ddckCKDestBlt", &self.ddckCKDestBlt);
        }
        if self.dwFlags.contains(DDSD::CKSRCOVERLAY) {
            st.field("ddckCKSrcOverlay", &self.ddckCKSrcOverlay);
        }
        if self.dwFlags.contains(DDSD::CKSRCBLT) {
            st.field("ddckCKSrcBlt", &self.ddckCKSrcBlt);
        }
        if self.dwFlags.contains(DDSD::PIXELFORMAT) {
            st.field("ddpfPixelFormat", &self.ddpfPixelFormat);
        }
        if self.dwFlags.contains(DDSD::CAPS) {
            st.field("ddsCaps", &self.ddsCaps);
        }
        st.finish()
    }
}

impl DDSURFACEDESC {
    pub fn caps(&self) -> Option<&DDSCAPS> {
        if !self.dwFlags.contains(DDSD::CAPS) {
            return None;
        }
        Some(&self.ddsCaps)
    }
    pub fn back_buffer_count(&self) -> Option<u32> {
        if !self.dwFlags.contains(DDSD::BACKBUFFERCOUNT) {
            return None;
        }
        Some(self.dwBackBufferCount)
    }

    /// Wine: dlls/ddraw/utils.c DDSD2_to_DDSD: the fields the flags name are copied (a Z
    /// buffer's pixel format becomes DDSD_ZBUFFERBITDEPTH), ddsCaps.dwCaps and lpSurface always;
    /// the DDSURFACEDESC2-only flags are dropped.
    pub fn from_desc2(i: &DDSURFACEDESC2) -> DDSURFACEDESC {
        let f = i.dwFlags;
        let mut o = DDSURFACEDESC {
            dwSize: std::mem::size_of::<DDSURFACEDESC>() as u32,
            dwFlags: f,
            ..Default::default()
        };
        if f.contains(DDSD::WIDTH) {
            o.dwWidth = i.dwWidth;
        }
        if f.contains(DDSD::HEIGHT) {
            o.dwHeight = i.dwHeight;
        }
        if f.contains(DDSD::PIXELFORMAT) {
            o.ddpfPixelFormat = i.ddpfPixelFormat.clone();
            if f.contains(DDSD::CAPS) && i.ddsCaps.dwCaps.contains(DDSCAPS::ZBUFFER) {
                o.dwFlags.remove(DDSD::PIXELFORMAT);
                o.dwFlags.insert(DDSD::ZBUFFERBITDEPTH);
                // dwZBufferBitDepth is the pixel format's dwRGBBitCount slot.
                o.dwMipMapCount_dwZBufferBitDepth_dwRefreshRate = i.ddpfPixelFormat.dwRGBBitCount;
            }
        }
        o.ddsCaps = i.ddsCaps.dwCaps;
        if f.contains(DDSD::PITCH) {
            o.lPitch_dwLinearSize = i.lPitch_dwLinearSize;
        }
        if f.contains(DDSD::BACKBUFFERCOUNT) {
            o.dwBackBufferCount = i.dwBackBufferCount_dwDepth;
        }
        if f.contains(DDSD::ZBUFFERBITDEPTH) {
            o.dwMipMapCount_dwZBufferBitDepth_dwRefreshRate =
                i.dwMipMapCount_dwRefreshRate_dwSrcVBHandle;
        }
        if f.contains(DDSD::ALPHABITDEPTH) {
            o.dwAlphaBitDepth = i.dwAlphaBitDepth;
        }
        o.lpSurface = i.lpSurface;
        if f.contains(DDSD::CKDESTOVERLAY) {
            o.ddckCKDestOverlay = i.ddckCKDestOverlay_dwEmptyFaceColor.clone();
        }
        if f.contains(DDSD::CKDESTBLT) {
            o.ddckCKDestBlt = i.ddckCKDestBlt.clone();
        }
        if f.contains(DDSD::CKSRCOVERLAY) {
            o.ddckCKSrcOverlay = i.ddckCKSrcOverlay.clone();
        }
        if f.contains(DDSD::CKSRCBLT) {
            o.ddckCKSrcBlt = i.ddckCKSrcBlt.clone();
        }
        if f.intersects(DDSD::MIPMAPCOUNT | DDSD::REFRESHRATE) {
            o.dwMipMapCount_dwZBufferBitDepth_dwRefreshRate =
                i.dwMipMapCount_dwRefreshRate_dwSrcVBHandle;
        }
        if f.contains(DDSD::LINEARSIZE) {
            o.lPitch_dwLinearSize = i.lPitch_dwLinearSize;
        }
        o.dwFlags
            .remove(DDSD::TEXTURESTAGE | DDSD::FVF | DDSD::SRCVBHANDLE);
        o
    }
}

#[repr(C)]
#[derive(
    Clone,
    Default,
    zerocopy::FromBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
    zerocopy::IntoBytes,
)]
pub struct DDSURFACEDESC2 {
    pub dwSize: u32,
    pub dwFlags: DDSD,
    pub dwHeight: u32,
    pub dwWidth: u32,

    pub lPitch_dwLinearSize: u32,
    pub dwBackBufferCount_dwDepth: u32,
    pub dwMipMapCount_dwRefreshRate_dwSrcVBHandle: u32,

    pub dwAlphaBitDepth: u32,
    pub dwReserved: u32,
    pub lpSurface: u32,
    pub ddckCKDestOverlay_dwEmptyFaceColor: DDCOLORKEY,
    pub ddckCKDestBlt: DDCOLORKEY,
    pub ddckCKSrcOverlay: DDCOLORKEY,
    pub ddckCKSrcBlt: DDCOLORKEY,

    pub ddpfPixelFormat: DDPIXELFORMAT,
    // TODO: dwFVF
    pub ddsCaps: DDSCAPS2,
    pub dwTextureStage: u32,
}

/// Custom implementation of Debug that only displays the fields that have been marked present in the flags member.
impl std::fmt::Debug for DDSURFACEDESC2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut st = f.debug_struct("DDSURFACEDESC2");
        st.field("dwSize", &self.dwSize);
        st.field("dwFlags", &self.dwFlags);
        if self.dwFlags.contains(DDSD::HEIGHT) {
            st.field("dwHeight", &self.dwHeight);
        }
        if self.dwFlags.contains(DDSD::WIDTH) {
            st.field("dwWidth", &self.dwWidth);
        }
        if self.dwFlags.contains(DDSD::PITCH) {
            st.field("lPitch_dwLinearSize", &self.lPitch_dwLinearSize);
        }
        if self.dwFlags.contains(DDSD::BACKBUFFERCOUNT) {
            st.field("dwBackBufferCount_dwDepth", &self.dwBackBufferCount_dwDepth);
        }
        if self.dwFlags.contains(DDSD::MIPMAPCOUNT) {
            st.field(
                "dwMipMapCount_dwRefreshRate_dwSrcVBHandle",
                &self.dwMipMapCount_dwRefreshRate_dwSrcVBHandle,
            );
        }
        if self.dwFlags.contains(DDSD::ALPHABITDEPTH) {
            st.field("dwAlphaBitDepth", &self.dwAlphaBitDepth);
        }
        if self.dwFlags.contains(DDSD::LPSURFACE) {
            st.field("lpSurface", &self.lpSurface);
        }
        if self.dwFlags.contains(DDSD::CKDESTOVERLAY) {
            st.field(
                "ddckCKDestOverlay_dwEmptyFaceColor",
                &self.ddckCKDestOverlay_dwEmptyFaceColor,
            );
        }
        if self.dwFlags.contains(DDSD::CKDESTBLT) {
            st.field("ddckCKDestBlt", &self.ddckCKDestBlt);
        }
        if self.dwFlags.contains(DDSD::CKSRCOVERLAY) {
            st.field("ddckCKSrcOverlay", &self.ddckCKSrcOverlay);
        }
        if self.dwFlags.contains(DDSD::CKSRCBLT) {
            st.field("ddckCKSrcBlt", &self.ddckCKSrcBlt);
        }
        if self.dwFlags.contains(DDSD::PIXELFORMAT) {
            st.field("ddpfPixelFormat", &self.ddpfPixelFormat);
        }
        if self.dwFlags.contains(DDSD::CAPS) {
            st.field("ddsCaps", &self.ddsCaps);
        }
        if self.dwFlags.contains(DDSD::TEXTURESTAGE) {
            st.field("dwTextureStage", &self.dwTextureStage);
        }
        st.finish()
    }
}

impl DDSURFACEDESC2 {
    pub fn back_buffer_count(&self) -> Option<u32> {
        if !self.dwFlags.contains(DDSD::BACKBUFFERCOUNT) {
            return None;
        }
        Some(self.dwBackBufferCount_dwDepth)
    }

    pub fn caps(&self) -> Option<&DDSCAPS2> {
        if !self.dwFlags.contains(DDSD::CAPS) {
            return None;
        }
        Some(&self.ddsCaps)
    }

    /// Wine: dlls/ddraw/utils.c DDSD_to_DDSD2: the fields the flags name are copied
    /// (DDSD_ZBUFFERBITDEPTH becomes a Z buffer pixel format), ddsCaps.dwCaps (read even
    /// without DDSD_CAPS) and lpSurface always.
    pub fn from_desc(i: &DDSURFACEDESC) -> DDSURFACEDESC2 {
        let f = i.dwFlags;
        let mut o = DDSURFACEDESC2 {
            dwSize: std::mem::size_of::<DDSURFACEDESC2>() as u32,
            dwFlags: f.difference(DDSD::ZBUFFERBITDEPTH),
            ..Default::default()
        };
        if f.contains(DDSD::WIDTH) {
            o.dwWidth = i.dwWidth;
        }
        if f.contains(DDSD::HEIGHT) {
            o.dwHeight = i.dwHeight;
        }
        if f.contains(DDSD::PIXELFORMAT) {
            o.ddpfPixelFormat = i.ddpfPixelFormat.clone();
        } else if f.contains(DDSD::ZBUFFERBITDEPTH) {
            let depth = i.dwMipMapCount_dwZBufferBitDepth_dwRefreshRate;
            o.dwFlags.insert(DDSD::PIXELFORMAT);
            o.ddpfPixelFormat = DDPIXELFORMAT {
                dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
                dwFlags: 0x400, // DDPF_ZBUFFER
                dwRGBBitCount: depth,
                // dwZBitMask (dwGBitMask's slot): 0 bits deep gives all of them, as Wine's
                // shift by 32 does on x86.
                dwGBitMask: if depth == 0 || depth >= 32 {
                    !0
                } else {
                    !0u32 >> 32u32.wrapping_sub(depth)
                },
                ..Default::default()
            };
        }
        o.ddsCaps.dwCaps = i.ddsCaps;
        if f.contains(DDSD::PITCH) {
            o.lPitch_dwLinearSize = i.lPitch_dwLinearSize;
        }
        if f.contains(DDSD::BACKBUFFERCOUNT) {
            o.dwBackBufferCount_dwDepth = i.dwBackBufferCount;
        }
        if f.contains(DDSD::ALPHABITDEPTH) {
            o.dwAlphaBitDepth = i.dwAlphaBitDepth;
        }
        o.lpSurface = i.lpSurface;
        if f.contains(DDSD::CKDESTOVERLAY) {
            o.ddckCKDestOverlay_dwEmptyFaceColor = i.ddckCKDestOverlay.clone();
        }
        if f.contains(DDSD::CKDESTBLT) {
            o.ddckCKDestBlt = i.ddckCKDestBlt.clone();
        }
        if f.contains(DDSD::CKSRCOVERLAY) {
            o.ddckCKSrcOverlay = i.ddckCKSrcOverlay.clone();
        }
        if f.contains(DDSD::CKSRCBLT) {
            o.ddckCKSrcBlt = i.ddckCKSrcBlt.clone();
        }
        if f.intersects(DDSD::MIPMAPCOUNT | DDSD::REFRESHRATE) {
            o.dwMipMapCount_dwRefreshRate_dwSrcVBHandle =
                i.dwMipMapCount_dwZBufferBitDepth_dwRefreshRate;
        }
        if f.contains(DDSD::LINEARSIZE) {
            o.lPitch_dwLinearSize = i.lPitch_dwLinearSize;
        }
        o
    }
}

#[repr(C)]
#[derive(
    Debug,
    Default,
    Clone,
    zerocopy::FromBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
    zerocopy::IntoBytes,
)]
pub struct DDPIXELFORMAT {
    pub dwSize: u32,
    pub dwFlags: u32,
    pub dwFourCC: u32,
    pub dwRGBBitCount: u32,
    pub dwRBitMask: u32,
    pub dwGBitMask: u32,
    pub dwBBitMask: u32,
    pub dwRGBAlphaBitMask: u32,
}

win32flags! {
    pub struct DDBLT {
        const ALPHADEST                = 0x00000001;
        const ALPHADESTCONSTOVERRIDE   = 0x00000002;
        const ALPHADESTNEG             = 0x00000004;
        const ALPHADESTSURFACEOVERRIDE = 0x00000008;
        const ALPHAEDGEBLEND           = 0x00000010;
        const ALPHASRC                 = 0x00000020;
        const ALPHASRCCONSTOVERRIDE    = 0x00000040;
        const ALPHASRCNEG              = 0x00000080;
        const ALPHASRCSURFACEOVERRIDE  = 0x00000100;
        const ASYNC                    = 0x00000200;
        const COLORFILL                = 0x00000400;
        const DDFX                     = 0x00000800;
        const DDROPS                   = 0x00001000;
        const KEYDEST                  = 0x00002000;
        const KEYDESTOVERRIDE          = 0x00004000;
        const KEYSRC                   = 0x00008000;
        const KEYSRCOVERRIDE           = 0x00010000;
        const ROP                      = 0x00020000;
        const ROTATIONANGLE            = 0x00040000;
        const ZBUFFER                  = 0x00080000;
        const ZBUFFERDESTCONSTOVERRIDE = 0x00100000;
        const ZBUFFERDESTOVERRIDE      = 0x00200000;
        const ZBUFFERSRCCONSTOVERRIDE  = 0x00400000;
        const ZBUFFERSRCOVERRIDE       = 0x00800000;
        const WAIT                     = 0x01000000;
        const DEPTHFILL                = 0x02000000;
        const DONOTWAIT                = 0x08000000;
  }
}

win32flags! {
    pub struct DDBLTFAST {
        // const NOCOLORKEY   = 0x00000000;
        const SRCCOLORKEY  = 0x00000001;
        const DESTCOLORKEY = 0x00000002;
        const WAIT         = 0x00000010;
        const DONOTWAIT    = 0x00000020;
  }
}

#[repr(C)]
#[derive(Debug)]
pub struct DDBLTFX {
    pub dwSize: u32,
    pub dwDDFX: DDBLTFXT,
    pub dwROP: u32,
    pub dwDDROP: u32,
    pub dwRotationAngle: u32,
    pub dwZBufferOpCode: u32,
    pub dwZBufferLow: u32,
    pub dwZBufferHigh: u32,
    pub dwZBufferBaseDest: u32,
    pub dwZDestConstBitDepth: u32,
    pub zDest: u32,
    pub dwZSrcConstBitDepth: u32,
    pub zSrc: u32,
    pub dwAlphaEdgeBlendBitDepth: u32,
    pub dwAlphaEdgeBlend: u32,
    pub dwReserved: u32,
    pub dwAlphaDestConstBitDepth: u32,
    pub alphaDest: u32,
    pub dwAlphaSrcConstBitDepth: u32,
    pub alphaSrc: u32,
    pub dwFillColor: u32,
    pub ddckDestColorkey: DDCOLORKEY,
    pub ddckSrcColorkey: DDCOLORKEY,
}

win32flags! {
    pub struct DDBLTFXT {
        const ARITHSTRETCHY   = 0x001;
        const MIRRORLEFTRIGHT = 0x002;
        const MIRRORUPDOWN    = 0x004;
        const NOTEARING       = 0x008;
        const ROTATE180       = 0x010;
        const ROTATE270       = 0x020;
        const ROTATE90        = 0x040;
        const ZBUFFERRANGE    = 0x080;
        const ZBUFFERBASEDEST = 0x100;
    }
}

#[repr(C)]
#[derive(
    Debug,
    Clone,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
)]
pub struct PALETTEENTRY {
    pub peRed: u8,
    pub peGreen: u8,
    pub peBlue: u8,
    pub peFlags: u8,
}
