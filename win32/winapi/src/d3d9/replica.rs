//! THESEUS_D3D9_CS phase 1b: the render thread's own copy of the device state, so deferred
//! commands never read the game thread's `State` or guest memory (crender-NOTES.md "Where to cut").
//!
//! wined3d keeps the device state twice for the same reason (cs.c: the device's state is the
//! application's view, `cs->state` the one the CS thread renders from, fed by ordered set_*
//! commands; read for the design only, this is our own structure). Instead of a command per Set*
//! (State has ~60 fields written from ~150 places), every command the backend runs is preceded
//! by a delta posted in order:
//! - device fields: the small ones compared with the copy last sent; the big ones (constant
//!   arrays, transforms, lights, per-stage states: `Synced`) sent only when written since, so a
//!   draw that changed nothing costs no memcmp of KBs (DXVK d3d9's dirty flags, the same idea);
//! - objects: the ids written since the last delta (`Objects` records every `get_mut`, `insert`,
//!   `remove`), cloned in with the guest bytes the backend will read for them (the "copy" class:
//!   new objects whole, locked buffer ranges, written surfaces). Their dirty bookkeeping moves to
//!   the replica with them (game side cleared), so the backend uploads them there, once.
//!
//! An object still locked (`locks != 0`, LockRect/LockBox/buffer Lock) is sent at its Unlock:
//! its bytes aren't final until then. A draw that reads a buffer still locked (a stream or the
//! indices; the debug runtime refuses it, the retail one and Wine draw from the memory as it
//! stands, and so does the flag-off path) gets that buffer's locked ranges as they stand
//! (`diff_drawing`); its bookkeeping stays, so the Unlock's delta sends the final bytes.

use super::{Kind, Object, State};
use crate::fxhash::FxHashMap as HashMap;
use std::collections::BTreeMap;

/// A device field that marks itself written: `DerefMut` sets `dirty`, so `Mirror::diff` sends
/// only the fields written since the last delta instead of comparing every field (the constant
/// arrays, transforms, lights: KBs per draw, ~480 draws a frame in Crysis). DXVK's d3d9 does the
/// same with its dirty flags (D3D9DeviceEx: Set* marks, the draw emits CS commands for the dirty
/// state only). Reads (`Deref`) don't mark.
#[derive(Default, Clone, Debug)]
pub struct Synced<T> {
    v: T,
    dirty: bool,
}

impl<T> Synced<T> {
    pub fn new(v: T) -> Synced<T> {
        Synced { v, dirty: true }
    }
    /// Whether it was written since the last call; clears the mark.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
}

impl<T> From<T> for Synced<T> {
    fn from(v: T) -> Synced<T> {
        Synced::new(v)
    }
}

impl<T> std::ops::Deref for Synced<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.v
    }
}

impl<T> std::ops::DerefMut for Synced<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.dirty = true;
        &mut self.v
    }
}

impl<T: PartialEq> PartialEq for Synced<T> {
    fn eq(&self, o: &Synced<T>) -> bool {
        self.v == o.v
    }
}

