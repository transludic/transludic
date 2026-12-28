//! kernel32 functions that MinGW-built 64-bit programs' startup code and SDL call: memory
//! queries (the runtime pseudo-relocator), version checks, the system time, and the x64
//! unwinding entry points (registered function tables and unwinding go unused while nothing
//! raises).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(unused_variables)]

use runtime::Context;

const ERROR_BAD_LENGTH: u32 = 24;

/// VirtualQuery: inside a VirtualAlloc allocation, what was asked for (vprot.rs: its base and
/// protection, the run of pages in the same state and protection, MEM_PRIVATE); anywhere else,
/// a committed page of its own: an image section's protection, else read/write (`untracked`).
/// MEMORY_BASIC_INFORMATION is 28 bytes in 32-bit code and 48 in 64-bit code.
// Wine: dlls/kernelbase/memory.c VirtualQueryEx, ntdll/unix/virtual.c get_basic_memory_info
#[win32_derive::dllexport(nolock)]
pub fn VirtualQuery(
    ctx: &mut Context,
    lpAddress: u32,
    lpBuffer: u32,
    #[size_t] dwLength: u32,
) -> u32 {
    let mbi = own_region(ctx, lpAddress);
    write_mbi(ctx, &mbi, lpBuffer, dwLength)
}

/// VirtualQueryEx: this process's memory is VirtualQuery's; a CREATE_SUSPENDED child that
/// hasn't run is answered from its image (child_image.rs: the exe as the kernel mapped it, its
/// PEB, free memory elsewhere). A child that runs is another host process: 0,
/// ERROR_ACCESS_DENIED (faked). A handle that isn't a process: ERROR_INVALID_HANDLE.
// Wine: dlls/kernelbase/memory.c VirtualQueryEx (NtQueryVirtualMemory; an address past the user
// space: STATUS_INVALID_PARAMETER, ERROR_INVALID_PARAMETER)
#[win32_derive::dllexport(nolock)]
pub fn VirtualQueryEx(
    ctx: &mut Context,
    hProcess: u32,
    lpAddress: u32,
    lpBuffer: u32,
    #[size_t] dwLength: u32,
) -> u32 {
    const ERROR_INVALID_HANDLE: u32 = 6;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    // A short buffer is ERROR_BAD_LENGTH whatever the handle.
    if dwLength < if ctx.cpu.long_mode() { 48 } else { 28 } {
        crate::kernel32::set_last_error(ERROR_BAD_LENGTH);
        return 0;
    }
    if super::selfproc::is_current(hProcess) {
        // Wine: server/thread.c queue_apc (APC_VIRTUAL_QUERY needs
        // PROCESS_QUERY_LIMITED_INFORMATION, which QUERY_INFORMATION brings)
        if !super::selfproc::allows(hProcess, super::selfproc::PROCESS_QUERY_LIMITED_INFORMATION) {
            crate::kernel32::set_last_error(ERROR_ACCESS_DENIED);
            return 0;
        }
        return VirtualQuery(ctx, lpAddress, lpBuffer, dwLength);
    }
    match super::child::suspended_query(hProcess, lpAddress) {
        Ok(Some(mbi)) => write_mbi(ctx, &mbi, lpBuffer, dwLength),
        Ok(None) => {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            0
        }
        Err(super::child::Target::Started) => {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "VirtualQueryEx of a running child process: its memory is another host process's; ERROR_ACCESS_DENIED"
            );
            crate::kernel32::set_last_error(ERROR_ACCESS_DENIED);
            0
        }
        Err(super::child::Target::Own) => {
            crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
            0
        }
    }
}

/// VirtualAllocEx: NtAllocateVirtualMemory in the process `hProcess` names (this one, or a
/// child: a running one's request goes to it, a CREATE_SUSPENDED one's is made in the parent's
/// model of it until it runs; xproc.rs, child_vm.rs). NULL with the status's error on failure.
// Wine: dlls/kernelbase/memory.c VirtualAllocEx (NtAllocateVirtualMemory with zero_bits 0,
// set_ntstatus); expected values kernel32 tests virtual.c 96-103, 287-322
#[win32_derive::dllexport(nolock)]
pub fn VirtualAllocEx(
    ctx: &mut Context,
    hProcess: u32,
    lpAddress: u32,
    #[size_t] dwSize: u32,
    flAllocationType: u32,
    flProtect: u32,
) -> u32 {
    // As VirtualAlloc; a bad process handle comes first (testdata/sizes_more.w64.wine.txt
    // "VirtualAllocEx of a bad process huge: 0, last error 6").
    let size = crate::whole_size(ctx, 2, dwSize);
    if ctx.cpu.long_mode() && dwSize == u32::MAX {
        let error = match super::xproc::process_status(hProcess) {
            Some(status) => super::xproc::status_error(status),
            None => {
                // A child's memory isn't this process's: only its own addresses are looked at.
                let here = if super::selfproc::is_current(hProcess) {
                    lpAddress
                } else {
                    0
                };
                super::misc::refused_alloc_error(here, flAllocationType, flProtect, size)
            }
        };
        crate::kernel32::set_last_error(error);
        return 0;
    }
    let [status, base, _] = super::xproc::allocate(
        ctx,
        hProcess,
        lpAddress,
        dwSize,
        0,
        flAllocationType,
        flProtect,
    );
    if status != super::xproc::STATUS_SUCCESS {
        crate::kernel32::set_last_error(super::xproc::status_error(status));
        return 0;
    }
    base
}

