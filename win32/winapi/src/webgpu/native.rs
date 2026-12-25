//! The command stream (rec.rs) run natively: what web/webgpu.ts does on the page, done here on
//! desktop OpenGL 4.5 (core profile, EGL without a display, as opengl32/egl.rs), so the WebGPU
//! front ends run in native builds too. Shaders are the front ends' WGSL, turned into GLSL 4.50
//! by naga.
//!
//! Conventions are made WebGPU's rather than translated: glClipControl(UPPER_LEFT, ZERO_TO_ONE)
//! gives z in [0, w] and row 0 at the top of every target, so viewports, scissors, fragment
//! positions, copies and read-backs take WebGPU's numbers as they are.
//!
//! What WebGPU orders differently: queue writes (WriteBuffer, WriteTexture) take effect before the
//! commands encoded since the last submit run, so encoded commands wait in `pending` and run at
//! the next submit (Submit, Present, ReadTexture). A texture write to a texture those commands use
//! runs them first, as the page submits first; a Discard of a buffer they use gives the handle a
//! fresh buffer, the old one kept for them. Objects destroyed go after the pending commands ran.
//!
//! Native runs only (a frame is read back at Present and shown through user32, like opengl32's).
// provenance-file: clean (read function by function against Wine and Mesa, 2026-12-08; make_view is wine-informed)

use super::rec::MAGIC;
use glow::HasContext;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

// ---- A small JSON reader for Create's descriptors (numbers, strings, arrays, objects, null).

#[derive(Debug, Clone)]
enum J {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    fn parse(s: &str) -> Option<J> {
        let b = s.as_bytes();
        let mut i = 0;
        let v = Self::value(b, &mut i)?;
        Some(v)
    }

    fn ws(b: &[u8], i: &mut usize) {
        while *i < b.len() && b[*i].is_ascii_whitespace() {
            *i += 1;
        }
    }

    fn value(b: &[u8], i: &mut usize) -> Option<J> {
        Self::ws(b, i);
        match *b.get(*i)? {
            b'{' => {
                *i += 1;
                let mut o = Vec::new();
                loop {
                    Self::ws(b, i);
                    if *b.get(*i)? == b'}' {
                        *i += 1;
                        return Some(J::Obj(o));
                    }
                    let J::Str(k) = Self::value(b, i)? else {
                        return None;
                    };
                    Self::ws(b, i);
                    if *b.get(*i)? != b':' {
                        return None;
                    }
                    *i += 1;
                    let v = Self::value(b, i)?;
                    o.push((k, v));
                    Self::ws(b, i);
                    if *b.get(*i)? == b',' {
                        *i += 1;
                    }
                }
            }
            b'[' => {
                *i += 1;
                let mut a = Vec::new();
                loop {
                    Self::ws(b, i);
                    if *b.get(*i)? == b']' {
                        *i += 1;
                        return Some(J::Arr(a));
                    }
                    a.push(Self::value(b, i)?);
                    Self::ws(b, i);
                    if *b.get(*i)? == b',' {
                        *i += 1;
                    }
                }
            }
            b'"' => {
                *i += 1;
                let mut s = Vec::new();
                loop {
                    let c = *b.get(*i)?;
                    *i += 1;
                    match c {
                        b'"' => break,
                        b'\\' => {
                            let e = *b.get(*i)?;
                            *i += 1;
                            match e {
                                b'n' => s.push(b'\n'),
                                b't' => s.push(b'\t'),
                                b'r' => s.push(b'\r'),
                                b'u' => {
                                    let h = std::str::from_utf8(b.get(*i..*i + 4)?).ok()?;
                                    *i += 4;
                                    let c = char::from_u32(u32::from_str_radix(h, 16).ok()?)?;
                                    let mut buf = [0; 4];
                                    s.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                                }
                                c => s.push(c),
                            }
                        }
                        c => s.push(c),
                    }
                }
                Some(J::Str(String::from_utf8(s).ok()?))
            }
            b'n' => {
                *i += 4;
                Some(J::Null)
            }
            b't' => {
                *i += 4;
                Some(J::Bool(true))
            }
            b'f' => {
                *i += 5;
                Some(J::Bool(false))
            }
            _ => {
                let start = *i;
                while *i < b.len()
                    && matches!(b[*i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    *i += 1;
                }
                std::str::from_utf8(&b[start..*i])
                    .ok()?
                    .parse()
                    .ok()
                    .map(J::Num)
            }
        }
    }

    fn get(&self, k: &str) -> &J {
        static NULL: J = J::Null;
        match self {
            J::Obj(o) => o.iter().find(|e| e.0 == k).map_or(&NULL, |e| &e.1),
            _ => &NULL,
        }
    }

    fn at(&self, k: usize) -> &J {
        static NULL: J = J::Null;
        match self {
            J::Arr(a) => a.get(k).unwrap_or(&NULL),
            _ => &NULL,
        }
    }

    fn arr(&self) -> &[J] {
        match self {
            J::Arr(a) => a,
            _ => &[],
        }
    }

    fn u(&self) -> u32 {
        match self {
            J::Num(n) => *n as u32,
            J::Bool(b) => *b as u32,
            _ => 0,
        }
    }

    fn f(&self) -> f32 {
        match self {
            J::Num(n) => *n as f32,
            _ => 0.0,
        }
    }

    fn s(&self) -> &str {
        match self {
            J::Str(s) => s,
            _ => "",
        }
    }

    fn is_null(&self) -> bool {
        matches!(self, J::Null)
    }
}

// ---- Objects.

/// A texture format: GL internal format, upload format and type, bytes per texel (or per 4x4
/// block when compressed).
#[derive(Clone, Copy, Debug)]
struct Fmt {
    internal: u32,
    format: u32,
    ty: u32,
    bytes: u32,
    compressed: bool,
    depth: bool,
    stencil: bool,
}

fn fmt(name: &str) -> Option<Fmt> {
    let c = |internal, format, ty, bytes| Fmt {
        internal,
        format,
        ty,
        bytes,
        compressed: false,
        depth: false,
        stencil: false,
    };
    let bc = |internal, bytes| Fmt {
        internal,
        format: 0,
        ty: 0,
        bytes,
        compressed: true,
        depth: false,
        stencil: false,
    };
    let d = |internal, format, ty, bytes, stencil| Fmt {
        internal,
        format,
        ty,
        bytes,
        compressed: false,
        depth: true,
        stencil,
    };
    Some(match name {
        "rgba8unorm" => c(glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE, 4),
        "rgba8unorm-srgb" => c(glow::SRGB8_ALPHA8, glow::RGBA, glow::UNSIGNED_BYTE, 4),
        "bgra8unorm" => c(glow::RGBA8, glow::BGRA, glow::UNSIGNED_BYTE, 4),
        "rgba8snorm" => c(glow::RGBA8_SNORM, glow::RGBA, glow::BYTE, 4),
        "r8unorm" => c(glow::R8, glow::RED, glow::UNSIGNED_BYTE, 1),
        "rg8unorm" => c(glow::RG8, glow::RG, glow::UNSIGNED_BYTE, 2),
        "rgb10a2unorm" => c(
            glow::RGB10_A2,
            glow::RGBA,
            glow::UNSIGNED_INT_2_10_10_10_REV,
            4,
        ),
        "r16float" => c(glow::R16F, glow::RED, glow::HALF_FLOAT, 2),
        "rg16float" => c(glow::RG16F, glow::RG, glow::HALF_FLOAT, 4),
        "rgba16float" => c(glow::RGBA16F, glow::RGBA, glow::HALF_FLOAT, 8),
        "r32float" => c(glow::R32F, glow::RED, glow::FLOAT, 4),
        "rg32float" => c(glow::RG32F, glow::RG, glow::FLOAT, 8),
        "rgba32float" => c(glow::RGBA32F, glow::RGBA, glow::FLOAT, 16),
        "bc1-rgba-unorm" => bc(glow::COMPRESSED_RGBA_S3TC_DXT1_EXT, 8),
        "bc2-rgba-unorm" => bc(glow::COMPRESSED_RGBA_S3TC_DXT3_EXT, 16),
        "bc3-rgba-unorm" => bc(glow::COMPRESSED_RGBA_S3TC_DXT5_EXT, 16),
        "depth16unorm" => d(
            glow::DEPTH_COMPONENT16,
            glow::DEPTH_COMPONENT,
            glow::UNSIGNED_SHORT,
            2,
            false,
        ),
        "depth24plus" => d(
            glow::DEPTH_COMPONENT24,
            glow::DEPTH_COMPONENT,
            glow::UNSIGNED_INT,
            4,
            false,
        ),
        "depth32float" => d(
            glow::DEPTH_COMPONENT32F,
            glow::DEPTH_COMPONENT,
            glow::FLOAT,
            4,
            false,
        ),
        "depth24plus-stencil8" => d(
            glow::DEPTH24_STENCIL8,
            glow::DEPTH_STENCIL,
            glow::UNSIGNED_INT_24_8,
            4,
            true,
        ),
        "depth32float-stencil8" => d(
            glow::DEPTH32F_STENCIL8,
            glow::DEPTH_STENCIL,
            glow::FLOAT_32_UNSIGNED_INT_24_8_REV,
            8,
            true,
        ),
        _ => return None,
    })
}

struct Tex {
    name: glow::Texture,
    /// TEXTURE_2D (one layer), TEXTURE_2D_ARRAY (more) or TEXTURE_3D.
    target: u32,
    fmt: Fmt,
    w: u32,
    h: u32,
    d: u32,
}

struct View {
    tex: Rc<Tex>,
    /// The texture to sample: the texture itself, or a GL texture view of part of it.
    name: glow::Texture,
    own: bool,
    target: u32,
    mip: u32,
    layer: u32,
}

struct Buf {
    name: glow::Buffer,
    desc: String,
}

struct Module {
    handle: usize,
    module: naga::Module,
    info: naga::valid::ModuleInfo,
    label: String,
}

/// A texture global's binding and its sampler's (group, binding), in the program's unit order.
type TexBinding = ((u32, u32), Option<(u32, u32)>);

struct VertexBuffer {
    stride: u32,
    attrs: Vec<(u32, String, u32)>,
    /// stepMode "instance": its attributes advance once per instance.
    instance: bool,
}

#[derive(Clone)]
struct Face {
    compare: u32,
    fail: u32,
    zfail: u32,
    pass: u32,
}

struct DepthState {
    write: bool,
    compare: u32,
    bias: i32,
    slope: f32,
    stencil: bool,
    front: Face,
    back: Face,
    rmask: u32,
    wmask: u32,
}

struct Target {
    /// (color op, src, dst, alpha op, src, dst) as GL enums.
    blend: Option<[u32; 6]>,
    mask: u32,
}

struct Pipe {
    prog: Option<Rc<glow::Program>>,
    /// Texture units: per unit, the texture's (group, binding) and its sampler's.
    units: Vec<TexBinding>,
    /// Storage buffers: (GL binding, group, binding).
    ssbos: Vec<(u32, u32, u32)>,
    buffers: Vec<VertexBuffer>,
    mode: u32,
    restart: bool,
    cull: u32,
    depth: Option<DepthState>,
    targets: Vec<Option<Target>>,
}

struct BindGroup {
    entries: Vec<(u32, Obj)>,
}

#[derive(Clone)]
enum Obj {
    None,
    Shader(Rc<Module>),
    Layout(Rc<Vec<Rc<Vec<(u32, String)>>>>),
    GroupLayout(Rc<Vec<(u32, String)>>),
    Pipeline(Rc<Pipe>),
    Texture(Rc<Tex>),
    View(Rc<View>),
    Sampler(Rc<glow::Sampler>),
    BindGroup(Rc<BindGroup>),
    Buffer(Rc<Buf>),
}

/// Encoded commands, their objects resolved (as the page's player resolves handles when it
/// encodes).
enum Cmd {
    Targets([Option<Rc<View>>; 4], Option<Rc<View>>, u32, u32),
    Clear(u32, [f32; 4], f32, u32, [u32; 4]),
    Pipeline(Rc<Pipe>),
    Group(usize, Rc<BindGroup>),
    Vb(usize, Rc<Buf>, u32),
    Ib(Rc<Buf>, bool, u32),
    Draw(u32, u32, u32, u32),
    DrawIndexed(u32, u32, u32, i32, u32),
    Viewport([f32; 6]),
    Scissor([u32; 4]),
    StencilRef(u32),
    Blend([f32; 4]),
    Blit(Rc<View>, Rc<View>, [i32; 4], [i32; 4], bool),
    Copy(Rc<View>, Rc<View>, [u32; 9]),
}

/// The pass state the encoded commands set (the page's `shadow`).
#[derive(Default)]
struct Shadow {
    pipeline: Option<Rc<Pipe>>,
    groups: Vec<Option<Rc<BindGroup>>>,
    vbs: Vec<Option<(Rc<Buf>, u32)>>,
    ib: Option<(Rc<Buf>, bool, u32)>,
    viewport: Option<[f32; 6]>,
    scissor: Option<[u32; 4]>,
    stencil_ref: u32,
    blend: [f32; 4],
    size: (u32, u32),
    fbo: Option<glow::Framebuffer>,
}

/// GL state applied, to skip what a draw doesn't change.
#[derive(Default)]
struct Applied {
    pipe: Option<*const Pipe>,
    attribs: Option<(*const Pipe, Vec<(glow::Buffer, u32)>)>,
    units: Vec<Option<(glow::Texture, u32, glow::Sampler)>>,
    ssbos: Vec<Option<glow::Buffer>>,
    stencil_ref: Option<(u32, *const Pipe)>,
}

type FnTextureView = unsafe extern "system" fn(u32, u32, u32, u32, u32, u32, u32, u32);
type FnClipControl = unsafe extern "system" fn(u32, u32);
type FnProvokingVertex = unsafe extern "system" fn(u32);

pub struct Player {
    gl: glow::Context,
    texture_view: FnTextureView,
    objs: Vec<Obj>,
    pending: Vec<Cmd>,
    /// GL names of the textures and buffers the pending commands use.
    used_tex: HashSet<u32>,
    used_buf: HashSet<u32>,
    graveyard: Vec<Obj>,
    s: Shadow,
    applied: Applied,
    fbos: HashMap<Vec<(u32, u32, u32)>, glow::Framebuffer>,
    read_fbo: glow::Framebuffer,
    /// GLSL per (module, stage, units): compiled shaders.
    shaders: HashMap<(usize, bool, Vec<TexBinding>), Option<glow::Shader>>,
    /// Linked GL programs per (vertex shader, fragment shader), shared across pipelines that
    /// differ only in fixed-function raster/blend/depth state.
    programs: HashMap<(glow::Shader, glow::Shader), Option<Rc<glow::Program>>>,
    /// The last frame presented: RGBA, bottom row first (as present_rgba_bottom_up wants).
    frame: Option<(Vec<u8>, u32, u32)>,
    warned: HashSet<String>,
    pub features: Vec<&'static str>,
    pub draws: u64,
}

thread_local! {
    static PLAYER: RefCell<Option<Player>> = const { RefCell::new(None) };
}

/// The device's features, as the page's THESEUS_WEBGPU_FEATURES (made on first use).
pub fn features() -> Vec<&'static str> {
    with(|p| p.features.clone()).unwrap_or_default()
}

