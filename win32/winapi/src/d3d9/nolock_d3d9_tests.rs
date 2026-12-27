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

#[test]
fn h52_lock_rect_vs_drop_copies_forced_order() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h52_lock_rect_vs_drop_copies_forced_order"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let (_d3d, dev, tex, surf, old_data) = {
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                ctx.cpu.regs.fs_base = 0x1000;
                let (d3d, dev) = create_test_device(&mut ctx, 0x20000);
                let pptex = 0x32000u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        0x20000,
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
                let surf = super::level(tex, 0, 0).unwrap();
                let (data, _) = super::object_data(&mut ctx, surf).unwrap();
                assert_ne!(data, 0);
                {
                    let mut st = super::lock();
                    let o = st.objects.get_mut(&surf).unwrap();
                    o.dirty = false;
                    o.keep = false;
                    o.locks = 0;
                    st.uploaded.push((surf, 0));
                    st.frames = super::COPY_FRAMES + 1;
                }
                (d3d, dev, tex, surf, data)
            };
            let _ = dev;

            // Synchronize with Condvar (zero sleep): Thread A hits TEST_AFTER_LOCK_DATA
            // while holding d3d9::STATE between object_data_locked and o.locks += 1, wakes
            // Thread B, waits until Thread B is about to enter drop_copies, then finishes
            // LockRect while Thread B blocks on d3d9::STATE.
            let gate = Arc::new((
                std::sync::Mutex::new((false, false)),
                std::sync::Condvar::new(),
            ));
            let gate_hook = gate.clone();
            *super::TEST_AFTER_LOCK_DATA.lock().unwrap() = Some(Box::new(move || {
                let (mu, cv) = &*gate_hook;
                let mut g = mu.lock().unwrap();
                g.0 = true;
                cv.notify_all();
                while !g.1 {
                    g = cv.wait(g).unwrap();
                }
            }));

            let gate_b = gate.clone();
            let mem_b = mem.unsafe_clone();
            let thread_b = std::thread::spawn(move || {
                let mut ctx = context();
                ctx.memory = mem_b;
                ctx.thread_id = 3;
                ctx.cpu.regs.fs_base = 0x3000;
                {
                    let (mu, cv) = &*gate_b;
                    let mut g = mu.lock().unwrap();
                    while !g.0 {
                        g = cv.wait(g).unwrap();
                    }
                    g.1 = true;
                    cv.notify_all();
                }
                super::drop_copies(&mut ctx);
            });

            let mut ctx_a = context();
            ctx_a.memory = mem.unsafe_clone();
            ctx_a.thread_id = 2;
            ctx_a.cpu.regs.fs_base = 0x2000;
            let locked_rect = 0x33000u32;
            let hr = call_stdcall(
                &mut ctx_a,
                0x28000,
                super::IDirect3DTexture9::LockRect_stdcall,
                &[tex, 0, locked_rect, 0, 0],
            );
            *super::TEST_AFTER_LOCK_DATA.lock().unwrap() = None;
            thread_b.join().unwrap();

            assert_eq!(hr, 0);
            let [pitch, bits] = ctx_a.memory.read::<[u32; 2]>(locked_rect);
            assert_eq!(pitch, 8 * 4);
            assert_eq!(bits, old_data);
            {
                let st = super::lock();
                let o = st.objects.get(&surf).unwrap();
                assert_eq!(o.locks, 1);
                assert_eq!(o.data, bits);
                assert!(
                    !o.dropped,
                    "drop_copies must not free data while LockRect holds lock"
                );
            }
            ctx_a.memory.write::<u32>(bits, 0xdead_beef);
            assert_eq!(
                call_stdcall(
                    &mut ctx_a,
                    0x28000,
                    super::IDirect3DTexture9::UnlockRect_stdcall,
                    &[tex, 0]
                ),
                0
            );
            assert_eq!(super::lock().objects.get(&surf).unwrap().locks, 0);
        },
    );
}