/// VirtualFreeEx: NtFreeVirtualMemory in the process `hProcess` names (see VirtualAllocEx).
// Wine: dlls/kernelbase/memory.c VirtualFreeEx (MEM_RELEASE of a nonzero size:
// ERROR_INVALID_PARAMETER first; then set_ntstatus); expected values kernel32 tests virtual.c
// 98-104, 343-357
#[win32_derive::dllexport(nolock)]
pub fn VirtualFreeEx(
    ctx: &mut Context,
    hProcess: u32,
    lpAddress: u32,
    #[size_t] dwSize: u32,
    dwFreeType: u32,
) -> bool {
    const MEM_RELEASE: u32 = 0x8000;
    let size = crate::whole_size(ctx, 2, dwSize);
    if dwFreeType == MEM_RELEASE && dwSize != 0 {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let size = free_size(lpAddress, size, dwFreeType);
    let [status, _, _] = super::xproc::free(ctx, hProcess, lpAddress, size, dwFreeType);
    if status != super::xproc::STATUS_SUCCESS {
        crate::kernel32::set_last_error(super::xproc::status_error(status));
        return false;
    }
    true
}

/// A range of `len` bytes at `addr`, rounded out to pages, passes the end of a 64-bit address
/// space (no 32-bit size does).
pub(super) fn wraps(addr: u32, len: u64) -> bool {
    len.checked_add(u64::from(addr & 0xfff).saturating_add(0xfff))
        .is_none()
}

/// The size a free works with: one whose range wraps the address space is 0 bytes, for a
/// decommit (testdata/sizes_more.w64.wine.txt "VirtualFreeEx decommit max: not 0") and a release
/// (sizes_order.w64.wine.txt "NtFreeVirtualMemory release max of page 0: 0"); any other size past
/// 4 GB is u32::MAX, past the end of every allocation.
pub(super) fn free_size(addr: u32, size: u64, ty: u32) -> u32 {
    const MEM_DECOMMIT: u32 = 0x4000;
    const MEM_RELEASE: u32 = 0x8000;
    if (ty == MEM_DECOMMIT || ty == MEM_RELEASE) && wraps(addr, size) {
        0
    } else {
        u32::try_from(size).unwrap_or(u32::MAX)
    }
}

/// VirtualAlloc of 4 GB or more: the error. Past the 64-bit user address space it is
/// ERROR_INVALID_PARAMETER (testdata/huge_sizes.w64.wine.txt "VirtualAlloc reserve huge: 0,
/// last error 87"), within it a lack of memory (sizes_more.w64.wine.txt "reserve of more than
/// is free: 0, last error 8").
pub(super) fn refused_size_error(size: u64) -> u32 {
    // testdata/sizes_order.w64.wine.txt "VirtualAlloc 0x7fffffff0000: 0, last error 8",
    // "VirtualAlloc 0x800000000000: 0, last error 87" (the bound between them isn't recorded).
    if size >= 0x8000_0000_0000 {
        return 87; // ERROR_INVALID_PARAMETER
    }
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "VirtualAlloc of 4 GB or more: ERROR_NOT_ENOUGH_MEMORY (64-bit Windows may have it)"
    );
    8 // ERROR_NOT_ENOUGH_MEMORY
}

/// VirtualQuery's answer for `lpAddress` in this process.
fn own_region(ctx: &Context, lpAddress: u32) -> super::child_image::Mbi {
    let base = lpAddress & !0xfff;
    let (alloc_base, alloc_prot, region, state, protect, kind) =
        match super::vprot::query(lpAddress) {
            Some(i) => (
                i.alloc_base,
                i.alloc_prot,
                i.size,
                i.state,
                i.protect,
                super::vprot::MEM_PRIVATE,
            ),
            None => {
                let u = untracked(&ctx.memory, lpAddress);
                (
                    u.alloc_base,
                    u.alloc_prot,
                    u.size,
                    super::vprot::MEM_COMMIT,
                    u.protect,
                    u.kind,
                )
            }
        };
    super::child_image::Mbi {
        base,
        alloc_base,
        alloc_prot,
        size: region,
        state,
        protect,
        kind,
    }
}

/// Store `mbi` as a MEMORY_BASIC_INFORMATION at `lpBuffer` (`dwLength` bytes): its size, or 0
/// with the error.
fn write_mbi(
    ctx: &mut Context,
    mbi: &super::child_image::Mbi,
    lpBuffer: u32,
    dwLength: u32,
) -> u32 {
    let super::child_image::Mbi {
        base,
        alloc_base,
        alloc_prot,
        size: region,
        state,
        protect,
        kind,
    } = *mbi;
    let (size, fields): (u32, &[(u32, u32)]) = if ctx.cpu.long_mode() {
        // BaseAddress, AllocationBase (u64), AllocationProtect, RegionSize (u64), State,
        // Protect, Type.
        (
            48,
            &[
                (0, base),
                (8, alloc_base),
                (16, alloc_prot),
                (24, region),
                (32, state),
                (36, protect),
                (40, kind),
            ],
        )
    } else {
        (
            28,
            &[
                (0, base),
                (4, alloc_base),
                (8, alloc_prot),
                (12, region),
                (16, state),
                (20, protect),
                (24, kind),
            ],
        )
    };
    // Wine: dlls/kernelbase/memory.c VirtualQueryEx (0 and the NTSTATUS's error), ntdll/unix/
    // virtual.c get_basic_memory_info: a short buffer is STATUS_INFO_LENGTH_MISMATCH
    // (ERROR_BAD_LENGTH); the structure is then stored straight into the buffer, so one outside
    // the guest memory faults (guest::bad_pointer: 0, ERROR_NOACCESS).
    if dwLength < size {
        crate::kernel32::set_last_error(ERROR_BAD_LENGTH);
        return 0;
    }
    if !crate::guest::fill(&mut ctx.memory, lpBuffer, size as usize, 0) {
        crate::guest::bad_pointer("VirtualQuery", lpBuffer);
        return 0;
    }
    for &(off, v) in fields {
        ctx.memory.write::<u32>(lpBuffer.wrapping_add(off), v);
    }
    size
}

