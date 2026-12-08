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

/// SLIST_HEADER (8 bytes: Next, Depth (u16), Sequence (u16)), all zero.
/// Wine: dlls/ntdll/sync.c RtlInitializeSListHead
#[win32_derive::dllexport]
pub fn InitializeSListHead(ctx: &mut Context, ListHead: u32) {
    ctx.memory.write::<u64>(ListHead, 0);
}

/// Pushes `ListEntry` and returns the previous first entry. A 64-bit compare-and-swap of the
/// whole header, as Windows does it, so it stays atomic against guest code doing its own
/// cmpxchg8b on the header and against threads running in parallel; the depth and the sequence
/// count up. Wine: dlls/ntdll/sync.c RtlInterlockedPushEntrySList (32-bit header).
#[win32_derive::dllexport]
pub fn InterlockedPushEntrySList(ctx: &mut Context, ListHead: u32, ListEntry: u32) -> u32 {
    let mut old = ctx.memory.atomic_load::<u64>(ListHead);
    loop {
        let (first, depth, sequence) = (old as u32, (old >> 32) as u16, (old >> 48) as u16);
        ctx.memory.write::<u32>(ListEntry, first);
        let new = ListEntry as u64
            | (depth.wrapping_add(1) as u64) << 32
            | (sequence.wrapping_add(1) as u64) << 48;
        match ctx.memory.atomic_cas::<u64>(ListHead, old, new) {
            Ok(_) => return first,
            Err(now) => old = now,
        }
    }
}

/// IsProcessorFeaturePresent: what the program's own `cpuid` says, as Wine derives the
/// features from CPUID: the runtime's cpuid (a Pentium II: FPU, TSC, MMX), or with the x64
/// feature, which programs translated with tc --sse are built with, cpuid_sse2 (adds CX8, CMOV,
/// FXSR, SSE, SSE2), as the interpreter's cpuid does. Two divergences from Wine, which reports
/// both on every x86: PF_COMPARE_EXCHANGE_DOUBLE only when cpuid has CX8 (tc translates
/// cmpxchg8b only with --sse), and no PF_FASTFAIL_AVAILABLE (int 29h isn't handled).
// Wine: dlls/kernelbase/process.c IsProcessorFeaturePresent, dlls/ntdll/unix/system.c
// get_cpuinfo (the features from CPUID leaf 1)
#[win32_derive::dllexport]
pub fn IsProcessorFeaturePresent(ctx: &mut Context, ProcessorFeature: u32) -> bool {
    let (ecx, edx) = cpuid_leaf1(ctx);
    let bit = |r: u32, n: u32| r & (1 << n) != 0;
    match ProcessorFeature {
        0 => false,                        // PF_FLOATING_POINT_PRECISION_ERRATA
        1 => !bit(edx, 0),                 // PF_FLOATING_POINT_EMULATED
        2 => bit(edx, 8),                  // PF_COMPARE_EXCHANGE_DOUBLE
        3 => bit(edx, 23),                 // PF_MMX_INSTRUCTIONS_AVAILABLE
        6 => bit(edx, 24) && bit(edx, 25), // PF_XMMI_INSTRUCTIONS_AVAILABLE (FXSR and SSE)
        8 => bit(edx, 4),                  // PF_RDTSC_INSTRUCTION_AVAILABLE
        9 => bit(edx, 6),                  // PF_PAE_ENABLED
        10 => bit(edx, 26),                // PF_XMMI64_INSTRUCTIONS_AVAILABLE
        13 => bit(ecx, 0),                 // PF_SSE3_INSTRUCTIONS_AVAILABLE
        14 => bit(ecx, 13),                // PF_COMPARE_EXCHANGE128
        17 => bit(ecx, 27),                // PF_XSAVE_ENABLED
        36 => bit(ecx, 9),                 // PF_SSSE3_INSTRUCTIONS_AVAILABLE
        37 => bit(ecx, 19),                // PF_SSE4_1_INSTRUCTIONS_AVAILABLE
        38 => bit(ecx, 20),                // PF_SSE4_2_INSTRUCTIONS_AVAILABLE
        39 => bit(ecx, 28),                // PF_AVX_INSTRUCTIONS_AVAILABLE
        _ => false,
    }
}