#[test]
fn h53_object_data_race_and_release_forced_order() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h53_object_data_race_and_release_forced_order"
        ),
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

            // Part A: two threads racing object_data on the same unallocated surface must
            // both get the exact same data pointer with no duplicate allocation or panic.
            for iter in 0..10u32 {
                let surf = {
                    let mut ctx = context();
                    ctx.memory = mem.unsafe_clone();
                    ctx.thread_id = 1;
                    ctx.cpu.regs.fs_base = 0x1000;
                    let pp = 0x34000u32;
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x20000,
                            super::IDirect3DDevice9::CreateOffscreenPlainSurface_stdcall,
                            &[dev, 8, 8, 21, 2 /* SYSTEMMEM */, pp, 0]
                        ),
                        0
                    );
                    ctx.memory.read::<u32>(pp)
                };
                assert_eq!(super::lock().objects.get(&surf).unwrap().data, 0);

                let barrier = Arc::new(Barrier::new(2));
                let b2 = barrier.clone();
                let mem_b = mem.unsafe_clone();
                let t = std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = mem_b;
                    ctx.thread_id = 3;
                    ctx.cpu.regs.fs_base = 0x3000;
                    b2.wait();
                    super::object_data(&mut ctx, surf).map(|(d, _)| d)
                });
                let mut ctx_a = context();
                ctx_a.memory = mem.unsafe_clone();
                ctx_a.thread_id = 2;
                ctx_a.cpu.regs.fs_base = 0x2000;
                barrier.wait();
                let d_a = super::object_data(&mut ctx_a, surf).map(|(d, _)| d);
                let d_b = t.join().unwrap();
                assert_eq!(
                    d_a, d_b,
                    "iter {iter}: both threads must observe the same data block"
                );
                let addr = d_a.expect("surface must have allocated data");
                assert_ne!(addr, 0);
                assert_eq!(super::lock().objects.get(&surf).unwrap().data, addr);
                call_stdcall(
                    &mut ctx_a,
                    0x28000,
                    super::IDirect3DSurface9::Release_stdcall,
                    &[surf],
                );
            }

            // Part B: one thread calls object_data while another calls Release on the same
            // surface — must never panic (no unwrap on removed object) and must clean up.
            for _ in 0..20u32 {
                let surf = {
                    let mut ctx = context();
                    ctx.memory = mem.unsafe_clone();
                    ctx.thread_id = 1;
                    ctx.cpu.regs.fs_base = 0x1000;
                    let pp = 0x34010u32;
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x20000,
                            super::IDirect3DDevice9::CreateOffscreenPlainSurface_stdcall,
                            &[dev, 8, 8, 21, 2 /* SYSTEMMEM */, pp, 0]
                        ),
                        0
                    );
                    ctx.memory.read::<u32>(pp)
                };
                let barrier = Arc::new(Barrier::new(2));
                let b2 = barrier.clone();
                let mem_b = mem.unsafe_clone();
                let t = std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = mem_b;
                    ctx.thread_id = 3;
                    ctx.cpu.regs.fs_base = 0x3000;
                    b2.wait();
                    call_stdcall(
                        &mut ctx,
                        0x38000,
                        super::IDirect3DSurface9::Release_stdcall,
                        &[surf],
                    )
                });
                let mut ctx_a = context();
                ctx_a.memory = mem.unsafe_clone();
                ctx_a.thread_id = 2;
                ctx_a.cpu.regs.fs_base = 0x2000;
                barrier.wait();
                let _ = super::object_data(&mut ctx_a, surf);
                let left = t.join().unwrap();
                assert_eq!(left, 0);
                assert!(!super::lock().objects.contains_key(&surf));
            }
        },
    );
}

