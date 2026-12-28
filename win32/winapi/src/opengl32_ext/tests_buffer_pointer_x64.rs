//! glGetBufferPointervARB and glGetBufferPointerv from a 64-bit program, whose `void **params`
//! is 8 bytes (GL_ARB_vertex_buffer_object, as tests_buffer_pointer.rs).

use super::*;
use crate::test_util::{call_win64, context, in_own_process};

const GL_ARRAY_BUFFER: u64 = 0x8892;
const GL_BUFFER_SIZE: u64 = 0x8764;
const GL_BUFFER_MAP_POINTER: u64 = 0x88BD;
const GL_WRITE_ONLY: u64 = 0x88B9;

const OUT: u32 = 0x2000;
const SENTINEL: u64 = 0xdead_beef_dead_beef;

#[test]
fn an_8_byte_pointer() {
    in_own_process(concat!(module_path!(), "::an_8_byte_pointer"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        crate::gl::exports::fresh();
        call_win64(&mut ctx, glBindBufferARB_win64, &[GL_ARRAY_BUFFER, 1]);
        call_win64(
            &mut ctx,
            glBufferDataARB_win64,
            &[GL_ARRAY_BUFFER, 64, 0, 0x88E4],
        );
        let query: [fn(&mut Context) -> runtime::Cont; 2] =
            [glGetBufferPointervARB_win64, glGetBufferPointerv_win64];
        for get in query {
            ctx.memory.write::<u64>(OUT, SENTINEL);
            call_win64(
                &mut ctx,
                get,
                &[GL_ARRAY_BUFFER, GL_BUFFER_MAP_POINTER, OUT.into()],
            );
            assert_eq!(ctx.memory.read::<u64>(OUT), 0);
        }
        let map = call_win64(
            &mut ctx,
            glMapBufferARB_win64,
            &[GL_ARRAY_BUFFER, GL_WRITE_ONLY],
        ) as u32;
        assert_ne!(map, 0);
        for get in query {
            ctx.memory.write::<u64>(OUT, SENTINEL);
            call_win64(
                &mut ctx,
                get,
                &[GL_ARRAY_BUFFER, GL_BUFFER_MAP_POINTER, OUT.into()],
            );
            assert_eq!(ctx.memory.read::<u64>(OUT), u64::from(map));
            ctx.memory.write::<u64>(OUT, SENTINEL);
            call_win64(
                &mut ctx,
                get,
                &[GL_ARRAY_BUFFER, GL_BUFFER_SIZE, OUT.into()],
            );
            assert_eq!(ctx.memory.read::<u64>(OUT), SENTINEL);
        }
    });
}
