//! Direct3D 3 methods the top-20 coverage list had untested (coverage/top20-80/ddraw.tsv batch
//! A), with Wine 12's dlls/ddraw as the oracle: vertex buffer descriptions and Optimize
//! (vertexbuffer.c, tests/ddraw4.c test_vb_desc), Clear/Clear2's refusals (viewport.c,
//! tests/ddraw4.c test_clear), material handles (material.c, tests/ddraw4.c
//! test_multiple_devices), light references (light.c), the viewport's older interfaces
//! (viewport.c d3d_viewport_QueryInterface) and the NULL device GUID (ddraw.c, tests/ddraw4.c
//! test_find_device and test_qi).

use super::*;
use crate::test_util::{context_with, in_own_process};

fn guid(ctx: &mut Context, at: u32, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("no IID {name}"));
    crate::guest::write_bytes(&mut ctx.memory, at, &g);
}

/// Needs a context_with(0x50_0000): the heap spans 0x10_0000..0x50_0000.
fn with_heap(ctx: &mut Context) {
    let _ = ctx;
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
}

const D3DVBCAPS_SYSTEMMEMORY: u32 = 0x800;
const D3DVBCAPS_WRITEONLY: u32 = 0x1_0000;
const D3DFVF_XYZ: u32 = 0x002;
const D3DFVF_XYZRHW: u32 = 0x004;

/// ddraw4.c test_vb_desc: GetVertexBufferDesc gives back the creation caps, FVF and vertex
/// count, and leaves dwSize as the caller had it (0 after a memset). vertexbuffer.c
/// d3d_vertex_buffer7_Optimize adds D3DVBCAPS_OPTIMIZED to the caps; a NULL description is
/// DDERR_INVALIDPARAMS.
#[test]
fn vb_desc_echoes_the_creation_caps_and_optimize_marks_it() {
    in_own_process(
        concat!(
            module_path!(),
            "::vb_desc_echoes_the_creation_caps_and_optimize_marks_it"
        ),
        || {
            let mut ctx = context_with(0x50_0000);
            let ctx = &mut ctx;
            with_heap(ctx);
            unsafe { IDirect3DVertexBuffer::VTABLE = 0x8400 };
            let (desc, out) = (0x2000, 0x2100);
            for caps in [
                0,
                D3DVBCAPS_WRITEONLY,
                D3DVBCAPS_SYSTEMMEMORY,
                D3DVBCAPS_SYSTEMMEMORY | D3DVBCAPS_WRITEONLY,
            ] {
                for fvf in [D3DFVF_XYZ, D3DFVF_XYZRHW] {
                    ctx.memory.write::<[u32; 4]>(desc, [16, caps, fvf, 256]);
                    assert_eq!(
                        IDirect3D3::CreateVertexBuffer(ctx, 0, desc, out, 0, 0),
                        DD_OK
                    );
                    let vb = ctx.memory.read::<u32>(out);
                    ctx.memory.write::<[u32; 4]>(desc, [0; 4]);
                    assert_eq!(
                        IDirect3DVertexBuffer::GetVertexBufferDesc(ctx, vb, desc),
                        DD_OK
                    );
                    assert_eq!(ctx.memory.read::<[u32; 4]>(desc), [0, caps, fvf, 256]);

                    assert_eq!(IDirect3DVertexBuffer::Optimize(ctx, vb, 0, 0), DD_OK);
                    ctx.memory.write::<[u32; 4]>(desc, [16, 0, 0, 0]);
                    assert_eq!(
                        IDirect3DVertexBuffer::GetVertexBufferDesc(ctx, vb, desc),
                        DD_OK
                    );
                    assert_eq!(
                        ctx.memory.read::<[u32; 4]>(desc),
                        [16, caps | D3DVBCAPS_OPTIMIZED, fvf, 256]
                    );
                    assert_eq!(
                        IDirect3DVertexBuffer::GetVertexBufferDesc(ctx, vb, 0),
                        DDERR_INVALIDPARAMS
                    );
                    assert_eq!(IDirect3DVertexBuffer::Release(ctx, vb), 0);
                }
            }
        },
    );
}

