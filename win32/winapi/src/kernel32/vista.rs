//! kernel32 functions of the newer (Vista/7-era) CRT and SDL2, and file mappings: what Warcraft
//! II Remastered's statically linked MSVC 14.38 CRT, SDL 2.30.1 and Storm call.

#![allow(non_snake_case, unused_variables)]

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Mutex;

use runtime::Context;

use super::wide::{file_attributes, find_data_w, put_wstr, wstr};
use crate::{
    HANDLE, Ptr,
    kernel32::{self, Object, find_entries, lock, set_last_error},
};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_SUPPORTED: u32 = 50;

// --- pointers, lists, CPU -------------------------------------------------------------------

/// No pointer obfuscation: Encode/DecodePointer are the identity (they only have to round-trip).
#[win32_derive::dllexport]
pub fn EncodePointer(_ctx: &mut Context, Ptr: u32) -> u32 {
    Ptr
}
#[win32_derive::dllexport]
pub fn DecodePointer(_ctx: &mut Context, Ptr: u32) -> u32 {
    Ptr
}

/// SLIST_HEADER (8 bytes: Next, Depth|Sequence). Threads take turns (gil.rs), so plain
/// accesses are atomic enough.
#[win32_derive::dllexport]
pub fn InitializeSListHead(ctx: &mut Context, ListHead: u32) {
    ctx.memory.write::<u64>(ListHead, 0);
}
#[win32_derive::dllexport]
pub fn InterlockedPushEntrySList(ctx: &mut Context, ListHead: u32, ListEntry: u32) -> u32 {
    let first = ctx.memory.read::<u32>(ListHead);
    ctx.memory.write::<u32>(ListEntry, first);
    ctx.memory.write::<u32>(ListHead, ListEntry);
    let depth = ctx.memory.read::<u16>(ListHead + 4);
    ctx.memory.write::<u16>(ListHead + 4, depth.wrapping_add(1));
    first
}

/// The features `ctx.cpuid_sse2()` reports (tc --sse): MMX, SSE, SSE2 and RDTSC; not SSE3 or
/// later (the CRT's and libvpx's SSSE3+ paths stay cold), no cmpxchg8b (tc lacks it), no
/// __fastfail (int 29h).
#[win32_derive::dllexport]
pub fn IsProcessorFeaturePresent(_ctx: &mut Context, ProcessorFeature: u32) -> bool {
    const PF_MMX_INSTRUCTIONS_AVAILABLE: u32 = 3;
    const PF_XMMI_INSTRUCTIONS_AVAILABLE: u32 = 6;
    const PF_RDTSC_INSTRUCTION_AVAILABLE: u32 = 8;
    const PF_XMMI64_INSTRUCTIONS_AVAILABLE: u32 = 10;
    matches!(
        ProcessorFeature,
        PF_MMX_INSTRUCTIONS_AVAILABLE
            | PF_XMMI_INSTRUCTIONS_AVAILABLE
            | PF_RDTSC_INSTRUCTION_AVAILABLE
            | PF_XMMI64_INSTRUCTIONS_AVAILABLE
    )
}

#[win32_derive::dllexport]
pub fn IsDebuggerPresent(_ctx: &mut Context) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn GetTickCount64(_ctx: &mut Context) -> u64 {
    host::host().time() as u64
}

/// STARTUPINFOW has the layout of STARTUPINFOA (68 bytes, pointers for strings): all zero.
#[win32_derive::dllexport]
pub fn GetStartupInfoW(ctx: &mut Context, lpStartupInfo: u32) {
    ctx.memory[lpStartupInfo..][..68].fill(0);
    ctx.memory.write::<u32>(lpStartupInfo, 68);
}

#[win32_derive::dllexport]
pub fn GetConsoleOutputCP(_ctx: &mut Context) -> u32 {
    437
}

#[win32_derive::dllexport]
pub fn AreFileApisANSI(_ctx: &mut Context) -> bool {
    true
}

/// ES_CONTINUOUS etc.: nothing sleeps here. Returns the previous state.
#[win32_derive::dllexport]
pub fn SetThreadExecutionState(_ctx: &mut Context, esFlags: u32) -> u32 {
    0x8000_0000 // ES_CONTINUOUS
}

#[win32_derive::dllexport]
pub fn GetProcessTimes(
    ctx: &mut Context,
    hProcess: u32,
    lpCreationTime: u32,
    lpExitTime: u32,
    lpKernelTime: u32,
    lpUserTime: u32,
) -> bool {
    let now = host::host().time() as u64 * 10_000;
    for (p, v) in [
        (lpCreationTime, 0),
        (lpExitTime, 0),
        (lpKernelTime, 0),
        (lpUserTime, now),
    ] {
        if p != 0 {
            ctx.memory.write::<u64>(p, v);
        }
    }
    true
}