const PAGE_NOACCESS: u32 = 0x01;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_WRITECOPY: u32 = 0x08;
const PAGE_EXECUTE: u32 = 0x10;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_WRITECOPY: u32 = 0x80;
const MEM_IMAGE: u32 = 0x100_0000;
const MEM_MAPPED: u32 = 0x4_0000;

/// What VirtualQuery reports for committed memory VirtualAlloc didn't make (vprot.rs has no
/// record of it).
struct Untracked {
    alloc_base: u32,
    alloc_prot: u32,
    size: u32,
    protect: u32,
    kind: u32,
}

/// Memory outside VirtualAlloc's allocations (issue 1456): in a module's image, its section's
/// protection from the section header (a writable section is copy-on-write, as Windows maps an
/// image; the headers read-only), MEM_IMAGE, allocated as PAGE_EXECUTE_WRITECOPY from the
/// image base; anywhere else (heaps, stacks, the DLLs' own data) a read/write private page, as
/// Windows' heaps are. It was read/write/execute everywhere, so COM vtables failed Wine's
/// ddraw protection check.
// Wine: ntdll/unix/virtual.c get_basic_memory_info and map_image_into_view (the section
// protections: get_prot_flags of IMAGE_SCN_MEM_*; AllocationProtect PAGE_EXECUTE_WRITECOPY)
fn untracked(mem: &runtime::Memory, addr: u32) -> Untracked {
    let page = addr & !0xfff;
    let u = untracked_mapped(mem, addr);
    // VirtualProtect's protections over the mapping's: the region is the run of pages from
    // this one with the same protection, within the section (Wine: get_basic_memory_info
    // walks the view's per-page vprot).
    let mut set = PROTECT_SET.lock().unwrap_or_else(|e| e.into_inner());
    if set.is_empty() {
        return u;
    }
    let end = page.saturating_add(u.size);
    note_copied(mem, &mut set, page, end);
    let at = |p: u32| set.get(&p).copied().unwrap_or(u.protect);
    let protect = at(page);
    let mut next = page.saturating_add(0x1000);
    while next < end && at(next) == protect {
        next = next.saturating_add(0x1000);
    }
    Untracked {
        size: next.saturating_sub(page),
        protect,
        ..u
    }
}

/// The protections VirtualProtect set outside VirtualAlloc's memory, by page (Wine: set_vprot
/// records them in the view; issue 1456).
static PROTECT_SET: std::sync::Mutex<std::collections::BTreeMap<u32, u32>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Whether VirtualProtect left a page of [addr, addr + len), outside VirtualAlloc's memory, with
/// one of the base protections in `refused`.
pub(super) fn protect_set_has(addr: u32, len: u32, refused: &[u32]) -> bool {
    let end = addr.saturating_add(len);
    if len == 0 {
        return false;
    }
    let set = PROTECT_SET.lock().unwrap_or_else(|e| e.into_inner());
    set.range(addr & !0xfff..end)
        .any(|(_, &p)| refused.contains(&(p & 0xff)))
}

/// Drops VirtualProtect's protections over [addr, addr+len): UnmapViewOfFile, whose view's
/// protections end with it (issue 1515).
pub(super) fn forget_protections(addr: u32, len: u32) {
    let start = addr & !0xfff;
    let end = addr.saturating_add(len);
    let mut set = PROTECT_SET.lock().unwrap_or_else(|e| e.into_inner());
    set.retain(|&p, _| p < start || p >= end);
    let mut copy = COPY_ON_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    copy.retain(|&p, _| p < start || p >= end);
}

/// Pages VirtualProtect made PAGE_WRITECOPY or PAGE_EXECUTE_WRITECOPY outside VirtualAlloc's
/// memory: Some(hash of the bytes then) until a write is seen, None once written. Windows
/// gives a written copy-on-write page the process's own copy, reported PAGE_READWRITE or
/// PAGE_EXECUTE_READWRITE from then on, also when made write-copy again. We don't trap the
/// write; a page whose bytes changed counts as written (rewriting the same bytes doesn't).
// Wine: dlls/kernel32/tests/virtual.c 4410-4458 (map_prot_written); Wine itself doesn't
// emulate it there (todo_wine).
static COPY_ON_WRITE: std::sync::Mutex<std::collections::BTreeMap<u32, Option<u64>>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// PAGE_WRITECOPY as PAGE_READWRITE, PAGE_EXECUTE_WRITECOPY as PAGE_EXECUTE_READWRITE.
fn written_protection(prot: u32) -> u32 {
    match prot {
        PAGE_WRITECOPY => PAGE_READWRITE,
        PAGE_EXECUTE_WRITECOPY => 0x40, // PAGE_EXECUTE_READWRITE
        p => p,
    }
}

fn page_hash(mem: &runtime::Memory, page: u32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    crate::guest::bytes(mem, page, 0x1000).hash(&mut h);
    h.finish()
}

/// The copy-on-write pages in [page, end) written since they were made so now hold their
/// written protection in `set`.
fn note_copied(
    mem: &runtime::Memory,
    set: &mut std::collections::BTreeMap<u32, u32>,
    page: u32,
    end: u32,
) {
    let mut copy = COPY_ON_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    for (&p, state) in copy.range_mut(page..end) {
        if let Some(h) = *state
            && h != page_hash(mem, p)
        {
            *state = None;
            if let Some(prot) = set.get_mut(&p) {
                *prot = written_protection(*prot);
            }
        }
    }
}

