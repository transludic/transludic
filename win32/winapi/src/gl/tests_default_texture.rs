use super::exports::{
    TEST_SERIAL, fresh, glBindTexture, glCopyTexImage2D, glDeleteTextures, glGetError,
    glGetTexLevelParameteriv, glIsTexture, glTexImage2D, glTexImage3DEXT, glTexParameteri,
    glTexSubImage2D, glTexSubImage3D,
};
use super::{e, with};

const GL_TEXTURE_WIDTH: u32 = 0x1000;
const GL_TEXTURE_HEIGHT: u32 = 0x1001;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_NEAREST: u32 = 0x2600;

#[test]
fn default_texture_zero_is_per_target_and_cannot_be_deleted() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    fresh();

    // Initially texture 0 is bound on every target and glIsTexture(0) is FALSE.
    assert_eq!(glIsTexture(ctx, 0), 0);
    let out = 0x2000u32;

    // Upload a 4x2 RGBA8 image into default 2D texture 0.
    let px = 0x3000u32;
    for i in 0..(4 * 2 * 4) {
        ctx.memory.write::<u8>(px + i, 0x80);
    }
    glBindTexture(ctx, e::TEXTURE_2D, 0);
    glTexParameteri(ctx, e::TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexImage2D(
        ctx,
        e::TEXTURE_2D,
        0,
        e::RGBA,
        4,
        2,
        0,
        e::RGBA,
        e::UNSIGNED_BYTE,
        px,
    );
    assert_eq!(glGetError(ctx), 0);

    // Default 2D texture now has dimensions 4x2 and retains its filter parameter.
    glGetTexLevelParameteriv(ctx, e::TEXTURE_2D, 0, GL_TEXTURE_WIDTH, out);
    assert_eq!(ctx.memory.read::<i32>(out), 4);
    glGetTexLevelParameteriv(ctx, e::TEXTURE_2D, 0, GL_TEXTURE_HEIGHT, out);
    assert_eq!(ctx.memory.read::<i32>(out), 2);
    assert_eq!(
        with(|f| f.texture(0, 0).map(|t| t.min)).flatten(),
        Some(GL_NEAREST)
    );

    // Default 3D texture 0 is distinct and still undefined (0x0), until uploaded separately.
    glGetTexLevelParameteriv(ctx, e::TEXTURE_3D, 0, GL_TEXTURE_WIDTH, out);
    assert_eq!(ctx.memory.read::<i32>(out), 0);
    glTexImage3DEXT(
        ctx,
        e::TEXTURE_3D,
        0,
        e::RGBA,
        2,
        2,
        2,
        0,
        e::RGBA,
        e::UNSIGNED_BYTE,
        px,
    );
    glGetTexLevelParameteriv(ctx, e::TEXTURE_3D, 0, GL_TEXTURE_WIDTH, out);
    assert_eq!(ctx.memory.read::<i32>(out), 2);
    // 2D default texture is untouched.
    glGetTexLevelParameteriv(ctx, e::TEXTURE_2D, 0, GL_TEXTURE_WIDTH, out);
    assert_eq!(ctx.memory.read::<i32>(out), 4);

    // GL 1.1 spec 3.8.12: glIsTexture(0) stays FALSE and glDeleteTextures([0]) is a no-op.
    assert_eq!(glIsTexture(ctx, 0), 0);
    ctx.memory.write::<u32>(out, 0);
    glDeleteTextures(ctx, 1, out);
    assert_eq!(glIsTexture(ctx, 0), 0);
    glGetTexLevelParameteriv(ctx, e::TEXTURE_2D, 0, GL_TEXTURE_WIDTH, out);
    assert_eq!(ctx.memory.read::<i32>(out), 4);

    // glCopyTexImage2D into default 2D texture 0 also defines it.
    glCopyTexImage2D(ctx, e::TEXTURE_2D, 0, e::RGBA, 0, 0, 8, 6, 0);
    glGetTexLevelParameteriv(ctx, e::TEXTURE_2D, 0, GL_TEXTURE_WIDTH, out);
    assert_eq!(ctx.memory.read::<i32>(out), 8);
    glGetTexLevelParameteriv(ctx, e::TEXTURE_2D, 0, GL_TEXTURE_HEIGHT, out);
    assert_eq!(ctx.memory.read::<i32>(out), 6);
}

#[test]
fn tex_sub_image_validates_bounds_before_unpacking_pixels() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    fresh();

    let px = 0x3000u32;
    glBindTexture(ctx, e::TEXTURE_2D, 1);
    glTexImage2D(
        ctx,
        e::TEXTURE_2D,
        0,
        e::RGBA,
        4,
        4,
        0,
        e::RGBA,
        e::UNSIGNED_BYTE,
        px,
    );
    assert_eq!(glGetError(ctx), 0);

    // Y5: huge 20000x20000 sub-image with an invalid pointer MUST fail with GL_INVALID_VALUE
    // before attempting to allocate 1.6 GiB or read guest memory.
    glTexSubImage2D(
        ctx,
        e::TEXTURE_2D,
        0,
        0,
        0,
        20_000,
        20_000,
        e::RGBA,
        e::UNSIGNED_BYTE,
        0xDEAD_0000,
    );
    assert_eq!(glGetError(ctx), 0x0501);

    // Same for 3D texture sub-image.
    glBindTexture(ctx, e::TEXTURE_3D, 2);
    glTexImage3DEXT(
        ctx,
        e::TEXTURE_3D,
        0,
        e::RGBA,
        2,
        2,
        2,
        0,
        e::RGBA,
        e::UNSIGNED_BYTE,
        px,
    );
    assert_eq!(glGetError(ctx), 0);
    glTexSubImage3D(
        ctx,
        e::TEXTURE_3D,
        0,
        0,
        0,
        0,
        20_000,
        20_000,
        2,
        e::RGBA,
        e::UNSIGNED_BYTE,
        0xDEAD_0000,
    );
    assert_eq!(glGetError(ctx), 0x0501);
}