#[test]
fn h54_rebind_same_slot_race_forced_order() {
    in_own_process_with_env(
        concat!(module_path!(), "::h54_rebind_same_slot_race_forced_order"),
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

            let make_tex = |ctx: &mut Context, out: u32| -> u32 {
                assert_eq!(
                    call_stdcall(
                        ctx,
                        0x20000,
                        super::IDirect3DDevice9::CreateTexture_stdcall,
                        &[dev, 4, 4, 1, 0, 21, 1, out, 0]
                    ),
                    0
                );
                ctx.memory.read::<u32>(out)
            };
            let make_vb = |ctx: &mut Context, out: u32| -> u32 {
                assert_eq!(
                    call_stdcall(
                        ctx,
                        0x20000,
                        super::IDirect3DDevice9::CreateVertexBuffer_stdcall,
                        &[dev, 32, 0, 0x04, 1, out, 0]
                    ),
                    0
                );
                ctx.memory.read::<u32>(out)
            };

            for _ in 0..15u32 {
                let (tex_old, tex_a, tex_b, vb_old, vb_a, vb_b) = {
                    let mut ctx = context();
                    ctx.memory = mem.unsafe_clone();
                    ctx.thread_id = 1;
                    ctx.cpu.regs.fs_base = 0x1000;
                    let t_old = make_tex(&mut ctx, 0x35000);
                    let t_a = make_tex(&mut ctx, 0x35004);
                    let t_b = make_tex(&mut ctx, 0x35008);
                    let v_old = make_vb(&mut ctx, 0x3500c);
                    let v_a = make_vb(&mut ctx, 0x35010);
                    let v_b = make_vb(&mut ctx, 0x35014);
                    // Bind old objects and drop caller refs so they are kept alive ONLY by
                    // their single binding (refs == 0, binds == 1).
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x20000,
                            super::IDirect3DDevice9::SetTexture_stdcall,
                            &[dev, 0, t_old]
                        ),
                        0
                    );
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x20000,
                            super::IDirect3DTexture9::Release_stdcall,
                            &[t_old]
                        ),
                        0
                    );
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x20000,
                            super::IDirect3DDevice9::SetStreamSource_stdcall,
                            &[dev, 0, v_old, 0, 16]
                        ),
                        0
                    );
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x20000,
                            super::IDirect3DVertexBuffer9::Release_stdcall,
                            &[v_old]
                        ),
                        0
                    );
                    (t_old, t_a, t_b, v_old, v_a, v_b)
                };

                let barrier = Arc::new(Barrier::new(2));
                let b2 = barrier.clone();
                let mem_b = mem.unsafe_clone();
                let t = std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = mem_b;
                    ctx.thread_id = 3;
                    ctx.cpu.regs.fs_base = 0x3000;
                    b2.wait();
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x38000,
                            super::IDirect3DDevice9::SetTexture_stdcall,
                            &[dev, 0, tex_b]
                        ),
                        0
                    );
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x38000,
                            super::IDirect3DDevice9::SetStreamSource_stdcall,
                            &[dev, 0, vb_b, 0, 16]
                        ),
                        0
                    );
                });

                let mut ctx_a = context();
                ctx_a.memory = mem.unsafe_clone();
                ctx_a.thread_id = 2;
                ctx_a.cpu.regs.fs_base = 0x2000;
                barrier.wait();
                assert_eq!(
                    call_stdcall(
                        &mut ctx_a,
                        0x28000,
                        super::IDirect3DDevice9::SetTexture_stdcall,
                        &[dev, 0, tex_a]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx_a,
                        0x28000,
                        super::IDirect3DDevice9::SetStreamSource_stdcall,
                        &[dev, 0, vb_a, 0, 16]
                    ),
                    0
                );
                t.join().unwrap();

                {
                    let st = super::lock();
                    assert!(!st.objects.contains_key(&tex_old), "tex_old must be freed");
                    assert!(!st.objects.contains_key(&vb_old), "vb_old must be freed");
                    let bound_tex = st.textures.get(&0).copied().unwrap_or(0);
                    assert!(bound_tex == tex_a || bound_tex == tex_b);
                    let other_tex = if bound_tex == tex_a { tex_b } else { tex_a };
                    assert_eq!(st.objects.get(&bound_tex).unwrap().binds, 1);
                    assert_eq!(st.objects.get(&other_tex).unwrap().binds, 0);

                    let bound_vb = st.streams.get(&0).map_or(0, |s| s.0);
                    assert!(bound_vb == vb_a || bound_vb == vb_b);
                    let other_vb = if bound_vb == vb_a { vb_b } else { vb_a };
                    assert_eq!(st.objects.get(&bound_vb).unwrap().binds, 1);
                    assert_eq!(st.objects.get(&other_vb).unwrap().binds, 0);
                }

                // Clean up bindings and objects for next iteration.
                call_stdcall(
                    &mut ctx_a,
                    0x28000,
                    super::IDirect3DDevice9::SetTexture_stdcall,
                    &[dev, 0, 0],
                );
                call_stdcall(
                    &mut ctx_a,
                    0x28000,
                    super::IDirect3DDevice9::SetStreamSource_stdcall,
                    &[dev, 0, 0, 0, 0],
                );
                for obj in [tex_a, tex_b] {
                    call_stdcall(
                        &mut ctx_a,
                        0x28000,
                        super::IDirect3DTexture9::Release_stdcall,
                        &[obj],
                    );
                }
                for obj in [vb_a, vb_b] {
                    call_stdcall(
                        &mut ctx_a,
                        0x28000,
                        super::IDirect3DVertexBuffer9::Release_stdcall,
                        &[obj],
                    );
                }
            }
        },
    );
}

