use crate::fxhash::FxHashMap as HashMap;
use std::{cell::Cell, sync::Mutex};

use runtime::Mappings;

use crate::{
    Handles,
    heap::Heap,
    kernel32::{self, CommandLine, Object},
    locked_state::LockedState,
};

/// A process often creates just one additional heap, e.g. for its C
/// runtime. Keep one handle directly accessible and use the ordinary
/// hash table for any others. Each heap is owned by exactly one slot.
#[derive(Default)]
pub struct CreatedHeaps {
    first: Option<Box<Heap>>,
    others: HashMap<u32, Heap>,
}

impl CreatedHeaps {
    pub fn get(&self, addr: u32) -> Option<&Heap> {
        if let Some(h) = self.first.as_deref()
            && h.addr == addr
        {
            return Some(h);
        }
        self.others.get(&addr)
    }

    pub fn insert(&mut self, heap: Heap) {
        if self.first.as_ref().is_none_or(|h| h.addr == heap.addr) {
            self.others.remove(&heap.addr);
            self.first = Some(Box::new(heap));
        } else {
            self.others.insert(heap.addr, heap);
        }
    }

    pub fn remove(&mut self, addr: u32) -> Option<Heap> {
        if self.first.as_ref().is_some_and(|h| h.addr == addr) {
            self.first.take().map(|h| *h)
        } else {
            self.others.remove(&addr)
        }
    }

    pub fn values(&self) -> impl Iterator<Item = &Heap> {
        self.first
            .as_deref()
            .into_iter()
            .chain(self.others.values())
    }
}

#[test]
fn created_heaps_handle_lifetime() {
    let mut heaps = CreatedHeaps::default();
    let handles = |heaps: &CreatedHeaps| {
        let mut v = heaps.values().map(|h| h.addr).collect::<Vec<_>>();
        v.sort_unstable();
        v
    };
    for i in 1..=3 {
        heaps.insert(Heap::new(i * 0x10000, 0x1000));
    }
    assert_eq!(handles(&heaps), [0x10000, 0x20000, 0x30000]);
    assert_eq!(heaps.remove(0x10000).unwrap().addr, 0x10000);
    assert!(heaps.get(0x10000).is_none());
    assert!(heaps.remove(0x10000).is_none());
    assert_eq!(heaps.get(0x20000).unwrap().addr, 0x20000);
    heaps.insert(Heap::new(0x20000, 0x2000));
    heaps.insert(Heap::new(0x40000, 0x2000));
    assert_eq!(handles(&heaps), [0x20000, 0x30000, 0x40000]);
    assert_eq!(heaps.get(0x40000).unwrap().addr, 0x40000);
    for i in [3, 4, 2] {
        assert_eq!(heaps.remove(i * 0x10000).unwrap().addr, i * 0x10000);
    }
    assert!(heaps.values().next().is_none());
}

