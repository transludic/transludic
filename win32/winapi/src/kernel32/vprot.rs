//! The page states and protections of VirtualAlloc's allocations, for VirtualQuery and
//! VirtualProtect. Guest memory itself is always readable, writable and executable here: this
//! only records what the program asked for, so that it reads back what Windows would report
//! (an allocation's own protection, a reserved page that isn't committed, the protection a
//! VirtualProtect replaced). Memory that VirtualAlloc didn't hand out (the image, heaps, stacks)
//! isn't tracked: VirtualQuery and VirtualProtect keep treating it as committed read/write/
//! execute pages.
// provenance: clean (behaviour: Microsoft's VirtualAlloc, VirtualProtect and VirtualQuery
// documentation; expected values: Wine 12 dlls/kernel32/tests/virtual.c test_VirtualProtect and
// test_VirtualAlloc_protection)

use std::collections::BTreeMap;
use std::sync::Mutex;

pub const MEM_COMMIT: u32 = 0x1000;
pub const MEM_RESERVE: u32 = 0x2000;
pub const MEM_PRIVATE: u32 = 0x2_0000;

const PAGE: u32 = 0x1000;

/// One VirtualAlloc reservation: the protection it was made with and each page's protection
/// (0: reserved, not committed).
struct Region {
    alloc_prot: u32,
    pages: Vec<u16>,
    /// A heap's first segment (HeapCreate's): its blocks may run on into the segment the heap
    /// grew next to it, so VirtualProtect clips a range there to the region (see protect).
    heap: bool,
}

/// Reservations by base address.
static REGIONS: Mutex<BTreeMap<u32, Region>> = Mutex::new(BTreeMap::new());

fn regions() -> crate::gil::lock_audit::RankedMutexGuard<BTreeMap<u32, Region>> {
    let audit = crate::gil::lock_audit::push(crate::gil::lock_audit::VPROT, "kernel32::vprot");
    crate::gil::lock_audit::RankedMutexGuard::new(
        REGIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        audit,
    )
}

/// Whether VirtualAlloc and VirtualProtect accept `prot` for private memory: exactly one of
/// PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE, PAGE_EXECUTE, PAGE_EXECUTE_READ and
/// PAGE_EXECUTE_READWRITE (the write-copy ones are for file mappings), with PAGE_GUARD,
/// PAGE_NOCACHE or PAGE_WRITECOMBINE. Anything else in the low byte: ERROR_INVALID_PARAMETER.
/// The bits above the low byte (PAGE_TARGETS_INVALID 0x40000000, ...) are not checked.
// Wine: dlls/ntdll/unix/virtual.c get_vprot_flags (switches on protect & 0xff only)
pub fn valid_protection(prot: u32) -> bool {
    matches!(prot & 0xff, 0x01 | 0x02 | 0x04 | 0x10 | 0x20 | 0x40)
}

/// Whether VirtualProtect accepts `prot` for mapped memory (the image): one base protection,
/// the write-copy ones included.
pub fn valid_mapped_protection(prot: u32) -> bool {
    valid_protection(prot) || matches!(prot & 0xff, 0x08 | 0x80)
}

/// The pages from `addr` (rounded down) through `addr + size` (rounded up), as page indexes
/// into the region at `base`: None if they run past `len` pages.
fn page_span(base: u32, len: usize, addr: u32, size: u32) -> Option<std::ops::Range<usize>> {
    let first = (addr.checked_sub(base)? >> 12) as usize;
    let end = u64::from(addr)
        .saturating_add(u64::from(size))
        .saturating_add(u64::from(PAGE - 1));
    let last = usize::try_from(end.checked_sub(u64::from(base))? >> 12).ok()?;
    (first < last && last <= len).then_some(first..last)
}

/// The region holding `addr`: its base.
fn region_of(r: &BTreeMap<u32, Region>, addr: u32) -> Option<u32> {
    let (&base, region) = r.range(..=addr).next_back()?;
    let len = u64::try_from(region.pages.len())
        .ok()?
        .checked_mul(u64::from(PAGE))?;
    (u64::from(addr) < u64::from(base).checked_add(len)?).then_some(base)
}

