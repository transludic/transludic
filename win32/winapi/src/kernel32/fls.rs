//! Fiber-local storage (FlsAlloc, FlsGetValue, FlsSetValue, FlsFree): there are no fibers here,
//! so it is per thread, as it is for a thread that never converted to a fiber. Each index may
//! have a callback, called with a thread's value when the index is freed and when the thread
//! ends. The CRTs of Visual C++ 2005 on (msvcr71's and the static ones Halo links look the
//! functions up) keep their per-thread data in it.
// Wine: dlls/kernelbase/thread.c FlsAlloc, FlsFree, FlsGetValue, FlsSetValue;
// dlls/ntdll/thread.c RtlFlsAlloc, RtlFlsFree, RtlFlsGetValue, RtlFlsSetValue, RtlProcessFlsData
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::Uptr;
use crate::fxhash::FxHashMap as HashMap;
use crate::kernel32::set_last_error;

// provenance-begin: wine-informed dlls/ntdll/thread.c RtlFlsAlloc/RtlFlsFree/RtlFlsGetValue/RtlFlsSetValue/RtlProcessFlsData (lines 467-680) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Indexes run from 1 (0 is never handed out) to below this, as Wine's.
const MAX_FLS_DATA_COUNT: u32 = 0xff0;
const FLS_OUT_OF_INDEXES: u32 = 0xffff_ffff;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;

#[derive(Default)]
struct Fls {
    /// Allocated indexes and their callbacks (0: none).
    slots: HashMap<u32, u32>,
    /// The highest index handed out so far (FlsFree refuses above it, as Wine's).
    high: u32,
    /// Each thread's values (a thread has them once it allocated or set one, Wine's FlsSlots).
    values: HashMap<u32, HashMap<u32, u64>>,
}

impl Fls {
    // Wine: dlls/ntdll/thread.c RtlFlsAlloc (the lowest free index)
    fn alloc(&mut self, thread: u32, callback: u32) -> Option<u32> {
        self.values.entry(thread).or_default();
        let index = (1..MAX_FLS_DATA_COUNT).find(|i| !self.slots.contains_key(i))?;
        self.slots.insert(index, callback);
        self.high = self.high.max(index);
        Some(index)
    }

    /// Free `index`: the callback and each thread's non-null value it is to be called with.
    // Wine: dlls/ntdll/thread.c RtlFlsFree
    fn free(&mut self, index: u32) -> Option<(u32, Vec<u64>)> {
        if index == 0 || index > self.high {
            return None;
        }
        let callback = self.slots.remove(&index)?;
        let values = self
            .values
            .values_mut()
            .filter_map(|v| v.remove(&index))
            .filter(|&v| v != 0)
            .collect();
        Some((callback, values))
    }

    // Wine: dlls/ntdll/thread.c RtlFlsSetValue (any index below the maximum, allocated or not)
    fn set(&mut self, thread: u32, index: u32, value: u64) -> bool {
        if index == 0 || index >= MAX_FLS_DATA_COUNT {
            return false;
        }
        self.values.entry(thread).or_default().insert(index, value);
        true
    }

    // Wine: dlls/ntdll/thread.c RtlFlsGetValue
    fn get(&self, thread: u32, index: u32) -> Option<u64> {
        if index == 0 || index >= MAX_FLS_DATA_COUNT {
            return None;
        }
        let values = self.values.get(&thread)?;
        Some(values.get(&index).copied().unwrap_or(0))
    }

    /// A thread ends: its (callback, value) pairs to call, and its values gone.
    // Wine: dlls/ntdll/thread.c RtlProcessFlsData (flag 1: the callbacks)
    fn thread_ended(&mut self, thread: u32) -> Vec<(u32, u64)> {
        let Some(values) = self.values.remove(&thread) else {
            return Vec::new();
        };
        let mut calls: Vec<(u32, u64)> = values
            .into_iter()
            .filter(|&(_, v)| v != 0)
            .filter_map(|(i, v)| Some((*self.slots.get(&i)?, v)))
            .filter(|&(cb, _)| cb != 0)
            .collect();
        calls.sort_unstable();
        calls
    }
}
// provenance-end

static FLS: std::sync::Mutex<Option<Fls>> = std::sync::Mutex::new(None);

fn fls<R>(f: impl FnOnce(&mut Fls) -> R) -> R {
    let mut guard = FLS.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Default::default))
}

/// Call an FLS callback (PFLS_CALLBACK_FUNCTION, stdcall) with a value.
fn call(ctx: &mut Context, callback: u32, value: u64) {
    let f = ctx.indirect32(callback);
    super::thread::call_with_values(ctx, f, &[value]);
}

