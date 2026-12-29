//! A heap's owner and the heap's own lock.
//!
//! `Heap` is what the rest of winapi holds (kernel32's state has the process heap and
//! HeapCreate's heaps, dsound and winmm a private one each): the heap's handle and a shell. The
//! shell holds the heap itself (`Core`: segments, free ranges, bins) behind a lock of its own,
//! so a heap is used without the lock of whatever state owns it. Every method here takes that
//! lock for the one call. Code that makes several calls for one request (HeapReAlloc's
//! check, grow or move) takes `lock` once and calls `Core`'s methods on the guard. The lock
//! is not re-entrant: a thread that has a guard and calls one of `Heap`'s methods, or asks
//! for a second guard, waits for itself (debug builds panic instead). So guards stay inside
//! winapi's own crate, and only kernel32's heap functions hold one.
//!
//! Lock order: an owner's state lock (kernel32's), then a heap's lock, then the locks a heap takes
//! inside (the guest memory's mappings, the pool of big ranges, the page protections). A
//! thread never takes two heaps' locks, and never an owner's state lock while it has a heap's.
//!
//! `by_handle` finds a heap by its handle without any owner's lock: a table with one entry per
//! 64 KiB of guest address space (a handle is its heap's first address, and what Windows'
//! HeapCreate returns is 64 KiB aligned) points at the shell. An owner puts its heap there with
//! `registered` (kernel32, the first time a handle is asked for) and takes it out when it is
//! dropped. Shells are never freed: a dropped heap's shell is emptied and used again for a
//! later heap, so a pointer read from the table is always a shell, and whether it is still
//! the heap asked for is checked under its lock (registered, and the handle's address). A
//! heap nobody registered (a private one) is never found, whatever its address.
//!
//! Two heaps whose handles are in the same 64 KiB share an entry: the one asked for last has
//! it, and the other is found through its owner again. A program's heaps never do
//! (HeapCreate's start on 64 KiB boundaries, and the process heap is larger than that); heaps
//! that tests place by hand can.
//!
//! A panic under a heap's lock may leave its lists or a block's header half written. The next
//! call that takes the lock puts an empty heap in the damaged one's place (`Shell::refuse`):
//! same handle, no memory, `Core::is_refused`. From then on every call on that heap fails the
//! way it fails for a full heap or a stray pointer, and nothing reads the damaged lists again.
//! Other heaps are not concerned, and the shell serves a later heap as any other.

use std::ops::Deref;
#[cfg(debug_assertions)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use runtime::Memory;

use super::Core;
use super::walk::WalkEntry;

/// What a shell's lock guards: a heap, or an empty `Core` between two heaps.
#[derive(Default)]
struct Slot {
    /// Its owner let `by_handle` find it (never set between two heaps).
    registered: bool,
    core: Core,
}

/// See the module's comment.
#[derive(Default)]
pub struct Shell {
    slot: Mutex<Slot>,
    /// Debug builds: the thread that holds `slot` (`thread_mark`), or 0. A second lock by
    /// that thread would wait for itself, silently; it fails with a message instead.
    #[cfg(debug_assertions)]
    holder: AtomicUsize,
}

/// Shells of dropped heaps, for the next ones.
static SPARE: Mutex<Vec<&'static Shell>> = Mutex::new(Vec::new());

/// One entry per 64 KiB of guest address space.
const ENTRIES: usize = 1 << 16;

/// The registered heap whose handle is in each 64 KiB of guest address space, or null.
static BY_HANDLE: [AtomicPtr<Shell>; ENTRIES] =
    [const { AtomicPtr::new(std::ptr::null_mut()) }; ENTRIES];

fn entry(handle: u32) -> Option<&'static AtomicPtr<Shell>> {
    BY_HANDLE.get((handle >> 16) as usize)
}

/// The shell in the table for this handle's 64 KiB, if any.
#[inline(always)]
fn shell_at(handle: u32) -> Option<&'static Shell> {
    let shell = entry(handle)?.load(Ordering::Acquire);
    // Safety: every pointer stored in the table comes from a `&'static Shell` (a leaked box,
    // never freed), stored with Release after the shell was made.
    unsafe { shell.as_ref() }
}

/// A number that differs between live threads and is never 0.
#[cfg(debug_assertions)]
fn thread_mark() -> usize {
    thread_local! {
        static MARK: u8 = const { 0 };
    }
    MARK.with(|m| std::ptr::from_ref(m) as usize)
}

impl Shell {
    fn lock(&'static self) -> Guard {
        #[cfg(debug_assertions)]
        debug_assert!(
            self.holder.load(Ordering::Relaxed) != thread_mark(),
            "a heap's lock taken again by the thread that holds it"
        );
        let audit = crate::gil::lock_audit::push(crate::gil::lock_audit::HEAP_SHELL, "heap::Shell");
        let slot = match self.slot.lock() {
            Ok(slot) => slot,
            Err(poisoned) => self.refuse(poisoned.into_inner()),
        };
        #[cfg(debug_assertions)]
        self.holder.store(thread_mark(), Ordering::Relaxed);
        Guard {
            slot,
            #[cfg(debug_assertions)]
            shell: self,
            _audit: audit,
        }
    }

