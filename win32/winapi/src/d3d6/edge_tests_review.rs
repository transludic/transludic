//! The d3d6 findings of the d3d retro code review (deusex-web traces/retro-review/d3d.md,
//! issues 1034-1038 and 1040), checked against Wine 12's dlls/ddraw (viewport.c,
//! vertexbuffer.c, device.c, ddraw.c).

use super::*;
use crate::test_util::{context, in_own_process};

fn guid(ctx: &mut Context, at: u32, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("no IID {name}"));
    crate::guest::write_bytes(&mut ctx.memory, at, &g);
}

/// Issue 1034: IDirect3DViewport3 and IDirect3DVertexBuffer QueryInterface add a reference for
/// the interface they hand out, and refuse another interface with E_NOINTERFACE and *out
/// cleared (d3d_viewport_QueryInterface, d3d_vertex_buffer7_QueryInterface).
#[test]
fn viewport_and_vb_qi_add_a_reference() {
    in_own_process(
        concat!(module_path!(), "::viewport_and_vb_qi_add_a_reference"),
        || {
            let mut ctx = context();
            let (vp, vb, riid, out) = (0x3000, 0x3010, 0x3100, 0x3110);
            lock().viewports.entry(vp).or_default().refs = 1;
            lock().vbs.insert(
                vb,
                Vb {
                    refs: 1,
                    ..Default::default()
                },
            );
            for iid in [
                "IID_IDirect3DViewport3",
                "IID_IDirect3DViewport2",
                "IID_IUnknown",
            ] {
                guid(&mut ctx, riid, iid);
                assert_eq!(
                    IDirect3DViewport3::QueryInterface(&mut ctx, vp, riid, out),
                    DD_OK
                );
                assert_eq!(ctx.memory.read::<u32>(out), vp);
            }
            assert_eq!(lock().viewports[&vp].refs, 4);
            guid(&mut ctx, riid, "IID_IDirect3DTexture2");
            assert_eq!(
                IDirect3DViewport3::QueryInterface(&mut ctx, vp, riid, out),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(out), 0);
            assert_eq!(lock().viewports[&vp].refs, 4);

            for iid in ["IID_IDirect3DVertexBuffer", "IID_IUnknown"] {
                guid(&mut ctx, riid, iid);
                assert_eq!(
                    IDirect3DVertexBuffer::QueryInterface(&mut ctx, vb, riid, out),
                    DD_OK
                );
                assert_eq!(ctx.memory.read::<u32>(out), vb);
            }
            assert_eq!(lock().vbs[&vb].refs, 3);
            guid(&mut ctx, riid, "IID_IDirect3DVertexBuffer7");
            assert_eq!(
                IDirect3DVertexBuffer::QueryInterface(&mut ctx, vb, riid, out),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(out), 0);
        },
    );
}

/// Issue 1035: IDirect3DDevice3::QueryInterface answers IUnknown and IDirect3DDevice3 only
/// (d3d_device_inner_QueryInterface for a version 3 device; Device2/Device are refused here,
/// logged); a NULL iid is DDERR_INVALIDPARAMS.
#[test]
fn device3_qi_answers_its_interfaces_only() {
    in_own_process(
        concat!(module_path!(), "::device3_qi_answers_its_interfaces_only"),
        || {
            let mut ctx = context();
            let (dev, riid, out) = (0x3000, 0x3100, 0x3110);
            for iid in ["IID_IDirect3DDevice3", "IID_IUnknown"] {
                guid(&mut ctx, riid, iid);
                ctx.memory.write::<u32>(out, 0);
                assert_eq!(
                    IDirect3DDevice3::QueryInterface(&mut ctx, dev, riid, out),
                    DD_OK
                );
                assert_eq!(ctx.memory.read::<u32>(out), dev);
            }
            for iid in [
                "IID_IDirectDraw",
                "IID_IDirect3DTexture2",
                "IID_IDirect3DDevice2",
            ] {
                guid(&mut ctx, riid, iid);
                ctx.memory.write::<u32>(out, 0xdead);
                assert_eq!(
                    IDirect3DDevice3::QueryInterface(&mut ctx, dev, riid, out),
                    E_NOINTERFACE,
                    "{iid}"
                );
                assert_eq!(ctx.memory.read::<u32>(out), 0);
            }
            assert_eq!(
                IDirect3DDevice3::QueryInterface(&mut ctx, dev, 0, out),
                DDERR_INVALIDPARAMS
            );
        },
    );
}

