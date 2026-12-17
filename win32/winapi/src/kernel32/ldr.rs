// provenance: wine-informed include/winternl.h PEB_LDR_DATA, LDR_DATA_TABLE_ENTRY (32-bit layout: ABI facts)
//! PEB->LdrData: the loader's module lists (PEB_LDR_DATA with one LDR_DATA_TABLE_ENTRY per
//! module), as programs and Wine's tests walk them (kernel32 tests loader.c check_tls_index).
//! Listed: the exe and the image files LoadLibrary maps (image_file.rs). Builtin DLLs have
//! synthetic handles with no image behind them and aren't listed. Entries come from the process
//! heap, as Windows' loader allocates them. InLoadOrder and InMemoryOrder hold every module;
//! InInitializationOrder only DLLs whose initialization ran, which none here does (an image file
//! has no code that runs; the exe isn't in it on Windows).

use runtime::Memory;

use crate::{guest, heap::Heap};

/// sizeof(PEB_LDR_DATA), 32-bit.
pub const LDR_DATA_SIZE: u32 = 0x30;
/// PEB_LDR_DATA's list heads.
const IN_LOAD_ORDER: u32 = 0x0c;
const IN_MEMORY_ORDER: u32 = 0x14;
const IN_INIT_ORDER: u32 = 0x1c;
/// LDR_DATA_TABLE_ENTRY, 32-bit: InLoadOrderLinks 0, InMemoryOrderLinks 8,
/// InInitializationOrderLinks 0x10, DllBase 0x18, EntryPoint 0x1c, SizeOfImage 0x20,
/// FullDllName 0x24, BaseDllName 0x2c, Flags 0x34, LoadCount 0x38, TlsIndex 0x3a (the rest
/// zero). Its name (UTF-16, NUL-terminated) follows it.
const ENTRY_SIZE: u32 = 0xa0;
const MEMORY_LINKS: u32 = 0x08;
const INIT_LINKS: u32 = 0x10;
const DLL_BASE: u32 = 0x18;
const HASH_LINKS: u32 = 0x3c;
/// LDR_DATA_TABLE_ENTRY.TlsIndex (a SHORT): -1 for a module with a TLS slot.
pub const TLS_INDEX: u32 = 0x3a;
/// LDR_IMAGE_IS_DLL (Wine winternl.h).
const IMAGE_IS_DLL: u32 = 0x4;
/// A walk of a list in guest memory (which the program can change) stops after this many.
const MAX_WALK: u32 = 0x1_0000;

fn r32(mem: &Memory, addr: u32) -> Option<u32> {
    Some(u32::from_le_bytes(
        guest::bytes(mem, addr, 4)?.try_into().ok()?,
    ))
}

fn w32(mem: &mut Memory, addr: u32, v: u32) -> bool {
    guest::write_bytes(mem, addr, &v.to_le_bytes())
}

/// An empty list: its head links to itself.
fn init_list(mem: &mut Memory, head: u32) -> bool {
    w32(mem, head, head) && w32(mem, head.wrapping_add(4), head)
}

/// Link `link` in at the end of the list at `head`.
fn insert_tail(mem: &mut Memory, head: u32, link: u32) -> bool {
    // Every pointer it rewrites is checked first: a failed insert changes no list.
    let Some(last) = r32(mem, head.wrapping_add(4)) else {
        return false;
    };
    if r32(mem, last).is_none() {
        return false;
    }
    w32(mem, link, head)
        && w32(mem, link.wrapping_add(4), last)
        && w32(mem, last, link)
        && w32(mem, head.wrapping_add(4), link)
}

/// Unlink `link` from its list (a link to itself stays as it is).
fn unlink(mem: &mut Memory, link: u32) {
    let (Some(next), Some(prev)) = (r32(mem, link), r32(mem, link.wrapping_add(4))) else {
        return;
    };
    w32(mem, prev, next);
    w32(mem, next.wrapping_add(4), prev);
}

/// Set up an empty PEB_LDR_DATA at `ldr` (Length, Initialized, three empty lists).
pub fn init(mem: &mut Memory, ldr: u32) -> bool {
    guest::fill(mem, ldr, LDR_DATA_SIZE as usize, 0)
        && w32(mem, ldr, LDR_DATA_SIZE)
        && guest::write_bytes(mem, ldr.wrapping_add(4), &[1])
        && [IN_LOAD_ORDER, IN_MEMORY_ORDER, IN_INIT_ORDER]
            .iter()
            .all(|&h| init_list(mem, ldr.wrapping_add(h)))
}

