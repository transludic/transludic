//! Toolhelp snapshots: CreateToolhelp32Snapshot with TH32CS_SNAPPROCESS / TH32CS_SNAPTHREAD /
//! TH32CS_SNAPMODULE, walked by Process32First/Next, Thread32First/Next and Module32First/Next
//! (process and module entries A and W). The snapshot holds this process, its threads and its modules only: other
//! processes (a parent, children, the rest of the host) aren't seen from here, reported
//! through faked!.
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
/// sizeof(PROCESSENTRY32) and sizeof(PROCESSENTRY32W) (tlhelp32.h: nine DWORD/LONG/ULONG_PTR
/// fields, then CHAR or WCHAR szExeFile[MAX_PATH]). In a 64-bit program th32DefaultHeapID is 8
/// bytes at offset 16, after 4 bytes of padding, and the whole is a multiple of 8.
const PROCESSENTRY32_SIZE: u32 = 9 * 4 + 260;
const PROCESSENTRY32W_SIZE: u32 = 9 * 4 + 2 * 260;
const PROCESSENTRY32_SIZE_64: u32 = 304;
const PROCESSENTRY32W_SIZE_64: u32 = 568;
/// sizeof(THREADENTRY32) (seven DWORD/LONG fields), in either width.
const THREADENTRY32_SIZE: u32 = 7 * 4;
/// sizeof(MODULEENTRY32) and sizeof(MODULEENTRY32W) (tlhelp32.h: eight DWORD/pointer fields,
/// then szModule[MAX_MODULE_NAME32 + 1 = 256] and szExePath[MAX_PATH], CHAR or WCHAR), 32-bit.
const MODULEENTRY32_SIZE: u32 = 8 * 4 + 256 + 260;
const MODULEENTRY32W_SIZE: u32 = 8 * 4 + 2 * (256 + 260);
/// The same in a 64-bit program: modBaseAddr and hModule are pointers, each at a multiple of 8.
const MODULEENTRY32_SIZE_64: u32 = 568;
const MODULEENTRY32W_SIZE_64: u32 = 1080;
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
    /// (base, size, path) of each module, and the process they belong to.
    modules: Vec<(u32, u32, String)>,
    module_pid: u32,
    process_pos: usize,
    thread_pos: usize,
    module_pos: usize,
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
pub fn CreateToolhelp32Snapshot(ctx: &mut Context, dwFlags: u32, th32ProcessID: u32) -> u32 {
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
    if dwFlags & TH32CS_SNAPHEAPLIST != 0 {
        crate::faked::faked!(
            "kernel32",
            "CreateToolhelp32Snapshot: heaps aren't listed (Heap32ListFirst isn't implemented)"
        );
    }
    let me = super::extra::current_process_id();
    let threads = live_threads();
    let mut snap = Snapshot {
        processes: vec![],
        threads: vec![],
        modules: vec![],
        module_pid: if th32ProcessID == 0 {
            me
        } else {
            th32ProcessID
        },
        process_pos: 0,
        thread_pos: 0,
        module_pos: 0,
    };
    // Modules only with TH32CS_SNAPMODULE (TH32CS_SNAPMODULE32 alone lists none: Wine
    // fetch_module, toolhelp.c test_module32_only); those of th32ProcessID, 0 being this process.
    if dwFlags & TH32CS_SNAPMODULE != 0 {
        if snap.module_pid == me {
            snap.modules = super::dll::module_list(ctx);
        } else {
            crate::faked::faked!(
                "kernel32",
                "CreateToolhelp32Snapshot: another process's modules aren't seen (an empty module list)"
            );
        }
    }
    if dwFlags & (TH32CS_SNAPPROCESS | TH32CS_SNAPTHREAD) != 0 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateToolhelp32Snapshot: only this process and its threads are listed (no parent, children or other processes; th32ParentProcessID is the parent's id)"
        );
    }
    if dwFlags & TH32CS_SNAPPROCESS != 0 {
        let exe = super::dll::module_path(0)
            .map(|p| p.rsplit(['\\', '/']).next().unwrap_or_default().to_string())
            .unwrap_or_default();
        snap.processes.push(ProcessEntry {
            id: me,
            threads: u32::try_from(threads.len()).unwrap_or(u32::MAX),
            parent: super::child::parent_process_id(),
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

/// Process32First/Next (A and W): the next PROCESSENTRY32(W) in the caller's layout, or FALSE
/// with ERROR_NO_MORE_FILES. dwSize, which must cover that layout, is kept.
// Wine: dlls/kernel32/toolhelp.c process_next (dwSize checked first: ERROR_INSUFFICIENT_BUFFER;
// a handle that isn't a snapshot fails in MapViewOfFile: ERROR_INVALID_HANDLE)
fn process_next(ctx: &mut Context, h: u32, lppe: u32, first: bool, wide: bool) -> bool {
    let Some(size) = read_size(&ctx.memory, lppe) else {
        crate::guest::bad_pointer("Process32First/Next", lppe);
        return false;
    };
    let long_mode = ctx.cpu.long_mode();
    let need = match (long_mode, wide) {
        (false, false) => PROCESSENTRY32_SIZE,
        (false, true) => PROCESSENTRY32W_SIZE,
        (true, false) => PROCESSENTRY32_SIZE_64,
        (true, true) => PROCESSENTRY32W_SIZE_64,
    };
    if size < need {
        kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    let entry = with_snapshot(h, |s| {
        if first {
            s.process_pos = 0;
        }
        let e = s.processes.get(s.process_pos).map(|p| {
            // From offset 4: cntUsage, th32ProcessID
            let mut out = Vec::with_capacity(need as usize);
            for v in [0, p.id] {
                out.extend_from_slice(&u32::to_le_bytes(v));
            }
            // th32DefaultHeapID (ULONG_PTR, with the padding before it in a 64-bit program)
            let heap_id: &[u8] = if long_mode { &[0; 12] } else { &[0; 4] };
            out.extend_from_slice(heap_id);
            // th32ModuleID, cntThreads, th32ParentProcessID, pcPriClassBase, dwFlags
            for v in [0, p.threads, p.parent, NORMAL_BASE_PRIORITY, 0] {
                out.extend_from_slice(&u32::to_le_bytes(v));
            }
            out.extend_from_slice(&fixed_text(&p.exe, 260, wide));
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
    process_next(ctx, hSnapshot, lppe, true, false)
}

// Wine: dlls/kernel32/toolhelp.c process_next (above)
#[win32_derive::dllexport]
pub fn Process32FirstW(ctx: &mut Context, hSnapshot: u32, lppe: u32) -> bool {
    process_next(ctx, hSnapshot, lppe, true, true)
}

// Wine: dlls/kernel32/toolhelp.c Process32Next
#[win32_derive::dllexport]
pub fn Process32Next(ctx: &mut Context, hSnapshot: u32, lppe: u32) -> bool {
    process_next(ctx, hSnapshot, lppe, false, false)
}

// Wine: dlls/kernel32/toolhelp.c process_next (above)
#[win32_derive::dllexport]
pub fn Process32NextW(ctx: &mut Context, hSnapshot: u32, lppe: u32) -> bool {
    process_next(ctx, hSnapshot, lppe, false, true)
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

/// The bytes of `text` in `units` units of `T`, truncated to leave a NUL, then NUL-padded (an
/// ANSI unit for a non-ASCII char is '?').
fn fixed_text(text: &str, units: usize, wide: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(units.saturating_mul(if wide { 2 } else { 1 }));
    if wide {
        for u in text.encode_utf16().take(units.saturating_sub(1)) {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.resize(units.saturating_mul(2), 0);
    } else {
        for c in text.chars().take(units.saturating_sub(1)) {
            out.push(if c.is_ascii() { c as u8 } else { b'?' });
        }
        out.resize(units, 0);
    }
    out
}

/// Module32First/Next (A and W): the next MODULEENTRY32(W), or FALSE with ERROR_NO_MORE_FILES.
/// The W entry is copied whole (dwSize = sizeof(MODULEENTRY32W)); the A one from th32ModuleID
/// on, keeping the caller's dwSize. th32ModuleID 1 and the usage counts 0xFFFF are Wine's.
// Wine: dlls/kernel32/toolhelp.c module_nextW / module_nextA (dwSize checked first:
// ERROR_INSUFFICIENT_BUFFER; a handle that isn't a snapshot fails in MapViewOfFile:
// ERROR_INVALID_HANDLE), fill_module
fn module_next(ctx: &mut Context, h: u32, lpme: u32, first: bool, wide: bool) -> bool {
    let api = if wide {
        "Module32FirstW/NextW"
    } else {
        "Module32First/Next"
    };
    let Some(size) = read_size(&ctx.memory, lpme) else {
        crate::guest::bad_pointer(api, lpme);
        return false;
    };
    let long_mode = ctx.cpu.long_mode();
    let want = match (long_mode, wide) {
        (false, false) => MODULEENTRY32_SIZE,
        (false, true) => MODULEENTRY32W_SIZE,
        (true, false) => MODULEENTRY32_SIZE_64,
        (true, true) => MODULEENTRY32W_SIZE_64,
    };
    if size < want {
        kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    let entry = with_snapshot(h, |s| {
        if first {
            s.module_pos = 0;
        }
        let e = s
            .modules
            .get(s.module_pos)
            .cloned()
            .map(|m| (m, s.module_pid));
        if e.is_some() {
            s.module_pos = s.module_pos.saturating_add(1);
        }
        e
    });
    let Some(entry) = entry else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let Some(((base, image_size, path), pid)) = entry else {
        kernel32::set_last_error(ERROR_NO_MORE_FILES);
        return false;
    };
    let name = path.rsplit(['\\', '/']).next().unwrap_or_default();
    let mut out = Vec::with_capacity(want as usize);
    // dwSize (W only), th32ModuleID, th32ProcessID, GlblcntUsage, ProccntUsage, modBaseAddr,
    // modBaseSize, hModule
    if wide {
        out.extend_from_slice(&want.to_le_bytes());
    }
    let words: &[u32] = if long_mode {
        // (0: padding before each pointer, and the pointers' high halves)
        &[1, pid, 0xFFFF, 0xFFFF, 0, base, 0, image_size, 0, base, 0]
    } else {
        &[1, pid, 0xFFFF, 0xFFFF, base, image_size, base]
    };
    for v in words {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend(fixed_text(name, 256, wide));
    out.extend(fixed_text(&path, 260, wide));
    let at = if wide { lpme } else { lpme.wrapping_add(4) };
    if !crate::guest::write_bytes(&mut ctx.memory, at, &out) {
        crate::guest::bad_pointer(api, lpme);
        return false;
    }
    true
}

// Wine: dlls/kernel32/toolhelp.c Module32First
#[win32_derive::dllexport]
pub fn Module32First(ctx: &mut Context, hSnapshot: u32, lpme: u32) -> bool {
    module_next(ctx, hSnapshot, lpme, true, false)
}

// Wine: dlls/kernel32/toolhelp.c Module32Next
#[win32_derive::dllexport]
pub fn Module32Next(ctx: &mut Context, hSnapshot: u32, lpme: u32) -> bool {
    module_next(ctx, hSnapshot, lpme, false, false)
}

// Wine: dlls/kernel32/toolhelp.c Module32FirstW
#[win32_derive::dllexport]
pub fn Module32FirstW(ctx: &mut Context, hSnapshot: u32, lpme: u32) -> bool {
    module_next(ctx, hSnapshot, lpme, true, true)
}

// Wine: dlls/kernel32/toolhelp.c Module32NextW
#[win32_derive::dllexport]
pub fn Module32NextW(ctx: &mut Context, hSnapshot: u32, lpme: u32) -> bool {
    module_next(ctx, hSnapshot, lpme, false, true)
}

/// sizeof(SYSTEM_PROCESS_INFORMATION) up to its ti[] array and sizeof(SYSTEM_THREAD_INFORMATION),
/// 32-bit (winternl.h offsets: ti at 0xb8, ClientId at 0x20 of a 0x40-byte thread entry).
const SPI_HEADER_SIZE: u32 = 0xb8;
const STI_SIZE: u32 = 0x40;

/// NtQuerySystemInformation(SystemProcessInformation, 5): this process's
/// SYSTEM_PROCESS_INFORMATION, its threads (ti[]) in creation order as the TH32CS_SNAPTHREAD
/// snapshot lists them (toolhelp.c get_id_thread compares the two), then its image name
/// (ProcessName.Buffer points there). Returns (status, the bytes needed); a buffer smaller than
/// that is STATUS_INFO_LENGTH_MISMATCH with nothing written (a NULL buffer of size 0 included,
/// the size query get_id_thread starts with).
// Wine: dlls/ntdll/unix/system.c get_system_process_info (entry size rounded up to 8;
// NextEntryOffset 0 for the last; dwThreadCount, dwBasePriority, the pid and parent pid, each
// thread's ClientId and priorities; the name after the threads, NUL-terminated)
pub(crate) fn system_process_info(ctx: &mut Context, info: u32, size: u32) -> (u32, u32) {
    const STATUS_SUCCESS: u32 = 0;
    const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;
    const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
    crate::faked::faked!(
        kind: "differs",
        "ntdll",
        "NtQuerySystemInformation(SystemProcessInformation): only this process and its threads (no idle, System or other processes); times, VM/IO counters and handle count 0"
    );
    let me = super::extra::current_process_id();
    let threads = live_threads();
    let name: Vec<u16> = super::dll::module_path(0)
        .map(|p| p.rsplit(['\\', '/']).next().unwrap_or_default().to_string())
        .unwrap_or_default()
        .encode_utf16()
        .collect();
    let count = u32::try_from(threads.len()).unwrap_or(u32::MAX);
    let name_len = u32::try_from(name.len()).unwrap_or(0);
    let names_at = SPI_HEADER_SIZE.saturating_add(count.saturating_mul(STI_SIZE));
    let len = names_at
        .saturating_add(name_len.saturating_add(1).saturating_mul(2))
        .saturating_add(7)
        & !7;
    if size < len {
        return (STATUS_INFO_LENGTH_MISMATCH, len);
    }
    // The header's u32 words (SPI_HEADER_SIZE / 4), then each thread's (STI_SIZE / 4), then the
    // name and the padding to `len`.
    let mut hdr = [0u32; 46];
    for (word, v) in [
        (1, count), // dwThreadCount (NextEntryOffset 0: the only entry)
        // ProcessName: Length, MaximumLength (u16s), then Buffer
        (14, (name_len << 1) | (name_len.wrapping_add(1) << 17)),
        (15, info.wrapping_add(names_at)),
        (16, NORMAL_BASE_PRIORITY),              // dwBasePriority
        (17, me),                                // UniqueProcessId
        (18, super::child::parent_process_id()), // ParentProcessId
        (20, 1), // SessionId: Windows' interactive session (Vista on; 0 is the services')
    ] {
        if let Some(w) = hdr.get_mut(word) {
            *w = v;
        }
    }
    let mut out: Vec<u8> = hdr.iter().flat_map(|w| w.to_le_bytes()).collect();
    for &tid in &threads {
        // KernelTime, UserTime, CreateTime, dwTickCount, StartAddress (8 words), ClientId
        // (UniqueProcess, UniqueThread), dwCurrentPriority, dwBasePriority, then 4 more words.
        let words = std::iter::repeat_n(0u32, 8)
            .chain([me, tid, NORMAL_BASE_PRIORITY, NORMAL_BASE_PRIORITY])
            .chain(std::iter::repeat_n(0, 4));
        out.extend(words.flat_map(u32::to_le_bytes));
    }
    out.extend(name.iter().chain(&[0]).flat_map(|u| u.to_le_bytes()));
    out.resize(len as usize, 0);
    if info == 0 || !crate::guest::write_bytes(&mut ctx.memory, info, &out) {
        return (STATUS_ACCESS_VIOLATION, len);
    }
    (STATUS_SUCCESS, len)
}
