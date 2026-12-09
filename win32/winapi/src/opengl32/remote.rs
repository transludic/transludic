//! WebGL on the page, in the browser. The program runs in a worker that never returns to its
//! event loop, so WebGL drawn there never reaches the page except by reading every frame back
//! (glReadPixels: ~3 ms a frame in Chrome), and nothing it hands over may need that event loop to
//! be freed (transferToImageBitmap leaked a GPU frame per frame, ~200 MB/s in Chrome). Instead,
//! the GL calls render.rs makes are recorded here, into a buffer in (shared) wasm memory, and
//! the page's main thread runs them on the game's canvas (web/webgl.ts). The methods mirror
//! glow's HasContext, so render.rs is the same code natively and here.
//!
//! Objects are named here (handles), so recording never waits for the page. Queries answer
//! without asking (shaders compile); the page logs failures instead. Data the caller passes
//! (vertices, texels, shader sources) is copied into the buffer: the caller may reuse its memory
//! as soon as the call returns.
//!
//! Each frame's buffer goes to the page at SwapBuffers, and the next frame is recorded in a
//! second buffer meanwhile: the program runs at most one frame ahead of the page, which paces it
//! (the page's ?fps=N, and a slow page). glReadPixels, which needs an answer, sends what is
//! recorded so far and waits for the page to run it.

use std::cell::{Cell, RefCell};

/// A pixel transfer through a GL pixel buffer object (glow's BufferOffset), which the renderers
/// never make (render.rs, d3d9 and webgpu pass slices) and the recorder has no command for:
/// the call is dropped and reported, rather than a panic taking the page down.
#[cold]
fn no_pixel_buffer(call: &str) {
    log::error!("opengl32 remote: {call} through a pixel buffer object isn't recorded; dropped");
    crate::faked::hit_dyn(
        "faked",
        "opengl32",
        &format!("{call} through a pixel buffer: dropped"),
    );
}
use std::num::NonZeroU32;
use std::sync::atomic::AtomicU32;

/// A GL object (program, shader, buffer, texture...), named here; the page keeps the WebGL
/// object for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle(NonZeroU32);
pub type Program = Handle;
pub type Shader = Handle;
pub type Buffer = Handle;
pub type VertexArray = Handle;
pub type Texture = Handle;
pub type Framebuffer = Handle;
pub type Renderbuffer = Handle;
pub type UniformLocation = Handle;

