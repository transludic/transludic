//! Structures for working with HWND, HDC, etc. Windows handles.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

/// Where the values `alias` and `open` give out in a kernel table come from: a range of their
/// own, so that `key_of` tells any other handle from a duplicate with one comparison.
const ALIASES_FROM: u32 = 0x0800_0000;
const ALIASES_SPAN: u32 = 0x0400_0000;

/// The object each live alias of the kernel table names, for the tables beside it that are kept
/// by the object's own number. A leaf lock: nothing is locked under it.
static ALIAS_KEYS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

fn alias_keys() -> std::sync::MutexGuard<'static, BTreeMap<u32, u32>> {
    ALIAS_KEYS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The number kernel32 keeps `handle`'s object under: a duplicate's object's own, else `handle`.
/// Only for the tables of what belongs to the object; what belongs to a handle value (its
/// access and flags) stays under that value.
pub(crate) fn key_of(handle: u32) -> u32 {
    if handle.wrapping_sub(ALIASES_FROM) >= ALIASES_SPAN {
        return handle;
    }
    alias_keys().get(&(handle & !3)).copied().unwrap_or(handle)
}

/// In `aliases`: the object's own handle was closed while the object stays (CLOSED never is a
/// key, so every look-up through that handle misses).
const CLOSED: HANDLE = HANDLE(u32::MAX);
/// An alias's access when it has all of it.
pub const FULL_ACCESS: u32 = u32::MAX;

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
/// The handle an object is made with is its key. An alias (`alias`, `open`) is another handle
/// value for the same object with its own granted access, as Windows gives each DuplicateHandle
/// and Open* call a handle of its own (kernel32 OpenMutex with GENERIC_READ | GENERIC_WRITE: a
/// wait on that handle fails, though the creator's handle can wait). `get`/`get_mut` take a
/// handle value and resolve it; a closed one misses, the object's own handle too while aliases
/// keep the object. `object`/`object_mut` take the key, for holders of a reference of their own.
pub struct Handles<V> {
    map: HashMap<HANDLE, V>,
    /// alias -> (the object's own handle, the access granted to the alias), and the object's own
    /// handle -> (CLOSED, 0) once that value is closed
    aliases: HashMap<HANDLE, (HANDLE, u32)>,
    next: HANDLE,
    /// The next alias value of a kernel table.
    next_alias: u32,
    /// From one value `reserve` gives out to the next: 4 in a kernel table, whose handles have
    /// two tag bits (`slot`), else 1.
    step: u32,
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
            next_alias: ALIASES_FROM,
            step: 1,
            never: Default::default(),
        }
    }

    /// A table of kernel object handles from `start`, a multiple of 4: the low two bits of such
    /// a handle are the program's to use, and a handle with them set names the same object
    /// (Wine: kernel32 tests sync.c 1366-1400).
    pub fn kernel(start: u32) -> Self {
        Handles {
            step: 4,
            ..Self::new(start)
        }
    }

    /// The value the table knows `handle` by: without its tag bits, in a kernel table, if
    /// `handle` itself names nothing and the value without them does.
    pub fn slot(&self, handle: HANDLE) -> HANDLE {
        if handle.0 & 3 == 0 || self.step == 1 || self.knows(handle) {
            return handle;
        }
        let untagged = HANDLE(handle.0 & !3);
        if self.knows(untagged) {
            untagged
        } else {
            handle
        }
    }

    fn knows(&self, handle: HANDLE) -> bool {
        self.map.contains_key(&handle) || self.aliases.contains_key(&handle)
    }

    pub fn reserve(&mut self) -> HANDLE {
        loop {
            let handle = self.next;
            self.next = HANDLE::from_raw(self.next.to_raw().wrapping_add(self.step));
            // (A kernel table's aliases have values from ALIASES_FROM on, which are passed over
            // here while they are open.)
            let taken = handle.0 >= ALIASES_FROM && self.knows(handle);
            if !taken && (self.never.is_empty() || !self.never.contains(&handle)) {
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

    /// The object kept under `key`, whether or not its own handle is still open.
    pub fn object(&self, key: HANDLE) -> Option<&V> {
        self.map.get(&key)
    }

    pub fn object_mut(&mut self, key: HANDLE) -> Option<&mut V> {
        self.map.get_mut(&key)
    }

    /// The key of the object `handle` names: `handle`'s slot, or for an alias its object's; for
    /// a closed own handle a value that names nothing.
    pub fn resolve(&self, handle: HANDLE) -> HANDLE {
        let handle = self.slot(handle);
        match self.aliases.get(&handle) {
            Some(&(target, _)) => target,
            None => handle,
        }
    }

    /// The key a wait on `handle` uses from its start to its end (the handle may be closed
    /// meanwhile), a value that names nothing if it isn't open; None if `handle` was granted
    /// none of `needed`.
    pub fn wait_key(&self, handle: HANDLE, needed: u32) -> Option<HANDLE> {
        let handle = self.slot(handle);
        match self.aliases.get(&handle) {
            Some(&(target, access)) if target != CLOSED && access & needed == 0 => None,
            Some(&(target, _)) => Some(target),
            None => Some(handle),
        }
    }

    /// A new handle for the object `target` names, granted `access`. None if `target` isn't open.
    pub fn alias(&mut self, target: HANDLE, access: u32) -> Option<HANDLE> {
        let key = self.resolve(target);
        self.open(key, access)
    }

    /// A new handle for the object kept under `key`, granted `access`.
    pub fn open(&mut self, key: HANDLE, access: u32) -> Option<HANDLE> {
        if !self.map.contains_key(&key) {
            return None;
        }
        let handle = if self.step == 1 {
            self.reserve()
        } else {
            // Round the aliases' range again after its last value, past those still open.
            loop {
                let handle = HANDLE(self.next_alias);
                let next = self.next_alias.wrapping_add(self.step);
                self.next_alias = if next.wrapping_sub(ALIASES_FROM) < ALIASES_SPAN {
                    next
                } else {
                    ALIASES_FROM
                };
                if !self.knows(handle) && !self.never.contains(&handle) {
                    break handle;
                }
            }
        };
        self.aliases.insert(handle, (key, access));
        if self.step != 1 {
            alias_keys().insert(handle.0, key.0);
        }
        Some(handle)
    }

    /// The access an alias was granted; None for a handle with all access and for anything else.
    pub fn alias_access(&self, handle: HANDLE) -> Option<u32> {
        let handle = self.slot(handle);
        match self.aliases.get(&handle) {
            Some(&(target, access)) if target != CLOSED && access != FULL_ACCESS => Some(access),
            _ => None,
        }
    }

    /// Close the handle value `handle` (the object stays: see `has_handle` and `remove`),
    /// returning its object's key; None if it isn't open.
    pub fn close_value(&mut self, handle: HANDLE) -> Option<HANDLE> {
        let handle = self.slot(handle);
        match self.aliases.get(&handle) {
            Some(&(CLOSED, _)) => None,
            Some(&(key, _)) => {
                self.aliases.remove(&handle);
                if self.step != 1 {
                    alias_keys().remove(&handle.0);
                }
                Some(key)
            }
            None if self.map.contains_key(&handle) => {
                self.aliases.insert(handle, (CLOSED, 0));
                Some(handle)
            }
            None => None,
        }
    }

    /// Whether any handle to the object under `key` is open, `but` not counted.
    pub fn has_handle(&self, key: HANDLE, but: Option<HANDLE>) -> bool {
        let but = but.map(|h| self.slot(h));
        let own = but != Some(key) && !matches!(self.aliases.get(&key), Some(&(CLOSED, _)));
        own || self
            .aliases
            .iter()
            .any(|(&h, &(target, _))| target == key && Some(h) != but)
    }

    pub fn iter(&self) -> impl Iterator<Item = (HANDLE, &V)> {
        self.map.iter().map(|(k, v)| (*k, v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (HANDLE, &mut V)> {
        self.map.iter_mut().map(|(k, v)| (*k, v))
    }

    /// Remove an object by its own handle; its aliases go with it.
    pub fn remove(&mut self, handle: HANDLE) -> Option<V> {
        let handle = self.slot(handle);
        let v = self.map.remove(&handle);
        if v.is_some() && !self.aliases.is_empty() {
            let kernel = self.step != 1;
            self.aliases.retain(|&alias, &mut (target, _)| {
                let gone = target == handle || alias == handle;
                if gone && kernel && alias != handle {
                    alias_keys().remove(&alias.0);
                }
                !gone
            });
        }
        v
    }
}
