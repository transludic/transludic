// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// map_and_load_at, pe_bytes, image_load_unload follow Wine (found by the provenance review, issue
// 628 follow-up); the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/imagehlp/access.c:
//   Copyright 1998	Patrik Stridvall
// Wine 12.0-rc1 dlls/imagehlp/tests/image.c:
//   Copyright 2008 Juan Lang
//   Copyright 2010 Andrey Turkin
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! imagehlp.dll: the PE image helpers programs import, as Wine's dlls/imagehlp.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::{HANDLE, Ptr, kernel32};

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;
const MAX_PATH: u32 = 260;

/// sizeof(LOADED_IMAGE) on 32-bit and its fields' offsets (Wine: include/imagehlp.h).
const LOADED_IMAGE_SIZE: u32 = 48;
const LI_MODULE_NAME: u32 = 0;
const LI_HFILE: u32 = 4;
const LI_MAPPED_ADDRESS: u32 = 8;
const LI_FILE_HEADER: u32 = 12;
const LI_LAST_RVA_SECTION: u32 = 16;
const LI_NUMBER_OF_SECTIONS: u32 = 20;
const LI_SECTIONS: u32 = 24;
const LI_CHARACTERISTICS: u32 = 28;
const LI_FSYSTEM_IMAGE: u32 = 32;
const LI_FDOS_IMAGE: u32 = 33;
const LI_FREAD_ONLY: u32 = 34;
const LI_VERSION: u32 = 35;
const LI_LINKS: u32 = 36;
const LI_SIZE_OF_IMAGE: u32 = 44;

/// The LOADED_IMAGEs ImageLoad handed out and ImageUnload hasn't freed (Wine's image_list).
static IMAGES: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

fn heap_alloc(ctx: &mut Context, size: u32) -> u32 {
    kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, size)
        .unwrap_or(0)
}

fn heap_free(ctx: &mut Context, addr: u32) {
    if addr != 0 {
        kernel32::lock().process_heap.free(&mut ctx.memory, addr);
    }
}

/// SearchPathA(path, name, ".DLL") as MapAndLoad uses it: the full path of the first candidate
/// that exists and isn't a directory. A name with a directory part is looked up as given;
/// otherwise in each directory of `path`, or (path NULL) the program's directory, then the
/// current one. The system directories aren't searched: winapi's system DLLs aren't files.
/// `scratch` is MAX_PATH * 2 bytes of guest memory; the result is left in it.
// Wine: dlls/kernelbase/file.c SearchPathW (the extension added only when the name has none;
// a name with a path is checked directly)
fn search_path(ctx: &mut Context, name: &str, path: Option<&str>, scratch: u32) -> bool {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let name = if base.contains('.') {
        name.to_string()
    } else {
        format!("{name}.DLL")
    };
    let mut candidates = Vec::new();
    if name.contains(['\\', '/', ':']) {
        candidates.push(name);
    } else if let Some(path) = path {
        for dir in path.split(';').filter(|d| !d.is_empty()) {
            candidates.push(format!("{}\\{name}", dir.trim_end_matches(['\\', '/'])));
        }
    } else {
        // The program's directory (GetModuleFileNameA(NULL)), then the current directory.
        if kernel32::GetModuleFileNameA(ctx, 0, Ptr::new(scratch), MAX_PATH) != 0 {
            let exe = ctx.memory.read_str(scratch);
            if let Some((dir, _)) = exe.rsplit_once(['\\', '/']) {
                candidates.push(format!("{dir}\\{name}"));
            }
        }
        candidates.push(name);
    }
    let full = scratch.wrapping_add(MAX_PATH);
    for c in candidates {
        let mut bytes = c.into_bytes();
        if bytes.len() >= MAX_PATH as usize {
            continue;
        }
        bytes.push(0);
        if !crate::guest::write_bytes(&mut ctx.memory, scratch, &bytes) {
            return false;
        }
        let n = kernel32::GetFullPathNameA(ctx, Ptr::new(scratch), MAX_PATH, full, 0);
        if n == 0 || n >= MAX_PATH {
            continue;
        }
        let attrs = kernel32::GetFileAttributesA(ctx, Ptr::new(full));
        if attrs != u32::MAX && attrs & 0x10 == 0 {
            // FILE_ATTRIBUTE_DIRECTORY: not a file. Found: the full path to `scratch`.
            let mut found = ctx.memory.read_cstr(full).to_vec();
            found.push(0);
            return crate::guest::write_bytes(&mut ctx.memory, scratch, &found);
        }
    }
    false
}