/// Commands: the opcode, then its arguments as 32-bit words (floats as their bits, objects as
/// handles or 0). Bytes go as their length and then the bytes, padded to a word. The numbers
/// are the page's too (web/webgl.ts).
#[repr(u32)]
enum Op {
    CreateProgram = 1,
    CreateShader = 2,
    ShaderSource = 3,
    CompileShader = 4,
    AttachShader = 5,
    BindAttribLocation = 6,
    LinkProgram = 7,
    UseProgram = 8,
    GetUniformLocation = 9,
    CreateVertexArray = 10,
    BindVertexArray = 11,
    CreateBuffer = 12,
    BindBuffer = 13,
    BufferData = 14,
    EnableVertexAttribArray = 15,
    VertexAttribPointer = 16,
    CreateFramebuffer = 17,
    BindFramebuffer = 18,
    CreateRenderbuffer = 19,
    BindRenderbuffer = 20,
    RenderbufferStorage = 21,
    FramebufferRenderbuffer = 22,
    CreateTexture = 23,
    DeleteTexture = 24,
    BindTexture = 25,
    TexParameteri = 26,
    PixelStorei = 27,
    TexImage2D = 28,
    TexSubImage2D = 29,
    UniformMatrix4fv = 30,
    Uniform1i = 31,
    Uniform1f = 32,
    DrawArrays = 33,
    Enable = 34,
    Disable = 35,
    BlendFunc = 36,
    DepthFunc = 37,
    DepthMask = 38,
    DepthRange = 39,
    PolygonOffset = 40,
    Viewport = 41,
    Scissor = 42,
    CullFace = 43,
    ClearColor = 44,
    ClearDepth = 45,
    Clear = 46,
    ReadPixels = 47,
    /// Show the frame drawn into a framebuffer (its handle, width, height) on the canvas.
    Present = 48,
    /// Resize the canvas (width, height, and the scale the program's frames are drawn at).
    Canvas = 49,
    /// glBlitFramebuffer. (Numbered apart from the ops above, which other branches extend.)
    BlitFramebuffer = 60,
    // The OpenGL 4.6 core-profile front (opengl32_core), numbered from 100 apart from the ops
    // above, which other branches extend.
    /// A core-profile context starts: the page stops keeping its context-loss journal, which
    /// models the GL 1.x renderer's objects only.
    CoreProfile = 100,
    DeleteBuffer = 101,
    BufferDataSize = 102,
    BufferSubData = 103,
    BindBufferBase = 104,
    BindBufferRange = 105,
    CopyBufferSubData = 106,
    DeleteVertexArray = 107,
    DisableVertexAttribArray = 108,
    VertexAttribIPointer = 109,
    VertexAttribDivisor = 110,
    ActiveTexture = 111,
    TexStorage2D = 112,
    TexParameterf = 113,
    GenerateMipmap = 114,
    CreateSampler = 115,
    DeleteSampler = 116,
    BindSampler = 117,
    SamplerParameteri = 118,
    SamplerParameterf = 119,
    DeleteFramebuffer = 120,
    FramebufferTexture2D = 121,
    DeleteRenderbuffer = 122,
    DrawBuffers = 123,
    ReadBuffer = 124,
    /// clearBuffer{fv,iv,uiv}: (kind 0/1/2, buffer, drawbuffer, 4 words).
    ClearBuffer = 125,
    ClearBufferfi = 126,
    DeleteShader = 127,
    DeleteProgram = 128,
    DetachShader = 129,
    /// uniform*: (kind, location, transpose, count of words, words); kinds in webgl.ts.
    Uniform = 130,
    /// uniformBlockBinding by the block's name: (program, binding, name).
    UniformBlockBinding = 131,
    DrawElements = 132,
    DrawArraysInstanced = 133,
    DrawElementsInstanced = 134,
    BlendFuncSeparate = 135,
    BlendEquationSeparate = 136,
    BlendColor = 137,
    ColorMask = 138,
    FrontFace = 139,
    StencilFuncSeparate = 140,
    StencilOpSeparate = 141,
    StencilMaskSeparate = 142,
    ClearStencil = 143,
    LineWidth = 144,
    TexStorage3D = 146,
    TexSubImage3D = 147,
    FramebufferTextureLayer = 148,
    /// compressedTexSubImage2D(target, level, x, y, width, height, format, bytes).
    CompressedTexSubImage2D = 149,
}

/// A command argument as a word.
trait Word {
    fn word(self) -> u32;
}
impl Word for u32 {
    fn word(self) -> u32 {
        self
    }
}
impl Word for i32 {
    fn word(self) -> u32 {
        self as u32
    }
}
impl Word for f32 {
    fn word(self) -> u32 {
        self.to_bits()
    }
}
impl Word for bool {
    fn word(self) -> u32 {
        self as u32
    }
}
impl Word for Handle {
    fn word(self) -> u32 {
        self.0.get()
    }
}
impl Word for Option<Handle> {
    fn word(self) -> u32 {
        self.map_or(0, |h| h.0.get())
    }
}
impl Word for Option<&Handle> {
    fn word(self) -> u32 {
        self.copied().word()
    }
}

/// Set while the page runs a buffer, one flag per buffer (see Host::run_gl).
static BUSY: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// Wait, giving other threads their turns, until the page is done with every buffer sent (see
/// d3d9's wgpu/rec.rs `wait_idle`); for callers that hold no locks.
pub fn wait_idle() {
    if BUSY
        .iter()
        .any(|b| b.load(std::sync::atomic::Ordering::Acquire) != 0)
    {
        crate::gil::blocking(|| {
            for b in &BUSY {
                host::host().wait_gl(b);
            }
        });
    }
}

/// A buffer this big goes to the page before the frame ends (a level's textures, uploaded in
/// one frame), so buffers stay small: wasm memory never shrinks.
const SEND_BYTES: usize = 4 << 20;