/// viewport.c d3d_viewport_Clear and Clear2: no rects (NULL, or a count of 0) is D3D_OK and
/// clears nothing, checked before anything else; a viewport no device has is
/// D3DERR_VIEWPORTHASNODEVICE (ddraw4.c test_clear: the 0-count and NULL Clear2s leave the
/// earlier clear's colour).
#[test]
fn clear_without_rects_or_device_clears_nothing() {
    in_own_process(
        concat!(
            module_path!(),
            "::clear_without_rects_or_device_clears_nothing"
        ),
        || {
            let mut ctx = context_with(0x50_0000);
            let ctx = &mut ctx;
            with_heap(ctx);
            unsafe { IDirect3DViewport3::VTABLE = 0x8400 };
            let (out, rect) = (0x2000, 0x2100);
            ctx.memory.write::<[i32; 4]>(rect, [0, 0, 640, 480]);
            assert_eq!(IDirect3D3::CreateViewport(ctx, 0, out, 0), DD_OK);
            let vp = ctx.memory.read::<u32>(out);
            const TARGET: u32 = 1;
            for (count, rects) in [(0, rect), (0, 0), (1, 0)] {
                assert_eq!(
                    IDirect3DViewport3::Clear2(ctx, vp, count, rects, TARGET, 0xff, 0, 0),
                    DD_OK
                );
                assert_eq!(
                    IDirect3DViewport3::Clear(ctx, vp, count, rects, TARGET),
                    DD_OK
                );
            }
            assert_eq!(
                IDirect3DViewport3::Clear2(ctx, vp, 1, rect, TARGET, 0xff, 0, 0),
                D3DERR_VIEWPORTHASNODEVICE
            );
            assert_eq!(
                IDirect3DViewport3::Clear(ctx, vp, 1, rect, TARGET),
                D3DERR_VIEWPORTHASNODEVICE
            );
            // Added and deleted again: no device has it any more.
            assert_eq!(IDirect3DDevice3::AddViewport(ctx, 0, vp), DD_OK);
            assert_eq!(IDirect3DDevice3::DeleteViewport(ctx, 0, vp), DD_OK);
            assert_eq!(
                IDirect3DViewport3::Clear2(ctx, vp, 1, rect, TARGET, 0xff, 0, 0),
                D3DERR_VIEWPORTHASNODEVICE
            );
            assert_eq!(IDirect3DViewport3::Release(ctx, vp), 0);
        },
    );
}

/// material.c d3d_material3_GetHandle: D3D_OK and one non-zero handle per material, the same
/// on every call (ddraw4.c test_multiple_devices: "got different handles" is a failure). Wine
/// gives the same handle for another device too (Windows doesn't: the test's todo_wine), and
/// the handle names the material as a viewport background.
#[test]
fn material_handle_is_stable_and_names_the_material() {
    in_own_process(
        concat!(
            module_path!(),
            "::material_handle_is_stable_and_names_the_material"
        ),
        || {
            let mut ctx = context_with(0x50_0000);
            let ctx = &mut ctx;
            with_heap(ctx);
            unsafe {
                IDirect3DMaterial3::VTABLE = 0x8400;
                IDirect3DViewport3::VTABLE = 0x8404;
            }
            let (out, h1, h2, h3, valid) = (0x2000, 0x2010, 0x2014, 0x2018, 0x201c);
            assert_eq!(IDirect3D3::CreateMaterial(ctx, 0, out, 0), DD_OK);
            let m = ctx.memory.read::<u32>(out);
            assert_eq!(IDirect3D3::CreateMaterial(ctx, 0, out, 0), DD_OK);
            let other = ctx.memory.read::<u32>(out);
            assert_eq!(IDirect3DMaterial3::GetHandle(ctx, m, 0x5000, h1), DD_OK);
            assert_eq!(IDirect3DMaterial3::GetHandle(ctx, m, 0x5000, h2), DD_OK);
            assert_eq!(IDirect3DMaterial3::GetHandle(ctx, m, 0x6000, h3), DD_OK);
            let h = ctx.memory.read::<u32>(h1);
            assert_ne!(h, 0);
            assert_eq!(ctx.memory.read::<u32>(h2), h);
            assert_eq!(
                ctx.memory.read::<u32>(h3),
                h,
                "Wine: the same for another device"
            );
            assert_eq!(IDirect3DMaterial3::GetHandle(ctx, other, 0x5000, h2), DD_OK);
            assert_ne!(
                ctx.memory.read::<u32>(h2),
                h,
                "another material, another handle"
            );

            assert_eq!(IDirect3D3::CreateViewport(ctx, 0, out, 0), DD_OK);
            let vp = ctx.memory.read::<u32>(out);
            assert_eq!(IDirect3DViewport3::SetBackground(ctx, vp, h), DD_OK);
            assert_eq!(IDirect3DViewport3::GetBackground(ctx, vp, h2, valid), DD_OK);
            assert_eq!(ctx.memory.read::<u32>(h2), h);
            assert_eq!(ctx.memory.read::<u32>(valid), 1);
        },
    );
}

