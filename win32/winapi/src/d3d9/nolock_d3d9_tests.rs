//! Concurrent multi-thread tests verifying that hot `d3d9` rendering and resource exports run
//! under `#[dllexport(nolock)]` without blocking on `WINAPI_GIL`, and obey the lock-rank DAG
//! (`d3d9::STATE` rank 35 -> `gdi32::STATE` rank 36 -> `com::VTABLE_INIT` rank 38 ->
//! `kernel32::STATE` rank 40 -> `HEAP_SHELL` rank 50) under `THESEUS_STRICT_LOCKS=1`.

use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

use runtime::{Context, Memory};

use crate::test_util::{context, in_own_process_with_env, push_call};

fn call_stdcall(
    ctx: &mut Context,
    stack: u32,
    f: fn(&mut Context) -> runtime::Cont,
    args: &[u32],
) -> u32 {
    ctx.cpu.regs.esp = stack;
    push_call(ctx, args);
    f(ctx);
    assert_eq!(ctx.cpu.regs.esp, stack);
    ctx.cpu.regs.eax
}

fn setup_guest_memory() -> Memory<'static> {
    let mut mem = Memory::leak_new(32 << 20);
    mem.null_page = false;
    crate::kernel32::init_state(0, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(32 << 20);
        m.reserve(runtime::Mapping {
            desc: "test low".into(),
            addr: 0,
            size: 0x20_0000,
            section: false,
        });
    }
    let process_heap = crate::heap::Heap::create("process heap", 0x10_0000, 0x10_0000);
    crate::kernel32::lock().process_heap = process_heap;
    // Register d3d9 COM vtable entries so Direct3DCreate9 / CreateDevice / resource creators
    // can allocate COM objects without a full PE loader layout.
    let mut dummy_addr = 0x5100_0000u32;
    let export_lists: &[&[&str]] = &[
        super::IDirect3D9::EXPORTS,
        super::IDirect3DDevice9::EXPORTS,
        super::IDirect3DSwapChain9::EXPORTS,
        super::IDirect3DSurface9::EXPORTS,
        super::IDirect3DVolume9::EXPORTS,
        super::IDirect3DVertexBuffer9::EXPORTS,
        super::IDirect3DIndexBuffer9::EXPORTS,
        super::IDirect3DTexture9::EXPORTS,
        super::IDirect3DCubeTexture9::EXPORTS,
        super::IDirect3DVolumeTexture9::EXPORTS,
        super::IDirect3DVertexDeclaration9::EXPORTS,
        super::IDirect3DVertexShader9::EXPORTS,
        super::IDirect3DPixelShader9::EXPORTS,
        super::IDirect3DStateBlock9::EXPORTS,
        super::IDirect3DQuery9::EXPORTS,
    ];
    for &exports in export_lists {
        for &name in exports {
            crate::kernel32::register_export(super::DLL, name, dummy_addr);
            dummy_addr = dummy_addr.wrapping_add(4);
        }
    }
    for i in 1u32..=6 {
        let teb = i * 0x1000;
        mem.write::<u32>(teb + 0x18, teb);
        mem.write::<u32>(teb + 0x24, i);
    }
    mem
}

fn create_test_device(ctx: &mut Context, sp: u32) -> (u32, u32) {
    let d3d = call_stdcall(ctx, sp, super::Direct3DCreate9_stdcall, &[32]);
    assert_ne!(d3d, 0);
    let pp = 0x30000u32;
    let mut params = [0u32; 14];
    params[0] = 64; // BackBufferWidth
    params[1] = 64; // BackBufferHeight
    params[2] = 21; // D3DFMT_A8R8G8B8
    params[3] = 1; // BackBufferCount
    params[6] = 1; // D3DSWAPEFFECT_DISCARD
    params[8] = 1; // Windowed = TRUE
    ctx.memory.write::<[u32; 14]>(pp, params);
    let ppdev = 0x30100u32;
    let hr = call_stdcall(
        ctx,
        sp,
        super::IDirect3D9::CreateDevice_stdcall,
        &[d3d, 0, 1, 0, 0x20, pp, ppdev],
    );
    assert_eq!(hr, 0);
    let dev = ctx.memory.read::<u32>(ppdev);
    assert_ne!(dev, 0);
    (d3d, dev)
}