#[cfg(test)]
thread_local! {
    /// Unit tests (tests_replica_unit.rs): record object writes without a render thread.
    pub static RECORD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether object writes are recorded: game side with the stream on.
fn recording() -> bool {
    #[cfg(test)]
    if RECORD.get() {
        return true;
    }
    super::cs::deferring()
}

/// `State::objects`: a map that records which ids were written (only with the stream on, and
/// only game side: the replica's own writes are its upload bookkeeping).
pub struct Objects {
    map: HashMap<u32, Object>,
    touched: Vec<u32>,
    gone: Vec<u32>,
    /// Which State this is: a Mirror that last saw another one starts over (tests make many).
    epoch: u64,
}

impl Default for Objects {
    fn default() -> Objects {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Objects {
            map: HashMap::default(),
            touched: Vec::new(),
            gone: Vec::new(),
            epoch: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }
}

impl std::ops::Deref for Objects {
    type Target = HashMap<u32, Object>;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl Objects {
    /// The objects still locked, while recording (a Lock touches its object, and diff keeps a
    /// held one touched until its Unlock): a short list, cheap to scan per draw.
    pub fn held(&self) -> impl Iterator<Item = u32> + '_ {
        self.touched
            .iter()
            .copied()
            .filter(|k| self.map.get(k).is_some_and(|o| o.locks != 0))
    }

    fn touch(&mut self, k: u32) {
        if recording() {
            self.touched.push(k);
        }
    }
    pub fn get_mut(&mut self, k: &u32) -> Option<&mut Object> {
        self.touch(*k);
        self.map.get_mut(k)
    }
    pub fn insert(&mut self, k: u32, o: Object) -> Option<Object> {
        self.touch(k);
        self.map.insert(k, o)
    }
    pub fn remove(&mut self, k: &u32) -> Option<Object> {
        if recording() {
            self.gone.push(*k);
        }
        self.map.remove(k)
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut Object> {
        if recording() {
            self.touched.extend(self.map.keys().copied());
        }
        self.map.values_mut()
    }
}

/// The part of `b` (copied from guest address `base`) at addr..addr+len, if it holds all of it.
fn part(addr: u32, len: usize, base: u32, b: &[u8]) -> Option<&[u8]> {
    let off = addr.checked_sub(base)? as usize;
    b.get(off..off.checked_add(len)?)
}

/// Guest bytes copied for the render thread, by object: (guest address, bytes). Reads are
/// answered from the object whose copy holds the whole range.
#[derive(Default)]
pub struct Shadow {
    objs: HashMap<u32, (u32, Vec<u8>)>,
    by_addr: BTreeMap<(u32, u32), ()>,
    /// The current command's own copies (a DrawPrimitiveUP's vertices and indices).
    pub extra: Vec<(u32, Vec<u8>)>,
}

impl Shadow {
    pub fn bytes(&self, addr: u32, len: usize) -> Option<&[u8]> {
        for (base, b) in &self.extra {
            if let Some(p) = part(addr, len, *base, b) {
                return Some(p);
            }
        }
        // Objects starting at or below addr, nearest first (levels sit inside no other copy;
        // a few aliases at most).
        for (&(base, obj), _) in self.by_addr.range(..=(addr, u32::MAX)).rev().take(8) {
            if let Some((_, b)) = self.objs.get(&obj)
                && let Some(p) = part(addr, len, base, b)
            {
                return Some(p);
            }
        }
        None
    }
    /// As `bytes`, but a range running past the end of the copy holding `addr` is cut at that
    /// end (None if no copy holds `addr`).
    pub fn bytes_upto(&self, addr: u32, len: usize) -> Option<&[u8]> {
        if let Some(b) = self.bytes(addr, len) {
            return Some(b);
        }
        for (base, b) in &self.extra {
            if let Some(off) = addr.checked_sub(*base)
                && let Some(p) = b.get(off as usize..)
                && !p.is_empty()
            {
                return Some(p.get(..len).unwrap_or(p));
            }
        }
        for (&(base, obj), _) in self.by_addr.range(..=(addr, u32::MAX)).rev().take(8) {
            if let Some((_, b)) = self.objs.get(&obj)
                && let Some(p) = b.get(addr.wrapping_sub(base) as usize..)
                && !p.is_empty()
            {
                // A copy shorter than `len` is returned whole.
                return Some(p.get(..len).unwrap_or(p));
            }
        }
        None
    }
    fn drop_obj(&mut self, obj: u32) {
        if let Some((base, _)) = self.objs.remove(&obj) {
            self.by_addr.remove(&(base, obj));
        }
    }
    fn write(&mut self, obj: u32, base: u32, size: u32, off: u32, bytes: &[u8]) {
        if self
            .objs
            .get(&obj)
            .is_none_or(|(b, v)| *b != base || v.len() != size as usize)
        {
            self.drop_obj(obj);
            self.objs.insert(obj, (base, vec![0; size as usize]));
            self.by_addr.insert((base, obj), ());
        }
        let off = off as usize;
        if let Some((_, v)) = self.objs.get_mut(&obj)
            && let Some(dst) = off
                .checked_add(bytes.len())
                .and_then(|end| v.get_mut(off..end))
        {
            // (Same length by construction: the range was cut to the bytes' length.)
            for (d, b) in dst.iter_mut().zip(bytes) {
                *d = *b;
            }
        }
    }
}

/// The render thread's state: the replica the backend draws from, and the guest bytes.
#[derive(Default)]
pub struct Replica {
    pub st: State,
    pub shadow: Shadow,
}

/// Game side: what was last sent (device fields) and which objects the replica has.
#[derive(Default)]
pub struct Mirror {
    last: State,
    /// The objects the replica has, with the data address its copy is of (0: none yet).
    known: HashMap<u32, u32>,
    /// The `Objects::epoch` of the State last diffed (0: none yet).
    epoch: u64,
    /// Locked levels (surfaces, volumes) sent for a draw that samples them, by the lock
    /// (`Object::lock_gen`) they were sent in: the next draws under the same lock get nothing
    /// (issue 2387: a level sampled by 200 draws was copied and uploaded 200 times; flag off
    /// uploads it once, at the first). Cleared when its unlocked state is sent.
    sent_held: HashMap<u32, u32>,
}

type Set = Box<dyn FnOnce(&mut State) + Send>;

/// One ordered update of the replica.
#[derive(Default)]
pub struct Delta {
    /// Another State than the last delta's (see Objects::epoch): the replica starts over.
    reset: bool,
    sets: Vec<Set>,
    gone: Vec<u32>,
    objs: Vec<(u32, Object)>,
    /// (object, guest base, object size, offset, bytes)
    bytes: Vec<(u32, u32, u32, u32, Vec<u8>)>,
}

impl Delta {
    /// (fields sent, objects sent, bytes copied): cs.rs's per-present counters.
    pub fn size(&self) -> (usize, usize, usize) {
        let bytes = self.bytes.iter().map(|b| b.4.len()).sum();
        (self.sets.len(), self.objs.len(), bytes)
    }
    pub fn is_empty(&self) -> bool {
        !self.reset && self.sets.is_empty() && self.gone.is_empty() && self.objs.is_empty()
    }
}

/// The device fields the replica copies (everything but the objects, the game-side-only
/// bookkeeping and `uploaded`, which the render side writes). The destructuring in `diff` makes
/// a new State field a compile error here until it is classed.
macro_rules! synced {
    // (compared with the copy last sent: small values), (Synced<_>: sent when marked written)
    ($m:ident) => {
        $m!(
            (
                d3d,
                device,
                swapchain,
                present_params,
                creation,
                backbuffer,
                depth_stencil,
                in_scene,
                render_targets,
                color_key,
                material,
                scissor,
                clip_planes,
                current_palette,
                use_decl,
                legacy_lighting,
                auto_depth,
                chain_presents,
                stream_freq,
                indices,
                software_vp,
                base_vertex_index,
                d3d8,
                vertex_declaration,
                fvf,
                vertex_shader,
                pixel_shader,
                viewport,
                frames,
                draws
            ),
            (
                render_states,
                stage_states,
                sampler_states,
                transforms,
                vs_const_f,
                ps_const_f,
                vs_const_i,
                ps_const_i,
                vs_const_b,
                ps_const_b,
                autogen_dirty,
                lights,
                palettes,
                palette_versions,
                screen_palette,
                textures,
                streams,
                fvf_decls
            )
        )
    };
}

impl Mirror {
    /// The changes since the last delta; clears the game side's dirty bookkeeping of the objects
    /// sent (the replica uploads them). `mem` reads the guest bytes sent with them.
    pub fn diff(&mut self, st: &mut State, mem: &dyn Fn(u32, usize) -> Option<Vec<u8>>) -> Delta {
        self.diff_drawing(st, mem, &[])
    }

    /// `diff` for a draw reading the objects `drawn`: those still locked go as they stand.
    pub fn diff_drawing(
        &mut self,
        st: &mut State,
        mem: &dyn Fn(u32, usize) -> Option<Vec<u8>>,
        drawn: &[u32],
    ) -> Delta {
        let mut d = Delta::default();
        // Every State field is either synced or named here: a new one is a compile error.
        macro_rules! exhaustive {
            (($($f:ident),*), ($($g:ident),*)) => {
                let State {
                    objects: _,
                    device_gen: _,
                    queries: _,
                    draw_samples: _,
                    cursor_visible: _,
                    cursor_set: _,
                    stateblocks: _,
                    recording: _,
                    private_data: _,
                    uploaded: _,
                    copies_dropped: _,
                    copies_restored: _,
                    $($f: _,)*
                    $($g: _),*
                } = st;
            };
        }
        synced!(exhaustive);
        if st.objects.epoch != self.epoch {
            *self = Mirror {
                epoch: st.objects.epoch,
                ..Mirror::default()
            };
            d.reset = true;
            let objs = &mut st.objects;
            objs.gone.clear();
            objs.touched = objs.map.keys().copied().collect();
        }
        let reset = d.reset;
        macro_rules! each {
            (($($f:ident),*), ($($g:ident),*)) => {
                $(
                    if reset || st.$f != self.last.$f {
                        self.last.$f = st.$f.clone();
                        let v = st.$f.clone();
                        d.sets.push(Box::new(move |r: &mut State| r.$f = v));
                    }
                )*
                $(
                    if st.$g.take_dirty() || reset {
                        let v = st.$g.clone();
                        d.sets.push(Box::new(move |r: &mut State| r.$g = v));
                    }
                )*
            };
        }
        synced!(each);
        let objs = &mut st.objects;
        for k in std::mem::take(&mut objs.gone) {
            self.sent_held.remove(&k);
            if self.known.remove(&k).is_some() {
                d.gone.push(k);
            }
        }
        let mut touched = std::mem::take(&mut objs.touched);
        touched.sort_unstable();
        touched.dedup();
        for k in touched {
            let Some(o) = objs.map.get_mut(&k) else {
                continue;
            };
            let held = o.locks != 0;
            // A level, not a buffer: a locked buffer a draw reads still goes to every such
            // draw (its locked ranges, Object::locked, not the whole buffer).
            let level = matches!(o.kind, Some(Kind::Surface | Kind::Volume));
            if held {
                objs.touched.push(k);
                if !drawn.contains(&k) {
                    continue;
                }
                if level
                    && self.sent_held.get(&k) == Some(&o.lock_gen)
                    && self.known.get(&k) == Some(&o.data)
                {
                    continue;
                }
            } else {
                self.sent_held.remove(&k);
            }
            // New to the replica, or its memory came or moved since it was sent: memory made
            // on first use (a first Lock with D3DLOCK_READONLY marks nothing dirty, and Wine's
            // add_dirty_rect_test fills a managed texture so, then draws it) or a dropped copy
            // restored. The replica's copy then is of the old address or none.
            let new = self.known.insert(k, o.data) != Some(o.data);
            if o.data != 0 && o.size != 0 {
                let mut put = |off: u32, len: u32| {
                    let len = len.min(o.size.saturating_sub(off));
                    if len != 0
                        && let Some(b) = mem(o.data.wrapping_add(off), len as usize)
                    {
                        d.bytes.push((k, o.data, o.size, off, b));
                    }
                };
                if new || o.locked_default || (o.dirty && o.locked.is_empty()) {
                    put(0, o.size);
                } else {
                    for &(off, len) in &o.locked {
                        put(off, len);
                    }
                }
            }
            d.objs.push((k, o.clone()));
            if held {
                // (Sent as it stands for a draw; the Unlock's delta sends it again.)
                if level {
                    self.sent_held.insert(k, o.lock_gen);
                }
                continue;
            }
            if o.pool != super::D3DPOOL_SYSTEMMEM {
                o.dirty = false;
                o.dirty_rows = None;
                o.dirty_rect = None;
            }
            o.locked.clear();
            o.discarded = false;
            o.locked_default = false;
        }
        d
    }
}

/// The rows still to upload when an object's pending (dirty, rows) meets a newer one (Replica::
/// apply): rows are (first, last), meaningful only with dirty; None with dirty is the whole
/// level and absorbs any rows (as d3d6's Unlock merges them, d3d6/mod.rs). A clean side adds
/// nothing.
pub(crate) fn merge_rows(
    old: (bool, Option<(u32, u32)>),
    new: (bool, Option<(u32, u32)>),
) -> Option<(u32, u32)> {
    match (old, new) {
        ((false, _), (_, n)) => n,
        ((true, o), (false, _)) => o,
        ((true, Some((a, b))), (true, Some((c, d)))) => Some((a.min(c), b.max(d))),
        ((true, _), (true, _)) => None,
    }
}

impl Replica {
    /// Apply a delta (render thread, in order). Dirty bookkeeping is merged: what the replica
    /// hasn't uploaded yet stays pending beside the new.
    pub fn apply(&mut self, d: Delta) {
        if d.reset {
            *self = Replica::default();
        }
        for s in d.sets {
            s(&mut self.st);
        }
        for k in d.gone {
            self.st.objects.map.remove(&k);
            self.shadow.drop_obj(k);
        }
        for (k, mut o) in d.objs {
            if let Some(old) = self.st.objects.map.get(&k) {
                o.dirty_rows = merge_rows((old.dirty, old.dirty_rows), (o.dirty, o.dirty_rows));
                o.dirty_rect = match (old.dirty, o.dirty) {
                    (false, _) => o.dirty_rect,
                    (true, false) => old.dirty_rect,
                    (true, true) => super::union_rect(old.dirty_rect, o.dirty_rect),
                };
                o.dirty |= old.dirty;
                o.discarded |= old.discarded;
                o.locked_default |= old.locked_default;
                let mut locked = old.locked.clone();
                locked.extend_from_slice(&o.locked);
                if locked.len() > 16 {
                    let lo = locked.iter().map(|l| l.0).min().unwrap_or(0);
                    let hi = locked
                        .iter()
                        .map(|l| l.0.saturating_add(l.1))
                        .max()
                        .unwrap_or(0);
                    locked = vec![(lo, hi.saturating_sub(lo))];
                }
                o.locked = locked;
            }
            self.st.objects.map.insert(k, o);
        }
        for (k, base, size, off, b) in d.bytes {
            self.shadow.write(k, base, size, off, &b);
        }
    }
}

#[cfg(test)]
impl Replica {
    /// Where the replica differs from the game's State (tests_d3d9_replica.rs): synced fields,
    /// objects (bar the dirty bookkeeping, which moves to the replica), and buffers whose
    /// copied bytes aren't the guest memory's. Locked objects are the game's until Unlock.
    pub fn mismatches(&self, game: &State, mem: &runtime::Memory<'_>) -> Vec<String> {
        let mut out = Vec::new();
        macro_rules! each {
            (($($f:ident),*), ($($g:ident),*)) => {$(
                if game.$f != self.st.$f {
                    out.push(stringify!($f).to_string());
                }
            )*$(
                if game.$g != self.st.$g {
                    out.push(stringify!($g).to_string());
                }
            )*};
        }
        synced!(each);
        let plain = |o: &Object| {
            let mut o = o.clone();
            if o.pool != super::D3DPOOL_SYSTEMMEM {
                o.dirty = false;
                o.dirty_rows = None;
                o.dirty_rect = None;
            }
            o.locked.clear();
            o.discarded = false;
            o.locked_default = false;
            format!("{o:?}")
        };
        for (k, o) in game.objects.iter() {
            if o.locks != 0 {
                continue;
            }
            match self.st.objects.get(k) {
                None => out.push(format!("object {k:#x} missing")),
                Some(r) if plain(r) != plain(o) => out.push(format!("object {k:#x} differs")),
                Some(_) => {}
            }
            let buffer = matches!(
                o.kind,
                Some(super::Kind::VertexBuffer | super::Kind::IndexBuffer)
            );
            if buffer && o.data != 0 && o.size != 0 {
                let guest = crate::guest::bytes(mem, o.data, o.size as usize);
                if guest.is_some() && self.shadow.bytes(o.data, o.size as usize) != guest {
                    out.push(format!("buffer {k:#x} bytes differ"));
                }
            }
        }
        for k in self.st.objects.keys() {
            if !game.objects.contains_key(k) {
                out.push(format!("object {k:#x} not freed"));
            }
        }
        out
    }
}