    /// A thread panicked while it held this lock: the heap's lists can't be trusted. An empty
    /// heap that refuses everything takes the damaged one's place, which is neither read nor
    /// dropped (its host memory stays allocated, once for each damaged heap).
    #[cold]
    #[inline(never)]
    fn refuse(&self, mut slot: MutexGuard<'static, Slot>) -> MutexGuard<'static, Slot> {
        self.slot.clear_poison();
        if !slot.core.refused {
            let refused = Core::refused(slot.core.addr, &slot.core.desc);
            std::mem::forget(std::mem::replace(&mut slot.core, refused));
            log::error!(
                "heap {:#x} ({}): its lists may be half written, every later call on it fails",
                slot.core.addr,
                slot.core.desc
            );
        }
        slot
    }

    /// The heap in this shell, locked, if it is the registered heap with this handle: a
    /// shell read from the table may have been emptied since, or given to another heap.
    #[inline(always)]
    fn locked_as(&'static self, handle: u32) -> Option<Guard> {
        let guard = self.lock();
        (guard.slot.registered && guard.slot.core.addr == handle).then_some(guard)
    }
}

/// A locked heap: `Core`'s methods are called on it.
pub struct Guard {
    slot: MutexGuard<'static, Slot>,
    #[cfg(debug_assertions)]
    shell: &'static Shell,
    _audit: crate::gil::lock_audit::Guard,
}

impl Deref for Guard {
    type Target = Core;

    #[inline(always)]
    fn deref(&self) -> &Core {
        &self.slot.core
    }
}

#[cfg(debug_assertions)]
impl Drop for Guard {
    fn drop(&mut self) {
        self.shell.holder.store(0, Ordering::Relaxed);
    }
}

/// The registered heap with this handle, locked. None when no such heap is registered (the
/// caller then asks the handle's owner, which registers it).
#[inline(always)]
pub(crate) fn by_handle(handle: u32) -> Option<Guard> {
    shell_at(handle)?.locked_as(handle)
}

/// A heap (see the module's comment). `addr` is its first segment's address and its handle.
pub struct Heap {
    pub addr: u32,
    shell: &'static Shell,
}

impl Default for Heap {
    fn default() -> Self {
        Heap::owning(Core::default())
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        self.retire(false);
    }
}

impl Heap {
    /// Out of the table first (only this heap's entry: a heap that replaced this one at the
    /// same address may be registered already), then emptied under its lock, and its shell
    /// spare. `segments`: the segments it had when it was emptied, taken in the same hold of
    /// the lock, so that no thread that found it grows it in between.
    fn retire(&self, segments: bool) -> Vec<(std::ops::Range<u32>, u32)> {
        if let Some(e) = entry(self.addr) {
            let _ = e.compare_exchange(
                std::ptr::from_ref(self.shell).cast_mut(),
                std::ptr::null_mut(),
                Ordering::AcqRel,
                Ordering::Relaxed,
            );
        }
        let (had, core) = {
            let mut guard = self.shell.lock();
            guard.slot.registered = false;
            let had = if segments {
                guard.segments()
            } else {
                Vec::new()
            };
            (had, std::mem::take(&mut guard.slot.core))
        };
        drop(core);
        SPARE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(self.shell);
        had
    }

    /// HeapDestroy: the heap dropped, and the segments it had at the end (review heap-2977 M2:
    /// read before the drop, in a hold of its own, they missed a segment another thread grew
    /// in between, which VirtualQuery then went on reporting). None for a heap a panic damaged:
    /// the list of them is one of those nothing reads any more, so the segments it grew stay
    /// reported, as they stay mapped.
    pub fn destroy(self) -> Vec<(std::ops::Range<u32>, u32)> {
        let had = self.retire(true);
        std::mem::forget(self);
        had
    }

    fn owning(core: Core) -> Self {
        let spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner).pop();
        let shell: &'static Shell = spare.unwrap_or_else(|| Box::leak(Box::default()));
        let addr = core.addr;
        shell.lock().slot.core = core;
        Heap { addr, shell }
    }

    /// A heap of one fixed range (no growth).
    pub fn new(addr: u32, size: u32) -> Self {
        Heap::owning(Core::new(addr, size))
    }

    /// A heap mapped as `desc` with a first segment of `size` bytes, which grows by segments of
    /// at least `grow` bytes.
    pub fn create(desc: &str, size: u32, grow: u32) -> Self {
        Heap::owning(Core::create(desc, size, grow))
    }