/// Issue 1036: CreateVertexBuffer refuses aggregation (CLASS_E_NOAGGREGATION), a NULL out
/// pointer, and a size that wraps or that no buffer could have, instead of allocating it.
#[test]
fn create_vertex_buffer_checks_its_size() {
    in_own_process(
        concat!(module_path!(), "::create_vertex_buffer_checks_its_size"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            unsafe { IDirect3DVertexBuffer::VTABLE = 0x8200 };
            let (desc, out) = (0x3000, 0x3100);
            // D3DVERTEXBUFFERDESC { dwSize, dwCaps, dwFVF (XYZ: 12 bytes), dwNumVertices }.
            ctx.memory
                .write::<[u32; 4]>(desc, [16, 0, 0x2, 0x4000_0000]);
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(&mut ctx, 0, desc, out, 0, 0),
                DDERR_INVALIDPARAMS
            );
            ctx.memory
                .write::<[u32; 4]>(desc, [16, 0, 0x2, 0x0100_0000]);
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(&mut ctx, 0, desc, out, 0, 0),
                DDERR_INVALIDPARAMS
            );
            // The refusal is logged (faked!), not silent.
            assert!(faked_count("d3d6", "CreateVertexBuffer past 64 MB") >= 2);
            ctx.memory.write::<[u32; 4]>(desc, [16, 0, 0x2, 4]);
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(&mut ctx, 0, desc, out, 0, 1),
                CLASS_E_NOAGGREGATION
            );
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(&mut ctx, 0, desc, 0, 0, 0),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(&mut ctx, 0, desc, out, 0, 0),
                DD_OK
            );
            let vb = ctx.memory.read::<u32>(out);
            assert_eq!(lock().vbs[&vb].count, 4);
        },
    );
}

/// Issue 1040: FindDevice checks both structures' sizes and writes the result in its caller's
/// version: D3DFINDDEVICERESULT of 524, 428 or 364 bytes, descriptions of 252, 204 or 172 bytes
/// each with dwSize 252 (ddraw_find_device); a GUID search for a device not there is
/// DDERR_NOTFOUND.
#[test]
fn find_device_writes_the_callers_version() {
    in_own_process(
        concat!(module_path!(), "::find_device_writes_the_callers_version"),
        || {
            let mut ctx = context();
            let (fds, fdr) = (0x3000, 0x3100);
            ctx.memory[fds..][..92].fill(0);
            ctx.memory.write::<u32>(fds, 92);
            for (size, desc) in [(364u32, 172u32), (428, 204), (524, 252)] {
                ctx.memory[fdr..][..600].fill(0xaa);
                ctx.memory.write::<u32>(fdr, size);
                assert_eq!(
                    IDirect3D3::FindDevice(&mut ctx, 0, fds, fdr),
                    DD_OK,
                    "{size}"
                );
                assert_eq!(ctx.memory.read::<u32>(fdr + 20), 252);
                assert_eq!(ctx.memory.read::<u32>(fdr + 20 + desc), 252);
                assert!(
                    ctx.memory[fdr + size..][..4].iter().all(|&b| b == 0xaa),
                    "{size}: written past the structure"
                );
            }
            ctx.memory.write::<u32>(fdr, 100);
            assert_eq!(
                IDirect3D3::FindDevice(&mut ctx, 0, fds, fdr),
                DDERR_INVALIDPARAMS
            );
            ctx.memory.write::<u32>(fdr, 524);
            ctx.memory.write::<u32>(fds, 0);
            assert_eq!(
                IDirect3D3::FindDevice(&mut ctx, 0, fds, fdr),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirect3D3::FindDevice(&mut ctx, 0, 0, fdr),
                DDERR_INVALIDPARAMS
            );
            ctx.memory.write::<u32>(fds, 92);
            ctx.memory.write::<u32>(fds + 4, 2); // D3DFDS_GUID
            guid(&mut ctx, fds + 16, "IID_IDirect3DTexture2");
            assert_eq!(
                IDirect3D3::FindDevice(&mut ctx, 0, fds, fdr),
                DDERR_NOTFOUND
            );
            ctx.memory[fds + 16..][..16].copy_from_slice(&IID_HAL_DEVICE);
            assert_eq!(IDirect3D3::FindDevice(&mut ctx, 0, fds, fdr), DD_OK);
        },
    );
}

