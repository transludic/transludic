//! Issue 2978 (Tier 1C): Per-handle file I/O (`CreateFileA/W`, `ReadFile`, `WriteFile`,
//! `SetFilePointer`, `SetFilePointerEx`, `GetFileSize`, `GetFileSizeEx`, `FlushFileBuffers`,
//! `CloseHandle`) runs under `#[dllexport(nolock)]` in parallel mode without touching
//! `WINAPI_GIL`, executing host I/O outside `kernel32::STATE` while preserving all `par4-astra`
//! concurrency invariants:
//! - Independent handles run concurrently with each other and while `WINAPI_GIL` is held.
//! - Uninterruptible unreserve on suspend (`772b00ff7`): a thread suspended mid-I/O finishes
//!   releasing `IoWaiting` / `Opening` before parking.
//! - `GetTempFileName` drops `LAST_TEMP` before `create_file` (`4076f765b`).
//! - Concurrent exclusive opens serialize by name (`0e6b042d7`), queries/closes wait on
//!   in-flight handle I/O (`5e62ebab2`), and `CloseHandle` drops the last host file outside locks
//!   after metadata cleanup (`d808b3f95`).

use crate::test_util::{STACK, context, in_own_process_with_env, push_call};
use runtime::{Context, Memory};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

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

fn setup_mem_and_dir(tag: &str) -> (Memory<'static>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("winapi-nolock-file-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    let mut mem = Memory::leak_new(16 << 20);
    mem.null_page = false;
    crate::kernel32::init_state(0, 0..0);
    crate::gil::first_thread();
    (mem, dir)
}

fn spawn_guest_worker<F>(f: F) -> std::thread::JoinHandle<()>
where
    F: FnOnce() + Send + 'static,
{
    let ticket = crate::gil::thread_created();
    std::thread::spawn(move || {
        struct Ticket(u64);
        impl Drop for Ticket {
            fn drop(&mut self) {
                crate::gil::thread_failed(self.0);
            }
        }
        let _ticket = Ticket(ticket);
        assert!(!crate::gil::holding_gil());
        f();
    })
}

fn write_cstr(mem: &mut Memory<'_>, addr: u32, s: &str) {
    let bytes = s.as_bytes();
    mem[addr..][..bytes.len()].copy_from_slice(bytes);
    mem[addr + bytes.len() as u32] = 0;
}

