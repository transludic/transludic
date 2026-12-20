//! A CREATE_SUSPENDED child's private allocations before its first ResumeThread (child.rs). On
//! Windows the suspended child's address space already exists: another process can allocate,
//! free and query in it (VirtualAllocEx, NtAllocateVirtualMemory, VirtualQueryEx) before it
//! runs, as packers, launchers and installers do. Here its host process isn't started yet, so
//! the parent keeps those allocations itself (beside child_image.rs's exe image and PEB), and
//! the first ResumeThread hands them to the child, which makes them at the same addresses
//! before it runs anything (`apply_handover`, from init_process). After that the child answers
//! for its own memory (xproc.rs).
//!
//! ReadProcessMemory of an allocation (child.rs suspended_read) reads its committed pages as
//! zeros: exact, as nothing can write there before the child runs (there is no
//! WriteProcessMemory / VirtualProtectEx); a reserved or PAGE_NOACCESS page is
//! ERROR_PARTIAL_COPY. MEM_RESET only checks the range (there are no contents to discard).
//!
//! NOT handled (faked! where met): the child's own memory layout isn't Windows', so an address
//! picked here can be taken in the child when it starts; a guard page read; an address past
//! this build's guest memory (runtime::guest_size); a commit inside the PEB; a release of part
//! of an allocation.
// Wine: dlls/ntdll/unix/virtual.c allocate_virtual_memory (the rounding of base and size, the
// low 64 KiB refused, the type checks, a commit outside a view STATUS_NOT_MAPPED_VIEW),
// NtFreeVirtualMemory (the order of its checks and statuses), get_basic_memory_info (a
// reservation's pages Protect 0); MEM_RESET and a commit need find_view (one view holds the
// whole range: else STATUS_NOT_MAPPED_VIEW), a commit in a file view (the image)
// STATUS_ALREADY_COMMITTED
// provenance: wine-informed dlls/ntdll/unix/virtual.c allocate_virtual_memory and NtFreeVirtualMemory (their checks and statuses; our own structure)

use super::child_image::Mbi;

const PAGE: u64 = 0x1000;
const GRANULE: u64 = 0x1_0000;
/// The highest user address + 1 (32-bit Windows without /3GB).
const USER_END: u64 = 0x7fff_0000;

const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_DECOMMIT: u32 = 0x4000;
const MEM_RELEASE: u32 = 0x8000;
const MEM_RESET: u32 = 0x8_0000;
const MEM_TOP_DOWN: u32 = 0x10_0000;
const MEM_PRIVATE: u32 = 0x2_0000;

const STATUS_SUCCESS: u32 = 0;
const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
const STATUS_NO_MEMORY: u32 = 0xc000_0017;
const STATUS_CONFLICTING_ADDRESSES: u32 = 0xc000_0018;
const STATUS_ALREADY_COMMITTED: u32 = 0xc000_0021;
const STATUS_NOT_MAPPED_VIEW: u32 = 0xc000_0019;
const STATUS_UNABLE_TO_FREE_VM: u32 = 0xc000_001a;
const STATUS_INVALID_PAGE_PROTECTION: u32 = 0xc000_0045;
const STATUS_FREE_VM_NOT_AT_BASE: u32 = 0xc000_009f;
const STATUS_MEMORY_NOT_ALLOCATED: u32 = 0xc000_00a0;
const STATUS_NOT_SUPPORTED: u32 = 0xc000_00bb;

/// The variable that hands a child its parent's allocations: `base,size,type,protect;` in hex,
/// each a NtAllocateVirtualMemory to make in order (a reservation, then its committed runs).
pub const VAR: &str = "THESEUS_CHILD_VM";

/// One allocation: its base and each page's protection once committed (0 while reserved).
struct Alloc {
    base: u32,
    alloc_prot: u32,
    pages: Vec<u32>,
}

impl Alloc {
    fn end(&self) -> u64 {
        u64::from(self.base).saturating_add((self.pages.len() as u64).saturating_mul(PAGE))
    }

    fn contains(&self, addr: u64) -> bool {
        addr >= u64::from(self.base) && addr < self.end()
    }

