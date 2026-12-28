//! glGetBufferPointervARB and glGetBufferPointerv. Expected values: GL_ARB_vertex_buffer_object
//! (registry.khronos.org/OpenGL/extensions/ARB/ARB_vertex_buffer_object.txt) and the OpenGL 4
//! reference page (registry.khronos.org/OpenGL-Refpages/gl4/html/glGetBufferPointerv.xhtml): the pointer glMapBuffer handed out while the buffer is mapped, NULL
//! otherwise; INVALID_ENUM for a target that isn't a buffer target or another pname,
//! INVALID_OPERATION with no buffer bound; nothing written after an error.

use super::*;
use crate::test_util::{context, in_own_process};

const GL_INVALID_ENUM: u32 = 0x0500;
const GL_INVALID_OPERATION: u32 = 0x0502;
const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_BUFFER_SIZE: u32 = 0x8764;
const GL_BUFFER_MAP_POINTER: u32 = 0x88BD;
const GL_WRITE_ONLY: u32 = 0x88B9;
const GL_STATIC_DRAW: u32 = 0x88E4;

const OUT: u32 = 0x2000;
const SENTINEL: u32 = 0xdead_beef;

/// The compatibility front end with a process heap, a buffer of 64 bytes on each target.
fn setup() -> Context {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    crate::gl::exports::fresh();
    for (target, name) in [(GL_ARRAY_BUFFER, 1), (GL_ELEMENT_ARRAY_BUFFER, 2)] {
        glBindBufferARB(&mut ctx, target, name);
        glBufferDataARB(&mut ctx, target, 64, 0, GL_STATIC_DRAW);
    }
    ctx
}

/// The pointer glGetBufferPointervARB wrote for `target` (the word after it left alone).
fn pointer(ctx: &mut Context, target: u32) -> u32 {
    ctx.memory.write::<[u32; 2]>(OUT, [SENTINEL; 2]);
    glGetBufferPointervARB(ctx, target, GL_BUFFER_MAP_POINTER, OUT);
    assert_eq!(ctx.memory.read::<u32>(OUT + 4), SENTINEL);
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn both_names_are_exported() {
    for name in ["glGetBufferPointerv", "glGetBufferPointervARB"] {
        assert!(EXPORTS.contains(&name), "{name}");
    }
    // The core profile has GL 1.5's name, beside its glMapBuffer.
    assert!(crate::opengl32_core::EXPORTS.contains(&"glGetBufferPointerv"));
}

#[test]
fn the_mapped_pointer() {
    in_own_process(concat!(module_path!(), "::the_mapped_pointer"), || {
        let mut ctx = setup();
        for target in [GL_ARRAY_BUFFER, GL_ELEMENT_ARRAY_BUFFER] {
            assert_eq!(pointer(&mut ctx, target), 0);
        }
        let array = glMapBufferARB(&mut ctx, GL_ARRAY_BUFFER, GL_WRITE_ONLY);
        assert_ne!(array, 0);
        assert_eq!(pointer(&mut ctx, GL_ARRAY_BUFFER), array);
        // The other target's buffer isn't mapped.
        assert_eq!(pointer(&mut ctx, GL_ELEMENT_ARRAY_BUFFER), 0);
        let element = glMapBuffer(&mut ctx, GL_ELEMENT_ARRAY_BUFFER, GL_WRITE_ONLY);
        assert_ne!(element, array);
        assert_eq!(pointer(&mut ctx, GL_ELEMENT_ARRAY_BUFFER), element);
        // GL 1.5's name.
        ctx.memory.write::<u32>(OUT, SENTINEL);
        glGetBufferPointerv(&mut ctx, GL_ARRAY_BUFFER, GL_BUFFER_MAP_POINTER, OUT);
        assert_eq!(ctx.memory.read::<u32>(OUT), array);
        // The pointer is the buffer's, not the binding's.
        glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 3);
        glBufferDataARB(&mut ctx, GL_ARRAY_BUFFER, 16, 0, GL_STATIC_DRAW);
        assert_eq!(pointer(&mut ctx, GL_ARRAY_BUFFER), 0);
        glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 1);
        assert_eq!(pointer(&mut ctx, GL_ARRAY_BUFFER), array);
        assert_eq!(glUnmapBufferARB(&mut ctx, GL_ARRAY_BUFFER), 1);
        assert_eq!(pointer(&mut ctx, GL_ARRAY_BUFFER), 0);
        assert_eq!(crate::gl::exports::glGetError(&mut ctx), 0);
    });
}

#[test]
fn errors_write_nothing() {
    in_own_process(concat!(module_path!(), "::errors_write_nothing"), || {
        let mut ctx = setup();
        glMapBufferARB(&mut ctx, GL_ARRAY_BUFFER, GL_WRITE_ONLY);
        let refused = |ctx: &mut Context, target: u32, pname: u32, error: u32| {
            ctx.memory.write::<[u32; 2]>(OUT, [SENTINEL; 2]);
            glGetBufferPointervARB(ctx, target, pname, OUT);
            assert_eq!(ctx.memory.read::<[u32; 2]>(OUT), [SENTINEL; 2]);
            assert_eq!(crate::gl::exports::glGetError(ctx), error);
        };
        refused(&mut ctx, GL_ARRAY_BUFFER, GL_BUFFER_SIZE, GL_INVALID_ENUM);
        refused(
            &mut ctx,
            GL_TEXTURE_2D,
            GL_BUFFER_MAP_POINTER,
            GL_INVALID_ENUM,
        );
        glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 0);
        refused(
            &mut ctx,
            GL_ARRAY_BUFFER,
            GL_BUFFER_MAP_POINTER,
            GL_INVALID_OPERATION,
        );
        // A NULL place for the pointer: nothing to write to, and no crash.
        glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 1);
        glGetBufferPointervARB(&mut ctx, GL_ARRAY_BUFFER, GL_BUFFER_MAP_POINTER, 0);
    });
}