/// CPUID leaf 1's ecx and edx, from the cpuid the program executes (runtime ops/misc.rs).
fn cpuid_leaf1(ctx: &mut Context) -> (u32, u32) {
    let saved = (
        ctx.cpu.regs.eax,
        ctx.cpu.regs.ebx,
        ctx.cpu.regs.ecx,
        ctx.cpu.regs.edx,
    );
    ctx.cpu.regs.eax = 1;
    #[cfg(feature = "x64")]
    ctx.cpuid_sse2();
    #[cfg(not(feature = "x64"))]
    ctx.cpuid();
    let r = (ctx.cpu.regs.ecx, ctx.cpu.regs.edx);
    (
        ctx.cpu.regs.eax,
        ctx.cpu.regs.ebx,
        ctx.cpu.regs.ecx,
        ctx.cpu.regs.edx,
    ) = saved;
    r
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
    /// Open handles to it (a named one is shared: CreateFileMapping of its name again).
    pub(super) refs: u32,
}

impl FileMapping {
    /// Its shared memory (paging-file backed), if any: CloseHandle's last handle lets go of it.
    pub(super) fn shared_memory(&self) -> Option<u32> {
        self.memory
    }
}

/// The views mapped, by address: their mapping names (for Mappings::remove).
static VIEWS: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());

/// Paging-file backed mappings' memory: (address, size, holds). A mapping object holds its
/// memory until its last handle is closed, and each view of it until unmapped; the memory is
/// unmapped when nothing holds it (closing the handle right after MapViewOfFile is the usual
/// way to use one).
static SHARED: Mutex<Vec<(u32, u32, u32)>> = Mutex::new(Vec::new());

const SHARED_DESC: &str = "shared memory";

fn shared() -> std::sync::MutexGuard<'static, Vec<(u32, u32, u32)>> {
    SHARED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether shared memory `e` (address, size, holds) holds `addr`.
fn holds(e: &(u32, u32, u32), addr: u32) -> bool {
    addr >= e.0 && addr.wrapping_sub(e.0) < e.1
}

/// Take a hold on the shared memory holding `addr`.
fn shared_hold(addr: u32) {
    if let Some(e) = shared().iter_mut().find(|e| holds(e, addr)) {
        e.2 = e.2.saturating_add(1);
    }
}

/// Let go of a hold on the shared memory holding `addr` (its object's last handle, or a view);
/// false if no shared memory holds it.
pub(super) fn shared_release(addr: u32) -> bool {
    let freed = {
        let mut shared = shared();
        let Some(i) = shared.iter().position(|e| holds(e, addr)) else {
            return false;
        };
        let left = shared.get_mut(i).map_or(0, |e| {
            e.2 = e.2.saturating_sub(1);
            e.2
        });
        if left != 0 {
            None
        } else {
            let base = shared.get(i).map(|e| e.0);
            shared.retain(|e| !holds(e, addr));
            base
        }
    };
    if let Some(base) = freed {
        super::state::mappings().remove(base, SHARED_DESC);
    }
    true
}

/// Room for a mapping of `size` bytes in guest memory (Mappings::alloc panics without it).
fn room_for(size: u64) -> bool {
    size <= 0xffff_f000 && super::state::mappings().has_room(runtime::round_to_page(size as u32))
}

const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_ALREADY_EXISTS: u32 = 183;

// Wine: dlls/kernel32/sync.c CreateFileMappingA (kernelbase CreateFileMappingW: a name that
// exists is the same section, ERROR_ALREADY_EXISTS; a paging-file mapping of size 0 is
// ERROR_INVALID_PARAMETER)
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
    let name = (lpName != 0).then(|| ctx.memory.read_str(lpName).to_string());
    create_file_mapping(
        ctx,
        hFile,
        flProtect,
        dwMaximumSizeHigh,
        dwMaximumSizeLow,
        name,
    )
}

// Wine: dlls/kernelbase/sync.c CreateFileMappingW (CreateFileMappingA's, with a UTF-16 name).
#[win32_derive::dllexport]
pub fn CreateFileMappingW(
    ctx: &mut Context,
    hFile: HANDLE,
    lpFileMappingAttributes: u32,
    flProtect: u32,
    dwMaximumSizeHigh: u32,
    dwMaximumSizeLow: u32,
    lpName: u32,
) -> HANDLE {
    let name = (lpName != 0).then(|| ctx.memory.read_wstr(lpName).to_string_lossy());
    create_file_mapping(
        ctx,
        hFile,
        flProtect,
        dwMaximumSizeHigh,
        dwMaximumSizeLow,
        name,
    )
}

