use super::*;

const GL_TEXTURE0: u32 = 0x84C0;
const GL_ACTIVE_TEXTURE: u32 = 0x84E0;
const GL_CURRENT_TEXTURE_COORDS: u32 = 0x0B03;
const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_ARRAY_BUFFER_BINDING: u32 = 0x8894;
const GL_STATIC_DRAW: u32 = 0x88E4;
const GL_BUFFER_SIZE: u32 = 0x8764;

#[test]
fn gl12_15_core_aliases_are_exported() {
    for name in [
        "glActiveTexture",
        "glClientActiveTexture",
        "glMultiTexCoord1f",
        "glMultiTexCoord1fv",
        "glMultiTexCoord2f",
        "glMultiTexCoord2fv",
        "glMultiTexCoord3f",
        "glMultiTexCoord3fv",
        "glMultiTexCoord4f",
        "glMultiTexCoord4fv",
        "glBindBuffer",
        "glGenBuffers",
        "glDeleteBuffers",
        "glIsBuffer",
        "glBufferData",
        "glBufferSubData",
        "glGetBufferSubData",
        "glMapBuffer",
        "glUnmapBuffer",
        "glGetBufferParameteriv",
        "glBlendColor",
        "glBlendEquation",
        "glBlendFuncSeparate",
        "glTexImage3D",
        "glTexSubImage3D",
        "glCompressedTexImage2D",
        "glGetCompressedTexImage",
        "glDrawRangeElements",
    ] {
        assert!(
            EXPORTS.contains(&name),
            "opengl32_ext::EXPORTS missing GL 1.2-1.5 core entry point {name}"
        );
    }
}

#[test]
fn gl12_15_core_aliases_update_compat_state() {
    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context();
    crate::gl::exports::fresh();

    let out = 0x2000u32;
    glActiveTexture(&mut ctx, GL_TEXTURE0 + 2);
    glMultiTexCoord4f(&mut ctx, GL_TEXTURE0 + 2, 0.25, 0.5, 0.75, 1.0);
    crate::gl::exports::glGetIntegerv(&mut ctx, GL_ACTIVE_TEXTURE, out);
    assert_eq!(ctx.memory.read::<u32>(out), GL_TEXTURE0 + 2);
    crate::gl::exports::glGetFloatv(&mut ctx, GL_CURRENT_TEXTURE_COORDS, out);
    assert_eq!(ctx.memory.read::<f32>(out), 0.25);
    assert_eq!(ctx.memory.read::<f32>(out + 4), 0.5);
    assert_eq!(ctx.memory.read::<f32>(out + 8), 0.75);
    assert_eq!(ctx.memory.read::<f32>(out + 12), 1.0);

    // 1i and 2sv forms too.
    glMultiTexCoord1i(&mut ctx, GL_TEXTURE0 + 2, 3);
    crate::gl::exports::glGetFloatv(&mut ctx, GL_CURRENT_TEXTURE_COORDS, out);
    assert_eq!(ctx.memory.read::<f32>(out), 3.0);
    assert_eq!(ctx.memory.read::<f32>(out + 4), 0.0);
    assert_eq!(ctx.memory.read::<f32>(out + 8), 0.0);
    assert_eq!(ctx.memory.read::<f32>(out + 12), 1.0);

    // VBO via un-suffixed core entry points.
    let buf_out = 0x2100u32;
    glGenBuffers(&mut ctx, 1, buf_out);
    let buf = ctx.memory.read::<u32>(buf_out);
    assert_ne!(buf, 0);
    glBindBuffer(&mut ctx, GL_ARRAY_BUFFER, buf);
    assert_eq!(glIsBuffer(&mut ctx, buf), 1);
    crate::gl::exports::glGetIntegerv(&mut ctx, GL_ARRAY_BUFFER_BINDING, out);
    assert_eq!(ctx.memory.read::<u32>(out), buf);
    glBufferData(&mut ctx, GL_ARRAY_BUFFER, 16, 0, GL_STATIC_DRAW);
    glGetBufferParameteriv(&mut ctx, GL_ARRAY_BUFFER, GL_BUFFER_SIZE, out);
    assert_eq!(ctx.memory.read::<i32>(out), 16);
    glDeleteBuffers(&mut ctx, 1, buf_out);
    assert_eq!(glIsBuffer(&mut ctx, buf), 0);
}