#[win32_derive::dllexport]
pub fn GetProcessId(_ctx: &mut Context, Process: u32) -> u32 {
    1
}

#[win32_derive::dllexport]
pub fn GlobalMemoryStatusEx(ctx: &mut Context, lpBuffer: u32) -> bool {
    // MEMORYSTATUSEX: dwLength, dwMemoryLoad, then 7 u64s.
    let total = runtime::guest_size() as u64;
    let vals: [u64; 7] = [
        2 * total, // ullTotalPhys
        total,     // ullAvailPhys
        4 * total, // ullTotalPageFile
        3 * total, // ullAvailPageFile
        0x7ffe_0000,
        0x6000_0000,
        0,
    ];
    ctx.memory.write::<u32>(lpBuffer + 4, 10);
    for (i, v) in vals.iter().enumerate() {
        ctx.memory.write::<u64>(lpBuffer + 8 + 8 * i as u32, *v);
    }
    true
}

#[win32_derive::dllexport]
pub fn VirtualLock(_ctx: &mut Context, lpAddress: u32, dwSize: u32) -> bool {
    true
}
#[win32_derive::dllexport]
pub fn VirtualUnlock(_ctx: &mut Context, lpAddress: u32, dwSize: u32) -> bool {
    true
}

// --- memory and strings ---------------------------------------------------------------------

/// Local memory is global memory (fixed: handle = pointer).
#[win32_derive::dllexport]
pub fn LocalAlloc(ctx: &mut Context, uFlags: u32, uBytes: u32) -> u32 {
    let ptr = lock().process_heap.alloc(&mut ctx.memory, uBytes);
    if uFlags & 0x40 != 0 {
        // LMEM_ZEROINIT
        ctx.memory[ptr..][..uBytes as usize].fill(0);
    }
    ptr
}

#[win32_derive::dllexport]
pub fn lstrcpynA(ctx: &mut Context, lpString1: u32, lpString2: u32, iMaxLength: i32) -> u32 {
    if iMaxLength <= 0 {
        return lpString1;
    }
    let max = iMaxLength as u32 - 1;
    let mut i = 0;
    while i < max {
        let c = ctx.memory.read::<u8>(lpString2 + i);
        if c == 0 {
            break;
        }
        ctx.memory.write::<u8>(lpString1 + i, c);
        i += 1;
    }
    ctx.memory.write::<u8>(lpString1 + i, 0);
    lpString1
}

// --- locales (by name) ----------------------------------------------------------------------

#[win32_derive::dllexport]
pub fn LCMapStringEx(
    ctx: &mut Context,
    lpLocaleName: u32,
    dwMapFlags: u32,
    lpSrcStr: Ptr<u16>,
    cchSrc: i32,
    lpDestStr: Ptr<u16>,
    cchDest: i32,
    lpVersionInformation: u32,
    lpReserved: u32,
    sortHandle: u32,
) -> i32 {
    kernel32::LCMapStringW(ctx, 0x400, dwMapFlags, lpSrcStr, cchSrc, lpDestStr, cchDest)
}

#[win32_derive::dllexport]
pub fn GetLocaleInfoEx(
    ctx: &mut Context,
    lpLocaleName: u32,
    LCType: u32,
    lpLCData: u32,
    cchData: u32,
) -> u32 {
    kernel32::GetLocaleInfoW(ctx, 0x400, LCType, lpLCData, cchData)
}

/// One locale (en-US): the callback isn't called, so the CRT keeps its default.
#[win32_derive::dllexport]
pub fn EnumSystemLocalesW(_ctx: &mut Context, lpLocaleEnumProc: u32, dwFlags: u32) -> bool {
    true
}

// --- modules ---------------------------------------------------------------------------------

#[win32_derive::dllexport]
pub fn LoadLibraryExW(
    ctx: &mut Context,
    lpLibFileName: Ptr<u16>,
    hFile: u32,
    dwFlags: u32,
) -> kernel32::HMODULE {
    kernel32::LoadLibraryW(ctx, lpLibFileName)
}

/// GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS (4) names a module by an address in it: the exe's.
#[win32_derive::dllexport]
pub fn GetModuleHandleExW(
    ctx: &mut Context,
    dwFlags: u32,
    lpModuleName: Ptr<u16>,
    phModule: u32,
) -> bool {
    let h = if dwFlags & 4 != 0 {
        lock().image_base
    } else {
        kernel32::GetModuleHandleW(ctx, lpModuleName)
    };
    if phModule != 0 {
        ctx.memory.write::<u32>(phModule, h);
    }
    if h == 0 {
        set_last_error(126); // ERROR_MOD_NOT_FOUND
    }
    h != 0
}

