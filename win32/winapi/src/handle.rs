//! Structures for working with HWND, HDC, etc. Windows handles.

use std::collections::HashMap;

/// Nullability: following Windows, a given HWND can be null.  We don't attempt to work with
/// Option<HWND> instead etc. for two reasons:
/// 1. Many Windows APIs are not especially clear on nullability.
/// 2. Handles can be either null or invalid, two different states!
#[derive(
    Copy,
    Clone,
    Default,
    Hash,
    Eq,
    PartialEq,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
)]
pub struct HANDLE(u32);

impl HANDLE {
    pub const fn from_raw(raw: u32) -> Self {
        HANDLE(raw)
    }
    pub fn to_raw(&self) -> u32 {
        self.0
    }

    // Handles have both null and invalid states, whoopsie.
    // https://devblogs.microsoft.com/oldnewthing/20040302-00/?p=40443
    pub fn null() -> Self {
        Self::from_raw(0)
    }
    pub fn invalid() -> Self {
        Self::from_raw(-1i32 as u32)
    }
    pub fn is_null(&self) -> bool {
        self.0 == 0
    }
    pub fn is_invalid(&self) -> bool {
        self.0 == -1i32 as u32
    }
    pub fn is_null_or_invalid(&self) -> bool {
        self.is_null() || self.is_invalid()
    }

    pub fn to_option(self) -> Option<Self> {
        if self.is_null() || self.is_invalid() {
            None
        } else {
            Some(self)
        }
    }
}

impl std::fmt::Debug for HANDLE {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_null() {
            return f.write_str("(null)");
        } else if self.is_invalid() {
            return f.write_str("(invalid)");
        }
        f.write_fmt(format_args!("HANDLE({:x})", self.0))
    }
}

impl crate::dllexport::FromABIParam for HANDLE {
    fn from_abi(val: u32) -> Self {
        Self::from_raw(val)
    }
}

impl Into<crate::dllexport::ABIReturn> for HANDLE {
    fn into(self) -> crate::dllexport::ABIReturn {
        self.0.into()
    }
}

/// Maintains a mapping of HANDLE -> V, vending out new handles.
///
/// A handle is normally its object's key. An alias (`alias`) is a second handle value for the
/// same object with its own granted access, as Windows gives each Open* call a handle of its
/// own (kernel32 OpenMutex with GENERIC_READ | GENERIC_WRITE: a wait on that handle fails,
/// though the creator's handle can wait). `get`/`get_mut` resolve an alias to its object.
pub struct Handles<V> {
    map: HashMap<HANDLE, V>,
    /// alias -> (the object's own handle, the access granted to the alias)
    aliases: HashMap<HANDLE, (HANDLE, u32)>,
    next: HANDLE,
    /// Values `reserve` passes over (`never_issue`).
    never: std::collections::HashSet<HANDLE>,
}

impl<V> Default for Handles<V> {
    fn default() -> Self {
        Self::new(1)
    }
}

impl<V> Handles<V> {
    pub fn new(start: u32) -> Self {
        Handles {
            map: HashMap::default(),
            aliases: HashMap::default(),
            next: HANDLE::from_raw(start),
            never: Default::default(),
        }
    }

    pub fn reserve(&mut self) -> HANDLE {
        loop {
            let handle = self.next;
            self.next = HANDLE::from_raw(self.next.to_raw() + 1);
            if self.never.is_empty() || !self.never.contains(&handle) {
                return handle;
            }
        }
    }

    /// Keep `handle` from ever being given out here: a number this process was told about but
    /// has no object for (kernel32/startinfo.rs: the handles in the block of descriptors a
    /// parent's C runtime passed, which the child doesn't inherit), so that it stays an invalid
    /// handle instead of becoming some later object's. False, and nothing kept, if it names an
    /// object or an alias here already.
    pub fn never_issue(&mut self, handle: HANDLE) -> bool {
        if self.map.contains_key(&handle) || self.aliases.contains_key(&handle) {
            return false;
        }
        self.never.insert(handle);
        true
    }

    pub fn set(&mut self, handle: HANDLE, t: V) {
        self.map.insert(handle, t);
    }

    pub fn add(&mut self, t: V) -> HANDLE {
        let handle = self.reserve();
        self.set(handle, t);
        handle
    }

    pub fn get(&self, handle: HANDLE) -> Option<&V> {
        self.map.get(&self.resolve(handle))
    }

    pub fn get_mut(&mut self, handle: HANDLE) -> Option<&mut V> {
        let handle = self.resolve(handle);
        self.map.get_mut(&handle)
    }

    /// The object's own handle: `handle` itself unless it is an alias.
    pub fn resolve(&self, handle: HANDLE) -> HANDLE {
        match self.aliases.get(&handle) {
            Some(&(target, _)) => target,
            None => handle,
        }
    }

    /// A new handle for the object of `target` (resolved first), granted only `access`.
    /// None if there is no such object.
    pub fn alias(&mut self, target: HANDLE, access: u32) -> Option<HANDLE> {
        let target = self.resolve(target);
        if !self.map.contains_key(&target) {
            return None;
        }
        let handle = self.reserve();
        self.aliases.insert(handle, (target, access));
        Some(handle)
    }

    /// The access an alias was granted; None for an object's own handle (all access) and for
    /// anything else.
    pub fn alias_access(&self, handle: HANDLE) -> Option<u32> {
        self.aliases.get(&handle).map(|&(_, access)| access)
    }

    /// Drop an alias (its CloseHandle), returning its object's handle; None if `handle` isn't one.
    pub fn remove_alias(&mut self, handle: HANDLE) -> Option<HANDLE> {
        self.aliases.remove(&handle).map(|(target, _)| target)
    }

    pub fn iter(&self) -> impl Iterator<Item = (HANDLE, &V)> {
        self.map.iter().map(|(k, v)| (*k, v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (HANDLE, &mut V)> {
        self.map.iter_mut().map(|(k, v)| (*k, v))
    }

    /// Remove an object by its own handle; its aliases go with it.
    pub fn remove(&mut self, handle: HANDLE) -> Option<V> {
        let v = self.map.remove(&handle);
        if v.is_some() && !self.aliases.is_empty() {
            self.aliases.retain(|_, (target, _)| *target != handle);
        }
        v
    }
}
