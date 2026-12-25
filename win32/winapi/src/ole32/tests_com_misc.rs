//! Unit tests for StringFromCLSID, CLSIDFromProgID, CoLockObjectExternal, and CoFreeUnusedLibraries.

use std::cell::RefCell;
use std::rc::Rc;

use crate::ole32::{
    CLSIDFromProgID, CLSIDFromProgIDEx, CoFreeUnusedLibraries, CoFreeUnusedLibrariesEx,
    CoInitialize, CoLockObjectExternal, CoTaskMemFree, CoUninitialize, StringFromCLSID,
};
use crate::test_util::{CALLBACK_1, CALLBACK_4, ON_CALLBACK, context_with, in_own_process};

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const CO_E_NOTINITIALIZED: u32 = 0x8004_01f0;
const CO_E_CLASSSTRING: u32 = 0x8004_01f3;

fn write_wstr(ctx: &mut runtime::Context, addr: u32, s: &str) {
    let mut off = 0u32;
    for unit in s.encode_utf16().chain(std::iter::once(0)) {
        ctx.memory.write::<u16>(addr.wrapping_add(off), unit);
        off = off.wrapping_add(2);
    }
}

fn read_wstr(ctx: &runtime::Context, addr: u32) -> String {
    let mut units = Vec::new();
    let mut off = 0u32;
    loop {
        let u = ctx.memory.read::<u16>(addr.wrapping_add(off));
        if u == 0 {
            break;
        }
        units.push(u);
        off = off.wrapping_add(2);
    }
    String::from_utf16_lossy(&units)
}

#[test]
fn string_from_clsid_and_clsid_from_progid() {
    in_own_process(
        concat!(module_path!(), "::string_from_clsid_and_clsid_from_progid"),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x30000);

            // {12345678-9ABC-DEF0-1234-56789ABCDEF0}
            let guid: [u8; 16] = [
                0x78, 0x56, 0x34, 0x12, 0xbc, 0x9a, 0xf0, 0xde, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc,
                0xde, 0xf0,
            ];
            let g_addr = 0x2000u32;
            let out_ptr = 0x2020u32;
            ctx.memory.write::<[u8; 16]>(g_addr, guid);

            // NULL arguments -> E_INVALIDARG.
            assert_eq!(StringFromCLSID(&mut ctx, 0, out_ptr), E_INVALIDARG);
            assert_eq!(StringFromCLSID(&mut ctx, g_addr, 0), E_INVALIDARG);

            // Valid StringFromCLSID allocates task-memory UTF-16 braced GUID.
            assert_eq!(StringFromCLSID(&mut ctx, g_addr, out_ptr), S_OK);
            let s_ptr = ctx.memory.read::<u32>(out_ptr);
            assert_ne!(s_ptr, 0);
            assert_eq!(
                read_wstr(&ctx, s_ptr),
                "{12345678-9ABC-DEF0-1234-56789ABCDEF0}"
            );
            CoTaskMemFree(&mut ctx, s_ptr);

            // CLSIDFromProgID NULL args, unreadable pointers (X15/M17), and unregistered ProgID.
            let prog = 0x2100u32;
            let clsid_out = 0x2200u32;
            write_wstr(&mut ctx, prog, "NonExistent.ProgID.1");
            assert_eq!(CLSIDFromProgID(&mut ctx, 0, clsid_out), E_INVALIDARG);
            assert_eq!(CLSIDFromProgID(&mut ctx, prog, 0), E_INVALIDARG);
            // Null-page / unmapped pointers must fail cleanly instead of panicking or reading.
            assert_eq!(CLSIDFromProgID(&mut ctx, prog, 0x100), E_INVALIDARG);
            ctx.memory.write::<[u8; 16]>(clsid_out, [0xAA; 16]);
            assert_eq!(
                CLSIDFromProgID(&mut ctx, 0x100, clsid_out),
                CO_E_CLASSSTRING
            );
            assert_eq!(ctx.memory.read::<[u8; 16]>(clsid_out), [0; 16]);
            ctx.memory.write::<[u8; 16]>(clsid_out, [0xBB; 16]);
            assert_eq!(
                CLSIDFromProgID(&mut ctx, 0xdead_beef, clsid_out),
                CO_E_CLASSSTRING
            );
            assert_eq!(ctx.memory.read::<[u8; 16]>(clsid_out), [0; 16]);
            ctx.memory.write::<[u8; 16]>(clsid_out, [0xFF; 16]);
            assert_eq!(CLSIDFromProgID(&mut ctx, prog, clsid_out), CO_E_CLASSSTRING);
            assert_eq!(ctx.memory.read::<[u8; 16]>(clsid_out), [0; 16]);
            assert_eq!(
                CLSIDFromProgIDEx(&mut ctx, prog, clsid_out),
                CO_E_CLASSSTRING
            );

            // CoFreeUnusedLibraries / Ex do not crash.
            CoFreeUnusedLibraries(&mut ctx);
            CoFreeUnusedLibrariesEx(&mut ctx, 0, 0);
        },
    );
}