#[test]
fn h63_draw_between_lock_and_unlock_preserves_dirty() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h63_draw_between_lock_and_unlock_preserves_dirty"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let mut ctx = context();
            ctx.memory = mem.unsafe_clone();
            ctx.thread_id = 1;
            ctx.cpu.regs.fs_base = 0x1000;
            let (_d3d, dev) = create_test_device(&mut ctx, 0x20000);

            // 2D texture sub-rect writable LockRect -> interleaved upload clears dirty ->
            // guest writes pixel -> UnlockRect must re-mark dirty with the locked rect.
            let pptex = 0x36000u32;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DDevice9::CreateTexture_stdcall,
                    &[dev, 8, 8, 1, 0, 21, 1, pptex, 0]
                ),
                0
            );
            let tex = ctx.memory.read::<u32>(pptex);
            let surf = super::level(tex, 0, 0).unwrap();
            // Simulate the initial upload of the newly created MANAGED texture (which starts
            // whole-surface dirty) so LockRect below starts from a clean state.
            {
                let mut st = super::lock();
                let o = st.objects.get_mut(&surf).unwrap();
                o.dirty = false;
                o.dirty_rect = Some([0; 4]);
            }
            let rect = 0x36010u32;
            ctx.memory.write::<[i32; 4]>(rect, [2, 2, 6, 6]);
            let locked = 0x36020u32;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DTexture9::LockRect_stdcall,
                    &[tex, 0, locked, rect, 0]
                ),
                0
            );
            {
                let mut st = super::lock();
                let o = st.objects.get_mut(&surf).unwrap();
                assert!(o.dirty);
                assert_eq!(o.dirty_rect, Some([2, 2, 6, 6]));
                // Simulate an interleaved draw uploading the level while locked.
                o.dirty = false;
                o.dirty_rect = Some([0; 4]);
            }
            let [_, bits] = ctx.memory.read::<[u32; 2]>(locked);
            ctx.memory.write::<u32>(bits, 0xff12_3456);
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DTexture9::UnlockRect_stdcall,
                    &[tex, 0]
                ),
                0
            );
            {
                let st = super::lock();
                let o = st.objects.get(&surf).unwrap();
                assert!(o.dirty, "UnlockRect after writable lock must re-mark dirty");
                assert_eq!(o.dirty_rect, Some([2, 2, 6, 6]));
            }

            // Read-only lock must NOT re-mark dirty on UnlockRect (Halo perf invariant).
            {
                let mut st = super::lock();
                let o = st.objects.get_mut(&surf).unwrap();
                o.dirty = false;
                o.dirty_rect = Some([0; 4]);
            }
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DTexture9::LockRect_stdcall,
                    &[tex, 0, locked, 0, 0x10 /* D3DLOCK_READONLY */]
                ),
                0
            );
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DTexture9::UnlockRect_stdcall,
                    &[tex, 0]
                ),
                0
            );
            assert!(!super::lock().objects.get(&surf).unwrap().dirty);

            // Volume texture LockBox -> interleaved clear -> UnlockBox re-marks dirty.
            let ppvtex = 0x36030u32;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DDevice9::CreateVolumeTexture_stdcall,
                    &[dev, 4, 4, 4, 1, 0, 21, 1, ppvtex, 0]
                ),
                0
            );
            let vtex = ctx.memory.read::<u32>(ppvtex);
            let vol = super::level(vtex, 0, 0).unwrap();
            let lbox = 0x36040u32;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DVolumeTexture9::LockBox_stdcall,
                    &[vtex, 0, lbox, 0, 0]
                ),
                0
            );
            super::lock().objects.get_mut(&vol).unwrap().dirty = false;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DVolumeTexture9::UnlockBox_stdcall,
                    &[vtex, 0]
                ),
                0
            );
            assert!(super::lock().objects.get(&vol).unwrap().dirty);
        },
    );
}

