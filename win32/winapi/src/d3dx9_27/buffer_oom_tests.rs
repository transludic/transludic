//! ID3DXBuffer creation the guest heap can't hold (issue 985): E_OUTOFMEMORY, as Wine's
//! D3DXCreateBuffer (dlls/d3dx9_36/core.c: HeapAlloc fails), not a panic in the heap.

use super::pixel::E_OUTOFMEMORY;
use crate::test_util::in_own_process;

/// new_buffer (every ID3DXBuffer d3dx hands back) of more than the guest heap holds:
/// E_OUTOFMEMORY as Wine's D3DXCreateBuffer, not a panic in the heap's alloc.
#[test]
fn buffer_past_the_heap() {
    in_own_process(concat!(module_path!(), "::buffer_past_the_heap"), || {
        let mut ctx = super::image_tests::big_context();
        let data = vec![7u8; 0x40_0000];
        // (Compared as text, so this also builds against the old infallible new_buffer, which
        // panicked here.)
        let r = super::new_buffer(&mut ctx, &data);
        assert_eq!(
            format!("{r:?}"),
            format!("{:?}", Err::<u32, u32>(E_OUTOFMEMORY))
        );
        let r = super::new_buffer(&mut ctx, &data[..64]);
        assert!(format!("{r:?}").starts_with("Ok("), "{r:?}");
    });
}