    /// The index of the page at `addr` (inside it).
    fn page(&self, addr: u64) -> usize {
        (addr.saturating_sub(u64::from(self.base)) >> 12) as usize
    }
}

/// A suspended child's private allocations.
#[derive(Default)]
pub(crate) struct Ledger {
    allocs: Vec<Alloc>,
}

/// Whether [start, end) overlaps [b, e).
fn overlaps(start: u64, end: u64, b: u64, e: u64) -> bool {
    start < e && b < end
}

/// What a suspended child's address space holds besides its allocations.
#[derive(Clone, Copy, Default)]
pub(crate) struct Busy {
    /// Its PEB page: private memory.
    pub peb: Option<(u32, u32)>,
    /// Its exe image (a file view), unless unmapped.
    pub image: Option<(u32, u32)>,
}

impl Busy {
    fn ranges(&self) -> impl Iterator<Item = (u64, u64)> {
        self.peb
            .into_iter()
            .chain(self.image)
            .map(|(b, e)| (u64::from(b), u64::from(e)))
    }

    /// Whether [start, end) lies wholly in its PEB or its image (Wine's find_view).
    pub(crate) fn holds(&self, start: u64, end: u64) -> bool {
        self.ranges().any(|(b, e)| start >= b && end <= e)
    }
}

/// The end of the addresses an allocation can take: user space, within this build's guest
/// memory (the child makes them in its own, at the same addresses).
fn user_end() -> u64 {
    USER_END.min(runtime::guest_size() as u64)
}

/// `v` rounded up to a multiple of `to` (a power of two).
fn round_up(v: u64, to: u64) -> u64 {
    let mask = to.saturating_sub(1);
    v.saturating_add(mask) & !mask
}

impl Ledger {
    pub(crate) fn is_empty(&self) -> bool {
        self.allocs.is_empty()
    }

    fn find(&self, addr: u64) -> Option<&Alloc> {
        self.allocs.iter().find(|a| a.contains(addr))
    }

    fn find_mut(&mut self, addr: u64) -> Option<&mut Alloc> {
        self.allocs.iter_mut().find(|a| a.contains(addr))
    }

    /// Whether [start, end) is free: nothing of `busy` (the image, the PEB) nor an allocation.
    fn is_free(&self, busy: &Busy, start: u64, end: u64) -> bool {
        busy.ranges().all(|(b, e)| !overlaps(start, end, b, e))
            && self
                .allocs
                .iter()
                .all(|a| !overlaps(start, end, u64::from(a.base), a.end()))
    }

    /// Where a new reservation of `len` bytes goes under `limit`: the lowest 64 KiB boundary
    /// from 0x10000 that fits (or the highest, MEM_TOP_DOWN), as Windows' search.
    fn place(&self, busy: &Busy, len: u64, limit: u64, top_down: bool) -> Option<u64> {
        let ends = busy
            .ranges()
            .chain(self.allocs.iter().map(|a| (u64::from(a.base), a.end())));
        let fits = |a: u64| a >= GRANULE && a.saturating_add(len) <= limit;
        if top_down {
            // Just below the limit, or just below something mapped.
            let below = |top: u64| top.checked_sub(len).map(|a| a & !(GRANULE - 1));
            std::iter::once(below(limit))
                .chain(ends.map(|(b, _)| below(b)))
                .flatten()
                .filter(|&a| fits(a) && self.is_free(busy, a, a.saturating_add(len)))
                .max()
        } else {
            // At the bottom, or just above something mapped.
            std::iter::once(GRANULE)
                .chain(ends.map(|(_, e)| round_up(e, GRANULE)))
                .filter(|&a| fits(a) && self.is_free(busy, a, a.saturating_add(len)))
                .min()
        }
    }

