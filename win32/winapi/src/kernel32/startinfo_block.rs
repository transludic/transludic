// provenance-file: wine-informed dlls/msvcrt/file.c; dlls/kernelbase/process.c; dlls/ntdll/env.c; dlls/ntdll/unix/env.c
//! The C runtime's block of inherited descriptors (STARTUPINFO.lpReserved2, cbReserved2 bytes)
//! on its way from a CreateProcess to the child (startinfo.rs, issue 2737).
//!
//! Its layout (Wine: dlls/msvcrt/file.c msvcrt_create_io_inherit_block): a 32-bit count, that
//! many flag bytes (0x01 open, 0x08 pipe, 0x40 device, 0x80 text), then that many handles of
//! the pointer's size (8 bytes in a 64-bit program's block; w64_review1_wine_probe.txt). The
//! width is that of the program reading the block: the parent's when CreateProcess takes it,
//! the child's when its runtime starts. A parent's _spawn*, system() and _popen build one for every CreateProcess; the
//! child's C runtime reads it at its start, through GetStartupInfo, and opens descriptor i on
//! handle i.
//!
//! What a runtime's start does with a block, which decides what is safe here:
//! - Wine's (dlls/msvcrt/file.c msvcrt_init_io) takes at most (cbReserved2 - 4) / 5 descriptors
//!   and at most 2048. It takes descriptor i only if it is flagged open and GetFileType of its
//!   handle isn't FILE_TYPE_UNKNOWN. 0, 1 and 2, when not taken, are opened on GetStdHandle.
//! - Microsoft's (the VC 7.1 static runtime, run as the child under Wine 12 with hand-made
//!   blocks whose handles named nothing) does the same, with two differences: a descriptor
//!   flagged open and pipe is taken without asking GetFileType, and the count isn't bounded by
//!   cbReserved2: it reads handles past the block's end.
//!
//! On Windows the block's handles are inherited: the same values name the same files in the
//! child. Here a child shares no handles with its parent (child.rs), and every process numbers
//! its objects from the same start, so a value from the parent's block would become one of the
//! child's own objects after a few of its CreateFile calls. A runtime that had taken the value
//! would then write the program's output into that file (issue 2736). So `adopt` keeps every
//! handle value the block names out of the child's handle table for good (Handles::never_issue),
//! and the child sees what Windows shows a child that did not inherit the handle: GetFileType
//! is FILE_TYPE_UNKNOWN with ERROR_INVALID_HANDLE, so 0, 1 and 2 are opened on GetStdHandle and
//! other descriptors stay closed; a pipe's descriptor, which a Microsoft runtime takes unchecked,
//! fails its reads and writes with ERROR_INVALID_HANDLE. That holds at the child's start and
//! after any number of its own opens. The console's handles (file.rs CONSOLE_HANDLES) are the
//! same three numbers in every process: descriptors on those work in the child.
//!
//! NOT handled (faked! in `read`): the handles aren't inherited, so a child's output that
//! Windows sends to its parent's file or pipe goes to the child's own standard handles, or
//! nowhere (a pipe's descriptor in a Microsoft runtime).

use crate::kernel32::lock;
use runtime::Context;

/// The most descriptors a C runtime's start takes from a block (Wine: dlls/msvcrt/file.c
/// MSVCRT_MAX_FILES).
const MAX_FDS: u32 = 2048;
/// The longest block (cbReserved2 is a WORD), and so the highest count whose flag bytes a block
/// can hold.
const MAX_BLOCK: usize = 0xffff;
/// A descriptor's flag byte: open (Wine: dlls/msvcrt/file.c WX_OPEN).
const FOPEN: u8 = 0x01;
const INVALID_HANDLE_VALUE: u32 = u32::MAX;
/// The C runtimes' handle of a descriptor without a console (Wine: dlls/msvcrt/file.c
/// MSVCRT_NO_CONSOLE).
const NO_CONSOLE: u32 = -2i32 as u32;
/// The token of no block.
const NONE: &str = "-";
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The 32-bit value at `at` in `block`, the bytes of it past the block's end read as zeros; None
/// if it starts at or past the end.
fn u32_at(block: &[u8], at: usize) -> Option<u32> {
    let tail = block.get(at..)?;
    if tail.is_empty() {
        return None;
    }
    let mut bytes = [0u8; 4];
    for (dst, src) in bytes.iter_mut().zip(tail) {
        *dst = *src;
    }
    Some(u32::from_le_bytes(bytes))
}

/// The count a block claims: its first four bytes.
fn count(block: &[u8]) -> u32 {
    u32_at(block, 0).unwrap_or(0)
}

