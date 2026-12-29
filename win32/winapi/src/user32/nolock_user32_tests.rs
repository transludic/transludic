//! Concurrent multi-thread tests verifying that self-locked `user32` exports run without
//! blocking on `WINAPI_GIL`, release `user32::STATE` before `call_guest`, and obey the
//! lock-rank DAG under `THESEUS_STRICT_LOCKS=1`.

use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

use runtime::{Context, Memory};

use crate::test_util::{CALLBACK_4, ON_CALLBACK, context, in_own_process_with_env, push_call};
use crate::user32::{
    CreateWindowExA_stdcall, DestroyWindow_stdcall, DispatchMessageA_stdcall, GetCursorPos_stdcall,
    GetDC_stdcall, GetPropA_stdcall, GetQueueStatus_stdcall, GetWindowRect_stdcall,
    PeekMessageA_stdcall, PostMessageA_stdcall, RegisterClassExA_stdcall, ReleaseDC_stdcall,
    SendMessageA_stdcall, SetCursorPos_stdcall, SetPropA_stdcall,
};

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
    let mut mem = Memory::leak_new(16 << 20);
    mem.null_page = false;
    crate::kernel32::init_state(0, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(16 << 20);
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

fn register_class_and_window(ctx: &mut Context, sp: u32, scratch: u32) -> u32 {
    let cls_name = scratch;
    let wcx = scratch + 0x40;
    crate::guest::write_bytes(&mut ctx.memory, cls_name, b"NolockUser32Cls\0");
    // WNDCLASSEXA (48 bytes): cbSize=48, lpfnWndProc=CALLBACK_4, hInstance=0x400000, lpszClassName
    let raw: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, cls_name, 0];
    ctx.memory.write(wcx, raw);
    let atom = call_stdcall(ctx, sp, RegisterClassExA_stdcall, &[wcx]);
    assert_ne!(atom, 0, "RegisterClassExA failed");

    let hwnd = call_stdcall(
        ctx,
        sp,
        CreateWindowExA_stdcall,
        &[
            0,
            cls_name,
            cls_name,
            0x00cf_0000, // WS_OVERLAPPEDWINDOW
            10,
            20,
            320,
            240,
            0,
            0,
            0x40_0000,
            0,
        ],
    );
    assert_ne!(hwnd, 0, "CreateWindowExA failed");
    hwnd
}