/// A new reservation at `base` of `size` bytes (whole pages), made with `prot`: committed too
/// unless `alloc_type` reserves without committing.
pub fn reserved(base: u32, size: u32, alloc_type: u32, prot: u32) {
    let n = (u64::from(size).saturating_add(u64::from(PAGE - 1)) >> 12) as usize;
    let commit = alloc_type & MEM_COMMIT != 0 || alloc_type & MEM_RESERVE == 0;
    let page = if commit { prot as u16 } else { 0 };
    regions().insert(
        base,
        Region {
            alloc_prot: prot,
            pages: vec![page; n],
            heap: false,
        },
    );
}

/// HeapCreate's first segment at `base`: `size` bytes committed with `prot`, as one allocation.
pub fn reserved_heap(base: u32, size: u32, prot: u32) {
    let n = (u64::from(size).saturating_add(u64::from(PAGE - 1)) >> 12) as usize;
    regions().insert(
        base,
        Region {
            alloc_prot: prot,
            pages: vec![prot as u16; n],
            heap: true,
        },
    );
}

/// VirtualAlloc(MEM_COMMIT) at `addr` inside a reservation: those pages are committed with
/// `prot`; a range running past the reservation commits nothing and is ERROR_INVALID_ADDRESS
/// (487). Outside one (memory VirtualAlloc didn't hand out): nothing to record.
// Wine: dlls/ntdll/unix/virtual.c NtAllocateVirtualMemory (a commit must lie in one view:
// STATUS_CONFLICTING_ADDRESSES otherwise)
pub fn commit(addr: u32, size: u32, prot: u32) -> Result<(), u32> {
    let mut r = regions();
    let Some(base) = region_of(&r, addr) else {
        return Ok(());
    };
    let Some(region) = r.get_mut(&base) else {
        return Ok(());
    };
    let span = page_span(base, region.pages.len(), addr, size.max(1));
    match span.and_then(|s| region.pages.get_mut(s)) {
        Some(pages) => {
            pages.fill(prot as u16);
            Ok(())
        }
        None => Err(487),
    }
}

/// VirtualFree(MEM_DECOMMIT): the pages go back to reserved; a size of 0 at the base
/// decommits the whole reservation, a size of 0 elsewhere is STATUS_FREE_VM_NOT_AT_BASE
/// (ERROR_INVALID_ADDRESS, 487) and changes nothing.
// Wine: dlls/ntdll/unix/virtual.c NtFreeVirtualMemory
pub fn decommit(addr: u32, size: u32) -> Result<(), u32> {
    let mut r = regions();
    let Some(base) = region_of(&r, addr) else {
        return Ok(());
    };
    let Some(region) = r.get_mut(&base) else {
        return Ok(());
    };
    let len = region.pages.len();
    let span = if size == 0 {
        if addr != base {
            return Err(487);
        }
        Some(0..len)
    } else {
        let span = page_span(base, len, addr, size);
        // Past the allocation's end: ERROR_INVALID_PARAMETER and nothing changes (testdata/
        // sizes_plain.wine.txt "NtFreeVirtualMemory decommit of 0x100000: 0xc000001a"). A
        // heap's segments may run on past it, as for `protect`.
        if span.is_none() && !region.heap {
            return Err(87);
        }
        span
    };
    if let Some(pages) = span.and_then(|s| region.pages.get_mut(s)) {
        pages.fill(0);
    }
    Ok(())
}

/// VirtualFree(MEM_RELEASE) of the reservation at `base`.
pub fn released(base: u32) {
    regions().remove(&base);
}

