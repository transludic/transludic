use std::{
    ptr::NonNull,
    sync::{Mutex, MutexGuard},
};

use crate::gil::lock_audit;

// We want to lock a Mutex<Option<State>> and return a MutexGuard<State>,
// but MutexGuard::map is not yet stable, so use this workaround for now.
// (clippy::significant_drop_in_scrutinee then sees `if let ... = lock()....` holding the lock through its body.)
#[clippy::has_significant_drop]
pub struct LockedState<S: 'static> {
    _lock: MutexGuard<'static, Option<S>>,
    ptr: NonNull<S>,
    _audit: Option<lock_audit::Guard>,
}

impl<S> LockedState<S> {
    #[inline(always)]
    pub fn from(lock: &'static Mutex<Option<S>>) -> Self {
        let mut lock = lock.lock().unwrap();
        let ptr = NonNull::from_mut(lock.as_mut().unwrap());
        Self {
            _lock: lock,
            ptr,
            _audit: None,
        }
    }

    #[inline(always)]
    pub fn from_ranked(lock: &'static Mutex<Option<S>>, rank: u8, name: &'static str) -> Self {
        let audit = lock_audit::push(rank, name);
        let mut lock = lock.lock().unwrap();
        let ptr = NonNull::from_mut(lock.as_mut().unwrap());
        Self {
            _lock: lock,
            ptr,
            _audit: Some(audit),
        }
    }

    pub fn from_or_init(lock: &'static Mutex<Option<S>>, init: impl FnOnce() -> S) -> Self {
        let mut lock = lock.lock().unwrap();
        let v = match lock.as_mut() {
            Some(value) => value,
            None => lock.get_or_insert_with(init),
        };
        let ptr = NonNull::from_mut(v);
        Self {
            _lock: lock,
            ptr,
            _audit: None,
        }
    }

    pub fn from_or_init_ranked(
        lock: &'static Mutex<Option<S>>,
        rank: u8,
        name: &'static str,
        init: impl FnOnce() -> S,
    ) -> Self {
        let audit = lock_audit::push(rank, name);
        let mut lock = lock.lock().unwrap();
        let v = match lock.as_mut() {
            Some(value) => value,
            None => lock.get_or_insert_with(init),
        };
        let ptr = NonNull::from_mut(v);
        Self {
            _lock: lock,
            ptr,
            _audit: Some(audit),
        }
    }
}

impl<S> std::ops::Deref for LockedState<S> {
    type Target = S;

    fn deref(&self) -> &Self::Target {
        // safety: _lock is holding the lock
        unsafe { self.ptr.as_ref() }
    }
}

impl<S> std::ops::DerefMut for LockedState<S> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // safety: _lock is holding the lock
        unsafe { self.ptr.as_mut() }
    }
}
