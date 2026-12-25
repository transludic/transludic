//! The device's rendering backend, chosen once: GL (backend.rs: GLES 3 natively, WebGL 2 in the
//! browser) or WebGPU (wgpu/: the page's WebGPU, or natively webgpu/native.rs on desktop GL).
//! mod.rs calls the functions here as `backend::...`; each goes to the backend `selected` picks.
//!
//! THESEUS_D3D9_BACKEND=webgpu|gl. The page sets it (web/host.ts: webgpu where navigator.gpu gives
//! an adapter, unless ?d3d9=gl); natively GL unless THESEUS_D3D9_BACKEND=webgpu.

use super::State;
use super::glbackend as gl;
use super::wgpu;
use runtime::Context;

pub use gl::{Draw, Element, Frame, decl_elements, fvf_elements, rs, ss, tss};

/// What a rendering backend does for the device (the entry points mod.rs calls, with the device
/// state locked unless said otherwise).
pub trait Backend {
    fn init(thread: u32, width: u32, height: u32);
    /// After a lost device (mod.rs rebuild_backend): drop the backend, whose objects the lost
    /// device held, and make it again (`init`) on the page's new device or context.
    fn recreate(thread: u32, width: u32, height: u32);
    /// Wait until the page is done with every command buffer sent (no lock held).
    fn wait_idle();
    fn forget(this: u32);
    fn draw(ctx: &Context, st: &mut State, d: &Draw);
    fn clear(ctx: &Context, st: &mut State, rects: &[[i32; 4]], flags: u32, c: u32, z: f32, s: u32);
    fn color_fill(
        ctx: &Context,
        st: &mut State,
        surface: u32,
        rect: Option<[i32; 4]>,
        c: u32,
    ) -> bool;
    #[allow(clippy::too_many_arguments)]
    fn stretch_rect(
        ctx: &Context,
        st: &mut State,
        src: u32,
        src_rect: Option<[i32; 4]>,
        dst: u32,
        dst_rect: Option<[i32; 4]>,
        filter: u32,
    );
    /// Generate an AUTOGENMIPMAP texture's levels 1.. from level 0 (Object::gen_levels).
    fn gen_mips(ctx: &Context, st: &mut State, tex: u32);
    fn read_rgba(ctx: &Context, st: &mut State, surface: u32) -> Option<Vec<u8>>;
    fn read_back(ctx: &mut Context, st: &mut State, surface: u32, into: u32);
    fn present(ctx: &mut Context, st: &mut State, backbuffer: u32) -> Frame;
    /// Rotate backing textures across a multi-backbuffer swapchain on Present.
    fn rotate_surfaces(ctx: &Context, st: &mut State, surfaces: &[u32]);
    /// Show what `present` returned (no lock held).
    fn show(ctx: &mut Context, frame: Frame);
    /// The screen's palette (a P8 primary's, ddraw SetPalette on the primary) and the objects
    /// it converts: the primary and its back buffers. Wine keeps it apart from texture palettes
    /// (wined3d_swapchain_set_palette vs. a texture's own; issue 503).
    fn set_palette(entries: &[[u8; 4]; 256]);
    fn set_screen_palette(entries: &[[u8; 4]; 256], screen: &[u32]);
    fn dump_surface(ctx: &Context, st: &mut State, surface: u32, label: &str);
    fn dump_unlocked(ctx: &Context, st: &State, surface: u32);
}

pub struct Gl;
impl Backend for Gl {
    fn init(thread: u32, width: u32, height: u32) {
        gl::init(thread, width, height)
    }
    fn recreate(thread: u32, width: u32, height: u32) {
        gl::recreate(thread, width, height)
    }
    fn wait_idle() {
        #[cfg(target_family = "wasm")]
        crate::opengl32::remote::wait_idle();
    }
    fn forget(this: u32) {
        gl::forget(this)
    }
    fn draw(ctx: &Context, st: &mut State, d: &Draw) {
        gl::draw(ctx, st, d)
    }
    fn clear(
        ctx: &Context,
        st: &mut State,
        rects: &[[i32; 4]],
        flags: u32,
        c: u32,
        z: f32,
        s: u32,
    ) {
        gl::clear(ctx, st, rects, flags, c, z, s)
    }
    fn color_fill(
        ctx: &Context,
        st: &mut State,
        surface: u32,
        rect: Option<[i32; 4]>,
        c: u32,
    ) -> bool {
        gl::color_fill(ctx, st, surface, rect, c)
    }
    fn stretch_rect(
        ctx: &Context,
        st: &mut State,
        src: u32,
        src_rect: Option<[i32; 4]>,
        dst: u32,
        dst_rect: Option<[i32; 4]>,
        filter: u32,
    ) {
        gl::stretch_rect(ctx, st, src, src_rect, dst, dst_rect, filter)
    }
    fn gen_mips(ctx: &Context, st: &mut State, tex: u32) {
        gl::gen_mips(ctx, st, tex)
    }
    fn read_rgba(ctx: &Context, st: &mut State, surface: u32) -> Option<Vec<u8>> {
        gl::read_rgba(ctx, st, surface)
    }
    fn read_back(ctx: &mut Context, st: &mut State, surface: u32, into: u32) {
        gl::read_back(ctx, st, surface, into)
    }
    fn present(ctx: &mut Context, st: &mut State, backbuffer: u32) -> Frame {
        gl::present(ctx, st, backbuffer)
    }
    fn rotate_surfaces(ctx: &Context, st: &mut State, surfaces: &[u32]) {
        gl::rotate_surfaces(ctx, st, surfaces)
    }
    fn show(ctx: &mut Context, frame: Frame) {
        gl::show(ctx, frame)
    }
    fn set_palette(entries: &[[u8; 4]; 256]) {
        gl::set_palette(entries)
    }
    fn set_screen_palette(entries: &[[u8; 4]; 256], screen: &[u32]) {
        gl::set_screen_palette(entries, screen)
    }
    fn dump_surface(ctx: &Context, st: &mut State, surface: u32, label: &str) {
        gl::dump_surface(ctx, st, surface, label)
    }
    fn dump_unlocked(ctx: &Context, st: &State, surface: u32) {
        gl::dump_unlocked(ctx, st, surface)
    }
}