/// True when the native WebGPU player (EGL/OpenGL 4.5) initialised on this host.
#[cfg(test)]
pub(crate) fn available() -> bool {
    with(|_| ()).is_some()
}

fn with<R>(f: impl FnOnce(&mut Player) -> R) -> Option<R> {
    PLAYER.with_borrow_mut(|p| {
        if p.is_none() {
            match Player::new() {
                Ok(n) => *p = Some(n),
                Err(e) => {
                    log::error!("WebGPU (native): {e}");
                    return None;
                }
            }
        }
        p.as_mut().map(f)
    })
}

/// Run a buffer of commands (rec.rs `send`); `reads` are the destinations of its ReadTextures.
pub fn run(words: &[u32], reads: &[usize]) {
    with(|p| p.run(words, reads));
}

/// Show the frame the last Present read back (natively, after the backend's lock is dropped).
pub fn show(ctx: &mut runtime::Context) {
    let frame = with(|p| p.frame.take()).flatten();
    if let Some((px, w, h)) = frame {
        crate::user32::present_rgba_bottom_up(ctx, &px, w, h);
        with(|p| p.frame = Some((px, w, h)));
    }
}

fn cmp(s: &str) -> u32 {
    match s {
        "never" => glow::NEVER,
        "less" => glow::LESS,
        "equal" => glow::EQUAL,
        "less-equal" => glow::LEQUAL,
        "greater" => glow::GREATER,
        "not-equal" => glow::NOTEQUAL,
        "greater-equal" => glow::GEQUAL,
        _ => glow::ALWAYS,
    }
}

fn stencil_op(s: &str) -> u32 {
    match s {
        "zero" => glow::ZERO,
        "replace" => glow::REPLACE,
        "invert" => glow::INVERT,
        "increment-clamp" => glow::INCR,
        "decrement-clamp" => glow::DECR,
        "increment-wrap" => glow::INCR_WRAP,
        "decrement-wrap" => glow::DECR_WRAP,
        _ => glow::KEEP,
    }
}

fn blend_factor(s: &str) -> u32 {
    match s {
        "zero" => glow::ZERO,
        "one" => glow::ONE,
        "src" => glow::SRC_COLOR,
        "one-minus-src" => glow::ONE_MINUS_SRC_COLOR,
        "src-alpha" => glow::SRC_ALPHA,
        "one-minus-src-alpha" => glow::ONE_MINUS_SRC_ALPHA,
        "dst" => glow::DST_COLOR,
        "one-minus-dst" => glow::ONE_MINUS_DST_COLOR,
        "dst-alpha" => glow::DST_ALPHA,
        "one-minus-dst-alpha" => glow::ONE_MINUS_DST_ALPHA,
        "src-alpha-saturated" => glow::SRC_ALPHA_SATURATE,
        "constant" => glow::CONSTANT_COLOR,
        "one-minus-constant" => glow::ONE_MINUS_CONSTANT_COLOR,
        _ => glow::ONE,
    }
}

fn blend_op(s: &str) -> u32 {
    match s {
        "subtract" => glow::FUNC_SUBTRACT,
        "reverse-subtract" => glow::FUNC_REVERSE_SUBTRACT,
        "min" => glow::MIN,
        "max" => glow::MAX,
        _ => glow::FUNC_ADD,
    }
}

/// A vertex format: (components, GL type, normalized, integer).
fn vformat(s: &str) -> Option<(i32, u32, bool, bool)> {
    Some(match s {
        "float32" => (1, glow::FLOAT, false, false),
        "float32x2" => (2, glow::FLOAT, false, false),
        "float32x3" => (3, glow::FLOAT, false, false),
        "float32x4" => (4, glow::FLOAT, false, false),
        "float16x2" => (2, glow::HALF_FLOAT, false, false),
        "float16x4" => (4, glow::HALF_FLOAT, false, false),
        "unorm8x2" => (2, glow::UNSIGNED_BYTE, true, false),
        "unorm8x4" => (4, glow::UNSIGNED_BYTE, true, false),
        "snorm8x2" => (2, glow::BYTE, true, false),
        "snorm8x4" => (4, glow::BYTE, true, false),
        "uint8x2" => (2, glow::UNSIGNED_BYTE, false, true),
        "uint8x4" => (4, glow::UNSIGNED_BYTE, false, true),
        "sint8x4" => (4, glow::BYTE, false, true),
        "unorm16x2" => (2, glow::UNSIGNED_SHORT, true, false),
        "unorm16x4" => (4, glow::UNSIGNED_SHORT, true, false),
        "snorm16x2" => (2, glow::SHORT, true, false),
        "snorm16x4" => (4, glow::SHORT, true, false),
        "uint16x2" => (2, glow::UNSIGNED_SHORT, false, true),
        "uint16x4" => (4, glow::UNSIGNED_SHORT, false, true),
        "sint16x2" => (2, glow::SHORT, false, true),
        "sint16x4" => (4, glow::SHORT, false, true),
        "uint32" => (1, glow::UNSIGNED_INT, false, true),
        "uint32x2" => (2, glow::UNSIGNED_INT, false, true),
        "uint32x4" => (4, glow::UNSIGNED_INT, false, true),
        "sint32" => (1, glow::INT, false, true),
        "unorm10-10-10-2" => (4, glow::UNSIGNED_INT_2_10_10_10_REV, true, false),
        _ => return None,
    })
}

