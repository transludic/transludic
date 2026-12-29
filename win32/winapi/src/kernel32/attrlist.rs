// provenance-file: wine-informed dlls/kernelbase/process.c
//! Process and thread attribute lists (STARTUPINFOEX.lpAttributeList): the list a program
//! builds with InitializeProcThreadAttributeList and UpdateProcThreadAttribute, and what
//! CreateProcess with EXTENDED_STARTUPINFO_PRESENT does with it.
//!
//! The list is the caller's memory, laid out as Wine's struct _PROC_THREAD_ATTRIBUTE_LIST,
//! which Wine's tests check field by field (dlls/kernel32/tests/process.c
//! test_ProcThreadAttributeList, whose DWORD_PTR, SIZE_T and pointer fields have the caller's
//! width): in a 32-bit process
//!   +0 mask (one bit per attribute number in the list), +4 size (the slots), +8 count (used),
//!   +12 pad, +16 unk (DWORD_PTR), +20 the entries, each { attr, size, value } (12 bytes).
//! In a 64-bit one unk is 8 bytes, the entries start at +24 and each is 24 bytes: 48, 72 and 96
//! bytes for 1, 2 and 3 slots (testdata/heap_info64.w64.wine.txt, "attribute list of N").
//! CreateProcess checks a PROC_THREAD_ATTRIBUTE_PARENT_PROCESS handle as Wine's does; every
//! other attribute is logged as ignored (faked!): a child here starts as the caller's child,
//! inherits no handles, joins no job and gets no pseudo console from the list.

use runtime::Context;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_BAD_LENGTH: u32 = 24;
const ERROR_GEN_FAILURE: u32 = 31;
const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_OBJECT_NAME_EXISTS: u32 = 698;

/// The header before the entries, and one entry, in a 32-bit and in a 64-bit process.
const HEADER: u32 = 20;
const ENTRY: u32 = 12;
const HEADER64: u32 = 24;
const ENTRY64: u32 = 24;

// Wine: include/winbase.h PROC_THREAD_ATTRIBUTE_* (the number | THREAD 0x10000 | INPUT 0x20000
// | ADDITIVE 0x40000).
const PROC_THREAD_ATTRIBUTE_NUMBER: u32 = 0xffff;
pub(super) const PARENT_PROCESS: u32 = 0x0002_0000;
const EXTENDED_FLAGS: u32 = 0x0006_0001;
const HANDLE_LIST: u32 = 0x0002_0002;
const GROUP_AFFINITY: u32 = 0x0003_0003;
const IDEAL_PROCESSOR: u32 = 0x0003_0005;
const MITIGATION_POLICY: u32 = 0x0002_0007;
const JOB_LIST: u32 = 0x0002_000d;
const CHILD_PROCESS_POLICY: u32 = 0x0002_000e;
const DESKTOP_APP_POLICY: u32 = 0x0002_0012;
const PSEUDOCONSOLE: u32 = 0x0002_0016;
const MACHINE_TYPE: u32 = 0x0002_0019;

/// FIELD_OFFSET(struct _PROC_THREAD_ATTRIBUTE_LIST, attrs[count]) for a caller of this width
/// (`long`: 64-bit), in a 32-bit number: it wraps, as a 32-bit program's SIZE_T does.
fn needed(count: u32, long: bool) -> u32 {
    let (header, entry) = if long {
        (HEADER64, ENTRY64)
    } else {
        (HEADER, ENTRY)
    };
    header.wrapping_add(count.wrapping_mul(entry))
}

/// `v` (little-endian) into `buf` at `at`; nothing past its end.
fn put(buf: &mut [u8], at: usize, v: u32) {
    if let Some(dst) = buf.get_mut(at..at.saturating_add(4)) {
        for (d, b) in dst.iter_mut().zip(v.to_le_bytes()) {
            *d = b;
        }
    }
}