/// Issue 1037: a Clear's rect list is read no further than guest memory goes, however large
/// the count the program passes.
#[test]
fn clear_rects_stop_at_the_memory() {
    let ctx = context();
    let end = ctx.memory.bytes.len() as u32;
    let near_end = end - 64;
    let before = faked_count("guest", "bad guest pointer");
    assert_eq!(
        crate::guest::rect_count_in_memory(&ctx.memory, near_end, u32::MAX),
        4
    );
    // The rects dropped are a bad pointer, logged.
    assert!(faked_count("guest", "bad guest pointer") > before);
    assert_eq!(
        crate::guest::rect_count_in_memory(&ctx.memory, near_end, 2),
        2
    );
    assert_eq!(crate::guest::rect_count_in_memory(&ctx.memory, 0, 9), 0);
}

/// Issue 1038: a Blt (in guest memory) to a destination rectangle reaching far past the
/// surface copies only the part inside it, without walking the rest.
#[test]
fn blt_walks_only_the_inside_of_the_surface() {
    in_own_process(
        concat!(module_path!(), "::blt_walks_only_the_inside_of_the_surface"),
        || {
            let mut ctx = context();
            let (dst, src, dst_obj, src_obj) = (0x3000, 0x3010, 0x3020, 0x3030);
            let (ddata, sdata, rect) = (0x4000, 0x4100, 0x4200);
            for (s, o, data) in [(dst, dst_obj, ddata), (src, src_obj, sdata)] {
                d3d9::lock().objects.insert(
                    o,
                    Object {
                        refs: 1,
                        format: fmt::R5G6B5,
                        width: 4,
                        height: 4,
                        data,
                        ..Default::default()
                    },
                );
                lock().surfaces.insert(
                    s,
                    Surf {
                        refs: 1,
                        width: 4,
                        height: 4,
                        format: fmt::R5G6B5,
                        obj: o,
                        ..Default::default()
                    },
                );
            }
            ctx.memory[ddata..][..32].fill(0);
            ctx.memory[sdata..][..32].fill(0x11);
            // The destination from (2, 2) to near i32::MAX: only (2..4, 2..4) is inside.
            ctx.memory
                .write::<[i32; 4]>(rect, [2, 2, i32::MAX - 1, i32::MAX - 1]);
            // CPU time, not wall time: the walk is work on this thread, and a loaded machine
            // stretches the wall clock alone (issue 2569).
            let cpu = crate::test_util::thread_cpu_time();
            assert_eq!(blt(&mut ctx, dst, rect, src, 0, 0, 0, false), DD_OK);
            let cpu = crate::test_util::thread_cpu_time() - cpu;
            assert!(cpu.as_secs() < 5, "walked the whole rectangle: {cpu:?} CPU");
            assert_eq!(ctx.memory.read::<u16>(ddata + 2 * 8 + 2 * 2), 0x1111);
            assert_eq!(ctx.memory.read::<u16>(ddata), 0);
        },
    );
}

/// How often a faked! site of `area` whose text starts with `what` has been hit.
fn faked_count(area: &str, what: &str) -> u64 {
    crate::faked::snapshot()
        .into_iter()
        .filter(|(_, a, w, _)| *a == area && w.starts_with(what))
        .map(|(_, _, _, n)| n)
        .sum()
}