#[test]
fn co_lock_object_external_refcounts() {
    in_own_process(
        concat!(module_path!(), "::co_lock_object_external_refcounts"),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x30000);

            let refs = Rc::new(RefCell::new(1i32));
            let refs_cb = Rc::clone(&refs);
            let obj = 0x9500u32;
            let vtbl = 0x9600u32;
            ctx.memory.write::<u32>(obj, vtbl);
            ctx.memory.write::<u32>(vtbl.wrapping_add(4), CALLBACK_1);
            ctx.memory.write::<u32>(vtbl.wrapping_add(8), CALLBACK_4);
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                    let mut r = refs_cb.borrow_mut();
                    if addr == CALLBACK_1 {
                        *r = r.wrapping_add(1);
                    } else if addr == CALLBACK_4 {
                        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(12);
                        *r = r.wrapping_sub(1);
                    }
                    ctx.cpu.regs.eax = *r as u32;
                }));
            });

            // Outside any COM apartment -> CO_E_NOTINITIALIZED.
            assert_eq!(
                CoLockObjectExternal(&mut ctx, obj, 1, 1),
                CO_E_NOTINITIALIZED
            );
            assert_eq!(CoLockObjectExternal(&mut ctx, 0, 1, 1), E_INVALIDARG);

            assert_eq!(CoInitialize(&mut ctx, 0), S_OK);
            assert_eq!(CoLockObjectExternal(&mut ctx, obj, 1, 1), S_OK);
            assert_eq!(*refs.borrow(), 2);
            assert_eq!(CoLockObjectExternal(&mut ctx, obj, 0, 1), S_OK);
            assert_eq!(*refs.borrow(), 1);
            // Extra unlock is a silent S_OK without under-releasing.
            assert_eq!(CoLockObjectExternal(&mut ctx, obj, 0, 1), S_OK);
            assert_eq!(*refs.borrow(), 1);

            // M5: external locks are released once per counted lock when the apartment ends
            // on CoUninitialize (refcount returns to 1, not leaked at 2), and a later apartment
            // cannot unlock a stale entry from the ended apartment.
            assert_eq!(CoLockObjectExternal(&mut ctx, obj, 1, 1), S_OK);
            assert_eq!(CoLockObjectExternal(&mut ctx, obj, 1, 1), S_OK);
            assert_eq!(*refs.borrow(), 3);
            CoUninitialize(&mut ctx);
            assert_eq!(*refs.borrow(), 1);
            assert_eq!(CoInitialize(&mut ctx, 0), S_OK);
            assert_eq!(CoLockObjectExternal(&mut ctx, obj, 0, 1), S_OK);
            assert_eq!(*refs.borrow(), 1);

            // M16 + X15: unreadable vtable on lock does not run AddRef and must not increment
            // EXTERNAL_LOCKS. Making the object readable BEFORE unlocking proves no lock was
            // recorded (if one had been recorded, unlock would now invoke Release).
            let bad_obj = 0x9700u32;
            ctx.memory.write::<u32>(bad_obj, 0xdead_beef);
            assert_eq!(CoLockObjectExternal(&mut ctx, bad_obj, 1, 1), S_OK);
            assert_eq!(*refs.borrow(), 1);
            ctx.memory.write::<u32>(bad_obj, vtbl);
            assert_eq!(CoLockObjectExternal(&mut ctx, bad_obj, 0, 1), S_OK);
            assert_eq!(
                *refs.borrow(),
                1,
                "unlock must not call Release for a lock whose AddRef failed"
            );
            CoUninitialize(&mut ctx);
            assert_eq!(*refs.borrow(), 1);
        },
    );
}

