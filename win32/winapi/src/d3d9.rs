//! Direct3D 9, as a stand-in: enough for a game to create a device, create and fill its
//! resources, and issue its state and draw calls. Nothing is rendered yet (there is no D3D9
//! rasterizer or shader translation; deusex-web hitmanbm/NOTES.md has the plan).
//!
//! - Interface layouts and argument counts are generated from Wine's include/d3d9.h
//!   (deusex-web hitmanbm/gen_com.py); methods written by hand are the ones a game was seen to
//!   need. The rest log their calls and return S_OK (state setters) or E_NOTIMPL.
//! - Resources are real objects: textures have their levels as surfaces, and Lock/LockRect hand
//!   out guest memory of the right size and pitch (allocated on first lock), so uploads run.
//! - Render, sampler and texture stage states and transforms are stored, for the Get* calls.
//! - Every method call is counted (`com::note`).
//!
//! Programs reach the methods through the "d3d9" dynamic exports (lib.rs DYNAMIC_EXPORTS).

use std::{collections::HashMap, sync::Mutex};

use runtime::Context;

use crate::{
    com::{self, com_methods, note},
    kernel32,
    locked_state::LockedState,
};

const DLL: &str = "d3d9";

pub const S_OK: u32 = 0;
pub const S_FALSE: u32 = 1;
pub const E_NOTIMPL: u32 = 0x8000_4001;
pub const E_NOINTERFACE: u32 = 0x8000_4002;
pub const D3DERR_NOTFOUND: u32 = 0x8876_0866;
pub const D3DERR_NOTAVAILABLE: u32 = 0x8876_086A;
pub const D3DERR_INVALIDCALL: u32 = 0x8876_086C;

// D3DFORMAT values used here (d3d9types.h).
pub const D3DFMT_UNKNOWN: u32 = 0;
pub const D3DFMT_A8R8G8B8: u32 = 21;
pub const D3DFMT_X8R8G8B8: u32 = 22;
pub const D3DFMT_R5G6B5: u32 = 23;
pub const D3DFMT_D24S8: u32 = 75;
const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*s)
}
const D3DFMT_DXT1: u32 = fourcc(b"DXT1");
const D3DFMT_DXT2: u32 = fourcc(b"DXT2");
const D3DFMT_DXT3: u32 = fourcc(b"DXT3");
const D3DFMT_DXT4: u32 = fourcc(b"DXT4");
const D3DFMT_DXT5: u32 = fourcc(b"DXT5");

// D3DRESOURCETYPE.
const D3DRTYPE_SURFACE: u32 = 1;
const D3DRTYPE_VOLUME: u32 = 2;
const D3DRTYPE_TEXTURE: u32 = 3;
const D3DRTYPE_VOLUMETEXTURE: u32 = 4;
const D3DRTYPE_CUBETEXTURE: u32 = 5;
const D3DRTYPE_VERTEXBUFFER: u32 = 6;
const D3DRTYPE_INDEXBUFFER: u32 = 7;

/// D3DUSAGE_DEPTHSTENCIL / D3DUSAGE_RENDERTARGET.
const D3DUSAGE_RENDERTARGET: u32 = 1;
const D3DUSAGE_DEPTHSTENCIL: u32 = 2;
/// D3DPOOL_DEFAULT.
const D3DPOOL_DEFAULT: u32 = 0;

/// The display modes reported for the one adapter (all D3DFMT_X8R8G8B8, 60 Hz).
const MODES: [(u32, u32); 6] = [
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 720),
    (1280, 1024),
    (1920, 1080),
];
/// The desktop mode (GetAdapterDisplayMode).
const DESKTOP: (u32, u32) = (1920, 1080);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Kind {
    D3D,
    Device,
    SwapChain,
    Surface,
    Volume,
    VertexBuffer,
    IndexBuffer,
    Texture,
    CubeTexture,
    VolumeTexture,
    VertexDeclaration,
    VertexShader,
    PixelShader,
    StateBlock,
    Query,
}

impl Kind {
    fn rtype(self) -> u32 {
        match self {
            Kind::Surface => D3DRTYPE_SURFACE,
            Kind::Volume => D3DRTYPE_VOLUME,
            Kind::Texture => D3DRTYPE_TEXTURE,
            Kind::VolumeTexture => D3DRTYPE_VOLUMETEXTURE,
            Kind::CubeTexture => D3DRTYPE_CUBETEXTURE,
            Kind::VertexBuffer => D3DRTYPE_VERTEXBUFFER,
            Kind::IndexBuffer => D3DRTYPE_INDEXBUFFER,
            _ => 0,
        }
    }
}

/// One COM object of this DLL, keyed by its interface pointer.
#[derive(Debug, Default, Clone)]
pub struct Object {
    pub refs: u32,
    pub kind: Option<Kind>,
    /// Surfaces and volumes: their size and format. Buffers: `size` bytes, and the FVF (vertex)
    /// or index format in `format`. Queries: the query type in `format`.
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub format: u32,
    pub usage: u32,
    pub pool: u32,
    pub size: u32,
    /// Guest memory behind Lock, allocated on the first lock (0 until then).
    pub data: u32,
    /// A texture's level surfaces (a cube texture's: face-major), a swap chain's back buffer.
    pub children: Vec<u32>,
    /// A level surface's texture.
    pub parent: u32,
    /// Shader bytecode, vertex declaration elements.
    pub blob: Vec<u8>,
    /// Owned by the device (see `addref`).
    pub implicit: bool,
}

#[derive(Default)]
pub struct State {
    pub objects: HashMap<u32, Object>,
    pub d3d: u32,
    pub device: u32,
    pub swapchain: u32,
    /// The D3DPRESENT_PARAMETERS the device was created (or last Reset) with.
    pub present_params: [u32; 14],
    pub creation: [u32; 4],
    pub backbuffer: u32,
    pub depth_stencil: u32,
    pub render_targets: [u32; 4],
    pub render_states: HashMap<u32, u32>,
    pub sampler_states: HashMap<(u32, u32), u32>,
    pub stage_states: HashMap<(u32, u32), u32>,
    pub transforms: HashMap<u32, [f32; 16]>,
    pub textures: HashMap<u32, u32>,
    pub streams: HashMap<u32, (u32, u32, u32)>,
    pub indices: u32,
    pub vertex_declaration: u32,
    pub fvf: u32,
    pub vertex_shader: u32,
    pub pixel_shader: u32,
    pub viewport: [u32; 6],
    pub frames: u64,
    pub draws: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
type Lock = LockedState<State>;

pub fn lock() -> Lock {
    LockedState::from_or_init(&STATE, Default::default)
}

fn heap_alloc(ctx: &mut Context, size: u32) -> u32 {
    kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, size.max(4))
}

fn heap_free(ctx: &mut Context, addr: u32) {
    kernel32::lock().process_heap.free(&mut ctx.memory, addr);
}

/// A new object of `kind`: its interface pointer (vtable from the interface's exports).
pub fn create(ctx: &mut Context, kind: Kind, mut obj: Object) -> u32 {
    let this = match kind {
        Kind::D3D => IDirect3D9::new(ctx),
        Kind::Device => IDirect3DDevice9::new(ctx),
        Kind::SwapChain => IDirect3DSwapChain9::new(ctx),
        Kind::Surface => IDirect3DSurface9::new(ctx),
        Kind::Volume => IDirect3DVolume9::new(ctx),
        Kind::VertexBuffer => IDirect3DVertexBuffer9::new(ctx),
        Kind::IndexBuffer => IDirect3DIndexBuffer9::new(ctx),
        Kind::Texture => IDirect3DTexture9::new(ctx),
        Kind::CubeTexture => IDirect3DCubeTexture9::new(ctx),
        Kind::VolumeTexture => IDirect3DVolumeTexture9::new(ctx),
        Kind::VertexDeclaration => IDirect3DVertexDeclaration9::new(ctx),
        Kind::VertexShader => IDirect3DVertexShader9::new(ctx),
        Kind::PixelShader => IDirect3DPixelShader9::new(ctx),
        Kind::StateBlock => IDirect3DStateBlock9::new(ctx),
        Kind::Query => IDirect3DQuery9::new(ctx),
    };
    obj.refs = 1;
    obj.kind = Some(kind);
    lock().objects.insert(this, obj);
    this
}

/// Reference counts follow Wine's d3d9: a texture's level surfaces count on their texture
/// (AddRef/Release of a level is the texture's); the device's own objects (implicit swap chain,
/// back buffer, automatic depth stencil) start at 0 references and are never freed here, so a
/// game's GetBackBuffer + Release pair returns to 0 (games check Release's result: Hitman clears
/// its pointer only when Release returns 0, and asserts on a stale one).
pub fn addref(this: u32) -> u32 {
    let mut state = lock();
    let Some(o) = state.objects.get_mut(&this) else {
        return 0;
    };
    if o.parent != 0 {
        let parent = o.parent;
        drop(state);
        return addref(parent);
    }
    o.refs += 1;
    o.refs
}

pub fn release(ctx: &mut Context, this: u32) -> u32 {
    let mut state = lock();
    let Some(o) = state.objects.get_mut(&this) else {
        return 0;
    };
    if o.parent != 0 {
        let parent = o.parent;
        drop(state);
        return release(ctx, parent);
    }
    o.refs = o.refs.saturating_sub(1);
    if o.refs > 0 || o.implicit {
        return o.refs;
    }
    drop(state);
    free(ctx, this);
    0
}

/// Free an object, its memory and its children (a texture's levels).
fn free(ctx: &mut Context, this: u32) {
    let Some(o) = lock().objects.remove(&this) else {
        return;
    };
    if o.data != 0 {
        heap_free(ctx, o.data);
    }
    for child in o.children {
        free(ctx, child);
    }
    heap_free(ctx, this);
}

/// A device-owned object: no references until the game takes one.
fn create_implicit(ctx: &mut Context, kind: Kind, obj: Object) -> u32 {
    let this = create(ctx, kind, obj);
    let mut state = lock();
    let o = state.objects.get_mut(&this).unwrap();
    o.refs = 0;
    o.implicit = true;
    this
}

/// QueryInterface for any interface of this object: the object itself (the game asks for
/// interfaces the object has, IUnknown or a base interface), with the IID logged.
fn query_interface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
    let iid: [u32; 4] = ctx.memory.read(riid);
    log::debug!("d3d9: QueryInterface({this:#x}, {iid:08x?})");
    addref(this);
    ctx.memory.write::<u32>(ppv, this);
    S_OK
}

/// (block width in pixels, bytes per block) of a format: 1x1 blocks except DXTn's 4x4.
pub fn format_block(format: u32) -> (u32, u32) {
    match format {
        D3DFMT_DXT1 => (4, 8),
        D3DFMT_DXT2 | D3DFMT_DXT3 | D3DFMT_DXT4 | D3DFMT_DXT5 => (4, 16),
        20 => (1, 3),
        21 | 22 | 31 | 32 | 33 | 34 | 35 | 62 | 63 | 64 | 67 | 71 | 75 | 77 | 79 | 82 | 83
        | 102 | 112 | 114 => (1, 4),
        23..=27 | 29 | 30 | 40 | 51 | 60 | 61 | 70 | 73 | 80 | 81 | 101 | 111 => (1, 2),
        28 | 41 | 50 | 52 => (1, 1),
        36 | 110 | 113 | 115 => (1, 8),
        116 => (1, 16),
        _ => {
            log::warn!("d3d9: unknown format {format:#x}, taken as 4 bytes per pixel");
            (1, 4)
        }
    }
}

/// (pitch, bytes) of a `width` x `height` image of `format`.
pub fn image_size(format: u32, width: u32, height: u32) -> (u32, u32) {
    let (block, bytes) = format_block(format);
    let pitch = width.div_ceil(block).max(1) * bytes;
    (pitch, pitch * height.div_ceil(block).max(1))
}

/// The number of levels of a full mip chain down to 1x1.
fn full_chain(width: u32, height: u32, depth: u32) -> u32 {
    32 - width.max(height).max(depth).max(1).leading_zeros()
}

fn surface(width: u32, height: u32, format: u32, usage: u32, pool: u32, parent: u32) -> Object {
    let (_, size) = image_size(format, width, height);
    Object {
        width,
        height,
        depth: 1,
        format,
        usage,
        pool,
        size,
        parent,
        ..Default::default()
    }
}

/// A texture of `faces` x `levels` surfaces (or volumes when depth > 1).
#[allow(clippy::too_many_arguments)]
fn create_texture(
    ctx: &mut Context,
    kind: Kind,
    width: u32,
    height: u32,
    depth: u32,
    levels: u32,
    usage: u32,
    format: u32,
    pool: u32,
    faces: u32,
) -> u32 {
    let levels = if levels == 0 {
        full_chain(width, height, depth)
    } else {
        levels.min(full_chain(width, height, depth))
    };
    let tex = create(
        ctx,
        kind,
        Object {
            width,
            height,
            depth,
            format,
            usage,
            pool,
            ..Default::default()
        },
    );
    let mut children = Vec::new();
    for _face in 0..faces {
        for level in 0..levels {
            let (w, h, d) = (
                (width >> level).max(1),
                (height >> level).max(1),
                (depth >> level).max(1),
            );
            let child = if kind == Kind::VolumeTexture {
                let mut o = surface(w, h, format, usage, pool, tex);
                o.depth = d;
                o.size *= d;
                create(ctx, Kind::Volume, o)
            } else {
                create(ctx, Kind::Surface, surface(w, h, format, usage, pool, tex))
            };
            children.push(child);
        }
    }
    lock().objects.get_mut(&tex).unwrap().children = children;
    tex
}

/// The guest memory behind a surface, volume or buffer (allocated on first use).
fn object_data(ctx: &mut Context, this: u32) -> Option<(u32, Object)> {
    let o = lock().objects.get(&this)?.clone();
    if o.data != 0 {
        return Some((o.data, o));
    }
    let data = heap_alloc(ctx, o.size);
    ctx.memory[data..][..o.size as usize].fill(0);
    lock().objects.get_mut(&this).unwrap().data = data;
    Some((data, o))
}

/// LockRect of a surface: fills D3DLOCKED_RECT { Pitch, pBits } (pBits at `rect`'s corner).
fn lock_rect(ctx: &mut Context, surface: u32, locked: u32, rect: u32) -> u32 {
    let Some((data, o)) = object_data(ctx, surface) else {
        return D3DERR_INVALIDCALL;
    };
    let (pitch, _) = image_size(o.format, o.width, o.height);
    let mut bits = data;
    if rect != 0 {
        let [left, top, _, _]: [u32; 4] = ctx.memory.read(rect);
        let (block, bytes) = format_block(o.format);
        bits += top / block * pitch + left / block * bytes;
    }
    ctx.memory.write::<[u32; 2]>(locked, [pitch, bits]);
    S_OK
}

