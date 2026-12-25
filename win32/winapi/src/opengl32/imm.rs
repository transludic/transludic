//! The GL 1.x immediate-mode variants (GL 1.1 spec 2.7, "Vertex Specification"): every
//! glVertex, glTexCoord, glColor, glNormal and glIndex form becomes its canonical command
//! (glVertex4f, glTexCoord4f, glColor4f, glNormal3f, glIndexf), which records it in a display
//! list and hands it to the front end in use. Missing components take 2.7's defaults (z 0, w 1;
//! t 0, r 0, q 1; alpha 1). Integer colors and normals are converted by table 2.6 (Mesa:
//! main/macros.h BYTE_TO_FLOAT and friends); vertex and texture coordinates and indices are
//! not normalized. Pointer forms read the components in order from the program's memory.

use super::front::*;
use super::list;
use crate::Context;

/// Table 2.6, GLubyte: c / (2^8 - 1).
pub fn ub(c: u32) -> f32 {
    (c & 0xff) as f32 / 255.
}

fn nub(c: u32) -> f32 {
    ub(c)
}

/// Table 2.6, GLbyte: (2c + 1) / (2^8 - 1).
fn nb(c: u32) -> f32 {
    (2. * (c as u8 as i8) as f32 + 1.) / 255.
}

/// Table 2.6, GLushort: c / (2^16 - 1).
fn nus(c: u32) -> f32 {
    (c & 0xffff) as f32 / 65535.
}

/// Table 2.6, GLshort: (2c + 1) / (2^16 - 1).
fn ns(c: u32) -> f32 {
    (2. * (c as u16 as i16) as f32 + 1.) / 65535.
}

/// Table 2.6, GLuint: c / (2^32 - 1).
fn nui(c: u32) -> f32 {
    (c as f64 / 4294967295.) as f32
}

/// Table 2.6, GLint: (2c + 1) / (2^32 - 1).
fn ni(c: u32) -> f32 {
    ((2. * (c as i32) as f64 + 1.) / 4294967295.) as f32
}

/// glIndexf, which every glIndex variant becomes. The current color index (2.7) is state only
/// in RGBA mode, the only mode Theseus' pixel formats have (2.13.9: indices color nothing
/// there), so it is kept for glGet(GL_CURRENT_INDEX).
#[win32_derive::dllexport(nolock)]
pub fn glIndexf(_ctx: &mut Context, c: f32) {
    if crate::gl::active() {
        // The compatibility front keeps no index: registered, never silent.
        crate::faked::faked!(
            "opengl32",
            "glIndex on the compatibility front: index not kept"
        );
        return;
    }
    if list::save(move |x| glIndexf(x, c)) {
        return;
    }
    set_index(c);
}

