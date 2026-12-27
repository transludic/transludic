//! Concurrent multi-thread tests verifying that hot `opengl32` `gl*` exports and
//! `wglGetCurrentContext`/`wglGetCurrentDC` run under `#[dllexport(nolock)]` without
//! blocking on `WINAPI_GIL`, under `THESEUS_STRICT_LOCKS=1`.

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
    for i in 1u32..=6 {
        let teb = i * 0x1000;
        mem.write::<u32>(teb + 0x18, teb);
        mem.write::<u32>(teb + 0x24, i);
    }
    mem
}

#[test]
fn gl_hot_calls_run_while_another_thread_holds_gil() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::gl_hot_calls_run_while_another_thread_holds_gil"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingGlTest");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            let rc = super::contexts::create();
            assert_ne!(rc, 0);
            let (done_tx, done_rx) = mpsc::channel();
            let worker_mem = mem.unsafe_clone();
            let worker = std::thread::spawn(move || {
                let mut ctx = context();
                ctx.memory = worker_mem;
                ctx.thread_id = 2;
                ctx.cpu.regs.fs_base = 0x2000;
                let sp = 0x20000u32;

                // opengl32::STATE (rank 35) + TLS calls must not touch WINAPI_GIL
                // (glGetString is NULL without a current context.)
                assert!(super::contexts::make_current(rc));
                let vendor = call_stdcall(&mut ctx, sp, super::glGetString_stdcall, &[0x1f00]);
                assert_ne!(vendor, 0);
                let tex_out = 0x30000u32;
                call_stdcall(&mut ctx, sp, super::glGenTextures_stdcall, &[4, tex_out]);
                assert_ne!(ctx.memory.read::<u32>(tex_out), 0);
                let _ = call_stdcall(&mut ctx, sp, super::glGetError_stdcall, &[]);
                let _ = call_stdcall(&mut ctx, sp, super::glIsEnabled_stdcall, &[0x0b71]);
                let _ = call_stdcall(&mut ctx, sp, super::wglGetCurrentContext_stdcall, &[]);
                let _ = call_stdcall(&mut ctx, sp, super::wglGetCurrentDC_stdcall, &[]);

                // Hot GL state / matrix / immediate-mode calls
                call_stdcall(&mut ctx, sp, super::glMatrixMode_stdcall, &[0x1700]);
                call_stdcall(&mut ctx, sp, super::glLoadIdentity_stdcall, &[]);
                call_stdcall(&mut ctx, sp, super::glPushMatrix_stdcall, &[]);
                call_stdcall(&mut ctx, sp, super::glPopMatrix_stdcall, &[]);
                call_stdcall(&mut ctx, sp, super::glViewport_stdcall, &[0, 0, 64, 64]);
                call_stdcall(&mut ctx, sp, super::glScissor_stdcall, &[0, 0, 64, 64]);
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::glClearColor_stdcall,
                    &[
                        0.0f32.to_bits(),
                        0.5f32.to_bits(),
                        1.0f32.to_bits(),
                        1.0f32.to_bits(),
                    ],
                );
                call_stdcall(&mut ctx, sp, super::glEnable_stdcall, &[0x0b71]);
                call_stdcall(&mut ctx, sp, super::glDisable_stdcall, &[0x0b71]);
                call_stdcall(&mut ctx, sp, super::glBlendFunc_stdcall, &[0x0302, 0x0303]);
                call_stdcall(&mut ctx, sp, super::glDepthFunc_stdcall, &[0x0203]);
                call_stdcall(&mut ctx, sp, super::glBindTexture_stdcall, &[0x0de1, 1]);
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::glBegin_stdcall,
                    &[4 /* GL_TRIANGLES */],
                );
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::glColor4f_stdcall,
                    &[
                        1.0f32.to_bits(),
                        1.0f32.to_bits(),
                        1.0f32.to_bits(),
                        1.0f32.to_bits(),
                    ],
                );
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::glVertex3f_stdcall,
                    &[0.0f32.to_bits(), 0.0f32.to_bits(), 0.0f32.to_bits()],
                );
                call_stdcall(&mut ctx, sp, super::glEnd_stdcall, &[]);
                call_stdcall(&mut ctx, sp, super::glFlush_stdcall, &[]);
                assert!(super::contexts::release());

                done_tx.send(()).unwrap();
            });

            done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("nolock opengl32 calls must not block on WINAPI_GIL");
            let _ = release_tx.send(());
            worker.join().unwrap();
            holder.join().unwrap();
        },
    );
}

