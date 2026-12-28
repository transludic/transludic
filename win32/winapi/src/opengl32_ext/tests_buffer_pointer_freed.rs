//! A mapped buffer whose store is replaced or deleted: GL_ARB_vertex_buffer_object
//! (registry.khronos.org/OpenGL/extensions/ARB/ARB_vertex_buffer_object.txt). Unmapping as a side
//! effect of reinitialization or deletion "is not an error"; unmapping an unmapped store is
//! INVALID_OPERATION. The guest copy of the mapping is given back each time.

use super::*;
use crate::test_util::{context, in_own_process};

const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_WRITE_ONLY: u32 = 0x88B9;
const GL_STATIC_DRAW: u32 = 0x88E4;
const GL_INVALID_OPERATION: u32 = 0x0502;

const NAMES: u32 = 0x2000;
const SIZE: u32 = 1024;
/// Far more copies than the 24 KB heap holds at once.
const ROUNDS: u32 = 3000;

/// A context with a small process heap and buffer 1 bound.
fn setup() -> Context {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    crate::gl::exports::fresh();
    glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 1);
    ctx
}

fn store_and_map(ctx: &mut Context) {
    glBufferDataARB(ctx, GL_ARRAY_BUFFER, SIZE, 0, GL_STATIC_DRAW);
    assert_ne!(glMapBufferARB(ctx, GL_ARRAY_BUFFER, GL_WRITE_ONLY), 0);
}

#[test]
fn replacing_the_store_is_no_error_and_unmapping_it_then_is() {
    in_own_process(
        concat!(
            module_path!(),
            "::replacing_the_store_is_no_error_and_unmapping_it_then_is"
        ),
        || {
            let mut ctx = setup();
            store_and_map(&mut ctx);
            glBufferDataARB(&mut ctx, GL_ARRAY_BUFFER, SIZE, 0, GL_STATIC_DRAW);
            assert_eq!(crate::gl::exports::glGetError(&mut ctx), 0);
            assert_eq!(glUnmapBufferARB(&mut ctx, GL_ARRAY_BUFFER), 0);
            assert_eq!(
                crate::gl::exports::glGetError(&mut ctx),
                GL_INVALID_OPERATION
            );
        },
    );
}

#[test]
fn a_replaced_mapping_is_freed() {
    in_own_process(
        concat!(module_path!(), "::a_replaced_mapping_is_freed"),
        || {
            let mut ctx = setup();
            for _ in 0..ROUNDS {
                store_and_map(&mut ctx);
            }
        },
    );
}

#[test]
fn a_deleted_buffers_mapping_is_freed() {
    in_own_process(
        concat!(module_path!(), "::a_deleted_buffers_mapping_is_freed"),
        || {
            let mut ctx = setup();
            ctx.memory.write::<u32>(NAMES, 1);
            for _ in 0..ROUNDS {
                glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 1);
                store_and_map(&mut ctx);
                glDeleteBuffersARB(&mut ctx, 1, NAMES);
            }
        },
    );
}