/// `untracked` as mapped, before VirtualProtect.
fn untracked_mapped(mem: &runtime::Memory, addr: u32) -> Untracked {
    let page = addr & !0xfff;
    if let Some((view, len, protect)) = super::vista::view_of(addr) {
        // A file mapping's view: MEM_MAPPED (or MEM_IMAGE for SEC_IMAGE with headers
        // PAGE_READONLY and allocation PAGE_EXECUTE_WRITECOPY; Wine: kernel32 virtual.c 4304-4319).
        let end = view.wrapping_add(len).wrapping_add(0xfff) & !0xfff;
        if super::vista::image_view(addr) {
            if let Some((start, sec_len, sec_prot)) =
                image_section(mem, view, addr.wrapping_sub(view))
            {
                let sec_end = view.wrapping_add(start).wrapping_add(sec_len).min(end);
                return Untracked {
                    alloc_base: view & !0xfff,
                    alloc_prot: PAGE_EXECUTE_WRITECOPY,
                    size: sec_end.saturating_sub(page).max(0x1000),
                    protect: sec_prot,
                    kind: MEM_IMAGE,
                };
            }
            return Untracked {
                alloc_base: view & !0xfff,
                alloc_prot: PAGE_EXECUTE_WRITECOPY,
                size: end.saturating_sub(page).max(0x1000),
                protect: PAGE_READONLY,
                kind: MEM_IMAGE,
            };
        }
        return Untracked {
            alloc_base: view & !0xfff,
            alloc_prot: protect,
            size: end.saturating_sub(page).max(0x1000),
            protect,
            kind: MEM_MAPPED,
        };
    }
    if let Some(m) = crate::program::module_of(addr)
        && let Some((start, len, protect)) = image_section(mem, m.base, addr.wrapping_sub(m.base))
    {
        // The rest of the section from this page.
        let end = m.base.wrapping_add(start).wrapping_add(len);
        return Untracked {
            alloc_base: m.base,
            alloc_prot: PAGE_EXECUTE_WRITECOPY,
            size: end.saturating_sub(page).max(0x1000),
            protect,
            kind: MEM_IMAGE,
        };
    }
    Untracked {
        alloc_base: page,
        alloc_prot: PAGE_READWRITE,
        size: 0x1000,
        protect: PAGE_READWRITE,
        kind: super::vprot::MEM_PRIVATE,
    }
}

/// The part of the image at `base` that holds `rva`: (start RVA, page-rounded length,
/// protection), from the PE headers in guest memory. The headers (before the first section)
/// are read-only. None: no PE headers there.
pub(super) fn image_section(mem: &runtime::Memory, base: u32, rva: u32) -> Option<(u32, u32, u32)> {
    let rd32 = |off: u32| -> Option<u32> {
        let b = crate::guest::bytes(mem, base.checked_add(off)?, 4)?;
        Some(u32::from_le_bytes(b.try_into().ok()?))
    };
    let rd16 = |off: u32| rd32(off).map(|v| v & 0xffff);
    if rd16(0)? != 0x5a4d {
        return None;
    }
    let nt = rd32(0x3c)?;
    if rd32(nt)? != 0x4550 {
        return None;
    }
    let count = rd16(nt.checked_add(6)?)?;
    let table = nt
        .checked_add(24)?
        .checked_add(rd16(nt.checked_add(20)?)?)?;
    let round = |n: u32| n.checked_add(0xfff).map_or(n, |r| r & !0xfff);
    let mut first = u32::MAX;
    for i in 0..count.min(96) {
        let h = table.checked_add(i.wrapping_mul(40))?;
        let at = |off: u32| rd32(h.wrapping_add(off));
        let va = at(12)?;
        let len = round(at(8)?.max(at(16)?));
        first = first.min(va);
        if rva.wrapping_sub(va) < len {
            let ch = at(36)?;
            let (x, r, w) = (
                ch & 0x2000_0000 != 0,
                ch & 0x4000_0000 != 0,
                ch & 0x8000_0000 != 0,
            );
            let protect = match (x, w, r) {
                (true, true, _) => PAGE_EXECUTE_WRITECOPY,
                (true, false, true) => PAGE_EXECUTE_READ,
                (true, false, false) => PAGE_EXECUTE,
                (false, true, _) => PAGE_WRITECOPY,
                (false, false, true) => PAGE_READONLY,
                (false, false, false) => PAGE_NOACCESS,
            };
            return Some((va, len, protect));
        }
    }
    (rva < first).then(|| (0, round(first.min(0x1000)), PAGE_READONLY))
}