/// VirtualProtect of `size` bytes at `addr` inside a reservation: the first page's protection
/// before, ERROR_INVALID_ADDRESS (487) when a page in the range isn't committed, or
/// ERROR_INVALID_PARAMETER (87) when the range runs past a reservation committed from `addr` on
/// (recorded from Wine for an allocation of 0x3000 bytes at sizes 0x3001, 0x4000 and 0x100000).
/// None outside one.
pub fn protect(addr: u32, size: u32, prot: u32) -> Option<Result<u32, u32>> {
    let mut r = regions();
    let base = region_of(&r, addr)?;
    let region = r.get_mut(&base)?;
    let mut size = size.max(1);
    let region_end = u64::from(base).saturating_add((region.pages.len() as u64) << 12);
    let range_end = u64::from(addr).saturating_add(u64::from(size));
    if region.heap && range_end > region_end {
        // A heap block straddling the first segment and a growth segment after it: the pages
        // past the region are untracked (left as they are), as they were before HeapCreate's
        // reservation was tracked.
        crate::faked::faked!(
            "kernel32",
            "VirtualProtect: a range running out of a heap's first segment is clipped to it (Windows heaps never straddle segments)"
        );
        size = u32::try_from(region_end.saturating_sub(u64::from(addr))).unwrap_or(size);
    }
    let Some(pages) =
        page_span(base, region.pages.len(), addr, size).and_then(|s| region.pages.get_mut(s))
    else {
        // Past the end. With a page of the reservation from `addr` on uncommitted it stays 487:
        // no recording has both.
        let first = (addr.saturating_sub(base) >> 12) as usize;
        let uncommitted = region
            .pages
            .get(first..)
            .is_none_or(|rest| rest.contains(&0));
        return Some(Err(if uncommitted { 487 } else { 87 }));
    };
    if pages.contains(&0) {
        return Some(Err(487));
    }
    let old = pages.first().copied().map_or(0, u32::from);
    pages.fill(prot as u16);
    Some(Ok(old))
}

/// The whole reservation holding `addr`: (base, length in bytes).
pub fn reservation(addr: u32) -> Option<(u32, u64)> {
    let r = regions();
    let base = region_of(&r, addr)?;
    let len = u64::try_from(r.get(&base)?.pages.len())
        .ok()?
        .checked_mul(u64::from(PAGE))?;
    Some((base, len))
}

/// What VirtualQuery reports for an address inside a reservation.
#[derive(Debug, PartialEq)]
pub struct Info {
    pub base: u32,
    pub alloc_base: u32,
    pub alloc_prot: u32,
    /// From `base` while the pages keep the same state and protection.
    pub size: u32,
    pub state: u32,
    pub protect: u32,
}

/// VirtualQuery of `addr`: None outside a reservation.
pub fn query(addr: u32) -> Option<Info> {
    let r = regions();
    let alloc_base = region_of(&r, addr)?;
    let region = r.get(&alloc_base)?;
    let first = ((addr & !(PAGE - 1)).checked_sub(alloc_base)? >> 12) as usize;
    let rest = region.pages.get(first..)?;
    let this = *rest.first()?;
    let run = rest.iter().take_while(|&&p| p == this).count();
    let size = u32::try_from(run).ok()?.checked_mul(PAGE)?;
    Some(Info {
        base: addr & !(PAGE - 1),
        alloc_base,
        alloc_prot: region.alloc_prot,
        size,
        state: if this == 0 { MEM_RESERVE } else { MEM_COMMIT },
        protect: u32::from(this),
    })
}

/// Whether the program may read (or, `write`, write) all of [addr, addr + len) as VirtualAlloc
/// and VirtualProtect left it: every page of a reservation in the range committed with a
/// protection that allows it. Memory VirtualAlloc didn't hand out is read/write here (see the
/// module comment); an empty range is allowed, a NULL buffer with bytes in it isn't.
// Wine: dlls/ntdll/unix/virtual.c virtual_check_buffer_for_read/_write (each page touched; a
// fault is FALSE; NULL is FALSE, size 0 TRUE); on x86 PAGE_EXECUTE (0x10) is readable.
pub fn range_allows(addr: u32, len: u32, write: bool) -> bool {
    let kind = if write { Access::Write } else { Access::Read };
    pages_allow(addr, len, kind)
}

/// Whether WriteProcessMemory may write all of [addr, addr + len): as range_allows, and an
/// executable page too, writable or not (recorded in w64_review1_wine_probe.txt; Wine's
/// test dlls/kernel32/tests/virtual.c).
pub fn range_patchable(addr: u32, len: u32) -> bool {
    pages_allow(addr, len, Access::Patch)
}

#[derive(Clone, Copy)]
enum Access {
    Read,
    Write,
    Patch,
}

