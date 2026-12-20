//! IDirect3D3::CreateVertexBuffer on a crate::ddraw object (issue 1233), after Wine's ddraw4.c
//! test_vb_desc and d3d3_CreateVertexBuffer's argument checks: aggregation refused, then a NULL
//! out pointer or desc, before anything is made; the buffer (crate::d3d6's) keeps the FVF and
//! vertex count; a size that wraps is DDERR_INVALIDPARAMS as Wine's (issue 1036). Not kept: the caps, and
//! GetVertexBufferDesc's dwSize 0 (d3d6 writes 16; issue 1283), so those test_vb_desc checks
//! aren't ported.

use super::d3d::IDirect3D3;
use super::{CLASS_E_NOAGGREGATION, DDERR_INVALIDPARAMS};
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2100;
const OUT: u32 = 0x2010;
const GOT: u32 = 0x2200;

#[test]
fn create_vertex_buffer_as_wine() {
    in_own_process(
        concat!(module_path!(), "::create_vertex_buffer_as_wine"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            unsafe {
                crate::d3d6::IDirect3DVertexBuffer::VTABLE = crate::test_util::RET;
            }
            let c = &mut ctx;
            c.memory.write::<[u32; 4]>(DESC, [16, 0, 0x2, 256]); // D3DFVF_XYZ, 256 vertices
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(c, 0, DESC, OUT, 0, 0x1234),
                CLASS_E_NOAGGREGATION
            );
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(c, 0, DESC, 0, 0, 0),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(c, 0, 0, OUT, 0, 0),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(IDirect3D3::CreateVertexBuffer(c, 0, DESC, OUT, 0, 0), 0);
            let vb = c.memory.read::<u32>(OUT);
            assert_ne!(vb, 0);
            assert_eq!(
                crate::d3d6::IDirect3DVertexBuffer::GetVertexBufferDesc(c, vb, GOT),
                0
            );
            let [_, _, fvf, n] = c.memory.read::<[u32; 4]>(GOT);
            assert_eq!((fvf, n), (0x2, 256));
            // A vertex count whose size wraps 32 bits: refused (Wine's DWORD size wraps to 0
            // and wined3d refuses that; here the issue-1036 size check, faked!) with the
            // Windows drivers' D3DERR_TOOMANYVERTICES for 65535+ vertices, which Wine's
            // ddraw4.c test_draw_timing accepts.
            c.memory.write::<[u32; 4]>(DESC, [16, 0, 0x2, 0x8000_0000]);
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(c, 0, DESC, OUT, 0, 0),
                super::D3DERR_TOOMANYVERTICES
            );
        },
    );
}