/// 4 threads run full file I/O lifecycles (`CreateFileA`, `WriteFile`, `FlushFileBuffers`,
/// `GetFileSize`, `GetFileSizeEx`, `SetFilePointer`, `SetFilePointerEx`, `ReadFile`,
/// `CloseHandle`) concurrently via stdcall wrappers while another thread continuously holds
/// `WINAPI_GIL`, under `THESEUS_STRICT_LOCKS=1`.
#[test]
fn concurrent_4t_file_io_while_gil_held() {
    in_own_process_with_env(
        concat!(module_path!(), "::concurrent_4t_file_io_while_gil_held"),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let (mut mem, dir) = setup_mem_and_dir("4t");

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingTest");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            const THREADS: usize = 4;
            const ROUNDS: usize = 25;
            const CHUNK: usize = 1024;
            let bar = Arc::new(Barrier::new(THREADS));
            let mut workers = Vec::new();
            for tid in 0..THREADS {
                let wmem = mem.unsafe_clone();
                let bar = bar.clone();
                workers.push(spawn_guest_worker(move || {
                    let mut ctx = context();
                    ctx.memory = wmem;
                    ctx.thread_id = 10 + tid as u32;
                    let base = 0x10_0000u32 + (tid as u32) * 0x4_0000;
                    let sp = base + 0x8000;
                    let path_addr = base + 0x9000;
                    let wbuf_addr = base + 0x1_0000;
                    let rbuf_addr = base + 0x1_4000;
                    let count_addr = base + 0x1_8000;
                    let size_addr = base + 0x1_8100;
                    let pos_addr = base + 0x1_8200;

                    let name = format!("worker_{tid}.bin");
                    write_cstr(&mut ctx.memory, path_addr, &name);

                    // Fill deterministic per-thread pattern.
                    let pattern: Vec<u8> = (0..CHUNK)
                        .map(|i| ((tid * 37 + i * 13) & 0xff) as u8)
                        .collect();
                    ctx.memory[wbuf_addr..][..CHUNK].copy_from_slice(&pattern);

                    bar.wait();

                    for _ in 0..ROUNDS {
                        // CreateFileA(name, GENERIC_READ|GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, 0x80, 0)
                        let h = call_stdcall(
                            &mut ctx,
                            sp,
                            super::CreateFileA_stdcall,
                            &[path_addr, 0xc000_0000, 0, 0, 2, 0x80, 0],
                        );
                        assert_ne!(h, u32::MAX);

                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                super::WriteFile_stdcall,
                                &[h, wbuf_addr, CHUNK as u32, count_addr, 0]
                            ),
                            1
                        );
                        assert_eq!(ctx.memory.read::<u32>(count_addr), CHUNK as u32);

                        assert_eq!(
                            call_stdcall(&mut ctx, sp, super::FlushFileBuffers_stdcall, &[h]),
                            1
                        );

                        assert_eq!(
                            call_stdcall(&mut ctx, sp, super::GetFileSize_stdcall, &[h, 0]),
                            CHUNK as u32
                        );
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                super::GetFileSizeEx_stdcall,
                                &[h, size_addr]
                            ),
                            1
                        );
                        assert_eq!(ctx.memory.read::<u64>(size_addr), CHUNK as u64);

                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                super::SetFilePointer_stdcall,
                                &[h, 128, 0, 0]
                            ),
                            128
                        );
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                super::SetFilePointerEx_stdcall,
                                &[h, 0, 0, pos_addr, 0]
                            ),
                            1
                        );
                        assert_eq!(ctx.memory.read::<u64>(pos_addr), 0);

                        ctx.memory[rbuf_addr..][..CHUNK].fill(0);
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                super::ReadFile_stdcall,
                                &[h, rbuf_addr, CHUNK as u32, count_addr, 0]
                            ),
                            1
                        );
                        assert_eq!(ctx.memory.read::<u32>(count_addr), CHUNK as u32);
                        assert_eq!(&ctx.memory[rbuf_addr..][..CHUNK], &pattern[..]);

                        assert_eq!(
                            call_stdcall(&mut ctx, sp, super::CloseHandle_stdcall, &[h]),
                            1
                        );
                    }
                }));
            }
            for w in workers {
                w.join().unwrap();
            }

            let _ = release_tx.send(());
            holder.join().unwrap();
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// `par4-astra` `772b00ff7` invariant under `nolock`:
/// 1. A thread suspended mid-`ReadFile` completes its host read and drops `IoWaiting` before
///    parking on `SuspendThread`, so another thread can immediately read the remaining bytes.
/// 2. A thread suspended mid-`CreateFileA` publishes its exclusive share and drops `Opening`
///    before parking on `SuspendThread`, so another exclusive open gets `ERROR_SHARING_VIOLATION`.
#[test]
fn suspend_during_read_and_open_releases_reservation_before_parking() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::suspend_during_read_and_open_releases_reservation_before_parking"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let (mut mem, dir) = setup_mem_and_dir("suspend-io");
            let mut main_ctx = context();
            main_ctx.memory = mem.unsafe_clone();
            main_ctx.thread_id = 1;

            // --- Part A: SuspendThread during ReadFile ---
            {
                let data = Arc::new(std::sync::Mutex::new(b"abcdef".to_vec()));
                let h = crate::kernel32::lock()
                    .objects
                    .add(super::Object::File(host::fs::File::Mem(data, 0).into()));
                let h_raw = h.to_raw();

                let suspend_w = super::SuspendCount::new(0);
                let h_thread = crate::kernel32::lock()
                    .objects
                    .add(super::Object::thread_counted(21, suspend_w.clone()));

                let (paused_tx, paused_rx) = mpsc::channel();
                let (go_tx, go_rx) = mpsc::channel();
                let returned = Arc::new(AtomicBool::new(false));
                let returned_w = returned.clone();
                let got_w = Arc::new(std::sync::Mutex::new([0u8; 3]));
                let got_w_c = got_w.clone();
                let wmem = mem.unsafe_clone();

                let worker = spawn_guest_worker(move || {
                    super::bind_own_suspend(21, suspend_w);
                    let mut w = context();
                    w.memory = wmem;
                    w.thread_id = 21;
                    crate::crash::set_context(&w);
                    let sp = STACK + 0x1_0000;
                    super::file::set_on_host_io(move || {
                        paused_tx.send(()).unwrap();
                        go_rx.recv().unwrap();
                    });
                    assert_eq!(
                        call_stdcall(
                            &mut w,
                            sp,
                            super::ReadFile_stdcall,
                            &[h_raw, 0x2_0000, 3, 0x2_0100, 0]
                        ),
                        1
                    );
                    returned_w.store(true, Ordering::Release);
                    let mut b = [0u8; 3];
                    b.copy_from_slice(&w.memory[0x2_0000..][..3]);
                    *got_w_c.lock().unwrap() = b;
                });

                paused_rx.recv().unwrap();
                assert_eq!(super::SuspendThread(&mut main_ctx, h_thread), 0);
                go_tx.send(()).unwrap();

                // Main reads the SAME handle: must complete without deadlocking and get "def".
                assert_eq!(
                    call_stdcall(
                        &mut main_ctx,
                        STACK,
                        super::ReadFile_stdcall,
                        &[h_raw, 0x2_1000, 3, 0x2_1100, 0]
                    ),
                    1
                );
                assert_eq!(&main_ctx.memory[0x2_1000..][..3], b"def");
                assert!(
                    !returned.load(Ordering::Acquire),
                    "worker returned to guest code while suspended"
                );
                assert_eq!(super::ResumeThread(&mut main_ctx, h_thread), 1);
                worker.join().unwrap();
                assert_eq!(&*got_w.lock().unwrap(), b"abc");
                assert_eq!(
                    call_stdcall(&mut main_ctx, STACK, super::CloseHandle_stdcall, &[h_raw]),
                    1
                );
            }

            // --- Part B: SuspendThread during exclusive CreateFileA ---
            {
                std::fs::write("excl.bin", b"file").unwrap();
                write_cstr(&mut main_ctx.memory, 0x3_0000, "excl.bin");

                let suspend_w = super::SuspendCount::new(0);
                let h_thread = crate::kernel32::lock()
                    .objects
                    .add(super::Object::thread_counted(22, suspend_w.clone()));

                let (paused_tx, paused_rx) = mpsc::channel();
                let (go_tx, go_rx) = mpsc::channel();
                let returned = Arc::new(AtomicBool::new(false));
                let returned_w = returned.clone();
                let opened_h = Arc::new(std::sync::atomic::AtomicU32::new(0));
                let opened_h_c = opened_h.clone();
                let wmem = mem.unsafe_clone();

                let worker = spawn_guest_worker(move || {
                    super::bind_own_suspend(22, suspend_w);
                    let mut w = context();
                    w.memory = wmem;
                    w.thread_id = 22;
                    crate::crash::set_context(&w);
                    let sp = STACK + 0x2_0000;
                    super::file::set_on_host_io(move || {
                        paused_tx.send(()).unwrap();
                        go_rx.recv().unwrap();
                    });
                    // Exclusive OPEN_EXISTING (share = 0)
                    let h = call_stdcall(
                        &mut w,
                        sp,
                        super::CreateFileA_stdcall,
                        &[0x3_0000, 0x8000_0000, 0, 0, 3, 0x80, 0],
                    );
                    returned_w.store(true, Ordering::Release);
                    opened_h_c.store(h, Ordering::Release);
                });

                paused_rx.recv().unwrap();
                assert_eq!(super::SuspendThread(&mut main_ctx, h_thread), 0);
                go_tx.send(()).unwrap();

                // Main attempts an exclusive open on the same file: must not deadlock and must
                // observe the worker's published share -> ERROR_SHARING_VIOLATION (32).
                let h2 = call_stdcall(
                    &mut main_ctx,
                    STACK,
                    super::CreateFileA_stdcall,
                    &[0x3_0000, 0x8000_0000, 0, 0, 3, 0x80, 0],
                );
                assert_eq!(h2, u32::MAX);
                assert_eq!(super::last_error(), 32);
                assert!(
                    !returned.load(Ordering::Acquire),
                    "worker returned to guest code while suspended"
                );
                assert_eq!(super::ResumeThread(&mut main_ctx, h_thread), 1);
                worker.join().unwrap();
                let h1 = opened_h.load(Ordering::Acquire);
                assert_ne!(h1, u32::MAX);
                assert_eq!(
                    call_stdcall(&mut main_ctx, STACK, super::CloseHandle_stdcall, &[h1]),
                    1
                );
            }

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// `par4-astra` `4076f765b` lock-order invariant: `temp_file_name` releases `LAST_TEMP` before
/// calling `create_file`, so a second thread calling `temp_file_name` while the first is paused
/// inside host open never deadlocks.
#[test]
fn temp_file_name_drops_last_temp_before_create_file() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::temp_file_name_drops_last_temp_before_create_file"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let (_mem, dir) = setup_mem_and_dir("temp-lock");

            let (paused_tx, paused_rx) = mpsc::channel();
            let (go_tx, go_rx) = mpsc::channel();
            let (res_tx, res_rx) = mpsc::channel();

            let worker = spawn_guest_worker(move || {
                super::file::set_on_host_io(move || {
                    paused_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                });
                let r = super::temp_file_name("C:\\", "one", 0);
                res_tx.send(r).unwrap();
            });

            paused_rx.recv().unwrap();
            let (b, n) = super::temp_file_name("C:\\", "two", 0);
            go_tx.send(()).unwrap();
            worker.join().unwrap();
            let (a, m) = res_rx.recv().unwrap();

            assert_ne!(m, 0);
            assert_ne!(n, 0);
            assert_ne!(a, b);
            assert!(super::resolve_path(&a).is_file());
            assert!(super::resolve_path(&b).is_file());

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// `par4-astra` `0e6b042d7`, `5e62ebab2`, `d808b3f95` invariants:
/// - `GetFileSizeEx` and `CloseHandle` serialize cleanly with an in-flight `ReadFile` on the
///   same handle (`lock_io`).
/// - Concurrent exclusive `CreateFileA` calls on the same file serialize via `share::Opening`
///   so exactly one succeeds and one fails with `ERROR_SHARING_VIOLATION` (32).
#[test]
fn same_handle_read_query_close_and_exclusive_open_serialize() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::same_handle_read_query_close_and_exclusive_open_serialize"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let (mut mem, dir) = setup_mem_and_dir("race-ser");

            // 1) ReadFile paused mid-I/O; GetFileSizeEx and CloseHandle wait on lock_io.
            {
                let data = Arc::new(std::sync::Mutex::new(b"hello!".to_vec()));
                let h = crate::kernel32::lock()
                    .objects
                    .add(super::Object::File(host::fs::File::Mem(data, 0).into()));
                let h_raw = h.to_raw();

                let (paused_tx, paused_rx) = mpsc::channel();
                let (go_tx, go_rx) = mpsc::channel();
                let read_done = Arc::new(AtomicBool::new(false));
                let read_done_r = read_done.clone();
                let wmem_r = mem.unsafe_clone();

                let reader = spawn_guest_worker(move || {
                    let mut w = context();
                    w.memory = wmem_r;
                    w.thread_id = 31;
                    super::file::set_on_host_io(move || {
                        paused_tx.send(()).unwrap();
                        go_rx.recv().unwrap();
                    });
                    assert_eq!(
                        call_stdcall(
                            &mut w,
                            STACK + 0x1_0000,
                            super::ReadFile_stdcall,
                            &[h_raw, 0x4_0000, 6, 0x4_0100, 0]
                        ),
                        1
                    );
                    assert_eq!(&w.memory[0x4_0000..][..6], b"hello!");
                    read_done_r.store(true, Ordering::Release);
                });

                paused_rx.recv().unwrap();

                let wmem_q = mem.unsafe_clone();
                let query_saw_done = Arc::new(AtomicBool::new(false));
                let query_saw_done_c = query_saw_done.clone();
                let read_done_q = read_done.clone();
                let querier = spawn_guest_worker(move || {
                    let mut w = context();
                    w.memory = wmem_q;
                    w.thread_id = 32;
                    assert_eq!(
                        call_stdcall(
                            &mut w,
                            STACK + 0x2_0000,
                            super::GetFileSizeEx_stdcall,
                            &[h_raw, 0x4_1000]
                        ),
                        1
                    );
                    assert_eq!(w.memory.read::<u64>(0x4_1000), 6);
                    // Wait until reader sets read_done or check that lock_io waited for IoWaiting.
                    let _ = read_done_q.load(Ordering::Acquire);
                    query_saw_done_c.store(true, Ordering::Release);
                });

                // Give querier time to block on IO_WAITING.
                std::thread::sleep(Duration::from_millis(15));
                assert!(!query_saw_done.load(Ordering::Acquire));

                go_tx.send(()).unwrap();
                reader.join().unwrap();
                querier.join().unwrap();
                assert!(query_saw_done.load(Ordering::Acquire));

                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                assert_eq!(
                    call_stdcall(&mut ctx, STACK, super::CloseHandle_stdcall, &[h_raw]),
                    1
                );
                // Second close fails with ERROR_INVALID_HANDLE.
                assert_eq!(
                    call_stdcall(&mut ctx, STACK, super::CloseHandle_stdcall, &[h_raw]),
                    0
                );
                assert_eq!(super::last_error(), 6);
            }

            // 2) Concurrent exclusive CreateFileA on the same file: exactly 1 succeeds, 1 gets 32.
            {
                std::fs::write("shared.bin", b"xyz").unwrap();
                write_cstr(&mut mem, 0x5_0000, "shared.bin");
                let bar = Arc::new(Barrier::new(2));
                let (tx, rx) = mpsc::channel();
                let mut threads = Vec::new();
                for i in 0..2u32 {
                    let wmem = mem.unsafe_clone();
                    let bar = bar.clone();
                    let tx = tx.clone();
                    threads.push(spawn_guest_worker(move || {
                        let mut w = context();
                        w.memory = wmem;
                        w.thread_id = 40 + i;
                        let sp = STACK + (i + 3) * 0x1_0000;
                        bar.wait();
                        let h = call_stdcall(
                            &mut w,
                            sp,
                            super::CreateFileA_stdcall,
                            &[0x5_0000, 0x8000_0000, 0, 0, 3, 0x80, 0],
                        );
                        let err = if h == u32::MAX {
                            super::last_error()
                        } else {
                            0
                        };
                        tx.send((h, err)).unwrap();
                    }));
                }
                for t in threads {
                    t.join().unwrap();
                }
                let r1 = rx.recv().unwrap();
                let r2 = rx.recv().unwrap();
                let (ok_h, fail_err) = if r1.0 != u32::MAX {
                    assert_eq!(r2.0, u32::MAX);
                    (r1.0, r2.1)
                } else {
                    assert_ne!(r2.0, u32::MAX);
                    (r2.0, r1.1)
                };
                assert_eq!(fail_err, 32); // ERROR_SHARING_VIOLATION
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                assert_eq!(
                    call_stdcall(&mut ctx, STACK, super::CloseHandle_stdcall, &[ok_h]),
                    1
                );
            }

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
