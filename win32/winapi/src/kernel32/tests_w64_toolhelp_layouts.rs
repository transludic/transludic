// SPDX-License-Identifier: Apache-2.0
//! The caller's PROCESSENTRY32(W) and MODULEINFO (issue 3713): a 64-bit program's are wider.
//! Offsets: tlhelp32.h PROCESSENTRY32/PROCESSENTRY32W and psapi.h MODULEINFO under C's
//! alignment rules (a ULONG_PTR or pointer is 8 bytes, 8-aligned, in a 64-bit program).
//! Values: Wine's process.c 1253-1260 (cntUsage, th32DefaultHeapID, th32ModuleID and dwFlags 0,
//! the parent's id) and module.c 1293-1297 (lpBaseOfDll is the module, EntryPoint set). A short
//! dwSize's ERROR_INSUFFICIENT_BUFFER is what the 32-bit layout already gives (tests_toolhelp.rs).
// provenance: wine-data dlls/kernel32/tests/process.c 1253-1260, module.c 1293-1297 (test
// expectations)

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const PE: u32 = 0x2000;
const INFO: u32 = 0x2800;
const FILL: u8 = 0xaa;

static EXE: runtime::ModuleData = runtime::ModuleData {
    name: "wide.exe",
    path: "C:\\Game\\wide.exe",
    base: 0x40_0000,
    size: 0x3000,
    entry: 0x40_1000,
    is_dll: false,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

fn process(long_mode: bool) -> Context {
    #[cfg_attr(not(feature = "x64"), allow(unused_mut))]
    let mut ctx = context();
    init_state(0x40_0000, 0..0);
    crate::program::set_modules_for_tests(&[&EXE]);
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = long_mode;
    }
    #[cfg(not(feature = "x64"))]
    let _ = long_mode;
    ctx
}

fn widths() -> &'static [bool] {
    if cfg!(feature = "x64") {
        &[false, true]
    } else {
        &[false]
    }
}

fn fill(ctx: &mut Context, at: u32, len: u32) {
    for i in 0..len {
        ctx.memory.write::<u8>(at + i, FILL);
    }
}

/// One caller's PROCESSENTRY32(W): sizeof, and where th32ModuleID is (cntThreads,
/// th32ParentProcessID, pcPriClassBase, dwFlags and szExeFile follow it, 4 bytes each).
fn check_entry(long_mode: bool, wide: bool, size: u32, module_id: u32) {
    let mut ctx = process(long_mode);
    let me = GetCurrentProcessId(&mut ctx);
    let snap = CreateToolhelp32Snapshot(&mut ctx, 2, 0);
    assert_ne!(snap, 0xffff_ffff);
    let first = |ctx: &mut Context| {
        if wide {
            Process32FirstW(ctx, snap, PE)
        } else {
            Process32First(ctx, snap, PE)
        }
    };
    let row = format!("64-bit {long_mode}, wide {wide}");

    fill(&mut ctx, PE, 0x280);
    ctx.memory.write::<u32>(PE, size - 1);
    set_last_error(0xdead_beef);
    assert!(!first(&mut ctx), "{row}");
    assert_eq!(last_error(), 122, "{row}"); // ERROR_INSUFFICIENT_BUFFER

    ctx.memory.write::<u32>(PE, size);
    assert!(first(&mut ctx), "{row}");
    let dword = |at: u32| ctx.memory.read::<u32>(PE + at);
    assert_eq!(dword(0), size, "{row}: dwSize kept");
    assert_eq!(dword(4), 0, "{row}: cntUsage");
    assert_eq!(dword(8), me, "{row}: th32ProcessID");
    if long_mode {
        assert_eq!(ctx.memory.read::<u64>(PE + 16), 0, "{row}: heap id");
    } else {
        assert_eq!(dword(12), 0, "{row}: heap id");
    }
    assert_eq!(dword(module_id), 0, "{row}: th32ModuleID");
    assert!(dword(module_id + 4) >= 1, "{row}: cntThreads");
    let parent = super::child::parent_process_id();
    assert_eq!(dword(module_id + 8), parent, "{row}: parent");
    assert!([6, 8].contains(&dword(module_id + 12)), "{row}: priority");
    assert_eq!(dword(module_id + 16), 0, "{row}: dwFlags");

    let name_at = module_id + 20;
    let unit = if wide { 2 } else { 1 };
    let name: Vec<u16> = (0..9)
        .map(|i| {
            let at = PE + name_at + unit * i;
            if wide {
                ctx.memory.read::<u16>(at)
            } else {
                u16::from(ctx.memory.read::<u8>(at))
            }
        })
        .collect();
    assert_eq!(String::from_utf16_lossy(&name), "wide.exe\0", "{row}");
    let end = PE + name_at + unit * 260;
    assert_eq!(ctx.memory.read::<u8>(end), FILL, "{row}: past szExeFile");

    let more = if wide {
        Process32NextW(&mut ctx, snap, PE)
    } else {
        Process32Next(&mut ctx, snap, PE)
    };
    assert!(!more, "{row}");
    assert_eq!(last_error(), 18, "{row}"); // ERROR_NO_MORE_FILES
}

#[test]
fn process_entries_have_the_callers_layout() {
    in_own_process(
        concat!(module_path!(), "::process_entries_have_the_callers_layout"),
        || {
            for &long_mode in widths() {
                // sizeof A and W, and th32ModuleID's offset
                let (a, w, module_id) = if long_mode {
                    (304, 568, 24)
                } else {
                    (296, 556, 16)
                };
                check_entry(long_mode, false, a, module_id);
                check_entry(long_mode, true, w, module_id);
            }
        },
    );
}

#[test]
fn module_information_has_the_callers_layout() {
    in_own_process(
        concat!(
            module_path!(),
            "::module_information_has_the_callers_layout"
        ),
        || {
            for &long_mode in widths() {
                let mut ctx = process(long_mode);
                let ptr: u32 = if long_mode { 8 } else { 4 };
                let size = 3 * ptr;
                fill(&mut ctx, INFO, 0x40);
                set_last_error(0xdead_beef);
                let me = 0xffff_ffff; // GetCurrentProcess()
                assert!(!K32GetModuleInformation(
                    &mut ctx,
                    me,
                    0x40_0000,
                    INFO,
                    size - 1
                ));
                assert_eq!(last_error(), 122);
                assert!(K32GetModuleInformation(&mut ctx, me, 0x40_0000, INFO, size));
                let pointer = |at: u32| {
                    if long_mode {
                        ctx.memory.read::<u64>(at)
                    } else {
                        u64::from(ctx.memory.read::<u32>(at))
                    }
                };
                assert_eq!(pointer(INFO), 0x40_0000, "lpBaseOfDll");
                assert_eq!(ctx.memory.read::<u32>(INFO + ptr), 0x3000, "SizeOfImage");
                assert_eq!(pointer(INFO + 2 * ptr), 0x40_1000, "EntryPoint");
                assert_eq!(ctx.memory.read::<u8>(INFO + size), FILL, "past the struct");
            }
        },
    );
}