    /// NtAllocateVirtualMemory in the suspended child: (status, base, size). `busy` is what
    /// else its address space holds (the image, the PEB).
    pub(crate) fn alloc(
        &mut self,
        busy: &Busy,
        addr: u32,
        size: u32,
        ty: u32,
        prot: u32,
        zero_bits: u32,
    ) -> [u32; 3] {
        const TYPE_MASK: u32 = MEM_COMMIT
            | MEM_RESERVE
            | MEM_RESET
            | MEM_TOP_DOWN
            | 0x40_0000 // MEM_PHYSICAL
            | 0x2000_0000 // MEM_LARGE_PAGES
            | 0x20_0000; // MEM_WRITE_WATCH
        let fail = |status| [status, addr, size];
        if size == 0 || ty & !TYPE_MASK != 0 || ty & (MEM_COMMIT | MEM_RESERVE | MEM_RESET) == 0 {
            return fail(STATUS_INVALID_PARAMETER);
        }
        let reserve = ty & MEM_RESERVE != 0 || addr == 0;
        let (start, len) = if addr == 0 {
            (0, round_up(u64::from(size), PAGE))
        } else {
            let start = if reserve {
                u64::from(addr) & !(GRANULE - 1)
            } else {
                u64::from(addr) & !(PAGE - 1)
            };
            let end = round_up(u64::from(addr).saturating_add(u64::from(size)), PAGE);
            if start < GRANULE || end > USER_END {
                return fail(STATUS_INVALID_PARAMETER);
            }
            (start, end.saturating_sub(start))
        };
        let end = start.saturating_add(len);
        let done = [
            STATUS_SUCCESS,
            u32::try_from(start).unwrap_or(0),
            u32::try_from(len).unwrap_or(u32::MAX),
        ];
        if !reserve && ty & MEM_RESET != 0 {
            // One view must hold the range; its contents aren't kept here, so nothing to discard.
            let held = self.find(start).is_some_and(|a| end <= a.end()) || busy.holds(start, end);
            return if held {
                done
            } else {
                fail(STATUS_NOT_MAPPED_VIEW)
            };
        }
        if !super::vprot::valid_protection(prot) {
            return fail(STATUS_INVALID_PAGE_PROTECTION);
        }
        let pages = (len >> 12) as usize;
        let committed = if ty & MEM_COMMIT != 0 { prot } else { 0 };
        if reserve {
            let base = if addr != 0 {
                if !self.is_free(busy, start, end) {
                    return fail(STATUS_CONFLICTING_ADDRESSES);
                }
                if end > user_end() {
                    crate::faked::faked!(
                        kind: "differs",
                        "kernel32",
                        "NtAllocateVirtualMemory at an address past this build's guest memory in a CREATE_SUSPENDED child before it runs: STATUS_CONFLICTING_ADDRESSES"
                    );
                    return fail(STATUS_CONFLICTING_ADDRESSES);
                }
                start
            } else {
                let limit = if zero_bits != 0 {
                    (0xffff_ffffu64 >> zero_bits.min(31)).saturating_add(1)
                } else {
                    USER_END
                };
                match self.place(busy, len, limit.min(user_end()), ty & MEM_TOP_DOWN != 0) {
                    Some(b) => b,
                    None => return fail(STATUS_NO_MEMORY),
                }
            };
            let base = u32::try_from(base).unwrap_or(0);
            self.allocs.push(Alloc {
                base,
                alloc_prot: prot,
                pages: vec![committed; pages],
            });
            return [STATUS_SUCCESS, base, u32::try_from(len).unwrap_or(u32::MAX)];
        }
        // A commit: inside one view.
        let Some(a) = self.find_mut(start) else {
            if busy
                .image
                .is_some_and(|(b, e)| start >= u64::from(b) && end <= u64::from(e))
            {
                return fail(STATUS_ALREADY_COMMITTED);
            }
            if busy.holds(start, end) {
                crate::faked::faked!(
                    "kernel32",
                    "NtAllocateVirtualMemory(MEM_COMMIT) inside a CREATE_SUSPENDED child's PEB before it runs: STATUS_NOT_SUPPORTED"
                );
                return fail(STATUS_NOT_SUPPORTED);
            }
            return fail(STATUS_NOT_MAPPED_VIEW);
        };
        if end > a.end() {
            return fail(STATUS_NOT_MAPPED_VIEW);
        }
        let first = a.page(start);
        for p in a.pages.iter_mut().skip(first).take(pages) {
            *p = prot;
        }
        done
    }