/// The IMAGE_NT_HEADERS of the image mapped at `base` (`len` bytes), if it has them.
// Wine: dlls/ntdll/rtl.c RtlImageNtHeader (MZ, then "PE\0\0" at e_lfanew)
fn nt_header(ctx: &Context, base: u32, len: u32) -> Option<u32> {
    let dos = crate::guest::bytes(&ctx.memory, base, 0x40)?;
    if len < 0x40 || dos.get(..2)? != b"MZ" {
        return None;
    }
    let lfanew = u32::from_le_bytes(dos.get(0x3c..0x40)?.try_into().ok()?);
    // The signature and the file header (24 bytes) inside the mapping.
    if lfanew.checked_add(24)? > len {
        return None;
    }
    let nt = base.checked_add(lfanew)?;
    (crate::guest::bytes(&ctx.memory, nt, 4)? == b"PE\0\0").then_some(nt)
}

/// MapAndLoad(name, path, image, TRUE, TRUE): open and map the file read-only and fill in the
/// LOADED_IMAGE at `image`. False (and the error) when the file isn't found or isn't a PE file.
// Wine: dlls/imagehlp/access.c MapAndLoad (SearchPathA, else ERROR_FILE_NOT_FOUND; CreateFileA,
// CreateFileMappingA(PAGE_READONLY | SEC_COMMIT), MapViewOfFile(FILE_MAP_READ);
// RtlImageNtHeader; ModuleName a heap copy of the full path; SizeOfImage = GetFileSize;
// LastRvaSection = Sections = IMAGE_FIRST_SECTION; fSystemImage = fDOSImage = FALSE; Links
// point at themselves)
fn map_and_load(ctx: &mut Context, name: &str, path: Option<&str>, image: u32) -> bool {
    let scratch = heap_alloc(ctx, MAX_PATH * 2);
    if scratch == 0 {
        kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        return false;
    }
    let ok = map_and_load_at(ctx, name, path, image, scratch);
    heap_free(ctx, scratch);
    ok
}

// provenance: wine-port dlls/imagehlp/access.c MapAndLoad (lines 132-208) (LGPL-2.1-or-later)
fn map_and_load_at(
    ctx: &mut Context,
    name: &str,
    path: Option<&str>,
    image: u32,
    scratch: u32,
) -> bool {
    if !search_path(ctx, name, path, scratch) {
        kernel32::set_last_error(ERROR_FILE_NOT_FOUND);
        return false;
    }
    let file = kernel32::CreateFileA(
        ctx,
        Ptr::new(scratch),
        0x8000_0000, // GENERIC_READ
        1,           // FILE_SHARE_READ
        Ptr::new(0),
        Ok(kernel32::CreationDisposition::OPEN_EXISTING),
        0,
        0,
    );
    if file.is_invalid() {
        return false;
    }
    let size = kernel32::GetFileSize(ctx, file, Ptr::new(0));
    let mapping = kernel32::CreateFileMappingA(ctx, file, 0, 0x02 | 0x0800_0000, 0, 0, 0);
    if mapping.is_null() {
        kernel32::CloseHandle(ctx, file);
        return false;
    }
    let view = kernel32::MapViewOfFile(ctx, mapping, 4 /* FILE_MAP_READ */, 0, 0, 0);
    kernel32::CloseHandle(ctx, mapping);
    if view == 0 {
        kernel32::CloseHandle(ctx, file);
        return false;
    }
    let Some(nt) = nt_header(ctx, view, size) else {
        log::warn!("ImageLoad({name}): not an NT header");
        kernel32::UnmapViewOfFile(ctx, view);
        kernel32::CloseHandle(ctx, file);
        return false;
    };
    let sections_count = ctx.memory.read::<u16>(nt.wrapping_add(6));
    let optional_size = ctx.memory.read::<u16>(nt.wrapping_add(20));
    let characteristics = ctx.memory.read::<u16>(nt.wrapping_add(22));
    let sections = nt.wrapping_add(24).wrapping_add(u32::from(optional_size));
    let full = ctx.memory.read_cstr(scratch).to_vec();
    let module_name = heap_alloc(
        ctx,
        u32::try_from(full.len())
            .unwrap_or(u32::MAX)
            .saturating_add(1),
    );
    if module_name != 0 {
        let mut z = full;
        z.push(0);
        crate::guest::write_bytes(&mut ctx.memory, module_name, &z);
    }
    let m = &mut ctx.memory;
    m.write::<u32>(image.wrapping_add(LI_MODULE_NAME), module_name);
    m.write::<u32>(image.wrapping_add(LI_HFILE), file.to_raw());
    m.write::<u32>(image.wrapping_add(LI_MAPPED_ADDRESS), view);
    m.write::<u32>(image.wrapping_add(LI_FILE_HEADER), nt);
    m.write::<u32>(image.wrapping_add(LI_SECTIONS), sections);
    m.write::<u32>(
        image.wrapping_add(LI_NUMBER_OF_SECTIONS),
        u32::from(sections_count),
    );
    m.write::<u32>(image.wrapping_add(LI_SIZE_OF_IMAGE), size);
    m.write::<u32>(
        image.wrapping_add(LI_CHARACTERISTICS),
        u32::from(characteristics),
    );
    m.write::<u32>(image.wrapping_add(LI_LAST_RVA_SECTION), sections);
    m.write::<u8>(image.wrapping_add(LI_FSYSTEM_IMAGE), 0);
    m.write::<u8>(image.wrapping_add(LI_FDOS_IMAGE), 0);
    // Wine leaves fReadOnly and Version as HeapAlloc found them (its test: todo_wine); Windows
    // (after XP) sets both to 1, which is what is written here.
    m.write::<u8>(image.wrapping_add(LI_FREAD_ONLY), 1);
    m.write::<u8>(image.wrapping_add(LI_VERSION), 1);
    m.write::<u32>(image.wrapping_add(LI_LINKS), image.wrapping_add(LI_LINKS));
    m.write::<u32>(
        image.wrapping_add(LI_LINKS + 4),
        image.wrapping_add(LI_LINKS),
    );
    true
}

