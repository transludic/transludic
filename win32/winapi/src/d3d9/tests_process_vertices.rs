//! Unit tests for `IDirect3DDevice9::ProcessVertices` (and `IDirect3DDevice8::ProcessVertices`
//! delegation): viewport transformation, WVP transforms, vertex blending, offsets, clipping,
//! `D3DPV_DONOTCOPYDATA`, and invalid-argument handling (Wine: `d3d9/tests/visual.c`
//! `test_sysmem_draw`, `d3d8/tests/visual.c` `test_sysmem_draw`).

use super::*;
use crate::test_util::in_own_process;

const D3DFVF_XYZ: u32 = 0x002;
const D3DFVF_XYZRHW: u32 = 0x004;
const D3DFVF_XYZB1: u32 = 0x006;
const D3DFVF_DIFFUSE: u32 = 0x040;
const D3DFVF_TEX1: u32 = 0x100;

fn setup() -> (Context, u32) {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::Heap::new(0x0010_0000, 0x0020_0000);
    unsafe {
        IDirect3DDevice9::VTABLE = crate::test_util::RET;
        IDirect3DVertexBuffer9::VTABLE = crate::test_util::RET;
        IDirect3DVertexDeclaration9::VTABLE = crate::test_util::RET;
    }
    let mut st = lock();
    *st = State::default();
    reset_states(&mut st, true, 640, 480);
    drop(st);
    let dev = create(&mut ctx, Kind::Device, Object::default());
    lock().device = dev;
    (ctx, dev)
}

fn create_vb(ctx: &mut Context, dev: u32, size: u32, fvf: u32) -> u32 {
    let out = 0x2000u32;
    assert_eq!(
        IDirect3DDevice9::CreateVertexBuffer(ctx, dev, size, 0, fvf, 2, out, 0),
        S_OK
    );
    ctx.memory.read::<u32>(out)
}

#[test]
fn process_vertices_identity_viewport_transform_matches_wine_sysmem_draw() {
    in_own_process(
        concat!(
            module_path!(),
            "::process_vertices_identity_viewport_transform_matches_wine_sysmem_draw"
        ),
        || {
            let (mut ctx, dev) = setup();
            let quad: [([f32; 3], u32); 4] = [
                ([-0.5, -0.5, 0.0], 0xffff_0000),
                ([-0.5, 0.5, 0.0], 0xff00_ff00),
                ([0.5, -0.5, 0.0], 0xff00_00ff),
                ([0.5, 0.5, 0.0], 0xffff_ffff),
            ];
            let vb = create_vb(&mut ctx, dev, 4 * 16, 0);
            let ptr_out = 0x2010u32;
            assert_eq!(
                IDirect3DVertexBuffer9::Lock(&mut ctx, vb, 0, 64, ptr_out, 0),
                S_OK
            );
            let p = ctx.memory.read::<u32>(ptr_out);
            for (i, &(pos, col)) in quad.iter().enumerate() {
                let off = p + (i as u32) * 16;
                ctx.memory.write::<[f32; 3]>(off, pos);
                ctx.memory.write::<u32>(off + 12, col);
            }
            assert_eq!(IDirect3DVertexBuffer9::Unlock(&mut ctx, vb), S_OK);

            assert_eq!(
                IDirect3DDevice9::SetRenderState(&mut ctx, dev, 137, 0),
                S_OK
            ); // LIGHTING = FALSE
            assert_eq!(
                IDirect3DDevice9::SetFVF(&mut ctx, dev, D3DFVF_XYZ | D3DFVF_DIFFUSE),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::SetStreamSource(&mut ctx, dev, 0, vb, 0, 16),
                S_OK
            );

            let dst = create_vb(&mut ctx, dev, 4 * 16, D3DFVF_XYZRHW);
            assert_eq!(
                IDirect3DDevice9::ProcessVertices(&mut ctx, dev, 0, 0, 4, dst, 0, 0),
                S_OK
            );
            assert_eq!(
                IDirect3DVertexBuffer9::Lock(&mut ctx, dst, 0, 0, ptr_out, 0),
                S_OK
            );
            let dp = ctx.memory.read::<u32>(ptr_out);
            for (i, &(pos, _)) in quad.iter().enumerate() {
                let got = ctx.memory.read::<[f32; 4]>(dp + (i as u32) * 16);
                let exp = [pos[0] * 320.0 + 320.0, -pos[1] * 240.0 + 240.0, 0.0, 1.0];
                for c in 0..4 {
                    assert!(
                        (got[c] - exp[c]).abs() < 1e-4,
                        "v{i}[{c}]: got {got:?}, exp {exp:?}"
                    );
                }
            }
            assert_eq!(IDirect3DVertexBuffer9::Unlock(&mut ctx, dst), S_OK);
            release(&mut ctx, dst);
            release(&mut ctx, vb);
            release(&mut ctx, dev);
        },
    );
}