#[test]
fn d3d9_hot_render_and_resource_calls_run_while_another_thread_holds_gil() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::d3d9_hot_render_and_resource_calls_run_while_another_thread_holds_gil"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let (d3d, dev) = {
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                ctx.cpu.regs.fs_base = 0x1000;
                create_test_device(&mut ctx, 0x20000)
            };

            // Hold WINAPI_GIL on another thread for the entire duration of the render loop.
            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingD3d9Test");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            let (done_tx, done_rx) = mpsc::channel();
            let worker_mem = mem.unsafe_clone();
            let worker = std::thread::spawn(move || {
                let mut ctx = context();
                ctx.memory = worker_mem;
                ctx.thread_id = 2;
                ctx.cpu.regs.fs_base = 0x2000;
                let sp = 0x28000u32;

                // Query calls on IDirect3D9
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3D9::GetAdapterCount_stdcall,
                        &[d3d]
                    ),
                    1
                );
                let caps = 0x31000u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3D9::GetDeviceCaps_stdcall,
                        &[d3d, 0, 1, caps]
                    ),
                    0
                );

                // Create vertex buffer, lock, write vertices, unlock
                let ppvb = 0x32000u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::CreateVertexBuffer_stdcall,
                        &[
                            dev,
                            3 * 16,
                            0,
                            0x04, /* D3DFVF_XYZRHW */
                            1,    /* MANAGED */
                            ppvb,
                            0
                        ]
                    ),
                    0
                );
                let vb = ctx.memory.read::<u32>(ppvb);
                assert_ne!(vb, 0);
                let pdata = 0x32010u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DVertexBuffer9::Lock_stdcall,
                        &[vb, 0, 0, pdata, 0]
                    ),
                    0
                );
                assert_ne!(ctx.memory.read::<u32>(pdata), 0);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DVertexBuffer9::Unlock_stdcall,
                        &[vb]
                    ),
                    0
                );

                // Create index buffer, lock, unlock
                let ppib = 0x32020u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::CreateIndexBuffer_stdcall,
                        &[dev, 6, 0, 101 /* D3DFMT_INDEX16 */, 1, ppib, 0]
                    ),
                    0
                );
                let ib = ctx.memory.read::<u32>(ppib);
                assert_ne!(ib, 0);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DIndexBuffer9::Lock_stdcall,
                        &[ib, 0, 0, pdata, 0]
                    ),
                    0
                );
                let ib_ptr = ctx.memory.read::<u32>(pdata);
                ctx.memory.write::<[u16; 3]>(ib_ptr, [0, 1, 2]);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DIndexBuffer9::Unlock_stdcall,
                        &[ib]
                    ),
                    0
                );

                // Create texture, lock/unlock rect
                let pptex = 0x32030u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::CreateTexture_stdcall,
                        &[
                            dev, 8, 8, 1, 0, 21, /* A8R8G8B8 */
                            1,  /* MANAGED */
                            pptex, 0
                        ]
                    ),
                    0
                );
                let tex = ctx.memory.read::<u32>(pptex);
                assert_ne!(tex, 0);
                let locked_rect = 0x32040u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DTexture9::LockRect_stdcall,
                        &[tex, 0, locked_rect, 0, 0]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DTexture9::UnlockRect_stdcall,
                        &[tex, 0]
                    ),
                    0
                );

                // Offscreen plain surface GetDC -> GDI SetPixel -> ReleaseDC (rank 35 -> rank 36!)
                let ppsurf = 0x32050u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::CreateOffscreenPlainSurface_stdcall,
                        &[dev, 8, 8, 21, 2 /* SYSTEMMEM */, ppsurf, 0]
                    ),
                    0
                );
                let surf = ctx.memory.read::<u32>(ppsurf);
                assert_ne!(surf, 0);
                let phdc = 0x32060u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DSurface9::GetDC_stdcall,
                        &[surf, phdc]
                    ),
                    0
                );
                let hdc = ctx.memory.read::<u32>(phdc);
                assert_ne!(hdc, 0);
                let px = call_stdcall(
                    &mut ctx,
                    sp,
                    crate::gdi32::SetPixel_stdcall,
                    &[hdc, 1, 1, 0x0011_2233],
                );
                assert_eq!(px, 0x0011_2233);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DSurface9::ReleaseDC_stdcall,
                        &[surf, hdc]
                    ),
                    0
                );

                // Hot per-frame render state, transform, texture, stream, draw calls
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::BeginScene_stdcall,
                        &[dev]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::SetRenderState_stdcall,
                        &[dev, 7 /* ZENABLE */, 1]
                    ),
                    0
                );
                let val_out = 0x32070u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::GetRenderState_stdcall,
                        &[dev, 7, val_out]
                    ),
                    0
                );
                assert_eq!(ctx.memory.read::<u32>(val_out), 1);

                let mat = 0x32100u32;
                let mut id = [0.0f32; 16];
                id[0] = 1.0;
                id[5] = 1.0;
                id[10] = 1.0;
                id[15] = 1.0;
                ctx.memory.write::<[f32; 16]>(mat, id);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::SetTransform_stdcall,
                        &[dev, 256 /* WORLD */, mat]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::SetTexture_stdcall,
                        &[dev, 0, tex]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::SetStreamSource_stdcall,
                        &[dev, 0, vb, 0, 16]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::SetIndices_stdcall,
                        &[dev, ib]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::SetFVF_stdcall,
                        &[dev, 0x04]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::Clear_stdcall,
                        &[
                            dev,
                            0,
                            0,
                            1, /* D3DCLEAR_TARGET */
                            0xff00_1122,
                            1.0f32.to_bits(),
                            0
                        ]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::DrawIndexedPrimitive_stdcall,
                        &[dev, 4 /* TRIANGLELIST */, 0, 0, 3, 0, 1]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::IDirect3DDevice9::EndScene_stdcall,
                        &[dev]
                    ),
                    0
                );

                // Unbind & release resources while GIL is still held
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::IDirect3DDevice9::SetTexture_stdcall,
                    &[dev, 0, 0],
                );
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::IDirect3DDevice9::SetStreamSource_stdcall,
                    &[dev, 0, 0, 0, 0],
                );
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::IDirect3DDevice9::SetIndices_stdcall,
                    &[dev, 0],
                );
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::IDirect3DSurface9::Release_stdcall,
                    &[surf],
                );
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::IDirect3DTexture9::Release_stdcall,
                    &[tex],
                );
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::IDirect3DIndexBuffer9::Release_stdcall,
                    &[ib],
                );
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::IDirect3DVertexBuffer9::Release_stdcall,
                    &[vb],
                );

                done_tx.send(()).unwrap();
            });

            done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("nolock d3d9 render/resource calls must not block on WINAPI_GIL");
            let _ = release_tx.send(());
            worker.join().unwrap();
            holder.join().unwrap();
        },
    );
}