// provenance: wine-informed dlls/kernelbase/process.c InitializeProcThreadAttributeList
/// InitializeProcThreadAttributeList: *lpSize (a SIZE_T, 8 bytes for a 64-bit caller) is set to the bytes a list of dwAttributeCount
/// slots takes, always; with a list at least that long, the list is emptied (mask, count and
/// unk 0, size the slots) and TRUE; else ERROR_INSUFFICIENT_BUFFER. dwFlags is ignored, as
/// Wine does.
// Wine: dlls/kernelbase/process.c InitializeProcThreadAttributeList
#[win32_derive::dllexport]
pub fn InitializeProcThreadAttributeList(
    ctx: &mut Context,
    lpAttributeList: u32,
    dwAttributeCount: u32,
    dwFlags: u32,
    lpSize: u32,
) -> bool {
    let _ = dwFlags;
    let long = ctx.cpu.long_mode();
    let need = if long {
        // Not wrapped: the SIZE_T holds it.
        u64::from(HEADER64)
            .saturating_add(u64::from(dwAttributeCount).saturating_mul(u64::from(ENTRY64)))
    } else {
        u64::from(needed(dwAttributeCount, false))
    };
    let have = crate::guest::read_ptr(ctx, lpSize).unwrap_or(0);
    let ok = lpAttributeList != 0 && have >= need;
    if ok {
        let mut header = [0u8; HEADER64 as usize];
        put(&mut header, 4, dwAttributeCount);
        // pad (+12) is left as it was: Wine doesn't write it (the test's expect_list keeps
        // its 0xcc fill there).
        let mask_size_count = &header[0..12];
        let unk = header.get(16..if long { 24 } else { 20 }).unwrap_or(&[]);
        let wrote = crate::guest::write_user(&mut ctx.memory, lpAttributeList, mask_size_count)
            && crate::guest::write_user(&mut ctx.memory, lpAttributeList.wrapping_add(16), unk);
        if !wrote {
            crate::guest::bad_pointer("InitializeProcThreadAttributeList", lpAttributeList);
        }
    } else {
        crate::last_error::set_last_error(ERROR_INSUFFICIENT_BUFFER);
    }
    if !crate::guest::write_ptr(ctx, lpSize, need) {
        crate::guest::bad_pointer("InitializeProcThreadAttributeList", lpSize);
    }
    ok
}

/// The size an attribute's value must have (validate_proc_thread_attribute), by the caller's
/// width: HANDLE and HPCON a pointer's; ULONG, DWORD and PROCESSOR_NUMBER 4; GROUP_AFFINITY 12,
/// or 16 with its 8-byte KAFFINITY (mingw's winnt.h); USHORT 2. An attribute Wine doesn't know
/// is ERROR_NOT_SUPPORTED.
// Wine: dlls/kernelbase/process.c validate_proc_thread_attribute
fn validate(attr: u32, size: u64, pointer: u64) -> u32 {
    let ok = match attr {
        PARENT_PROCESS | PSEUDOCONSOLE => size == pointer,
        EXTENDED_FLAGS | IDEAL_PROCESSOR | DESKTOP_APP_POLICY => size == 4,
        // (`pointer` is 4 or 8, a power of two.)
        HANDLE_LIST | JOB_LIST => size & pointer.wrapping_sub(1) == 0,
        CHILD_PROCESS_POLICY => size == 4 || size == 8,
        MITIGATION_POLICY => size == 4 || size == 8 || size == 16,
        MACHINE_TYPE => size == 2,
        GROUP_AFFINITY => size == if pointer == 8 { 16 } else { 12 },
        _ => {
            log::warn!(
                "UpdateProcThreadAttribute: attribute {attr:#x} isn't one Wine handles: ERROR_NOT_SUPPORTED"
            );
            return ERROR_NOT_SUPPORTED;
        }
    };
    if ok { 0 } else { ERROR_BAD_LENGTH }
}

// provenance: wine-informed dlls/kernelbase/process.c UpdateProcThreadAttribute
/// UpdateProcThreadAttribute: appends { Attribute, cbSize, lpValue } to the list (the value
/// pointer itself, not a copy). A full list is ERROR_GEN_FAILURE; a size the attribute can't
/// have ERROR_BAD_LENGTH; an unknown attribute ERROR_NOT_SUPPORTED; an attribute number
/// already in the list ERROR_OBJECT_NAME_EXISTS. dwFlags, lpPreviousValue and lpReturnSize
/// are ignored, as Wine does.
// Wine: dlls/kernelbase/process.c UpdateProcThreadAttribute
#[win32_derive::dllexport]
pub fn UpdateProcThreadAttribute(
    ctx: &mut Context,
    lpAttributeList: u32,
    dwFlags: u32,
    Attribute: u32,
    lpValue: u32,
    cbSize: crate::Uptr,
    lpPreviousValue: u32,
    lpReturnSize: u32,
) -> bool {
    let _ = (dwFlags, lpPreviousValue, lpReturnSize);
    let list = lpAttributeList;
    let mask = ctx.memory.read::<u32>(list);
    let slots = ctx.memory.read::<u32>(list.wrapping_add(4));
    let count = ctx.memory.read::<u32>(list.wrapping_add(8));
    if count >= slots {
        crate::last_error::set_last_error(ERROR_GEN_FAILURE);
        return false;
    }
    let pointer = u64::from(crate::guest::ptr_size(ctx));
    let err = validate(Attribute, cbSize.0, pointer);
    // A value of 4 GB or more is no list guest memory holds: refused.
    let (err, cbSize) = match u32::try_from(cbSize.0) {
        Ok(size) => (err, size),
        Err(_) => (if err != 0 { err } else { ERROR_BAD_LENGTH }, 0),
    };
    if err != 0 {
        crate::last_error::set_last_error(err);
        return false;
    }
    // validate let only attribute numbers below 32 through.
    let bit = 1u32
        .checked_shl(Attribute & PROC_THREAD_ATTRIBUTE_NUMBER)
        .unwrap_or(0);
    if mask & bit != 0 {
        crate::last_error::set_last_error(ERROR_OBJECT_NAME_EXISTS);
        return false;
    }
    let long = ctx.cpu.long_mode();
    let entry = list.wrapping_add(needed(count, long));
    // attr, size and value, each of the caller's width (the upper halves stay 0).
    let step = if long { 8 } else { 4 };
    let mut e = [0u8; ENTRY64 as usize];
    put(&mut e, 0, Attribute);
    put(&mut e, step, cbSize);
    put(&mut e, step.saturating_mul(2), lpValue);
    let e = e.get(..step.saturating_mul(3)).unwrap_or(&[]);
    let head = (mask | bit).to_le_bytes();
    let wrote = crate::guest::write_user(&mut ctx.memory, list, &head)
        && crate::guest::write_user(&mut ctx.memory, entry, e)
        && crate::guest::write_user(
            &mut ctx.memory,
            list.wrapping_add(8),
            &count.wrapping_add(1).to_le_bytes(),
        );
    if !wrote {
        crate::guest::bad_pointer("UpdateProcThreadAttribute", list);
        return false;
    }
    true
}