    /// A heap named `desc` over the `size` bytes already mapped at `addr`, growing by segments
    /// of at least `grow` bytes.
    pub fn at(desc: &str, addr: u32, size: u32, grow: u32) -> Self {
        Heap::owning(Core::at(desc, addr, size, grow))
    }

    /// HeapCreate's heap (`Core::created`).
    pub fn created(
        desc: &str,
        addr: u32,
        size: u32,
        header: u32,
        growable: bool,
        prot: u32,
    ) -> Self {
        Heap::owning(Core::created(desc, addr, size, header, growable, prot))
    }

    /// HeapCreate's flags that matter after (`Core::with_create_flags`).
    pub fn with_create_flags(self, no_serialize: bool) -> Self {
        {
            let mut guard = self.shell.lock();
            let core = std::mem::take(&mut guard.slot.core);
            guard.slot.core = core.with_create_flags(no_serialize);
        }
        self
    }

    /// `Core::for_program`, for a heap that has given out no block.
    pub fn for_program(self, long_mode: bool) -> Self {
        {
            let mut guard = self.shell.lock();
            let core = std::mem::take(&mut guard.slot.core);
            guard.slot.core = core.for_program(long_mode);
        }
        self
    }

    /// The heap, locked for more than one call.
    #[inline(always)]
    pub(crate) fn lock(&self) -> Guard {
        self.shell.lock()
    }

    /// The heap, locked, and from now on found by `by_handle`. A heap registered earlier whose
    /// handle is in the same 64 KiB loses its entry (its owner registers it again when it is
    /// asked for).
    pub(crate) fn registered(&self) -> Guard {
        let mut guard = self.shell.lock();
        guard.slot.registered = true;
        if let Some(e) = entry(self.addr) {
            e.store(std::ptr::from_ref(self.shell).cast_mut(), Ordering::Release);
        }
        guard
    }
}

/// `Core`'s methods, each under the heap's lock for the one call.
macro_rules! locked {
    ($($(#[$attr:meta])* $vis:vis fn $name:ident(&self $(, $arg:ident: $ty:ty)*) $(-> $ret:ty)?;)*) => {
        impl Heap {
            $(
                $(#[$attr])*
                #[doc = concat!("`Core::", stringify!($name), "`, under the heap's lock.")]
                #[inline]
                $vis fn $name(&self $(, $arg: $ty)*) $(-> $ret)? {
                    self.shell.lock().$name($($arg),*)
                }
            )*
        }
    };
}

locked! {
    pub fn growable(&self) -> bool;
    pub fn no_serialize(&self) -> bool;
    pub fn is_refused(&self) -> bool;
    pub fn is_padded(&self, addr: u32) -> bool;
    pub fn alloc(&self, mem: &mut Memory, size: u32) -> u32;
    pub fn alloc_padded(&self, mem: &mut Memory, size: u32) -> Option<u32>;
    pub fn try_alloc(&self, mem: &mut Memory, size: u32) -> Option<u32>;
    pub fn owns(&self, addr: u32) -> bool;
    pub fn is_live(&self, mem: &Memory, addr: u32) -> bool;
    #[cfg(test)]
    pub fn is_lfh(&self, addr: u32) -> bool;
    pub fn is_large(&self, addr: u32) -> bool;
    pub fn size(&self, mem: &mut Memory, addr: u32) -> u32;
    pub fn stats(&self) -> (u32, u32, u32);
    pub fn big_blocks(&self) -> (usize, u32);
    pub fn big_ranges(&self) -> Vec<std::ops::Range<u32>>;
    #[cfg(test)]
    pub(crate) fn free_range_count(&self) -> usize;
    pub fn segments(&self) -> Vec<(std::ops::Range<u32>, u32)>;
    pub fn summary(&self, mem: &mut Memory) -> (u64, u64);
    pub fn shrink(&self, mem: &mut Memory, addr: u32, size: u32);
    pub fn grow_in_place(&self, mem: &mut Memory, addr: u32, size: u32) -> bool;
    pub(crate) fn free_live(&self, mem: &mut Memory, addr: u32) -> bool;
    pub fn free(&self, mem: &mut Memory, addr: u32);
    pub fn is_busy_block(&self, mem: &Memory, addr: u32) -> bool;
    pub fn walk(&self, mem: &Memory, data: u32, flags: u16) -> Result<WalkEntry, u32>;
    #[cfg(test)]
    pub fn in_lfh_group(&self, addr: u32) -> bool;
    pub fn compat_info(&self) -> u32;
    pub fn set_compat_info(&self, value: u32) -> Result<(), u32>;
}

impl Heap {
    /// What the heap was created as (for diagnostics).
    pub fn desc(&self) -> String {
        self.shell.lock().desc().to_owned()
    }
}

#[cfg(test)]
#[path = "owner_tests.rs"]
mod owner_tests;