/// LockBox of a volume: D3DLOCKED_BOX { RowPitch, SlicePitch, pBits }.
fn lock_box(ctx: &mut Context, volume: u32, locked: u32, bx: u32) -> u32 {
    let Some((data, o)) = object_data(ctx, volume) else {
        return D3DERR_INVALIDCALL;
    };
    let (pitch, slice) = image_size(o.format, o.width, o.height);
    let mut bits = data;
    if bx != 0 {
        let [left, top, _, _, front, _]: [u32; 6] = ctx.memory.read(bx);
        let (block, bytes) = format_block(o.format);
        bits += front * slice + top / block * pitch + left / block * bytes;
    }
    ctx.memory.write::<[u32; 3]>(locked, [pitch, slice, bits]);
    S_OK
}

/// D3DSURFACE_DESC { Format, Type, Usage, Pool, MultiSampleType, MultiSampleQuality, Width,
/// Height } (D3DVOLUME_DESC: Format, Type, Usage, Pool, Width, Height, Depth).
fn surface_desc(ctx: &mut Context, this: u32, desc: u32) -> u32 {
    let Some(o) = lock().objects.get(&this).cloned() else {
        return D3DERR_INVALIDCALL;
    };
    if o.kind == Some(Kind::Volume) {
        ctx.memory.write::<[u32; 7]>(
            desc,
            [
                o.format,
                D3DRTYPE_VOLUME,
                o.usage,
                o.pool,
                o.width,
                o.height,
                o.depth,
            ],
        );
    } else {
        ctx.memory.write::<[u32; 8]>(
            desc,
            [
                o.format,
                D3DRTYPE_SURFACE,
                o.usage,
                o.pool,
                0,
                0,
                o.width,
                o.height,
            ],
        );
    }
    S_OK
}

/// A texture's level `level` of face `face` (surface or volume), if it exists.
fn level(this: u32, face: u32, level: u32) -> Option<u32> {
    let state = lock();
    let o = state.objects.get(&this)?;
    let faces = if o.kind == Some(Kind::CubeTexture) {
        6
    } else {
        1
    };
    let levels = o.children.len() as u32 / faces;
    if face >= faces || level >= levels {
        return None;
    }
    o.children.get((face * levels + level) as usize).copied()
}

fn level_count(this: u32) -> u32 {
    let state = lock();
    let Some(o) = state.objects.get(&this) else {
        return 0;
    };
    let faces = if o.kind == Some(Kind::CubeTexture) {
        6
    } else {
        1
    };
    o.children.len() as u32 / faces
}

/// Write `obj` (with a new reference) through `pp`; D3DERR_NOTFOUND for none.
fn out_ref(ctx: &mut Context, pp: u32, obj: u32) -> u32 {
    if pp == 0 {
        return D3DERR_INVALIDCALL;
    }
    if obj == 0 || addref(obj) == 0 {
        ctx.memory.write::<u32>(pp, 0);
        return D3DERR_NOTFOUND;
    }
    ctx.memory.write::<u32>(pp, obj);
    S_OK
}

/// Copy a vertex declaration (D3DVERTEXELEMENT9 entries of 8 bytes up to D3DDECL_END, whose
/// Stream is 0xff) or shader bytecode (dwords up to the end token 0x0000ffff) out of guest
/// memory.
fn read_decl(ctx: &Context, addr: u32) -> Vec<u8> {
    let mut v = Vec::new();
    for i in 0..256u32 {
        let e: [u8; 8] = ctx.memory.read(addr + 8 * i);
        v.extend_from_slice(&e);
        if e[0] == 0xff && e[1] == 0 {
            break;
        }
    }
    v
}

fn read_shader(ctx: &Context, addr: u32) -> Vec<u8> {
    let mut v = Vec::new();
    for i in 0..(1 << 16) {
        let t: u32 = ctx.memory.read(addr + 4 * i);
        v.extend_from_slice(&t.to_le_bytes());
        if t == 0x0000_ffff {
            break;
        }
    }
    v
}

/// Copy `blob` to guest memory at `data` with its size in `*size` (GetFunction,
/// GetDeclaration): null `data` asks for the size only.
fn out_blob(ctx: &mut Context, blob: &[u8], data: u32, size: u32, unit: u32) -> u32 {
    if data != 0 {
        ctx.memory[data..][..blob.len()].copy_from_slice(blob);
    }
    if size != 0 {
        ctx.memory.write::<u32>(size, blob.len() as u32 / unit);
    }
    S_OK
}

/// D3DCAPS9 (296 bytes) of a shader model 3 card, written at `caps`.
fn device_caps(ctx: &mut Context, caps: u32) {
    let mut c = [0u32; 74];
    let f = |v: f32| v.to_bits();
    c[0] = 1; // DeviceType: D3DDEVTYPE_HAL
    c[2] = 0x0002_0000; // Caps: D3DCAPS_READ_SCANLINE
    c[3] = 0x2002_0000; // Caps2: DYNAMICTEXTURES | FULLSCREENGAMMA
    c[4] = 0x320; // Caps3: ALPHA_FULLSCREEN_FLIP_OR_DISCARD | COPY_TO_VIDMEM | COPY_TO_SYSTEMMEM
    c[5] = 0x8000_000f; // PresentationIntervals: IMMEDIATE | ONE..FOUR
    c[7] = 0x0019_aff0; // DevCaps: EXECUTE*, TLVERTEX*, TEXTURE*, DRAWPRIMITIVES2(EX), HWTNL, HWRASTERIZATION, PUREDEVICE
    c[8] = 0x000f_cef2; // PrimitiveMiscCaps: MASKZ, CULL*, COLORWRITEENABLE, CLIPTLVERTS, TSSARGTEMP, BLENDOP, INDEPENDENTWRITEMASKS, PERSTAGECONSTANT, FOGANDSPECULARALPHA, SEPARATEALPHABLEND, MRT*
    c[9] = 0x0f73_2191; // RasterCaps: DITHER, ZTEST, FOGVERTEX, FOGTABLE, MIPMAPLODBIAS, FOGRANGE, ANISOTROPY, WFOG, ZFOG, COLORPERSPECTIVE, SCISSORTEST, (SLOPESCALE)DEPTHBIAS, MULTISAMPLE_TOGGLE
    c[10] = 0xff; // ZCmpCaps: all
    c[11] = 0x3fff; // SrcBlendCaps
    c[12] = 0x3fff; // DestBlendCaps
    c[13] = 0xff; // AlphaCmpCaps
    c[14] = 0x8_4208; // ShadeCaps: COLOR/SPECULAR/ALPHAGOURAUD, FOGGOURAUD
    c[15] = 0x0001_ec45; // TextureCaps: PERSPECTIVE, ALPHA, TEXREPEATNOTSCALEDBYSIZE, PROJECTED, CUBEMAP, VOLUMEMAP, MIPMAP, MIPVOLUMEMAP, MIPCUBEMAP
    c[16] = 0x0703_0700; // TextureFilterCaps: MIN/MAG point, linear, anisotropic; MIP point, linear
    c[17] = 0x0703_0700;
    c[18] = 0x0303_0300;
    c[19] = 0x3f; // TextureAddressCaps: all
    c[20] = 0x3f;
    c[21] = 0x1f; // LineCaps
    c[22] = 2048; // MaxVolumeExtent
    c[23] = 8192; // MaxTextureRepeat
    c[24] = 8192; // MaxTextureAspectRatio
    c[25] = 16; // MaxAnisotropy
    c[26] = f(1e10); // MaxVertexW
    c[27] = f(-1e8); // GuardBand
    c[28] = f(-1e8);
    c[29] = f(1e8);
    c[30] = f(1e8);
    c[32] = 0x1ff; // StencilCaps: all, TWOSIDED
    c[33] = 0x0010_0008; // FVFCaps: PSIZE, 8 texcoords
    c[34] = 0x03ff_ffff; // TextureOpCaps: all
    c[35] = 8; // MaxTextureBlendStages
    c[36] = 8; // MaxSimultaneousTextures
    c[37] = 0x17b; // VertexProcessingCaps: TEXGEN, MATERIALSOURCE7, DIRECTIONAL/POSITIONALLIGHTS, LOCALVIEWER, TWEENING, TEXGEN_SPHEREMAP
    c[38] = 8; // MaxActiveLights
    c[39] = 6; // MaxUserClipPlanes
    c[40] = 4; // MaxVertexBlendMatrices
    c[41] = 0; // MaxVertexBlendMatrixIndex
    c[42] = f(64.0); // MaxPointSize
    c[43] = 0x00ff_ffff; // MaxPrimitiveCount
    c[44] = 0x00ff_ffff; // MaxVertexIndex
    c[45] = 16; // MaxStreams
    c[46] = 255; // MaxStreamStride
    c[47] = 0xfffe_0300; // VertexShaderVersion: vs_3_0
    c[48] = 256; // MaxVertexShaderConst
    c[49] = 0xffff_0300; // PixelShaderVersion: ps_3_0
    c[50] = f(65504.0); // PixelShader1xMaxValue
    c[51] = 0x51; // DevCaps2: STREAMOFFSET, CAN_STRETCHRECT_FROM_TEXTURES, VERTEXELEMENTSCANSHARESTREAMOFFSET
    c[56] = 1; // NumberOfAdaptersInGroup
    c[57] = 0x3ff; // DeclTypes: all
    c[58] = 4; // NumSimultaneousRTs
    c[59] = 0x0303_0000; // StretchRectFilterCaps: MIN/MAG point, linear
    // VS20Caps { Caps, DynamicFlowControlDepth, NumTemps, StaticFlowControlDepth }
    c[60..64].copy_from_slice(&[1, 24, 32, 4]);
    // PS20Caps { Caps, DynamicFlowControlDepth, NumTemps, StaticFlowControlDepth, NumInstructionSlots }
    c[64..69].copy_from_slice(&[0x1f, 24, 32, 4, 512]);
    c[69] = 0x0303_0000; // VertexTextureFilterCaps
    c[70] = 65535; // MaxVShaderInstructionsExecuted
    c[71] = 65535; // MaxPShaderInstructionsExecuted
    c[72] = 32768; // MaxVertexShader30InstructionSlots
    c[73] = 32768; // MaxPixelShader30InstructionSlots
    ctx.memory.write(caps, c);
}

/// D3DADAPTER_IDENTIFIER9 (1100 bytes): Driver[512], Description[512], DeviceName[32],
/// DriverVersion (8), VendorId, DeviceId, SubSysId, Revision, DeviceIdentifier (GUID), WHQLLevel.
fn adapter_identifier(ctx: &mut Context, id: u32) {
    ctx.memory[id..][..1100].fill(0);
    let put = |ctx: &mut Context, at: u32, s: &[u8]| ctx.memory[at..][..s.len()].copy_from_slice(s);
    put(ctx, id, b"theseus_d3d9.dll");
    put(ctx, id + 512, b"Theseus Direct3D 9");
    put(ctx, id + 1024, b"\\\\.\\DISPLAY1");
    // DriverVersion 6.14.10.6000 (low dword 10.6000, high 6.14).
    ctx.memory
        .write::<[u32; 2]>(id + 1056, [(10 << 16) | 6000, (6 << 16) | 14]);
    // VendorId, DeviceId: an NVIDIA GeForce 7800 GTX, a card of the game's era.
    ctx.memory
        .write::<[u32; 4]>(id + 1064, [0x10de, 0x0091, 0, 0]);
    ctx.memory
        .write::<[u32; 4]>(id + 1080, [0x5448_4553, 0x5553, 0xd3d9, 0x1]);
    ctx.memory.write::<u32>(id + 1096, 1);
}

#[win32_derive::dllexport]
pub fn Direct3DCreate9(ctx: &mut Context, SDKVersion: u32) -> u32 {
    note("Direct3DCreate9");
    log::info!("d3d9: Direct3DCreate9({SDKVersion:#x})");
    let d3d = create(ctx, Kind::D3D, Object::default());
    lock().d3d = d3d;
    d3d
}

// Interfaces: generated by deusex-web hitmanbm/gen_com.py from Wine's include/d3d9.h, then
// written by hand where a game needs more than the default.

/// IDirect3D9: 17 methods.
pub mod IDirect3D9 {
    use super::*;

    com_methods!(
        "IDirect3D9",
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
            "CheckDeviceFormatConversion",
            "GetDeviceCaps",
            "GetAdapterMonitor",
            "CreateDevice",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3D9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3D9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3D9::Release");
        release(ctx, this)
    }

    /// HRESULT (void* pInitializeFunction)
    #[win32_derive::dllexport]
    pub fn RegisterSoftwareDevice(
        _ctx: &mut Context,
        _this: u32,
        _pInitializeFunction: u32,
    ) -> u32 {
        note("IDirect3D9::RegisterSoftwareDevice");
        E_NOTIMPL
    }

    /// UINT ()
    #[win32_derive::dllexport]
    pub fn GetAdapterCount(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D9::GetAdapterCount");
        1
    }

    /// HRESULT (UINT Adapter; DWORD Flags; D3DADAPTER_IDENTIFIER9* pIdentifier)
    #[win32_derive::dllexport]
    pub fn GetAdapterIdentifier(
        ctx: &mut Context,
        _this: u32,
        Adapter: u32,
        _Flags: u32,
        pIdentifier: u32,
    ) -> u32 {
        note("IDirect3D9::GetAdapterIdentifier");
        if Adapter != 0 {
            return D3DERR_INVALIDCALL;
        }
        adapter_identifier(ctx, pIdentifier);
        S_OK
    }

    /// UINT (UINT Adapter; D3DFORMAT Format)
    #[win32_derive::dllexport]
    pub fn GetAdapterModeCount(_ctx: &mut Context, _this: u32, Adapter: u32, Format: u32) -> u32 {
        note("IDirect3D9::GetAdapterModeCount");
        match Format {
            D3DFMT_X8R8G8B8 | D3DFMT_R5G6B5 if Adapter == 0 => MODES.len() as u32,
            _ => 0,
        }
    }