#[test]
fn x8_thread_return_cleans_up_com_and_errorinfo_order() {
    in_own_process(
        concat!(
            module_path!(),
            "::x8_thread_return_cleans_up_com_and_errorinfo_order"
        ),
        || {
            use std::sync::{Arc, Mutex};

            let mut ctx = crate::test_util::context_of(0x200_0000);
            crate::kernel32::init_state(0x40_0000, 0..0);
            crate::crash::set_context(&ctx);
            let first = crate::kernel32::first_thread_object(ctx.thread_id);
            crate::kernel32::lock().objects.add(first);
            crate::gil::install();

            let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
            let events_err = Arc::clone(&events);
            let events_cb = Arc::clone(&events);

            // Track order between apartment external-lock Release and errorinfo teardown (X14).
            static ORDER_LOG: std::sync::OnceLock<Arc<Mutex<Vec<&'static str>>>> =
                std::sync::OnceLock::new();
            let _ = ORDER_LOG.set(events_err);
            crate::ole32::register_errorinfo_thread_exit(|_ctx| {
                if let Some(log) = ORDER_LOG.get() {
                    log.lock().unwrap().push("errorinfo");
                }
            });

            let obj = 0x50_0000u32;
            let vtbl = 0x50_0100u32;
            ctx.memory.write::<u32>(obj, vtbl);
            ctx.memory.write::<u32>(vtbl.wrapping_add(4), CALLBACK_1);
            ctx.memory.write::<u32>(vtbl.wrapping_add(8), CALLBACK_4);

            let (handle, _) = crate::kernel32::lock().create_thread(
                &mut ctx,
                "com-return-worker".into(),
                false,
                move |ctx| {
                    let ev = Arc::clone(&events_cb);
                    ON_CALLBACK.with(|c| {
                        *c.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                            if addr == CALLBACK_1 {
                                ev.lock().unwrap().push("addref");
                                ctx.cpu.regs.eax = 2;
                            } else if addr == CALLBACK_4 {
                                ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(12);
                                ev.lock().unwrap().push("release");
                                ctx.cpu.regs.eax = 1;
                            }
                        }));
                    });
                    assert_eq!(CoInitialize(ctx, 0), S_OK);
                    assert_eq!(CoLockObjectExternal(ctx, obj, 1, 1), S_OK);
                    // Return normally without calling CoUninitialize or ExitThread!
                },
            );
            assert_eq!(
                crate::kernel32::WaitForSingleObject(&mut ctx, handle, 5000),
                0
            );
            crate::kernel32::CloseHandle(&mut ctx, handle);

            let log = events.lock().unwrap().clone();
            assert_eq!(
                log,
                vec!["addref", "release", "errorinfo"],
                "normal thread return must release COM locks before errorinfo cleanup"
            );
        },
    );
}

#[test]
fn cc1_terminated_thread_return_skips_com_teardown() {
    in_own_process(
        concat!(
            module_path!(),
            "::cc1_terminated_thread_return_skips_com_teardown"
        ),
        || {
            use std::sync::{Arc, Mutex, mpsc};

            let mut ctx = crate::test_util::context_of(0x200_0000);
            crate::kernel32::init_state(0x40_0000, 0..0);
            crate::crash::set_context(&ctx);
            let first = crate::kernel32::first_thread_object(ctx.thread_id);
            crate::kernel32::lock().objects.add(first);
            crate::gil::install();

            let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
            let events_err = Arc::clone(&events);
            let events_cb = Arc::clone(&events);

            static TERM_LOG: std::sync::OnceLock<Arc<Mutex<Vec<&'static str>>>> =
                std::sync::OnceLock::new();
            let _ = TERM_LOG.set(events_err);
            crate::ole32::register_errorinfo_thread_exit(|_ctx| {
                if let Some(log) = TERM_LOG.get() {
                    log.lock().unwrap().push("errorinfo");
                }
            });

            let obj = 0x50_0000u32;
            let vtbl = 0x50_0100u32;
            ctx.memory.write::<u32>(obj, vtbl);
            ctx.memory.write::<u32>(vtbl.wrapping_add(4), CALLBACK_1);
            ctx.memory.write::<u32>(vtbl.wrapping_add(8), CALLBACK_4);

            let (ready_tx, ready_rx) = mpsc::channel::<()>();
            let (go_tx, go_rx) = mpsc::channel::<()>();

            let (handle, _) = crate::kernel32::lock().create_thread(
                &mut ctx,
                "com-terminated-worker".into(),
                false,
                move |ctx| {
                    let ev = Arc::clone(&events_cb);
                    ON_CALLBACK.with(|c| {
                        *c.borrow_mut() = Some(Box::new(move |ctx, addr, _| {
                            if addr == CALLBACK_1 {
                                ev.lock().unwrap().push("addref");
                                ctx.cpu.regs.eax = 2;
                            } else if addr == CALLBACK_4 {
                                ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(12);
                                ev.lock().unwrap().push("release");
                                ctx.cpu.regs.eax = 1;
                            }
                        }));
                    });
                    assert_eq!(CoInitialize(ctx, 0), S_OK);
                    assert_eq!(CoLockObjectExternal(ctx, obj, 1, 1), S_OK);
                    ready_tx.send(()).unwrap();
                    // Wait without calling a Win32 builtin wrapper so TerminateThread marks us
                    // terminated while still inside proc(ctx), then return directly from proc.
                    crate::gil::blocking(|| {
                        let _ = go_rx.recv();
                    });
                },
            );

            // Wait for worker to register its COM lock, then terminate it before proc returns.
            crate::gil::blocking(|| {
                ready_rx.recv().unwrap();
            });
            assert!(crate::kernel32::TerminateThread(&mut ctx, handle, 99));
            go_tx.send(()).unwrap();

            // Wait for the worker thread to finish unwinding through stop_if_terminated().
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while crate::gil::thread_count() > 1 {
                assert!(
                    std::time::Instant::now() < deadline,
                    "terminated worker did not exit"
                );
                crate::gil::sleep(1);
            }
            crate::kernel32::CloseHandle(&mut ctx, handle);

            let log = events.lock().unwrap().clone();
            assert_eq!(
                log,
                vec!["addref"],
                "terminated thread returning from proc must NOT run COM Release or errorinfo teardown"
            );
        },
    );
}