/// ImageLoad: map a PE file (a DLL by default: ".DLL" is added to a name without an
/// extension) read-only and describe it in a new LOADED_IMAGE; NULL if it can't.
// Wine: dlls/imagehlp/access.c ImageLoad (HeapAlloc the LOADED_IMAGE, MapAndLoad(dll_name,
// dll_path, image, TRUE, TRUE), else free it and NULL; then on image_list)
#[win32_derive::dllexport]
pub fn ImageLoad(ctx: &mut Context, DllName: u32, DllPath: u32) -> u32 {
    if DllName == 0 {
        kernel32::set_last_error(ERROR_FILE_NOT_FOUND);
        return 0;
    }
    let name = ctx.memory.read_str(DllName);
    let path = (DllPath != 0).then(|| ctx.memory.read_str(DllPath));
    let image = heap_alloc(ctx, LOADED_IMAGE_SIZE);
    if image == 0 {
        return 0;
    }
    if !map_and_load(ctx, &name, path.as_deref(), image) {
        heap_free(ctx, image);
        return 0;
    }
    IMAGES.lock().unwrap_or_else(|e| e.into_inner()).push(image);
    image
}

/// ImageUnload: unmap and free a LOADED_IMAGE from ImageLoad; FALSE with
/// ERROR_INVALID_PARAMETER for any other pointer.
// Wine: dlls/imagehlp/access.c ImageUnload (not on image_list: ERROR_INVALID_PARAMETER, FALSE;
// else off the list, UnMapAndLoad: free ModuleName, UnmapViewOfFile, CloseHandle; free it)
#[win32_derive::dllexport]
pub fn ImageUnload(ctx: &mut Context, LoadedImage: u32) -> bool {
    {
        let mut images = IMAGES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(i) = images.iter().position(|&a| a == LoadedImage) else {
            drop(images);
            kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        };
        images.remove(i);
    }
    let module_name = ctx
        .memory
        .read::<u32>(LoadedImage.wrapping_add(LI_MODULE_NAME));
    let view = ctx
        .memory
        .read::<u32>(LoadedImage.wrapping_add(LI_MAPPED_ADDRESS));
    let file = HANDLE::from_raw(ctx.memory.read::<u32>(LoadedImage.wrapping_add(LI_HFILE)));
    heap_free(ctx, module_name);
    if view != 0 {
        kernel32::UnmapViewOfFile(ctx, view);
    }
    if !file.is_invalid() {
        kernel32::CloseHandle(ctx, file);
    }
    heap_free(ctx, LoadedImage);
    true
}

fn read_u16(mem: &runtime::Memory, addr: u32) -> Option<u16> {
    crate::guest::bytes(mem, addr, 2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)
}