    /// HRESULT (UINT Adapter; D3DFORMAT Format; UINT Mode; D3DDISPLAYMODE* pMode)
    #[win32_derive::dllexport]
    pub fn EnumAdapterModes(
        ctx: &mut Context,
        _this: u32,
        Adapter: u32,
        Format: u32,
        Mode: u32,
        pMode: u32,
    ) -> u32 {
        note("IDirect3D9::EnumAdapterModes");
        // D3DDISPLAYMODE { Width, Height, RefreshRate, Format }
        match MODES.get(Mode as usize) {
            Some(&(w, h)) if Adapter == 0 => {
                ctx.memory.write::<[u32; 4]>(pMode, [w, h, 60, Format]);
                S_OK
            }
            _ => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT Adapter; D3DDISPLAYMODE* pMode)
    #[win32_derive::dllexport]
    pub fn GetAdapterDisplayMode(ctx: &mut Context, _this: u32, _Adapter: u32, pMode: u32) -> u32 {
        note("IDirect3D9::GetAdapterDisplayMode");
        ctx.memory
            .write::<[u32; 4]>(pMode, [DESKTOP.0, DESKTOP.1, 60, D3DFMT_X8R8G8B8]);
        S_OK
    }

    /// HRESULT (UINT iAdapter; D3DDEVTYPE DevType; D3DFORMAT DisplayFormat; D3DFORMAT BackBufferFormat; BOOL bWindowed)
    #[win32_derive::dllexport]
    pub fn CheckDeviceType(
        _ctx: &mut Context,
        _this: u32,
        _iAdapter: u32,
        _DevType: u32,
        _DisplayFormat: u32,
        _BackBufferFormat: u32,
        _bWindowed: u32,
    ) -> u32 {
        note("IDirect3D9::CheckDeviceType");
        S_OK
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; D3DFORMAT AdapterFormat; DWORD Usage; D3DRESOURCETYPE RType; D3DFORMAT CheckFormat)
    #[win32_derive::dllexport]
    pub fn CheckDeviceFormat(
        _ctx: &mut Context,
        _this: u32,
        _Adapter: u32,
        _DeviceType: u32,
        _AdapterFormat: u32,
        Usage: u32,
        RType: u32,
        CheckFormat: u32,
    ) -> u32 {
        note("IDirect3D9::CheckDeviceFormat");
        // Formats a D3D9-class card of 2006 supports; vendor FOURCC hacks (INTZ, DF24, NULL, ATI1/2,
        // RESZ, ...) are refused, which selects the games' portable paths.
        let ok = matches!(CheckFormat, 20..=36 | 40 | 41 | 50..=52 | 60..=64 | 67 | 70..=83 | 110..=116)
            || matches!(
                CheckFormat,
                D3DFMT_DXT1 | D3DFMT_DXT2 | D3DFMT_DXT3 | D3DFMT_DXT4 | D3DFMT_DXT5
            );
        log::debug!(
            "d3d9: CheckDeviceFormat(usage {Usage:#x}, rtype {RType}, {CheckFormat:#x}) -> {ok}"
        );
        if ok { S_OK } else { D3DERR_NOTAVAILABLE }
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; D3DFORMAT SurfaceFormat; BOOL Windowed; D3DMULTISAMPLE_TYPE MultiSampleType; DWORD* pQualityLevels)
    #[win32_derive::dllexport]
    pub fn CheckDeviceMultiSampleType(
        ctx: &mut Context,
        _this: u32,
        _Adapter: u32,
        _DeviceType: u32,
        _SurfaceFormat: u32,
        _Windowed: u32,
        MultiSampleType: u32,
        pQualityLevels: u32,
    ) -> u32 {
        note("IDirect3D9::CheckDeviceMultiSampleType");
        // No multisampling (D3DMULTISAMPLE_NONE only).
        if pQualityLevels != 0 {
            ctx.memory.write::<u32>(pQualityLevels, 1);
        }
        if MultiSampleType == 0 {
            S_OK
        } else {
            D3DERR_NOTAVAILABLE
        }
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; D3DFORMAT AdapterFormat; D3DFORMAT RenderTargetFormat; D3DFORMAT DepthStencilFormat)
    #[win32_derive::dllexport]
    pub fn CheckDepthStencilMatch(
        _ctx: &mut Context,
        _this: u32,
        _Adapter: u32,
        _DeviceType: u32,
        _AdapterFormat: u32,
        _RenderTargetFormat: u32,
        _DepthStencilFormat: u32,
    ) -> u32 {
        note("IDirect3D9::CheckDepthStencilMatch");
        S_OK
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; D3DFORMAT SourceFormat; D3DFORMAT TargetFormat)
    #[win32_derive::dllexport]
    pub fn CheckDeviceFormatConversion(
        _ctx: &mut Context,
        _this: u32,
        _Adapter: u32,
        _DeviceType: u32,
        _SourceFormat: u32,
        _TargetFormat: u32,
    ) -> u32 {
        note("IDirect3D9::CheckDeviceFormatConversion");
        S_OK
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; D3DCAPS9* pCaps)
    #[win32_derive::dllexport]
    pub fn GetDeviceCaps(
        ctx: &mut Context,
        _this: u32,
        _Adapter: u32,
        _DeviceType: u32,
        pCaps: u32,
    ) -> u32 {
        note("IDirect3D9::GetDeviceCaps");
        device_caps(ctx, pCaps);
        S_OK
    }

    /// HMONITOR (UINT Adapter)
    #[win32_derive::dllexport]
    pub fn GetAdapterMonitor(_ctx: &mut Context, _this: u32, _Adapter: u32) -> u32 {
        note("IDirect3D9::GetAdapterMonitor");
        1
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; HWND hFocusWindow; DWORD BehaviorFlags; D3DPRESENT_PARAMETERS* pPresentationParameters; struct IDirect3DDevice9** ppReturnedDeviceInterface)
    #[win32_derive::dllexport]
    pub fn CreateDevice(
        ctx: &mut Context,
        _this: u32,
        Adapter: u32,
        DeviceType: u32,
        hFocusWindow: u32,
        BehaviorFlags: u32,
        pPresentationParameters: u32,
        ppReturnedDeviceInterface: u32,
    ) -> u32 {
        note("IDirect3D9::CreateDevice");
        // D3DPRESENT_PARAMETERS: BackBufferWidth, BackBufferHeight, BackBufferFormat,
        // BackBufferCount, MultiSampleType, MultiSampleQuality, SwapEffect, hDeviceWindow, Windowed,
        // EnableAutoDepthStencil, AutoDepthStencilFormat, Flags, FullScreen_RefreshRateInHz,
        // PresentationInterval. A zero size or format takes the window's (1280x720 here) or X8R8G8B8.
        let mut pp: [u32; 14] = ctx.memory.read(pPresentationParameters);
        if pp[0] == 0 || pp[1] == 0 {
            pp[0] = 1280;
            pp[1] = 720;
        }
        if pp[2] == D3DFMT_UNKNOWN {
            pp[2] = D3DFMT_X8R8G8B8;
        }
        pp[3] = pp[3].max(1);
        ctx.memory.write(pPresentationParameters, pp);
        log::info!(
            "d3d9: CreateDevice(adapter {Adapter}, type {DeviceType}, hwnd {hFocusWindow:#x}, flags {BehaviorFlags:#x}): {}x{} format {}, windowed {}, depth {} format {}",
            pp[0],
            pp[1],
            pp[2],
            pp[8],
            pp[9],
            pp[10]
        );
        let device = create(ctx, Kind::Device, Object::default());
        let backbuffer = create_implicit(
            ctx,
            Kind::Surface,
            surface(
                pp[0],
                pp[1],
                pp[2],
                D3DUSAGE_RENDERTARGET,
                D3DPOOL_DEFAULT,
                0,
            ),
        );
        let depth = if pp[9] != 0 {
            create_implicit(
                ctx,
                Kind::Surface,
                surface(
                    pp[0],
                    pp[1],
                    pp[10],
                    D3DUSAGE_DEPTHSTENCIL,
                    D3DPOOL_DEFAULT,
                    0,
                ),
            )
        } else {
            0
        };
        let swapchain = create_implicit(
            ctx,
            Kind::SwapChain,
            Object {
                children: vec![backbuffer],
                ..Default::default()
            },
        );
        let mut state = lock();
        state.device = device;
        state.present_params = pp;
        state.creation = [Adapter, DeviceType, hFocusWindow, BehaviorFlags];
        state.backbuffer = backbuffer;
        state.depth_stencil = depth;
        state.render_targets = [backbuffer, 0, 0, 0];
        state.swapchain = swapchain;
        state.viewport = [0, 0, pp[0], pp[1], 0, 1.0f32.to_bits()];
        drop(state);
        ctx.memory.write::<u32>(ppReturnedDeviceInterface, device);
        S_OK
    }
}

/// IDirect3DDevice9: 119 methods.
pub mod IDirect3DDevice9 {
    use super::*;

