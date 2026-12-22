use crate::fxhash::FxHashMap as HashMap;
use std::{cell::Cell, sync::Mutex};

use runtime::Mappings;

use crate::{
    Handles,
    heap::Heap,
    kernel32::{self, CommandLine, Object},
    locked_state::LockedState,
};

pub struct State {
    pub heaps: HashMap<u32, Heap>,
    pub process_heap: Heap,
    pub image_base: u32,
    pub resources: std::ops::Range<u32>,
    pub command_line: CommandLine,
    pub environ: Cell<u32>,
    pub next_thread_id: u32,
    /// TlsAlloc indexes in use (64 slots in each TEB).
    pub tls_used: u64,
    /// The live threads' TEBs (TlsFree clears its slot in each).
    pub tebs: Vec<u32>,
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
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The guest memory's mappings. A lock of its own, outside State, so that a heap can map
/// another segment while its owner's state (often State) is locked. Take it last and briefly:
/// nothing may lock State while holding it.
static MAPPINGS: Mutex<Mappings> = Mutex::new(Mappings::new());

pub fn mappings() -> std::sync::MutexGuard<'static, Mappings> {
    crate::gil::check_held("kernel32 mappings");
    MAPPINGS.lock().unwrap()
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
        resources,
        heaps: HashMap::default(),
        process_heap: Default::default(),
        command_line: Default::default(),
        environ: Default::default(),
        next_thread_id: 2,
        // Slot 0 is reserved: ntdll marks it used at startup (Wine: dlls/ntdll/loader.c
        // LdrInitializeThunk, RtlSetBits(peb->TlsBitmap, 0, 1)), so TlsAlloc never returns 0 and
        // TlsGetValue(0) stays NULL (kernel32 tests thread.c test_reserved_tls).
        tls_used: 1,
        tebs: Vec::new(),
        names: HashMap::default(),
        static_tls: Vec::new(),
        free_tls_slots: Vec::new(),
        dlls: Box::new(kernel32::Exports::default()),
        objects: Handles::new(0x1000),
        start_ns: host::host().time_ns(),
        ldr_data: 0,
    });
}

pub type Lock = LockedState<State>;
pub fn lock() -> Lock {
    crate::gil::check_held("kernel32 state");
    #[cfg(test)]
    LOCKS_TAKEN.set(LOCKS_TAKEN.get() + 1);
    LockedState::from(&STATE)
}

#[cfg(test)]
thread_local! {
    /// Tests: how often this thread took the kernel32 lock.
    pub(crate) static LOCKS_TAKEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