#[test]
fn user32_window_messages_and_send_run_while_another_thread_holds_gil() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::user32_window_messages_and_send_run_while_another_thread_holds_gil"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
            ("THESEUS_CLASS_WINDOWS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();

            // Thread A holds WINAPI_GIL for the entire duration of the test.
            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingUser32Test");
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
                ctx.thread_id = 1;
                ctx.cpu.regs.fs_base = 0x1000;
                let sp = 0x2_0000u32;
                let scratch = 0x3_0000u32;
                let rect_buf = 0x3_0200u32;
                let msg_buf = 0x3_0240u32;
                let prop_name = 0x3_0280u32;
                let pt_buf = 0x3_02c0u32;
                let nested_rect = 0x3_0300u32;

                // Install a guest WndProc that re-enters GetWindowRect on WM_USER+7 to prove
                // user32::STATE is released before call_guest.
                ON_CALLBACK.with(|c| {
                    *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, args| {
                        let (hwnd, msg, wparam) = (args[0], args[1], args[2]);
                        if msg == 0x0407 {
                            let ok = crate::user32::GetWindowRect(
                                ctx,
                                crate::user32::HWND::from_raw(hwnd),
                                crate::Ptr::new(nested_rect),
                            );
                            assert!(ok);
                            ctx.cpu.regs.eax = wparam.wrapping_mul(3).wrapping_add(1);
                        } else if msg == 0x0081 {
                            // WM_NCCREATE must return non-zero to allow window creation.
                            ctx.cpu.regs.eax = 1;
                        } else {
                            ctx.cpu.regs.eax = 0;
                        }
                    }));
                });

                let hwnd = register_class_and_window(&mut ctx, sp, scratch);

                // GetWindowRect without GIL.
                assert_ne!(
                    call_stdcall(&mut ctx, sp, GetWindowRect_stdcall, &[hwnd, rect_buf]),
                    0
                );
                let rc: [i32; 4] = ctx.memory.read(rect_buf);
                assert_eq!(rc, [10, 20, 330, 260]);

                // SetPropA / GetPropA without GIL.
                crate::guest::write_bytes(&mut ctx.memory, prop_name, b"TestProp\0");
                assert_ne!(
                    call_stdcall(&mut ctx, sp, SetPropA_stdcall, &[hwnd, prop_name, 0x1234]),
                    0
                );
                assert_eq!(
                    call_stdcall(&mut ctx, sp, GetPropA_stdcall, &[hwnd, prop_name]),
                    0x1234
                );

                // PostMessageA / GetQueueStatus / PeekMessageA / DispatchMessageA without GIL.
                assert_ne!(
                    call_stdcall(&mut ctx, sp, PostMessageA_stdcall, &[hwnd, 0x0407, 11, 0]),
                    0
                );
                assert_ne!(
                    call_stdcall(&mut ctx, sp, GetQueueStatus_stdcall, &[0x0008]),
                    0
                );
                assert_ne!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        PeekMessageA_stdcall,
                        &[msg_buf, hwnd, 0x0407, 0x0407, 1]
                    ),
                    0
                );
                assert_eq!(ctx.memory.read::<u32>(msg_buf + 4), 0x0407);
                assert_eq!(ctx.memory.read::<u32>(msg_buf + 8), 11);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, DispatchMessageA_stdcall, &[msg_buf]),
                    34
                );

                // SendMessageA re-entering GetWindowRect while WINAPI_GIL is held.
                assert_eq!(
                    call_stdcall(&mut ctx, sp, SendMessageA_stdcall, &[hwnd, 0x0407, 100, 0]),
                    301
                );
                assert_eq!(ctx.memory.read::<[i32; 4]>(nested_rect), [10, 20, 330, 260]);

                // SetCursorPos / GetCursorPos without GIL.
                assert_ne!(
                    call_stdcall(&mut ctx, sp, SetCursorPos_stdcall, &[77, 88]),
                    0
                );
                assert_ne!(
                    call_stdcall(&mut ctx, sp, GetCursorPos_stdcall, &[pt_buf]),
                    0
                );
                assert_eq!(ctx.memory.read::<[i32; 2]>(pt_buf), [77, 88]);

                // GetDC / ReleaseDC exercises USER32 (35) <-> GDI32 (36) rank ordering.
                let hdc = call_stdcall(&mut ctx, sp, GetDC_stdcall, &[hwnd]);
                assert_ne!(hdc, 0);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, ReleaseDC_stdcall, &[hwnd, hdc]),
                    1
                );

                assert_ne!(
                    call_stdcall(&mut ctx, sp, DestroyWindow_stdcall, &[hwnd]),
                    0
                );
                done_tx.send(()).unwrap();
            });

            done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("user32 nolock calls deadlocked waiting on WINAPI_GIL");
            let _ = release_tx.send(());
            worker.join().unwrap();
            holder.join().unwrap();
        },
    );
}