    com_methods!(
        "IDirect3DDevice9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "TestCooperativeLevel",
            "GetAvailableTextureMem",
            "EvictManagedResources",
            "GetDirect3D",
            "GetDeviceCaps",
            "GetDisplayMode",
            "GetCreationParameters",
            "SetCursorProperties",
            "SetCursorPosition",
            "ShowCursor",
            "CreateAdditionalSwapChain",
            "GetSwapChain",
            "GetNumberOfSwapChains",
            "Reset",
            "Present",
            "GetBackBuffer",
            "GetRasterStatus",
            "SetDialogBoxMode",
            "SetGammaRamp",
            "GetGammaRamp",
            "CreateTexture",
            "CreateVolumeTexture",
            "CreateCubeTexture",
            "CreateVertexBuffer",
            "CreateIndexBuffer",
            "CreateRenderTarget",
            "CreateDepthStencilSurface",
            "UpdateSurface",
            "UpdateTexture",
            "GetRenderTargetData",
            "GetFrontBufferData",
            "StretchRect",
            "ColorFill",
            "CreateOffscreenPlainSurface",
            "SetRenderTarget",
            "GetRenderTarget",
            "SetDepthStencilSurface",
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
            "CreateStateBlock",
            "BeginStateBlock",
            "EndStateBlock",
            "SetClipStatus",
            "GetClipStatus",
            "GetTexture",
            "SetTexture",
            "GetTextureStageState",
            "SetTextureStageState",
            "GetSamplerState",
            "SetSamplerState",
            "ValidateDevice",
            "SetPaletteEntries",
            "GetPaletteEntries",
            "SetCurrentTexturePalette",
            "GetCurrentTexturePalette",
            "SetScissorRect",
            "GetScissorRect",
            "SetSoftwareVertexProcessing",
            "GetSoftwareVertexProcessing",
            "SetNPatchMode",
            "GetNPatchMode",
            "DrawPrimitive",
            "DrawIndexedPrimitive",
            "DrawPrimitiveUP",
            "DrawIndexedPrimitiveUP",
            "ProcessVertices",
            "CreateVertexDeclaration",
            "SetVertexDeclaration",
            "GetVertexDeclaration",
            "SetFVF",
            "GetFVF",
            "CreateVertexShader",
            "SetVertexShader",
            "GetVertexShader",
            "SetVertexShaderConstantF",
            "GetVertexShaderConstantF",
            "SetVertexShaderConstantI",
            "GetVertexShaderConstantI",
            "SetVertexShaderConstantB",
            "GetVertexShaderConstantB",
            "SetStreamSource",
            "GetStreamSource",
            "SetStreamSourceFreq",
            "GetStreamSourceFreq",
            "SetIndices",
            "GetIndices",
            "CreatePixelShader",
            "SetPixelShader",
            "GetPixelShader",
            "SetPixelShaderConstantF",
            "GetPixelShaderConstantF",
            "SetPixelShaderConstantI",
            "GetPixelShaderConstantI",
            "SetPixelShaderConstantB",
            "GetPixelShaderConstantB",
            "DrawRectPatch",
            "DrawTriPatch",
            "DeletePatch",
            "CreateQuery",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DDevice9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice9::Release");
        release(ctx, this)
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn TestCooperativeLevel(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::TestCooperativeLevel");
        S_OK
    }

    /// UINT ()
    #[win32_derive::dllexport]
    pub fn GetAvailableTextureMem(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::GetAvailableTextureMem");
        256 << 20
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn EvictManagedResources(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::EvictManagedResources");
        S_OK
    }

    /// HRESULT (IDirect3D9** ppD3D9)
    #[win32_derive::dllexport]
    pub fn GetDirect3D(ctx: &mut Context, _this: u32, ppD3D9: u32) -> u32 {
        note("IDirect3DDevice9::GetDirect3D");
        let d3d = lock().d3d;
        out_ref(ctx, ppD3D9, d3d)
    }

    /// HRESULT (D3DCAPS9* pCaps)
    #[win32_derive::dllexport]
    pub fn GetDeviceCaps(ctx: &mut Context, _this: u32, pCaps: u32) -> u32 {
        note("IDirect3DDevice9::GetDeviceCaps");
        device_caps(ctx, pCaps);
        S_OK
    }

    /// HRESULT (UINT iSwapChain; D3DDISPLAYMODE* pMode)
    #[win32_derive::dllexport]
    pub fn GetDisplayMode(ctx: &mut Context, _this: u32, _iSwapChain: u32, pMode: u32) -> u32 {
        note("IDirect3DDevice9::GetDisplayMode");
        let pp = lock().present_params;
        let (w, h) = if pp[8] != 0 { DESKTOP } else { (pp[0], pp[1]) };
        ctx.memory
            .write::<[u32; 4]>(pMode, [w, h, 60, D3DFMT_X8R8G8B8]);
        S_OK
    }

    /// HRESULT (D3DDEVICE_CREATION_PARAMETERS *pParameters)
    #[win32_derive::dllexport]
    pub fn GetCreationParameters(ctx: &mut Context, _this: u32, pParameters: u32) -> u32 {
        note("IDirect3DDevice9::GetCreationParameters");
        let c = lock().creation;
        ctx.memory.write(pParameters, c);
        S_OK
    }

    /// HRESULT (UINT XHotSpot; UINT YHotSpot; IDirect3DSurface9* pCursorBitmap)
    #[win32_derive::dllexport]
    pub fn SetCursorProperties(
        _ctx: &mut Context,
        _this: u32,
        _XHotSpot: u32,
        _YHotSpot: u32,
        _pCursorBitmap: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetCursorProperties");
        S_OK
    }

    /// void (int X; int Y; DWORD Flags)
    #[win32_derive::dllexport]
    pub fn SetCursorPosition(_ctx: &mut Context, _this: u32, _X: u32, _Y: u32, _Flags: u32) -> u32 {
        note("IDirect3DDevice9::SetCursorPosition");
        0
    }

    /// BOOL (BOOL bShow)
    #[win32_derive::dllexport]
    pub fn ShowCursor(_ctx: &mut Context, _this: u32, _bShow: u32) -> u32 {
        note("IDirect3DDevice9::ShowCursor");
        0
    }

    /// HRESULT (D3DPRESENT_PARAMETERS* pPresentationParameters; IDirect3DSwapChain9** pSwapChain)
    #[win32_derive::dllexport]
    pub fn CreateAdditionalSwapChain(
        ctx: &mut Context,
        _this: u32,
        pPresentationParameters: u32,
        pSwapChain: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateAdditionalSwapChain");
        // A windowed game presents through one of these (Hitman: Blood Money does): its own
        // back buffer, sized by the parameters or the device's.
        let mut pp: [u32; 14] = ctx.memory.read(pPresentationParameters);
        let dev = lock().present_params;
        if pp[0] == 0 || pp[1] == 0 {
            pp[0] = dev[0];
            pp[1] = dev[1];
        }
        if pp[2] == D3DFMT_UNKNOWN {
            pp[2] = dev[2];
        }
        ctx.memory.write(pPresentationParameters, pp);
        log::info!(
            "d3d9: CreateAdditionalSwapChain: {}x{} format {}",
            pp[0],
            pp[1],
            pp[2]
        );
        let backbuffer = create_implicit(
            ctx,
            Kind::Surface,
            surface(
                pp[0],
                pp[1],
                pp[2],
                D3DUSAGE_RENDERTARGET,
                D3DPOOL_DEFAULT,
                0,
            ),
        );
        let blob = pp.iter().flat_map(|v| v.to_le_bytes()).collect();
        let sc = create(
            ctx,
            Kind::SwapChain,
            Object {
                children: vec![backbuffer],
                blob,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(pSwapChain, sc);
        S_OK
    }

    /// HRESULT (UINT iSwapChain; IDirect3DSwapChain9** pSwapChain)
    #[win32_derive::dllexport]
    pub fn GetSwapChain(ctx: &mut Context, _this: u32, iSwapChain: u32, pSwapChain: u32) -> u32 {
        note("IDirect3DDevice9::GetSwapChain");
        if iSwapChain != 0 {
            return D3DERR_INVALIDCALL;
        }
        let sc = lock().swapchain;
        out_ref(ctx, pSwapChain, sc)
    }

    /// UINT ()
    #[win32_derive::dllexport]
    pub fn GetNumberOfSwapChains(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::GetNumberOfSwapChains");
        1
    }

    /// HRESULT (D3DPRESENT_PARAMETERS* pPresentationParameters)
    #[win32_derive::dllexport]
    pub fn Reset(ctx: &mut Context, _this: u32, pPresentationParameters: u32) -> u32 {
        note("IDirect3DDevice9::Reset");
        let mut pp: [u32; 14] = ctx.memory.read(pPresentationParameters);
        if pp[0] == 0 || pp[1] == 0 {
            pp[0] = 1280;
            pp[1] = 720;
        }
        if pp[2] == D3DFMT_UNKNOWN {
            pp[2] = D3DFMT_X8R8G8B8;
        }
        log::info!(
            "d3d9: Reset: {}x{} format {}, windowed {}",
            pp[0],
            pp[1],
            pp[2],
            pp[8]
        );
        ctx.memory.write(pPresentationParameters, pp);
        let mut state = lock();
        state.present_params = pp;
        let bb = state.backbuffer;
        if let Some(o) = state.objects.get_mut(&bb) {
            o.width = pp[0];
            o.height = pp[1];
            o.format = pp[2];
            o.size = image_size(pp[2], pp[0], pp[1]).1;
        }
        S_OK
    }

    /// HRESULT (const RECT *src_rect; const RECT *dst_rect; HWND dst_window_override; const RGNDATA *dirty_region)
    #[win32_derive::dllexport]
    pub fn Present(
        ctx: &mut Context,
        _this: u32,
        _src_rect: u32,
        _dst_rect: u32,
        _dst_window_override: u32,
        _dirty_region: u32,
    ) -> u32 {
        note("IDirect3DDevice9::Present");
        let mut state = lock();
        state.frames += 1;
        let (frames, draws) = (state.frames, state.draws);
        drop(state);
        if frames.is_power_of_two() || frames % 600 == 0 {
            log::info!("d3d9: Present: frame {frames}, {draws} draws so far");
            com::report();
        }
        // Host input is the main thread's (the host's window state is single-threaded); the
        // game also presents from a loading thread (Hitman: Blood Money, loading a mission).
        if ctx.thread_id == 1 {
            crate::user32::pump_host_input();
        }
        S_OK
    }

    /// HRESULT (UINT iSwapChain; UINT iBackBuffer; D3DBACKBUFFER_TYPE Type; IDirect3DSurface9** ppBackBuffer)
    #[win32_derive::dllexport]
    pub fn GetBackBuffer(
        ctx: &mut Context,
        _this: u32,
        _iSwapChain: u32,
        _iBackBuffer: u32,
        _Type: u32,
        ppBackBuffer: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetBackBuffer");
        let bb = lock().backbuffer;
        out_ref(ctx, ppBackBuffer, bb)
    }

    /// HRESULT (UINT iSwapChain; D3DRASTER_STATUS* pRasterStatus)
    #[win32_derive::dllexport]
    pub fn GetRasterStatus(
        ctx: &mut Context,
        _this: u32,
        _iSwapChain: u32,
        pRasterStatus: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetRasterStatus");
        ctx.memory.write::<[u32; 2]>(pRasterStatus, [1, 0]);
        S_OK
    }

    /// HRESULT (BOOL bEnableDialogs)
    #[win32_derive::dllexport]
    pub fn SetDialogBoxMode(_ctx: &mut Context, _this: u32, _bEnableDialogs: u32) -> u32 {
        note("IDirect3DDevice9::SetDialogBoxMode");
        S_OK
    }

    /// void (UINT swapchain_idx; DWORD flags; const D3DGAMMARAMP *ramp)
    #[win32_derive::dllexport]
    pub fn SetGammaRamp(
        _ctx: &mut Context,
        _this: u32,
        _swapchain_idx: u32,
        _flags: u32,
        _ramp: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetGammaRamp");
        0
    }

    /// void (UINT iSwapChain; D3DGAMMARAMP* pRamp)
    #[win32_derive::dllexport]
    pub fn GetGammaRamp(ctx: &mut Context, _this: u32, _iSwapChain: u32, pRamp: u32) -> u32 {
        note("IDirect3DDevice9::GetGammaRamp");
        // D3DGAMMARAMP: three ramps of 256 WORDs, the identity.
        for c in 0..3u32 {
            for i in 0..256u32 {
                ctx.memory
                    .write::<u16>(pRamp + 512 * c + 2 * i, (i * 257) as u16);
            }
        }
        0
    }

    /// HRESULT (UINT Width; UINT Height; UINT Levels; DWORD Usage; D3DFORMAT Format; D3DPOOL Pool; IDirect3DTexture9** ppTexture; HANDLE* pSharedHandle)
    #[win32_derive::dllexport]
    pub fn CreateTexture(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Levels: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppTexture: u32,
        _pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateTexture");
        let t = create_texture(
            ctx,
            Kind::Texture,
            Width,
            Height,
            1,
            Levels,
            Usage,
            Format,
            Pool,
            1,
        );
        log::debug!(
            "d3d9: CreateTexture({Width}x{Height}, {Levels} levels, usage {Usage:#x}, format {Format:#x}, pool {Pool}) = {t:#x}"
        );
        ctx.memory.write::<u32>(ppTexture, t);
        S_OK
    }

    /// HRESULT (UINT Width; UINT Height; UINT Depth; UINT Levels; DWORD Usage; D3DFORMAT Format; D3DPOOL Pool; IDirect3DVolumeTexture9** ppVolumeTexture; HANDLE* pSharedHandle)
    #[win32_derive::dllexport]
    pub fn CreateVolumeTexture(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Depth: u32,
        Levels: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppVolumeTexture: u32,
        _pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateVolumeTexture");
        let t = create_texture(
            ctx,
            Kind::VolumeTexture,
            Width,
            Height,
            Depth,
            Levels,
            Usage,
            Format,
            Pool,
            1,
        );
        ctx.memory.write::<u32>(ppVolumeTexture, t);
        S_OK
    }

    /// HRESULT (UINT EdgeLength; UINT Levels; DWORD Usage; D3DFORMAT Format; D3DPOOL Pool; IDirect3DCubeTexture9** ppCubeTexture; HANDLE* pSharedHandle)
    #[win32_derive::dllexport]
    pub fn CreateCubeTexture(
        ctx: &mut Context,
        _this: u32,
        EdgeLength: u32,
        Levels: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppCubeTexture: u32,
        _pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateCubeTexture");
        let t = create_texture(
            ctx,
            Kind::CubeTexture,
            EdgeLength,
            EdgeLength,
            1,
            Levels,
            Usage,
            Format,
            Pool,
            6,
        );
        ctx.memory.write::<u32>(ppCubeTexture, t);
        S_OK
    }

    /// HRESULT (UINT Length; DWORD Usage; DWORD FVF; D3DPOOL Pool; IDirect3DVertexBuffer9** ppVertexBuffer; HANDLE* pSharedHandle)
    #[win32_derive::dllexport]
    pub fn CreateVertexBuffer(
        ctx: &mut Context,
        _this: u32,
        Length: u32,
        Usage: u32,
        FVF: u32,
        Pool: u32,
        ppVertexBuffer: u32,
        _pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateVertexBuffer");
        let b = create(
            ctx,
            Kind::VertexBuffer,
            Object {
                size: Length,
                usage: Usage,
                format: FVF,
                pool: Pool,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(ppVertexBuffer, b);
        S_OK
    }

    /// HRESULT (UINT Length; DWORD Usage; D3DFORMAT Format; D3DPOOL Pool; IDirect3DIndexBuffer9** ppIndexBuffer; HANDLE* pSharedHandle)
    #[win32_derive::dllexport]
    pub fn CreateIndexBuffer(
        ctx: &mut Context,
        _this: u32,
        Length: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppIndexBuffer: u32,
        _pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateIndexBuffer");
        let b = create(
            ctx,
            Kind::IndexBuffer,
            Object {
                size: Length,
                usage: Usage,
                format: Format,
                pool: Pool,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(ppIndexBuffer, b);
        S_OK
    }

    /// HRESULT (UINT Width; UINT Height; D3DFORMAT Format; D3DMULTISAMPLE_TYPE MultiSample; DWORD MultisampleQuality; BOOL Lockable; IDirect3DSurface9** ppSurface; HANDLE* pSharedHandle)
    #[win32_derive::dllexport]
    pub fn CreateRenderTarget(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Format: u32,
        _MultiSample: u32,
        _MultisampleQuality: u32,
        _Lockable: u32,
        ppSurface: u32,
        _pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateRenderTarget");
        let s = create(
            ctx,
            Kind::Surface,
            surface(
                Width,
                Height,
                Format,
                D3DUSAGE_RENDERTARGET,
                D3DPOOL_DEFAULT,
                0,
            ),
        );
        ctx.memory.write::<u32>(ppSurface, s);
        S_OK
    }

    /// HRESULT (UINT Width; UINT Height; D3DFORMAT Format; D3DMULTISAMPLE_TYPE MultiSample; DWORD MultisampleQuality; BOOL Discard; IDirect3DSurface9** ppSurface; HANDLE* pSharedHandle)
    #[win32_derive::dllexport]
    pub fn CreateDepthStencilSurface(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Format: u32,
        _MultiSample: u32,
        _MultisampleQuality: u32,
        _Discard: u32,
        ppSurface: u32,
        _pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateDepthStencilSurface");
        let s = create(
            ctx,
            Kind::Surface,
            surface(
                Width,
                Height,
                Format,
                D3DUSAGE_DEPTHSTENCIL,
                D3DPOOL_DEFAULT,
                0,
            ),
        );
        ctx.memory.write::<u32>(ppSurface, s);
        S_OK
    }

    /// HRESULT (IDirect3DSurface9 *src_surface; const RECT *src_rect; IDirect3DSurface9 *dst_surface; const POINT *dst_point)
    #[win32_derive::dllexport]
    pub fn UpdateSurface(
        _ctx: &mut Context,
        _this: u32,
        _src_surface: u32,
        _src_rect: u32,
        _dst_surface: u32,
        _dst_point: u32,
    ) -> u32 {
        note("IDirect3DDevice9::UpdateSurface");
        S_OK
    }

    /// HRESULT (IDirect3DBaseTexture9* pSourceTexture; IDirect3DBaseTexture9* pDestinationTexture)
    #[win32_derive::dllexport]
    pub fn UpdateTexture(
        _ctx: &mut Context,
        _this: u32,
        _pSourceTexture: u32,
        _pDestinationTexture: u32,
    ) -> u32 {
        note("IDirect3DDevice9::UpdateTexture");
        S_OK
    }

    /// HRESULT (IDirect3DSurface9* pRenderTarget; IDirect3DSurface9* pDestSurface)
    #[win32_derive::dllexport]
    pub fn GetRenderTargetData(
        _ctx: &mut Context,
        _this: u32,
        _pRenderTarget: u32,
        _pDestSurface: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetRenderTargetData");
        S_OK
    }

    /// HRESULT (UINT iSwapChain; IDirect3DSurface9* pDestSurface)
    #[win32_derive::dllexport]
    pub fn GetFrontBufferData(
        _ctx: &mut Context,
        _this: u32,
        _iSwapChain: u32,
        _pDestSurface: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetFrontBufferData");
        S_OK
    }

    /// HRESULT (IDirect3DSurface9 *src_surface; const RECT *src_rect; IDirect3DSurface9 *dst_surface; const RECT *dst_rect; D3DTEXTUREFILTERTYPE filter)
    #[win32_derive::dllexport]
    pub fn StretchRect(
        _ctx: &mut Context,
        _this: u32,
        _src_surface: u32,
        _src_rect: u32,
        _dst_surface: u32,
        _dst_rect: u32,
        _filter: u32,
    ) -> u32 {
        note("IDirect3DDevice9::StretchRect");
        S_OK
    }

    /// HRESULT (IDirect3DSurface9 *surface; const RECT *rect; D3DCOLOR color)
    #[win32_derive::dllexport]
    pub fn ColorFill(
        _ctx: &mut Context,
        _this: u32,
        _surface: u32,
        _rect: u32,
        _color: u32,
    ) -> u32 {
        note("IDirect3DDevice9::ColorFill");
        S_OK
    }

    /// HRESULT (UINT Width; UINT Height; D3DFORMAT Format; D3DPOOL Pool; IDirect3DSurface9** ppSurface; HANDLE* pSharedHandle)
    #[win32_derive::dllexport]
    pub fn CreateOffscreenPlainSurface(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Format: u32,
        Pool: u32,
        ppSurface: u32,
        _pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateOffscreenPlainSurface");
        let s = create(
            ctx,
            Kind::Surface,
            surface(Width, Height, Format, 0, Pool, 0),
        );
        ctx.memory.write::<u32>(ppSurface, s);
        S_OK
    }

    /// HRESULT (DWORD RenderTargetIndex; IDirect3DSurface9* pRenderTarget)
    #[win32_derive::dllexport]
    pub fn SetRenderTarget(
        _ctx: &mut Context,
        _this: u32,
        RenderTargetIndex: u32,
        pRenderTarget: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetRenderTarget");
        if RenderTargetIndex >= 4 || (RenderTargetIndex == 0 && pRenderTarget == 0) {
            return D3DERR_INVALIDCALL;
        }
        lock().render_targets[RenderTargetIndex as usize] = pRenderTarget;
        S_OK
    }

    /// HRESULT (DWORD RenderTargetIndex; IDirect3DSurface9** ppRenderTarget)
    #[win32_derive::dllexport]
    pub fn GetRenderTarget(
        ctx: &mut Context,
        _this: u32,
        RenderTargetIndex: u32,
        ppRenderTarget: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetRenderTarget");
        if RenderTargetIndex >= 4 {
            return D3DERR_INVALIDCALL;
        }
        let rt = lock().render_targets[RenderTargetIndex as usize];
        out_ref(ctx, ppRenderTarget, rt)
    }

    /// HRESULT (IDirect3DSurface9* pNewZStencil)
    #[win32_derive::dllexport]
    pub fn SetDepthStencilSurface(_ctx: &mut Context, _this: u32, pNewZStencil: u32) -> u32 {
        note("IDirect3DDevice9::SetDepthStencilSurface");
        lock().depth_stencil = pNewZStencil;
        S_OK
    }

    /// HRESULT (IDirect3DSurface9** ppZStencilSurface)
    #[win32_derive::dllexport]
    pub fn GetDepthStencilSurface(ctx: &mut Context, _this: u32, ppZStencilSurface: u32) -> u32 {
        note("IDirect3DDevice9::GetDepthStencilSurface");
        let ds = lock().depth_stencil;
        out_ref(ctx, ppZStencilSurface, ds)
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn BeginScene(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::BeginScene");
        S_OK
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn EndScene(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::EndScene");
        S_OK
    }

    /// HRESULT (DWORD rect_count; const D3DRECT *rects; DWORD flags; D3DCOLOR color; float z; DWORD stencil)
    #[win32_derive::dllexport]
    pub fn Clear(
        _ctx: &mut Context,
        _this: u32,
        _rect_count: u32,
        _rects: u32,
        _flags: u32,
        _color: u32,
        _z: f32,
        _stencil: u32,
    ) -> u32 {
        note("IDirect3DDevice9::Clear");
        S_OK
    }

    /// HRESULT (D3DTRANSFORMSTATETYPE state; const D3DMATRIX *matrix)
    #[win32_derive::dllexport]
    pub fn SetTransform(ctx: &mut Context, _this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice9::SetTransform");
        let m: [f32; 16] = ctx.memory.read(matrix);
        lock().transforms.insert(state, m);
        S_OK
    }

    /// HRESULT (D3DTRANSFORMSTATETYPE State; D3DMATRIX* pMatrix)
    #[win32_derive::dllexport]
    pub fn GetTransform(ctx: &mut Context, _this: u32, State: u32, pMatrix: u32) -> u32 {
        note("IDirect3DDevice9::GetTransform");
        const IDENTITY: [f32; 16] = [
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
        ];
        let m = lock().transforms.get(&State).copied().unwrap_or(IDENTITY);
        ctx.memory.write(pMatrix, m);
        S_OK
    }

    /// HRESULT (D3DTRANSFORMSTATETYPE state; const D3DMATRIX *matrix)
    #[win32_derive::dllexport]
    pub fn MultiplyTransform(_ctx: &mut Context, _this: u32, _state: u32, _matrix: u32) -> u32 {
        note("IDirect3DDevice9::MultiplyTransform");
        E_NOTIMPL
    }

    /// HRESULT (const D3DVIEWPORT9 *viewport)
    #[win32_derive::dllexport]
    pub fn SetViewport(ctx: &mut Context, _this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice9::SetViewport");
        let v: [u32; 6] = ctx.memory.read(viewport);
        lock().viewport = v;
        S_OK
    }

    /// HRESULT (D3DVIEWPORT9* pViewport)
    #[win32_derive::dllexport]
    pub fn GetViewport(ctx: &mut Context, _this: u32, pViewport: u32) -> u32 {
        note("IDirect3DDevice9::GetViewport");
        let v = lock().viewport;
        ctx.memory.write(pViewport, v);
        S_OK
    }

    /// HRESULT (const D3DMATERIAL9 *material)
    #[win32_derive::dllexport]
    pub fn SetMaterial(_ctx: &mut Context, _this: u32, _material: u32) -> u32 {
        note("IDirect3DDevice9::SetMaterial");
        S_OK
    }

    /// HRESULT (D3DMATERIAL9* pMaterial)
    #[win32_derive::dllexport]
    pub fn GetMaterial(ctx: &mut Context, _this: u32, pMaterial: u32) -> u32 {
        note("IDirect3DDevice9::GetMaterial");
        ctx.memory[pMaterial..][..68].fill(0);
        S_OK
    }

    /// HRESULT (DWORD index; const D3DLIGHT9 *light)
    #[win32_derive::dllexport]
    pub fn SetLight(_ctx: &mut Context, _this: u32, _index: u32, _light: u32) -> u32 {
        note("IDirect3DDevice9::SetLight");
        S_OK
    }

    /// HRESULT (DWORD Index; D3DLIGHT9*)
    #[win32_derive::dllexport]
    pub fn GetLight(_ctx: &mut Context, _this: u32, _Index: u32, _a1: u32) -> u32 {
        note("IDirect3DDevice9::GetLight");
        E_NOTIMPL
    }

    /// HRESULT (DWORD Index; BOOL Enable)
    #[win32_derive::dllexport]
    pub fn LightEnable(_ctx: &mut Context, _this: u32, _Index: u32, _Enable: u32) -> u32 {
        note("IDirect3DDevice9::LightEnable");
        S_OK
    }

    /// HRESULT (DWORD Index; BOOL* pEnable)
    #[win32_derive::dllexport]
    pub fn GetLightEnable(ctx: &mut Context, _this: u32, _Index: u32, pEnable: u32) -> u32 {
        note("IDirect3DDevice9::GetLightEnable");
        ctx.memory.write::<u32>(pEnable, 0);
        S_OK
    }

    /// HRESULT (DWORD index; const float *plane)
    #[win32_derive::dllexport]
    pub fn SetClipPlane(_ctx: &mut Context, _this: u32, _index: u32, _plane: u32) -> u32 {
        note("IDirect3DDevice9::SetClipPlane");
        S_OK
    }

    /// HRESULT (DWORD Index; float* pPlane)
    #[win32_derive::dllexport]
    pub fn GetClipPlane(ctx: &mut Context, _this: u32, _Index: u32, pPlane: u32) -> u32 {
        note("IDirect3DDevice9::GetClipPlane");
        ctx.memory[pPlane..][..16].fill(0);
        S_OK
    }

    /// HRESULT (D3DRENDERSTATETYPE State; DWORD Value)
    #[win32_derive::dllexport]
    pub fn SetRenderState(_ctx: &mut Context, _this: u32, State: u32, Value: u32) -> u32 {
        note("IDirect3DDevice9::SetRenderState");
        lock().render_states.insert(State, Value);
        S_OK
    }

    /// HRESULT (D3DRENDERSTATETYPE State; DWORD* pValue)
    #[win32_derive::dllexport]
    pub fn GetRenderState(ctx: &mut Context, _this: u32, State: u32, pValue: u32) -> u32 {
        note("IDirect3DDevice9::GetRenderState");
        let v = lock().render_states.get(&State).copied().unwrap_or(0);
        ctx.memory.write::<u32>(pValue, v);
        S_OK
    }

    /// HRESULT (D3DSTATEBLOCKTYPE Type; IDirect3DStateBlock9** ppSB)
    #[win32_derive::dllexport]
    pub fn CreateStateBlock(ctx: &mut Context, _this: u32, Type: u32, ppSB: u32) -> u32 {
        note("IDirect3DDevice9::CreateStateBlock");
        let sb = create(
            ctx,
            Kind::StateBlock,
            Object {
                format: Type,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(ppSB, sb);
        S_OK
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn BeginStateBlock(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::BeginStateBlock");
        S_OK
    }

    /// HRESULT (IDirect3DStateBlock9** ppSB)
    #[win32_derive::dllexport]
    pub fn EndStateBlock(ctx: &mut Context, _this: u32, ppSB: u32) -> u32 {
        note("IDirect3DDevice9::EndStateBlock");
        let sb = create(ctx, Kind::StateBlock, Object::default());
        ctx.memory.write::<u32>(ppSB, sb);
        S_OK
    }

    /// HRESULT (const D3DCLIPSTATUS9 *clip_status)
    #[win32_derive::dllexport]
    pub fn SetClipStatus(_ctx: &mut Context, _this: u32, _clip_status: u32) -> u32 {
        note("IDirect3DDevice9::SetClipStatus");
        S_OK
    }

    /// HRESULT (D3DCLIPSTATUS9* pClipStatus)
    #[win32_derive::dllexport]
    pub fn GetClipStatus(ctx: &mut Context, _this: u32, pClipStatus: u32) -> u32 {
        note("IDirect3DDevice9::GetClipStatus");
        ctx.memory[pClipStatus..][..8].fill(0);
        S_OK
    }

    /// HRESULT (DWORD Stage; IDirect3DBaseTexture9** ppTexture)
    #[win32_derive::dllexport]
    pub fn GetTexture(ctx: &mut Context, _this: u32, Stage: u32, ppTexture: u32) -> u32 {
        note("IDirect3DDevice9::GetTexture");
        let t = lock().textures.get(&Stage).copied().unwrap_or(0);
        // No texture is a null pointer and success.
        out_ref(ctx, ppTexture, t);
        S_OK
    }

    /// HRESULT (DWORD Stage; IDirect3DBaseTexture9* pTexture)
    #[win32_derive::dllexport]
    pub fn SetTexture(_ctx: &mut Context, _this: u32, Stage: u32, pTexture: u32) -> u32 {
        note("IDirect3DDevice9::SetTexture");
        lock().textures.insert(Stage, pTexture);
        S_OK
    }

    /// HRESULT (DWORD Stage; D3DTEXTURESTAGESTATETYPE Type; DWORD* pValue)
    #[win32_derive::dllexport]
    pub fn GetTextureStageState(
        ctx: &mut Context,
        _this: u32,
        Stage: u32,
        Type: u32,
        pValue: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetTextureStageState");
        let v = lock()
            .stage_states
            .get(&(Stage, Type))
            .copied()
            .unwrap_or(0);
        ctx.memory.write::<u32>(pValue, v);
        S_OK
    }

    /// HRESULT (DWORD Stage; D3DTEXTURESTAGESTATETYPE Type; DWORD Value)
    #[win32_derive::dllexport]
    pub fn SetTextureStageState(
        _ctx: &mut Context,
        _this: u32,
        Stage: u32,
        Type: u32,
        Value: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetTextureStageState");
        lock().stage_states.insert((Stage, Type), Value);
        S_OK
    }

    /// HRESULT (DWORD Sampler; D3DSAMPLERSTATETYPE Type; DWORD* pValue)
    #[win32_derive::dllexport]
    pub fn GetSamplerState(
        ctx: &mut Context,
        _this: u32,
        Sampler: u32,
        Type: u32,
        pValue: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetSamplerState");
        let v = lock()
            .sampler_states
            .get(&(Sampler, Type))
            .copied()
            .unwrap_or(0);
        ctx.memory.write::<u32>(pValue, v);
        S_OK
    }

    /// HRESULT (DWORD Sampler; D3DSAMPLERSTATETYPE Type; DWORD Value)
    #[win32_derive::dllexport]
    pub fn SetSamplerState(
        _ctx: &mut Context,
        _this: u32,
        Sampler: u32,
        Type: u32,
        Value: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetSamplerState");
        lock().sampler_states.insert((Sampler, Type), Value);
        S_OK
    }

    /// HRESULT (DWORD* pNumPasses)
    #[win32_derive::dllexport]
    pub fn ValidateDevice(ctx: &mut Context, _this: u32, pNumPasses: u32) -> u32 {
        note("IDirect3DDevice9::ValidateDevice");
        if pNumPasses != 0 {
            ctx.memory.write::<u32>(pNumPasses, 1);
        }
        S_OK
    }

    /// HRESULT (UINT palette_idx; const PALETTEENTRY *entries)
    #[win32_derive::dllexport]
    pub fn SetPaletteEntries(
        _ctx: &mut Context,
        _this: u32,
        _palette_idx: u32,
        _entries: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetPaletteEntries");
        S_OK
    }

    /// HRESULT (UINT PaletteNumber; PALETTEENTRY* pEntries)
    #[win32_derive::dllexport]
    pub fn GetPaletteEntries(
        _ctx: &mut Context,
        _this: u32,
        _PaletteNumber: u32,
        _pEntries: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetPaletteEntries");
        E_NOTIMPL
    }

    /// HRESULT (UINT PaletteNumber)
    #[win32_derive::dllexport]
    pub fn SetCurrentTexturePalette(_ctx: &mut Context, _this: u32, _PaletteNumber: u32) -> u32 {
        note("IDirect3DDevice9::SetCurrentTexturePalette");
        S_OK
    }

    /// HRESULT (UINT *PaletteNumber)
    #[win32_derive::dllexport]
    pub fn GetCurrentTexturePalette(_ctx: &mut Context, _this: u32, _PaletteNumber: u32) -> u32 {
        note("IDirect3DDevice9::GetCurrentTexturePalette");
        E_NOTIMPL
    }

    /// HRESULT (const RECT *rect)
    #[win32_derive::dllexport]
    pub fn SetScissorRect(_ctx: &mut Context, _this: u32, _rect: u32) -> u32 {
        note("IDirect3DDevice9::SetScissorRect");
        S_OK
    }

    /// HRESULT (RECT* pRect)
    #[win32_derive::dllexport]
    pub fn GetScissorRect(ctx: &mut Context, _this: u32, pRect: u32) -> u32 {
        note("IDirect3DDevice9::GetScissorRect");
        let pp = lock().present_params;
        ctx.memory.write::<[u32; 4]>(pRect, [0, 0, pp[0], pp[1]]);
        S_OK
    }

    /// HRESULT (BOOL bSoftware)
    #[win32_derive::dllexport]
    pub fn SetSoftwareVertexProcessing(_ctx: &mut Context, _this: u32, _bSoftware: u32) -> u32 {
        note("IDirect3DDevice9::SetSoftwareVertexProcessing");
        S_OK
    }

    /// BOOL ()
    #[win32_derive::dllexport]
    pub fn GetSoftwareVertexProcessing(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::GetSoftwareVertexProcessing");
        0
    }

    /// HRESULT (float nSegments)
    #[win32_derive::dllexport]
    pub fn SetNPatchMode(_ctx: &mut Context, _this: u32, _nSegments: f32) -> u32 {
        note("IDirect3DDevice9::SetNPatchMode");
        S_OK
    }

    /// float ()
    #[win32_derive::dllexport]
    pub fn GetNPatchMode(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::GetNPatchMode");
        0
    }

    /// HRESULT (D3DPRIMITIVETYPE PrimitiveType; UINT StartVertex; UINT PrimitiveCount)
    #[win32_derive::dllexport]
    pub fn DrawPrimitive(
        _ctx: &mut Context,
        _this: u32,
        _PrimitiveType: u32,
        _StartVertex: u32,
        _PrimitiveCount: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawPrimitive");
        lock().draws += 1;
        S_OK
    }

    /// HRESULT (D3DPRIMITIVETYPE; INT BaseVertexIndex; UINT MinVertexIndex; UINT NumVertices; UINT startIndex; UINT primCount)
    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitive(
        _ctx: &mut Context,
        _this: u32,
        _a0: u32,
        _BaseVertexIndex: u32,
        _MinVertexIndex: u32,
        _NumVertices: u32,
        _startIndex: u32,
        _primCount: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawIndexedPrimitive");
        lock().draws += 1;
        S_OK
    }

    /// HRESULT (D3DPRIMITIVETYPE primitive_type; UINT primitive_count; const void *data; UINT stride)
    #[win32_derive::dllexport]
    pub fn DrawPrimitiveUP(
        _ctx: &mut Context,
        _this: u32,
        _primitive_type: u32,
        _primitive_count: u32,
        _data: u32,
        _stride: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawPrimitiveUP");
        lock().draws += 1;
        S_OK
    }

    /// HRESULT (D3DPRIMITIVETYPE primitive_type; UINT min_vertex_idx; UINT vertex_count; UINT primitive_count; const void *index_data; D3DFORMAT index_format; const void *data; UINT stride)
    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitiveUP(
        _ctx: &mut Context,
        _this: u32,
        _primitive_type: u32,
        _min_vertex_idx: u32,
        _vertex_count: u32,
        _primitive_count: u32,
        _index_data: u32,
        _index_format: u32,
        _data: u32,
        _stride: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawIndexedPrimitiveUP");
        lock().draws += 1;
        S_OK
    }

    /// HRESULT (UINT SrcStartIndex; UINT DestIndex; UINT VertexCount; IDirect3DVertexBuffer9* pDestBuffer; IDirect3DVertexDeclaration9* pVertexDecl; DWORD Flags)
    #[win32_derive::dllexport]
    pub fn ProcessVertices(
        _ctx: &mut Context,
        _this: u32,
        _SrcStartIndex: u32,
        _DestIndex: u32,
        _VertexCount: u32,
        _pDestBuffer: u32,
        _pVertexDecl: u32,
        _Flags: u32,
    ) -> u32 {
        note("IDirect3DDevice9::ProcessVertices");
        E_NOTIMPL
    }

    /// HRESULT (const D3DVERTEXELEMENT9 *elements; IDirect3DVertexDeclaration9 **declaration)
    #[win32_derive::dllexport]
    pub fn CreateVertexDeclaration(
        ctx: &mut Context,
        _this: u32,
        elements: u32,
        declaration: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateVertexDeclaration");
        let blob = read_decl(ctx, elements);
        let d = create(
            ctx,
            Kind::VertexDeclaration,
            Object {
                blob,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(declaration, d);
        S_OK
    }

    /// HRESULT (IDirect3DVertexDeclaration9* pDecl)
    #[win32_derive::dllexport]
    pub fn SetVertexDeclaration(_ctx: &mut Context, _this: u32, pDecl: u32) -> u32 {
        note("IDirect3DDevice9::SetVertexDeclaration");
        lock().vertex_declaration = pDecl;
        S_OK
    }

    /// HRESULT (IDirect3DVertexDeclaration9** ppDecl)
    #[win32_derive::dllexport]
    pub fn GetVertexDeclaration(ctx: &mut Context, _this: u32, ppDecl: u32) -> u32 {
        note("IDirect3DDevice9::GetVertexDeclaration");
        let d = lock().vertex_declaration;
        out_ref(ctx, ppDecl, d);
        S_OK
    }

    /// HRESULT (DWORD FVF)
    #[win32_derive::dllexport]
    pub fn SetFVF(_ctx: &mut Context, _this: u32, FVF: u32) -> u32 {
        note("IDirect3DDevice9::SetFVF");
        lock().fvf = FVF;
        S_OK
    }

    /// HRESULT (DWORD* pFVF)
    #[win32_derive::dllexport]
    pub fn GetFVF(ctx: &mut Context, _this: u32, pFVF: u32) -> u32 {
        note("IDirect3DDevice9::GetFVF");
        let f = lock().fvf;
        ctx.memory.write::<u32>(pFVF, f);
        S_OK
    }

    /// HRESULT (const DWORD *byte_code; IDirect3DVertexShader9 **shader)
    #[win32_derive::dllexport]
    pub fn CreateVertexShader(ctx: &mut Context, _this: u32, byte_code: u32, shader: u32) -> u32 {
        note("IDirect3DDevice9::CreateVertexShader");
        let blob = read_shader(ctx, byte_code);
        log::debug!(
            "d3d9: CreateVertexShader: {} bytes, version {:#x}",
            blob.len(),
            u32::from_le_bytes(blob[..4].try_into().unwrap())
        );
        let s = create(
            ctx,
            Kind::VertexShader,
            Object {
                blob,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(shader, s);
        S_OK
    }

    /// HRESULT (IDirect3DVertexShader9* pShader)
    #[win32_derive::dllexport]
    pub fn SetVertexShader(_ctx: &mut Context, _this: u32, pShader: u32) -> u32 {
        note("IDirect3DDevice9::SetVertexShader");
        lock().vertex_shader = pShader;
        S_OK
    }

    /// HRESULT (IDirect3DVertexShader9** ppShader)
    #[win32_derive::dllexport]
    pub fn GetVertexShader(ctx: &mut Context, _this: u32, ppShader: u32) -> u32 {
        note("IDirect3DDevice9::GetVertexShader");
        let s = lock().vertex_shader;
        out_ref(ctx, ppShader, s);
        S_OK
    }

    /// HRESULT (UINT reg_idx; const float *data; UINT count)
    #[win32_derive::dllexport]
    pub fn SetVertexShaderConstantF(
        _ctx: &mut Context,
        _this: u32,
        _reg_idx: u32,
        _data: u32,
        _count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetVertexShaderConstantF");
        S_OK
    }

    /// HRESULT (UINT StartRegister; float* pConstantData; UINT Vector4fCount)
    #[win32_derive::dllexport]
    pub fn GetVertexShaderConstantF(
        _ctx: &mut Context,
        _this: u32,
        _StartRegister: u32,
        _pConstantData: u32,
        _Vector4fCount: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetVertexShaderConstantF");
        E_NOTIMPL
    }

    /// HRESULT (UINT reg_idx; const int *data; UINT count)
    #[win32_derive::dllexport]
    pub fn SetVertexShaderConstantI(
        _ctx: &mut Context,
        _this: u32,
        _reg_idx: u32,
        _data: u32,
        _count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetVertexShaderConstantI");
        S_OK
    }

    /// HRESULT (UINT StartRegister; int* pConstantData; UINT Vector4iCount)
    #[win32_derive::dllexport]
    pub fn GetVertexShaderConstantI(
        _ctx: &mut Context,
        _this: u32,
        _StartRegister: u32,
        _pConstantData: u32,
        _Vector4iCount: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetVertexShaderConstantI");
        E_NOTIMPL
    }

    /// HRESULT (UINT reg_idx; const BOOL *data; UINT count)
    #[win32_derive::dllexport]
    pub fn SetVertexShaderConstantB(
        _ctx: &mut Context,
        _this: u32,
        _reg_idx: u32,
        _data: u32,
        _count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetVertexShaderConstantB");
        S_OK
    }

    /// HRESULT (UINT StartRegister; BOOL* pConstantData; UINT BoolCount)
    #[win32_derive::dllexport]
    pub fn GetVertexShaderConstantB(
        _ctx: &mut Context,
        _this: u32,
        _StartRegister: u32,
        _pConstantData: u32,
        _BoolCount: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetVertexShaderConstantB");
        E_NOTIMPL
    }

    /// HRESULT (UINT StreamNumber; IDirect3DVertexBuffer9* pStreamData; UINT OffsetInBytes; UINT Stride)
    #[win32_derive::dllexport]
    pub fn SetStreamSource(
        _ctx: &mut Context,
        _this: u32,
        StreamNumber: u32,
        pStreamData: u32,
        OffsetInBytes: u32,
        Stride: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetStreamSource");
        lock()
            .streams
            .insert(StreamNumber, (pStreamData, OffsetInBytes, Stride));
        S_OK
    }

    /// HRESULT (UINT StreamNumber; IDirect3DVertexBuffer9** ppStreamData; UINT* OffsetInBytes; UINT* pStride)
    #[win32_derive::dllexport]
    pub fn GetStreamSource(
        ctx: &mut Context,
        _this: u32,
        StreamNumber: u32,
        ppStreamData: u32,
        OffsetInBytes: u32,
        pStride: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetStreamSource");
        let (vb, offset, stride) = lock()
            .streams
            .get(&StreamNumber)
            .copied()
            .unwrap_or_default();
        out_ref(ctx, ppStreamData, vb);
        ctx.memory.write::<u32>(OffsetInBytes, offset);
        ctx.memory.write::<u32>(pStride, stride);
        S_OK
    }

    /// HRESULT (UINT StreamNumber; UINT Divider)
    #[win32_derive::dllexport]
    pub fn SetStreamSourceFreq(
        _ctx: &mut Context,
        _this: u32,
        _StreamNumber: u32,
        _Divider: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetStreamSourceFreq");
        S_OK
    }

    /// HRESULT (UINT StreamNumber; UINT* Divider)
    #[win32_derive::dllexport]
    pub fn GetStreamSourceFreq(
        _ctx: &mut Context,
        _this: u32,
        _StreamNumber: u32,
        _Divider: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetStreamSourceFreq");
        E_NOTIMPL
    }

    /// HRESULT (IDirect3DIndexBuffer9* pIndexData)
    #[win32_derive::dllexport]
    pub fn SetIndices(_ctx: &mut Context, _this: u32, pIndexData: u32) -> u32 {
        note("IDirect3DDevice9::SetIndices");
        lock().indices = pIndexData;
        S_OK
    }

    /// HRESULT (IDirect3DIndexBuffer9** ppIndexData)
    #[win32_derive::dllexport]
    pub fn GetIndices(ctx: &mut Context, _this: u32, ppIndexData: u32) -> u32 {
        note("IDirect3DDevice9::GetIndices");
        let ib = lock().indices;
        out_ref(ctx, ppIndexData, ib);
        S_OK
    }

    /// HRESULT (const DWORD *byte_code; IDirect3DPixelShader9 **shader)
    #[win32_derive::dllexport]
    pub fn CreatePixelShader(ctx: &mut Context, _this: u32, byte_code: u32, shader: u32) -> u32 {
        note("IDirect3DDevice9::CreatePixelShader");
        let blob = read_shader(ctx, byte_code);
        log::debug!(
            "d3d9: CreatePixelShader: {} bytes, version {:#x}",
            blob.len(),
            u32::from_le_bytes(blob[..4].try_into().unwrap())
        );
        let s = create(
            ctx,
            Kind::PixelShader,
            Object {
                blob,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(shader, s);
        S_OK
    }

    /// HRESULT (IDirect3DPixelShader9* pShader)
    #[win32_derive::dllexport]
    pub fn SetPixelShader(_ctx: &mut Context, _this: u32, pShader: u32) -> u32 {
        note("IDirect3DDevice9::SetPixelShader");
        lock().pixel_shader = pShader;
        S_OK
    }

    /// HRESULT (IDirect3DPixelShader9** ppShader)
    #[win32_derive::dllexport]
    pub fn GetPixelShader(ctx: &mut Context, _this: u32, ppShader: u32) -> u32 {
        note("IDirect3DDevice9::GetPixelShader");
        let s = lock().pixel_shader;
        out_ref(ctx, ppShader, s);
        S_OK
    }

    /// HRESULT (UINT reg_idx; const float *data; UINT count)
    #[win32_derive::dllexport]
    pub fn SetPixelShaderConstantF(
        _ctx: &mut Context,
        _this: u32,
        _reg_idx: u32,
        _data: u32,
        _count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetPixelShaderConstantF");
        S_OK
    }

    /// HRESULT (UINT StartRegister; float* pConstantData; UINT Vector4fCount)
    #[win32_derive::dllexport]
    pub fn GetPixelShaderConstantF(
        _ctx: &mut Context,
        _this: u32,
        _StartRegister: u32,
        _pConstantData: u32,
        _Vector4fCount: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetPixelShaderConstantF");
        E_NOTIMPL
    }

    /// HRESULT (UINT reg_idx; const int *data; UINT count)
    #[win32_derive::dllexport]
    pub fn SetPixelShaderConstantI(
        _ctx: &mut Context,
        _this: u32,
        _reg_idx: u32,
        _data: u32,
        _count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetPixelShaderConstantI");
        S_OK
    }

    /// HRESULT (UINT StartRegister; int* pConstantData; UINT Vector4iCount)
    #[win32_derive::dllexport]
    pub fn GetPixelShaderConstantI(
        _ctx: &mut Context,
        _this: u32,
        _StartRegister: u32,
        _pConstantData: u32,
        _Vector4iCount: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetPixelShaderConstantI");
        E_NOTIMPL
    }

    /// HRESULT (UINT reg_idx; const BOOL *data; UINT count)
    #[win32_derive::dllexport]
    pub fn SetPixelShaderConstantB(
        _ctx: &mut Context,
        _this: u32,
        _reg_idx: u32,
        _data: u32,
        _count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetPixelShaderConstantB");
        S_OK
    }

    /// HRESULT (UINT StartRegister; BOOL* pConstantData; UINT BoolCount)
    #[win32_derive::dllexport]
    pub fn GetPixelShaderConstantB(
        _ctx: &mut Context,
        _this: u32,
        _StartRegister: u32,
        _pConstantData: u32,
        _BoolCount: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetPixelShaderConstantB");
        E_NOTIMPL
    }

    /// HRESULT (UINT handle; const float *segment_count; const D3DRECTPATCH_INFO *patch_info)
    #[win32_derive::dllexport]
    pub fn DrawRectPatch(
        _ctx: &mut Context,
        _this: u32,
        _handle: u32,
        _segment_count: u32,
        _patch_info: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawRectPatch");
        S_OK
    }

    /// HRESULT (UINT handle; const float *segment_count; const D3DTRIPATCH_INFO *patch_info)
    #[win32_derive::dllexport]
    pub fn DrawTriPatch(
        _ctx: &mut Context,
        _this: u32,
        _handle: u32,
        _segment_count: u32,
        _patch_info: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawTriPatch");
        S_OK
    }

    /// HRESULT (UINT Handle)
    #[win32_derive::dllexport]
    pub fn DeletePatch(_ctx: &mut Context, _this: u32, _Handle: u32) -> u32 {
        note("IDirect3DDevice9::DeletePatch");
        S_OK
    }

    /// HRESULT (D3DQUERYTYPE Type; IDirect3DQuery9** ppQuery)
    #[win32_derive::dllexport]
    pub fn CreateQuery(ctx: &mut Context, _this: u32, Type: u32, ppQuery: u32) -> u32 {
        note("IDirect3DDevice9::CreateQuery");
        // Every query type exists; a null ppQuery only asks that.
        if ppQuery != 0 {
            let q = create(
                ctx,
                Kind::Query,
                Object {
                    format: Type,
                    ..Default::default()
                },
            );
            ctx.memory.write::<u32>(ppQuery, q);
        }
        S_OK
    }
}

/// IDirect3DSwapChain9: 10 methods.
pub mod IDirect3DSwapChain9 {
    use super::*;

    com_methods!(
        "IDirect3DSwapChain9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Present",
            "GetFrontBufferData",
            "GetBackBuffer",
            "GetRasterStatus",
            "GetDisplayMode",
            "GetDevice",
            "GetPresentParameters",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void **ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DSwapChain9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSwapChain9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSwapChain9::Release");
        release(ctx, this)
    }

    /// HRESULT (const RECT *src_rect; const RECT *dst_rect; HWND dst_window_override; const RGNDATA *dirty_region; DWORD flags)
    #[win32_derive::dllexport]
    pub fn Present(
        ctx: &mut Context,
        _this: u32,
        _src_rect: u32,
        _dst_rect: u32,
        _dst_window_override: u32,
        _dirty_region: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DSwapChain9::Present");
        let device = lock().device;
        IDirect3DDevice9::Present(ctx, device, 0, 0, 0, 0)
    }

    /// HRESULT (struct IDirect3DSurface9 *pDestSurface)
    #[win32_derive::dllexport]
    pub fn GetFrontBufferData(_ctx: &mut Context, _this: u32, _pDestSurface: u32) -> u32 {
        note("IDirect3DSwapChain9::GetFrontBufferData");
        E_NOTIMPL
    }

    /// HRESULT (UINT iBackBuffer; D3DBACKBUFFER_TYPE Type; struct IDirect3DSurface9 **ppBackBuffer)
    #[win32_derive::dllexport]
    pub fn GetBackBuffer(
        ctx: &mut Context,
        this: u32,
        _iBackBuffer: u32,
        _Type: u32,
        ppBackBuffer: u32,
    ) -> u32 {
        note("IDirect3DSwapChain9::GetBackBuffer");
        // An additional swap chain's own back buffer, else the device's.
        let state = lock();
        let own = state
            .objects
            .get(&this)
            .and_then(|o| o.children.first().copied());
        let bb = own.unwrap_or(state.backbuffer);
        drop(state);
        out_ref(ctx, ppBackBuffer, bb)
    }

    /// HRESULT (D3DRASTER_STATUS *pRasterStatus)
    #[win32_derive::dllexport]
    pub fn GetRasterStatus(ctx: &mut Context, _this: u32, pRasterStatus: u32) -> u32 {
        note("IDirect3DSwapChain9::GetRasterStatus");
        ctx.memory.write::<[u32; 2]>(pRasterStatus, [1, 0]);
        S_OK
    }

    /// HRESULT (D3DDISPLAYMODE *pMode)
    #[win32_derive::dllexport]
    pub fn GetDisplayMode(ctx: &mut Context, _this: u32, pMode: u32) -> u32 {
        note("IDirect3DSwapChain9::GetDisplayMode");
        let device = lock().device;
        IDirect3DDevice9::GetDisplayMode(ctx, device, 0, pMode)
    }

    /// HRESULT (struct IDirect3DDevice9 **ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DSwapChain9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (D3DPRESENT_PARAMETERS *pPresentationParameters)
    #[win32_derive::dllexport]
    pub fn GetPresentParameters(ctx: &mut Context, this: u32, pPresentationParameters: u32) -> u32 {
        note("IDirect3DSwapChain9::GetPresentParameters");
        let state = lock();
        let mut pp = state.present_params;
        if let Some(o) = state.objects.get(&this).filter(|o| o.blob.len() == 56) {
            for (i, v) in pp.iter_mut().enumerate() {
                *v = u32::from_le_bytes(o.blob[4 * i..4 * i + 4].try_into().unwrap());
            }
        }
        drop(state);
        ctx.memory.write(pPresentationParameters, pp);
        S_OK
    }
}

/// IDirect3DSurface9: 17 methods.
pub mod IDirect3DSurface9 {
    use super::*;

    com_methods!(
        "IDirect3DSurface9",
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
            "GetContainer",
            "GetDesc",
            "LockRect",
            "UnlockRect",
            "GetDC",
            "ReleaseDC",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DSurface9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSurface9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSurface9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DSurface9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guid: u32,
        _data: u32,
        _data_size: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DSurface9::SetPrivateData");
        S_OK
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _refguid: u32,
        _pData: u32,
        _pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DSurface9::GetPrivateData");
        E_NOTIMPL
    }

    /// HRESULT (REFGUID refguid)
    #[win32_derive::dllexport]
    pub fn FreePrivateData(_ctx: &mut Context, _this: u32, _refguid: u32) -> u32 {
        note("IDirect3DSurface9::FreePrivateData");
        E_NOTIMPL
    }

    /// DWORD (DWORD PriorityNew)
    #[win32_derive::dllexport]
    pub fn SetPriority(_ctx: &mut Context, _this: u32, _PriorityNew: u32) -> u32 {
        note("IDirect3DSurface9::SetPriority");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetPriority(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DSurface9::GetPriority");
        0
    }

    /// void ()
    #[win32_derive::dllexport]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DSurface9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    #[win32_derive::dllexport]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSurface9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// HRESULT (REFIID riid; void** ppContainer)
    #[win32_derive::dllexport]
    pub fn GetContainer(ctx: &mut Context, this: u32, riid: u32, ppContainer: u32) -> u32 {
        note("IDirect3DSurface9::GetContainer");
        // The texture of a level, else the device (a plain surface's container).
        let parent = lock().objects.get(&this).map_or(0, |o| o.parent);
        if parent != 0 {
            return query_interface(ctx, parent, riid, ppContainer);
        }
        let device = lock().device;
        query_interface(ctx, device, riid, ppContainer)
    }

    /// HRESULT (D3DSURFACE_DESC* pDesc)
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DSurface9::GetDesc");
        surface_desc(ctx, this, pDesc)
    }

    /// HRESULT (D3DLOCKED_RECT *locked_rect; const RECT *rect; DWORD flags)
    #[win32_derive::dllexport]
    pub fn LockRect(ctx: &mut Context, this: u32, locked_rect: u32, rect: u32, _flags: u32) -> u32 {
        note("IDirect3DSurface9::LockRect");
        lock_rect(ctx, this, locked_rect, rect)
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn UnlockRect(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DSurface9::UnlockRect");
        S_OK
    }

    /// HRESULT (HDC* phdc)
    #[win32_derive::dllexport]
    pub fn GetDC(_ctx: &mut Context, _this: u32, _phdc: u32) -> u32 {
        note("IDirect3DSurface9::GetDC");
        E_NOTIMPL
    }

    /// HRESULT (HDC hdc)
    #[win32_derive::dllexport]
    pub fn ReleaseDC(_ctx: &mut Context, _this: u32, _hdc: u32) -> u32 {
        note("IDirect3DSurface9::ReleaseDC");
        E_NOTIMPL
    }
}

/// IDirect3DVolume9: 11 methods.
pub mod IDirect3DVolume9 {
    use super::*;

    com_methods!(
        "IDirect3DVolume9",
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
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVolume9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolume9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolume9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVolume9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guid: u32,
        _data: u32,
        _data_size: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DVolume9::SetPrivateData");
        S_OK
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _refguid: u32,
        _pData: u32,
        _pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DVolume9::GetPrivateData");
        E_NOTIMPL
    }

    /// HRESULT (REFGUID refguid)
    #[win32_derive::dllexport]
    pub fn FreePrivateData(_ctx: &mut Context, _this: u32, _refguid: u32) -> u32 {
        note("IDirect3DVolume9::FreePrivateData");
        E_NOTIMPL
    }

    /// HRESULT (REFIID riid; void** ppContainer)
    #[win32_derive::dllexport]
    pub fn GetContainer(ctx: &mut Context, this: u32, riid: u32, ppContainer: u32) -> u32 {
        note("IDirect3DVolume9::GetContainer");
        // The texture of a level, else the device (a plain surface's container).
        let parent = lock().objects.get(&this).map_or(0, |o| o.parent);
        if parent != 0 {
            return query_interface(ctx, parent, riid, ppContainer);
        }
        let device = lock().device;
        query_interface(ctx, device, riid, ppContainer)
    }

    /// HRESULT (D3DVOLUME_DESC* pDesc)
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DVolume9::GetDesc");
        surface_desc(ctx, this, pDesc)
    }

    /// HRESULT (D3DLOCKED_BOX *locked_box; const D3DBOX *box; DWORD flags)
    #[win32_derive::dllexport]
    pub fn LockBox(ctx: &mut Context, this: u32, locked_box: u32, box_: u32, _flags: u32) -> u32 {
        note("IDirect3DVolume9::LockBox");
        lock_box(ctx, this, locked_box, box_)
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn UnlockBox(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVolume9::UnlockBox");
        S_OK
    }
}

/// IDirect3DVertexBuffer9: 14 methods.
pub mod IDirect3DVertexBuffer9 {
    use super::*;

    com_methods!(
        "IDirect3DVertexBuffer9",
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
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVertexBuffer9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVertexBuffer9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guid: u32,
        _data: u32,
        _data_size: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DVertexBuffer9::SetPrivateData");
        S_OK
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _refguid: u32,
        _pData: u32,
        _pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DVertexBuffer9::GetPrivateData");
        E_NOTIMPL
    }

    /// HRESULT (REFGUID refguid)
    #[win32_derive::dllexport]
    pub fn FreePrivateData(_ctx: &mut Context, _this: u32, _refguid: u32) -> u32 {
        note("IDirect3DVertexBuffer9::FreePrivateData");
        E_NOTIMPL
    }

    /// DWORD (DWORD PriorityNew)
    #[win32_derive::dllexport]
    pub fn SetPriority(_ctx: &mut Context, _this: u32, _PriorityNew: u32) -> u32 {
        note("IDirect3DVertexBuffer9::SetPriority");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetPriority(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::GetPriority");
        0
    }

    /// void ()
    #[win32_derive::dllexport]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    #[win32_derive::dllexport]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// HRESULT (UINT OffsetToLock; UINT SizeToLock; void** ppbData; DWORD Flags)
    #[win32_derive::dllexport]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        OffsetToLock: u32,
        _SizeToLock: u32,
        ppbData: u32,
        _Flags: u32,
    ) -> u32 {
        note("IDirect3DVertexBuffer9::Lock");
        match object_data(ctx, this) {
            Some((data, _)) => {
                ctx.memory.write::<u32>(ppbData, data + OffsetToLock);
                S_OK
            }
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn Unlock(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::Unlock");
        S_OK
    }

    /// HRESULT (D3DVERTEXBUFFER_DESC* pDesc)
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DVertexBuffer9::GetDesc");
        // D3DVERTEXBUFFER_DESC { Format (D3DFMT_VERTEXDATA), Type, Usage, Pool, Size, FVF }
        let Some(o) = lock().objects.get(&this).cloned() else {
            return D3DERR_INVALIDCALL;
        };
        ctx.memory.write::<[u32; 6]>(
            pDesc,
            [
                100,
                D3DRTYPE_VERTEXBUFFER,
                o.usage,
                o.pool,
                o.size,
                o.format,
            ],
        );
        S_OK
    }
}

/// IDirect3DIndexBuffer9: 14 methods.
pub mod IDirect3DIndexBuffer9 {
    use super::*;

    com_methods!(
        "IDirect3DIndexBuffer9",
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
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DIndexBuffer9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DIndexBuffer9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guid: u32,
        _data: u32,
        _data_size: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DIndexBuffer9::SetPrivateData");
        S_OK
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _refguid: u32,
        _pData: u32,
        _pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DIndexBuffer9::GetPrivateData");
        E_NOTIMPL
    }

    /// HRESULT (REFGUID refguid)
    #[win32_derive::dllexport]
    pub fn FreePrivateData(_ctx: &mut Context, _this: u32, _refguid: u32) -> u32 {
        note("IDirect3DIndexBuffer9::FreePrivateData");
        E_NOTIMPL
    }

    /// DWORD (DWORD PriorityNew)
    #[win32_derive::dllexport]
    pub fn SetPriority(_ctx: &mut Context, _this: u32, _PriorityNew: u32) -> u32 {
        note("IDirect3DIndexBuffer9::SetPriority");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetPriority(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::GetPriority");
        0
    }

    /// void ()
    #[win32_derive::dllexport]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    #[win32_derive::dllexport]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// HRESULT (UINT OffsetToLock; UINT SizeToLock; void** ppbData; DWORD Flags)
    #[win32_derive::dllexport]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        OffsetToLock: u32,
        _SizeToLock: u32,
        ppbData: u32,
        _Flags: u32,
    ) -> u32 {
        note("IDirect3DIndexBuffer9::Lock");
        match object_data(ctx, this) {
            Some((data, _)) => {
                ctx.memory.write::<u32>(ppbData, data + OffsetToLock);
                S_OK
            }
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn Unlock(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::Unlock");
        S_OK
    }

    /// HRESULT (D3DINDEXBUFFER_DESC* pDesc)
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DIndexBuffer9::GetDesc");
        // D3DINDEXBUFFER_DESC { Format, Type, Usage, Pool, Size }
        let Some(o) = lock().objects.get(&this).cloned() else {
            return D3DERR_INVALIDCALL;
        };
        ctx.memory.write::<[u32; 5]>(
            pDesc,
            [o.format, D3DRTYPE_INDEXBUFFER, o.usage, o.pool, o.size],
        );
        S_OK
    }
}

/// IDirect3DTexture9: 22 methods.
pub mod IDirect3DTexture9 {
    use super::*;

    com_methods!(
        "IDirect3DTexture9",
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
            "SetAutoGenFilterType",
            "GetAutoGenFilterType",
            "GenerateMipSubLevels",
            "GetLevelDesc",
            "GetSurfaceLevel",
            "LockRect",
            "UnlockRect",
            "AddDirtyRect",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DTexture9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DTexture9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guid: u32,
        _data: u32,
        _data_size: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DTexture9::SetPrivateData");
        S_OK
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _refguid: u32,
        _pData: u32,
        _pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DTexture9::GetPrivateData");
        E_NOTIMPL
    }

    /// HRESULT (REFGUID refguid)
    #[win32_derive::dllexport]
    pub fn FreePrivateData(_ctx: &mut Context, _this: u32, _refguid: u32) -> u32 {
        note("IDirect3DTexture9::FreePrivateData");
        E_NOTIMPL
    }

    /// DWORD (DWORD PriorityNew)
    #[win32_derive::dllexport]
    pub fn SetPriority(_ctx: &mut Context, _this: u32, _PriorityNew: u32) -> u32 {
        note("IDirect3DTexture9::SetPriority");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetPriority(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DTexture9::GetPriority");
        0
    }

    /// void ()
    #[win32_derive::dllexport]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DTexture9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    #[win32_derive::dllexport]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// DWORD (DWORD LODNew)
    #[win32_derive::dllexport]
    pub fn SetLOD(_ctx: &mut Context, _this: u32, _LODNew: u32) -> u32 {
        note("IDirect3DTexture9::SetLOD");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetLOD(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DTexture9::GetLOD");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetLevelCount(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::GetLevelCount");
        level_count(this)
    }

    /// HRESULT (D3DTEXTUREFILTERTYPE FilterType)
    #[win32_derive::dllexport]
    pub fn SetAutoGenFilterType(_ctx: &mut Context, _this: u32, _FilterType: u32) -> u32 {
        note("IDirect3DTexture9::SetAutoGenFilterType");
        S_OK
    }

    /// D3DTEXTUREFILTERTYPE ()
    #[win32_derive::dllexport]
    pub fn GetAutoGenFilterType(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DTexture9::GetAutoGenFilterType");
        2 // D3DTEXF_LINEAR
    }

    /// void ()
    #[win32_derive::dllexport]
    pub fn GenerateMipSubLevels(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DTexture9::GenerateMipSubLevels");
        0
    }

    /// HRESULT (UINT Level; D3DSURFACE_DESC* pDesc)
    #[win32_derive::dllexport]
    pub fn GetLevelDesc(ctx: &mut Context, this: u32, Level: u32, pDesc: u32) -> u32 {
        note("IDirect3DTexture9::GetLevelDesc");
        match level(this, 0, Level) {
            Some(surface) => surface_desc(ctx, surface, pDesc),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT Level; IDirect3DSurface9** ppSurfaceLevel)
    #[win32_derive::dllexport]
    pub fn GetSurfaceLevel(ctx: &mut Context, this: u32, Level: u32, ppSurfaceLevel: u32) -> u32 {
        note("IDirect3DTexture9::GetSurfaceLevel");
        match level(this, 0, Level) {
            Some(surface) => out_ref(ctx, ppSurfaceLevel, surface),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT level; D3DLOCKED_RECT *locked_rect; const RECT *rect; DWORD flags)
    #[win32_derive::dllexport]
    pub fn LockRect(
        ctx: &mut Context,
        this: u32,
        level: u32,
        locked_rect: u32,
        rect: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DTexture9::LockRect");
        match super::level(this, 0, level) {
            Some(surface) => lock_rect(ctx, surface, locked_rect, rect),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT Level)
    #[win32_derive::dllexport]
    pub fn UnlockRect(_ctx: &mut Context, _this: u32, _Level: u32) -> u32 {
        note("IDirect3DTexture9::UnlockRect");
        S_OK
    }

    /// HRESULT (const RECT *dirty_rect)
    #[win32_derive::dllexport]
    pub fn AddDirtyRect(_ctx: &mut Context, _this: u32, _dirty_rect: u32) -> u32 {
        note("IDirect3DTexture9::AddDirtyRect");
        S_OK
    }
}

/// IDirect3DCubeTexture9: 22 methods.
pub mod IDirect3DCubeTexture9 {
    use super::*;

    com_methods!(
        "IDirect3DCubeTexture9",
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
            "SetAutoGenFilterType",
            "GetAutoGenFilterType",
            "GenerateMipSubLevels",
            "GetLevelDesc",
            "GetCubeMapSurface",
            "LockRect",
            "UnlockRect",
            "AddDirtyRect",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DCubeTexture9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guid: u32,
        _data: u32,
        _data_size: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture9::SetPrivateData");
        S_OK
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _refguid: u32,
        _pData: u32,
        _pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture9::GetPrivateData");
        E_NOTIMPL
    }

    /// HRESULT (REFGUID refguid)
    #[win32_derive::dllexport]
    pub fn FreePrivateData(_ctx: &mut Context, _this: u32, _refguid: u32) -> u32 {
        note("IDirect3DCubeTexture9::FreePrivateData");
        E_NOTIMPL
    }

    /// DWORD (DWORD PriorityNew)
    #[win32_derive::dllexport]
    pub fn SetPriority(_ctx: &mut Context, _this: u32, _PriorityNew: u32) -> u32 {
        note("IDirect3DCubeTexture9::SetPriority");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetPriority(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetPriority");
        0
    }

    /// void ()
    #[win32_derive::dllexport]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DCubeTexture9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    #[win32_derive::dllexport]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// DWORD (DWORD LODNew)
    #[win32_derive::dllexport]
    pub fn SetLOD(_ctx: &mut Context, _this: u32, _LODNew: u32) -> u32 {
        note("IDirect3DCubeTexture9::SetLOD");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetLOD(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetLOD");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetLevelCount(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetLevelCount");
        level_count(this)
    }

    /// HRESULT (D3DTEXTUREFILTERTYPE FilterType)
    #[win32_derive::dllexport]
    pub fn SetAutoGenFilterType(_ctx: &mut Context, _this: u32, _FilterType: u32) -> u32 {
        note("IDirect3DCubeTexture9::SetAutoGenFilterType");
        S_OK
    }

    /// D3DTEXTUREFILTERTYPE ()
    #[win32_derive::dllexport]
    pub fn GetAutoGenFilterType(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetAutoGenFilterType");
        2 // D3DTEXF_LINEAR
    }

    /// void ()
    #[win32_derive::dllexport]
    pub fn GenerateMipSubLevels(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GenerateMipSubLevels");
        0
    }

    /// HRESULT (UINT Level; D3DSURFACE_DESC* pDesc)
    #[win32_derive::dllexport]
    pub fn GetLevelDesc(ctx: &mut Context, this: u32, Level: u32, pDesc: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetLevelDesc");
        match level(this, 0, Level) {
            Some(surface) => surface_desc(ctx, surface, pDesc),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (D3DCUBEMAP_FACES FaceType; UINT Level; IDirect3DSurface9** ppCubeMapSurface)
    #[win32_derive::dllexport]
    pub fn GetCubeMapSurface(
        ctx: &mut Context,
        this: u32,
        FaceType: u32,
        Level: u32,
        ppCubeMapSurface: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture9::GetCubeMapSurface");
        match level(this, FaceType, Level) {
            Some(surface) => out_ref(ctx, ppCubeMapSurface, surface),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (D3DCUBEMAP_FACES face; UINT level; D3DLOCKED_RECT *locked_rect; const RECT *rect; DWORD flags)
    #[win32_derive::dllexport]
    pub fn LockRect(
        ctx: &mut Context,
        this: u32,
        face: u32,
        level: u32,
        locked_rect: u32,
        rect: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture9::LockRect");
        match super::level(this, face, level) {
            Some(surface) => lock_rect(ctx, surface, locked_rect, rect),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (D3DCUBEMAP_FACES FaceType; UINT Level)
    #[win32_derive::dllexport]
    pub fn UnlockRect(_ctx: &mut Context, _this: u32, _FaceType: u32, _Level: u32) -> u32 {
        note("IDirect3DCubeTexture9::UnlockRect");
        S_OK
    }

    /// HRESULT (D3DCUBEMAP_FACES face; const RECT *dirty_rect)
    #[win32_derive::dllexport]
    pub fn AddDirtyRect(_ctx: &mut Context, _this: u32, _face: u32, _dirty_rect: u32) -> u32 {
        note("IDirect3DCubeTexture9::AddDirtyRect");
        S_OK
    }
}

/// IDirect3DVolumeTexture9: 22 methods.
pub mod IDirect3DVolumeTexture9 {
    use super::*;

    com_methods!(
        "IDirect3DVolumeTexture9",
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
            "SetAutoGenFilterType",
            "GetAutoGenFilterType",
            "GenerateMipSubLevels",
            "GetLevelDesc",
            "GetVolumeLevel",
            "LockBox",
            "UnlockBox",
            "AddDirtyBox",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVolumeTexture9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guid: u32,
        _data: u32,
        _data_size: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DVolumeTexture9::SetPrivateData");
        S_OK
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _refguid: u32,
        _pData: u32,
        _pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DVolumeTexture9::GetPrivateData");
        E_NOTIMPL
    }

    /// HRESULT (REFGUID refguid)
    #[win32_derive::dllexport]
    pub fn FreePrivateData(_ctx: &mut Context, _this: u32, _refguid: u32) -> u32 {
        note("IDirect3DVolumeTexture9::FreePrivateData");
        E_NOTIMPL
    }

    /// DWORD (DWORD PriorityNew)
    #[win32_derive::dllexport]
    pub fn SetPriority(_ctx: &mut Context, _this: u32, _PriorityNew: u32) -> u32 {
        note("IDirect3DVolumeTexture9::SetPriority");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetPriority(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetPriority");
        0
    }

    /// void ()
    #[win32_derive::dllexport]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    #[win32_derive::dllexport]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// DWORD (DWORD LODNew)
    #[win32_derive::dllexport]
    pub fn SetLOD(_ctx: &mut Context, _this: u32, _LODNew: u32) -> u32 {
        note("IDirect3DVolumeTexture9::SetLOD");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetLOD(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetLOD");
        0
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetLevelCount(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetLevelCount");
        level_count(this)
    }

    /// HRESULT (D3DTEXTUREFILTERTYPE FilterType)
    #[win32_derive::dllexport]
    pub fn SetAutoGenFilterType(_ctx: &mut Context, _this: u32, _FilterType: u32) -> u32 {
        note("IDirect3DVolumeTexture9::SetAutoGenFilterType");
        S_OK
    }

    /// D3DTEXTUREFILTERTYPE ()
    #[win32_derive::dllexport]
    pub fn GetAutoGenFilterType(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetAutoGenFilterType");
        2 // D3DTEXF_LINEAR
    }

    /// void ()
    #[win32_derive::dllexport]
    pub fn GenerateMipSubLevels(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GenerateMipSubLevels");
        0
    }

    /// HRESULT (UINT Level; D3DVOLUME_DESC *pDesc)
    #[win32_derive::dllexport]
    pub fn GetLevelDesc(ctx: &mut Context, this: u32, Level: u32, pDesc: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetLevelDesc");
        match level(this, 0, Level) {
            Some(surface) => surface_desc(ctx, surface, pDesc),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT Level; IDirect3DVolume9** ppVolumeLevel)
    #[win32_derive::dllexport]
    pub fn GetVolumeLevel(ctx: &mut Context, this: u32, Level: u32, ppVolumeLevel: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetVolumeLevel");
        match level(this, 0, Level) {
            Some(volume) => out_ref(ctx, ppVolumeLevel, volume),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT level; D3DLOCKED_BOX *locked_box; const D3DBOX *box; DWORD flags)
    #[win32_derive::dllexport]
    pub fn LockBox(
        ctx: &mut Context,
        this: u32,
        level: u32,
        locked_box: u32,
        box_: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DVolumeTexture9::LockBox");
        match super::level(this, 0, level) {
            Some(volume) => lock_box(ctx, volume, locked_box, box_),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT Level)
    #[win32_derive::dllexport]
    pub fn UnlockBox(_ctx: &mut Context, _this: u32, _Level: u32) -> u32 {
        note("IDirect3DVolumeTexture9::UnlockBox");
        S_OK
    }

    /// HRESULT (const D3DBOX *dirty_box)
    #[win32_derive::dllexport]
    pub fn AddDirtyBox(_ctx: &mut Context, _this: u32, _dirty_box: u32) -> u32 {
        note("IDirect3DVolumeTexture9::AddDirtyBox");
        S_OK
    }
}

/// IDirect3DVertexDeclaration9: 5 methods.
pub mod IDirect3DVertexDeclaration9 {
    use super::*;

    com_methods!(
        "IDirect3DVertexDeclaration9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "GetDeclaration",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVertexDeclaration9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexDeclaration9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexDeclaration9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVertexDeclaration9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (D3DVERTEXELEMENT9*; UINT* pNumElements)
    #[win32_derive::dllexport]
    pub fn GetDeclaration(ctx: &mut Context, this: u32, a0: u32, pNumElements: u32) -> u32 {
        note("IDirect3DVertexDeclaration9::GetDeclaration");
        let blob = lock()
            .objects
            .get(&this)
            .map(|o| o.blob.clone())
            .unwrap_or_default();
        out_blob(ctx, &blob, a0, pNumElements, 8)
    }
}

/// IDirect3DVertexShader9: 5 methods.
pub mod IDirect3DVertexShader9 {
    use super::*;

    com_methods!(
        "IDirect3DVertexShader9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "GetFunction",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVertexShader9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexShader9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexShader9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVertexShader9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (void*; UINT* pSizeOfData)
    #[win32_derive::dllexport]
    pub fn GetFunction(ctx: &mut Context, this: u32, a0: u32, pSizeOfData: u32) -> u32 {
        note("IDirect3DVertexShader9::GetFunction");
        let blob = lock()
            .objects
            .get(&this)
            .map(|o| o.blob.clone())
            .unwrap_or_default();
        out_blob(ctx, &blob, a0, pSizeOfData, 1)
    }
}

/// IDirect3DPixelShader9: 5 methods.
pub mod IDirect3DPixelShader9 {
    use super::*;

    com_methods!(
        "IDirect3DPixelShader9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "GetFunction",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DPixelShader9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DPixelShader9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DPixelShader9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DPixelShader9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT (void*; UINT* pSizeOfData)
    #[win32_derive::dllexport]
    pub fn GetFunction(ctx: &mut Context, this: u32, a0: u32, pSizeOfData: u32) -> u32 {
        note("IDirect3DPixelShader9::GetFunction");
        let blob = lock()
            .objects
            .get(&this)
            .map(|o| o.blob.clone())
            .unwrap_or_default();
        out_blob(ctx, &blob, a0, pSizeOfData, 1)
    }
}

/// IDirect3DStateBlock9: 6 methods.
pub mod IDirect3DStateBlock9 {
    use super::*;

    com_methods!(
        "IDirect3DStateBlock9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "Capture",
            "Apply",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DStateBlock9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DStateBlock9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DStateBlock9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DStateBlock9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn Capture(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DStateBlock9::Capture");
        S_OK
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn Apply(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DStateBlock9::Apply");
        S_OK
    }
}

/// IDirect3DQuery9: 8 methods.
pub mod IDirect3DQuery9 {
    use super::*;

    com_methods!(
        "IDirect3DQuery9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "GetType",
            "GetDataSize",
            "Issue",
            "GetData",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DQuery9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DQuery9::AddRef");
        addref(this)
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DQuery9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DQuery9::GetDevice");
        let device = lock().device;
        out_ref(ctx, ppDevice, device)
    }

    /// D3DQUERYTYPE ()
    #[win32_derive::dllexport]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DQuery9::GetType");
        lock().objects.get(&this).map_or(0, |o| o.format)
    }

    /// DWORD ()
    #[win32_derive::dllexport]
    pub fn GetDataSize(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DQuery9::GetDataSize");
        // D3DQUERYTYPE_TIMESTAMP(FREQ) are 8 bytes, VCACHE 24; the rest (EVENT, OCCLUSION) 4.
        match lock().objects.get(&this).map_or(0, |o| o.format) {
            10 | 12 => 8,
            4 => 24,
            _ => 4,
        }
    }

    /// HRESULT (DWORD dwIssueFlags)
    #[win32_derive::dllexport]
    pub fn Issue(_ctx: &mut Context, _this: u32, _dwIssueFlags: u32) -> u32 {
        note("IDirect3DQuery9::Issue");
        S_OK
    }

    /// HRESULT (void* pData; DWORD dwSize; DWORD dwGetDataFlags)
    #[win32_derive::dllexport]
    pub fn GetData(
        ctx: &mut Context,
        this: u32,
        pData: u32,
        dwSize: u32,
        _dwGetDataFlags: u32,
    ) -> u32 {
        note("IDirect3DQuery9::GetData");
        // Every query is done at once: an event has happened (TRUE), an occlusion query saw a
        // full screen of pixels, a timestamp is the frame count.
        if pData != 0 && dwSize != 0 {
            ctx.memory[pData..][..dwSize as usize].fill(0);
            let value = match lock().objects.get(&this).map_or(0, |o| o.format) {
                9 => 1280 * 720,
                _ => 1,
            };
            ctx.memory.write::<u32>(pData, value);
        }
        S_OK
    }
}