// Wine: dlls/kernelbase/thread.c FlsAlloc (dlls/ntdll/thread.c RtlFlsAlloc)
#[win32_derive::dllexport]
pub fn FlsAlloc(ctx: &mut Context, lpCallback: u32) -> u32 {
    match fls(|f| f.alloc(ctx.thread_id, lpCallback)) {
        Some(index) => index,
        None => {
            set_last_error(ERROR_NOT_ENOUGH_MEMORY); // STATUS_NO_MEMORY
            FLS_OUT_OF_INDEXES
        }
    }
}

/// FlsFree: the index's callback runs for every thread's non-null value (on this thread, as in
/// Wine), then the index is free.
// Wine: dlls/kernelbase/thread.c FlsFree (dlls/ntdll/thread.c RtlFlsFree)
#[win32_derive::dllexport]
pub fn FlsFree(ctx: &mut Context, dwFlsIndex: u32) -> bool {
    let Some((callback, values)) = fls(|f| f.free(dwFlsIndex)) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if callback != 0 {
        for v in values {
            call(ctx, callback, v);
        }
    }
    true
}

// Wine: dlls/kernelbase/thread.c FlsGetValue (dlls/ntdll/thread.c RtlFlsGetValue)
// Lock-free in parallel mode (nolock, issue 2011): FLS has its own Mutex.
#[win32_derive::dllexport(nolock)]
pub fn FlsGetValue(ctx: &mut Context, dwFlsIndex: u32) -> Uptr {
    match fls(|f| f.get(ctx.thread_id, dwFlsIndex)) {
        Some(v) => {
            set_last_error(0); // ERROR_SUCCESS, as kernelbase's
            Uptr(v)
        }
        None => {
            set_last_error(ERROR_INVALID_PARAMETER);
            Uptr(0)
        }
    }
}

// Wine: dlls/kernelbase/thread.c FlsSetValue (dlls/ntdll/thread.c RtlFlsSetValue)
// Lock-free in parallel mode (nolock, issue 2011): FLS has its own Mutex.
#[win32_derive::dllexport(nolock)]
pub fn FlsSetValue(ctx: &mut Context, dwFlsIndex: u32, lpFlsData: Uptr) -> bool {
    if fls(|f| f.set(ctx.thread_id, dwFlsIndex, lpFlsData.0)) {
        true
    } else {
        set_last_error(ERROR_INVALID_PARAMETER);
        false
    }
}

/// The calling thread is ending (thread.rs end_thread): its values' callbacks run.
pub(crate) fn fls_thread_ended(ctx: &mut Context) {
    let calls = fls(|f| f.thread_ended(ctx.thread_id));
    for (callback, value) in calls {
        call(ctx, callback, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wine's dlls/kernel32/tests/fiber.c test_FiberLocalStorage: indexes from 1, values per
    /// thread, FlsGetValue/SetValue range checks, FlsFree of an index never handed out failing,
    /// and the callbacks for each thread's non-null value when freed or when a thread ends.
    #[test]
    fn fiber_local_storage() {
        let mut f = Fls::default();
        let a = f.alloc(1, 0x5000).unwrap();
        let b = f.alloc(1, 0).unwrap();
        assert_eq!((a, b), (1, 2));
        assert_eq!(f.get(1, a), Some(0));
        assert_eq!(f.get(2, a), None, "a thread with no FLS data yet");
        assert!(f.set(1, a, 11));
        assert!(f.set(2, a, 22));
        assert!(f.set(3, a, 0));
        assert_eq!(f.get(1, a), Some(11));
        assert_eq!(f.get(2, a), Some(22));
        assert!(!f.set(1, 0, 1));
        assert!(!f.set(1, MAX_FLS_DATA_COUNT, 1));
        assert_eq!(f.get(1, 0), None);
        // Thread 2 ends: its value's callback.
        assert_eq!(f.thread_ended(2), vec![(0x5000, 22)]);
        assert_eq!(f.get(2, a), None);
        // Freeing: the callback with each remaining non-null value; the index is reused.
        let (cb, mut vals) = f.free(a).unwrap();
        vals.sort_unstable();
        assert_eq!((cb, vals), (0x5000, vec![11]));
        assert!(f.free(a).is_none());
        assert!(f.free(0).is_none());
        assert!(f.free(100).is_none());
        assert_eq!(f.alloc(1, 0), Some(1));
        // No callback: nothing to call at thread end.
        assert!(f.set(1, b, 5));
        assert_eq!(f.thread_ended(1), vec![]);
    }
}