#[test]
fn process_vertices_transforms_offsets_blending_and_copy_flags() {
    in_own_process(
        concat!(
            module_path!(),
            "::process_vertices_transforms_offsets_blending_and_copy_flags"
        ),
        || {
            let (mut ctx, dev) = setup();
            // Custom viewport: x=10, y=20, w=200, h=100, minZ=0.25, maxZ=0.75.
            let vp_addr = 0x2020u32;
            ctx.memory.write::<[u32; 6]>(
                vp_addr,
                [10, 20, 200, 100, 0.25f32.to_bits(), 0.75f32.to_bits()],
            );
            assert_eq!(IDirect3DDevice9::SetViewport(&mut ctx, dev, vp_addr), S_OK);

            // World0 translates x by +0.5, World1 translates x by -0.5; blend weight 0.75 -> +0.25.
            let mut w0 = IDENTITY;
            w0[12] = 0.5;
            let mut w1 = IDENTITY;
            w1[12] = -0.5;
            let mat_addr = 0x2040u32;
            ctx.memory.write::<[f32; 16]>(mat_addr, w0);
            assert_eq!(
                IDirect3DDevice9::SetTransform(&mut ctx, dev, 256, mat_addr),
                S_OK
            );
            ctx.memory.write::<[f32; 16]>(mat_addr, w1);
            assert_eq!(
                IDirect3DDevice9::SetTransform(&mut ctx, dev, 257, mat_addr),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::SetRenderState(&mut ctx, dev, 151, 1), // D3DRS_VERTEXBLEND = 1WEIGHTS
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::SetRenderState(&mut ctx, dev, 137, 0), // LIGHTING = FALSE
                S_OK
            );

            // Vertex: XYZB1 (16 bytes) + DIFFUSE (4 bytes) + TEX1 (8 bytes) = 28 bytes.
            let vb = create_vb(&mut ctx, dev, 2 * 28, 0);
            let ptr_out = 0x2010u32;
            assert_eq!(
                IDirect3DVertexBuffer9::Lock(&mut ctx, vb, 0, 0, ptr_out, 0),
                S_OK
            );
            let p = ctx.memory.read::<u32>(ptr_out);
            // Vertex 1 (src_start = 1): pos=(0, 0, 0.5), weight=0.75, diffuse=0x11223344, uv=(0.25, 0.75).
            let v1 = p + 28;
            ctx.memory.write::<[f32; 4]>(v1, [0.0, 0.0, 0.5, 0.75]);
            ctx.memory.write::<u32>(v1 + 16, 0x1122_3344);
            ctx.memory.write::<[f32; 2]>(v1 + 20, [0.25, 0.75]);
            assert_eq!(IDirect3DVertexBuffer9::Unlock(&mut ctx, vb), S_OK);

            assert_eq!(
                IDirect3DDevice9::SetFVF(
                    &mut ctx,
                    dev,
                    D3DFVF_XYZB1 | D3DFVF_DIFFUSE | D3DFVF_TEX1
                ),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::SetStreamSource(&mut ctx, dev, 0, vb, 0, 28),
                S_OK
            );

            // Dest: XYZRHW (16) + DIFFUSE (4) + TEX1 (8) = 28 bytes, write at DestIndex = 1.
            let dst = create_vb(
                &mut ctx,
                dev,
                2 * 28,
                D3DFVF_XYZRHW | D3DFVF_DIFFUSE | D3DFVF_TEX1,
            );
            assert_eq!(
                IDirect3DDevice9::ProcessVertices(&mut ctx, dev, 1, 1, 1, dst, 0, 0),
                S_OK
            );
            assert_eq!(
                lock().objects.get(&dst).unwrap().locks,
                0,
                "ProcessVertices must leave dst_buf unlocked"
            );
            assert_eq!(
                IDirect3DVertexBuffer9::Lock(&mut ctx, dst, 0, 0, ptr_out, 0),
                S_OK
            );
            let dp = ctx.memory.read::<u32>(ptr_out);
            let d1 = dp + 28;
            let pos = ctx.memory.read::<[f32; 4]>(d1);
            // Blended x = 0.75*0.5 + 0.25*(-0.5) = 0.25 -> sx = 0.25*100 + 100 + 10 = 135.0
            // y = 0 -> sy = 50 + 20 = 70.0; z = 0.5 -> sz = 0.5 * 0.5 + 0.25 = 0.5; rhw = 1.0
            assert!((pos[0] - 135.0).abs() < 1e-4, "pos={pos:?}");
            assert!((pos[1] - 70.0).abs() < 1e-4, "pos={pos:?}");
            assert!((pos[2] - 0.5).abs() < 1e-4, "pos={pos:?}");
            assert!((pos[3] - 1.0).abs() < 1e-4, "pos={pos:?}");
            assert_eq!(ctx.memory.read::<u32>(d1 + 16), 0x1122_3344);
            assert_eq!(ctx.memory.read::<[f32; 2]>(d1 + 20), [0.25, 0.75]);

            // D3DPV_DONOTCOPYDATA (1) leaves existing diffuse/texcoord untouched.
            ctx.memory.write::<u32>(d1 + 16, 0xdead_beef);
            assert_eq!(IDirect3DVertexBuffer9::Unlock(&mut ctx, dst), S_OK);
            assert_eq!(
                IDirect3DDevice9::ProcessVertices(&mut ctx, dev, 1, 1, 1, dst, 0, 1),
                S_OK
            );
            assert_eq!(
                IDirect3DVertexBuffer9::Lock(&mut ctx, dst, 0, 0, ptr_out, 0),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(d1 + 16), 0xdead_beef);
            assert_eq!(IDirect3DVertexBuffer9::Unlock(&mut ctx, dst), S_OK);

            // Validation: out-of-bounds DestIndex + VertexCount is refused; count 0 succeeds.
            assert_eq!(
                IDirect3DDevice9::ProcessVertices(&mut ctx, dev, 0, 2, 1, dst, 0, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::ProcessVertices(&mut ctx, dev, 0, 0, 0, dst, 0, 0),
                S_OK
            );
            let no_fvf = create_vb(&mut ctx, dev, 64, 0);
            assert_eq!(
                IDirect3DDevice9::ProcessVertices(&mut ctx, dev, 0, 0, 1, no_fvf, 0, 0),
                D3DERR_INVALIDCALL
            );

            release(&mut ctx, no_fvf);
            release(&mut ctx, dst);
            release(&mut ctx, vb);
            release(&mut ctx, dev);
        },
    );
}

#[test]
fn process_vertices_refuses_compact_output_elements_without_overwriting_destination() {
    in_own_process(
        concat!(
            module_path!(),
            "::process_vertices_refuses_compact_output_elements_without_overwriting_destination"
        ),
        || {
            let (mut ctx, dev) = setup();
            let vb = create_vb(&mut ctx, dev, 16, 0);
            let ptr_out = 0x2010u32;
            assert_eq!(
                IDirect3DVertexBuffer9::Lock(&mut ctx, vb, 0, 16, ptr_out, 0),
                S_OK
            );
            let p = ctx.memory.read::<u32>(ptr_out);
            ctx.memory.write::<[f32; 3]>(p, [0.25, -0.25, 0.5]);
            ctx.memory.write::<u32>(p + 12, 0x1122_3344);
            assert_eq!(IDirect3DVertexBuffer9::Unlock(&mut ctx, vb), S_OK);
            assert_eq!(
                IDirect3DDevice9::SetRenderState(&mut ctx, dev, 137, 0),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::SetFVF(&mut ctx, dev, D3DFVF_XYZ | D3DFVF_DIFFUSE),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::SetStreamSource(&mut ctx, dev, 0, vb, 0, 16),
                S_OK
            );

            // Compact destination declarations that would overflow if written as fixed 12/16/4 bytes:
            // D3DDECLTYPE_FLOAT16_2 (15, 4 bytes) for POSITIONT, SHORT2 (6, 4 bytes) for POSITION,
            // SHORT4N (10, 8 bytes) for NORMAL.
            let cases: &[(u8, u8, u16)] = &[
                (15, 9, 4), // POSITIONT + FLOAT16_2 (4 bytes instead of 16)
                (6, 0, 4),  // POSITION + SHORT2 (4 bytes instead of 12/16)
                (10, 3, 8), // NORMAL + SHORT4N (8 bytes instead of 12)
            ];
            let decl_addr = 0x2100u32;
            for &(ty, elem_usage, elem_bytes) in cases {
                // Element 0: compact element at offset 0.
                // Element 1: D3DDECL_END() { stream: 0xff, offset: 0, type: 17 (UNUSED), method: 0, usage: 0, idx: 0 }
                ctx.memory.write::<u16>(decl_addr, 0);
                ctx.memory.write::<u16>(decl_addr + 2, 0);
                ctx.memory.write::<u8>(decl_addr + 4, ty);
                ctx.memory.write::<u8>(decl_addr + 5, 0);
                ctx.memory.write::<u8>(decl_addr + 6, elem_usage);
                ctx.memory.write::<u8>(decl_addr + 7, 0);
                ctx.memory.write::<u16>(decl_addr + 8, 0xff);
                ctx.memory.write::<u16>(decl_addr + 10, 0);
                ctx.memory.write::<u8>(decl_addr + 12, 17);
                ctx.memory.write::<u8>(decl_addr + 13, 0);
                ctx.memory.write::<u8>(decl_addr + 14, 0);
                ctx.memory.write::<u8>(decl_addr + 15, 0);

                let decl_out = 0x2080u32;
                assert_eq!(
                    IDirect3DDevice9::CreateVertexDeclaration(&mut ctx, dev, decl_addr, decl_out),
                    S_OK
                );
                let vdecl = ctx.memory.read::<u32>(decl_out);

                // Allocate destination VB with canary bytes immediately after the compact element.
                let dst = create_vb(&mut ctx, dev, 32, 0);
                assert_eq!(
                    IDirect3DVertexBuffer9::Lock(&mut ctx, dst, 0, 32, ptr_out, 0),
                    S_OK
                );
                let dp = ctx.memory.read::<u32>(ptr_out);
                for off in 0..32u32 {
                    ctx.memory.write::<u8>(dp + off, 0xa5);
                }
                assert_eq!(IDirect3DVertexBuffer9::Unlock(&mut ctx, dst), S_OK);

                assert_eq!(
                    IDirect3DDevice9::ProcessVertices(&mut ctx, dev, 0, 0, 1, dst, vdecl, 0),
                    D3DERR_INVALIDCALL,
                    "compact output type {ty} usage {elem_usage} must be refused"
                );
                // Every destination byte (especially past `elem_bytes`) must remain untouched.
                assert_eq!(
                    IDirect3DVertexBuffer9::Lock(&mut ctx, dst, 0, 32, ptr_out, 0),
                    S_OK
                );
                let dp2 = ctx.memory.read::<u32>(ptr_out);
                for off in 0..32u32 {
                    assert_eq!(
                        ctx.memory.read::<u8>(dp2 + off),
                        0xa5,
                        "byte {off} (elem_bytes={elem_bytes}) overwritten for ty={ty} usage={elem_usage}"
                    );
                }
                assert_eq!(IDirect3DVertexBuffer9::Unlock(&mut ctx, dst), S_OK);
                release(&mut ctx, dst);
                release(&mut ctx, vdecl);
            }

            release(&mut ctx, vb);
            release(&mut ctx, dev);
        },
    );
}

/// Another thread unbinds the source stream, releases its buffer and fills a new one while
/// ProcessVertices has the old one's address: the vertices written are the old buffer's.
#[test]
fn process_vertices_keeps_its_source_from_another_thread() {
    use crate::test_util::{THREADS_LIMIT, Watchdog, guest_thread, in_own_process_with_env};
    use std::sync::mpsc;
    const LOCKED: u32 = 0x2010;
    const COUNT: u32 = 64;
    fn filled(ctx: &mut Context, dev: u32, at: f32) -> u32 {
        let vb = create_vb(ctx, dev, COUNT * 12, 0);
        assert_eq!(IDirect3DVertexBuffer9::Lock(ctx, vb, 0, 0, LOCKED, 0), S_OK);
        let data = ctx.memory.read::<u32>(LOCKED);
        for i in 0..COUNT {
            ctx.memory.write::<[f32; 3]>(data + i * 12, [at, at, 0.0]);
        }
        assert_eq!(IDirect3DVertexBuffer9::Unlock(ctx, vb), S_OK);
        vb
    }
    let test = concat!(
        module_path!(),
        "::process_vertices_keeps_its_source_from_another_thread"
    );
    in_own_process_with_env(test, &[("THESEUS_THREADS", "parallel")], || {
        assert!(crate::gil::parallel());
        let (mut ctx, dev) = setup();
        crate::gil::first_thread();
        let _watchdog = Watchdog::new("ProcessVertices and a Release of its source");
        assert_eq!(
            IDirect3DDevice9::SetRenderState(&mut ctx, dev, 137 /* LIGHTING */, 0),
            S_OK
        );
        assert_eq!(IDirect3DDevice9::SetFVF(&mut ctx, dev, D3DFVF_XYZ), S_OK);
        let source = filled(&mut ctx, dev, 0.5);
        assert_eq!(
            IDirect3DDevice9::SetStreamSource(&mut ctx, dev, 0, source, 0, 12),
            S_OK
        );
        let target = create_vb(&mut ctx, dev, COUNT * 16, D3DFVF_XYZRHW);
        // The target's memory now, so that the second thread's buffer can't be put there.
        assert!(object_data(&mut ctx, target).is_some());

        let mut other = crate::test_util::context();
        other.memory = ctx.memory.unsafe_clone();
        other.thread_id = 2;
        let (started, second) = mpsc::channel();
        *TEST_VERTICES_FOUND.lock().unwrap() = Some(Box::new(move || {
            let (done, second_done) = mpsc::channel();
            let thread = guest_thread(move || {
                assert_eq!(
                    IDirect3DDevice9::SetStreamSource(&mut other, dev, 0, 0, 0, 0),
                    S_OK
                );
                release(&mut other, source);
                assert!(!lock().objects.contains_key(&source));
                filled(&mut other, dev, -0.5);
                let _ = done.send(());
            });
            // Time for the second thread, which has to wait for this one.
            let _ = second_done.recv_timeout(std::time::Duration::from_secs(1));
            started.send(thread).unwrap();
        }));
        assert_eq!(
            IDirect3DDevice9::ProcessVertices(&mut ctx, dev, 0, 0, COUNT, target, 0, 0),
            S_OK
        );
        let thread = second.recv_timeout(THREADS_LIMIT).unwrap();
        thread.join().unwrap();
        let (data, _) = object_data(&mut ctx, target).unwrap();
        for i in 0..COUNT {
            assert_eq!(
                ctx.memory.read::<[f32; 4]>(data + i * 16),
                [0.5 * 320.0 + 320.0, -0.5 * 240.0 + 240.0, 0.0, 1.0],
                "vertex {i}"
            );
        }
    });
}