#[test]
fn concurrent_post_peek_and_window_queries_under_strict_locks() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::concurrent_post_peek_and_window_queries_under_strict_locks"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
            ("THESEUS_CLASS_WINDOWS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();

            let mut main_ctx = context();
            main_ctx.memory = mem.unsafe_clone();
            main_ctx.thread_id = 1;
            main_ctx.cpu.regs.fs_base = 0x1000;
            let hwnd = register_class_and_window(&mut main_ctx, 0x1_8000, 0x2_8000);

            // Hold WINAPI_GIL on a separate thread while two workers hammer user32 concurrently.
            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingUser32Stress");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            const N: u32 = 80;
            let barrier = Arc::new(Barrier::new(2));

            let b1 = barrier.clone();
            let m1 = mem.unsafe_clone();
            let poster = std::thread::spawn(move || {
                let mut ctx = context();
                ctx.memory = m1;
                ctx.thread_id = 2;
                ctx.cpu.regs.fs_base = 0x2000;
                let sp = 0x2_0000u32;
                let rc = 0x3_1000u32;
                let pt = 0x3_1040u32;
                b1.wait();
                for i in 0..N {
                    assert_ne!(
                        call_stdcall(
                            &mut ctx,
                            sp,
                            PostMessageA_stdcall,
                            &[hwnd, 0x0410, i, i + 1]
                        ),
                        0
                    );
                    assert_ne!(
                        call_stdcall(&mut ctx, sp, GetWindowRect_stdcall, &[hwnd, rc]),
                        0
                    );
                    let hdc = call_stdcall(&mut ctx, sp, GetDC_stdcall, &[hwnd]);
                    assert_ne!(hdc, 0);
                    assert_eq!(
                        call_stdcall(&mut ctx, sp, ReleaseDC_stdcall, &[hwnd, hdc]),
                        1
                    );
                    assert_ne!(
                        call_stdcall(&mut ctx, sp, SetCursorPos_stdcall, &[i as i32 as u32, 50]),
                        0
                    );
                    assert_ne!(call_stdcall(&mut ctx, sp, GetCursorPos_stdcall, &[pt]), 0);
                }
            });

            let b2 = barrier.clone();
            let m2 = mem.unsafe_clone();
            let (done_tx, done_rx) = mpsc::channel();
            let peeker = std::thread::spawn(move || {
                let mut ctx = context();
                ctx.memory = m2;
                ctx.thread_id = 1;
                ctx.cpu.regs.fs_base = 0x1000;
                let sp = 0x2_4000u32;
                let msg_buf = 0x3_2000u32;
                let rc = 0x3_2040u32;
                let mut seen = 0u32;
                b2.wait();
                while seen < N {
                    if call_stdcall(
                        &mut ctx,
                        sp,
                        PeekMessageA_stdcall,
                        &[msg_buf, hwnd, 0x0410, 0x0410, 1],
                    ) != 0
                    {
                        let wparam = ctx.memory.read::<u32>(msg_buf + 8);
                        let lparam = ctx.memory.read::<u32>(msg_buf + 12);
                        assert_eq!(wparam, seen);
                        assert_eq!(lparam, seen + 1);
                        seen += 1;
                    } else {
                        assert_ne!(
                            call_stdcall(&mut ctx, sp, GetWindowRect_stdcall, &[hwnd, rc]),
                            0
                        );
                        std::thread::yield_now();
                    }
                }
                done_tx.send(seen).unwrap();
            });

            let got = done_rx
                .recv_timeout(Duration::from_secs(10))
                .expect("concurrent user32 post/peek deadlocked");
            assert_eq!(got, N);
            let _ = release_tx.send(());
            poster.join().unwrap();
            peeker.join().unwrap();
            holder.join().unwrap();
        },
    );
}

