//! Functions the 2026-12-09 import sweep found stubbed or missing in the games' imports
//! (traces/import-sweep-2026-12-09.md): EnumResourceLanguagesA, GetProcessVersion and the
//! registry's RegCreateKeyExW / RegSetValueExW / RegQueryValueExW / RegDeleteValueA.

use super::*;
use crate::Ptr;
use crate::test_util::{CALLBACK_5, ON_CALLBACK, context_with, in_own_process};

fn put(ctx: &mut runtime::Context, addr: u32, bytes: &[u8]) {
    for (i, &b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

/// A resource directory at RSRC: type 16 (RT_VERSION), name 1, languages 0x409 then 0x407.
const RSRC: u32 = 0x3_0000;
fn resource_dir(ctx: &mut runtime::Context) {
    let w32 = |ctx: &mut runtime::Context, off: u32, v: u32| ctx.memory.write::<u32>(RSRC + off, v);
    let ids = |ctx: &mut runtime::Context, off: u32, n: u16| {
        ctx.memory.write::<u16>(RSRC + off + 14, n);
    };
    ids(ctx, 0, 1);
    w32(ctx, 0x10, 16);
    w32(ctx, 0x14, 0x8000_0018);
    ids(ctx, 0x18, 1);
    w32(ctx, 0x28, 1);
    w32(ctx, 0x2c, 0x8000_0030);
    ids(ctx, 0x30, 2);
    w32(ctx, 0x40, 0x409);
    w32(ctx, 0x44, 0x50);
    w32(ctx, 0x48, 0x407);
    w32(ctx, 0x4c, 0x60);
    for data in [0x50, 0x60] {
        w32(ctx, data, 0x70);
        w32(ctx, data + 4, 4);
    }
}

// provenance: clean (expected behaviour: Wine dlls/kernelbase/loader.c EnumResourceLanguagesExW:
// one call per language entry in directory order with (module, type, name, id, param), stop
// at a FALSE return, the result is the last call's; LdrFindResourceDirectory_U's
// STATUS_RESOURCE_TYPE_NOT_FOUND / _NAME_NOT_FOUND are errors 1813 / 1814)
/// The languages in directory order with the arguments passed through; FALSE from the
/// callback stops it; "#16" names type 16; a missing type or name fails without a call.
#[test]
fn enum_resource_languages_a() {
    in_own_process(
        concat!(module_path!(), "::enum_resource_languages_a"),
        || {
            let mut ctx = context_with(0x4_0000);
            init_state(0x1_0000, RSRC..RSRC + 0x80);
            resource_dir(&mut ctx);
            let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let stop_after = std::rc::Rc::new(std::cell::Cell::new(usize::MAX));
            {
                let (calls, stop_after) = (calls.clone(), stop_after.clone());
                ON_CALLBACK.with(|c| {
                    *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
                        calls.borrow_mut().push(args);
                        ctx.cpu.regs.eax = u32::from(calls.borrow().len() < stop_after.get());
                    }))
                });
            }
            assert_eq!(
                EnumResourceLanguagesA(&mut ctx, 0, 16, 1, CALLBACK_5, 0x1234),
                1
            );
            assert_eq!(
                *calls.borrow(),
                vec![
                    [0x1_0000, 16, 1, 0x409, 0x1234],
                    [0x1_0000, 16, 1, 0x407, 0x1234]
                ]
            );
            calls.borrow_mut().clear();
            stop_after.set(1);
            put(&mut ctx, 0x3_8000, b"#16\0");
            assert_eq!(
                EnumResourceLanguagesA(&mut ctx, 0, 0x3_8000, 1, CALLBACK_5, 0),
                0
            );
            assert_eq!(calls.borrow().len(), 1);
            calls.borrow_mut().clear();
            set_last_error(0);
            assert_eq!(EnumResourceLanguagesA(&mut ctx, 0, 6, 1, CALLBACK_5, 0), 0);
            assert_eq!(last_error(), 1813);
            assert_eq!(EnumResourceLanguagesA(&mut ctx, 0, 16, 2, CALLBACK_5, 0), 0);
            assert_eq!(last_error(), 1814);
            assert!(calls.borrow().is_empty());
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
        },
    );
}

