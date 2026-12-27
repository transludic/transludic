//! Views of a file and the threads that write the file: a view shows a WriteFile's bytes and is
//! written by its own flush (tests_view_set_back.rs), whatever other threads do meanwhile.

use super::file::{IoWaiting, TEST_WAIT_IO_HOOK, set_on_host_io};
use crate::test_util::{context, in_own_process_with_env, push_call};
use runtime::{Context, Memory};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const STACK: u32 = 0x2_0000;
const PATH: u32 = 0x5_0000;
const LEN: u32 = 512;
const LIMIT: Duration = Duration::from_secs(30);

fn call(ctx: &mut Context, f: fn(&mut Context) -> runtime::Cont, args: &[u32]) -> u32 {
    let stack = STACK + ctx.thread_id * 0x1000;
    ctx.cpu.regs.esp = stack;
    push_call(ctx, args);
    f(ctx);
    assert_eq!(ctx.cpu.regs.esp, stack);
    ctx.cpu.regs.eax
}

fn thread_context(mem: Memory<'static>, id: u32) -> Context {
    let mut ctx = context();
    ctx.memory = mem;
    ctx.thread_id = id;
    ctx
}

/// A thread of the program: it has its turn, or in parallel mode runs without the global lock.
fn guest_thread(body: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    let ticket = crate::gil::thread_created();
    std::thread::spawn(move || {
        if crate::gil::parallel() {
            body();
            crate::gil::thread_failed(ticket);
        } else {
            crate::gil::thread_body(ticket, body);
        }
    })
}

/// Ends the process if it isn't done in time: the threads of a deadlock never come back.
struct Watchdog(Arc<AtomicBool>);