// --- resources ------------------------------------------------------------------------------

/// Sizes of the resources found (HRSRC is the data's address).
static RESOURCE_SIZES: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);

pub fn find_resource_addr(
    ctx: &Context,
    hmodule: u32,
    name: exe::ResourceName,
    typ: exe::ResourceName,
) -> u32 {
    let Some(buf) = kernel32::lock().find_resource_in(ctx, hmodule, typ, name) else {
        set_last_error(1813); // ERROR_RESOURCE_TYPE_NOT_FOUND
        return 0;
    };
    let addr = unsafe { buf.as_ptr().byte_offset_from(ctx.memory.as_ptr()) as u32 };
    RESOURCE_SIZES
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(addr, buf.len() as u32);
    addr
}

/// FindResourceExA: FindResourceA's lookup (the language isn't matched: the first one found).
#[win32_derive::dllexport]
pub fn FindResourceExA(
    ctx: &mut Context,
    hModule: u32,
    lpType: u32,
    lpName: u32,
    _wLanguage: u16,
) -> u32 {
    FindResourceA(ctx, hModule, lpName, lpType)
}

#[win32_derive::dllexport]
pub fn FindResourceA(ctx: &mut Context, hModule: u32, lpName: u32, lpType: u32) -> u32 {
    let name_s;
    let name = if lpName >> 16 == 0 {
        exe::ResourceName::Id(lpName)
    } else {
        name_s = ctx
            .memory
            .read_str(lpName)
            .encode_utf16()
            .collect::<Vec<u16>>();
        exe::ResourceName::Name(memory_wstr(&name_s))
    };
    let typ_s;
    let typ = if lpType >> 16 == 0 {
        exe::ResourceName::Id(lpType)
    } else {
        typ_s = ctx
            .memory
            .read_str(lpType)
            .encode_utf16()
            .collect::<Vec<u16>>();
        exe::ResourceName::Name(memory_wstr(&typ_s))
    };
    find_resource_addr(ctx, hModule, name, typ)
}

pub(crate) fn memory_wstr(units: &[u16]) -> &widestring::U16Str {
    widestring::U16Str::from_slice(units)
}

#[win32_derive::dllexport]
pub fn SizeofResource(_ctx: &mut Context, hModule: u32, hResInfo: u32) -> u32 {
    RESOURCE_SIZES
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&hResInfo).copied())
        .unwrap_or(0)
}

#[win32_derive::dllexport]
pub fn FreeResource(_ctx: &mut Context, hResData: u32) -> bool {
    false // "the function succeeded" (obsolete)
}

// --- files ----------------------------------------------------------------------------------

#[win32_derive::dllexport]
pub fn GetFileSizeEx(ctx: &mut Context, hFile: HANDLE, lpFileSize: u32) -> bool {
    let mut k = lock();
    let Some(Object::File(file)) = k.objects.get_mut(hFile) else {
        drop(k);
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let pos = file.stream_position().unwrap_or(0);
    let len = file.seek(SeekFrom::End(0)).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(pos));
    drop(k);
    ctx.memory.write::<u64>(lpFileSize, len);
    true
}

