//! Toolhelp snapshots: CreateToolhelp32Snapshot with TH32CS_SNAPPROCESS / TH32CS_SNAPTHREAD,
//! walked by Process32First/Next and Thread32First/Next. The snapshot holds this process and
//! its threads only: other processes (a parent, children, the rest of the host) aren't seen
//! from here, reported through faked!.
// provenance-default: wine-informed (dlls/kernel32/toolhelp.c; the structures are winnt.h/tlhelp32.h ABI)

use runtime::Context;

use crate::kernel32::{self, Object, lock};

const TH32CS_SNAPHEAPLIST: u32 = 0x1;
const TH32CS_SNAPPROCESS: u32 = 0x2;
const TH32CS_SNAPTHREAD: u32 = 0x4;
const TH32CS_SNAPMODULE: u32 = 0x8;
const TH32CS_SNAPMODULE32: u32 = 0x10;
const INVALID_HANDLE_VALUE: u32 = 0xffff_ffff;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NO_MORE_FILES: u32 = 18;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;
/// sizeof(PROCESSENTRY32) (tlhelp32.h: nine DWORD/LONG/ULONG_PTR fields, then
/// CHAR szExeFile[MAX_PATH]) and sizeof(THREADENTRY32) (seven DWORD/LONG fields), 32-bit.
const PROCESSENTRY32_SIZE: u32 = 9 * 4 + 260;
const THREADENTRY32_SIZE: u32 = 7 * 4;
/// NORMAL_PRIORITY_CLASS's base priority, a normal thread's too.
const NORMAL_BASE_PRIORITY: u32 = 8;

struct ProcessEntry {
    id: u32,
    threads: u32,
    parent: u32,
    exe: String,
}

/// What a snapshot captured, and where Process32Next / Thread32Next are.
pub struct Snapshot {
    processes: Vec<ProcessEntry>,
    /// (thread id, owner process id)
    threads: Vec<(u32, u32)>,
    process_pos: usize,
    thread_pos: usize,
}

/// This process's live threads: the first (1) and those create_thread made that haven't ended.
fn live_threads() -> Vec<u32> {
    let next = lock().next_thread_id;
    (1..next)
        .filter(|&id| super::thread::thread_alive(id))
        .collect()
}

/// The dwSize a PROCESSENTRY32 / THREADENTRY32 starts with, None when it can't be read.
fn read_size(mem: &runtime::Memory, addr: u32) -> Option<u32> {
    let b = crate::guest::bytes(mem, addr, 4)?;
    Some(u32::from_le_bytes([
        *b.first()?,
        *b.get(1)?,
        *b.get(2)?,
        *b.get(3)?,
    ]))
}

/// CreateToolhelp32Snapshot: a snapshot of the processes and/or threads (th32ProcessID only
/// matters for module and heap lists). Flags naming none of process, thread or module lists:
/// INVALID_HANDLE_VALUE, ERROR_CALL_NOT_IMPLEMENTED, as Wine.
// Wine: dlls/kernel32/toolhelp.c CreateToolhelp32Snapshot (fill_process: cntUsage, heap and
// module ids 0, pcPriClassBase the process's base priority, dwFlags 0; fill_thread)
#[win32_derive::dllexport]
pub fn CreateToolhelp32Snapshot(_ctx: &mut Context, dwFlags: u32, th32ProcessID: u32) -> u32 {
    let _ = th32ProcessID;
    if dwFlags & (TH32CS_SNAPPROCESS | TH32CS_SNAPTHREAD | TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32)
        == 0
    {
        crate::faked::faked!(
            "kernel32",
            "CreateToolhelp32Snapshot: only process, thread and module flags (as Wine): ERROR_CALL_NOT_IMPLEMENTED"
        );
        kernel32::set_last_error(ERROR_CALL_NOT_IMPLEMENTED);
        return INVALID_HANDLE_VALUE;
    }
    if dwFlags & (TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32 | TH32CS_SNAPHEAPLIST) != 0 {
        crate::faked::faked!(
            "kernel32",
            "CreateToolhelp32Snapshot: modules and heaps aren't listed (Module32First/Heap32ListFirst aren't implemented)"
        );
    }
    let me = super::extra::current_process_id();
    let threads = live_threads();
    let mut snap = Snapshot {
        processes: vec![],
        threads: vec![],
        process_pos: 0,
        thread_pos: 0,
    };
    if dwFlags & (TH32CS_SNAPPROCESS | TH32CS_SNAPTHREAD) != 0 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateToolhelp32Snapshot: only this process and its threads are listed (no parent, children or other processes; th32ParentProcessID 0)"
        );
    }
    if dwFlags & TH32CS_SNAPPROCESS != 0 {
        let exe = super::dll::module_path(0)
            .map(|p| p.rsplit(['\\', '/']).next().unwrap_or_default().to_string())
            .unwrap_or_default();
        snap.processes.push(ProcessEntry {
            id: me,
            threads: u32::try_from(threads.len()).unwrap_or(u32::MAX),
            parent: 0,
            exe,
        });
    }
    if dwFlags & TH32CS_SNAPTHREAD != 0 {
        snap.threads = threads.into_iter().map(|t| (t, me)).collect();
    }
    lock().objects.add(Object::Snapshot(snap)).to_raw()
}