pub struct State {
    pub heaps: CreatedHeaps,
    pub process_heap: Heap,
    pub image_base: u32,
    /// The 64-bit program's PEB (peb64.rs), 0 before init_process and in 32-bit programs.
    pub peb64: u32,
    pub resources: std::ops::Range<u32>,
    pub command_line: CommandLine,
    pub environ: Cell<u32>,
    pub next_thread_id: u32,
    /// TlsAlloc indexes in use (64 slots in each TEB).
    pub tls_used: u64,
    /// The live threads' TEBs (TlsFree clears its slot in each).
    pub tebs: Vec<u32>,
    /// The live 64-bit threads' TEB64s, for the same.
    pub tebs64: Vec<u32>,
    /// Named events, mutexes and semaphores.
    pub names: HashMap<String, crate::HANDLE>,
    /// The static TLS (.tls) templates of the program's modules, by TLS index.
    pub static_tls: Vec<kernel32::TlsTemplate>,
    /// static_tls indexes an unloaded DLL left free (free_tls_slot), for alloc_tls_slot. A
    /// slot is free only when listed here: a template can be all zero and still in use.
    pub free_tls_slots: Vec<u32>,
    pub dlls: Box<dyn kernel32::DLLs>,
    pub objects: Handles<Object>,
    /// host::time_ns at init_state: the process's start (msvcrt's clock counts from it).
    pub start_ns: u64,
    /// PEB->LdrData (ldr.rs), 0 before init_process.
    pub ldr_data: u32,
    /// Threads currently parked in parallel per-object/WFMO waits (for `QueueUserAPC`,
    /// `TerminateThread`, `ResumeThread`, and `winmm` timer deadline wakeups without global
    /// `SIGNALS`). The bool records whether the waiter runs winmm timers (`!in_critical_section()
    /// && !winmm::in_timer()`).
    pub parked_waiters: Vec<(u32, std::sync::Arc<kernel32::event::WaitNotify>, bool)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The guest memory's mappings. A lock of its own, outside State, so that a heap can map
/// another segment while its owner's state (often State) is locked. Take it last and briefly:
/// nothing may lock State while holding it.
static MAPPINGS: Mutex<Mappings> = Mutex::new(Mappings::new());

pub type MappingsGuard = crate::gil::lock_audit::RankedMutexGuard<Mappings>;

pub fn mappings() -> MappingsGuard {
    // Self-locked under `MAPPINGS` (rank 60); safe for `dllexport(nolock)` callers.
    let audit = crate::gil::lock_audit::push(
        crate::gil::lock_audit::MAPPINGS_POOL_VPROT,
        "kernel32::MAPPINGS",
    );
    MappingsGuard::new(MAPPINGS.lock().unwrap(), audit)
}

/// The program's image base, or `None` before init_state (unit tests without a process).
pub fn image_base() -> Option<u32> {
    STATE.lock().ok()?.as_ref().map(|s| s.image_base)
}

/// host::time_ns when the process started (init_state), or `None` before init_state.
pub fn start_ns() -> Option<u64> {
    STATE.lock().ok()?.as_ref().map(|s| s.start_ns)
}

pub fn init_state(image_base: u32, resources: std::ops::Range<u32>) {
    // kernel32's state and the process heap are process-wide: a unit test that resets them in
    // the shared test process races the other tests (issue 2678). Such a test runs its body
    // through test_util::in_own_process.
    #[cfg(test)]
    assert!(
        crate::test_util::is_own_process_child(),
        "kernel32::init_state in the shared test process: wrap the test in \
         test_util::in_own_process (issue 2678)"
    );
    super::hlocal::reset(); // (a new process heap: no moveable blocks)
    super::extra::reset_ctrl_handlers(); // (a new process: no console control handlers)
    let mut state = STATE.lock().unwrap();
    *state = Some(State {
        image_base,
        peb64: 0,
        resources,
        heaps: CreatedHeaps::default(),
        process_heap: Default::default(),
        command_line: Default::default(),
        environ: Default::default(),
        next_thread_id: 2,
        // Slot 0 is reserved: ntdll marks it used at startup (Wine: dlls/ntdll/loader.c
        // LdrInitializeThunk, RtlSetBits(peb->TlsBitmap, 0, 1)), so TlsAlloc never returns 0 and
        // TlsGetValue(0) stays NULL (kernel32 tests thread.c test_reserved_tls).
        tls_used: 1,
        tebs: Vec::new(),
        tebs64: Vec::new(),
        names: HashMap::default(),
        static_tls: Vec::new(),
        free_tls_slots: Vec::new(),
        dlls: Box::new(kernel32::Exports::default()),
        objects: Handles::kernel(0x1000),
        start_ns: host::host().time_ns(),
        ldr_data: 0,
        parked_waiters: Vec::new(),
    });
}

pub type Lock = LockedState<State>;
pub fn lock() -> Lock {
    lock_inline()
}

// Keep the guard and protected pointer in registers across the
// frequent heap calls without forcing inlining across all of kernel32.
#[inline(always)]
pub(super) fn lock_inline() -> Lock {
    // Self-locked under `STATE` (rank 40); safe for `dllexport(nolock)` callers.
    #[cfg(test)]
    LOCKS_TAKEN.set(LOCKS_TAKEN.get() + 1);
    LockedState::from_ranked(&STATE, crate::gil::lock_audit::KERNEL32, "kernel32::STATE")
}

#[cfg(test)]
thread_local! {
    /// Tests: how often this thread took the kernel32 lock.
    pub(crate) static LOCKS_TAKEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