fn tex_name(t: glow::Texture) -> u32 {
    t.0.get()
}

impl Player {
    fn new() -> Result<Player, String> {
        let (gl, load) = crate::opengl32::egl::create_core()?;
        let texture_view = load("glTextureView");
        let clip_control = load("glClipControl");
        let provoking_vertex = load("glProvokingVertex");
        if texture_view.is_null() || clip_control.is_null() {
            return Err("GL 4.5 without glTextureView/glClipControl".into());
        }
        // Safety: the names are GL 4.3/4.5 entry points with these signatures.
        let (texture_view, clip_control): (FnTextureView, FnClipControl) = unsafe {
            (
                std::mem::transmute::<*const std::ffi::c_void, FnTextureView>(texture_view),
                std::mem::transmute::<*const std::ffi::c_void, FnClipControl>(clip_control),
            )
        };
        const UPPER_LEFT: u32 = 0x8CA2;
        const ZERO_TO_ONE: u32 = 0x935F;
        const FIRST_VERTEX_CONVENTION: u32 = 0x8E4D;
        let exts = gl.supported_extensions().clone();
        // Vertex buffers stepped per instance (VertexBuffer::instance).
        let mut features = vec!["theseus-instancing"];
        if exts.contains("GL_EXT_texture_compression_s3tc") {
            features.push("texture-compression-bc");
        }
        unsafe {
            clip_control(UPPER_LEFT, ZERO_TO_ONE);
            // WebGPU uses the first vertex of each primitive for @interpolate(flat); OpenGL
            // defaults to GL_LAST_VERTEX_CONVENTION.
            if !provoking_vertex.is_null() {
                let pv: FnProvokingVertex = std::mem::transmute::<
                    *const std::ffi::c_void,
                    FnProvokingVertex,
                >(provoking_vertex);
                pv(FIRST_VERTEX_CONVENTION);
            }
            let vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(vao));
            let read_fbo = gl.create_framebuffer()?;
            gl.enable(glow::SCISSOR_TEST);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            log::info!(
                "WebGPU (native): {} ({}), features {features:?}",
                gl.get_parameter_string(glow::RENDERER),
                gl.get_parameter_string(glow::VERSION)
            );
            Ok(Player {
                gl,
                texture_view,
                objs: vec![Obj::None],
                pending: Vec::new(),
                used_tex: HashSet::new(),
                used_buf: HashSet::new(),
                graveyard: Vec::new(),
                s: Shadow::default(),
                applied: Applied::default(),
                fbos: HashMap::new(),
                read_fbo,
                shaders: HashMap::new(),
                programs: HashMap::new(),
                frame: None,
                warned: HashSet::new(),
                features,
                draws: 0,
            })
        }
    }

    fn warn(&mut self, m: String) {
        if self.warned.len() < 200 && self.warned.insert(m.clone()) {
            log::warn!("WebGPU (native): {m}");
        }
    }

    fn obj(&self, h: u32) -> Obj {
        self.objs.get(h as usize).cloned().unwrap_or(Obj::None)
    }

    fn set(&mut self, h: u32, o: Obj) {
        let h = h as usize;
        if self.objs.len() <= h {
            self.objs.resize(h + 1, Obj::None);
        }
        self.objs[h] = o;
    }

    fn view(&self, h: u32) -> Option<Rc<View>> {
        match self.obj(h) {
            Obj::View(v) => Some(v),
            _ => None,
        }
    }

    fn buf(&self, h: u32) -> Option<Rc<Buf>> {
        match self.obj(h) {
            Obj::Buffer(b) => Some(b),
            _ => None,
        }
    }

    fn run(&mut self, w: &[u32], reads: &[usize]) {
        if w.first() != Some(&MAGIC) {
            log::error!("WebGPU (native): not a command buffer");
            return;
        }
        let f = |k: usize| f32::from_bits(w[k]);
        let bytes = |at: usize| -> &[u8] {
            let n = w[at] as usize;
            // Safety: the words after the length hold n bytes.
            unsafe { std::slice::from_raw_parts(w.as_ptr().add(at + 1) as *const u8, n) }
        };
        let words = |at: usize| 1 + (w[at] as usize).div_ceil(4);
        let mut p = 1;
        while p < w.len() {
            let op = w[p];
            p += 1;
            match op {
                1 => {
                    let (h, kind) = (w[p], w[p + 1]);
                    let text = String::from_utf8_lossy(bytes(p + 2)).into_owned();
                    match J::parse(&text) {
                        Some(d) => self.create(h, kind, &d),
                        None => self.warn(format!("bad descriptor {text}")),
                    }
                    p += 2 + words(p + 2);
                }
                2 => {
                    let o = std::mem::replace(
                        self.objs.get_mut(w[p] as usize).unwrap_or(&mut Obj::None),
                        Obj::None,
                    );
                    self.graveyard.push(o);
                    p += 1;
                }
                20 => {
                    let (h, off) = (w[p], w[p + 1]);
                    if let Some(b) = self.buf(h) {
                        unsafe {
                            self.gl.bind_buffer(glow::COPY_WRITE_BUFFER, Some(b.name));
                            self.gl.buffer_sub_data_u8_slice(
                                glow::COPY_WRITE_BUFFER,
                                off as i32,
                                bytes(p + 2),
                            );
                        }
                    }
                    p += 2 + words(p + 2);
                }
                21 => {
                    let a: [u32; 10] = std::array::from_fn(|k| w[p + k]);
                    if let Obj::Texture(t) = self.obj(a[0]) {
                        if self.used_tex.contains(&tex_name(t.name)) {
                            self.submit();
                        }
                        self.write_texture(&t, &a, bytes(p + 10));
                    }
                    p += 10 + words(p + 10);
                }
                22 => {
                    let h = w[p];
                    if let Some(b) = self.buf(h)
                        && self.used_buf.contains(&b.name.0.get())
                    {
                        let fresh = self.new_buffer(&b.desc);
                        self.graveyard.push(Obj::Buffer(b));
                        if let Some(n) = fresh {
                            self.set(h, Obj::Buffer(Rc::new(n)));
                        }
                    }
                    p += 1;
                }
                30 => {
                    let colors = std::array::from_fn(|k| self.view(w[p + 2 + k]));
                    let depth = self.view(w[p + 6]);
                    for v in colors.iter().flatten().chain(depth.iter()) {
                        self.used_tex.insert(tex_name(v.tex.name));
                    }
                    self.pending
                        .push(Cmd::Targets(colors, depth, w[p], w[p + 1]));
                    p += 7;
                }
                31 => {
                    self.pending.push(Cmd::Clear(
                        w[p],
                        [f(p + 1), f(p + 2), f(p + 3), f(p + 4)],
                        f(p + 5),
                        w[p + 6],
                        [w[p + 7], w[p + 8], w[p + 9], w[p + 10]],
                    ));
                    p += 11;
                }
                32 => {
                    if let Obj::Pipeline(pl) = self.obj(w[p]) {
                        self.pending.push(Cmd::Pipeline(pl));
                    }
                    p += 1;
                }
                33 => {
                    if let Obj::BindGroup(g) = self.obj(w[p + 1]) {
                        for (_, o) in &g.entries {
                            match o {
                                Obj::View(v) => {
                                    self.used_tex.insert(tex_name(v.tex.name));
                                }
                                Obj::Buffer(b) => {
                                    self.used_buf.insert(b.name.0.get());
                                }
                                _ => {}
                            }
                        }
                        self.pending.push(Cmd::Group(w[p] as usize, g));
                    }
                    p += 2;
                }
                34 => {
                    if let Some(b) = self.buf(w[p + 1]) {
                        self.used_buf.insert(b.name.0.get());
                        self.pending.push(Cmd::Vb(w[p] as usize, b, w[p + 2]));
                    }
                    p += 3;
                }
                35 => {
                    if let Some(b) = self.buf(w[p]) {
                        self.used_buf.insert(b.name.0.get());
                        self.pending.push(Cmd::Ib(b, w[p + 1] != 0, w[p + 2]));
                    }
                    p += 3;
                }
                36 => {
                    self.pending
                        .push(Cmd::Draw(w[p], w[p + 1], w[p + 2], w[p + 3]));
                    p += 4;
                }
                37 => {
                    self.pending.push(Cmd::DrawIndexed(
                        w[p],
                        w[p + 1],
                        w[p + 2],
                        w[p + 3] as i32,
                        w[p + 4],
                    ));
                    p += 5;
                }
                38 => {
                    self.pending
                        .push(Cmd::Viewport(std::array::from_fn(|k| f(p + k))));
                    p += 6;
                }
                39 => {
                    self.pending
                        .push(Cmd::Scissor(std::array::from_fn(|k| w[p + k])));
                    p += 4;
                }
                40 => {
                    self.pending.push(Cmd::StencilRef(w[p]));
                    p += 1;
                }
                41 => {
                    self.pending
                        .push(Cmd::Blend(std::array::from_fn(|k| f(p + k))));
                    p += 4;
                }
                50 => {
                    if let (Some(s), Some(d)) = (self.view(w[p]), self.view(w[p + 1])) {
                        self.used_tex.insert(tex_name(s.tex.name));
                        self.used_tex.insert(tex_name(d.tex.name));
                        let r = |k: usize| std::array::from_fn(|i| w[p + k + i] as i32);
                        self.pending
                            .push(Cmd::Blit(s, d, r(2), r(6), w[p + 10] != 0));
                    }
                    p += 11;
                }
                51 => {
                    // (src tex, mip, layer, x, y, dst tex, mip, layer, x, y, w, h): textures,
                    // not views; wrapped as whole-texture views.
                    if let (Obj::Texture(s), Obj::Texture(d)) = (self.obj(w[p]), self.obj(w[p + 5]))
                    {
                        self.used_tex.insert(tex_name(s.name));
                        self.used_tex.insert(tex_name(d.name));
                        let wrap = |t: Rc<Tex>| {
                            Rc::new(View {
                                name: t.name,
                                target: t.target,
                                tex: t,
                                own: false,
                                mip: 0,
                                layer: 0,
                            })
                        };
                        let a = [
                            w[p + 1],
                            w[p + 2],
                            w[p + 3],
                            w[p + 4],
                            w[p + 6],
                            w[p + 7],
                            w[p + 8],
                            w[p + 9],
                            w[p + 10] | w[p + 11] << 16,
                        ];
                        self.pending.push(Cmd::Copy(wrap(s), wrap(d), a));
                    }
                    p += 12;
                }
                52 => {
                    let a: [u32; 7] = std::array::from_fn(|k| w[p + k]);
                    self.submit();
                    if let Obj::Texture(t) = self.obj(a[0]) {
                        let dst = reads.get(a[6] as usize).copied().unwrap_or(0);
                        self.read_texture(&t, &a, dst);
                    }
                    p += 7;
                }
                60 => {
                    let v = self.view(w[p]);
                    self.submit();
                    if let Some(v) = v {
                        self.present(&v);
                    }
                    p += 3;
                }
                61 => p += 3,
                62 => self.submit(),
                op => {
                    log::error!("WebGPU (native): unknown op {op} at word {}", p - 1);
                    return;
                }
            }
        }
    }

    fn new_buffer(&mut self, desc: &str) -> Option<Buf> {
        let d = J::parse(desc)?;
        unsafe {
            let name = self.gl.create_buffer().ok()?;
            self.gl.bind_buffer(glow::COPY_WRITE_BUFFER, Some(name));
            self.gl.buffer_data_size(
                glow::COPY_WRITE_BUFFER,
                d.get("size").u().max(4) as i32,
                glow::DYNAMIC_DRAW,
            );
            Some(Buf {
                name,
                desc: desc.to_string(),
            })
        }
    }

    fn create(&mut self, h: u32, kind: u32, d: &J) {
        let o = match kind {
            1 => {
                let code = d.get("code").s();
                let label = d.get("label").s().to_string();
                match naga::front::wgsl::parse_str(code) {
                    Ok(module) => {
                        let v = naga::valid::Validator::new(
                            naga::valid::ValidationFlags::all(),
                            naga::valid::Capabilities::all(),
                        )
                        .validate(&module);
                        match v {
                            Ok(info) => Obj::Shader(Rc::new(Module {
                                handle: h as usize,
                                module,
                                info,
                                label,
                            })),
                            Err(e) => {
                                log::error!(
                                    "WebGPU (native): {label} invalid: {}",
                                    e.emit_to_string(code)
                                );
                                Obj::None
                            }
                        }
                    }
                    Err(e) => {
                        log::error!(
                            "WebGPU (native): {label} doesn't parse: {}",
                            e.emit_to_string(code)
                        );
                        Obj::None
                    }
                }
            }
            2 => {
                let entries = d
                    .get("entries")
                    .arr()
                    .iter()
                    .map(|e| (e.at(0).u(), e.at(1).s().to_string()))
                    .collect();
                Obj::GroupLayout(Rc::new(entries))
            }
            3 => {
                let groups = d
                    .get("groups")
                    .arr()
                    .iter()
                    .map(|g| match self.obj(g.u()) {
                        Obj::GroupLayout(l) => l,
                        _ => Rc::new(Vec::new()),
                    })
                    .collect();
                Obj::Layout(Rc::new(groups))
            }
            4 => self.pipeline(d),
            5 => self.texture(d),
            6 => self.make_view(d),
            7 => self.sampler(d),
            8 => {
                let entries = d
                    .get("entries")
                    .arr()
                    .iter()
                    .map(|e| (e.at(0).u(), self.obj(e.at(1).u())))
                    .collect();
                Obj::BindGroup(Rc::new(BindGroup { entries }))
            }
            9 => {
                let desc = format!(
                    r#"{{"size":{},"usage":{}}}"#,
                    d.get("size").u(),
                    d.get("usage").u()
                );
                match self.new_buffer(&desc) {
                    Some(b) => Obj::Buffer(Rc::new(b)),
                    None => Obj::None,
                }
            }
            _ => Obj::None,
        };
        self.set(h, o);
    }

    fn texture(&mut self, d: &J) -> Obj {
        let name = d.get("format").s();
        let Some(f) = fmt(name) else {
            self.warn(format!("texture format {name}"));
            return Obj::None;
        };
        let (w, h, dd, levels) = (
            d.get("w").u().max(1),
            d.get("h").u().max(1),
            d.get("d").u().max(1),
            d.get("levels").u().max(1),
        );
        let target = if d.get("dim").s() == "3d" {
            glow::TEXTURE_3D
        } else if dd > 1 {
            glow::TEXTURE_2D_ARRAY
        } else {
            glow::TEXTURE_2D
        };
        unsafe {
            let Ok(t) = self.gl.create_texture() else {
                return Obj::None;
            };
            self.gl.bind_texture(target, Some(t));
            if target == glow::TEXTURE_2D {
                self.gl
                    .tex_storage_2d(target, levels as i32, f.internal, w as i32, h as i32);
            } else {
                self.gl.tex_storage_3d(
                    target,
                    levels as i32,
                    f.internal,
                    w as i32,
                    h as i32,
                    dd as i32,
                );
            }
            self.gl
                .tex_parameter_i32(target, glow::TEXTURE_MAX_LEVEL, levels as i32 - 1);
            Obj::Texture(Rc::new(Tex {
                name: t,
                target,
                fmt: f,
                w,
                h,
                d: dd,
            }))
        }
    }

    // provenance: wine-informed dlls/wined3d/view.c create_texture_view (the stencil-view fact)
    fn make_view(&mut self, d: &J) -> Obj {
        let Obj::Texture(t) = self.obj(d.get("tex").u()) else {
            return Obj::None;
        };
        let (mip, mips, layer, layers) = (
            d.get("mip").u(),
            d.get("mips").u().max(1),
            d.get("layer").u(),
            d.get("layers").u().max(1),
        );
        let target = match d.get("dim").s() {
            "cube" => glow::TEXTURE_CUBE_MAP,
            "2d-array" => glow::TEXTURE_2D_ARRAY,
            "3d" => glow::TEXTURE_3D,
            _ => glow::TEXTURE_2D,
        };
        let whole = target == t.target && mip == 0 && layer == 0;
        let (name, own) = if whole {
            (t.name, false)
        } else {
            unsafe {
                let Ok(v) = self.gl.create_texture() else {
                    return Obj::None;
                };
                // A view of a depth-stencil texture keeps its internal format (glTextureView
                // allows no other in that class); a depth-only view samples depth, which is
                // GL_DEPTH_STENCIL_TEXTURE_MODE's default. Only a stencil view would need that mode
                // set to GL_STENCIL_INDEX (Wine: dlls/wined3d/view.c create_texture_view), and
                // nothing here asks for one.
                let internal = t.fmt.internal;
                (self.texture_view)(
                    v.0.get(),
                    target,
                    t.name.0.get(),
                    internal,
                    mip,
                    mips,
                    layer,
                    if target == glow::TEXTURE_3D {
                        1
                    } else {
                        layers
                    },
                );
                (v, true)
            }
        };
        Obj::View(Rc::new(View {
            tex: t,
            name,
            own,
            target,
            mip,
            layer,
        }))
    }

    fn sampler(&mut self, d: &J) -> Obj {
        let filt = |s: &str| {
            if s == "linear" {
                glow::LINEAR
            } else {
                glow::NEAREST
            }
        };
        let wrap = |s: &str| match s {
            "mirror-repeat" => glow::MIRRORED_REPEAT,
            "clamp-to-edge" => glow::CLAMP_TO_EDGE,
            _ => glow::REPEAT,
        };
        let (mag, min, mip) = (d.get("mag").s(), d.get("min").s(), d.get("mip").s());
        let min = match (min, mip) {
            ("linear", "linear") => glow::LINEAR_MIPMAP_LINEAR,
            ("linear", _) => glow::LINEAR_MIPMAP_NEAREST,
            (_, "linear") => glow::NEAREST_MIPMAP_LINEAR,
            _ => glow::NEAREST_MIPMAP_NEAREST,
        };
        unsafe {
            let Ok(s) = self.gl.create_sampler() else {
                return Obj::None;
            };
            let gl = &self.gl;
            gl.sampler_parameter_i32(s, glow::TEXTURE_MAG_FILTER, filt(mag) as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_MIN_FILTER, min as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_WRAP_S, wrap(d.get("u").s()) as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_WRAP_T, wrap(d.get("v").s()) as i32);
            gl.sampler_parameter_i32(s, glow::TEXTURE_WRAP_R, wrap(d.get("w").s()) as i32);
            let (lmin, lmax) = (d.get("lodMin"), d.get("lodMax"));
            gl.sampler_parameter_f32(s, glow::TEXTURE_MIN_LOD, lmin.f());
            gl.sampler_parameter_f32(
                s,
                glow::TEXTURE_MAX_LOD,
                if lmax.is_null() { 32.0 } else { lmax.f() },
            );
            let aniso = d.get("aniso").u();
            if aniso > 1 {
                gl.sampler_parameter_f32(s, glow::TEXTURE_MAX_ANISOTROPY_EXT, aniso as f32);
            }
            if !d.get("compare").is_null() {
                gl.sampler_parameter_i32(
                    s,
                    glow::TEXTURE_COMPARE_MODE,
                    glow::COMPARE_REF_TO_TEXTURE as i32,
                );
                gl.sampler_parameter_i32(
                    s,
                    glow::TEXTURE_COMPARE_FUNC,
                    cmp(d.get("compare").s()) as i32,
                );
            }
            Obj::Sampler(Rc::new(s))
        }
    }

    fn pipeline(&mut self, d: &J) -> Obj {
        let (Obj::Layout(_), Obj::Shader(vs), Obj::Shader(fs)) = (
            self.obj(d.get("layout").u()),
            self.obj(d.get("vs").u()),
            self.obj(d.get("fs").u()),
        ) else {
            self.warn("pipeline with a missing layout or shader".into());
            return Obj::None;
        };
        let (vh, fh) = (d.get("vs").u() as usize, d.get("fs").u() as usize);
        // Texture units: the texture globals of both stages, by (group, binding); storage
        // buffers by group * 8 + binding.
        let mut units: Vec<TexBinding> = Vec::new();
        for m in [&vs, &fs] {
            for (_, g) in m.module.global_variables.iter() {
                let Some(b) = g.binding.as_ref() else {
                    continue;
                };
                if let naga::TypeInner::Image { .. } = m.module.types[g.ty].inner
                    && !units.iter().any(|u| u.0 == (b.group, b.binding))
                {
                    units.push(((b.group, b.binding), None));
                }
            }
        }
        units.sort();
        // The sampler each texture is sampled with (GL samples textures with the unit's sampler).
        for m in [&vs, &fs] {
            pair_samplers(m, &mut units);
        }
        let mut ssbos = Vec::new();
        let mut progs = [None, None];
        for (k, (m, h, stage)) in [(&vs, vh, false), (&fs, fh, true)].into_iter().enumerate() {
            let key = (h, stage, units.clone());
            let shader = match self.shaders.get(&key) {
                Some(s) => *s,
                None => {
                    let s = self.compile(m, stage, &mut units, &mut ssbos);
                    self.shaders.insert(key, s);
                    s
                }
            };
            progs[k] = shader;
        }
        // Storage buffers (also for shaders compiled for an earlier pipeline).
        for m in [&vs, &fs] {
            for (_, g) in m.module.global_variables.iter() {
                if let (Some(b), naga::AddressSpace::Storage { .. }) = (&g.binding, g.space) {
                    let e = (b.group * 8 + b.binding, b.group, b.binding);
                    if !ssbos.contains(&e) {
                        ssbos.push(e);
                    }
                }
            }
        }
        let prog = match progs {
            [Some(v), Some(f)] => {
                if let Some(cached) = self.programs.get(&(v, f)) {
                    cached.clone()
                } else {
                    let linked = unsafe {
                        self.gl.create_program().ok().and_then(|p| {
                            self.gl.attach_shader(p, v);
                            self.gl.attach_shader(p, f);
                            self.gl.link_program(p);
                            if !self.gl.get_program_link_status(p) {
                                let log = self.gl.get_program_info_log(p);
                                self.warn(format!(
                                    "pipeline {}/{} doesn't link: {log}",
                                    vs.label, fs.label
                                ));
                                self.gl.delete_program(p);
                                None
                            } else {
                                self.gl.detach_shader(p, v);
                                self.gl.detach_shader(p, f);
                                Some(Rc::new(p))
                            }
                        })
                    };
                    self.programs.insert((v, f), linked.clone());
                    linked
                }
            }
            _ => None,
        };
        let buffers = d
            .get("buffers")
            .arr()
            .iter()
            .map(|b| VertexBuffer {
                instance: b.get("step").s() == "instance",
                stride: b.get("stride").u(),
                attrs: b
                    .get("attrs")
                    .arr()
                    .iter()
                    .map(|a| (a.at(0).u(), a.at(1).s().to_string(), a.at(2).u()))
                    .collect(),
            })
            .collect();
        let topo = d.get("topology").s();
        let mode = match topo {
            "point-list" => glow::POINTS,
            "line-list" => glow::LINES,
            "line-strip" => glow::LINE_STRIP,
            "triangle-strip" => glow::TRIANGLE_STRIP,
            _ => glow::TRIANGLES,
        };
        let cull = match d.get("cull").s() {
            "front" => glow::FRONT,
            "back" => glow::BACK,
            _ => 0,
        };
        let ds = d.get("depth");
        let depth = (!ds.is_null()).then(|| {
            let face = |x: &J| Face {
                compare: cmp(x.at(0).s()),
                fail: stencil_op(x.at(1).s()),
                zfail: stencil_op(x.at(2).s()),
                pass: stencil_op(x.at(3).s()),
            };
            DepthState {
                write: ds.get("write").u() != 0,
                compare: cmp(ds.get("compare").s()),
                bias: ds.get("bias").f() as i32,
                slope: ds.get("slope").f(),
                stencil: ds.get("format").s().contains("stencil"),
                front: face(ds.get("front")),
                back: face(ds.get("back")),
                rmask: ds.get("rmask").u(),
                wmask: ds.get("wmask").u(),
            }
        });
        let targets = d
            .get("targets")
            .arr()
            .iter()
            .map(|t| {
                (!t.is_null()).then(|| Target {
                    blend: (!t.get("blend").is_null()).then(|| {
                        let b = t.get("blend");
                        [
                            blend_op(b.at(0).s()),
                            blend_factor(b.at(1).s()),
                            blend_factor(b.at(2).s()),
                            blend_op(b.at(3).s()),
                            blend_factor(b.at(4).s()),
                            blend_factor(b.at(5).s()),
                        ]
                    }),
                    mask: t.get("mask").u(),
                })
            })
            .collect();
        Obj::Pipeline(Rc::new(Pipe {
            prog,
            units,
            ssbos,
            buffers,
            mode,
            restart: !d.get("strip").is_null(),
            cull,
            depth,
            targets,
        }))
    }

    /// GLSL 4.50 of a module's entry point "main" for a stage, compiled.
    fn compile(
        &mut self,
        m: &Module,
        fragment: bool,
        units: &mut [TexBinding],
        ssbos: &mut Vec<(u32, u32, u32)>,
    ) -> Option<glow::Shader> {
        use naga::back::glsl;
        let mut bm = glsl::BindingMap::default();
        for (_, g) in m.module.global_variables.iter() {
            let Some(b) = g.binding.clone() else {
                continue;
            };
            let slot = match m.module.types[g.ty].inner {
                naga::TypeInner::Image { .. } => units
                    .iter()
                    .position(|u| u.0 == (b.group, b.binding))
                    .unwrap_or(0) as u8,
                naga::TypeInner::Sampler { .. } => 0,
                _ => {
                    let e = (b.group * 8 + b.binding, b.group, b.binding);
                    if !ssbos.contains(&e) {
                        ssbos.push(e);
                    }
                    (b.group * 8 + b.binding) as u8
                }
            };
            bm.insert(b, slot);
        }
        let opts = glsl::Options {
            version: glsl::Version::Desktop(450),
            writer_flags: glsl::WriterFlags::DRAW_PARAMETERS,
            binding_map: bm,
            zero_initialize_workgroup_memory: false,
        };
        let stage = if fragment {
            naga::ShaderStage::Fragment
        } else {
            naga::ShaderStage::Vertex
        };
        let po = glsl::PipelineOptions {
            shader_stage: stage,
            entry_point: "main".into(),
            multiview: None,
        };
        let mut out = String::new();
        let written = glsl::Writer::new(
            &mut out,
            &m.module,
            &m.info,
            &opts,
            &po,
            naga::proc::BoundsCheckPolicies::default(),
        )
        .and_then(|mut w| w.write());
        if let Err(e) = written {
            self.warn(format!("{}: no GLSL: {e}", m.label));
            return None;
        }
        unsafe {
            let ty = if fragment {
                glow::FRAGMENT_SHADER
            } else {
                glow::VERTEX_SHADER
            };
            let s = self.gl.create_shader(ty).ok()?;
            self.gl.shader_source(s, &out);
            self.gl.compile_shader(s);
            if !self.gl.get_shader_compile_status(s) {
                let log = self.gl.get_shader_info_log(s);
                self.warn(format!("{}: GLSL doesn't compile: {log}\n{out}", m.label));
                self.gl.delete_shader(s);
                return None;
            }
            Some(s)
        }
    }

    fn write_texture(&mut self, t: &Tex, a: &[u32; 10], data: &[u8]) {
        // (texture, mip, layer, x, y, width, height, depth, bytes per row, rows per image)
        let (mip, layer, x, y, w, h, d) = (a[1], a[2], a[3], a[4], a[5], a[6], a[7].max(1));
        let f = t.fmt;
        let gl = &self.gl;
        unsafe {
            gl.bind_texture(t.target, Some(t.name));
            if f.compressed {
                let z = if t.target == glow::TEXTURE_3D {
                    0
                } else {
                    layer
                };
                if t.target == glow::TEXTURE_2D {
                    gl.compressed_tex_sub_image_2d(
                        t.target,
                        mip as i32,
                        x as i32,
                        y as i32,
                        w as i32,
                        h as i32,
                        f.internal,
                        glow::CompressedPixelUnpackData::Slice(data),
                    );
                } else {
                    gl.compressed_tex_sub_image_3d(
                        t.target,
                        mip as i32,
                        x as i32,
                        y as i32,
                        z as i32,
                        w as i32,
                        h as i32,
                        d as i32,
                        f.internal,
                        glow::CompressedPixelUnpackData::Slice(data),
                    );
                }
                return;
            }
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, (a[8] / f.bytes.max(1)) as i32);
            gl.pixel_store_i32(glow::UNPACK_IMAGE_HEIGHT, a[9] as i32);
            if t.target == glow::TEXTURE_2D {
                gl.tex_sub_image_2d(
                    t.target,
                    mip as i32,
                    x as i32,
                    y as i32,
                    w as i32,
                    h as i32,
                    f.format,
                    f.ty,
                    glow::PixelUnpackData::Slice(Some(data)),
                );
            } else {
                let z = if t.target == glow::TEXTURE_3D {
                    0
                } else {
                    layer
                };
                gl.tex_sub_image_3d(
                    t.target,
                    mip as i32,
                    x as i32,
                    y as i32,
                    z as i32,
                    w as i32,
                    h as i32,
                    d as i32,
                    f.format,
                    f.ty,
                    glow::PixelUnpackData::Slice(Some(data)),
                );
            }
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.pixel_store_i32(glow::UNPACK_IMAGE_HEIGHT, 0);
        }
    }

    /// Attach a view (its mip, its layer) to the bound framebuffer.
    fn attach(&self, target: u32, at: u32, v: &View) {
        unsafe {
            if v.tex.target == glow::TEXTURE_2D {
                self.gl.framebuffer_texture_2d(
                    target,
                    at,
                    glow::TEXTURE_2D,
                    Some(v.tex.name),
                    v.mip as i32,
                );
            } else {
                self.gl.framebuffer_texture_layer(
                    target,
                    at,
                    Some(v.tex.name),
                    v.mip as i32,
                    v.layer as i32,
                );
            }
        }
    }

    fn depth_attachment(v: &View) -> u32 {
        if v.tex.fmt.stencil {
            glow::DEPTH_STENCIL_ATTACHMENT
        } else {
            glow::DEPTH_ATTACHMENT
        }
    }

    fn fbo(
        &mut self,
        colors: &[Option<Rc<View>>; 4],
        depth: &Option<Rc<View>>,
    ) -> Option<glow::Framebuffer> {
        let key: Vec<(u32, u32, u32)> = colors
            .iter()
            .chain(std::iter::once(depth))
            .map(|v| {
                v.as_ref()
                    .map_or((0, 0, 0), |v| (tex_name(v.tex.name), v.mip, v.layer))
            })
            .collect();
        if let Some(f) = self.fbos.get(&key) {
            return Some(*f);
        }
        unsafe {
            let f = self.gl.create_framebuffer().ok()?;
            self.gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(f));
            let mut bufs = Vec::new();
            for (i, c) in colors.iter().enumerate() {
                match c {
                    Some(v) => {
                        self.attach(
                            glow::DRAW_FRAMEBUFFER,
                            glow::COLOR_ATTACHMENT0 + i as u32,
                            v,
                        );
                        bufs.push(glow::COLOR_ATTACHMENT0 + i as u32);
                    }
                    None => bufs.push(glow::NONE),
                }
            }
            while bufs.last() == Some(&glow::NONE) {
                bufs.pop();
            }
            self.gl.draw_buffers(&bufs);
            if let Some(v) = depth {
                self.attach(glow::DRAW_FRAMEBUFFER, Self::depth_attachment(v), v);
            }
            let st = self.gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER);
            if st != glow::FRAMEBUFFER_COMPLETE {
                self.warn(format!("framebuffer incomplete: {st:#x} {key:?}"));
            }
            // The framebuffers of destroyed textures are dropped with them (forget_texture).
            self.fbos.insert(key, f);
            Some(f)
        }
    }

    /// Run the pending commands (the page's submit).
    fn submit(&mut self) {
        let cmds = std::mem::take(&mut self.pending);
        for c in cmds {
            self.exec(c);
        }
        self.used_tex.clear();
        self.used_buf.clear();
        for o in std::mem::take(&mut self.graveyard) {
            self.destroy(o);
        }
    }

    fn destroy(&mut self, o: Obj) {
        unsafe {
            match o {
                Obj::Buffer(b) => {
                    if Rc::strong_count(&b) == 1 {
                        self.gl.delete_buffer(b.name);
                    }
                }
                Obj::View(v) => {
                    if v.own && Rc::strong_count(&v) == 1 {
                        self.gl.delete_texture(v.name);
                    }
                }
                Obj::Texture(t) => {
                    let n = tex_name(t.name);
                    let gone: Vec<_> = self
                        .fbos
                        .keys()
                        .filter(|k| k.iter().any(|e| e.0 == n))
                        .cloned()
                        .collect();
                    for k in gone {
                        if let Some(f) = self.fbos.remove(&k) {
                            self.gl.delete_framebuffer(f);
                        }
                    }
                    // Views of it may outlive the handle; GL keeps the storage while a view
                    // names it.
                    self.gl.delete_texture(t.name);
                }
                Obj::Sampler(s) => {
                    if Rc::strong_count(&s) == 1 {
                        self.gl.delete_sampler(*s);
                    }
                }
                Obj::Shader(m) => {
                    if Rc::strong_count(&m) == 1 {
                        let dead_keys: Vec<_> = self
                            .shaders
                            .keys()
                            .filter(|k| k.0 == m.handle)
                            .cloned()
                            .collect();
                        let mut dead_shaders = Vec::new();
                        for k in dead_keys {
                            if let Some(Some(s)) = self.shaders.remove(&k) {
                                dead_shaders.push(s);
                            }
                        }
                        if !dead_shaders.is_empty() {
                            let dead_progs: Vec<_> = self
                                .programs
                                .keys()
                                .filter(|(v, f)| {
                                    dead_shaders.contains(v) || dead_shaders.contains(f)
                                })
                                .cloned()
                                .collect();
                            for pk in dead_progs {
                                if let Some(Some(pr)) = self.programs.remove(&pk)
                                    && Rc::strong_count(&pr) == 1
                                {
                                    self.gl.delete_program(*pr);
                                }
                            }
                            for s in dead_shaders {
                                self.gl.delete_shader(s);
                            }
                        }
                    }
                }
                Obj::Pipeline(p) => {
                    if self
                        .s
                        .pipeline
                        .as_ref()
                        .is_some_and(|sp| Rc::ptr_eq(sp, &p))
                    {
                        self.s.pipeline = None;
                    }
                    if Rc::strong_count(&p) == 1
                        && let Some(pr) = p.prog.as_ref()
                        && Rc::strong_count(pr) == 1
                    {
                        self.gl.delete_program(**pr);
                    }
                }
                _ => {}
            }
        }
        self.applied = Applied::default();
    }

    fn exec(&mut self, c: Cmd) {
        let gl = &self.gl;
        match c {
            Cmd::Targets(colors, depth, w, h) => {
                let f = self.fbo(&colors, &depth);
                unsafe { self.gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, f) };
                self.s.fbo = f;
                self.s.size = (w, h);
                // The page drops the pipeline when the targets' formats change; the program
                // sets one again before drawing.
            }
            Cmd::Clear(flags, color, z, st, rect) => unsafe {
                let (w, h) = self.s.size;
                if rect[2] == 0 {
                    gl.scissor(0, 0, w as i32, h as i32);
                } else {
                    gl.scissor(
                        rect[0] as i32,
                        rect[1] as i32,
                        rect[2] as i32,
                        rect[3] as i32,
                    );
                }
                let mut mask = 0;
                if flags & 1 != 0 {
                    gl.color_mask(true, true, true, true);
                    gl.clear_color(color[0], color[1], color[2], color[3]);
                    mask |= glow::COLOR_BUFFER_BIT;
                }
                if flags & 2 != 0 {
                    gl.depth_mask(true);
                    gl.clear_depth_f32(z);
                    mask |= glow::DEPTH_BUFFER_BIT;
                }
                if flags & 4 != 0 {
                    gl.stencil_mask(0xff);
                    gl.clear_stencil(st as i32);
                    mask |= glow::STENCIL_BUFFER_BIT;
                }
                gl.clear(mask);
                // Masks and scissor are set again at the next draw.
                self.applied.pipe = None;
            },
            Cmd::Pipeline(p) => self.s.pipeline = Some(p),
            Cmd::Group(k, g) => {
                if self.s.groups.len() <= k {
                    self.s.groups.resize(k + 1, None);
                }
                self.s.groups[k] = Some(g);
            }
            Cmd::Vb(k, b, off) => {
                if self.s.vbs.len() <= k {
                    self.s.vbs.resize(k + 1, None);
                }
                self.s.vbs[k] = Some((b, off));
            }
            Cmd::Ib(b, wide, off) => self.s.ib = Some((b, wide, off)),
            Cmd::Draw(n, inst, first, fi) => {
                if self.prepare() {
                    let mode = self.s.pipeline.as_ref().unwrap().mode;
                    unsafe {
                        self.gl.draw_arrays_instanced_base_instance(
                            mode,
                            first as i32,
                            n as i32,
                            inst as i32,
                            fi,
                        )
                    };
                    self.draws += 1;
                }
            }
            Cmd::DrawIndexed(n, inst, first, base, fi) => {
                if self.prepare()
                    && let Some((b, wide, off)) = self.s.ib.clone()
                {
                    let mode = self.s.pipeline.as_ref().unwrap().mode;
                    let size = if wide { 4 } else { 2 };
                    unsafe {
                        self.gl
                            .bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(b.name));
                        self.gl.draw_elements_instanced_base_vertex_base_instance(
                            mode,
                            n as i32,
                            if wide {
                                glow::UNSIGNED_INT
                            } else {
                                glow::UNSIGNED_SHORT
                            },
                            (off + first * size) as i32,
                            inst as i32,
                            base,
                            fi,
                        )
                    };
                    self.draws += 1;
                }
            }
            Cmd::Viewport(v) => self.s.viewport = Some(v),
            Cmd::Scissor(s) => self.s.scissor = Some(s),
            Cmd::StencilRef(r) => {
                self.s.stencil_ref = r;
                self.applied.stencil_ref = None;
            }
            Cmd::Blend(c) => {
                self.s.blend = c;
                unsafe { gl.blend_color(c[0], c[1], c[2], c[3]) };
            }
            Cmd::Blit(src, dst, s, d, linear) => {
                let none = [None, None, None, None];
                let mut dc = none.clone();
                dc[0] = Some(dst.clone());
                let df = self.fbo(&dc, &None);
                unsafe {
                    self.gl
                        .bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.read_fbo));
                    self.attach(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, &src);
                    self.gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, df);
                    self.gl.disable(glow::SCISSOR_TEST);
                    self.gl.color_mask(true, true, true, true);
                    self.gl.blit_framebuffer(
                        s[0],
                        s[1],
                        s[2],
                        s[3],
                        d[0],
                        d[1],
                        d[2],
                        d[3],
                        glow::COLOR_BUFFER_BIT,
                        if linear { glow::LINEAR } else { glow::NEAREST },
                    );
                    self.gl.enable(glow::SCISSOR_TEST);
                    self.gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, self.s.fbo);
                }
                self.applied.pipe = None;
            }
            Cmd::Copy(src, dst, a) => unsafe {
                let z = |v: &View, layer: u32| {
                    if v.tex.target == glow::TEXTURE_3D || v.tex.target == glow::TEXTURE_2D {
                        0
                    } else {
                        layer as i32
                    }
                };
                self.gl.copy_image_sub_data(
                    src.tex.name,
                    src.tex.target,
                    a[0] as i32,
                    a[2] as i32,
                    a[3] as i32,
                    z(&src, a[1]),
                    dst.tex.name,
                    dst.tex.target,
                    a[4] as i32,
                    a[6] as i32,
                    a[7] as i32,
                    z(&dst, a[5]),
                    (a[8] & 0xffff) as i32,
                    (a[8] >> 16) as i32,
                    1,
                );
            },
        }
    }

    /// Set the GL state a draw needs from the pass state: false if it can't draw.
    fn prepare(&mut self) -> bool {
        let Some(p) = self.s.pipeline.clone() else {
            return false;
        };
        let Some(prog) = p.prog.as_deref().copied() else {
            return false;
        };
        let pp = Rc::as_ptr(&p);
        let gl = &self.gl;
        let (tw, th) = self.s.size;
        unsafe {
            if self.applied.pipe != Some(pp) {
                gl.use_program(Some(prog));
                match p.cull {
                    0 => gl.disable(glow::CULL_FACE),
                    c => {
                        gl.enable(glow::CULL_FACE);
                        gl.cull_face(c);
                    }
                }
                gl.front_face(FRONT_FACE.with(|f| *f));
                if p.restart {
                    gl.enable(glow::PRIMITIVE_RESTART_FIXED_INDEX);
                } else {
                    gl.disable(glow::PRIMITIVE_RESTART_FIXED_INDEX);
                }
                match &p.depth {
                    Some(d) => {
                        gl.enable(glow::DEPTH_TEST);
                        gl.depth_func(d.compare);
                        gl.depth_mask(d.write);
                        if d.bias != 0 || d.slope != 0.0 {
                            gl.enable(glow::POLYGON_OFFSET_FILL);
                            gl.polygon_offset(d.slope, d.bias as f32);
                        } else {
                            gl.disable(glow::POLYGON_OFFSET_FILL);
                        }
                        if d.stencil {
                            gl.enable(glow::STENCIL_TEST);
                            gl.stencil_op_separate(
                                glow::FRONT,
                                d.front.fail,
                                d.front.zfail,
                                d.front.pass,
                            );
                            gl.stencil_op_separate(
                                glow::BACK,
                                d.back.fail,
                                d.back.zfail,
                                d.back.pass,
                            );
                            gl.stencil_mask(d.wmask);
                        } else {
                            gl.disable(glow::STENCIL_TEST);
                        }
                    }
                    None => {
                        gl.disable(glow::DEPTH_TEST);
                        gl.disable(glow::STENCIL_TEST);
                        gl.disable(glow::POLYGON_OFFSET_FILL);
                    }
                }
                for (i, t) in p.targets.iter().enumerate() {
                    let i = i as u32;
                    match t {
                        Some(t) => {
                            let m = t.mask;
                            gl.color_mask_draw_buffer(
                                i,
                                m & 1 != 0,
                                m & 2 != 0,
                                m & 4 != 0,
                                m & 8 != 0,
                            );
                            match t.blend {
                                Some(b) => {
                                    gl.enable_draw_buffer(glow::BLEND, i);
                                    gl.blend_equation_separate_draw_buffer(i, b[0], b[3]);
                                    gl.blend_func_separate_draw_buffer(i, b[1], b[2], b[4], b[5]);
                                }
                                None => gl.disable_draw_buffer(glow::BLEND, i),
                            }
                        }
                        None => gl.color_mask_draw_buffer(i, false, false, false, false),
                    }
                }
                self.applied.pipe = Some(pp);
            }
            if let Some(d) = &p.depth
                && d.stencil
                && self.applied.stencil_ref != Some((self.s.stencil_ref, pp))
            {
                let r = self.s.stencil_ref as i32;
                gl.stencil_func_separate(glow::FRONT, d.front.compare, r, d.rmask);
                gl.stencil_func_separate(glow::BACK, d.back.compare, r, d.rmask);
                self.applied.stencil_ref = Some((self.s.stencil_ref, pp));
            }
            // Viewport and scissor: the last set, kept inside the targets (as the page does).
            let v = self
                .s
                .viewport
                .unwrap_or([0.0, 0.0, tw as f32, th as f32, 0.0, 1.0]);
            let x = v[0].min(tw as f32);
            let y = v[1].min(th as f32);
            gl.viewport_f32_slice(
                0,
                1,
                &[[x, y, v[2].min(tw as f32 - x), v[3].min(th as f32 - y)]],
            );
            gl.depth_range_f32(v[4], v[5]);
            let s = self.s.scissor.unwrap_or([0, 0, tw, th]);
            let (sx, sy) = (s[0].min(tw), s[1].min(th));
            gl.scissor(
                sx as i32,
                sy as i32,
                s[2].min(tw - sx) as i32,
                s[3].min(th - sy) as i32,
            );
            // Bind groups: storage buffers and texture units.
            for &(slot, g, b) in &p.ssbos {
                let buf = self
                    .s
                    .groups
                    .get(g as usize)
                    .and_then(|x| x.as_ref())
                    .and_then(|grp| grp.entries.iter().find(|e| e.0 == b))
                    .and_then(|e| match &e.1 {
                        Obj::Buffer(b) => Some(b.name),
                        _ => None,
                    });
                let slot_ = slot as usize;
                if self.applied.ssbos.len() <= slot_ {
                    self.applied.ssbos.resize(slot_ + 1, None);
                }
                if self.applied.ssbos[slot_] != buf {
                    gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, slot, buf);
                    self.applied.ssbos[slot_] = buf;
                }
            }
            for (unit, &((tg, tb), samp)) in p.units.iter().enumerate() {
                let find = |g: u32, b: u32| {
                    self.s
                        .groups
                        .get(g as usize)
                        .and_then(|x| x.as_ref())
                        .and_then(|grp| grp.entries.iter().find(|e| e.0 == b))
                        .map(|e| e.1.clone())
                };
                let (Some(Obj::View(v)), Some(Obj::Sampler(s))) =
                    (find(tg, tb), samp.and_then(|(sg, sb)| find(sg, sb)))
                else {
                    continue;
                };
                let want = Some((v.name, v.target, *s));
                if self.applied.units.len() <= unit {
                    self.applied.units.resize(unit + 1, None);
                }
                if self.applied.units[unit] != want {
                    gl.active_texture(glow::TEXTURE0 + unit as u32);
                    gl.bind_texture(v.target, Some(v.name));
                    gl.bind_sampler(unit as u32, Some(*s));
                    self.applied.units[unit] = want;
                }
            }
            // Vertex buffers.
            let vbs: Vec<(glow::Buffer, u32)> = p
                .buffers
                .iter()
                .enumerate()
                .map(|(k, _)| {
                    self.s
                        .vbs
                        .get(k)
                        .and_then(|v| v.as_ref())
                        .map_or((glow::NativeBuffer(std::num::NonZeroU32::MIN), 0), |v| {
                            (v.0.name, v.1)
                        })
                })
                .collect();
            if self.applied.attribs.as_ref() != Some(&(pp, vbs.clone())) {
                let prev = self
                    .applied
                    .attribs
                    .take()
                    .map(|(q, _)| q)
                    .filter(|&q| q != pp);
                let _ = prev;
                for loc in 0..16 {
                    gl.disable_vertex_attrib_array(loc);
                }
                for (k, vb) in p.buffers.iter().enumerate() {
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbs[k].0));
                    for (loc, f, off) in &vb.attrs {
                        let Some((n, ty, norm, int)) = vformat(f) else {
                            continue;
                        };
                        gl.enable_vertex_attrib_array(*loc);
                        // Per instance: fetched at (base instance + i), as WebGPU does.
                        gl.vertex_attrib_divisor(*loc, vb.instance as u32);
                        let at = (vbs[k].1 + off) as i32;
                        if int {
                            gl.vertex_attrib_pointer_i32(*loc, n, ty, vb.stride as i32, at);
                        } else {
                            gl.vertex_attrib_pointer_f32(*loc, n, ty, norm, vb.stride as i32, at);
                        }
                    }
                }
                self.applied.attribs = Some((pp, vbs));
            }
        }
        true
    }

    fn read_texture(&mut self, t: &Rc<Tex>, a: &[u32; 7], dst: usize) {
        // (texture, mip, layer, width, height, bytes per texel, destination)
        let (w, h, bpt) = (a[3], a[4], a[5]);
        if dst == 0 {
            return;
        }
        let v = View {
            tex: t.clone(),
            name: t.name,
            own: false,
            target: t.target,
            mip: a[1],
            layer: a[2],
        };
        let (format, ty) = if t.fmt.depth || t.fmt.compressed {
            self.warn("read-back of a depth or compressed texture".into());
            return;
        } else {
            (t.fmt.format, t.fmt.ty)
        };
        // Safety: the backend passed a buffer of w * h * bpt bytes (rec.rs read_ptr).
        let out = unsafe { std::slice::from_raw_parts_mut(dst as *mut u8, (w * h * bpt) as usize) };
        unsafe {
            self.gl
                .bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.read_fbo));
            self.attach(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, &v);
            self.gl.read_buffer(glow::COLOR_ATTACHMENT0);
            self.gl.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                format,
                ty,
                glow::PixelPackData::Slice(Some(out)),
            );
        }
    }

    fn present(&mut self, v: &Rc<View>) {
        let (w, h) = ((v.tex.w >> v.mip).max(1), (v.tex.h >> v.mip).max(1));
        let mut px = vec![0u8; (w * h * 4) as usize];
        unsafe {
            self.gl
                .bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.read_fbo));
            self.attach(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, v);
            self.gl.read_buffer(glow::COLOR_ATTACHMENT0);
            self.gl.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut px)),
            );
        }
        // Row 0 is the top here; the window wants the bottom row first.
        let row = (w * 4) as usize;
        let mut flipped = vec![0u8; px.len()];
        for y in 0..h as usize {
            flipped[y * row..][..row].copy_from_slice(&px[(h as usize - 1 - y) * row..][..row]);
        }
        for p in flipped.chunks_exact_mut(4) {
            p[3] = 255;
        }
        self.frame = Some((flipped, w, h));
        let _ = v.tex.d;
    }
}

