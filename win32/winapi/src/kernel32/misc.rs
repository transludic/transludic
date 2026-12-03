use runtime::Context;

use crate::{Ptr, kernel32::lock, stub};

const ERROR_FILE_NOT_FOUND: u32 = 2;

#[win32_derive::dllexport]
pub fn GetLastError(_ctx: &mut Context) -> u32 {
    LAST_ERROR.with(|e| e.get())
}

thread_local! {
    static LAST_ERROR: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub fn set_last_error(code: u32) {
    LAST_ERROR.with(|e| e.set(code));
}

/// The Windows error code for a host I/O error.
pub fn io_error_code(err: &std::io::Error) -> u32 {
    use std::io::ErrorKind::*;
    match err.kind() {
        NotFound => 2,            // ERROR_FILE_NOT_FOUND
        PermissionDenied => 5,    // ERROR_ACCESS_DENIED
        AlreadyExists => 183,     // ERROR_ALREADY_EXISTS
        DirectoryNotEmpty => 145, // ERROR_DIR_NOT_EMPTY
        _ => 31,                  // ERROR_GEN_FAILURE
    }
}

#[win32_derive::dllexport]
pub fn SetLastError(_ctx: &mut Context, dwErrCode: u32) {
    set_last_error(dwErrCode);
}

#[win32_derive::dllexport]
pub fn GetComputerNameA(ctx: &mut Context, lpBuffer: Ptr<u8>, nSize: Ptr<u32>) -> bool {
    let name = b"THESEUS";
    let size = nSize.read(&ctx.memory).unwrap_or(0);
    if (size as usize) < name.len() + 1 {
        return false;
    }
    ctx.memory[lpBuffer.addr..][..name.len()].copy_from_slice(name);
    ctx.memory.write::<u8>(lpBuffer.addr + name.len() as u32, 0);
    nSize.write(&mut ctx.memory, name.len() as u32);
    true
}

#[win32_derive::dllexport]
pub fn SetEnvironmentVariableA(_ctx: &mut Context, _lpName: Ptr<u8>, _lpValue: Ptr<u8>) -> bool {
    stub!(true)
}

#[win32_derive::dllexport]
pub fn ExitThread(_ctx: &mut Context, dwExitCode: u32) {
    // Wrong for a thread from CreateThread, which should end just that thread.
    // Loud because getting here from a worker kills the process.
    log::warn!("ExitThread({dwExitCode}): exiting the whole process");
    std::process::exit(dwExitCode as i32);
}

#[repr(C)]
#[derive(Debug, Default, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct STARTUPINFOA {
    cb: u32,
    lpReserved: u32,
    lpDesktop: u32,
    lpTitle: u32,
    dwX: u32,
    dwY: u32,
    dwXSize: u32,
    dwYSize: u32,
    dwXCountChars: u32,
    dwYCountChars: u32,
    dwFillAttribute: u32,
    dwFlags: u32,
    wShowWindow: u16,
    cbReserved2: u16,
    lpReserved2: u32,
    hStdInput: u32,
    hStdOutput: u32,
    hStdError: u32,
}

#[win32_derive::dllexport]
pub fn GetStartupInfoA(ctx: &mut Context, lpStartupInfo: Ptr<STARTUPINFOA>) {
    let size = ctx.memory.read::<u32>(lpStartupInfo.addr);
    if size > 0 && size < std::mem::size_of::<STARTUPINFOA>() as u32 {
        log::error!("GetStartupInfoA: undersized buffer");
        return;
    }

    let info = STARTUPINFOA {
        ..Default::default()
    };
    lpStartupInfo.write(&mut ctx.memory, info).unwrap();
}

#[win32_derive::dllexport]
pub fn GetVersion(_ctx: &mut Context) -> u32 {
    // Win95, version 4.0.
    (1 << 31) | 0x4
}

#[repr(C)]
#[derive(Debug, Default, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct OSVERSIONINFO {
    dwOSVersionInfoSize: u32,
    dwMajorVersion: u32,
    dwMinorVersion: u32,
    dwBuildNumber: u32,
    dwPlatformId: u32,
    //szCSDVersion: [u8; 128],
}

#[win32_derive::dllexport]
pub fn GetVersionExA(ctx: &mut Context, lpVersionInformation: Ptr<OSVERSIONINFO>) -> bool {
    let size = ctx.memory.read::<u32>(lpVersionInformation.addr);
    if size < std::mem::size_of::<OSVERSIONINFO>() as u32 {
        log::error!("GetVersionExA undersized buffer");
        return false;
    }

    let info = OSVERSIONINFO {
        dwMajorVersion: 6, // ? pulled from debugger
        dwPlatformId: 2,   /* VER_PLATFORM_WIN32_NT */
        ..Default::default()
    };
    lpVersionInformation.write(&mut ctx.memory, info).unwrap();

    true
}

#[win32_derive::dllexport]
pub fn UnhandledExceptionFilter(_ctx: &mut Context, _ExceptionInfo: Ptr<()>) -> i32 {
    // "The process is being debugged, so the exception should be passed (as second chance) to the application's debugger."
    0 // EXCEPTION_CONTINUE_SEARCH
}