#[test]
fn h65_concurrent_double_lock_rect_and_get_dc_refusal() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h65_concurrent_double_lock_rect_and_get_dc_refusal"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let (_d3d, dev, surf) = {
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                ctx.cpu.regs.fs_base = 0x1000;
                let (d3d, dev) = create_test_device(&mut ctx, 0x20000);
                let pp = 0x37000u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        0x20000,
                        super::IDirect3DDevice9::CreateOffscreenPlainSurface_stdcall,
                        &[dev, 8, 8, 21, 2 /* SYSTEMMEM */, pp, 0]
                    ),
                    0
                );
                (d3d, dev, ctx.memory.read::<u32>(pp))
            };
            let _ = dev;

            // Part A: concurrent double LockRect — exactly one succeeds, one returns INVALIDCALL.
            for iter in 0..20u32 {
                let barrier = Arc::new(Barrier::new(2));
                let b2 = barrier.clone();
                let mem_b = mem.unsafe_clone();
                let t = std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = mem_b;
                    ctx.thread_id = 3;
                    ctx.cpu.regs.fs_base = 0x3000;
                    b2.wait();
                    call_stdcall(
                        &mut ctx,
                        0x38000,
                        super::IDirect3DSurface9::LockRect_stdcall,
                        &[surf, 0x37100, 0, 0],
                    )
                });
                let mut ctx_a = context();
                ctx_a.memory = mem.unsafe_clone();
                ctx_a.thread_id = 2;
                ctx_a.cpu.regs.fs_base = 0x2000;
                barrier.wait();
                let hr_a = call_stdcall(
                    &mut ctx_a,
                    0x28000,
                    super::IDirect3DSurface9::LockRect_stdcall,
                    &[surf, 0x37110, 0, 0],
                );
                let hr_b = t.join().unwrap();
                let ok_count = usize::from(hr_a == 0) + usize::from(hr_b == 0);
                let fail_count = usize::from(hr_a == super::D3DERR_INVALIDCALL)
                    + usize::from(hr_b == super::D3DERR_INVALIDCALL);
                assert_eq!(
                    (ok_count, fail_count),
                    (1, 1),
                    "iter {iter}: hr_a={hr_a:#x} hr_b={hr_b:#x}"
                );
                assert_eq!(super::lock().objects.get(&surf).unwrap().locks, 1);
                assert_eq!(
                    call_stdcall(
                        &mut ctx_a,
                        0x28000,
                        super::IDirect3DSurface9::UnlockRect_stdcall,
                        &[surf]
                    ),
                    0
                );
                assert_eq!(super::lock().objects.get(&surf).unwrap().locks, 0);
            }

            // Part B: concurrent GetDC vs LockRect — exactly one succeeds, one fails.
            for iter in 0..20u32 {
                let barrier = Arc::new(Barrier::new(2));
                let b2 = barrier.clone();
                let mem_b = mem.unsafe_clone();
                let t = std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = mem_b;
                    ctx.thread_id = 3;
                    ctx.cpu.regs.fs_base = 0x3000;
                    b2.wait();
                    call_stdcall(
                        &mut ctx,
                        0x38000,
                        super::IDirect3DSurface9::GetDC_stdcall,
                        &[surf, 0x37200],
                    )
                });
                let mut ctx_a = context();
                ctx_a.memory = mem.unsafe_clone();
                ctx_a.thread_id = 2;
                ctx_a.cpu.regs.fs_base = 0x2000;
                barrier.wait();
                let hr_lock = call_stdcall(
                    &mut ctx_a,
                    0x28000,
                    super::IDirect3DSurface9::LockRect_stdcall,
                    &[surf, 0x37210, 0, 0],
                );
                let hr_dc = t.join().unwrap();
                let ok_count = usize::from(hr_lock == 0) + usize::from(hr_dc == 0);
                let fail_count = usize::from(hr_lock == super::D3DERR_INVALIDCALL)
                    + usize::from(hr_dc == super::D3DERR_INVALIDCALL);
                assert_eq!(
                    (ok_count, fail_count),
                    (1, 1),
                    "iter {iter}: hr_lock={hr_lock:#x} hr_dc={hr_dc:#x}"
                );
                assert_eq!(super::lock().objects.get(&surf).unwrap().locks, 1);
                if hr_dc == 0 {
                    let hdc = ctx_a.memory.read::<u32>(0x37200);
                    assert_ne!(hdc, 0);
                    assert_eq!(
                        call_stdcall(
                            &mut ctx_a,
                            0x28000,
                            super::IDirect3DSurface9::ReleaseDC_stdcall,
                            &[surf, hdc]
                        ),
                        0
                    );
                } else {
                    assert_eq!(
                        call_stdcall(
                            &mut ctx_a,
                            0x28000,
                            super::IDirect3DSurface9::UnlockRect_stdcall,
                            &[surf]
                        ),
                        0
                    );
                }
                assert_eq!(super::lock().objects.get(&surf).unwrap().locks, 0);
                assert!(super::lock().surface_dcs.is_empty());
            }
        },
    );
}

