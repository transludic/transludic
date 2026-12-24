//! Toolhelp snapshots (CreateToolhelp32Snapshot, Process32*/Thread32* were unimplemented, so
//! GetProcAddress gave NULL and Wine's process.c child, doChild 441, jumped to address 0).
//! Expected values: Wine's process.c test_Toolhelp 1255-1260 (the child's own entry:
//! cntUsage, th32DefaultHeapID, th32ModuleID and dwFlags 0; pcPriClassBase 6 or 8) and doChild
//! 441-451 (its own process id is in the list); toolhelp.c test_process/test_thread 154-161 and
//! 358-361 (a snapshot without a list returns no entry: Process32First/Thread32First FALSE) and
//! 191/338 (the calling thread is listed); dlls/kernel32/toolhelp.c process_next/next_thread
//! (dwSize too small: ERROR_INSUFFICIENT_BUFFER; past the end: ERROR_NO_MORE_FILES), and
//! CreateToolhelp32Snapshot's ERROR_CALL_NOT_IMPLEMENTED for a heap-list-only snapshot.

use super::*;
use crate::test_util::{context, in_own_process};

const PE: u32 = 0x2000;
const TE: u32 = 0x2200;
const PE_SIZE: u32 = 296; // sizeof(PROCESSENTRY32), 32-bit
const TE_SIZE: u32 = 28; // sizeof(THREADENTRY32)

#[test]
fn snapshot_lists_this_process_and_its_threads() {
    in_own_process(
        concat!(
            module_path!(),
            "::snapshot_lists_this_process_and_its_threads"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let me = GetCurrentProcessId(&mut ctx);
            let tid = GetCurrentThreadId(&mut ctx);

            // TH32CS_SNAPPROCESS: this process, as doChild and test_Toolhelp read it.
            let snap = CreateToolhelp32Snapshot(&mut ctx, 2, 0);
            assert_ne!(snap, 0xffff_ffff);
            ctx.memory.write::<u32>(PE, PE_SIZE);
            assert!(Process32First(&mut ctx, snap, PE));
            let field = |ctx: &runtime::Context, i: u32| ctx.memory.read::<u32>(PE + 4 * i);
            assert_eq!(field(&ctx, 2), me, "th32ProcessID");
            assert_eq!(field(&ctx, 1), 0, "cntUsage");
            assert_eq!(field(&ctx, 3), 0, "th32DefaultHeapID");
            assert_eq!(field(&ctx, 4), 0, "th32ModuleID");
            assert!(field(&ctx, 5) >= 1, "cntThreads");
            assert!([6, 8].contains(&field(&ctx, 7)), "pcPriClassBase");
            assert_eq!(field(&ctx, 8), 0, "dwFlags");
            set_last_error(0xdead_beef);
            assert!(!Process32Next(&mut ctx, snap, PE));
            assert_eq!(last_error(), 18); // ERROR_NO_MORE_FILES
            // First starts over; a dwSize too small is ERROR_INSUFFICIENT_BUFFER.
            assert!(Process32First(&mut ctx, snap, PE));
            ctx.memory.write::<u32>(PE, PE_SIZE - 1);
            assert!(!Process32First(&mut ctx, snap, PE));
            assert_eq!(last_error(), 122);
            // No thread list in a process snapshot.
            ctx.memory.write::<u32>(TE, TE_SIZE);
            set_last_error(0xdead_beef);
            assert!(!Thread32First(&mut ctx, snap, TE));
            assert_eq!(last_error(), 18);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(snap)));

            // TH32CS_SNAPTHREAD: the calling thread is listed, owned by this process; no
            // process list.
            let snap = CreateToolhelp32Snapshot(&mut ctx, 4, 0);
            assert_ne!(snap, 0xffff_ffff);
            assert!(Thread32First(&mut ctx, snap, TE));
            let mut found = false;
            loop {
                let (id, owner) = (
                    ctx.memory.read::<u32>(TE + 8),
                    ctx.memory.read::<u32>(TE + 12),
                );
                assert_eq!(owner, me);
                found |= id == tid;
                if !Thread32Next(&mut ctx, snap, TE) {
                    break;
                }
            }
            assert!(found);
            assert_eq!(last_error(), 18);
            ctx.memory.write::<u32>(PE, PE_SIZE);
            assert!(!Process32First(&mut ctx, snap, PE));
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(snap)));

            // Not a snapshot: FALSE, ERROR_INVALID_HANDLE. Heap lists alone aren't supported.
            set_last_error(0xdead_beef);
            assert!(!Process32First(&mut ctx, 0x7777, PE));
            assert_eq!(last_error(), 6);
            assert_eq!(CreateToolhelp32Snapshot(&mut ctx, 1, 0), 0xffff_ffff);
            assert_eq!(last_error(), 120); // ERROR_CALL_NOT_IMPLEMENTED
        },
    );
}