fn read_u32(mem: &runtime::Memory, addr: u32) -> Option<u32> {
    crate::guest::bytes(mem, addr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

/// GetImageUnusedHeaderBytes: returns the byte offset from the start of the mapped PE image
/// to the first unused byte in the PE headers (after the section headers and any bound import
/// directory stored in the headers), and writes the unused byte count up to the start of the
/// first section / `SizeOfHeaders` to `*SizeUnusedHeaderBytes`.
// Wine: dlls/imagehlp/access.c GetImageUnusedHeaderBytes (stub in Wine; tested against native
// expectations in dlls/imagehlp/tests/image.c test_image_load).
#[win32_derive::dllexport]
pub fn GetImageUnusedHeaderBytes(
    ctx: &mut Context,
    LoadedImage: u32,
    SizeUnusedHeaderBytes: u32,
) -> u32 {
    const IMAGE_SECTION_HEADER_SIZE: u32 = 40;
    const SECTION_SIZE_OF_RAW_DATA: u32 = 16;
    const SECTION_POINTER_TO_RAW_DATA: u32 = 20;
    const NT_OPT_HEADER_OFFSET: u32 = 24;
    const OPT_SIZE_OF_HEADERS: u32 = 60;
    const IMAGE_DIRECTORY_ENTRY_BOUND_IMPORT: u32 = 11;

    if LoadedImage == 0 || SizeUnusedHeaderBytes == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(mapped) = LoadedImage
        .checked_add(LI_MAPPED_ADDRESS)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        crate::guest::bad_pointer("GetImageUnusedHeaderBytes", LoadedImage);
        return 0;
    };
    let Some(nt) = LoadedImage
        .checked_add(LI_FILE_HEADER)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        crate::guest::bad_pointer("GetImageUnusedHeaderBytes", LoadedImage);
        return 0;
    };
    let Some(sections) = LoadedImage
        .checked_add(LI_SECTIONS)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        crate::guest::bad_pointer("GetImageUnusedHeaderBytes", LoadedImage);
        return 0;
    };
    let Some(num_sections) = LoadedImage
        .checked_add(LI_NUMBER_OF_SECTIONS)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        crate::guest::bad_pointer("GetImageUnusedHeaderBytes", LoadedImage);
        return 0;
    };
    if mapped == 0 || nt == 0 || sections < mapped {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }

    let Some(sections_offset) = sections.checked_sub(mapped) else {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let Some(sections_bytes) = num_sections.checked_mul(IMAGE_SECTION_HEADER_SIZE) else {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let Some(mut first_free) = sections_offset.checked_add(sections_bytes) else {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };

    let Some(opt) = nt.checked_add(NT_OPT_HEADER_OFFSET) else {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let Some(magic) = read_u16(&ctx.memory, opt) else {
        crate::guest::bad_pointer("GetImageUnusedHeaderBytes", opt);
        return 0;
    };
    let Some(size_of_headers) = opt
        .checked_add(OPT_SIZE_OF_HEADERS)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        crate::guest::bad_pointer("GetImageUnusedHeaderBytes", opt);
        return 0;
    };

    // Upper limit of the header area: SizeOfHeaders, clamped to the earliest non-empty raw
    // section payload if a section starts before SizeOfHeaders.
    let mut header_end = size_of_headers;
    let max_sections = num_sections.min(u32::from(u16::MAX));
    for i in 0..max_sections {
        let Some(sec_addr) = i
            .checked_mul(IMAGE_SECTION_HEADER_SIZE)
            .and_then(|off| sections.checked_add(off))
        else {
            break;
        };
        let Some(sec) =
            crate::guest::bytes(&ctx.memory, sec_addr, IMAGE_SECTION_HEADER_SIZE as usize)
        else {
            break;
        };
        let raw_size = sec
            .get(SECTION_SIZE_OF_RAW_DATA as usize..SECTION_POINTER_TO_RAW_DATA as usize)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes);
        let raw_ptr = sec
            .get(SECTION_POINTER_TO_RAW_DATA as usize..24)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes);
        if raw_size != 0 && raw_ptr != 0 && raw_ptr < header_end {
            header_end = raw_ptr;
        }
    }

    // Account for a Bound Import Directory stored inside the PE headers after the section table.
    let dd_offsets: Option<(u32, u32)> = match magic {
        0x10b => Some((92, 96)),   // PE32: NumberOfRvaAndSizes, DataDirectory[0]
        0x20b => Some((108, 112)), // PE32+: NumberOfRvaAndSizes, DataDirectory[0]
        _ => None,
    };
    if let Some((num_rva_off, dd_off)) = dd_offsets {
        let num_rva = opt
            .checked_add(num_rva_off)
            .and_then(|a| read_u32(&ctx.memory, a))
            .unwrap_or(0);
        if num_rva > IMAGE_DIRECTORY_ENTRY_BOUND_IMPORT
            && let Some(bound_addr) = opt
                .checked_add(dd_off)
                .and_then(|a| a.checked_add(IMAGE_DIRECTORY_ENTRY_BOUND_IMPORT * 8))
        {
            let bound_va = read_u32(&ctx.memory, bound_addr).unwrap_or(0);
            let bound_size = bound_addr
                .checked_add(4)
                .and_then(|a| read_u32(&ctx.memory, a))
                .unwrap_or(0);
            if bound_va != 0
                && bound_va < header_end
                && let Some(bound_end) = bound_va.checked_add(bound_size)
                && bound_end <= header_end
                && bound_end > first_free
            {
                first_free = bound_end;
            }
        }
    }

    let unused = header_end.saturating_sub(first_free);
    if !crate::guest::write_user(
        &mut ctx.memory,
        SizeUnusedHeaderBytes,
        &unused.to_le_bytes(),
    ) {
        crate::guest::bad_pointer("GetImageUnusedHeaderBytes", SizeUnusedHeaderBytes);
        return 0;
    }
    first_free
}