pub struct Gl {
    /// The commands being recorded, and the buffer sent before them (which the page may still be
    /// running); `slot` is the BUSY flag of the one being recorded.
    cmds: RefCell<Vec<u32>>,
    sent: RefCell<Vec<u32>>,
    slot: Cell<usize>,
    /// The last handle given out.
    handles: Cell<u32>,
    /// THESEUS_GL_STATS: frames, command bytes and nanoseconds spent waiting for the page.
    stats: Option<Cell<(u32, u64, u64)>>,
    /// The WebGL extensions the page found (THESEUS_WEBGL_EXT, comma-separated: web/host.ts
    /// probes a context before the program starts, since queries here never ask the page).
    extensions: std::collections::HashSet<String>,
}

/// Commands with only word arguments: the method, its opcode and its arguments.
macro_rules! calls {
    ($($name:ident = $op:ident($($arg:ident: $ty:ty),*);)*) => {
        impl Gl {
            $(pub unsafe fn $name(&self, $($arg: $ty),*) {
                self.call(Op::$op, &[$($arg.word()),*]);
            })*
        }
    };
}

impl Gl {
    /// A context drawing to the canvas (sized with `resize_canvas`).
    pub fn new() -> Self {
        Gl {
            cmds: RefCell::new(Vec::new()),
            sent: RefCell::new(Vec::new()),
            slot: Cell::new(0),
            handles: Cell::new(0),
            stats: host::env_var("THESEUS_GL_STATS").map(|_| Cell::new((0, 0, 0))),
            extensions: host::env_var("THESEUS_WEBGL_EXT")
                .unwrap_or_default()
                .split(',')
                .filter(|e| !e.is_empty())
                .map(String::from)
                .collect(),
        }
    }

    fn call(&self, op: Op, args: &[u32]) {
        let mut cmds = self.cmds.borrow_mut();
        cmds.push(op as u32);
        cmds.extend_from_slice(args);
    }

    /// A command with bytes after its arguments (None: no bytes, unlike empty ones).
    fn call_bytes(&self, op: Op, args: &[u32], bytes: Option<&[u8]>) {
        let size = {
            let mut cmds = self.cmds.borrow_mut();
            cmds.push(op as u32);
            cmds.extend_from_slice(args);
            match bytes {
                None => cmds.push(u32::MAX),
                Some(bytes) => {
                    cmds.push(bytes.len() as u32);
                    let at = cmds.len();
                    cmds.resize(at + bytes.len().div_ceil(4), 0);
                    // Safety: the words just added hold at least bytes.len() bytes.
                    unsafe {
                        let dst = cmds.as_mut_ptr().add(at) as *mut u8;
                        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
                    }
                }
            }
            cmds.len() * 4
        };
        if size >= SEND_BYTES {
            self.send(false);
        }
    }

    fn handle(&self) -> Handle {
        let h = self.handles.get() + 1;
        self.handles.set(h);
        Handle(NonZeroU32::new(h).unwrap())
    }

    /// A new object: the command names it (its first argument).
    fn create(&self, op: Op, args: &[u32]) -> Handle {
        let h = self.handle();
        let mut cmds = self.cmds.borrow_mut();
        cmds.extend([op as u32, h.word()]);
        cmds.extend_from_slice(args);
        h
    }

    /// Have the page run what is recorded (`frame`: a whole frame), and go on recording in the
    /// other buffer once the page is done with it.
    fn send(&self, frame: bool) {
        let slot = self.slot.get();
        let bytes = {
            let cmds = self.cmds.borrow();
            host::host().run_gl(&cmds, &BUSY[slot], frame);
            cmds.len() * 4
        };
        let start = self.stats.as_ref().map(|_| host::host().time_ns());
        host::host().wait_gl(&BUSY[slot ^ 1]);
        self.slot.set(slot ^ 1);
        self.sent.swap(&self.cmds);
        self.cmds.borrow_mut().clear();
        if let (Some(stats), Some(start)) = (&self.stats, start) {
            let (frames, total, waited) = stats.get();
            let waited = waited + (host::host().time_ns() - start);
            let total = total + bytes as u64;
            let frames = frames + frame as u32;
            if frames == 100 {
                log::info!(
                    "WebGL: per frame: {} KB of commands, {:.2} ms waiting for the page",
                    total / 100 / 1024,
                    waited as f64 / 100. / 1e6
                );
                stats.set((0, 0, 0));
            } else {
                stats.set((frames, total, waited));
            }
        }
    }