/// glEdgeFlag (2.6.2): whether the vertices that follow start boundary edges. Only polygons
/// drawn as lines or points use it, and glPolygonMode is a registered gap on the GL 1.x front:
/// the flag is kept for glGet(GL_EDGE_FLAG).
#[win32_derive::dllexport(nolock)]
pub fn glEdgeFlag(_ctx: &mut Context, flag: u32) {
    if crate::gl::active() {
        crate::faked::faked!("opengl32", "glEdgeFlag on the compatibility front: ignored");
        return;
    }
    if list::save(move |x| glEdgeFlag(x, flag)) {
        return;
    }
    set_edge_flag(flag as u8 != 0);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(EdgeFlagv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glEdgeFlagv(ctx: &mut Context, v: u32) {
    let flag = ctx.memory.read::<u8>(v) as u32;
    glEdgeFlag(ctx, flag);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3b) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3b(ctx: &mut Context, red: u32, green: u32, blue: u32) {
    glColor4f(ctx, nb(red), nb(green), nb(blue), 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3bv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3bv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u8>(v) as u32;
    let green = ctx.memory.read::<u8>(v.wrapping_add(1)) as u32;
    let blue = ctx.memory.read::<u8>(v.wrapping_add(2)) as u32;
    glColor3b(ctx, red, green, blue);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3d) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3d(ctx: &mut Context, red: f64, green: f64, blue: f64) {
    glColor4f(ctx, red as f32, green as f32, blue as f32, 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3dv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3dv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<f64>(v);
    let green = ctx.memory.read::<f64>(v.wrapping_add(8));
    let blue = ctx.memory.read::<f64>(v.wrapping_add(16));
    glColor3d(ctx, red, green, blue);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3i) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3i(ctx: &mut Context, red: u32, green: u32, blue: u32) {
    glColor4f(ctx, ni(red), ni(green), ni(blue), 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3iv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3iv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u32>(v);
    let green = ctx.memory.read::<u32>(v.wrapping_add(4));
    let blue = ctx.memory.read::<u32>(v.wrapping_add(8));
    glColor3i(ctx, red, green, blue);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3s) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3s(ctx: &mut Context, red: u32, green: u32, blue: u32) {
    glColor4f(ctx, ns(red), ns(green), ns(blue), 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3sv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3sv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u16>(v) as u32;
    let green = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let blue = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    glColor3s(ctx, red, green, blue);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3ub) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3ub(ctx: &mut Context, red: u32, green: u32, blue: u32) {
    glColor4f(ctx, nub(red), nub(green), nub(blue), 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3ubv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3ubv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u8>(v) as u32;
    let green = ctx.memory.read::<u8>(v.wrapping_add(1)) as u32;
    let blue = ctx.memory.read::<u8>(v.wrapping_add(2)) as u32;
    glColor3ub(ctx, red, green, blue);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3ui) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3ui(ctx: &mut Context, red: u32, green: u32, blue: u32) {
    glColor4f(ctx, nui(red), nui(green), nui(blue), 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3uiv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3uiv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u32>(v);
    let green = ctx.memory.read::<u32>(v.wrapping_add(4));
    let blue = ctx.memory.read::<u32>(v.wrapping_add(8));
    glColor3ui(ctx, red, green, blue);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3us) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3us(ctx: &mut Context, red: u32, green: u32, blue: u32) {
    glColor4f(ctx, nus(red), nus(green), nus(blue), 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3usv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3usv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u16>(v) as u32;
    let green = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let blue = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    glColor3us(ctx, red, green, blue);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4b) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4b(ctx: &mut Context, red: u32, green: u32, blue: u32, alpha: u32) {
    glColor4f(ctx, nb(red), nb(green), nb(blue), nb(alpha));
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4bv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4bv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u8>(v) as u32;
    let green = ctx.memory.read::<u8>(v.wrapping_add(1)) as u32;
    let blue = ctx.memory.read::<u8>(v.wrapping_add(2)) as u32;
    let alpha = ctx.memory.read::<u8>(v.wrapping_add(3)) as u32;
    glColor4b(ctx, red, green, blue, alpha);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4d) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4d(ctx: &mut Context, red: f64, green: f64, blue: f64, alpha: f64) {
    glColor4f(ctx, red as f32, green as f32, blue as f32, alpha as f32);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4dv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4dv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<f64>(v);
    let green = ctx.memory.read::<f64>(v.wrapping_add(8));
    let blue = ctx.memory.read::<f64>(v.wrapping_add(16));
    let alpha = ctx.memory.read::<f64>(v.wrapping_add(24));
    glColor4d(ctx, red, green, blue, alpha);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4i) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4i(ctx: &mut Context, red: u32, green: u32, blue: u32, alpha: u32) {
    glColor4f(ctx, ni(red), ni(green), ni(blue), ni(alpha));
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4iv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4iv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u32>(v);
    let green = ctx.memory.read::<u32>(v.wrapping_add(4));
    let blue = ctx.memory.read::<u32>(v.wrapping_add(8));
    let alpha = ctx.memory.read::<u32>(v.wrapping_add(12));
    glColor4i(ctx, red, green, blue, alpha);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4s) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4s(ctx: &mut Context, red: u32, green: u32, blue: u32, alpha: u32) {
    glColor4f(ctx, ns(red), ns(green), ns(blue), ns(alpha));
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4sv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4sv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u16>(v) as u32;
    let green = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let blue = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    let alpha = ctx.memory.read::<u16>(v.wrapping_add(6)) as u32;
    glColor4s(ctx, red, green, blue, alpha);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4ui) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4ui(ctx: &mut Context, red: u32, green: u32, blue: u32, alpha: u32) {
    glColor4f(ctx, nui(red), nui(green), nui(blue), nui(alpha));
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4uiv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4uiv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u32>(v);
    let green = ctx.memory.read::<u32>(v.wrapping_add(4));
    let blue = ctx.memory.read::<u32>(v.wrapping_add(8));
    let alpha = ctx.memory.read::<u32>(v.wrapping_add(12));
    glColor4ui(ctx, red, green, blue, alpha);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4us) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4us(ctx: &mut Context, red: u32, green: u32, blue: u32, alpha: u32) {
    glColor4f(ctx, nus(red), nus(green), nus(blue), nus(alpha));
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4usv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4usv(ctx: &mut Context, v: u32) {
    let red = ctx.memory.read::<u16>(v) as u32;
    let green = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let blue = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    let alpha = ctx.memory.read::<u16>(v.wrapping_add(6)) as u32;
    glColor4us(ctx, red, green, blue, alpha);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex2d) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex2d(ctx: &mut Context, x: f64, y: f64) {
    glVertex4f(ctx, x as f32, y as f32, 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex2dv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex2dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    let y = ctx.memory.read::<f64>(v.wrapping_add(8));
    glVertex2d(ctx, x, y);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex2fv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex2fv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f32>(v);
    let y = ctx.memory.read::<f32>(v.wrapping_add(4));
    glVertex2f(ctx, x, y);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex2i) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex2i(ctx: &mut Context, x: u32, y: u32) {
    glVertex4f(ctx, x as i32 as f32, y as i32 as f32, 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex2iv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex2iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    let y = ctx.memory.read::<u32>(v.wrapping_add(4));
    glVertex2i(ctx, x, y);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex2s) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex2s(ctx: &mut Context, x: u32, y: u32) {
    glVertex4f(ctx, x as u16 as i16 as f32, y as u16 as i16 as f32, 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex2sv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex2sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    let y = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    glVertex2s(ctx, x, y);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex3d) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex3d(ctx: &mut Context, x: f64, y: f64, z: f64) {
    glVertex4f(ctx, x as f32, y as f32, z as f32, 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex3dv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex3dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    let y = ctx.memory.read::<f64>(v.wrapping_add(8));
    let z = ctx.memory.read::<f64>(v.wrapping_add(16));
    glVertex3d(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex3i) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex3i(ctx: &mut Context, x: u32, y: u32, z: u32) {
    glVertex4f(ctx, x as i32 as f32, y as i32 as f32, z as i32 as f32, 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex3iv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex3iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    let y = ctx.memory.read::<u32>(v.wrapping_add(4));
    let z = ctx.memory.read::<u32>(v.wrapping_add(8));
    glVertex3i(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex3s) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex3s(ctx: &mut Context, x: u32, y: u32, z: u32) {
    glVertex4f(
        ctx,
        x as u16 as i16 as f32,
        y as u16 as i16 as f32,
        z as u16 as i16 as f32,
        1.,
    );
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex3sv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex3sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    let y = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let z = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    glVertex3s(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex4d) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex4d(ctx: &mut Context, x: f64, y: f64, z: f64, w: f64) {
    glVertex4f(ctx, x as f32, y as f32, z as f32, w as f32);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex4dv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex4dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    let y = ctx.memory.read::<f64>(v.wrapping_add(8));
    let z = ctx.memory.read::<f64>(v.wrapping_add(16));
    let w = ctx.memory.read::<f64>(v.wrapping_add(24));
    glVertex4d(ctx, x, y, z, w);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex4fv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex4fv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f32>(v);
    let y = ctx.memory.read::<f32>(v.wrapping_add(4));
    let z = ctx.memory.read::<f32>(v.wrapping_add(8));
    let w = ctx.memory.read::<f32>(v.wrapping_add(12));
    glVertex4f(ctx, x, y, z, w);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex4i) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex4i(ctx: &mut Context, x: u32, y: u32, z: u32, w: u32) {
    glVertex4f(
        ctx,
        x as i32 as f32,
        y as i32 as f32,
        z as i32 as f32,
        w as i32 as f32,
    );
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex4iv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex4iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    let y = ctx.memory.read::<u32>(v.wrapping_add(4));
    let z = ctx.memory.read::<u32>(v.wrapping_add(8));
    let w = ctx.memory.read::<u32>(v.wrapping_add(12));
    glVertex4i(ctx, x, y, z, w);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex4s) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex4s(ctx: &mut Context, x: u32, y: u32, z: u32, w: u32) {
    glVertex4f(
        ctx,
        x as u16 as i16 as f32,
        y as u16 as i16 as f32,
        z as u16 as i16 as f32,
        w as u16 as i16 as f32,
    );
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex4sv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex4sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    let y = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let z = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    let w = ctx.memory.read::<u16>(v.wrapping_add(6)) as u32;
    glVertex4s(ctx, x, y, z, w);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord1d) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord1d(ctx: &mut Context, x: f64) {
    glTexCoord4f(ctx, x as f32, 0., 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord1dv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord1dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    glTexCoord1d(ctx, x);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord1f) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord1f(ctx: &mut Context, x: f32) {
    glTexCoord4f(ctx, x, 0., 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord1fv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord1fv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f32>(v);
    glTexCoord1f(ctx, x);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord1i) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord1i(ctx: &mut Context, x: u32) {
    glTexCoord4f(ctx, x as i32 as f32, 0., 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord1iv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord1iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    glTexCoord1i(ctx, x);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord1s) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord1s(ctx: &mut Context, x: u32) {
    glTexCoord4f(ctx, x as u16 as i16 as f32, 0., 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord1sv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord1sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    glTexCoord1s(ctx, x);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord2d) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord2d(ctx: &mut Context, x: f64, y: f64) {
    glTexCoord4f(ctx, x as f32, y as f32, 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord2dv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord2dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    let y = ctx.memory.read::<f64>(v.wrapping_add(8));
    glTexCoord2d(ctx, x, y);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord2i) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord2i(ctx: &mut Context, x: u32, y: u32) {
    glTexCoord4f(ctx, x as i32 as f32, y as i32 as f32, 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord2iv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord2iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    let y = ctx.memory.read::<u32>(v.wrapping_add(4));
    glTexCoord2i(ctx, x, y);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord2s) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord2s(ctx: &mut Context, x: u32, y: u32) {
    glTexCoord4f(ctx, x as u16 as i16 as f32, y as u16 as i16 as f32, 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord2sv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord2sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    let y = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    glTexCoord2s(ctx, x, y);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord3d) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord3d(ctx: &mut Context, x: f64, y: f64, z: f64) {
    glTexCoord4f(ctx, x as f32, y as f32, z as f32, 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord3dv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord3dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    let y = ctx.memory.read::<f64>(v.wrapping_add(8));
    let z = ctx.memory.read::<f64>(v.wrapping_add(16));
    glTexCoord3d(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord3f) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord3f(ctx: &mut Context, x: f32, y: f32, z: f32) {
    glTexCoord4f(ctx, x, y, z, 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord3fv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord3fv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f32>(v);
    let y = ctx.memory.read::<f32>(v.wrapping_add(4));
    let z = ctx.memory.read::<f32>(v.wrapping_add(8));
    glTexCoord3f(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord3i) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord3i(ctx: &mut Context, x: u32, y: u32, z: u32) {
    glTexCoord4f(ctx, x as i32 as f32, y as i32 as f32, z as i32 as f32, 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord3iv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord3iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    let y = ctx.memory.read::<u32>(v.wrapping_add(4));
    let z = ctx.memory.read::<u32>(v.wrapping_add(8));
    glTexCoord3i(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord3s) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord3s(ctx: &mut Context, x: u32, y: u32, z: u32) {
    glTexCoord4f(
        ctx,
        x as u16 as i16 as f32,
        y as u16 as i16 as f32,
        z as u16 as i16 as f32,
        1.,
    );
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord3sv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord3sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    let y = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let z = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    glTexCoord3s(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord4d) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord4d(ctx: &mut Context, x: f64, y: f64, z: f64, w: f64) {
    glTexCoord4f(ctx, x as f32, y as f32, z as f32, w as f32);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord4dv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord4dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    let y = ctx.memory.read::<f64>(v.wrapping_add(8));
    let z = ctx.memory.read::<f64>(v.wrapping_add(16));
    let w = ctx.memory.read::<f64>(v.wrapping_add(24));
    glTexCoord4d(ctx, x, y, z, w);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord4fv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord4fv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f32>(v);
    let y = ctx.memory.read::<f32>(v.wrapping_add(4));
    let z = ctx.memory.read::<f32>(v.wrapping_add(8));
    let w = ctx.memory.read::<f32>(v.wrapping_add(12));
    glTexCoord4f(ctx, x, y, z, w);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord4i) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord4i(ctx: &mut Context, x: u32, y: u32, z: u32, w: u32) {
    glTexCoord4f(
        ctx,
        x as i32 as f32,
        y as i32 as f32,
        z as i32 as f32,
        w as i32 as f32,
    );
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord4iv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord4iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    let y = ctx.memory.read::<u32>(v.wrapping_add(4));
    let z = ctx.memory.read::<u32>(v.wrapping_add(8));
    let w = ctx.memory.read::<u32>(v.wrapping_add(12));
    glTexCoord4i(ctx, x, y, z, w);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord4s) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord4s(ctx: &mut Context, x: u32, y: u32, z: u32, w: u32) {
    glTexCoord4f(
        ctx,
        x as u16 as i16 as f32,
        y as u16 as i16 as f32,
        z as u16 as i16 as f32,
        w as u16 as i16 as f32,
    );
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord4sv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord4sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    let y = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let z = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    let w = ctx.memory.read::<u16>(v.wrapping_add(6)) as u32;
    glTexCoord4s(ctx, x, y, z, w);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Normal3b) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glNormal3b(ctx: &mut Context, x: u32, y: u32, z: u32) {
    glNormal3f(ctx, nb(x), nb(y), nb(z));
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Normal3bv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glNormal3bv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u8>(v) as u32;
    let y = ctx.memory.read::<u8>(v.wrapping_add(1)) as u32;
    let z = ctx.memory.read::<u8>(v.wrapping_add(2)) as u32;
    glNormal3b(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Normal3d) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glNormal3d(ctx: &mut Context, x: f64, y: f64, z: f64) {
    glNormal3f(ctx, x as f32, y as f32, z as f32);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Normal3dv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glNormal3dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    let y = ctx.memory.read::<f64>(v.wrapping_add(8));
    let z = ctx.memory.read::<f64>(v.wrapping_add(16));
    glNormal3d(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Normal3fv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glNormal3fv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f32>(v);
    let y = ctx.memory.read::<f32>(v.wrapping_add(4));
    let z = ctx.memory.read::<f32>(v.wrapping_add(8));
    glNormal3f(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Normal3i) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glNormal3i(ctx: &mut Context, x: u32, y: u32, z: u32) {
    glNormal3f(ctx, ni(x), ni(y), ni(z));
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Normal3iv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glNormal3iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    let y = ctx.memory.read::<u32>(v.wrapping_add(4));
    let z = ctx.memory.read::<u32>(v.wrapping_add(8));
    glNormal3i(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Normal3s) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glNormal3s(ctx: &mut Context, x: u32, y: u32, z: u32) {
    glNormal3f(ctx, ns(x), ns(y), ns(z));
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Normal3sv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glNormal3sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    let y = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let z = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    glNormal3s(ctx, x, y, z);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Indexd) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glIndexd(ctx: &mut Context, c: f64) {
    glIndexf(ctx, c as f32);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Indexdv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glIndexdv(ctx: &mut Context, v: u32) {
    let c = ctx.memory.read::<f64>(v);
    glIndexd(ctx, c);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Indexfv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glIndexfv(ctx: &mut Context, v: u32) {
    let c = ctx.memory.read::<f32>(v);
    glIndexf(ctx, c);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Indexi) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glIndexi(ctx: &mut Context, c: u32) {
    glIndexf(ctx, c as i32 as f32);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Indexiv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glIndexiv(ctx: &mut Context, v: u32) {
    let c = ctx.memory.read::<u32>(v);
    glIndexi(ctx, c);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Indexs) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glIndexs(ctx: &mut Context, c: u32) {
    glIndexf(ctx, c as u16 as i16 as f32);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Indexsv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glIndexsv(ctx: &mut Context, v: u32) {
    let c = ctx.memory.read::<u16>(v) as u32;
    glIndexs(ctx, c);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Indexub) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glIndexub(ctx: &mut Context, c: u32) {
    glIndexf(ctx, c as u8 as f32);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Indexubv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glIndexubv(ctx: &mut Context, v: u32) {
    let c = ctx.memory.read::<u8>(v) as u32;
    glIndexub(ctx, c);
}

// ---- Display lists (GL 1.1 spec 5.4; the state and rules are list.rs). The compatibility
// front has none: there they stay unimplemented (registered).

// Mesa: mesa/main/dlist.c _mesa_NewList
#[win32_derive::dllexport(nolock)]
pub fn glNewList(_ctx: &mut Context, name: u32, mode: u32) {
    if crate::gl::active() {
        crate::unimplemented_call!("opengl32!glNewList", 0u32, name, mode);
        return;
    }
    list::new_list(name, mode);
}

// Mesa: mesa/main/dlist.c _mesa_EndList
#[win32_derive::dllexport(nolock)]
pub fn glEndList(_ctx: &mut Context) {
    if crate::gl::active() {
        crate::unimplemented_call!("opengl32!glEndList", 0u32);
        return;
    }
    list::end_list();
}

/// glCallList: compiled into the list being made as the call, not its commands (5.4).
// Mesa: mesa/main/dlist.c _mesa_CallList
#[win32_derive::dllexport(nolock)]
pub fn glCallList(ctx: &mut Context, name: u32) {
    if crate::gl::active() {
        crate::unimplemented_call!("opengl32!glCallList", 0u32, name);
        return;
    }
    if list::save(move |c| glCallList(c, name)) {
        return;
    }
    list::call_list(ctx, name);
}

/// glCallLists (5.4): `n` names of type `ty` at `lists`, each added to glListBase's value when
/// the call runs. GL_2_BYTES..GL_4_BYTES are big-endian byte groups; floats are truncated
/// (Mesa: main/dlist.c translate_id). Compiled with the names read now.
#[win32_derive::dllexport(nolock)]
pub fn glCallLists(ctx: &mut Context, n: i32, ty: u32, lists: u32) {
    if crate::gl::active() {
        crate::unimplemented_call!("opengl32!glCallLists", 0u32, n as u32, ty, lists);
        return;
    }
    let size = match ty {
        0x1400 | 0x1401 => 1,                   // GL_BYTE, GL_UNSIGNED_BYTE
        0x1402 | 0x1403 | 0x1407 => 2,          // GL_SHORT, GL_UNSIGNED_SHORT, GL_2_BYTES
        0x1408 => 3,                            // GL_3_BYTES
        0x1404 | 0x1405 | 0x1406 | 0x1409 => 4, // GL_INT, GL_UNSIGNED_INT, GL_FLOAT, GL_4_BYTES
        _ => {
            // Compiled or not, a bad type is GL_INVALID_ENUM when the call runs.
            if !list::save(move |_| list::error(list::GL_INVALID_ENUM)) {
                list::error(list::GL_INVALID_ENUM);
            }
            return;
        }
    };
    if n < 0 {
        if !list::save(move |_| list::error(list::GL_INVALID_VALUE)) {
            list::error(list::GL_INVALID_VALUE);
        }
        return;
    }
    let m = &ctx.memory;
    let byte = |k: u32| m.read::<u8>(lists.wrapping_add(k)) as u32;
    let ids: std::sync::Arc<[u32]> = (0..n as u32)
        .map(|i| {
            let at = lists.wrapping_add(i.wrapping_mul(size));
            match ty {
                0x1400 => m.read::<u8>(at) as i8 as i32 as u32,
                0x1401 => m.read::<u8>(at) as u32,
                0x1402 => m.read::<u16>(at) as i16 as i32 as u32,
                0x1403 => m.read::<u16>(at) as u32,
                0x1406 => m.read::<f32>(at) as i32 as u32,
                0x1407..=0x1409 => (0..size).fold(0, |acc, k| {
                    (acc << 8) | byte(i.wrapping_mul(size).wrapping_add(k))
                }),
                _ => m.read::<u32>(at),
            }
        })
        .collect();
    let saved = ids.clone();
    if list::save(move |c| call_lists(c, &saved)) {
        return;
    }
    call_lists(ctx, &ids);
}

fn call_lists(ctx: &mut Context, ids: &[u32]) {
    let base = list::base();
    for &id in ids {
        list::call_list(ctx, base.wrapping_add(id));
    }
}

// Mesa: mesa/main/dlist.c _mesa_ListBase
#[win32_derive::dllexport(nolock)]
pub fn glListBase(_ctx: &mut Context, base: u32) {
    if crate::gl::active() {
        crate::unimplemented_call!("opengl32!glListBase", 0u32, base);
        return;
    }
    if list::save(move |c| glListBase(c, base)) {
        return;
    }
    if list::outside_begin_end() {
        list::set_base(base);
    }
}

// Mesa: mesa/main/dlist.c _mesa_GenLists
#[win32_derive::dllexport(nolock)]
pub fn glGenLists(_ctx: &mut Context, range: i32) -> u32 {
    if crate::gl::active() {
        return crate::unimplemented_call!("opengl32!glGenLists", 0u32, range as u32);
    }
    list::gen_lists(range)
}

// Mesa: mesa/main/dlist.c _mesa_DeleteLists
#[win32_derive::dllexport(nolock)]
pub fn glDeleteLists(_ctx: &mut Context, first: u32, range: i32) {
    if crate::gl::active() {
        crate::unimplemented_call!("opengl32!glDeleteLists", 0u32, first, range as u32);
        return;
    }
    list::delete_lists(first, range);
}

// Mesa: mesa/main/dlist.c _mesa_IsList
#[win32_derive::dllexport(nolock)]
pub fn glIsList(_ctx: &mut Context, name: u32) -> u32 {
    if crate::gl::active() {
        return crate::unimplemented_call!("opengl32!glIsList", 0u32, name);
    }
    list::is_list(name) as u32
}

// ---- glRect (GL 1.1 spec 2.10): a polygon of the current attributes; integer corners aren't
// normalized. The pointer forms take two corner arrays.

// Mesa: mesa/main/draw.c _mesa_Rectf
#[win32_derive::dllexport(nolock)]
pub fn glRectf(_ctx: &mut Context, x1: f32, y1: f32, x2: f32, y2: f32) {
    if crate::gl::active() {
        crate::gl::exports::glBegin(_ctx, 9);
        for (x, y) in [(x1, y1), (x2, y1), (x2, y2), (x1, y2)] {
            crate::gl::exports::glVertex2f(_ctx, x, y);
        }
        crate::gl::exports::glEnd(_ctx);
        return;
    }
    rect(x1, y1, x2, y2);
}

// Mesa: mesa/main/draw.c _mesa_Rectd
#[win32_derive::dllexport(nolock)]
pub fn glRectd(ctx: &mut Context, x1: f64, y1: f64, x2: f64, y2: f64) {
    glRectf(ctx, x1 as f32, y1 as f32, x2 as f32, y2 as f32);
}

// Mesa: mesa/main/draw.c _mesa_Recti
#[win32_derive::dllexport(nolock)]
pub fn glRecti(ctx: &mut Context, x1: u32, y1: u32, x2: u32, y2: u32) {
    let f = |c: u32| c as i32 as f32;
    glRectf(ctx, f(x1), f(y1), f(x2), f(y2));
}

// Mesa: mesa/main/draw.c _mesa_Rects
#[win32_derive::dllexport(nolock)]
pub fn glRects(ctx: &mut Context, x1: u32, y1: u32, x2: u32, y2: u32) {
    let f = |c: u32| c as u16 as i16 as f32;
    glRectf(ctx, f(x1), f(y1), f(x2), f(y2));
}

// Mesa: mesa/main/draw.c _mesa_Rectdv
#[win32_derive::dllexport(nolock)]
pub fn glRectdv(ctx: &mut Context, v1: u32, v2: u32) {
    let r = |p: u32| ctx.memory.read::<f64>(p) as f32;
    let c = [r(v1), r(v1.wrapping_add(8)), r(v2), r(v2.wrapping_add(8))];
    glRectf(ctx, c[0], c[1], c[2], c[3]);
}

// Mesa: mesa/main/draw.c _mesa_Rectfv
#[win32_derive::dllexport(nolock)]
pub fn glRectfv(ctx: &mut Context, v1: u32, v2: u32) {
    let r = |p: u32| ctx.memory.read::<f32>(p);
    let c = [r(v1), r(v1.wrapping_add(4)), r(v2), r(v2.wrapping_add(4))];
    glRectf(ctx, c[0], c[1], c[2], c[3]);
}

// Mesa: mesa/main/draw.c _mesa_Rectiv
#[win32_derive::dllexport(nolock)]
pub fn glRectiv(ctx: &mut Context, v1: u32, v2: u32) {
    let r = |p: u32| ctx.memory.read::<i32>(p) as f32;
    let c = [r(v1), r(v1.wrapping_add(4)), r(v2), r(v2.wrapping_add(4))];
    glRectf(ctx, c[0], c[1], c[2], c[3]);
}

// Mesa: mesa/main/draw.c _mesa_Rectsv
#[win32_derive::dllexport(nolock)]
pub fn glRectsv(ctx: &mut Context, v1: u32, v2: u32) {
    let r = |p: u32| ctx.memory.read::<i16>(p) as f32;
    let c = [r(v1), r(v1.wrapping_add(2)), r(v2), r(v2.wrapping_add(2))];
    glRectf(ctx, c[0], c[1], c[2], c[3]);
}

// ---- glRasterPos (GL 1.1 spec 2.12): every form becomes glRasterPos4f (2: z 0, w 1; 3: w 1);
// integer coordinates aren't normalized.

/// glRasterPos4f: the current raster position (front.rs raster_pos). Pixel drawing at it
/// (glDrawPixels, glBitmap) is a registered gap; the position, its validity, color, texture
/// coordinates and distance are kept and read back.
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos4f(_ctx: &mut Context, x: f32, y: f32, z: f32, w: f32) {
    if crate::gl::active() {
        crate::faked::faked!(
            "opengl32",
            "glRasterPos on the compatibility front: no raster position"
        );
        return;
    }
    raster_pos(x, y, z, w);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos2d
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos2d(ctx: &mut Context, x: f64, y: f64) {
    glRasterPos4f(ctx, x as f32, y as f32, 0., 1.);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos2dv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos2dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    let y = ctx.memory.read::<f64>(v.wrapping_add(8));
    glRasterPos2d(ctx, x, y);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos2f
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos2f(ctx: &mut Context, x: f32, y: f32) {
    glRasterPos4f(ctx, x, y, 0., 1.);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos2fv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos2fv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f32>(v);
    let y = ctx.memory.read::<f32>(v.wrapping_add(4));
    glRasterPos2f(ctx, x, y);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos2i
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos2i(ctx: &mut Context, x: u32, y: u32) {
    glRasterPos4f(ctx, x as i32 as f32, y as i32 as f32, 0., 1.);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos2iv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos2iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    let y = ctx.memory.read::<u32>(v.wrapping_add(4));
    glRasterPos2i(ctx, x, y);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos2s
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos2s(ctx: &mut Context, x: u32, y: u32) {
    glRasterPos4f(ctx, x as u16 as i16 as f32, y as u16 as i16 as f32, 0., 1.);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos2sv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos2sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    let y = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    glRasterPos2s(ctx, x, y);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos3d
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos3d(ctx: &mut Context, x: f64, y: f64, z: f64) {
    glRasterPos4f(ctx, x as f32, y as f32, z as f32, 1.);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos3dv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos3dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    let y = ctx.memory.read::<f64>(v.wrapping_add(8));
    let z = ctx.memory.read::<f64>(v.wrapping_add(16));
    glRasterPos3d(ctx, x, y, z);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos3f
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos3f(ctx: &mut Context, x: f32, y: f32, z: f32) {
    glRasterPos4f(ctx, x, y, z, 1.);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos3fv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos3fv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f32>(v);
    let y = ctx.memory.read::<f32>(v.wrapping_add(4));
    let z = ctx.memory.read::<f32>(v.wrapping_add(8));
    glRasterPos3f(ctx, x, y, z);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos3i
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos3i(ctx: &mut Context, x: u32, y: u32, z: u32) {
    glRasterPos4f(ctx, x as i32 as f32, y as i32 as f32, z as i32 as f32, 1.);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos3iv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos3iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    let y = ctx.memory.read::<u32>(v.wrapping_add(4));
    let z = ctx.memory.read::<u32>(v.wrapping_add(8));
    glRasterPos3i(ctx, x, y, z);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos3s
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos3s(ctx: &mut Context, x: u32, y: u32, z: u32) {
    glRasterPos4f(
        ctx,
        x as u16 as i16 as f32,
        y as u16 as i16 as f32,
        z as u16 as i16 as f32,
        1.,
    );
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos3sv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos3sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    let y = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let z = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    glRasterPos3s(ctx, x, y, z);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos4d
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos4d(ctx: &mut Context, x: f64, y: f64, z: f64, w: f64) {
    glRasterPos4f(ctx, x as f32, y as f32, z as f32, w as f32);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos4dv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos4dv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f64>(v);
    let y = ctx.memory.read::<f64>(v.wrapping_add(8));
    let z = ctx.memory.read::<f64>(v.wrapping_add(16));
    let w = ctx.memory.read::<f64>(v.wrapping_add(24));
    glRasterPos4d(ctx, x, y, z, w);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos4fv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos4fv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<f32>(v);
    let y = ctx.memory.read::<f32>(v.wrapping_add(4));
    let z = ctx.memory.read::<f32>(v.wrapping_add(8));
    let w = ctx.memory.read::<f32>(v.wrapping_add(12));
    glRasterPos4f(ctx, x, y, z, w);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos4i
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos4i(ctx: &mut Context, x: u32, y: u32, z: u32, w: u32) {
    glRasterPos4f(
        ctx,
        x as i32 as f32,
        y as i32 as f32,
        z as i32 as f32,
        w as i32 as f32,
    );
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos4iv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos4iv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u32>(v);
    let y = ctx.memory.read::<u32>(v.wrapping_add(4));
    let z = ctx.memory.read::<u32>(v.wrapping_add(8));
    let w = ctx.memory.read::<u32>(v.wrapping_add(12));
    glRasterPos4i(ctx, x, y, z, w);
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos4s
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos4s(ctx: &mut Context, x: u32, y: u32, z: u32, w: u32) {
    glRasterPos4f(
        ctx,
        x as u16 as i16 as f32,
        y as u16 as i16 as f32,
        z as u16 as i16 as f32,
        w as u16 as i16 as f32,
    );
}

// Mesa: mesa/main/rastpos.c _mesa_RasterPos4sv
#[win32_derive::dllexport(nolock)]
pub fn glRasterPos4sv(ctx: &mut Context, v: u32) {
    let x = ctx.memory.read::<u16>(v) as u32;
    let y = ctx.memory.read::<u16>(v.wrapping_add(2)) as u32;
    let z = ctx.memory.read::<u16>(v.wrapping_add(4)) as u32;
    let w = ctx.memory.read::<u16>(v.wrapping_add(6)) as u32;
    glRasterPos4s(ctx, x, y, z, w);
}