fn pages_allow(addr: u32, len: u32, kind: Access) -> bool {
    if len == 0 {
        return true;
    }
    if addr == 0 {
        return false;
    }
    let end = u64::from(addr).saturating_add(u64::from(len));
    let allows = |p: u16| {
        let base = p & 0xff;
        let ok = match kind {
            Access::Write => matches!(base, 0x04 | 0x08 | 0x40 | 0x80),
            Access::Read => matches!(base, 0x02 | 0x04 | 0x08 | 0x10 | 0x20 | 0x40 | 0x80),
            Access::Patch => matches!(base, 0x04 | 0x08 | 0x10 | 0x20 | 0x40 | 0x80),
        };
        if ok && p & 0x100 != 0 {
            crate::faked::faked!(
                "kernel32",
                "ReadFile/WriteFile/WriteProcessMemory: PAGE_GUARD on a buffer is ignored (Windows faults or clears the guard page)"
            );
        }
        ok
    };
    let r = regions();
    let from = region_of(&r, addr).unwrap_or(addr);
    for (&base, region) in r.range(from..) {
        if u64::from(base) >= end {
            break;
        }
        let first = (addr.max(base).saturating_sub(base) >> 12) as usize;
        let last = usize::try_from(
            end.saturating_sub(u64::from(base))
                .saturating_add(u64::from(PAGE - 1))
                >> 12,
        )
        .unwrap_or(usize::MAX)
        .min(region.pages.len());
        if region
            .pages
            .get(first..last)
            .is_some_and(|pages| !pages.iter().all(|&p| allows(p)))
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    // provenance: clean (expected values: Wine 12 dlls/kernel32/tests/virtual.c
    // test_VirtualAlloc_protection's table: which protections VirtualAlloc accepts)
    /// The protections private memory accepts: one base protection each, no write-copy.
    #[test]
    fn valid_protections_are_one_base_protection() {
        let ok: Vec<u32> = (0..=0xf0).filter(|&p| valid_protection(p)).collect();
        assert_eq!(ok, [0x01, 0x02, 0x04, 0x10, 0x20, 0x40]);
        assert!(valid_protection(0x104)); // PAGE_READWRITE | PAGE_GUARD
        assert!(valid_protection(0x4000_0004)); // PAGE_TARGETS_INVALID: high bits not checked
        assert!(valid_mapped_protection(0x08) && valid_mapped_protection(0x80));
        assert!(!valid_mapped_protection(0x0c) && !valid_mapped_protection(0));
    }

    // provenance: clean (behaviour: Microsoft's VirtualAlloc/VirtualProtect/VirtualQuery docs)
    /// A reservation's pages: reserved until committed, a commit's protection read back, a
    /// protect of a reserved page refused, decommit and release.
    #[test]
    fn region_states_and_protections() {
        let base = 0x7a00_0000;
        reserved(base, 0x4000, MEM_RESERVE, 0x01);
        let q = query(base + 0x1234).unwrap();
        assert_eq!(
            (q.base, q.alloc_base, q.alloc_prot),
            (base + 0x1000, base, 0x01)
        );
        assert_eq!((q.size, q.state, q.protect), (0x3000, MEM_RESERVE, 0));
        assert_eq!(commit(base + 0x1000, 0x1001, 0x04), Ok(()));
        let q = query(base + 0x1000).unwrap();
        assert_eq!((q.size, q.state, q.protect), (0x2000, MEM_COMMIT, 0x04));
        assert_eq!(protect(base + 0x1000, 0x1000, 0x02), Some(Ok(0x04)));
        assert_eq!(query(base + 0x1000).unwrap().size, 0x1000);
        assert_eq!(protect(base, 0x2000, 0x02), Some(Err(487)));
        assert_eq!(protect(base + 0x3000, 0x2000, 0x02), Some(Err(487)));
        assert_eq!(decommit(base + 0x2000, 0x1000), Ok(()));
        assert_eq!(query(base + 0x2000).unwrap().state, MEM_RESERVE);
        assert_eq!(decommit(base + 0x1000, 0), Err(487));
        assert_eq!(decommit(base, 0), Ok(()));
        assert_eq!(query(base + 0x1000).unwrap().state, MEM_RESERVE);
        assert_eq!(query(base + 0x4000), None);
        released(base);
        assert_eq!(query(base), None);
        assert_eq!(protect(base, 0x1000, 0x02), None);
    }
}