thread_local! {
    /// The GL winding WebGPU's "cw" front faces have under the upper-left origin
    /// (THESEUS_WGPU_FRONT=ccw swaps it, for checking).
    static FRONT_FACE: u32 = if envvar::var("THESEUS_WGPU_FRONT").as_deref() == Ok("ccw") {
        glow::CCW
    } else {
        glow::CW
    };
}

/// The sampler each texture global is sampled with, from the module's sampling expressions.
fn pair_samplers(m: &Module, units: &mut [TexBinding]) {
    let binding = |h: naga::Handle<naga::GlobalVariable>| {
        m.module.global_variables[h]
            .binding
            .as_ref()
            .map(|b| (b.group, b.binding))
    };
    let mut visit = |exprs: &naga::Arena<naga::Expression>| {
        for (_, e) in exprs.iter() {
            if let naga::Expression::ImageSample { image, sampler, .. } = e {
                let (naga::Expression::GlobalVariable(i), naga::Expression::GlobalVariable(s)) =
                    (&exprs[*image], &exprs[*sampler])
                else {
                    continue;
                };
                if let (Some(ib), Some(sb)) = (binding(*i), binding(*s))
                    && let Some(u) = units.iter_mut().find(|u| u.0 == ib)
                {
                    u.1 = Some(sb);
                }
            }
        }
    };
    for (_, f) in m.module.functions.iter() {
        visit(&f.expressions);
    }
    for ep in &m.module.entry_points {
        visit(&ep.function.expressions);
    }
}