// provenance: wine-informed dlls/kernelbase/process.c DeleteProcThreadAttributeList
/// DeleteProcThreadAttributeList: nothing to release (the list holds no references), as Wine.
// Wine: dlls/kernelbase/process.c DeleteProcThreadAttributeList
#[win32_derive::dllexport]
pub fn DeleteProcThreadAttributeList(ctx: &mut Context, lpAttributeList: u32) {
    let _ = (ctx, lpAttributeList);
}

const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
/// STARTUPINFOEX.lpAttributeList, after the STARTUPINFO: 68 bytes, 104 in a 64-bit program.
const STARTUPINFOEX_ATTRIBUTE_LIST: u32 = 68;
const STARTUPINFOEX_ATTRIBUTE_LIST64: u32 = 104;

/// CreateProcess's look at STARTUPINFOEX's attribute list (with EXTENDED_STARTUPINFO_PRESENT):
/// a PROC_THREAD_ATTRIBUTE_PARENT_PROCESS handle that is NULL or isn't a process fails the
/// call with ERROR_INVALID_HANDLE; the rest is logged as ignored (module notes).
// Wine: dlls/kernelbase/process.c CreateProcessInternalW (attrs from STARTUPINFOEXW),
// create_nt_process (PROC_THREAD_ATTRIBUTE_PARENT_PROCESS: NULL is STATUS_INVALID_HANDLE; the
// server's new_process opens the handle as a process: STATUS_INVALID_HANDLE otherwise)
pub(super) fn check_extended(ctx: &Context, flags: u32, startup: u32) -> Result<(), u32> {
    if flags & EXTENDED_STARTUPINFO_PRESENT == 0 || startup == 0 {
        return Ok(());
    }
    let at = if ctx.cpu.long_mode() {
        STARTUPINFOEX_ATTRIBUTE_LIST64
    } else {
        STARTUPINFOEX_ATTRIBUTE_LIST
    };
    let list = ctx.memory.read::<u32>(startup.wrapping_add(at));
    if list == 0 {
        return Ok(());
    }
    // count is at most the slots InitializeProcThreadAttributeList made (and a list of more
    // than 256 is no list a program built).
    let slots = ctx.memory.read::<u32>(list.wrapping_add(4));
    let count = ctx
        .memory
        .read::<u32>(list.wrapping_add(8))
        .min(slots)
        .min(256);
    let long = ctx.cpu.long_mode();
    let value_at = if long { 16 } else { 8 };
    for i in 0..count {
        let entry = list.wrapping_add(needed(i, long));
        let attr = ctx.memory.read::<u32>(entry);
        let value = ctx.memory.read::<u32>(entry.wrapping_add(value_at));
        if attr == PARENT_PROCESS {
            let parent = ctx.memory.read::<u32>(value);
            let is_process = super::selfproc::is_current(parent)
                || super::child::child_of(parent, false).is_some();
            if !is_process {
                return Err(ERROR_INVALID_HANDLE);
            }
            crate::faked::faked!(
                "kernel32",
                "CreateProcess: PROC_THREAD_ATTRIBUTE_PARENT_PROCESS is checked, not used (the child's parent is the caller)"
            );
        } else {
            crate::faked::faked!(
                "kernel32",
                "CreateProcess: STARTUPINFOEX attributes other than the parent process (handle list, job list, pseudo console, machine type...) are ignored"
            );
        }
    }
    Ok(())
}