/// ReBaseImage: fails with ERROR_CALL_NOT_IMPLEMENTED, as Wine's. Wine has no rebaser (a FIXME
/// stub), so a program that calls it under Wine gets the same failure; reported as faked, since
/// Windows would rebase the file.
// Wine: dlls/imagehlp/modify.c ReBaseImage (FIXME stub: SetLastError(ERROR_CALL_NOT_IMPLEMENTED),
// return FALSE; no argument is read or written)
#[win32_derive::dllexport]
pub fn ReBaseImage(
    _ctx: &mut Context,
    CurrentImageName: u32,
    SymbolPath: u32,
    fReBase: bool,
    fRebaseSysfileOk: bool,
    fGoingDown: bool,
    CheckImageSize: u32,
    OldImageSize: u32,
    OldImageBase: u32,
    NewImageSize: u32,
    NewImageBase: u32,
    TimeStamp: u32,
) -> bool {
    crate::faked::faked!(
        "imagehlp",
        "ReBaseImage: fails with ERROR_CALL_NOT_IMPLEMENTED (Wine FIXME: dlls/imagehlp/modify.c ReBaseImage)"
    );
    log::debug!(
        "ReBaseImage({CurrentImageName:#x}, {SymbolPath:#x}, {fReBase}, {fRebaseSysfileOk}, \
         {fGoingDown}, {CheckImageSize:#x}, {OldImageSize:#x}, {OldImageBase:#x}, \
         {NewImageSize:#x}, {NewImageBase:#x}, {TimeStamp:#x})"
    );
    crate::kernel32::set_last_error(ERROR_CALL_NOT_IMPLEMENTED);
    false
}