/// (flags, handle) of each descriptor a runtime's start can take from `block` whose handle
/// starts inside the block: descriptor i's flags are the byte at 4 + i, its handle the `width`
/// bytes at 4 + count + width * i (cut short by the block's end, the rest reads as zeros). Of
/// an 8-byte handle the low half is taken: handles are 32-bit numbers here.
// provenance: wine-informed dlls/msvcrt/file.c msvcrt_create_io_inherit_block
// Wine: dlls/msvcrt/file.c msvcrt_create_io_inherit_block (the layout), msvcrt_init_io (at most
// MSVCRT_MAX_FILES descriptors)
fn descriptors(block: &[u8], width: usize) -> Vec<(u8, u32)> {
    let count = count(block);
    let Ok(handles_at) = usize::try_from(count).map(|n| n.saturating_add(4)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for i in 0..usize::try_from(count.min(MAX_FDS)).unwrap_or(0) {
        let Some(handle) = u32_at(block, handles_at.saturating_add(i.saturating_mul(width))) else {
            break;
        };
        let flags = block.get(i.saturating_add(4)).copied().unwrap_or(0);
        out.push((flags, handle));
    }
    out
}

/// Whether handle value `h` means in a child what it means in its parent: the values that are
/// never an object's, and the console's handles.
fn same_in_a_child(h: u32) -> bool {
    h == 0
        || h == INVALID_HANDLE_VALUE
        || h == NO_CONSOLE
        || super::file::CONSOLE_HANDLES.contains(&h)
}

/// The block a CreateProcess whose STARTUPINFO has `cb` in cbReserved2 and `block` in
/// lpReserved2 passes to its child: those bytes as they are, with or without bInheritHandles.
/// None without one (a cbReserved2 of 0, whatever the pointer), or when the bytes can't be read
/// (logged).
// provenance: wine-informed dlls/kernelbase/process.c create_process_params
// Wine: dlls/kernelbase/process.c create_process_params (runtimeW: Buffer lpReserved2, Length and
// MaximumLength cbReserved2, whatever bInheritHandles and dwFlags are); dlls/ntdll/env.c
// append_unicode_string (a MaximumLength of 0 copies nothing and leaves Buffer NULL; else Length
// bytes are copied: an lpReserved2 that can't be read faults in the parent)
pub(super) fn read(ctx: &Context, cb: u16, block: u32) -> Option<Vec<u8>> {
    if cb == 0 {
        return None;
    }
    let Some(bytes) = crate::guest::user_bytes(&ctx.memory, block, usize::from(cb)) else {
        log::warn!(
            "CreateProcess: STARTUPINFO.lpReserved2 {block:#x} can't be read for its cbReserved2 {cb:#x} bytes; the child gets no block"
        );
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateProcess STARTUPINFO.lpReserved2 that can't be read for cbReserved2 bytes: the child is started without the block (Wine faults in the parent, copying it)"
        );
        return None;
    };
    let bytes = bytes.to_vec();
    if descriptors(&bytes, crate::guest::ptr_size(ctx) as usize)
        .iter()
        .any(|&(flags, h)| flags & FOPEN != 0 && !same_in_a_child(h))
    {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateProcess STARTUPINFO.lpReserved2: the handles in the C runtime's block of inherited descriptors aren't inherited (a child shares no handles); the child gets the block as it is and those values stay invalid handles there, so its C runtime opens 0, 1 and 2 on its own standard handles and output meant for the parent's file or pipe doesn't reach it"
        );
    }
    Some(bytes)
}

/// The token of `block` in the child's startup information: unpadded base64, `-` for none.
pub(super) fn token(block: Option<&[u8]>) -> String {
    let Some(block) = block.filter(|b| !b.is_empty()) else {
        return NONE.into();
    };
    let mut out = String::with_capacity(token_len(block.len()));
    for chunk in block.chunks(3) {
        let mut n = 0u32;
        for i in 0..3 {
            n = n << 8 | u32::from(chunk.get(i).copied().unwrap_or(0));
        }
        // One character more than the chunk has bytes.
        for shift in [18u32, 12, 6, 0]
            .into_iter()
            .take(chunk.len().saturating_add(1))
        {
            let digit = usize::try_from(n >> shift & 63).unwrap_or(0);
            out.push(BASE64.get(digit).map_or('A', |&c| char::from(c)));
        }
    }
    out
}

/// The length of `token` for a block of `len` bytes (not none).
fn token_len(len: usize) -> usize {
    // 4 characters for every 3 bytes, and one more than the bytes left over.
    let whole = len.checked_div(3).unwrap_or(0).saturating_mul(4);
    match len.checked_rem(3).unwrap_or(0) {
        0 => whole,
        rest => whole.saturating_add(rest).saturating_add(1),
    }
}