#[cfg(test)]
mod tests {
    use super::super::rec::{Kind as K, Op, Rec, json_str};

    const VS: &str = "@vertex fn main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    // Bottom-left, top-left, top-right: clockwise as seen.
    let p = array(vec2f(-1.0, -1.0), vec2f(-1.0, 1.0), vec2f(1.0, 1.0));
    return vec4f(p[i], 0.5, 1.0);
}";
    const FS: &str =
        "@fragment fn main() -> @location(0) vec4f { return vec4f(1.0, 0.0, 0.0, 1.0); }";

    /// Draw the triangle with `cull`, read the 4x4 target back: (top-left, bottom-right) red?
    fn draw(cull: &str) -> Option<(bool, bool)> {
        // No GPU (no EGL): nothing to check.
        super::with(|_| ())?;
        let rec = Rec::new();
        let tex = rec.create(
            K::Texture,
            r#"{"w":4,"h":4,"d":1,"levels":1,"format":"rgba8unorm","dim":"2d","usage":23}"#,
        );
        let view = rec.create(
            K::View,
            &format!(r#"{{"tex":{tex},"dim":"2d","mip":0,"mips":1,"layer":0,"layers":1}}"#),
        );
        let vs = rec.create(
            K::Shader,
            &format!(r#"{{"label":"vs","code":{}}}"#, json_str(VS)),
        );
        let fs = rec.create(
            K::Shader,
            &format!(r#"{{"label":"fs","code":{}}}"#, json_str(FS)),
        );
        let pl = rec.create(K::PipelineLayout, r#"{"groups":[]}"#);
        let p = rec.create(
            K::Pipeline,
            &format!(
                r#"{{"layout":{pl},"vs":{vs},"fs":{fs},"buffers":[],"topology":"triangle-list","cull":"{cull}","depth":null,"targets":[{{"format":"rgba8unorm","blend":null,"mask":15}}]}}"#
            ),
        );
        rec.call(Op::Targets, &[4, 4, view, 0, 0, 0, 0]);
        rec.call(Op::Clear, &[1, 0, 0, 0, 1f32.to_bits(), 0, 0, 0, 0, 0, 0]);
        rec.call(Op::SetPipeline, &[p]);
        rec.call(Op::Draw, &[3, 1, 0, 0]);
        let mut px = vec![0u8; 64];
        let at = rec.read_ptr(px.as_mut_ptr());
        rec.call(Op::ReadTexture, &[tex, 0, 0, 4, 4, 4, at]);
        rec.sync();
        Some((px[0] == 255, px[60] == 255))
    }

    /// WebGPU's conventions natively: row 0 is the top, and frontFace "cw" (what the front ends
    /// use) keeps the clockwise triangle with back faces culled.
    #[test]
    fn orientation_and_front_face() {
        let Some(back) = draw("back") else {
            return;
        };
        assert_eq!(
            back,
            (true, false),
            "cull back: top-left drawn, bottom-right not"
        );
        assert_eq!(
            draw("front"),
            Some((false, false)),
            "cull front: nothing drawn"
        );
    }

    /// Pipelines sharing the same compiled (vs, fs) reuse one linked GL program, and destroying
    /// a shader evicts its program cache entries so reused GL shader names never alias.
    #[test]
    fn program_cache_reuses_and_evicts_on_shader_destroy() {
        if !super::available() {
            return;
        }
        let rec = Rec::new();
        // Evict any leaked shader handles from an earlier test on this thread before allocating 1/2.
        rec.call(Op::Destroy, &[1]);
        rec.call(Op::Destroy, &[2]);
        rec.call(Op::Submit, &[]);
        rec.sync();
        let vs = rec.create(
            K::Shader,
            &format!(r#"{{"label":"vs_cache","code":{}}}"#, json_str(VS)),
        );
        let fs = rec.create(
            K::Shader,
            &format!(r#"{{"label":"fs_cache","code":{}}}"#, json_str(FS)),
        );
        let pl = rec.create(K::PipelineLayout, r#"{"groups":[]}"#);
        let p1 = rec.create(
            K::Pipeline,
            &format!(
                r#"{{"layout":{pl},"vs":{vs},"fs":{fs},"buffers":[],"topology":"triangle-list","cull":"back","depth":null,"targets":[{{"format":"rgba8unorm","blend":null,"mask":15}}]}}"#
            ),
        );
        let p2 = rec.create(
            K::Pipeline,
            &format!(
                r#"{{"layout":{pl},"vs":{vs},"fs":{fs},"buffers":[],"topology":"triangle-list","cull":"front","depth":null,"targets":[{{"format":"rgba8unorm","blend":["add","one","zero","add","one","zero"],"mask":15}}]}}"#
            ),
        );
        rec.sync();

        let (key, matching_entries, cached_matches, same_prog) = super::with(|p| {
            let g1 = match p.obj(p1) {
                super::Obj::Pipeline(pi) => pi.prog.as_deref().copied(),
                _ => None,
            };
            let g2 = match p.obj(p2) {
                super::Obj::Pipeline(pi) => pi.prog.as_deref().copied(),
                _ => None,
            };
            let vs_gl = p
                .shaders
                .iter()
                .find(|(k, _)| k.0 == vs as usize && !k.1)
                .and_then(|(_, s)| *s);
            let fs_gl = p
                .shaders
                .iter()
                .find(|(k, _)| k.0 == fs as usize && k.1)
                .and_then(|(_, s)| *s);
            let key = vs_gl.zip(fs_gl);
            let matching_entries = key
                .map(|(v, f)| {
                    p.programs
                        .keys()
                        .filter(|(kv, kf)| *kv == v && *kf == f)
                        .count()
                })
                .unwrap_or(0);
            let cached_matches = key
                .and_then(|k| p.programs.get(&k))
                .and_then(|o| o.as_deref().copied())
                .is_some_and(|cp| g1 == Some(cp));
            (
                key,
                matching_entries,
                cached_matches,
                g1.is_some() && g1 == g2,
            )
        })
        .unwrap_or((None, 0, false, false));
        let key = key.expect("compiled GL shaders for vs and fs must exist");
        assert!(same_prog, "p1 and p2 must share one linked GL program");
        assert_eq!(
            matching_entries, 1,
            "exactly one program cache entry for this test's (vs, fs)"
        );
        assert!(
            cached_matches,
            "program cache entry must match the shared pipeline program"
        );

        // Destroying the vertex shader evicts this test's cached program entry and compiled shader
        // once the command buffer is submitted (draining the graveyard).
        rec.call(Op::Destroy, &[vs]);
        rec.call(Op::Submit, &[]);
        rec.sync();
        let (still_in_programs, still_in_shaders) = super::with(|p| {
            (
                p.programs.contains_key(&key),
                p.shaders.keys().any(|k| k.0 == vs as usize),
            )
        })
        .unwrap_or((true, true));
        assert!(
            !still_in_programs,
            "destroying vs must evict its (vs, fs) entry from p.programs"
        );
        assert!(
            !still_in_shaders,
            "destroying vs must evict its compiled shader from p.shaders"
        );

        // Clean up remaining handles.
        rec.call(Op::Destroy, &[p1]);
        rec.call(Op::Destroy, &[p2]);
        rec.call(Op::Destroy, &[fs]);
        rec.call(Op::Destroy, &[pl]);
        rec.call(Op::Submit, &[]);
        rec.sync();
    }
}