impl Watchdog {
    fn new(what: &'static str) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let watched = done.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + LIMIT;
            while !watched.load(Ordering::SeqCst) {
                if Instant::now() > end {
                    eprintln!("{what}: not done after {LIMIT:?}, a deadlock");
                    std::process::exit(101);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        Watchdog(done)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A file of `LEN` zero bytes, open for reading and writing: the memory, its host path, its handle.
fn setup(tag: &str) -> (Context, PathBuf, u32) {
    let dir = std::env::temp_dir().join(format!("winapi-view-races-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    std::fs::write("view.bin", [0; LEN as usize]).unwrap();
    let mut mem = Memory::leak_new(16 << 20);
    mem.null_page = false;
    crate::kernel32::init_state(0, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(16 << 20);
        m.reserve_at("test low".into(), 0, 0x10_0000);
    }
    crate::gil::first_thread();
    mem[PATH..][..9].copy_from_slice(b"view.bin\0");
    let mut ctx = thread_context(mem, 1);
    let file = open(&mut ctx);
    (ctx, dir.join("view.bin"), file)
}

fn open(ctx: &mut Context) -> u32 {
    // GENERIC_READ | GENERIC_WRITE, both shared, OPEN_EXISTING.
    let args = [PATH, 0xc000_0000, 3, 0, 3, 0x80, 0];
    let file = call(ctx, super::CreateFileA_stdcall, &args);
    assert_ne!(file, u32::MAX);
    file
}

fn mapping(ctx: &mut Context, file: u32) -> u32 {
    let args = [file, 0, 4 /* PAGE_READWRITE */, 0, 0, 0];
    let mapping = call(ctx, super::CreateFileMappingA_stdcall, &args);
    assert_ne!(mapping, 0);
    mapping
}

fn view(ctx: &mut Context, mapping: u32) -> u32 {
    let args = [mapping, 2 /* FILE_MAP_WRITE */, 0, 0, 0];
    let view = call(ctx, super::MapViewOfFile_stdcall, &args);
    assert_ne!(view, 0);
    view
}

/// Writes `LEN` bytes `value` at the start of the file, as OVERLAPPED gives the position.
fn write(ctx: &mut Context, file: u32, value: u8) {
    let buffer = 0x6_0000 + ctx.thread_id * 0x1000;
    ctx.memory[buffer..][..LEN as usize].fill(value);
    let (count, overlapped) = (buffer + 0x800, buffer + 0x900);
    ctx.memory[overlapped..][..20].fill(0);
    let args = [file, buffer, LEN, count, overlapped];
    assert_eq!(call(ctx, super::WriteFile_stdcall, &args), 1);
}

/// FlushViewOfFile waits for the operation in flight on the view's file handle. The thread that
/// ends that one writes the file next, which shows in the view: neither waits for the other.
fn flush_during_an_operation(test: &str, threads: &str) {
    let vars = [("THESEUS_THREADS", threads), ("THESEUS_STRICT_LOCKS", "1")];
    in_own_process_with_env(test, &vars, || {
        assert_eq!(crate::gil::parallel(), threads == "parallel");
        let (mut ctx, path, file) = setup(threads);
        let mapping = mapping(&mut ctx, file);
        let view = view(&mut ctx, mapping);
        let _watchdog = Watchdog::new("FlushViewOfFile and a WriteFile of the file");

        let (started, in_flight) = mpsc::channel();
        let (waits, flush_waits) = mpsc::channel();
        *TEST_WAIT_IO_HOOK.lock().unwrap() = Some(Box::new(move || {
            let _ = waits.send(());
        }));
        let mem = ctx.memory.unsafe_clone();
        let writer = guest_thread(move || {
            let mut ctx = thread_context(mem, 2);
            let operation = IoWaiting::start(file);
            started.send(()).unwrap();
            crate::gil::blocking(|| flush_waits.recv_timeout(LIMIT).unwrap());
            drop(operation);
            write(&mut ctx, file, 0x22);
        });
        crate::gil::blocking(|| in_flight.recv_timeout(LIMIT).unwrap());
        ctx.memory[view] = 0x11;
        assert_eq!(
            call(&mut ctx, super::FlushViewOfFile_stdcall, &[view, 0]),
            1
        );
        crate::gil::blocking(|| writer.join().unwrap());

        // The write is the last, or the flush had nothing of its own left to write.
        let in_file = std::fs::read(&path).unwrap();
        assert_eq!(in_file, [0x22; LEN as usize]);
        assert_eq!(ctx.memory[view..][..LEN as usize], in_file);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    });
}

#[test]
fn flush_waits_for_an_operation_without_the_views_lock_in_turns() {
    flush_during_an_operation(
        concat!(
            module_path!(),
            "::flush_waits_for_an_operation_without_the_views_lock_in_turns"
        ),
        "turn",
    );
}

#[test]
fn flush_waits_for_an_operation_without_the_views_lock_in_parallel() {
    flush_during_an_operation(
        concat!(
            module_path!(),
            "::flush_waits_for_an_operation_without_the_views_lock_in_parallel"
        ),
        "parallel",
    );
}

/// Two threads write the same bytes of the file through one handle: the second begins when the
/// first one's bytes are in the file and not yet in the view. The view ends with the bytes of the
/// write that came last, as the file does.
#[test]
fn a_view_shows_the_last_of_two_writes() {
    in_own_process_with_env(
        concat!(module_path!(), "::a_view_shows_the_last_of_two_writes"),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let (mut ctx, path, file) = setup("two-writes");
            let mapping = mapping(&mut ctx, file);
            let view = view(&mut ctx, mapping);
            let _watchdog = Watchdog::new("two threads that write the file");

            let (written, first_written) = mpsc::channel();
            let (goes_on, second) = mpsc::channel();
            *super::vista::TEST_SHOW_IN_VIEW.lock().unwrap() = Some(Box::new(move || {
                written.send(()).unwrap();
                second.recv_timeout(LIMIT).unwrap();
            }));
            let mem = ctx.memory.unsafe_clone();
            let writer = guest_thread(move || {
                write(&mut thread_context(mem, 2), file, 0x22);
            });
            first_written.recv_timeout(LIMIT).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), [0x22; LEN as usize]);
            // The second write waits for the first one, or it is done.
            let waits = goes_on.clone();
            *TEST_WAIT_IO_HOOK.lock().unwrap() = Some(Box::new(move || {
                let _ = waits.send(());
            }));
            write(&mut ctx, file, 0x33);
            let _ = goes_on.send(());
            writer.join().unwrap();

            assert_eq!(std::fs::read(&path).unwrap(), [0x33; LEN as usize]);
            assert_eq!(ctx.memory[view..][..LEN as usize], [0x33; LEN as usize]);
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        },
    );
}

/// A WriteFile of the bytes that a view's flush just wrote, before the file's other view shows
/// them: both views end with the bytes of the write, which came last, as the file does.
#[test]
fn another_view_shows_the_write_after_a_flush() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::another_view_shows_the_write_after_a_flush"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let (mut ctx, path, file) = setup("other-view");
            let mapping = mapping(&mut ctx, file);
            let (flushed, other) = (view(&mut ctx, mapping), view(&mut ctx, mapping));
            let _watchdog = Watchdog::new("FlushViewOfFile and a WriteFile of the file");

            let (written, flush_written) = mpsc::channel();
            let (goes_on, write) = mpsc::channel();
            *super::vista::TEST_SHOW_IN_VIEW.lock().unwrap() = Some(Box::new(move || {
                written.send(()).unwrap();
                write.recv_timeout(LIMIT).unwrap();
            }));
            let mem = ctx.memory.unsafe_clone();
            let on_disk = path.clone();
            let writer = guest_thread(move || {
                flush_written.recv_timeout(LIMIT).unwrap();
                assert_eq!(std::fs::read(&on_disk).unwrap(), [0x11; LEN as usize]);
                // The write waits for the flush, or it is done.
                let waits = goes_on.clone();
                *TEST_WAIT_IO_HOOK.lock().unwrap() = Some(Box::new(move || {
                    let _ = waits.send(());
                }));
                self::write(&mut thread_context(mem, 2), file, 0x22);
                let _ = goes_on.send(());
            });
            ctx.memory[flushed..][..LEN as usize].fill(0x11);
            let args = [flushed, 0];
            assert_eq!(call(&mut ctx, super::FlushViewOfFile_stdcall, &args), 1);
            writer.join().unwrap();

            assert_eq!(std::fs::read(&path).unwrap(), [0x22; LEN as usize]);
            assert_eq!(ctx.memory[flushed..][..LEN as usize], [0x22; LEN as usize]);
            assert_eq!(ctx.memory[other..][..LEN as usize], [0x22; LEN as usize]);
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        },
    );
}