    /// NtFreeVirtualMemory in the suspended child: (status, base, size). `in_busy`: `addr` is
    /// in its image or PEB (not an allocation of this kind).
    pub(crate) fn free(&mut self, in_busy: bool, addr: u32, size: u32, ty: u32) -> [u32; 3] {
        let fail = |status| [status, addr, size];
        let base = u64::from(addr) & !(PAGE - 1);
        let size = if size != 0 {
            round_up(u64::from(addr).saturating_add(u64::from(size)), PAGE).saturating_sub(base)
        } else {
            0
        };
        if base == 0 {
            return fail(STATUS_INVALID_PARAMETER);
        }
        let Some(i) = self.allocs.iter().position(|a| a.contains(base)) else {
            return fail(if in_busy {
                STATUS_INVALID_PARAMETER
            } else {
                STATUS_MEMORY_NOT_ALLOCATED
            });
        };
        let Some(a) = self.allocs.get_mut(i) else {
            return fail(STATUS_MEMORY_NOT_ALLOCATED);
        };
        let whole = a.end().saturating_sub(u64::from(a.base));
        if size == 0 && base != u64::from(a.base) {
            return fail(STATUS_FREE_VM_NOT_AT_BASE);
        }
        if a.end().saturating_sub(base) < size {
            return fail(STATUS_UNABLE_TO_FREE_VM);
        }
        let base32 = u32::try_from(base).unwrap_or(0);
        match ty {
            MEM_DECOMMIT => {
                // 0 bytes: the whole allocation (from its base), reported as 0 bytes.
                let n = if size == 0 { whole } else { size };
                let first = a.page(base);
                for p in a.pages.iter_mut().skip(first).take((n >> 12) as usize) {
                    *p = 0;
                }
                [STATUS_SUCCESS, base32, u32::try_from(size).unwrap_or(0)]
            }
            MEM_RELEASE => {
                if size != 0 && (base != u64::from(a.base) || size != whole) {
                    crate::faked::faked!(
                        kind: "differs",
                        "kernel32",
                        "NtFreeVirtualMemory(MEM_RELEASE) of part of an allocation in a CREATE_SUSPENDED child before it runs: the whole allocation is released"
                    );
                }
                let gone = a.base;
                self.allocs.retain(|x| x.base != gone);
                let n = if size == 0 { whole } else { size };
                [STATUS_SUCCESS, base32, u32::try_from(n).unwrap_or(u32::MAX)]
            }
            _ => fail(STATUS_INVALID_PARAMETER),
        }
    }

    /// VirtualQueryEx inside an allocation: the run of pages from `addr`'s with its state and
    /// protection (a reservation's Protect is 0); None outside them.
    pub(crate) fn query(&self, addr: u32) -> Option<Mbi> {
        let at = u64::from(addr) & !(PAGE - 1);
        let a = self.find(at)?;
        let first = a.page(at);
        let p = *a.pages.get(first)?;
        let run = a.pages.iter().skip(first).take_while(|&&q| q == p).count() as u64;
        Some(Mbi {
            base: u32::try_from(at).unwrap_or(0),
            alloc_base: a.base,
            alloc_prot: a.alloc_prot,
            size: u32::try_from(run.saturating_mul(PAGE)).unwrap_or(u32::MAX),
            state: if p != 0 { MEM_COMMIT } else { MEM_RESERVE },
            protect: p,
            kind: MEM_PRIVATE,
        })
    }

    /// ReadProcessMemory at `addr` in an allocation: Some(Ok(end)) when its committed readable
    /// pages run from there to `end` (they read as zeros: nothing can write them before the
    /// child runs), Some(Err(())) when its page is reserved or can't be read, None outside the
    /// allocations.
    pub(crate) fn readable(&self, addr: u64) -> Option<Result<u64, ()>> {
        const PAGE_NOACCESS: u32 = 0x01;
        const PAGE_GUARD: u32 = 0x100;
        let a = self.find(addr)?;
        let first = a.page(addr);
        let run = a
            .pages
            .iter()
            .skip(first)
            .take_while(|&&p| p != 0 && p & 0xff != PAGE_NOACCESS && p & PAGE_GUARD == 0)
            .count();
        if run == 0 {
            if a.pages.get(first).is_some_and(|&p| p & PAGE_GUARD != 0) {
                crate::faked::faked!(
                    kind: "differs",
                    "kernel32",
                    "ReadProcessMemory of a guard page of a CREATE_SUSPENDED child before it runs: ERROR_PARTIAL_COPY, the page stays a guard page"
                );
            }
            return Some(Err(()));
        }
        let end = u64::from(a.base)
            .saturating_add((first.saturating_add(run) as u64).saturating_mul(PAGE));
        Some(Ok(end))
    }