/// light.c d3d_light_AddRef and Release: each returns the new reference count.
#[test]
fn light_addref_counts_up() {
    in_own_process(concat!(module_path!(), "::light_addref_counts_up"), || {
        let mut ctx = context_with(0x50_0000);
        let ctx = &mut ctx;
        with_heap(ctx);
        unsafe { IDirect3DLight::VTABLE = 0x8400 };
        let out = 0x2000;
        assert_eq!(IDirect3D3::CreateLight(ctx, 0, out, 0), DD_OK);
        let l = ctx.memory.read::<u32>(out);
        assert_eq!(IDirect3DLight::AddRef(ctx, l), 2);
        assert_eq!(IDirect3DLight::AddRef(ctx, l), 3);
        assert_eq!(IDirect3DLight::Release(ctx, l), 2);
        assert_eq!(IDirect3DLight::Release(ctx, l), 1);
        assert_eq!(IDirect3DLight::Release(ctx, l), 0);
    });
}

/// viewport.c d3d_viewport_QueryInterface: IDirect3DViewport (and 2) are the same object and
/// vtable as IDirect3DViewport3 (version 1's methods are version 3's first sixteen), with a
/// reference added.
#[test]
fn viewport_v1_is_the_viewport3_object() {
    in_own_process(
        concat!(module_path!(), "::viewport_v1_is_the_viewport3_object"),
        || {
            let mut ctx = context_with(0x50_0000);
            let ctx = &mut ctx;
            with_heap(ctx);
            unsafe { IDirect3DViewport3::VTABLE = 0x8400 };
            let (out, riid) = (0x2000, 0x2100);
            assert_eq!(IDirect3D3::CreateViewport(ctx, 0, out, 0), DD_OK);
            let vp = ctx.memory.read::<u32>(out);
            guid(ctx, riid, "IID_IDirect3DViewport");
            ctx.memory.write::<u32>(out, 0);
            assert_eq!(
                IDirect3DViewport3::QueryInterface(ctx, vp, riid, out),
                DD_OK
            );
            assert_eq!(ctx.memory.read::<u32>(out), vp);
            assert_eq!(lock().viewports[&vp].refs, 2);
            assert_eq!(IDirect3DViewport3::Release(ctx, vp), 1);
            assert_eq!(IDirect3DViewport3::Release(ctx, vp), 0);
        },
    );
}

/// IID_IDirect3DNullDevice is a device GUID (ddraw.c ddraw_create_device's NULLREF type), not
/// an interface: FindDevice by it is DDERR_NOTFOUND (ddraw4.c test_find_device) and a device
/// asked for it answers E_NOINTERFACE with *out cleared (ddraw4.c test_qi's device_qi).
#[test]
fn null_device_guid_is_not_found_and_not_an_interface() {
    in_own_process(
        concat!(
            module_path!(),
            "::null_device_guid_is_not_found_and_not_an_interface"
        ),
        || {
            let mut ctx = context_with(0x50_0000);
            let ctx = &mut ctx;
            with_heap(ctx);
            let (search, result, riid, out) = (0x2000, 0x3000, 0x4000, 0x4010);
            const D3DFDS_GUID: u32 = 2;
            ctx.memory.write::<u32>(search, 92);
            ctx.memory.write::<u32>(search + 4, D3DFDS_GUID);
            guid(ctx, search + 16, "IID_IDirect3DNullDevice");
            ctx.memory.write::<u32>(result, 524);
            assert_eq!(
                IDirect3D3::FindDevice(ctx, 0, search, result),
                DDERR_NOTFOUND
            );
            // The RGB device is found (the same test's D3D_OK row), so the refusal is the GUID's.
            guid(ctx, search + 16, "IID_IDirect3DRGBDevice");
            assert_eq!(IDirect3D3::FindDevice(ctx, 0, search, result), DD_OK);

            guid(ctx, riid, "IID_IDirect3DNullDevice");
            ctx.memory.write::<u32>(out, 0xdead);
            assert_eq!(
                IDirect3DDevice3::QueryInterface(ctx, 0x7000, riid, out),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(out), 0);
        },
    );
}