static TH_EXE: runtime::ModuleData = runtime::ModuleData {
    name: "th.exe",
    path: "C:\\Game\\th.exe",
    base: 0x40_0000,
    size: 0x3000,
    entry: 0,
    is_dll: false,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

/// A translated DLL that was never loaded: not in the module list.
static TH_UNLOADED: runtime::ModuleData = runtime::ModuleData {
    name: "later.dll",
    path: "C:\\Game\\later.dll",
    base: 0x10_0000,
    size: 0x1000,
    entry: 0,
    is_dll: true,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

const ME: u32 = 0x2400;
const ME_SIZE: u32 = 548; // sizeof(MODULEENTRY32), 32-bit
const MEW_SIZE: u32 = 1064; // sizeof(MODULEENTRY32W)

/// The module walk of a TH32CS_SNAPMODULE snapshot, read through Module32First/Next (A):
/// (szModule, szExePath, modBaseAddr, modBaseSize, th32ProcessID), checking hModule, the ids and
/// the caller's dwSize kept.
fn walk_a(ctx: &mut runtime::Context, snap: u32) -> Vec<(String, String, u32, u32, u32)> {
    let mut out = vec![];
    ctx.memory.write::<u32>(ME, ME_SIZE + 4);
    let mut more = Module32First(ctx, snap, ME);
    while more {
        let f = |i: u32| ctx.memory.read::<u32>(ME + 4 * i);
        assert_eq!(
            f(0),
            ME_SIZE + 4,
            "dwSize kept (module_nextA doesn't write it)"
        );
        assert_eq!(f(1), 1, "th32ModuleID");
        assert_eq!((f(3), f(4)), (0xFFFF, 0xFFFF), "usage counts");
        assert_eq!(f(7), f(5), "hModule is modBaseAddr");
        out.push((
            ctx.memory.read_str(ME + 32),
            ctx.memory.read_str(ME + 32 + 256),
            f(5),
            f(6),
            f(2),
        ));
        more = Module32Next(ctx, snap, ME);
    }
    out
}

/// Module32First/Next (A and W) were missing (A) or unimplemented (W) while module snapshots
/// succeeded, so a program walking them called address 0. Expected values: Wine's
/// dlls/kernel32/toolhelp.c fill_module (th32ModuleID 1, GlblcntUsage/ProccntUsage 0xFFFF,
/// hModule = modBaseAddr, W dwSize = sizeof(MODULEENTRY32W)), module_nextA/W (dwSize too small:
/// ERROR_INSUFFICIENT_BUFFER; past the end: ERROR_NO_MORE_FILES), fetch_module (no list
/// without TH32CS_SNAPMODULE) and tests/toolhelp.c test_module 495-548 (the exe and the system
/// DLLs listed once each, th32ProcessID the pid asked for, First starts over, no process or
/// thread in a module snapshot, nothing after CloseHandle) and test_module32_only 476-480.
#[test]
fn module_snapshot_lists_this_process_modules() {
    in_own_process(
        concat!(
            module_path!(),
            "::module_snapshot_lists_this_process_modules"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            crate::program::set_modules_for_tests(&[&TH_EXE, &TH_UNLOADED]);
            register_module("kernel32");
            register_module("ntdll");
            let me = GetCurrentProcessId(&mut ctx);

            let snap = CreateToolhelp32Snapshot(&mut ctx, 8, 0);
            assert_ne!(snap, 0xffff_ffff);
            let mods = walk_a(&mut ctx, snap);
            let names: Vec<&str> = mods.iter().map(|m| m.0.as_str()).collect();
            assert_eq!(names, ["th.exe", "kernel32.dll", "ntdll.dll"]);
            assert_eq!(mods[0].1, "C:\\Game\\th.exe");
            assert_eq!((mods[0].2, mods[0].3), (0x40_0000, 0x3000));
            assert!(
                mods[1]
                    .1
                    .eq_ignore_ascii_case("C:\\WINDOWS\\SYSTEM\\kernel32.dll")
            );
            assert!(mods.iter().all(|m| m.4 == me), "th32ProcessID");
            set_last_error(0xdead_beef);
            assert!(!Module32Next(&mut ctx, snap, ME));
            assert_eq!(last_error(), 18); // ERROR_NO_MORE_FILES
            // First starts over: the same walk again.
            assert_eq!(walk_a(&mut ctx, snap), mods);
            // dwSize too small: ERROR_INSUFFICIENT_BUFFER, for A and for W.
            ctx.memory.write::<u32>(ME, ME_SIZE - 1);
            assert!(!Module32First(&mut ctx, snap, ME));
            assert_eq!(last_error(), 122);
            ctx.memory.write::<u32>(ME, ME_SIZE);
            assert!(!Module32FirstW(&mut ctx, snap, ME));
            assert_eq!(last_error(), 122);

            // W: the whole entry, dwSize set to sizeof(MODULEENTRY32W), UTF-16 names.
            ctx.memory.write::<u32>(ME, MEW_SIZE + 8);
            assert!(Module32FirstW(&mut ctx, snap, ME));
            assert_eq!(ctx.memory.read::<u32>(ME), MEW_SIZE);
            assert_eq!(ctx.memory.read::<u32>(ME + 4 * 5), 0x40_0000);
            let wname: Vec<u16> = (0..7)
                .map(|i| ctx.memory.read::<u16>(ME + 32 + 2 * i))
                .collect();
            assert_eq!(String::from_utf16_lossy(&wname), "th.exe\0");
            assert!(Module32NextW(&mut ctx, snap, ME));
            assert!(Module32NextW(&mut ctx, snap, ME));
            assert!(!Module32NextW(&mut ctx, snap, ME));
            assert_eq!(last_error(), 18);

            // A module snapshot has no process or thread.
            ctx.memory.write::<u32>(PE, PE_SIZE);
            assert!(!Process32First(&mut ctx, snap, PE));
            ctx.memory.write::<u32>(TE, TE_SIZE);
            assert!(!Thread32First(&mut ctx, snap, TE));
            // The own pid asked for explicitly: the same list.
            let by_pid = CreateToolhelp32Snapshot(&mut ctx, 8, me);
            assert_eq!(walk_a(&mut ctx, by_pid), mods);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(by_pid)));
            // Closed: not a snapshot any more.
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(snap)));
            ctx.memory.write::<u32>(ME, ME_SIZE);
            assert!(!Module32First(&mut ctx, snap, ME));
            assert_eq!(last_error(), 6);

            // TH32CS_SNAPMODULE32 alone: no module.
            let snap32 = CreateToolhelp32Snapshot(&mut ctx, 0x10, 0);
            assert_ne!(snap32, 0xffff_ffff);
            assert!(!Module32First(&mut ctx, snap32, ME));
        },
    );
}