/// VirtualProtect: the old protection must have somewhere to go (NULL or a bad pointer:
/// ERROR_NOACCESS), the new one is one base protection (else ERROR_INVALID_PARAMETER). Inside
/// a VirtualAlloc allocation the pages' protection is recorded (vprot.rs; a page not committed:
/// ERROR_INVALID_ADDRESS) and the one before returned; elsewhere it is what VirtualQuery
/// reports (`untracked`).
// Wine: dlls/kernelbase/memory.c VirtualProtectEx; expected values virtual.c 3546-3556 and the
// test_VirtualProtect table
#[win32_derive::dllexport(nolock)]
pub fn VirtualProtect(
    ctx: &mut Context,
    lpAddress: u32,
    #[size_t] dwSize: u32,
    mut flNewProtect: u32,
    lpflOldProtect: u32,
) -> bool {
    let size = crate::whole_size(ctx, 1, dwSize);
    let old_ptr = crate::Ptr::<u32>::new(lpflOldProtect);
    // Win9x accepts a NULL lpflOldProtect (Wine: VirtualProtectEx, GetVersion() & 0x80000000).
    let no_old = lpflOldProtect == 0 && super::GetVersion(ctx) & 0x8000_0000 != 0;
    if !no_old && !old_ptr.valid(&ctx.memory) {
        crate::kernel32::set_last_error(998); // ERROR_NOACCESS
        return false;
    }
    // The write-copy ones only outside VirtualAlloc's memory (the image's pages are mapped).
    let private = super::vprot::query(lpAddress).is_some();
    let valid = if private {
        super::vprot::valid_protection(flNewProtect)
    } else {
        super::vprot::valid_mapped_protection(flNewProtect)
    };
    if !valid {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    // A 64-bit program's size past 4 GB is ERROR_INVALID_PARAMETER; one whose range wraps the
    // address space succeeds on committed pages, is ERROR_INVALID_ADDRESS on reserved ones and
    // ERROR_INVALID_PARAMETER on free memory (testdata/huge_sizes.w64.wine.txt
    // "VirtualProtect max: not 0"; sizes_more.w64.wine.txt "of a reserved page max: 0, last
    // error 487", "of free memory max: 0, last error 87").
    if ctx.cpu.long_mode() && dwSize == u32::MAX {
        let error = if !wraps(lpAddress, size) {
            87 // ERROR_INVALID_PARAMETER
        } else {
            match super::vprot::query(lpAddress) {
                Some(i) if i.state == super::vprot::MEM_COMMIT => 0,
                Some(_) => 487, // ERROR_INVALID_ADDRESS
                None if super::mappings().find(lpAddress).is_some() => 0,
                None => 87,
            }
        };
        if error != 0 {
            crate::kernel32::set_last_error(error);
            return false;
        }
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "VirtualProtect of a range that wraps the address space changes nothing"
        );
        if !no_old {
            let old = own_region(ctx, lpAddress).protect;
            old_ptr.write(&mut ctx.memory, old);
        }
        return true;
    }
    let old = match super::vprot::protect(lpAddress, dwSize, flNewProtect) {
        Some(Ok(old)) => old,
        Some(Err(e)) => {
            crate::kernel32::set_last_error(e);
            return false;
        }
        // Not VirtualAlloc's: what VirtualQuery reports there (issue 1456).
        None => {
            // A mapped view's pages take no protection needing access beyond the view's
            // (issue 1515). Wine: dlls/ntdll/unix/virtual.c set_protection
            // (STATUS_INVALID_PAGE_PROTECTION, ERROR_INVALID_PARAMETER here).
            // An image view's pages are copy-on-write: a writable protection is the write-copy
            // one, within its PAGE_EXECUTE_WRITECOPY allocation whatever the view's access (Wine:
            // get_vprot_flags' image case; kernel32 virtual test map_prot_no_write).
            if super::vista::image_view(lpAddress) {
                flNewProtect = match flNewProtect & 0xff {
                    0x04 => flNewProtect & !0xff | 0x08, // PAGE_READWRITE -> PAGE_WRITECOPY
                    0x40 => flNewProtect & !0xff | 0x80, // PAGE_EXECUTE_READWRITE -> _WRITECOPY
                    _ => flNewProtect,
                };
            } else if let Some((_, _, view_prot)) = super::vista::view_of(lpAddress) {
                let needed = page_access(flNewProtect);
                if page_access(view_prot) & needed != needed {
                    crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
                    return false;
                }
            }
            let old = untracked(&ctx.memory, lpAddress).protect;
            // Every page the range touches (Wine: VirtualProtectEx rounds it out to pages).
            let first = lpAddress & !0xfff;
            let end = lpAddress
                .saturating_add(dwSize.max(1))
                .saturating_add(0xfff)
                & !0xfff;
            let mut set = PROTECT_SET.lock().unwrap_or_else(|e| e.into_inner());
            note_copied(&ctx.memory, &mut set, first, end);
            let mut copy = COPY_ON_WRITE.lock().unwrap_or_else(|e| e.into_inner());
            let write_copy = written_protection(flNewProtect) != flNewProtect;
            let mut page = first;
            while page < end {
                // A page already written is the process's own copy (issue 1515).
                let written = matches!(copy.get(&page), Some(None));
                let prot = if written {
                    written_protection(flNewProtect)
                } else {
                    flNewProtect
                };
                set.insert(page, prot);
                if write_copy && !written {
                    crate::faked::faked!(
                        kind: "differs",
                        "kernel32",
                        "PAGE_WRITECOPY outside VirtualAlloc's memory: a page counts as written when its bytes' hash changes (a write of the same bytes stays PAGE_WRITECOPY; Windows: any write makes the copy)"
                    );
                    copy.insert(page, Some(page_hash(&ctx.memory, page)));
                } else if !written {
                    copy.remove(&page);
                }
                page = page.saturating_add(0x1000);
            }
            old
        }
    };
    // (Checked valid above, or NULL on Win9x.)
    if !no_old {
        let _ = old_ptr.write(&mut ctx.memory, old);
    }
    crate::interp::note_protection(lpAddress, dwSize, flNewProtect);
    true
}

/// VirtualAlloc(MEM_COMMIT) inside a paging-file (anonymous) mapped view: validates
/// `fl_protect` against the view's mapped protection and records the page protection for
/// VirtualQuery (Wine: kernel32 tests virtual.c 4364-4398).
pub(super) fn commit_shared_view(
    mem: &runtime::Memory,
    addr: u32,
    size: u32,
    fl_protect: u32,
) -> Result<(), u32> {
    let Some((_, _, view_prot)) = super::vista::view_of(addr) else {
        return Ok(());
    };
    let needed = page_access(fl_protect);
    if page_access(view_prot) & needed != needed {
        return Err(87); // ERROR_INVALID_PARAMETER
    }
    let first = addr & !0xfff;
    let end = addr.saturating_add(size.max(1)).saturating_add(0xfff) & !0xfff;
    let mut set = PROTECT_SET.lock().unwrap_or_else(|e| e.into_inner());
    let mut copy = COPY_ON_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let write_copy = written_protection(fl_protect) != fl_protect;
    let mut page = first;
    while page < end {
        set.insert(page, fl_protect);
        if write_copy {
            copy.insert(page, Some(page_hash(mem, page)));
        } else {
            copy.remove(&page);
        }
        page = page.saturating_add(0x1000);
    }
    Ok(())
}