/// Windows' allocation granularity: VirtualAlloc hands out whole 64 KiB units. Allocators rely
/// on it: Unreal's FMallocWindows finds a block's pool from its address >> 16, so two
/// allocations sharing a 64 KiB unit corrupt each other.
const GRANULARITY: u32 = 0x1_0000;

/// A free, GRANULARITY-aligned range of `size` bytes (rounded up to whole units), from 64 KiB
/// up as on Windows.
fn find_aligned(mappings: &runtime::Mappings, size: u32) -> u32 {
    let up = |a: u32| (a + GRANULARITY - 1) & !(GRANULARITY - 1);
    let mut start = GRANULARITY;
    for m in mappings.vec() {
        if m.addr >= start && m.addr - start >= size {
            break;
        }
        start = start.max(up(m.addr + m.size));
    }
    start
}

#[win32_derive::dllexport]
pub fn VirtualAlloc(
    ctx: &mut Context,
    lpAddress: Ptr<()>,
    dwSize: u32,
    _flAllocationType: u32, /* VIRTUAL_ALLOCATION_TYPE */
    _flProtect: u32,        /* PAGE_PROTECTION_FLAGS */
) -> u32 {
    if lpAddress.addr != 0 {
        // Committing (or re-protecting) part of an earlier reservation; all our
        // memory is always committed, so just say yes.
        return lpAddress.addr;
    }
    let size = (dwSize.max(1) + GRANULARITY - 1) & !(GRANULARITY - 1);
    let mut k = lock();
    let addr = find_aligned(&k.mappings, size);
    let end = addr as usize + dwSize as usize;
    if end > ctx.memory.bytes.len() {
        log::warn!("VirtualAlloc({dwSize:#x}): out of guest memory");
        return 0;
    }
    k.mappings.reserve(runtime::Mapping {
        desc: "VirtualAlloc".into(),
        addr,
        size,
        section: false,
    });
    drop(k);
    // Fresh pages are zero; released ranges get reused.
    ctx.memory.bytes[addr as usize..end].fill(0);
    addr
}

#[win32_derive::dllexport]
pub fn VirtualFree(
    _ctx: &mut Context,
    lpAddress: Ptr<()>,
    _dwSize: u32,
    dwFreeType: u32, /* VIRTUAL_FREE_TYPE */
) -> bool {
    const MEM_RELEASE: u32 = 0x8000;
    if dwFreeType & MEM_RELEASE == 0 {
        return true; // MEM_DECOMMIT: memory stays committed
    }
    // MEM_RELEASE frees a whole allocation, given its base address.
    let mut k = lock();
    let all = k.mappings.vec();
    let Some(i) = all
        .iter()
        .position(|m| m.addr == lpAddress.addr && m.desc == "VirtualAlloc")
    else {
        return false;
    };
    let mut all = all.clone();
    all.remove(i);
    k.mappings = runtime::Mappings::from(all);
    true
}

#[win32_derive::dllexport]
pub fn OutputDebugStringA(ctx: &mut Context, lpOutputString: Ptr<u8>) {
    log::debug!(
        "OutputDebugString: {}",
        ctx.memory.read_str(lpOutputString.addr).trim_end()
    );
}

#[win32_derive::dllexport]
pub fn OutputDebugStringW(ctx: &mut Context, lpOutputString: Ptr<u16>) {
    let text = ctx.memory.read_wstr(lpOutputString.addr).to_string_lossy();
    log::debug!("OutputDebugString: {}", text.trim_end());
}

#[win32_derive::dllexport]
pub fn lstrcpyW(ctx: &mut Context, lpString1: Ptr<u16>, lpString2: Ptr<u16>) -> u32 /* WSTR */ {
    let buf = &ctx.memory[lpString2.addr..];
    let len = buf.chunks_exact(2).position(|c| c == &[0, 0]).unwrap();
    let src = lpString2.addr as usize;
    let dst = lpString1.addr as usize;
    ctx.memory
        .bytes
        .copy_within(src..src + len + 2, dst as usize);
    lpString1.addr
}

#[win32_derive::dllexport]
pub fn lstrlenW(ctx: &mut Context, lpString: Ptr<u16>) -> i32 {
    let buf = &ctx.memory[lpString.addr..];
    buf.chunks_exact(2).position(|c| c == &[0, 0]).unwrap() as i32
}

#[win32_derive::dllexport]
pub fn GetPrivateProfileIntW(
    _ctx: &mut Context,
    _lpAppName: Ptr<u16>,
    _lpKeyName: Ptr<u16>,
    nDefault: i32,
    _lpFileName: Ptr<u16>,
) -> i32 {
    stub!(nDefault)
}

#[win32_derive::dllexport]
pub fn GetPrivateProfileStringW(
    _ctx: &mut Context,
    _lpAppName: Ptr<u16>,
    _lpKeyName: Ptr<u16>,
    _lpDefault: Ptr<u16>,
    _lpReturnedString: Ptr<u16>,
    _nSize: u32,
    _lpFileName: Ptr<u16>,
) -> u32 {
    stub!(ERROR_FILE_NOT_FOUND)
}