    /// The frame drawn into `fbo` is done: the page shows it.
    pub fn present(&self, fbo: Framebuffer, width: u32, height: u32) {
        self.call(Op::Present, &[fbo.word(), width, height]);
        self.send(true);
    }

    /// Size the page's canvas for frames of this size, drawn at `scale` times the program's
    /// (which the page needs for input positions, in the program's pixels).
    pub fn resize_canvas(&self, width: u32, height: u32, scale: u32) {
        self.call(Op::Canvas, &[width, height, scale]);
    }

    // ---- glow's HasContext, as far as render.rs uses it.

    pub unsafe fn create_program(&self) -> Result<Program, String> {
        Ok(self.create(Op::CreateProgram, &[]))
    }

    pub unsafe fn create_shader(&self, kind: u32) -> Result<Shader, String> {
        Ok(self.create(Op::CreateShader, &[kind]))
    }

    pub unsafe fn shader_source(&self, shader: Shader, source: &str) {
        self.call_bytes(Op::ShaderSource, &[shader.word()], Some(source.as_bytes()));
    }

    /// The page checks (and logs failures).
    pub unsafe fn get_shader_compile_status(&self, _shader: Shader) -> bool {
        true
    }

    pub unsafe fn get_shader_info_log(&self, _shader: Shader) -> String {
        String::new()
    }

    pub unsafe fn bind_attrib_location(&self, program: Program, index: u32, name: &str) {
        self.call_bytes(
            Op::BindAttribLocation,
            &[program.word(), index],
            Some(name.as_bytes()),
        );
    }

    /// The page checks (and logs failures).
    pub unsafe fn get_program_link_status(&self, _program: Program) -> bool {
        true
    }

    pub unsafe fn get_program_info_log(&self, _program: Program) -> String {
        String::new()
    }

    pub unsafe fn get_uniform_location(
        &self,
        program: Program,
        name: &str,
    ) -> Option<UniformLocation> {
        let h = self.handle();
        self.call_bytes(
            Op::GetUniformLocation,
            &[h.word(), program.word()],
            Some(name.as_bytes()),
        );
        Some(h)
    }

    pub unsafe fn create_vertex_array(&self) -> Result<VertexArray, String> {
        Ok(self.create(Op::CreateVertexArray, &[]))
    }

    pub unsafe fn create_buffer(&self) -> Result<Buffer, String> {
        Ok(self.create(Op::CreateBuffer, &[]))
    }

    pub unsafe fn buffer_data_u8_slice(&self, target: u32, data: &[u8], usage: u32) {
        self.call_bytes(Op::BufferData, &[target, usage], Some(data));
    }

    pub unsafe fn create_framebuffer(&self) -> Result<Framebuffer, String> {
        Ok(self.create(Op::CreateFramebuffer, &[]))
    }

    pub unsafe fn create_renderbuffer(&self) -> Result<Renderbuffer, String> {
        Ok(self.create(Op::CreateRenderbuffer, &[]))
    }

    pub unsafe fn create_texture(&self) -> Result<Texture, String> {
        Ok(self.create(Op::CreateTexture, &[]))
    }

    pub unsafe fn tex_image_2d(
        &self,
        target: u32,
        level: i32,
        internal_format: i32,
        width: i32,
        height: i32,
        border: i32,
        format: u32,
        ty: u32,
        pixels: glow::PixelUnpackData,
    ) {
        let glow::PixelUnpackData::Slice(data) = pixels else {
            no_pixel_buffer("tex_image_2d");
            return;
        };
        let args = [
            target,
            level.word(),
            internal_format.word(),
            width.word(),
            height.word(),
            border.word(),
            format,
            ty,
        ];
        self.call_bytes(Op::TexImage2D, &args, data);
    }

    pub unsafe fn tex_sub_image_2d(
        &self,
        target: u32,
        level: i32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        format: u32,
        ty: u32,
        pixels: glow::PixelUnpackData,
    ) {
        let glow::PixelUnpackData::Slice(data) = pixels else {
            no_pixel_buffer("tex_sub_image_2d");
            return;
        };
        let args = [
            target,
            level.word(),
            x.word(),
            y.word(),
            width.word(),
            height.word(),
            format,
            ty,
        ];
        self.call_bytes(Op::TexSubImage2D, &args, data);
    }

