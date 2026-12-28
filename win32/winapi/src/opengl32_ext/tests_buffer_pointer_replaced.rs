//! glGetBufferPointervARB after glBufferData replaced the store of a mapped buffer. Expected values:
//! GL_ARB_vertex_buffer_object, BufferDataARB (a mapped buffer is unmapped), and
//! tools/wineprobe/opengl32_map_pointer.c's run under Wine 12 (opengl32_map_pointer.wine.txt), its
//! "compatibility" lines; the core context's are the same.

use super::*;
use crate::test_util::{context, in_own_process};

const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_BUFFER_MAP_POINTER: u32 = 0x88BD;
const GL_WRITE_ONLY: u32 = 0x88B9;
const GL_STATIC_DRAW: u32 = 0x88E4;

const OUT: u32 = 0x2000;
const DATA: u32 = 0x2100;

/// A buffer of 64 bytes, mapped, whose store glBufferData then replaces with "abcdefgh".
fn replaced_while_mapped() -> Context {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    crate::gl::exports::fresh();
    glBindBufferARB(&mut ctx, GL_ARRAY_BUFFER, 1);
    glBufferDataARB(&mut ctx, GL_ARRAY_BUFFER, 64, 0, GL_STATIC_DRAW);
    assert_ne!(glMapBufferARB(&mut ctx, GL_ARRAY_BUFFER, GL_WRITE_ONLY), 0);
    ctx.memory.write::<[u8; 8]>(DATA, *b"abcdefgh");
    glBufferDataARB(&mut ctx, GL_ARRAY_BUFFER, 8, DATA, GL_STATIC_DRAW);
    ctx
}

/// "mapped, then glBufferData with data, smaller: null".
#[test]
fn a_replaced_store_is_not_mapped() {
    in_own_process(
        concat!(module_path!(), "::a_replaced_store_is_not_mapped"),
        || {
            let mut ctx = replaced_while_mapped();
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            glGetBufferPointervARB(&mut ctx, GL_ARRAY_BUFFER, GL_BUFFER_MAP_POINTER, OUT);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        },
    );
}

/// "glUnmapBuffer then: 0", "the store: abcdefgh": the old mapping doesn't come back over the new
/// contents.
#[test]
fn the_new_contents_stay() {
    in_own_process(concat!(module_path!(), "::the_new_contents_stay"), || {
        let mut ctx = replaced_while_mapped();
        let unmapped = glUnmapBufferARB(&mut ctx, GL_ARRAY_BUFFER);
        glGetBufferSubDataARB(&mut ctx, GL_ARRAY_BUFFER, 0, 8, OUT);
        assert_eq!(
            (unmapped, ctx.memory.read::<[u8; 8]>(OUT)),
            (0, *b"abcdefgh")
        );
    });
}