/// Whether the device renders with WebGPU (decided at the first call).
pub fn webgpu() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        // Natively too when asked: the native player runs the commands (webgpu/native.rs).
        let on = host::env_var("THESEUS_D3D9_BACKEND").as_deref() == Some("webgpu");
        log::info!("d3d9: {} backend", if on { "WebGPU" } else { "GL" });
        on
    })
}

macro_rules! dispatch {
    ($($name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {
        $(pub fn $name($($arg: $ty),*) $(-> $ret)? {
            // THESEUS_D3D9_TIMING: the entry point's time, or for GL work timed inside its
            // render-thread job only the hand-off (timing.rs entry_span).
            let _span = if super::timing::on() {
                super::timing::entry_span(stringify!($name), webgpu())
            } else {
                None
            };
            if webgpu() {
                <wgpu::WebGpu as Backend>::$name($($arg),*)
            } else {
                <Gl as Backend>::$name($($arg),*)
            }
        })*
    };
}

dispatch! {
    init(thread: u32, width: u32, height: u32);
    recreate(thread: u32, width: u32, height: u32);
    wait_idle();
    forget(this: u32);
    draw(ctx: &Context, st: &mut State, d: &Draw);
    clear(ctx: &Context, st: &mut State, rects: &[[i32; 4]], flags: u32, c: u32, z: f32, s: u32);
    color_fill(ctx: &Context, st: &mut State, surface: u32, rect: Option<[i32; 4]>, c: u32) -> bool;
    stretch_rect(ctx: &Context, st: &mut State, src: u32, src_rect: Option<[i32; 4]>, dst: u32, dst_rect: Option<[i32; 4]>, filter: u32);
    gen_mips(ctx: &Context, st: &mut State, tex: u32);
    read_rgba(ctx: &Context, st: &mut State, surface: u32) -> Option<Vec<u8>>;
    read_back(ctx: &mut Context, st: &mut State, surface: u32, into: u32);
    present(ctx: &mut Context, st: &mut State, backbuffer: u32) -> Frame;
    rotate_surfaces(ctx: &Context, st: &mut State, surfaces: &[u32]);
    show(ctx: &mut Context, frame: Frame);
    set_palette(entries: &[[u8; 4]; 256]);
    set_screen_palette(entries: &[[u8; 4]; 256], screen: &[u32]);
    dump_surface(ctx: &Context, st: &mut State, surface: u32, label: &str);
    dump_unlocked(ctx: &Context, st: &State, surface: u32);
}

/// A depth surface written from 24-bit values and 8-bit stencil (read_depth's layout; None: the
/// GPU's stencil kept): the GL backend only (gl::write_depth); WebGPU answers false.
pub fn write_depth(
    ctx: &Context,
    st: &mut State,
    surface: u32,
    depth: &[u32],
    stencil: Option<&[u8]>,
) -> bool {
    if webgpu() {
        crate::faked::faked!(
            "d3d9",
            "WebGPU: a depth surface isn't written from the CPU (depth24plus takes no copies in)"
        );
        return false;
    }
    gl::write_depth(ctx, st, surface, depth, stencil)
}

/// A depth surface read back as 24-bit values (0 for depth 0.0, 0xffffff for 1.0), row by row
/// as read_back reads colour: the GL backend only (gl::read_depth); WebGPU answers None.
pub fn read_depth(ctx: &Context, st: &mut State, surface: u32) -> Option<Vec<u32>> {
    if webgpu() {
        crate::faked::faked!(
            "d3d9",
            "WebGPU: a depth surface isn't read back (depth24plus can't be copied out; GL reads it through a shader)"
        );
        return None;
    }
    gl::read_depth(ctx, st, surface)
}