    /// As glow's (the page enables the S3TC extension at CoreProfile).
    pub fn supported_extensions(&self) -> &std::collections::HashSet<String> {
        &self.extensions
    }

    pub unsafe fn compressed_tex_sub_image_2d(
        &self,
        target: u32,
        level: i32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        format: u32,
        pixels: glow::CompressedPixelUnpackData,
    ) {
        let glow::CompressedPixelUnpackData::Slice(data) = pixels else {
            no_pixel_buffer("compressed_tex_sub_image_2d");
            return;
        };
        let args = [
            target,
            level.word(),
            x.word(),
            y.word(),
            width.word(),
            height.word(),
            format,
        ];
        self.call_bytes(Op::CompressedTexSubImage2D, &args, Some(data));
    }

    pub unsafe fn uniform_matrix_4_f32_slice(
        &self,
        location: Option<&UniformLocation>,
        transpose: bool,
        v: &[f32],
    ) {
        let mut cmds = self.cmds.borrow_mut();
        cmds.extend([
            Op::UniformMatrix4fv as u32,
            location.word(),
            transpose.word(),
        ]);
        cmds.extend(v[..16].iter().map(|f| f.to_bits()));
    }

    /// The page runs everything recorded so far and writes the pixels to `pixels`: this waits
    /// for it.
    pub unsafe fn read_pixels(
        &self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        format: u32,
        ty: u32,
        pixels: glow::PixelPackData,
    ) {
        let glow::PixelPackData::Slice(Some(out)) = pixels else {
            no_pixel_buffer("read_pixels");
            return;
        };
        let args = [
            x.word(),
            y.word(),
            width.word(),
            height.word(),
            format,
            ty,
            out.as_mut_ptr() as u32,
            out.len() as u32,
        ];
        self.call(Op::ReadPixels, &args);
        let slot = self.slot.get();
        self.send(false);
        host::host().wait_gl(&BUSY[slot]);
    }
}

calls! {
    compile_shader = CompileShader(shader: Shader);
    attach_shader = AttachShader(program: Program, shader: Shader);
    link_program = LinkProgram(program: Program);
    use_program = UseProgram(program: Option<Program>);
    bind_vertex_array = BindVertexArray(vao: Option<VertexArray>);
    bind_buffer = BindBuffer(target: u32, buffer: Option<Buffer>);
    enable_vertex_attrib_array = EnableVertexAttribArray(index: u32);
    vertex_attrib_pointer_f32 = VertexAttribPointer(
        index: u32, size: i32, ty: u32, normalized: bool, stride: i32, offset: i32);
    bind_framebuffer = BindFramebuffer(target: u32, fbo: Option<Framebuffer>);
    bind_renderbuffer = BindRenderbuffer(target: u32, rb: Option<Renderbuffer>);
    renderbuffer_storage = RenderbufferStorage(target: u32, format: u32, width: i32, height: i32);
    framebuffer_renderbuffer = FramebufferRenderbuffer(
        target: u32, attachment: u32, rb_target: u32, rb: Option<Renderbuffer>);
    delete_texture = DeleteTexture(texture: Texture);
    bind_texture = BindTexture(target: u32, texture: Option<Texture>);
    tex_parameter_i32 = TexParameteri(target: u32, pname: u32, value: i32);
    pixel_store_i32 = PixelStorei(pname: u32, value: i32);
    uniform_1_i32 = Uniform1i(location: Option<&UniformLocation>, x: i32);
    uniform_1_f32 = Uniform1f(location: Option<&UniformLocation>, x: f32);
    draw_arrays = DrawArrays(mode: u32, first: i32, count: i32);
    enable = Enable(cap: u32);
    disable = Disable(cap: u32);
    blend_func = BlendFunc(src: u32, dst: u32);
    depth_func = DepthFunc(func: u32);
    depth_mask = DepthMask(flag: bool);
    depth_range_f32 = DepthRange(near: f32, far: f32);
    polygon_offset = PolygonOffset(factor: f32, units: f32);
    viewport = Viewport(x: i32, y: i32, width: i32, height: i32);
    scissor = Scissor(x: i32, y: i32, width: i32, height: i32);
    cull_face = CullFace(mode: u32);
    clear_color = ClearColor(r: f32, g: f32, b: f32, a: f32);
    clear_depth_f32 = ClearDepth(depth: f32);
    clear = Clear(mask: u32);
    blit_framebuffer = BlitFramebuffer(
        src_x0: i32, src_y0: i32, src_x1: i32, src_y1: i32,
        dst_x0: i32, dst_y0: i32, dst_x1: i32, dst_y1: i32, mask: u32, filter: u32);
}