fn create_file_mapping(
    ctx: &mut Context,
    hFile: HANDLE,
    flProtect: u32,
    dwMaximumSizeHigh: u32,
    dwMaximumSizeLow: u32,
    name: Option<String>,
) -> HANDLE {
    if hFile.to_raw() == u32::MAX {
        // Backed by the paging file: zeroed memory of the maximum size.
        let size = dwMaximumSizeLow;
        if dwMaximumSizeHigh != 0 || size == 0 {
            set_last_error(87); // ERROR_INVALID_PARAMETER
            return HANDLE::null();
        }
        // A name made before (by this process: there is no other) is the same mapping, another
        // handle to it, with ERROR_ALREADY_EXISTS (its size stays).
        if let Some(name) = &name {
            let mut k = lock();
            if let Some(&h) = k.names.get(name) {
                if let Some(Object::FileMapping(m)) = k.objects.get_mut(h) {
                    m.refs = m.refs.saturating_add(1);
                    drop(k);
                    set_last_error(ERROR_ALREADY_EXISTS);
                    return h;
                }
            }
        }
        if !room_for(size as u64) {
            log::warn!("CreateFileMappingA: no room for {size:#x} bytes of shared memory");
            set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            return HANDLE::null();
        }
        let addr = super::state::mappings().alloc(SHARED_DESC.into(), size);
        if let Some(bytes) = crate::guest::bytes_mut(&mut ctx.memory, addr, size as usize) {
            bytes.fill(0);
        }
        shared().push((addr, runtime::round_to_page(size), 1));
        log::debug!("CreateFileMappingA: shared memory {name:?} ({size:#x} bytes) at {addr:#x}");
        let mut k = lock();
        let h = k.objects.add(Object::FileMapping(FileMapping {
            file: HANDLE::null(),
            size: size as u64,
            memory: Some(addr),
            refs: 1,
        }));
        if let Some(name) = name {
            k.names.insert(name, h);
        }
        drop(k);
        set_last_error(0);
        return h;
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
        refs: 1,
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
        drop(k);
        shared_hold(addr);
        return addr + offset as u32;
    }
    let (file_h, size) = (m.file, m.size);
    let len = if dwNumberOfBytesToMap != 0 {
        dwNumberOfBytesToMap as u64
    } else {
        size.saturating_sub(offset)
    };
    if !room_for(len) {
        drop(k);
        log::warn!("MapViewOfFile({hFileMappingObject:?}): no room for {len:#x} bytes");
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return 0;
    }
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
        // A view of shared memory (not in VIEWS): its hold on the memory goes.
        drop(views);
        return shared_release(lpBaseAddress);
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

#[cfg(test)]
mod tests {
    /// InterlockedPushEntrySList links the entry in front and counts depth and sequence up, as
    /// Wine's RtlInterlockedPushEntrySList (kernel32 tests/sync.c test_slist pushes then reads
    /// the depth).
    #[test]
    fn slist_push() {
        crate::test_util::in_own_process(concat!(module_path!(), "::slist_push"), || {
            let mut ctx = crate::test_util::context();
            let (head, a, b) = (0x2000, 0x2010, 0x2020);
            super::InitializeSListHead(&mut ctx, head);
            assert_eq!(super::InterlockedPushEntrySList(&mut ctx, head, a), 0);
            assert_eq!(super::InterlockedPushEntrySList(&mut ctx, head, b), a);
            assert_eq!(ctx.memory.read::<u32>(head), b);
            assert_eq!(ctx.memory.read::<u32>(b), a);
            assert_eq!(ctx.memory.read::<u32>(a), 0);
            assert_eq!(ctx.memory.read::<u16>(head + 4), 2, "depth");
            assert_eq!(ctx.memory.read::<u16>(head + 6), 2, "sequence");
        });
    }

    use super::*;
    use crate::test_util::{context, in_own_process};

    /// CreateFileMapping of the paging file: a name made again is the same memory (another
    /// handle, ERROR_ALREADY_EXISTS); the memory stays while a handle or a view holds it and is
    /// unmapped after the last; a size that doesn't fit in guest memory fails with
    /// ERROR_NOT_ENOUGH_MEMORY instead of panicking.
    #[test]
    fn shared_memory_named_and_freed() {
        in_own_process(
            concat!(module_path!(), "::shared_memory_named_and_freed"),
            || {
                let mut ctx = context();
                // Room above the first 64 KB, where mappings go (runtime LOWEST_AUTO).
                ctx.memory = runtime::Memory::leak_new(0x4_0000);
                ctx.memory.null_page = false;
                crate::kernel32::init_state(0, 0..0);
                {
                    let mut m = super::super::state::mappings();
                    m.set_limit(ctx.memory.bytes.len());
                    m.alloc("null page, test data".into(), 0x4000); // (a mapping isn't at 0)
                }
                let paging = HANDLE::from_raw(u32::MAX);
                let name = 0x2000;
                ctx.memory[name..][..4].copy_from_slice(b"map\0");
                let create = |ctx: &mut Context, size: u32| {
                    CreateFileMappingA(ctx, paging, 0, 4, 0, size, name)
                };

                let h1 = create(&mut ctx, 0x1000);
                assert!(!h1.is_null());
                assert_eq!(crate::kernel32::last_error(), 0);
                let h2 = create(&mut ctx, 0x1000);
                assert_eq!(h2, h1);
                assert_eq!(crate::kernel32::last_error(), ERROR_ALREADY_EXISTS);

                let view = MapViewOfFile(&mut ctx, h1, 6, 0, 0, 0);
                assert_ne!(view, 0);
                ctx.memory.write::<u8>(view, 0x77);
                let view2 = MapViewOfFile(&mut ctx, h2, 6, 0, 0, 0);
                assert_eq!(ctx.memory.read::<u8>(view2), 0x77);
                assert!(UnmapViewOfFile(&mut ctx, view2));

                assert!(crate::kernel32::CloseHandle(&mut ctx, h1));
                assert!(crate::kernel32::CloseHandle(&mut ctx, h2));
                let mapped = |addr| super::super::state::mappings().find(addr).is_some();
                assert!(mapped(view), "a view still holds the memory");
                assert!(UnmapViewOfFile(&mut ctx, view));
                assert!(!mapped(view), "nothing holds the memory");

                // The name went with the mapping: a new one.
                let h3 = create(&mut ctx, 0x1000);
                assert!(!h3.is_null());
                assert_eq!(crate::kernel32::last_error(), 0);
                assert!(crate::kernel32::CloseHandle(&mut ctx, h3));

                ctx.memory[name..][..4].copy_from_slice(b"big\0");
                assert!(create(&mut ctx, 0x7fff_0000).is_null());
                assert_eq!(crate::kernel32::last_error(), ERROR_NOT_ENOUGH_MEMORY);
            },
        );
    }
}

#[cfg(test)]
mod feature_tests {
    use super::*;

    /// The features follow the program's cpuid (Wine derives them from CPUID too):
    /// MMX and RDTSC always, SSE and SSE2 exactly when cpuid reports them, nothing past SSE2.
    #[test]
    fn processor_features_match_cpuid() {
        let mut ctx = crate::test_util::context();
        ctx.cpu.regs.eax = 0x1234;
        let (_, edx) = cpuid_leaf1(&mut ctx);
        assert_eq!(ctx.cpu.regs.eax, 0x1234, "registers restored");
        assert!(IsProcessorFeaturePresent(&mut ctx, 3)); // MMX
        assert!(IsProcessorFeaturePresent(&mut ctx, 8)); // RDTSC
        assert!(!IsProcessorFeaturePresent(&mut ctx, 1)); // an FPU
        let sse = edx & (1 << 25) != 0;
        assert_eq!(IsProcessorFeaturePresent(&mut ctx, 6), sse);
        assert_eq!(
            IsProcessorFeaturePresent(&mut ctx, 10),
            edx & (1 << 26) != 0
        );
        assert_eq!(sse, cfg!(feature = "x64"));
        assert!(!IsProcessorFeaturePresent(&mut ctx, 13)); // SSE3
        assert!(!IsProcessorFeaturePresent(&mut ctx, 23)); // PF_FASTFAIL_AVAILABLE
    }
}