/// The value of a base64 character.
fn digit(c: u8) -> Option<u32> {
    let at = match c {
        b'A'..=b'Z' => c.checked_sub(b'A')?,
        b'a'..=b'z' => c.checked_sub(b'a')?.checked_add(26)?,
        b'0'..=b'9' => c.checked_sub(b'0')?.checked_add(52)?,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    };
    Some(u32::from(at))
}

/// The block of token `t`: Some(None) for none, None if `t` isn't a token (or holds more than
/// cbReserved2 can say).
pub(super) fn parse_token(t: &str) -> Option<Option<Vec<u8>>> {
    if t == NONE {
        return Some(None);
    }
    let mut out = Vec::with_capacity(t.len());
    for chunk in t.as_bytes().chunks(4) {
        // 2, 3 or 4 characters hold 1, 2 or 3 bytes.
        let bytes = chunk.len().checked_sub(1).filter(|&n| n != 0)?;
        let mut n = 0u32;
        for i in 0..4 {
            n = n << 6 | chunk.get(i).map_or(Some(0), |&c| digit(c))?;
        }
        out.extend(n.to_be_bytes().into_iter().skip(1).take(bytes));
    }
    (!out.is_empty() && out.len() <= MAX_BLOCK).then_some(Some(out))
}

/// Keeps `handles`, values this process's parent told it of and it has no objects for, out of
/// its handle table for good: they stay invalid handles instead of coming to name some object
/// this process makes later (the module's comment). For the handles in the C runtime's block and
/// for the standard handles a child keeps from its parent (startinfo.rs seed). Values that mean
/// the same in a child are left alone.
pub(super) fn keep_out(handles: impl IntoIterator<Item = u32>) {
    let handles: Vec<u32> = handles
        .into_iter()
        .filter(|&h| !same_in_a_child(h))
        .collect();
    if handles.is_empty() {
        return;
    }
    let mut state = lock();
    let live: Vec<u32> = handles
        .into_iter()
        .filter(|&h| !state.objects.never_issue(crate::HANDLE::from_raw(h)))
        .collect();
    drop(state);
    for h in live {
        // Only an object made before any of the program's code ran (the first thread's): never
        // a file or a pipe, so GetFileType still says FILE_TYPE_UNKNOWN.
        log::warn!(
            "{}: handle {h:#x} from the parent is an object of this process already",
            super::startinfo::VAR
        );
    }
}

/// In the child, at its start: `block` (its parent's, from VAR) copied to the process heap, and
/// every handle value it names kept out of this process's handle table (the module's comment).
/// Returns what GetStartupInfo reports as cbReserved2 and lpReserved2; (0, NULL) if the heap
/// can't hold it (logged).
///
/// The copy is followed by zeros up to the end of what its count claims (4 + count flag bytes +
/// count handles): a Microsoft runtime trusts the count, and reads a handle the block is too
/// short for as 0, never an object's, instead of as what the heap holds there. (A count no
/// block can hold the flag bytes of gets no such padding: that runtime reads the heap past the
/// copy, as on Windows it reads what follows its parameters.)
// provenance: wine-informed dlls/ntdll/unix/env.c
// Wine: dlls/ntdll/unix/env.c (the child's RuntimeInfo: "runtime info isn't a real string", its
// Length and MaximumLength are the parent's byte count and its bytes are copied as they are)
pub(super) fn adopt(ctx: &mut Context, block: &[u8]) -> (u16, u32) {
    let cb = match u16::try_from(block.len()) {
        Ok(cb) if cb != 0 => cb,
        _ => return (0, 0),
    };
    let width = crate::guest::ptr_size(ctx) as usize;
    let claimed = match usize::try_from(count(block)) {
        Ok(n) if n <= MAX_BLOCK => {
            let handles = n.min(MAX_FDS as usize).saturating_mul(width);
            n.saturating_add(4).saturating_add(handles)
        }
        _ => 0,
    };
    let mut image = block.to_vec();
    // Zeros after it, so that a handle the block's end cuts short reads as the bytes that are
    // there and zeros (what `descriptors` reads), not as what the heap holds next.
    let tail = width.saturating_sub(1);
    image.resize(block.len().max(claimed).saturating_add(tail), 0);
    let addr = u32::try_from(image.len())
        .ok()
        .and_then(|len| lock().process_heap.try_alloc(&mut ctx.memory, len))
        .filter(|&addr| crate::guest::write_bytes(&mut ctx.memory, addr, &image));
    let Some(addr) = addr else {
        log::error!(
            "{}: no heap for the C runtime's block of inherited descriptors ({} bytes); GetStartupInfo reports none",
            super::startinfo::VAR,
            image.len()
        );
        return (0, 0);
    };
    keep_out(descriptors(block, width).into_iter().map(|(_, h)| h));
    (cb, addr)
}