/// What the core-profile front (opengl32_core) uses beyond render.rs, with glow's names where
/// glow has the call.
impl Gl {
    pub fn core_profile(&self) {
        self.call(Op::CoreProfile, &[]);
    }

    pub unsafe fn create_sampler(&self) -> Result<Handle, String> {
        Ok(self.create(Op::CreateSampler, &[]))
    }

    pub unsafe fn buffer_sub_data_u8_slice(&self, target: u32, offset: i32, data: &[u8]) {
        self.call_bytes(Op::BufferSubData, &[target, offset.word()], Some(data));
    }

    pub unsafe fn draw_buffers(&self, buffers: &[u32]) {
        let mut args = vec![buffers.len() as u32];
        args.extend_from_slice(buffers);
        self.call(Op::DrawBuffers, &args);
    }

    fn clear_buffer(&self, kind: u32, buffer: u32, draw_buffer: u32, words: &[u32]) {
        let mut args = [kind, buffer, draw_buffer, 0, 0, 0, 0];
        for (a, w) in args[3..].iter_mut().zip(words) {
            *a = *w;
        }
        self.call(Op::ClearBuffer, &args);
    }

    pub unsafe fn clear_buffer_f32_slice(&self, buffer: u32, draw_buffer: u32, v: &[f32]) {
        let w: Vec<u32> = v.iter().map(|f| f.to_bits()).collect();
        self.clear_buffer(0, buffer, draw_buffer, &w);
    }

    pub unsafe fn clear_buffer_i32_slice(&self, buffer: u32, draw_buffer: u32, v: &[i32]) {
        let w: Vec<u32> = v.iter().map(|&i| i as u32).collect();
        self.clear_buffer(1, buffer, draw_buffer, &w);
    }

    pub unsafe fn clear_buffer_u32_slice(&self, buffer: u32, draw_buffer: u32, v: &[u32]) {
        self.clear_buffer(2, buffer, draw_buffer, v);
    }

    /// uniform{1,2,3,4}{f,i,ui}v and uniformMatrix{2,3,4}fv in one command: `kind` numbers them
    /// as opengl32_core's UniformKind does (and webgl.ts).
    pub fn uniform_words(
        &self,
        kind: u32,
        location: Option<&UniformLocation>,
        transpose: bool,
        words: &[u32],
    ) {
        let mut cmds = self.cmds.borrow_mut();
        cmds.extend([
            Op::Uniform as u32,
            kind,
            location.word(),
            transpose.word(),
            words.len() as u32,
        ]);
        cmds.extend_from_slice(words);
    }

    /// The page looks the block up by name (no round trip for its index).
    pub fn uniform_block_binding_by_name(&self, program: Program, name: &str, binding: u32) {
        self.call_bytes(
            Op::UniformBlockBinding,
            &[program.word(), binding],
            Some(name.as_bytes()),
        );
    }

    pub unsafe fn tex_storage_2d(
        &self,
        target: u32,
        levels: i32,
        internal_format: u32,
        width: i32,
        height: i32,
    ) {
        self.call(
            Op::TexStorage2D,
            &[
                target,
                levels.word(),
                internal_format,
                width.word(),
                height.word(),
            ],
        );
    }

    pub unsafe fn tex_storage_3d(
        &self,
        target: u32,
        levels: i32,
        internal_format: u32,
        width: i32,
        height: i32,
        depth: i32,
    ) {
        let args = [
            target,
            levels.word(),
            internal_format,
            width.word(),
            height.word(),
            depth.word(),
        ];
        self.call(Op::TexStorage3D, &args);
    }

