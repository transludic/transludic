//! kernel32 functions that MinGW-built 64-bit programs' startup code and SDL call: memory
//! queries (the runtime pseudo-relocator), version checks, the system time, and the x64
//! unwinding entry points (registered function tables and unwinding go unused while nothing
//! raises).

#![allow(unused_variables)]

use runtime::Context;

const PAGE_EXECUTE_READWRITE: u32 = 0x40;

/// VirtualQuery: every address is in a committed read/write/execute page of its own.
/// MEMORY_BASIC_INFORMATION is 28 bytes in 32-bit code and 48 in 64-bit code.
#[win32_derive::dllexport]
pub fn VirtualQuery(ctx: &mut Context, lpAddress: u32, lpBuffer: u32, dwLength: u32) -> u32 {
    let base = lpAddress & !0xfff;
    let (size, fields): (u32, &[(u32, u32)]) = if ctx.cpu.long_mode {
        // BaseAddress, AllocationBase (u64), AllocationProtect, RegionSize (u64), State,
        // Protect, Type.
        (
            48,
            &[
                (0, base),
                (8, base),
                (16, PAGE_EXECUTE_READWRITE),
                (24, 0x1000),
                (32, 0x1000),
                (36, PAGE_EXECUTE_READWRITE),
                (40, 0x2_0000),
            ],
        )
    } else {
        (
            28,
            &[
                (0, base),
                (4, base),
                (8, PAGE_EXECUTE_READWRITE),
                (12, 0x1000),
                (16, 0x1000),
                (20, PAGE_EXECUTE_READWRITE),
                (24, 0x2_0000),
            ],
        )
    };
    if dwLength < size {
        return 0;
    }
    ctx.memory[lpBuffer..][..size as usize].fill(0);
    for &(off, v) in fields {
        ctx.memory.write::<u32>(lpBuffer + off, v);
    }
    size
}

#[win32_derive::dllexport]
pub fn VirtualProtect(
    ctx: &mut Context,
    lpAddress: u32,
    dwSize: u32,
    flNewProtect: u32,
    lpflOldProtect: u32,
) -> bool {
    if lpflOldProtect != 0 {
        ctx.memory
            .write::<u32>(lpflOldProtect, PAGE_EXECUTE_READWRITE);
    }
    true
}

#[win32_derive::dllexport]
pub fn GetSystemTimeAsFileTime(ctx: &mut Context, lpSystemTimeAsFileTime: u32) {
    // 100 ns intervals since 1601-01-01 (wall_clock: ms since 1970).
    let (ms, _) = host::wall_clock();
    let t = ((ms / 1000.0 + 11_644_473_600.0) * 1e7) as u64;
    ctx.memory.write::<u64>(lpSystemTimeAsFileTime, t);
}

#[win32_derive::dllexport]
pub fn SleepEx(ctx: &mut Context, dwMilliseconds: u32, bAlertable: bool) -> u32 {
    super::Sleep(ctx, dwMilliseconds);
    0
}

#[win32_derive::dllexport]
pub fn LocalFree(ctx: &mut Context, hMem: u32) -> u32 {
    if hMem != 0 {
        super::lock().process_heap.free(&mut ctx.memory, hMem);
    }
    0
}

#[win32_derive::dllexport]
pub fn ExpandEnvironmentStringsA(ctx: &mut Context, lpSrc: u32, lpDst: u32, nSize: u32) -> u32 {
    // No %VARIABLE% references are expanded.
    let s = ctx.memory.read_str(lpSrc);
    let n = s.len() as u32 + 1;
    if lpDst != 0 && nSize >= n {
        ctx.memory[lpDst..][..s.len()].copy_from_slice(s.as_bytes());
        ctx.memory.write::<u8>(lpDst + s.len() as u32, 0);
    }
    n
}

#[win32_derive::dllexport]
pub fn GetSystemDirectoryA(ctx: &mut Context, lpBuffer: u32, uSize: u32) -> u32 {
    let dir = b"C:\\Windows\\System32";
    if uSize as usize <= dir.len() {
        return dir.len() as u32 + 1;
    }
    ctx.memory[lpBuffer..][..dir.len()].copy_from_slice(dir);
    ctx.memory.write::<u8>(lpBuffer + dir.len() as u32, 0);
    dir.len() as u32
}

/// No named shared memory (SDL looks for another instance's, for example).
#[win32_derive::dllexport]
pub fn OpenFileMappingW(
    ctx: &mut Context,
    dwDesiredAccess: u32,
    bInheritHandle: bool,
    lpName: u32,
) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn MapViewOfFile(
    ctx: &mut Context,
    hFileMappingObject: u32,
    dwDesiredAccess: u32,
    dwFileOffsetHigh: u32,
    dwFileOffsetLow: u32,
    dwNumberOfBytesToMap: u32,
) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn UnmapViewOfFile(_ctx: &mut Context, lpBaseAddress: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn VerSetConditionMask(
    _ctx: &mut Context,
    ConditionMask: u32,
    TypeMask: u32,
    Condition: u32,
) -> u32 {
    0
}

/// Every version check passes: the programs ask "at least Windows N".
#[win32_derive::dllexport]
pub fn VerifyVersionInfoA(
    _ctx: &mut Context,
    lpVersionInformation: u32,
    dwTypeMask: u32,
    dwlConditionMask: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn RtlAddFunctionTable(
    _ctx: &mut Context,
    FunctionTable: u32,
    EntryCount: u32,
    BaseAddress: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn RtlCaptureContext(_ctx: &mut Context, ContextRecord: u32) {
    log::warn!("RtlCaptureContext: not captured");
}

#[win32_derive::dllexport]
pub fn RtlLookupFunctionEntry(
    _ctx: &mut Context,
    ControlPc: u32,
    ImageBase: u32,
    HistoryTable: u32,
) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn RtlVirtualUnwind(
    _ctx: &mut Context,
    HandlerType: u32,
    ImageBase: u32,
    ControlPc: u32,
    FunctionEntry: u32,
    ContextRecord: u32,
    HandlerData: u32,
    EstablisherFrame: u32,
    ContextPointers: u32,
) -> u32 {
    0
}