/// H87: `ensure_system_class` and `register_class_ex` must check and insert atomically under one
/// `user32` lock so concurrent callers never get ERROR_CLASS_DOES_NOT_EXIST (1407) on a builtin
/// class or duplicate registrations instead of ERROR_CLASS_ALREADY_EXISTS (1410).
#[test]
fn h87_concurrent_system_class_and_register_class_ex_are_atomic() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h87_concurrent_system_class_and_register_class_ex_are_atomic"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
            ("THESEUS_CLASS_WINDOWS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();

            // Part 1: Concurrent first-use lookup of builtin system classes.
            for (idx, cls) in ["STATIC", "EDIT", "BUTTON", "LISTBOX", "COMBOBOX"]
                .iter()
                .enumerate()
            {
                let name_ptr = 0x3_0000 + (idx as u32) * 0x100;
                let mut bytes = cls.as_bytes().to_vec();
                bytes.push(0);
                crate::guest::write_bytes(&mut mem, name_ptr, &bytes);

                let b = Arc::new(Barrier::new(2));
                let b2 = b.clone();
                let m2 = mem.unsafe_clone();
                let t2 = std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = m2;
                    ctx.thread_id = 2;
                    ctx.cpu.regs.fs_base = 0x2000;
                    let wcx = 0x3_4000u32;
                    ctx.memory.write::<u32>(wcx, 48);
                    b2.wait();
                    let ok = call_stdcall(
                        &mut ctx,
                        0x2_0000,
                        super::GetClassInfoExA_stdcall,
                        &[0, name_ptr, wcx],
                    );
                    let err = crate::kernel32::GetLastError(&mut ctx);
                    (ok, err)
                });

                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                ctx.cpu.regs.fs_base = 0x1000;
                let wcx = 0x3_2000u32;
                ctx.memory.write::<u32>(wcx, 48);
                b.wait();
                let ok1 = call_stdcall(
                    &mut ctx,
                    0x1_8000,
                    super::GetClassInfoExA_stdcall,
                    &[0, name_ptr, wcx],
                );
                let err1 = crate::kernel32::GetLastError(&mut ctx);
                let (ok2, err2) = t2.join().unwrap();
                assert_ne!(
                    ok1, 0,
                    "H87: thread 1 failed on system class {cls} (err={err1})"
                );
                assert_ne!(
                    ok2, 0,
                    "H87: thread 2 failed on system class {cls} (err={err2})"
                );

                let lower = cls.to_ascii_lowercase();
                let count = super::lock()
                    .windows
                    .classes
                    .iter()
                    .filter(|c| c.name == lower)
                    .count();
                assert_eq!(count, 1, "H87: system class {cls} inserted {count} times");
            }

            // Part 2: Concurrent RegisterClassExA for the same name must produce exactly one
            // success and one ERROR_CLASS_ALREADY_EXISTS (1410).
            for round in 0..16u32 {
                let name = format!("H87RaceCls{round}\0");
                let name_ptr = 0x3_6000 + round * 0x100;
                crate::guest::write_bytes(&mut mem, name_ptr, name.as_bytes());
                let wcx1 = 0x3_8000 + round * 0x80;
                let wcx2 = 0x3_9000 + round * 0x80;
                let raw: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x400000, 0, 0, 0, 0, name_ptr, 0];
                mem.write(wcx1, raw);
                mem.write(wcx2, raw);

                let b = Arc::new(Barrier::new(2));
                let b2 = b.clone();
                let m2 = mem.unsafe_clone();
                let t2 = std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = m2;
                    ctx.thread_id = 2;
                    ctx.cpu.regs.fs_base = 0x2000;
                    b2.wait();
                    let atom = call_stdcall(&mut ctx, 0x2_0000, RegisterClassExA_stdcall, &[wcx2]);
                    let err = crate::kernel32::GetLastError(&mut ctx);
                    (atom, err)
                });

                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                ctx.cpu.regs.fs_base = 0x1000;
                b.wait();
                let atom1 = call_stdcall(&mut ctx, 0x1_8000, RegisterClassExA_stdcall, &[wcx1]);
                let err1 = crate::kernel32::GetLastError(&mut ctx);
                let (atom2, err2) = t2.join().unwrap();

                match (atom1 != 0, atom2 != 0) {
                    (true, false) => assert_eq!(err2, 1410, "H87: loser must get 1410"),
                    (false, true) => assert_eq!(err1, 1410, "H87: loser must get 1410"),
                    other => panic!(
                        "H87: round {round} expected exactly one RegisterClassExA winner, got {other:?} (a1={atom1}, e1={err1}, a2={atom2}, e2={err2})"
                    ),
                }
                let lower = format!("h87racecls{round}");
                let count = super::lock()
                    .windows
                    .classes
                    .iter()
                    .filter(|c| c.name == lower)
                    .count();
                assert_eq!(count, 1, "H87: duplicate class registered for {lower}");
            }
        },
    );
}