#[test]
fn concurrent_gl_state_stress() {
    in_own_process_with_env(
        concat!(module_path!(), "::concurrent_gl_state_stress"),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingGlStress");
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
                let rc = super::contexts::create();
                assert_ne!(rc, 0);
                joins.push(std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = tmem;
                    ctx.thread_id = (tid + 2) as u32;
                    ctx.cpu.regs.fs_base = 0x2000 + (tid as u32) * 0x1000;
                    let sp = 0x40000 + (tid as u32) * 0x10000;
                    let base = 0x80000 + (tid as u32) * 0x1000;

                    assert!(super::contexts::make_current(rc));
                    b.wait();
                    for _ in 0..30 {
                        let s = call_stdcall(&mut ctx, sp, super::glGetString_stdcall, &[0x1f00]);
                        assert_ne!(s, 0);
                        call_stdcall(&mut ctx, sp, super::glGenTextures_stdcall, &[2, base]);
                        let t0 = ctx.memory.read::<u32>(base);
                        let t1 = ctx.memory.read::<u32>(base + 4);
                        assert!(t0 > 0 && t1 > t0);
                        call_stdcall(&mut ctx, sp, super::glMatrixMode_stdcall, &[0x1700]);
                        call_stdcall(&mut ctx, sp, super::glLoadIdentity_stdcall, &[]);
                    }
                    assert!(super::contexts::release());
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
fn gl_gen_lists_share_group_no_overlap() {
    in_own_process_with_env(
        concat!(module_path!(), "::gl_gen_lists_share_group_no_overlap"),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let rc1 = super::contexts::create();
            let rc2 = super::contexts::create();
            assert_ne!(rc1, 0);
            assert_ne!(rc2, 0);
            assert!(super::contexts::share(rc1, rc2));

            let barrier = Arc::new(Barrier::new(2));
            let b2 = barrier.clone();
            let mem2 = mem.unsafe_clone();
            let t2 = std::thread::spawn(move || {
                let mut ctx = context();
                ctx.memory = mem2;
                ctx.thread_id = 3;
                ctx.cpu.regs.fs_base = 0x3000;
                let sp = 0x38000u32;
                assert!(super::contexts::make_current(rc2));
                b2.wait();
                let mut got = Vec::new();
                for _ in 0..20 {
                    let first = call_stdcall(&mut ctx, sp, super::glGenLists_stdcall, &[4]);
                    assert_ne!(first, 0);
                    got.extend(first..first + 4);
                }
                assert!(super::contexts::release());
                got
            });

            let mut ctx1 = context();
            ctx1.memory = mem.unsafe_clone();
            ctx1.thread_id = 2;
            ctx1.cpu.regs.fs_base = 0x2000;
            let sp1 = 0x28000u32;
            assert!(super::contexts::make_current(rc1));
            barrier.wait();
            let mut got1 = Vec::new();
            for _ in 0..20 {
                let first = call_stdcall(&mut ctx1, sp1, super::glGenLists_stdcall, &[4]);
                assert_ne!(first, 0);
                got1.extend(first..first + 4);
            }
            assert!(super::contexts::release());
            let got2 = t2.join().unwrap();
            assert!(super::contexts::delete(rc1));
            assert!(super::contexts::delete(rc2));

            let mut all = std::collections::HashSet::new();
            for id in got1.into_iter().chain(got2) {
                assert!(
                    all.insert(id),
                    "glGenLists in a share group handed out duplicate list id {id}"
                );
            }
            assert_eq!(all.len(), 160);
        },
    );
}