/// A protection's access as read 1, write 2, execute 4. PAGE_WRITECOPY and PAGE_EXECUTE count as
/// read, as Windows has them (Wine's kernel32 virtual test, page_prot_to_access).
fn page_access(prot: u32) -> u32 {
    match prot & 0xff {
        0x02 | 0x08 => 1,            // PAGE_READONLY, PAGE_WRITECOPY
        0x04 => 1 | 2,               // PAGE_READWRITE
        0x10 | 0x20 | 0x80 => 1 | 4, // PAGE_EXECUTE, _READ, _WRITECOPY
        0x40 => 1 | 2 | 4,           // PAGE_EXECUTE_READWRITE
        _ => 0,                      // PAGE_NOACCESS
    }
}

// Lock-free in parallel mode (nolock, issue 2011): host wall clock written to caller buffer.
// Wine: dlls/kernelbase/file.c GetSystemTimeAsFileTime
#[win32_derive::dllexport(nolock)]
pub fn GetSystemTimeAsFileTime(ctx: &mut Context, lpSystemTimeAsFileTime: u32) {
    ctx.memory
        .write::<u64>(lpSystemTimeAsFileTime, file_time_now());
}

/// The system time as a FILETIME: 100 ns intervals since 1601-01-01 (wall_clock: ms since 1970).
pub(crate) fn file_time_now() -> u64 {
    let (ms, _) = host::wall_clock();
    ((ms / 1000.0 + 11_644_473_600.0) * 1e7) as u64
}

// Wine: dlls/kernelbase/sync.c SleepEx
#[win32_derive::dllexport]
pub fn SleepEx(ctx: &mut Context, dwMilliseconds: u32, bAlertable: bool) -> u32 {
    crate::ddraw::flush_held_presents(&mut ctx.memory, false); // (a held primary write shows)
    // Completion routines are queued when the I/O is issued (apc.rs), so an alertable sleep
    // finds them before sleeping, as it would once they completed on Windows; one queued by
    // another thread (QueueUserAPC) during the sleep ends it.
    if !bAlertable {
        super::Sleep(ctx, dwMilliseconds);
        return 0;
    }
    // As Sleep: the next rdtsc reads the clock, and the main thread sleeping is a sign of
    // life for the page's stall check (an alertable sleep is no less one).
    runtime::tsc_resync();
    if ctx.thread_id == 1 {
        crate::idle::main_heartbeat();
    }
    match super::wait_handles_ex(ctx, &[], false, dwMilliseconds, true) {
        super::WAIT_IO_COMPLETION => super::WAIT_IO_COMPLETION,
        _ => {
            crate::bot::tick();
            0
        }
    }
}

// Wine: dlls/kernelbase/memory.c LocalFree: NULL, or the handle with ERROR_INVALID_HANDLE
#[win32_derive::dllexport(nolock)]
pub fn LocalFree(ctx: &mut Context, hMem: u32) -> u32 {
    super::hlocal::local_free(ctx, hMem)
}

/// A %NAME% lookup for expand_env_wine: Wine's ENV_FindVariable never matches an empty name or
/// one with '=' after its first character.
// provenance: wine-informed dlls/ntdll/env.c ENV_FindVariable
fn expand_lookup(name: &[u16]) -> Option<Vec<u16>> {
    let Some((_, rest)) = name.split_first() else {
        return None;
    };
    if rest.contains(&u16::from(b'=')) {
        return None;
    }
    super::env_get(&String::from_utf16_lossy(name)).map(|v| v.encode_utf16().collect())
}

/// ExpandEnvironmentStringsW's expansion of `src` into a buffer of `len` units (0: none):
/// (the units to store, the total size needed with the terminator).
// provenance: wine-informed dlls/kernelbase/process.c ExpandEnvironmentStringsW
fn expand_w(src: &[u16], len: u32) -> (Vec<u16>, u32) {
    // Wine: the buffer is capped at UNICODE_STRING_MAX_CHARS (32767); the total is returned
    // whether or not it fit.
    let len = len.min(32767) as usize;
    let (out, total, _) = super::expand_env_wine::expand(src, len, &expand_lookup);
    (out, total as u32)
}

/// ExpandEnvironmentStringsA: the expansion in the ANSI code page. It's stored only when it
/// fits with room to spare, else the buffer gets an empty string; the count includes the
/// terminator, plus one more when it didn't fit (native over-reports by one, per Wine).
// provenance: wine-informed dlls/kernelbase/process.c ExpandEnvironmentStringsA
#[win32_derive::dllexport]
pub fn ExpandEnvironmentStringsA(ctx: &mut Context, lpSrc: u32, lpDst: u32, nSize: u32) -> u32 {
    // Wine: a NULL source converts to an empty string.
    let src: Vec<u16> = if lpSrc == 0 {
        Vec::new()
    } else {
        ctx.memory
            .read_str(lpSrc)
            .to_string()
            .encode_utf16()
            .collect()
    };
    let (_, total) = expand_w(&src, 0);
    let (full, _) = expand_w(&src, total);
    let bytes: Vec<u8> = full
        .iter()
        .take(total as usize)
        .map(|&u| super::unicode_to_cp1252(u).unwrap_or(b'?'))
        .collect();
    let needed = bytes.len() as u32; // with the terminator
    let stored = if nSize > needed {
        lpDst != 0 && crate::guest::write_bytes(&mut ctx.memory, lpDst, &bytes)
    } else {
        lpDst != 0 && crate::guest::write_bytes(&mut ctx.memory, lpDst, &[0])
    };
    if lpDst != 0 && !stored {
        crate::guest::bad_pointer("ExpandEnvironmentStringsA", lpDst);
        return 0;
    }
    if needed >= nSize {
        needed.saturating_add(1)
    } else {
        needed
    }
}