    /// The first allocation's base above `addr` (where free memory from `addr` ends).
    pub(crate) fn next_above(&self, addr: u32) -> Option<u32> {
        self.allocs
            .iter()
            .map(|a| a.base)
            .filter(|&b| b > addr)
            .min()
    }

    /// The allocations as VAR's value (None without any): each reservation, then its
    /// committed runs.
    pub(crate) fn handover(&self) -> Option<String> {
        let mut out = String::new();
        for a in &self.allocs {
            let len = a.end().saturating_sub(u64::from(a.base));
            out.push_str(&format!(
                "{:x},{len:x},{MEM_RESERVE:x},{:x};",
                a.base, a.alloc_prot
            ));
            let mut at = 0usize;
            while let Some(&p) = a.pages.get(at) {
                let run = a.pages.iter().skip(at).take_while(|&&q| q == p).count();
                if p != 0 {
                    let from = u64::from(a.base).saturating_add((at as u64).saturating_mul(PAGE));
                    out.push_str(&format!(
                        "{from:x},{:x},{MEM_COMMIT:x},{p:x};",
                        (run as u64).saturating_mul(PAGE)
                    ));
                }
                at = at.saturating_add(run.max(1));
            }
        }
        (!out.is_empty()).then_some(out)
    }
}

/// In a child: make the allocations its parent made while it was suspended (VAR), at the same
/// addresses, before it runs anything (init_process).
pub(crate) fn apply_handover(ctx: &mut runtime::Context) {
    if let Some(v) = host::env_var(VAR) {
        apply(ctx, &v);
    }
}

/// `apply_handover` of VAR's value `v`: each entry made in order. A malformed one is skipped
/// (logged); a reservation that can't be made (the address is taken in this process) is
/// logged, and its commit runs are skipped, as they would land in whatever holds the address.
/// The number of entries made.
pub(crate) fn apply(ctx: &mut runtime::Context, v: &str) -> usize {
    let mut made = 0usize;
    // The reservation the next commit runs belong to failed.
    let mut skipping = false;
    for op in v.split(';').filter(|op| !op.is_empty()) {
        let mut w = op.split(',').map(|x| u32::from_str_radix(x, 16).ok());
        let (Some(Some(base)), Some(Some(size)), Some(Some(ty)), Some(Some(prot)), None) =
            (w.next(), w.next(), w.next(), w.next(), w.next())
        else {
            log::warn!("{VAR}: {op:?} isn't base,size,type,protect");
            // (Its reservation's commit runs, if it was one, can't be placed.)
            skipping = true;
            continue;
        };
        if size == 0 || u64::from(base).saturating_add(u64::from(size)) > USER_END {
            log::warn!("{VAR}: {op:?} passes the user address space");
            skipping |= ty & MEM_RESERVE != 0;
            continue;
        }
        let reservation = ty & MEM_RESERVE != 0;
        if !reservation && skipping {
            log::warn!("{VAR}: commit run {base:#x}+{size:#x} of a reservation not made: skipped");
            continue;
        }
        let [status, got, _] = super::xproc::alloc_local(ctx, base, size, ty, prot, 0);
        let ok = status == STATUS_SUCCESS && got & !0xffff == base & !0xffff;
        if reservation {
            skipping = !ok;
        }
        if ok {
            made = made.saturating_add(1);
        } else {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "An allocation made in a CREATE_SUSPENDED child before it ran: the address is taken in the started child (its memory isn't laid out as Windows'); the allocation is missing there"
            );
            log::warn!(
                "{VAR}: allocation {base:#x}+{size:#x} (type {ty:#x}) in the child: status {status:#x}, at {got:#x}"
            );
        }
    }
    made
}
