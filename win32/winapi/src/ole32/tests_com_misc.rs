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

            // CLSIDFromProgID NULL args and unregistered ProgID.
            let prog = 0x2100u32;
            let clsid_out = 0x2200u32;
            write_wstr(&mut ctx, prog, "NonExistent.ProgID.1");
            assert_eq!(CLSIDFromProgID(&mut ctx, 0, clsid_out), E_INVALIDARG);
            assert_eq!(CLSIDFromProgID(&mut ctx, prog, 0), E_INVALIDARG);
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

            // M16: unreadable pUnk does not run AddRef and does not increment EXTERNAL_LOCKS.
            assert_eq!(CoLockObjectExternal(&mut ctx, 0xdead_beef, 1, 1), S_OK);
            CoUninitialize(&mut ctx);
            assert_eq!(*refs.borrow(), 1);
        },
    );
}
