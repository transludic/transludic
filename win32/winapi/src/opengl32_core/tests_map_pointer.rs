//! The core profile's glGetBufferPointerv: the rule for the pointer. Expected values:
//! GL_ARB_vertex_buffer_object, BUFFER_MAP_POINTER
//! (registry.khronos.org/OpenGL/extensions/ARB/ARB_vertex_buffer_object.txt): the pointer the map
//! handed out (here the start of the mapped range), NULL while the buffer isn't mapped. The
//! buffer record alone is tested: the profile's state needs a renderer.

use super::*;

#[test]
fn the_map_pointer_follows_the_mapping() {
    let mut b = Buf {
        map_mem: 0x9000,
        ..Buf::default()
    };
    assert_eq!(b.mapped_at(), 0);
    b.map = Some(Mapping {
        offset: 16,
        len: 4,
        access: 1,
    });
    assert_eq!(b.mapped_at(), 0x9010);
    b.map = None;
    assert_eq!(b.mapped_at(), 0);
}