/// A write through another handle that reaches the file just after a new view's bytes were read
/// from it: the view shows it, though it wasn't made yet when the write began.
#[test]
fn a_view_made_during_a_write_shows_it() {
    in_own_process_with_env(
        concat!(module_path!(), "::a_view_made_during_a_write_shows_it"),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let (mut ctx, path, file) = setup("made-during");
            let other = open(&mut ctx);
            let mapping = mapping(&mut ctx, file);
            let _watchdog = Watchdog::new("MapViewOfFile and a WriteFile of the file");

            let (started, writing) = mpsc::channel();
            let (read, view_read) = mpsc::channel();
            let mem = ctx.memory.unsafe_clone();
            let writer = guest_thread(move || {
                let mut ctx = thread_context(mem, 2);
                set_on_host_io(move || {
                    started.send(()).unwrap();
                    view_read.recv_timeout(LIMIT).unwrap();
                });
                write(&mut ctx, other, 0x22);
            });
            writing.recv_timeout(LIMIT).unwrap();
            let on_disk = path.clone();
            *super::vista::TEST_VIEW_READ.lock().unwrap() = Some(Box::new(move || {
                read.send(()).unwrap();
                while std::fs::read(&on_disk).unwrap() != [0x22; LEN as usize] {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }));
            let view = view(&mut ctx, mapping);
            writer.join().unwrap();
            assert_eq!(ctx.memory[view..][..LEN as usize], [0x22; LEN as usize]);
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        },
    );
}