/// ExpandEnvironmentStringsW: the total size needed with the terminator, whatever fit
/// (expand_env_wine has what a short buffer gets).
// provenance: wine-informed dlls/kernelbase/process.c ExpandEnvironmentStringsW
// Wine: dlls/kernelbase/process.c ExpandEnvironmentStringsW
#[win32_derive::dllexport]
pub fn ExpandEnvironmentStringsW(ctx: &mut Context, lpSrc: u32, lpDst: u32, nSize: u32) -> u32 {
    let src: Vec<u16> = if lpSrc == 0 {
        Vec::new()
    } else {
        ctx.memory.read_wstr(lpSrc).as_slice().to_vec()
    };
    let (out, total) = expand_w(&src, if lpDst == 0 { 0 } else { nSize });
    let bytes: Vec<u8> = out.iter().flat_map(|u| u.to_le_bytes()).collect();
    if lpDst != 0 && !bytes.is_empty() && !crate::guest::write_bytes(&mut ctx.memory, lpDst, &bytes)
    {
        crate::guest::bad_pointer("ExpandEnvironmentStringsW", lpDst);
        return 0;
    }
    total
}

/// OpenFileMappingW: a mapping this process made under that name (another handle to it);
/// none is ERROR_FILE_NOT_FOUND, an object of another kind ERROR_INVALID_HANDLE, NULL
/// ERROR_INVALID_PARAMETER. There is no other process, so another instance's shared memory
/// (SDL looks for one) is never found, as when none runs (issue 1083: NULL without an error).
// Wine: dlls/kernelbase/sync.c OpenFileMappingW (NtOpenSection)
#[win32_derive::dllexport]
pub fn OpenFileMappingW(
    ctx: &mut Context,
    _dwDesiredAccess: u32,
    _bInheritHandle: bool,
    lpName: u32,
) -> u32 {
    if lpName == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let name = ctx.memory.read_wstr(lpName).to_string_lossy();
    open_file_mapping(&name)
}

/// OpenFileMappingA: the name in the ANSI code page, longer than MAX_PATH (260 with its nul)
/// ERROR_FILENAME_EXCED_RANGE, then OpenFileMappingW's lookup.
// Wine: dlls/kernel32/sync.c OpenFileMappingA
#[win32_derive::dllexport]
pub fn OpenFileMappingA(
    ctx: &mut Context,
    _dwDesiredAccess: u32,
    _bInheritHandle: bool,
    lpName: u32,
) -> u32 {
    if lpName == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER (OpenFileMappingW(NULL))
        return 0;
    }
    // (Read as CreateFileMappingA reads its name, so the two agree.)
    let name = ctx.memory.read_str(lpName);
    if name.encode_utf16().count() >= 260 {
        super::set_last_error(206); // ERROR_FILENAME_EXCED_RANGE
        return 0;
    }
    open_file_mapping(&name)
}

fn open_file_mapping(name: &str) -> u32 {
    let mut k = super::lock();
    let Some(&h) = k.names.get(name) else {
        drop(k);
        super::set_last_error(2); // ERROR_FILE_NOT_FOUND
        return 0;
    };
    match k.objects.object_mut(h) {
        Some(super::Object::FileMapping(m)) => {
            m.refs = m.refs.saturating_add(1);
            k.objects
                .open(h, crate::handle::FULL_ACCESS)
                .unwrap_or(h)
                .to_raw()
        }
        _ => {
            drop(k);
            super::set_last_error(6); // ERROR_INVALID_HANDLE
            0
        }
    }
}

/// Adds `Condition` (3 bits) for each VER_* bit of `TypeMask` to the 64-bit condition mask:
/// VER_MINORVERSION (1) at bit 0, VER_MAJORVERSION (2) at bit 3, ... VER_PRODUCT_TYPE (0x80)
/// at bit 21. ConditionMask is a ULONGLONG (8 bytes of stack) and the result comes back in
/// edx:eax.
#[win32_derive::dllexport]
pub fn VerSetConditionMask(
    _ctx: &mut Context,
    ConditionMask: u64,
    TypeMask: u32,
    Condition: u32,
) -> u64 {
    let mut mask = ConditionMask;
    for bit in 0..8 {
        if TypeMask & (1 << bit) != 0 {
            mask |= ((Condition & 7) as u64) << (3 * bit);
        }
    }
    mask
}