/// liDistanceToMove is a LARGE_INTEGER passed by value: two stack slots.
#[win32_derive::dllexport]
pub fn SetFilePointerEx(
    ctx: &mut Context,
    hFile: HANDLE,
    liDistanceLow: u32,
    liDistanceHigh: u32,
    lpNewFilePointer: u32,
    dwMoveMethod: u32,
) -> bool {
    let distance = ((liDistanceHigh as u64) << 32 | liDistanceLow as u64) as i64;
    let from = match dwMoveMethod {
        0 => SeekFrom::Start(distance as u64),
        1 => SeekFrom::Current(distance),
        2 => SeekFrom::End(distance),
        _ => {
            set_last_error(87);
            return false;
        }
    };
    let mut k = lock();
    let Some(Object::File(file)) = k.objects.get_mut(hFile) else {
        drop(k);
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let r = file.seek(from);
    drop(k);
    match r {
        Ok(pos) => {
            if lpNewFilePointer != 0 {
                ctx.memory.write::<u64>(lpNewFilePointer, pos);
            }
            true
        }
        Err(err) => {
            log::warn!("SetFilePointerEx({hFile:?}): {err}");
            set_last_error(131); // ERROR_NEGATIVE_SEEK
            false
        }
    }
}

/// WIN32_FILE_ATTRIBUTE_DATA is the first 36 bytes of WIN32_FIND_DATAW.
#[win32_derive::dllexport]
pub fn GetFileAttributesExW(
    ctx: &mut Context,
    lpFileName: Ptr<u16>,
    fInfoLevelId: u32,
    lpFileInformation: u32,
) -> bool {
    let name = wstr(ctx, lpFileName);
    if file_attributes(&name) == 0xffff_ffff {
        return false;
    }
    let entries = find_entries(&name);
    let Some(e) = entries.first() else {
        // A directory or root that a find doesn't list: attributes only.
        ctx.memory[lpFileInformation..][..36].fill(0);
        ctx.memory
            .write::<u32>(lpFileInformation, file_attributes(&name));
        return true;
    };
    let data = find_data_w(e);
    let bytes = zerocopy::IntoBytes::as_bytes(&data);
    ctx.memory[lpFileInformation..][..36].copy_from_slice(&bytes[..36]);
    true
}

#[win32_derive::dllexport]
pub fn FindFirstFileExW(
    ctx: &mut Context,
    lpFileName: Ptr<u16>,
    fInfoLevelId: u32,
    lpFindFileData: u32,
    fSearchOp: u32,
    lpSearchFilter: u32,
    dwAdditionalFlags: u32,
) -> HANDLE {
    kernel32::FindFirstFileW(ctx, lpFileName, Ptr::new(lpFindFileData))
}

#[win32_derive::dllexport]
pub fn GetFileInformationByHandleEx(
    _ctx: &mut Context,
    hFile: u32,
    FileInformationClass: u32,
    lpFileInformation: u32,
    dwBufferSize: u32,
) -> bool {
    log::warn!(
        "GetFileInformationByHandleEx({hFile:#x}, class {FileInformationClass}): not supported"
    );
    set_last_error(ERROR_NOT_SUPPORTED);
    false
}

const TEMP_DIR: &str = "C:\\TEMP\\";

#[win32_derive::dllexport]
pub fn GetTempPathA(ctx: &mut Context, nBufferLength: u32, lpBuffer: u32) -> u32 {
    let s = TEMP_DIR.as_bytes();
    if (nBufferLength as usize) < s.len() + 1 {
        return s.len() as u32 + 1;
    }
    ctx.memory[lpBuffer..][..s.len()].copy_from_slice(s);
    ctx.memory.write::<u8>(lpBuffer + s.len() as u32, 0);
    s.len() as u32
}

#[win32_derive::dllexport]
pub fn GetTempPathW(ctx: &mut Context, nBufferLength: u32, lpBuffer: Ptr<u16>) -> u32 {
    put_wstr(ctx, lpBuffer, nBufferLength, TEMP_DIR)
}

/// The name only (prefix + hex number + .tmp); the file isn't created.
#[win32_derive::dllexport]
pub fn GetTempFileNameA(
    ctx: &mut Context,
    lpPathName: u32,
    lpPrefixString: u32,
    uUnique: u32,
    lpTempFileName: u32,
) -> u32 {
    let dir = ctx.memory.read_str(lpPathName).to_string();
    let prefix: String = ctx
        .memory
        .read_str(lpPrefixString)
        .chars()
        .take(3)
        .collect();
    let n = if uUnique != 0 {
        uUnique & 0xffff
    } else {
        (host::host().time() as u32 & 0xffff).max(1)
    };
    let sep = if dir.ends_with('\\') { "" } else { "\\" };
    let name = format!("{dir}{sep}{prefix}{n:X}.tmp");
    let b = name.as_bytes();
    ctx.memory[lpTempFileName..][..b.len()].copy_from_slice(b);
    ctx.memory.write::<u8>(lpTempFileName + b.len() as u32, 0);
    n
}

// --- file mappings --------------------------------------------------------------------------

/// A file mapping: views are copies of the file, read when mapped (writes to a view aren't
/// written back). A mapping backed by the paging file (CreateFileMapping of
/// INVALID_HANDLE_VALUE: shared memory) is guest memory allocated once, `memory`, which every
/// view shows: there is one process, so all its views are the same bytes.
pub struct FileMapping {
    file: HANDLE,
    size: u64,
    memory: Option<u32>,
}

/// The views mapped, by address: their mapping names (for Mappings::remove).
static VIEWS: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());