/// StackWalk: 32-bit stack-walking API mirroring `dbghelp::StackWalk64`. Rejects unknown machine
/// types with `ERROR_INVALID_PARAMETER`; otherwise returns FALSE (no frames walked, via `faked!`).
// provenance: wine-informed dlls/dbghelp/stack.c StackWalk
// Wine: dlls/dbghelp/stack.c StackWalk (cpu_find fails -> ERROR_INVALID_PARAMETER, else walks frames)
#[win32_derive::dllexport]
pub fn StackWalk(
    _ctx: &mut Context,
    MachineType: u32,
    hProcess: u32,
    hThread: u32,
    StackFrame: u32,
    ContextRecord: u32,
    ReadMemoryRoutine: u32,
    FunctionTableAccessRoutine: u32,
    GetModuleBaseRoutine: u32,
    TranslateAddress: u32,
) -> bool {
    let _ = (hProcess, hThread, StackFrame, ContextRecord);
    let _ = (
        ReadMemoryRoutine,
        FunctionTableAccessRoutine,
        GetModuleBaseRoutine,
        TranslateAddress,
    );
    if !matches!(MachineType, 0x14c | 0x8664 | 0x1c4 | 0xaa64) {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    crate::faked::faked!(
        "imagehlp",
        "StackWalk: FALSE, no frames walked (Wine walks frames through callbacks)"
    );
    false
}

/// SymFunctionTableAccess: 32-bit wrapper forwarding to `dbghelp::SymFunctionTableAccess64`.
// provenance: wine-informed dlls/dbghelp/module.c SymFunctionTableAccess
// Wine: dlls/dbghelp/module.c SymFunctionTableAccess (calls SymFunctionTableAccess64)
#[win32_derive::dllexport]
pub fn SymFunctionTableAccess(ctx: &mut Context, hProcess: u32, AddrBase: u32) -> u32 {
    crate::dbghelp::SymFunctionTableAccess64(ctx, hProcess, u64::from(AddrBase))
}

/// SymGetModuleBase: 32-bit wrapper forwarding to `dbghelp::SymGetModuleBase64`.
// provenance: wine-informed dlls/dbghelp/module.c SymGetModuleBase
// Wine: dlls/dbghelp/module.c SymGetModuleBase (0 when process uninitialized or no module at address)
#[win32_derive::dllexport]
pub fn SymGetModuleBase(ctx: &mut Context, hProcess: u32, dwAddr: u32) -> u32 {
    crate::dbghelp::SymGetModuleBase64(ctx, hProcess, u64::from(dwAddr)) as u32
}

/// SymGetSymFromAddr: 32-bit symbol lookup. Validates `IMAGEHLP_SYMBOL.SizeOfStruct` (>= 24 bytes
/// on 32-bit), then delegates to `dbghelp::SymFromAddr` (sets `ERROR_INVALID_HANDLE` or
/// `ERROR_MOD_NOT_FOUND` and returns FALSE when no symbol modules are loaded).
// provenance: wine-informed dlls/dbghelp/symbol.c SymGetSymFromAddr
// Wine: dlls/dbghelp/symbol.c SymGetSymFromAddr (SizeOfStruct < sizeof(IMAGEHLP_SYMBOL) -> FALSE; else SymFromAddr)
#[win32_derive::dllexport]
pub fn SymGetSymFromAddr(
    ctx: &mut Context,
    hProcess: u32,
    Address: u32,
    Displacement: u32,
    Symbol: u32,
) -> bool {
    const IMAGEHLP_SYMBOL_SIZE: u32 = 24;
    let size = read_u32(&ctx.memory, Symbol).unwrap_or(0);
    if Symbol == 0 || size < IMAGEHLP_SYMBOL_SIZE {
        return false;
    }
    crate::dbghelp::SymFromAddr(ctx, hProcess, u64::from(Address), Displacement, Symbol)
}

/// SymGetLineFromAddr: 32-bit source-line lookup. Validates `IMAGEHLP_LINE.SizeOfStruct` (>= 20
/// bytes on 32-bit), then reports uninitialized process (`ERROR_INVALID_HANDLE`) or missing
/// module (`ERROR_MOD_NOT_FOUND`).
// provenance: wine-informed dlls/dbghelp/symbol.c SymGetLineFromAddr
// Wine: dlls/dbghelp/symbol.c SymGetLineFromAddr (SizeOfStruct < sizeof(IMAGEHLP_LINE) -> FALSE; else module lookup)
#[win32_derive::dllexport]
pub fn SymGetLineFromAddr(
    ctx: &mut Context,
    hProcess: u32,
    dwAddr: u32,
    pdwDisplacement: u32,
    Line: u32,
) -> bool {
    const IMAGEHLP_LINE_SIZE: u32 = 20;
    let size = read_u32(&ctx.memory, Line).unwrap_or(0);
    if Line == 0 || size < IMAGEHLP_LINE_SIZE {
        return false;
    }
    crate::dbghelp::SymFromAddr(ctx, hProcess, u64::from(dwAddr), pdwDisplacement, Line)
}

/// ImageNtHeader: validates the DOS/NT PE headers at `Base` and returns a pointer to
/// `IMAGE_NT_HEADERS`, or NULL with `ERROR_BAD_EXE_FORMAT`.
// provenance: wine-informed dlls/ntdll/loader.c RtlImageNtHeader
// Wine: dlls/imagehlp/imagehlp.spec ImageNtHeader -> ntdll.RtlImageNtHeader
#[win32_derive::dllexport]
pub fn ImageNtHeader(ctx: &mut Context, Base: u32) -> u32 {
    crate::dbghelp::ImageNtHeader(ctx, Base)
}

#[cfg(test)]
#[path = "imagehlp_header_tests.rs"]
mod header_tests;

#[cfg(test)]
mod tests {
    use super::*;

    // provenance-begin: wine-data dlls/imagehlp/tests/image.c bin (lines ~100-140) and test_image_load (lines ~560-625) (LGPL-2.1-or-later)
    /// A 0x600-byte PE file as Wine's tests/image.c `bin`: 3 sections (.text, .bss, .idata),
    /// Characteristics 0x102.
    fn pe_bytes() -> Vec<u8> {
        let mut b = vec![0u8; 0x600];
        let mut put = |at: usize, src: &[u8]| {
            for (d, s) in b.iter_mut().skip(at).zip(src) {
                *d = *s;
            }
        };
        put(0, b"MZ");
        put(0x3c, &0x40u32.to_le_bytes());
        put(0x40, b"PE\0\0");
        put(0x44, &0x14cu16.to_le_bytes()); // i386
        put(0x46, &3u16.to_le_bytes());
        put(0x54, &0xe0u16.to_le_bytes()); // SizeOfOptionalHeader
        put(0x56, &0x102u16.to_le_bytes());
        put(0x58, &0x10bu16.to_le_bytes()); // PE32 magic
        // The section table after the optional header (0x58 + 0xe0), 40 bytes an entry.
        put(0x138, b".text");
        put(0x160, b".bss");
        put(0x188, b".idata");
        b
    }

    /// Wine's tests/image.c test_image_load, then ImageUnload; a missing file and a non-PE file
    /// are NULL, an unknown pointer to ImageUnload is ERROR_INVALID_PARAMETER.
    #[test]
    fn image_load_unload() {
        crate::test_util::in_own_process(concat!(module_path!(), "::image_load_unload"), || {
            // C:\ is the host's initial directory (kernel32/file.rs initial_cwd).
            let dir = std::env::temp_dir().join(format!("imagehlp-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            std::fs::write(dir.join("img.dll"), pe_bytes()).unwrap();
            std::fs::write(dir.join("text.dll"), b"not a PE file").unwrap();
            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            // Room for the file views above the test's 64K (the mappings' lowest automatic
            // address, runtime LOWEST_AUTO).
            ctx.memory = runtime::Memory::leak_new(0x4_0000);
            ctx.memory.null_page = false;
            let mut m = runtime::Mappings::default();
            m.set_limit(0x4_0000);
            *crate::kernel32::mappings() = m;
            crate::kernel32::mappings().alloc("low".into(), 0x1_0000);
            crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"C:\\img.dll\0");
            let img = ImageLoad(&mut ctx, 0x2000, 0);
            assert_ne!(img, 0, "error {}", crate::kernel32::last_error());
            let name = ctx.memory.read::<u32>(img.wrapping_add(LI_MODULE_NAME));
            assert!(
                ctx.memory
                    .read_str(name)
                    .eq_ignore_ascii_case("C:\\img.dll")
            );
            let mapped = ctx.memory.read::<u32>(img.wrapping_add(LI_MAPPED_ADDRESS));
            assert_eq!(ctx.memory.read::<[u8; 2]>(mapped), *b"MZ");
            assert_eq!(
                ctx.memory.read::<u32>(img.wrapping_add(LI_FILE_HEADER)),
                mapped.wrapping_add(0x40)
            );
            assert_eq!(
                ctx.memory
                    .read::<u32>(img.wrapping_add(LI_NUMBER_OF_SECTIONS)),
                3
            );
            let sections = ctx.memory.read::<u32>(img.wrapping_add(LI_SECTIONS));
            assert_eq!(sections, mapped.wrapping_add(0x138));
            assert_eq!(ctx.memory.read_str(sections), ".text");
            assert_eq!(ctx.memory.read_str(sections.wrapping_add(40)), ".bss");
            assert_eq!(ctx.memory.read_str(sections.wrapping_add(80)), ".idata");
            assert_eq!(
                ctx.memory.read::<u32>(img.wrapping_add(LI_CHARACTERISTICS)),
                0x102
            );
            assert_eq!(ctx.memory.read::<u8>(img.wrapping_add(LI_FSYSTEM_IMAGE)), 0);
            assert_eq!(ctx.memory.read::<u8>(img.wrapping_add(LI_FDOS_IMAGE)), 0);
            assert_eq!(
                ctx.memory.read::<u32>(img.wrapping_add(LI_SIZE_OF_IMAGE)),
                0x600
            );
            assert_eq!(
                ctx.memory
                    .read::<u32>(img.wrapping_add(LI_LAST_RVA_SECTION)),
                sections
            );
            assert!(ImageUnload(&mut ctx, img));
            crate::kernel32::set_last_error(0);
            assert!(!ImageUnload(&mut ctx, img), "unloaded twice");
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);

            // ".DLL" added to a name without an extension, found in the current directory.
            crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"img\0");
            let img = ImageLoad(&mut ctx, 0x2000, 0);
            assert_ne!(img, 0);
            assert!(ImageUnload(&mut ctx, img));
            // In a directory of DllPath.
            crate::guest::write_bytes(&mut ctx.memory, 0x2100, b"C:\\nowhere;C:\\\0");
            let img = ImageLoad(&mut ctx, 0x2000, 0x2100);
            assert_ne!(img, 0);
            assert!(ImageUnload(&mut ctx, img));

            for bad in [&b"missing.dll\0"[..], b"text.dll\0"] {
                crate::guest::write_bytes(&mut ctx.memory, 0x2000, bad);
                assert_eq!(ImageLoad(&mut ctx, 0x2000, 0), 0);
            }
            crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"missing.dll\0");
            ImageLoad(&mut ctx, 0x2000, 0);
            assert_eq!(crate::kernel32::last_error(), ERROR_FILE_NOT_FOUND);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
    // provenance-end

    /// Wine's answer: FALSE, ERROR_CALL_NOT_IMPLEMENTED, the out parameters untouched.
    #[test]
    fn rebase_image_fails_as_wine() {
        let mut ctx = crate::test_util::context();
        crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"game.dll\0");
        for at in [0x3000, 0x3004, 0x3008, 0x300c] {
            ctx.memory.write::<u32>(at, 0x1234_5678);
        }
        crate::kernel32::set_last_error(0);
        assert!(!ReBaseImage(
            &mut ctx, 0x2000, 0, true, false, false, 0, 0x3000, 0x3004, 0x3008, 0x300c, 0
        ));
        assert_eq!(crate::kernel32::last_error(), ERROR_CALL_NOT_IMPLEMENTED);
        for at in [0x3000, 0x3004, 0x3008, 0x300c] {
            assert_eq!(ctx.memory.read::<u32>(at), 0x1234_5678);
        }
    }

    #[test]
    fn sym_and_stack_walk_32bit() {
        let mut ctx = crate::test_util::context();
        // Unknown machine type -> ERROR_INVALID_PARAMETER.
        crate::kernel32::set_last_error(0);
        assert!(!StackWalk(
            &mut ctx, 0x9999, 1, 2, 0x2000, 0x2100, 0, 0, 0, 0
        ));
        assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);
        // Valid machine type (I386) -> FALSE, faked.
        assert!(!StackWalk(
            &mut ctx, 0x14c, 1, 2, 0x2000, 0x2100, 0, 0, 0, 0
        ));

        // Uninitialized process -> ERROR_INVALID_HANDLE.
        let proc_h = 0x5555;
        assert_eq!(SymFunctionTableAccess(&mut ctx, proc_h, 0x401000), 0);
        assert_eq!(crate::kernel32::last_error(), 6);
        assert_eq!(SymGetModuleBase(&mut ctx, proc_h, 0x401000), 0);
        assert_eq!(crate::kernel32::last_error(), 6);

        // SizeOfStruct checks on SymGetSymFromAddr / SymGetLineFromAddr.
        ctx.memory.write::<u32>(0x2200, 12);
        assert!(!SymGetSymFromAddr(
            &mut ctx, proc_h, 0x401000, 0x2300, 0x2200
        ));
        assert!(!SymGetLineFromAddr(
            &mut ctx, proc_h, 0x401000, 0x2300, 0x2200
        ));

        // Initialized process -> ERROR_MOD_NOT_FOUND (126).
        assert!(crate::dbghelp::SymInitialize(&mut ctx, proc_h, 0, false));
        ctx.memory.write::<u32>(0x2200, 24);
        assert!(!SymGetSymFromAddr(
            &mut ctx, proc_h, 0x401000, 0x2300, 0x2200
        ));
        assert_eq!(crate::kernel32::last_error(), 126);
        ctx.memory.write::<u32>(0x2200, 20);
        assert!(!SymGetLineFromAddr(
            &mut ctx, proc_h, 0x401000, 0x2300, 0x2200
        ));
        assert_eq!(crate::kernel32::last_error(), 126);
        assert_eq!(SymGetModuleBase(&mut ctx, proc_h, 0x401000), 0);
        assert_eq!(crate::kernel32::last_error(), 126);
        assert!(crate::dbghelp::SymCleanup(&mut ctx, proc_h));
    }
}