#[test]
fn h144_unlock_bumps_data_gen_for_sysmem_and_no_dirty_update() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h144_unlock_bumps_data_gen_for_sysmem_and_no_dirty_update"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let mut ctx = context();
            ctx.memory = mem.unsafe_clone();
            ctx.thread_id = 1;
            ctx.cpu.regs.fs_base = 0x1000;
            let (_d3d, dev) = create_test_device(&mut ctx, 0x20000);

            // 1. D3DPOOL_SYSTEMMEM 2D texture: writable LockRect -> interleaved draw records
            //    data_gen -> CPU writes -> UnlockRect must bump data_gen so the next draw uploads.
            let pptex = 0x38000u32;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DDevice9::CreateTexture_stdcall,
                    &[dev, 8, 8, 1, 0, 21, super::D3DPOOL_SYSTEMMEM, pptex, 0]
                ),
                0
            );
            let tex = ctx.memory.read::<u32>(pptex);
            let surf = super::level(tex, 0, 0).unwrap();
            let locked = 0x38010u32;
            let mut uploaded = Vec::new();

            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DTexture9::LockRect_stdcall,
                    &[tex, 0, locked, 0, 0]
                ),
                0
            );
            let gen_at_lock = super::lock().objects.get(&surf).unwrap().data_gen;
            // Interleaved draw uploads the locked level and caches `gen_at_lock`.
            assert!(super::sysmem_needs_upload(&mut uploaded, 0, gen_at_lock));
            assert!(!super::sysmem_needs_upload(&mut uploaded, 0, gen_at_lock));
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DTexture9::UnlockRect_stdcall,
                    &[tex, 0]
                ),
                0
            );
            let gen_after_unlock = super::lock().objects.get(&surf).unwrap().data_gen;
            assert_ne!(
                gen_after_unlock, gen_at_lock,
                "UnlockRect after writable lock must bump data_gen for SYSTEMMEM"
            );
            assert!(super::sysmem_needs_upload(
                &mut uploaded,
                0,
                gen_after_unlock
            ));

            // 2. D3DLOCK_NO_DIRTY_UPDATE on SYSTEMMEM: LockRect + UnlockRect must bump data_gen
            //    without re-marking `dirty`.
            super::lock().objects.get_mut(&surf).unwrap().dirty = false;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DTexture9::LockRect_stdcall,
                    &[tex, 0, locked, 0, 0x8000 /* D3DLOCK_NO_DIRTY_UPDATE */]
                ),
                0
            );
            let gen_ndu_lock = super::lock().objects.get(&surf).unwrap().data_gen;
            assert!(super::sysmem_needs_upload(&mut uploaded, 0, gen_ndu_lock));
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DTexture9::UnlockRect_stdcall,
                    &[tex, 0]
                ),
                0
            );
            {
                let st = super::lock();
                let o = st.objects.get(&surf).unwrap();
                assert!(
                    !o.dirty,
                    "UnlockRect after D3DLOCK_NO_DIRTY_UPDATE must not mark dirty"
                );
                assert_ne!(o.data_gen, gen_ndu_lock);
                assert!(super::sysmem_needs_upload(&mut uploaded, 0, o.data_gen));
            }

            // 3. D3DLOCK_READONLY must NOT bump data_gen or mark dirty on UnlockRect.
            let gen_before_ro = super::lock().objects.get(&surf).unwrap().data_gen;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DTexture9::LockRect_stdcall,
                    &[tex, 0, locked, 0, 0x10 /* D3DLOCK_READONLY */]
                ),
                0
            );
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DTexture9::UnlockRect_stdcall,
                    &[tex, 0]
                ),
                0
            );
            {
                let st = super::lock();
                let o = st.objects.get(&surf).unwrap();
                assert!(!o.dirty);
                assert_eq!(o.data_gen, gen_before_ro);
            }

            // 4. D3DPOOL_SYSTEMMEM VolumeTexture: UnlockBox bumps data_gen for both normal
            //    and D3DLOCK_NO_DIRTY_UPDATE writable locks.
            let ppvtex = 0x38030u32;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DDevice9::CreateVolumeTexture_stdcall,
                    &[dev, 4, 4, 4, 1, 0, 21, super::D3DPOOL_SYSTEMMEM, ppvtex, 0]
                ),
                0
            );
            let vtex = ctx.memory.read::<u32>(ppvtex);
            let vol = super::level(vtex, 0, 0).unwrap();
            let lbox = 0x38040u32;
            // 4a. Normal writable LockBox -> interleaved upload clears dirty -> UnlockBox bumps
            //     data_gen and re-marks dirty.
            super::lock().objects.get_mut(&vol).unwrap().dirty = false;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DVolumeTexture9::LockBox_stdcall,
                    &[vtex, 0, lbox, 0, 0]
                ),
                0
            );
            let vol_gen_norm = super::lock().objects.get(&vol).unwrap().data_gen;
            super::lock().objects.get_mut(&vol).unwrap().dirty = false;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DVolumeTexture9::UnlockBox_stdcall,
                    &[vtex, 0]
                ),
                0
            );
            {
                let st = super::lock();
                let o = st.objects.get(&vol).unwrap();
                assert!(o.dirty);
                assert_ne!(o.data_gen, vol_gen_norm);
            }
            // 4b. D3DLOCK_NO_DIRTY_UPDATE LockBox -> UnlockBox bumps data_gen without marking dirty.
            super::lock().objects.get_mut(&vol).unwrap().dirty = false;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DVolumeTexture9::LockBox_stdcall,
                    &[vtex, 0, lbox, 0, 0x8000 /* D3DLOCK_NO_DIRTY_UPDATE */]
                ),
                0
            );
            let vol_gen_lock = super::lock().objects.get(&vol).unwrap().data_gen;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x20000,
                    super::IDirect3DVolumeTexture9::UnlockBox_stdcall,
                    &[vtex, 0]
                ),
                0
            );
            {
                let st = super::lock();
                let o = st.objects.get(&vol).unwrap();
                assert!(!o.dirty);
                assert_ne!(o.data_gen, vol_gen_lock);
            }
        },
    );
}