#[win32_derive::dllexport]
pub fn CreateFileMappingA(
    ctx: &mut Context,
    hFile: HANDLE,
    lpFileMappingAttributes: u32,
    flProtect: u32,
    dwMaximumSizeHigh: u32,
    dwMaximumSizeLow: u32,
    lpName: u32,
) -> HANDLE {
    if hFile.to_raw() == u32::MAX {
        // Backed by the paging file: zeroed memory of the maximum size.
        let size = dwMaximumSizeLow;
        if dwMaximumSizeHigh != 0 || size == 0 {
            set_last_error(87); // ERROR_INVALID_PARAMETER
            return HANDLE::null();
        }
        let addr = super::state::mappings().alloc("shared memory".into(), size);
        ctx.memory[addr..][..size as usize].fill(0);
        if lpName != 0 {
            log::debug!(
                "CreateFileMappingA: shared memory {:?} ({size:#x} bytes) at {addr:#x}",
                ctx.memory.read_str(lpName)
            );
        }
        set_last_error(0); // not ERROR_ALREADY_EXISTS: no other process made it
        return lock().objects.add(Object::FileMapping(FileMapping {
            file: HANDLE::null(),
            size: size as u64,
            memory: Some(addr),
        }));
    }
    let mut k = lock();
    let Some(Object::File(file)) = k.objects.get_mut(hFile) else {
        log::warn!("CreateFileMappingA({hFile:?}): only file-backed mappings are supported");
        drop(k);
        set_last_error(ERROR_INVALID_HANDLE);
        return HANDLE::null();
    };
    let max = (dwMaximumSizeHigh as u64) << 32 | dwMaximumSizeLow as u64;
    let size = if max != 0 {
        max
    } else {
        let pos = file.stream_position().unwrap_or(0);
        let len = file.seek(SeekFrom::End(0)).unwrap_or(0);
        let _ = file.seek(SeekFrom::Start(pos));
        len
    };
    if flProtect & 0x0e != 0 {
        log::warn!(
            "CreateFileMappingA: protect {flProtect:#x}: writes to views aren't written back"
        );
    }
    k.objects.add(Object::FileMapping(FileMapping {
        file: hFile,
        size,
        memory: None,
    }))
}

#[win32_derive::dllexport]
pub fn MapViewOfFile(
    ctx: &mut Context,
    hFileMappingObject: HANDLE,
    dwDesiredAccess: u32,
    dwFileOffsetHigh: u32,
    dwFileOffsetLow: u32,
    dwNumberOfBytesToMap: u32,
) -> u32 {
    let offset = (dwFileOffsetHigh as u64) << 32 | dwFileOffsetLow as u64;
    let mut k = lock();
    let Some(Object::FileMapping(m)) = k.objects.get(hFileMappingObject) else {
        log::warn!("MapViewOfFile({hFileMappingObject:?}): not a file mapping");
        drop(k);
        set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    if let Some(addr) = m.memory {
        // Shared memory: the view is the mapping's own memory.
        if offset >= m.size {
            drop(k);
            set_last_error(5); // ERROR_ACCESS_DENIED
            return 0;
        }
        return addr + offset as u32;
    }
    let (file_h, size) = (m.file, m.size);
    let len = if dwNumberOfBytesToMap != 0 {
        dwNumberOfBytesToMap as u64
    } else {
        size.saturating_sub(offset)
    };
    let len = len as u32;
    let desc = format!("view {hFileMappingObject:?}+{offset:#x}");
    let addr = super::state::mappings().alloc(desc.clone(), len.max(1));
    let Some(Object::File(file)) = k.objects.get_mut(file_h) else {
        drop(k);
        set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    let pos = file.stream_position().unwrap_or(0);
    let buf = &mut ctx.memory[addr..][..len as usize];
    buf.fill(0);
    let _ = file.seek(SeekFrom::Start(offset));
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => total += n,
        }
    }
    let _ = file.seek(SeekFrom::Start(pos));
    drop(k);
    VIEWS.lock().unwrap().push((addr, desc));
    addr
}

#[win32_derive::dllexport]
pub fn UnmapViewOfFile(_ctx: &mut Context, lpBaseAddress: u32) -> bool {
    let mut views = VIEWS.lock().unwrap();
    let Some(i) = views.iter().position(|(a, _)| *a == lpBaseAddress) else {
        // A view of shared memory (not in VIEWS): the memory stays with its mapping.
        return true;
    };
    let (addr, desc) = views.remove(i);
    drop(views);
    super::state::mappings().remove(addr, &desc);
    true
}

/// The CRT's _endthreadex in a DLL-loaded thread: the library isn't unloaded.
#[win32_derive::dllexport]
pub fn FreeLibraryAndExitThread(ctx: &mut Context, hLibModule: u32, dwExitCode: u32) {
    kernel32::exit_thread(ctx, dwExitCode)
}