/// A module to list.
pub struct Module<'a> {
    pub base: u32,
    pub size: u32,
    pub entry_point: u32,
    /// Its Windows full path.
    pub path: &'a str,
    pub dll: bool,
}

/// List `m` last in load (and memory) order: its entry, or None when there's no LdrData or the
/// heap is full.
pub fn add(mem: &mut Memory, heap: &Heap, ldr: u32, m: &Module) -> Option<u32> {
    if ldr == 0 {
        return None;
    }
    // A UNICODE_STRING's length is a u16 count of bytes.
    let name: Vec<u16> = m.path.encode_utf16().take(0x7ffe).collect();
    let name_bytes: Vec<u8> = name
        .iter()
        .chain(std::iter::once(&0u16))
        .flat_map(|c| c.to_le_bytes())
        .collect();
    let total = ENTRY_SIZE.checked_add(u32::try_from(name_bytes.len()).ok()?)?;
    let e = heap.try_alloc(mem, total)?;
    let full = e.wrapping_add(ENTRY_SIZE);
    // The base name: after the last separator.
    let start = name
        .iter()
        .rposition(|&c| c == u16::from(b'\\') || c == u16::from(b'/'))
        .map_or(0, |i| i.saturating_add(1));
    let full_len = name.len().saturating_mul(2) as u16;
    let base_len = name.len().saturating_sub(start).saturating_mul(2) as u16;
    let base_buf = full.wrapping_add(start.saturating_mul(2) as u32);
    let ok = guest::fill(mem, e, ENTRY_SIZE as usize, 0)
        && guest::write_bytes(mem, full, &name_bytes)
        && w32(mem, e.wrapping_add(DLL_BASE), m.base)
        && w32(mem, e.wrapping_add(0x1c), m.entry_point)
        && w32(mem, e.wrapping_add(0x20), m.size)
        && w32(
            mem,
            e.wrapping_add(0x24),
            u32::from(full_len) | u32::from(full_len.saturating_add(2)) << 16,
        )
        && w32(mem, e.wrapping_add(0x28), full)
        && w32(
            mem,
            e.wrapping_add(0x2c),
            u32::from(base_len) | u32::from(base_len.saturating_add(2)) << 16,
        )
        && w32(mem, e.wrapping_add(0x30), base_buf)
        && w32(mem, e.wrapping_add(0x34), if m.dll { IMAGE_IS_DLL } else { 0 })
        // LoadCount 1, TlsIndex 0 (no TLS set up: check_tls_index's "not initialized").
        && w32(mem, e.wrapping_add(0x38), 1)
        && init_list(mem, e.wrapping_add(INIT_LINKS))
        && init_list(mem, e.wrapping_add(HASH_LINKS));
    if !ok {
        log::error!("LdrData: entry {e:#x} for {} isn't guest memory", m.path);
        heap.free(mem, e);
        return None;
    }
    if !insert_tail(mem, ldr.wrapping_add(IN_LOAD_ORDER), e) {
        heap.free(mem, e);
        return None;
    }
    if !insert_tail(
        mem,
        ldr.wrapping_add(IN_MEMORY_ORDER),
        e.wrapping_add(MEMORY_LINKS),
    ) {
        unlink(mem, e);
        heap.free(mem, e);
        return None;
    }
    Some(e)
}

/// The entry of the module at `base`, walking the load-order list.
fn find(mem: &Memory, ldr: u32, base: u32) -> Option<u32> {
    let head = ldr.wrapping_add(IN_LOAD_ORDER);
    let mut link = r32(mem, head)?;
    for _ in 0..MAX_WALK {
        if link == head {
            return None;
        }
        if r32(mem, link.wrapping_add(DLL_BASE))? == base {
            return Some(link);
        }
        link = r32(mem, link)?;
    }
    None
}

/// Take the module at `base` off the lists and free its entry: whether it was listed.
pub fn remove(mem: &mut Memory, heap: &Heap, ldr: u32, base: u32) -> bool {
    if ldr == 0 {
        return false;
    }
    let Some(e) = find(mem, ldr, base) else {
        return false;
    };
    unlink(mem, e);
    unlink(mem, e.wrapping_add(MEMORY_LINKS));
    unlink(mem, e.wrapping_add(INIT_LINKS));
    heap.free(mem, e);
    true
}
