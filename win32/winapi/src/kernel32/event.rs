use std::sync::{Arc, Condvar, Mutex};

use runtime::Context;

use crate::{HANDLE, Ptr, kernel32::lock};

pub enum Object {
    Thread,
    Event(Arc<Event>),
    Mutex,
    File(host::fs::File),
    FindHandle(crate::kernel32::FindHandle),
}

pub struct Event {
    _name: String,
    manual_reset: bool,
    signaled: Mutex<bool>,
    cond: Condvar,
}

#[win32_derive::dllexport]
pub fn WaitForSingleObject(_ctx: &mut Context, hHandle: HANDLE, dwMilliseconds: u32) -> u32 /* WAIT_EVENT */
{
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    const WAIT_TIMEOUT: u32 = 0x102;
    const WAIT_FAILED: u32 = 0xffff_ffff;
    let event = {
        let kernel32 = lock();
        match kernel32.objects.get(hHandle) {
            Some(Object::Event(event)) => event.clone(),
            // Mutexes are always free: threads take turns (crate::gil) and none is preempted
            // while it holds one (Unreal's Galaxy guards its mixer with one).
            Some(Object::Mutex) => return 0,
            // A thread runs until it ends, which isn't tracked: a wait with a timeout times out,
            // an infinite one returns as if it had ended.
            Some(Object::Thread) => {
                return if dwMilliseconds == u32::MAX {
                    0
                } else {
                    WAIT_TIMEOUT
                };
            }
            _ => {
                log::warn!("WaitForSingleObject({hHandle:?}): not a waitable object");
                return WAIT_FAILED;
            }
        }
    };

    crate::gil::blocking(|| {
        let mut signaled = event.signaled.lock().unwrap();
        while !*signaled {
            signaled = event
                .cond
                .wait_timeout(
                    signaled,
                    std::time::Duration::from_millis(dwMilliseconds as u64),
                )
                .unwrap()
                .0;
        }
        if !event.manual_reset {
            *signaled = false;
        }
    });
    0
}

#[win32_derive::dllexport]
pub fn CreateEventA(
    ctx: &mut Context,
    _lpEventAttributes: Ptr<()>,
    bManualReset: bool,
    bInitialState: bool,
    lpName: Ptr<u8>,
) -> HANDLE {
    let name = ctx.memory.read_str(lpName.addr);
    let event = Event {
        _name: name.to_string(),
        manual_reset: bManualReset,
        signaled: Mutex::new(bInitialState),
        cond: Condvar::new(),
    };
    let mut kernel32 = lock();
    kernel32.objects.add(Object::Event(Arc::new(event)))
}

#[win32_derive::dllexport]
pub fn CreateMutexA(
    _ctx: &mut Context,
    _lpMutexAttributes: Ptr<()>,
    _bInitialOwner: bool,
    _lpName: Ptr<u8>,
) -> HANDLE {
    // Single x86 thread; no contention possible.
    lock().objects.add(Object::Mutex)
}

#[win32_derive::dllexport]
pub fn CreateMutexW(
    ctx: &mut Context,
    lpMutexAttributes: Ptr<()>,
    bInitialOwner: bool,
    _lpName: Ptr<u16>,
) -> HANDLE {
    CreateMutexA(ctx, lpMutexAttributes, bInitialOwner, Ptr::new(0))
}

#[win32_derive::dllexport]
pub fn ReleaseMutex(_ctx: &mut Context, _hMutex: HANDLE) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn WaitForMultipleObjects(
    _ctx: &mut Context,
    _nCount: u32,
    _lpHandles: Ptr<u32>,
    _bWaitAll: bool,
    _dwMilliseconds: u32,
) -> u32 /* WAIT_EVENT */ {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    crate::stub!(0) // WAIT_OBJECT_0
}

#[win32_derive::dllexport]
pub fn ResetEvent(_ctx: &mut Context, hEvent: HANDLE) -> bool {
    let kernel32 = lock();
    let Some(Object::Event(event)) = kernel32.objects.get(hEvent) else {
        return false;
    };
    *event.signaled.lock().unwrap() = false;
    true
}

#[win32_derive::dllexport]
pub fn SetEvent(_ctx: &mut Context, hEvent: HANDLE) -> bool {
    let kernel32 = lock();
    let Object::Event(event) = kernel32.objects.get(hEvent).unwrap() else {
        panic!()
    };
    *event.signaled.lock().unwrap() = true;
    // TODO: the number of threads notified are different between manual reset and auto reset events!
    assert!(!event.manual_reset);
    event.cond.notify_one();
    true
}