/// VerifyVersionInfoA/W: the version GetVersionEx reports compared with an OSVERSIONINFOEX
/// (verify_version_wine.rs). dwlConditionMask is a DWORDLONG: 8 bytes of stack. The A and W
/// structures differ only in szCSDVersion's size (128 bytes or 256), which isn't compared.
// Wine: dlls/kernel32/version.c VerifyVersionInfoA copies the fields into an OSVERSIONINFOEXW
// and calls VerifyVersionInfoW, which compares with GetVersionExW's answer; a bad pointer
// faults (guest::bad_pointer).
fn verify_version_info(
    ctx: &mut Context,
    info: u32,
    csd_bytes: u32,
    type_mask: u32,
    cond: u64,
    name: &str,
) -> bool {
    // A zero type or condition mask fails before the structure is read (Wine: RtlVerifyVersionInfo
    // checks them first, ERROR_BAD_ARGUMENTS), so a NULL structure with them doesn't fault.
    if type_mask == 0 || cond == 0 {
        super::set_last_error(160); // ERROR_BAD_ARGUMENTS
        return false;
    }
    // After the size, four DWORDs and szCSDVersion: wServicePackMajor/Minor, wSuiteMask,
    // wProductType.
    let tail = 20usize.saturating_add(csd_bytes as usize);
    let Some(b) = crate::guest::bytes(&ctx.memory, info, tail.saturating_add(7)) else {
        crate::guest::bad_pointer(name, info);
        return false;
    };
    let field = |off: usize, n: usize| -> u32 {
        b.get(off..).and_then(|x| x.get(..n)).map_or(0, |x| {
            x.iter().rev().fold(0, |v, &byte| v << 8 | byte as u32)
        })
    };
    let wanted = super::verify_version_wine::Wanted {
        major: field(4, 4),
        minor: field(8, 4),
        build: field(12, 4),
        platform: field(16, 4),
        sp_major: field(tail, 2) as u16,
        sp_minor: field(tail.saturating_add(2), 2) as u16,
        suite: field(tail.saturating_add(4), 2) as u16,
        product: field(tail.saturating_add(6), 1) as u8,
    };
    let ver = super::osversion::reported(super::osversion::pe_os_version(ctx));
    match super::verify_version_wine::verify(&ver, &wanted, type_mask, cond) {
        Ok(()) => true,
        Err(e) => {
            super::set_last_error(e);
            false
        }
    }
}

// Wine: dlls/kernel32/version.c VerifyVersionInfoA
#[win32_derive::dllexport]
pub fn VerifyVersionInfoA(
    ctx: &mut Context,
    lpVersionInformation: u32,
    dwTypeMask: u32,
    dwlConditionMask: u64,
) -> bool {
    verify_version_info(
        ctx,
        lpVersionInformation,
        128,
        dwTypeMask,
        dwlConditionMask,
        "VerifyVersionInfoA",
    )
}

// Wine: dlls/kernel32/version.c VerifyVersionInfoW
#[win32_derive::dllexport]
pub fn VerifyVersionInfoW(
    ctx: &mut Context,
    lpVersionInformation: u32,
    dwTypeMask: u32,
    dwlConditionMask: u64,
) -> bool {
    verify_version_info(
        ctx,
        lpVersionInformation,
        256,
        dwTypeMask,
        dwlConditionMask,
        "VerifyVersionInfoW",
    )
}

/// RtlAddFunctionTable: the table isn't kept (no x64 unwinding walks it here), reported
/// (issue 1083).
// Wine: dlls/ntdll/unwind.c RtlAddFunctionTable
#[win32_derive::dllexport]
pub fn RtlAddFunctionTable(
    _ctx: &mut Context,
    FunctionTable: u32,
    EntryCount: u32,
    BaseAddress: u32,
) -> bool {
    crate::faked::faked!(
        "kernel32",
        "RtlAddFunctionTable: the function table isn't kept (no unwinding through it)"
    );
    true
}

#[win32_derive::dllexport(stub)]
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

#[cfg(test)]
mod tests {
    use crate::test_util::{STACK, context, push_call};

    /// VerSetConditionMask takes a ULONGLONG and two DWORDs (16 bytes of arguments, which it
    /// pops) and returns the 64-bit mask in edx:eax.
    #[test]
    fn ver_set_condition_mask_stack_and_result() {
        let mut ctx = context();
        // VER_MAJORVERSION (2) | VER_SERVICEPACKMAJOR (0x20) with VER_GREATER_EQUAL (3), onto a
        // mask that already has bits in its high half.
        push_call(&mut ctx, &[0x8, 0x1, 0x22, 3]);
        super::VerSetConditionMask_stdcall(&mut ctx);
        assert_eq!(ctx.cpu.regs.esp, STACK);
        let mask = (ctx.cpu.regs.edx as u64) << 32 | ctx.cpu.regs.eax as u64;
        assert_eq!(mask, 0x1_0000_0008 | 3 << 3 | 3 << 15);
    }

    /// VerifyVersionInfoA's DWORDLONG condition mask: 16 bytes of arguments.
    #[test]
    fn verify_version_info_a_pops_16_bytes() {
        let mut ctx = context();
        push_call(&mut ctx, &[0x2000, 0x3, 0x18, 0]);
        super::VerifyVersionInfoA_stdcall(&mut ctx);
        assert_eq!(ctx.cpu.regs.esp, STACK);
        assert_eq!(ctx.cpu.regs.eax, 1);
    }

    /// VirtualQuery as Wine's ntdll/unix/virtual.c get_basic_memory_info: a buffer shorter than
    /// MEMORY_BASIC_INFORMATION (28 bytes in 32-bit code) is 0 with ERROR_BAD_LENGTH
    /// (STATUS_INFO_LENGTH_MISMATCH, ntdll/error.h); one running past the guest memory fails
    /// with ERROR_NOACCESS instead of slicing past it; a whole one gets the 28 bytes.
    #[test]
    fn virtual_query_lengths() {
        let mut ctx = context();
        crate::kernel32::set_last_error(0);
        assert_eq!(super::VirtualQuery(&mut ctx, 0x40_1234, 0x2000, 27), 0);
        assert_eq!(crate::kernel32::last_error(), 24);
        let end = ctx.memory.bytes.len() as u32;
        assert_eq!(super::VirtualQuery(&mut ctx, 0x40_1234, end - 8, 28), 0);
        assert_eq!(crate::kernel32::last_error(), 998);
        assert_eq!(super::VirtualQuery(&mut ctx, 0x40_1234, 0x2000, 28), 28);
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0x40_1000); // BaseAddress
    }
}