#[test]
fn concurrent_d3d9_state_and_buffer_stress() {
    in_own_process_with_env(
        concat!(module_path!(), "::concurrent_d3d9_state_and_buffer_stress"),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let (_d3d, dev) = {
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                ctx.cpu.regs.fs_base = 0x1000;
                create_test_device(&mut ctx, 0x20000)
            };

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingD3d9Stress");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            const THREADS: usize = 4;
            let barrier = Arc::new(Barrier::new(THREADS));
            let mut joins = Vec::new();
            for tid in 0..THREADS {
                let tmem = mem.unsafe_clone();
                let b = barrier.clone();
                joins.push(std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = tmem;
                    ctx.thread_id = (tid + 2) as u32;
                    ctx.cpu.regs.fs_base = 0x2000 + (tid as u32) * 0x1000;
                    let sp = 0x40000 + (tid as u32) * 0x10000;
                    let base = 0x80000 + (tid as u32) * 0x1000;

                    b.wait();
                    for i in 0..20u32 {
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                super::IDirect3DDevice9::SetRenderState_stdcall,
                                &[dev, 14 /* ZWRITEENABLE */, i & 1]
                            ),
                            0
                        );
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                super::IDirect3DDevice9::CreateVertexBuffer_stdcall,
                                &[dev, 64, 0, 0x04, 1, base, 0]
                            ),
                            0
                        );
                        let vb = ctx.memory.read::<u32>(base);
                        assert_ne!(vb, 0);
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                super::IDirect3DVertexBuffer9::Lock_stdcall,
                                &[vb, 0, 0, base + 4, 0]
                            ),
                            0
                        );
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                super::IDirect3DVertexBuffer9::Unlock_stdcall,
                                &[vb]
                            ),
                            0
                        );
                        call_stdcall(
                            &mut ctx,
                            sp,
                            super::IDirect3DVertexBuffer9::Release_stdcall,
                            &[vb],
                        );
                    }
                }));
            }
            for j in joins {
                j.join().unwrap();
            }
            let _ = release_tx.send(());
            holder.join().unwrap();
        },
    );
}