/// H88: `erase_background` must hold `user32::lock()` across pixel writes so a concurrent
/// `Window::fit` cannot free or reallocate the host window's pixel buffer underneath.
#[test]
fn h88_erase_background_serializes_with_window_fit() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h88_erase_background_serializes_with_window_fit"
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

            const WM_ERASEBKGND: u32 = 0x0014;
            let hwnd = super::create_host_window("h88", 64, 64).to_raw();
            {
                let mut st = super::lock();
                st.wndclass = Some(super::WndClass {
                    wndproc: ctx.indirect32(CALLBACK_4),
                    background: Some(crate::gdi32::Brush(crate::gdi32::COLORREF::from_rgb(
                        0x12, 0x34, 0x56,
                    ))),
                });
                if let Some(win) = st.window.as_mut() {
                    let _ = win.try_ensure_pixels(&mut ctx);
                }
            }

            // Part 1: Forced-order check — while Thread 1 holds `user32::lock()` (as during
            // `Window::fit`), Thread 2's `WM_ERASEBKGND` cannot proceed until released.
            let b = Arc::new(Barrier::new(2));
            let (done_tx, done_rx) = mpsc::channel();
            let b_w = b.clone();
            let m_w = mem.unsafe_clone();
            let eraser = std::thread::spawn(move || {
                let mut wctx = context();
                wctx.memory = m_w;
                wctx.thread_id = 2;
                wctx.cpu.regs.fs_base = 0x2000;
                b_w.wait();
                let r = call_stdcall(
                    &mut wctx,
                    0x2_0000,
                    super::DefWindowProcA_stdcall,
                    &[hwnd, WM_ERASEBKGND, 0, 0],
                );
                done_tx.send(r).unwrap();
            });

            let st = super::lock();
            b.wait();
            assert!(
                done_rx.try_recv().is_err(),
                "H88: erase_background completed while user32::lock() was held"
            );
            drop(st);
            assert_eq!(
                done_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                1,
                "H88: WM_ERASEBKGND should return TRUE"
            );
            eraser.join().unwrap();

            // Part 2: Concurrent `WM_ERASEBKGND` vs `Window::fit` resizes synchronized at a Barrier.
            let b2 = Arc::new(Barrier::new(2));
            let b2_w = b2.clone();
            let m2 = mem.unsafe_clone();
            let resizer = std::thread::spawn(move || {
                let mut wctx = context();
                wctx.memory = m2;
                wctx.thread_id = 3;
                wctx.cpu.regs.fs_base = 0x3000;
                b2_w.wait();
                for i in 0..40u32 {
                    let dim = 32 + (i % 4) * 16;
                    let mut st = super::lock();
                    if let Some(win) = st.window.as_mut() {
                        win.fit(&mut wctx, dim, dim);
                    }
                }
            });

            b2.wait();
            for _ in 0..40 {
                let r = call_stdcall(
                    &mut ctx,
                    0x1_8000,
                    super::DefWindowProcA_stdcall,
                    &[hwnd, WM_ERASEBKGND, 0, 0],
                );
                assert_eq!(r, 1);
            }
            resizer.join().unwrap();
        },
    );
}

/// H98: `poll_host` / `poll_host_all` must dequeue `SendInput` and scripted events under
/// `user32::lock()` alongside enqueueing them so concurrent pollers cannot reorder events.
#[test]
fn h98_concurrent_poll_host_preserves_injected_input_order() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h98_concurrent_poll_host_preserves_injected_input_order"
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
            let hwnd = super::create_host_window("h98", 64, 64).to_raw();

            let key_msg = |vk: u8| {
                host::Message::KeyDown(host::KeyMessage {
                    vkey: vk,
                    scancode: vk,
                    extended: false,
                    repeat: false,
                    time: None,
                })
            };

            // Forced-order proof: while Thread 1 holds `user32::lock()`, Thread 2 calling
            // `poll_host_all()` must NOT dequeue `INJECTED` before acquiring `user32::lock()`.
            super::input::inject_host(key_msg(0x41)); // 'A'
            let b = Arc::new(Barrier::new(2));
            let (done_tx, done_rx) = mpsc::channel();
            let b_w = b.clone();
            let poller = std::thread::spawn(move || {
                b_w.wait();
                super::poll_host_all();
                done_tx.send(()).unwrap();
            });

            let st = super::lock();
            b.wait();
            // Even after Thread 2 starts polling, `INJECTED` cannot have been drained yet because
            // `poll_host_all` takes `user32::lock()` BEFORE `take_injected()`.
            std::thread::yield_now();
            assert!(
                super::input::has_injected(),
                "H98: poll_host_all drained INJECTED before acquiring user32::lock()"
            );
            super::input::inject_host(key_msg(0x42)); // 'B'
            assert!(done_rx.try_recv().is_err());
            drop(st);

            done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            poller.join().unwrap();

            // Verify 'A' was enqueued before 'B' in the message queue.
            let msg_buf = 0x3_0000u32;
            let mut vks = Vec::new();
            while call_stdcall(
                &mut ctx,
                0x1_8000,
                PeekMessageA_stdcall,
                &[
                    msg_buf,
                    hwnd,
                    super::WM::KEYDOWN as u32,
                    super::WM::KEYDOWN as u32,
                    1,
                ],
            ) != 0
            {
                vks.push(ctx.memory.read::<u32>(msg_buf + 8));
            }
            assert_eq!(vks, vec![0x41, 0x42], "H98: injected keys reordered");
        },
    );
}