// provenance: clean (expected behaviour: Wine dlls/kernelbase/process.c GetProcessVersion,
// MAKELONG(MinorSubsystemVersion, MajorSubsystemVersion) of this process for 0 and its own
// id; kernel32/tests/process.c test_GetProcessVersion: nonzero for both)
/// The exe's subsystem version 4.10 is 0x0004000a for 0 and the current id; another id fails.
#[test]
fn get_process_version() {
    in_own_process(concat!(module_path!(), "::get_process_version"), || {
        let mut ctx = context_with(0x4_0000);
        init_state(0x1_0000, 0..0);
        ctx.memory.write::<u32>(0x1_003c, 0x80);
        ctx.memory.write::<u16>(0x1_0080 + 0x18 + 0x30, 4);
        ctx.memory.write::<u16>(0x1_0080 + 0x18 + 0x32, 10);
        assert_eq!(GetProcessVersion(&mut ctx, 0), 0x0004_000a);
        let me = GetCurrentProcessId(&mut ctx);
        assert_eq!(GetProcessVersion(&mut ctx, me), 0x0004_000a);
        set_last_error(0);
        assert_eq!(GetProcessVersion(&mut ctx, me.wrapping_add(4)), 0);
        assert_eq!(last_error(), 87);
    });
}

// provenance: clean (expected values: Wine dlls/advapi32/tests/registry.c test_delete_value
// (delete, then query and a second delete are ERROR_FILE_NOT_FOUND) and test_set_value (a
// REG_SZ set through W reads back through A as the ANSI string, through W as UTF-16; the A
// size is the W size / 2); RegCreateKeyExW's disposition REG_CREATED_NEW_KEY then
// REG_OPENED_EXISTING_KEY)
/// The W registry functions over the A functions' store, and RegDeleteValueA.
#[test]
fn registry_wide_functions_and_delete_value() {
    in_own_process(
        concat!(module_path!(), "::registry_wide_functions_and_delete_value"),
        || {
            use crate::advapi32::*;
            let mut ctx = context_with(0x4_0000);
            const HKCU: u32 = 0x8000_0001;
            put_w(&mut ctx, 0x2000, "Software\\Sweep");
            for disposition in [1, 2] {
                assert_eq!(
                    RegCreateKeyExW(&mut ctx, HKCU, 0x2000, 0, 0, 0, 0, 0, 0x2100, 0x2104),
                    0
                );
                assert_eq!(ctx.memory.read::<u32>(0x2104), disposition);
            }
            let key = ctx.memory.read::<u32>(0x2100);
            put_w(&mut ctx, 0x2200, "Name");
            put_w(&mut ctx, 0x1_2300, "Caf\u{e9}");
            assert_eq!(RegSetValueExW(&mut ctx, key, 0x2200, 0, 1, 0x1_2300, 10), 0);
            // A: "Caf\xe9\0", 5 bytes.
            put(&mut ctx, 0x2400, b"Name\0");
            ctx.memory.write::<u32>(0x2500, 64);
            assert_eq!(
                RegQueryValueExA(&mut ctx, key, 0x2400, 0, 0x2504, 0x2600, 0x2500),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(0x2504), 1);
            assert_eq!(ctx.memory.read::<u32>(0x2500), 5);
            let a: Vec<u8> = (0..5).map(|i| ctx.memory.read::<u8>(0x2600 + i)).collect();
            assert_eq!(a, b"Caf\xe9\0");
            // W: 10 bytes, too small a buffer is ERROR_MORE_DATA with the size.
            ctx.memory.write::<u32>(0x2500, 4);
            assert_eq!(
                RegQueryValueExW(&mut ctx, key, 0x2200, 0, 0, 0x2600, 0x2500),
                234
            );
            assert_eq!(ctx.memory.read::<u32>(0x2500), 10);
            ctx.memory.write::<u32>(0x2500, 64);
            assert_eq!(
                RegQueryValueExW(&mut ctx, key, 0x2200, 0, 0, 0x2600, 0x2500),
                0
            );
            let w: Vec<u16> = (0..5)
                .map(|i| ctx.memory.read::<u16>(0x2600 + 2 * i))
                .collect();
            assert_eq!(w, "Caf\u{e9}\0".encode_utf16().collect::<Vec<_>>());
            // A DWORD isn't converted.
            // (Data below 0x10000 is ERROR_NOACCESS for RegSetValueExW, as Wine's.)
            ctx.memory.write::<u32>(0x1_2700, 0x1234_5678);
            assert_eq!(RegSetValueExW(&mut ctx, key, 0x2200, 0, 4, 0x1_2700, 4), 0);
            ctx.memory.write::<u32>(0x2500, 4);
            assert_eq!(
                RegQueryValueExW(&mut ctx, key, 0x2200, 0, 0, 0x2600, 0x2500),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(0x2600), 0x1234_5678);
            // RegDeleteValueA.
            assert_eq!(RegDeleteValueA(&mut ctx, key, 0x2400), 0);
            assert_eq!(RegQueryValueExA(&mut ctx, key, 0x2400, 0, 0, 0, 0), 2);
            assert_eq!(RegDeleteValueA(&mut ctx, key, 0x2400), 2);
            assert_eq!(RegDeleteValueA(&mut ctx, 0x1234, 0x2400), 6);
        },
    );
}