    pub unsafe fn tex_sub_image_3d(
        &self,
        target: u32,
        level: i32,
        x: i32,
        y: i32,
        z: i32,
        width: i32,
        height: i32,
        depth: i32,
        format: u32,
        ty: u32,
        pixels: glow::PixelUnpackData,
    ) {
        let glow::PixelUnpackData::Slice(data) = pixels else {
            no_pixel_buffer("tex_sub_image_3d");
            return;
        };
        let args = [
            target,
            level.word(),
            x.word(),
            y.word(),
            z.word(),
            width.word(),
            height.word(),
            depth.word(),
            format,
            ty,
        ];
        self.call_bytes(Op::TexSubImage3D, &args, data);
    }
}

calls! {
    delete_buffer = DeleteBuffer(buffer: Buffer);
    buffer_data_size = BufferDataSize(target: u32, size: i32, usage: u32);
    bind_buffer_base = BindBufferBase(target: u32, index: u32, buffer: Option<Buffer>);
    bind_buffer_range = BindBufferRange(
        target: u32, index: u32, buffer: Option<Buffer>, offset: i32, size: i32);
    copy_buffer_sub_data = CopyBufferSubData(
        src_target: u32, dst_target: u32, src_offset: i32, dst_offset: i32, size: i32);
    delete_vertex_array = DeleteVertexArray(vao: VertexArray);
    disable_vertex_attrib_array = DisableVertexAttribArray(index: u32);
    vertex_attrib_pointer_i32 = VertexAttribIPointer(
        index: u32, size: i32, ty: u32, stride: i32, offset: i32);
    vertex_attrib_divisor = VertexAttribDivisor(index: u32, divisor: u32);
    active_texture = ActiveTexture(unit: u32);
    tex_parameter_f32 = TexParameterf(target: u32, pname: u32, value: f32);
    generate_mipmap = GenerateMipmap(target: u32);
    delete_sampler = DeleteSampler(sampler: Handle);
    bind_sampler = BindSampler(unit: u32, sampler: Option<Handle>);
    sampler_parameter_i32 = SamplerParameteri(sampler: Handle, pname: u32, value: i32);
    sampler_parameter_f32 = SamplerParameterf(sampler: Handle, pname: u32, value: f32);
    delete_framebuffer = DeleteFramebuffer(fbo: Framebuffer);
    framebuffer_texture_2d = FramebufferTexture2D(
        target: u32, attachment: u32, tex_target: u32, texture: Option<Texture>, level: i32);
    framebuffer_texture_layer = FramebufferTextureLayer(
        target: u32, attachment: u32, texture: Option<Texture>, level: i32, layer: i32);
    delete_renderbuffer = DeleteRenderbuffer(rb: Renderbuffer);
    read_buffer = ReadBuffer(src: u32);
    clear_buffer_depth_stencil = ClearBufferfi(buffer: u32, draw_buffer: u32, depth: f32, stencil: i32);
    delete_shader = DeleteShader(shader: Shader);
    delete_program = DeleteProgram(program: Program);
    detach_shader = DetachShader(program: Program, shader: Shader);
    draw_elements = DrawElements(mode: u32, count: i32, ty: u32, offset: i32);
    draw_arrays_instanced = DrawArraysInstanced(mode: u32, first: i32, count: i32, instances: i32);
    draw_elements_instanced = DrawElementsInstanced(
        mode: u32, count: i32, ty: u32, offset: i32, instances: i32);
    blend_func_separate = BlendFuncSeparate(src_rgb: u32, dst_rgb: u32, src_a: u32, dst_a: u32);
    blend_equation_separate = BlendEquationSeparate(rgb: u32, alpha: u32);
    blend_color = BlendColor(r: f32, g: f32, b: f32, a: f32);
    color_mask = ColorMask(r: bool, g: bool, b: bool, a: bool);
    front_face = FrontFace(mode: u32);
    stencil_func_separate = StencilFuncSeparate(face: u32, func: u32, reference: i32, mask: u32);
    stencil_op_separate = StencilOpSeparate(face: u32, fail: u32, zfail: u32, zpass: u32);
    stencil_mask_separate = StencilMaskSeparate(face: u32, mask: u32);
    clear_stencil = ClearStencil(s: i32);
    line_width = LineWidth(width: f32);
}