/// The snapshot behind `h`, given to `f`; None (ERROR_INVALID_HANDLE) when it is none.
fn with_snapshot<R>(h: u32, f: impl FnOnce(&mut Snapshot) -> R) -> Option<R> {
    let mut k = lock();
    match k.objects.get_mut(crate::HANDLE::from_raw(h)) {
        Some(Object::Snapshot(s)) => Some(f(s)),
        _ => None,
    }
}

/// Process32First/Next: the next PROCESSENTRY32, or FALSE with ERROR_NO_MORE_FILES.
// Wine: dlls/kernel32/toolhelp.c process_next (dwSize checked first: ERROR_INSUFFICIENT_BUFFER;
// a handle that isn't a snapshot fails in MapViewOfFile: ERROR_INVALID_HANDLE)
fn process_next(ctx: &mut Context, h: u32, lppe: u32, first: bool) -> bool {
    let Some(size) = read_size(&ctx.memory, lppe) else {
        crate::guest::bad_pointer("Process32First/Next", lppe);
        return false;
    };
    if size < PROCESSENTRY32_SIZE {
        kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    let entry = with_snapshot(h, |s| {
        if first {
            s.process_pos = 0;
        }
        let e = s.processes.get(s.process_pos).map(|p| {
            let mut out = Vec::with_capacity(PROCESSENTRY32_SIZE as usize);
            // cntUsage, th32ProcessID, th32DefaultHeapID, th32ModuleID, cntThreads,
            // th32ParentProcessID, pcPriClassBase, dwFlags
            for v in [0, p.id, 0, 0, p.threads, p.parent, NORMAL_BASE_PRIORITY, 0] {
                out.extend_from_slice(&u32::to_le_bytes(v));
            }
            let mut name = [0u8; 260];
            for (d, c) in name.iter_mut().take(259).zip(p.exe.chars()) {
                *d = if c.is_ascii() { c as u8 } else { b'?' };
            }
            out.extend_from_slice(&name);
            out
        });
        if e.is_some() {
            s.process_pos = s.process_pos.saturating_add(1);
        }
        e
    });
    let Some(entry) = entry else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let Some(bytes) = entry else {
        kernel32::set_last_error(ERROR_NO_MORE_FILES);
        return false;
    };
    if !crate::guest::write_bytes(&mut ctx.memory, lppe.wrapping_add(4), &bytes) {
        crate::guest::bad_pointer("Process32First/Next", lppe);
        return false;
    }
    true
}

/// Thread32First/Next: the next THREADENTRY32, or FALSE with ERROR_NO_MORE_FILES.
// Wine: dlls/kernel32/toolhelp.c next_thread
fn thread_next(ctx: &mut Context, h: u32, lpte: u32, first: bool) -> bool {
    let Some(size) = read_size(&ctx.memory, lpte) else {
        crate::guest::bad_pointer("Thread32First/Next", lpte);
        return false;
    };
    if size < THREADENTRY32_SIZE {
        kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    let entry = with_snapshot(h, |s| {
        if first {
            s.thread_pos = 0;
        }
        let e = s.threads.get(s.thread_pos).copied();
        if e.is_some() {
            s.thread_pos = s.thread_pos.saturating_add(1);
        }
        e
    });
    let Some(entry) = entry else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let Some((tid, owner)) = entry else {
        kernel32::set_last_error(ERROR_NO_MORE_FILES);
        return false;
    };
    // dwSize (kept as the caller set it: Wine copies the stored entry, whose dwSize is
    // sizeof(THREADENTRY32)), cntUsage, th32ThreadID, th32OwnerProcessID, tpBasePri,
    // tpDeltaPri, dwFlags
    let mut out = Vec::with_capacity(THREADENTRY32_SIZE as usize);
    for v in [
        THREADENTRY32_SIZE,
        0,
        tid,
        owner,
        NORMAL_BASE_PRIORITY,
        0,
        0,
    ] {
        out.extend_from_slice(&u32::to_le_bytes(v));
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpte, &out) {
        crate::guest::bad_pointer("Thread32First/Next", lpte);
        return false;
    }
    true
}

// Wine: dlls/kernel32/toolhelp.c Process32First
#[win32_derive::dllexport]
pub fn Process32First(ctx: &mut Context, hSnapshot: u32, lppe: u32) -> bool {
    process_next(ctx, hSnapshot, lppe, true)
}

// Wine: dlls/kernel32/toolhelp.c Process32Next
#[win32_derive::dllexport]
pub fn Process32Next(ctx: &mut Context, hSnapshot: u32, lppe: u32) -> bool {
    process_next(ctx, hSnapshot, lppe, false)
}

// Wine: dlls/kernel32/toolhelp.c Thread32First
#[win32_derive::dllexport]
pub fn Thread32First(ctx: &mut Context, hSnapshot: u32, lpte: u32) -> bool {
    thread_next(ctx, hSnapshot, lpte, true)
}

// Wine: dlls/kernel32/toolhelp.c Thread32Next
#[win32_derive::dllexport]
pub fn Thread32Next(ctx: &mut Context, hSnapshot: u32, lpte: u32) -> bool {
    thread_next(ctx, hSnapshot, lpte, false)
}
