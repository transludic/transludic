#[cfg(any(debug_assertions, test))]
use std::cell::RefCell;
#[cfg(test)]
use std::sync::atomic::AtomicU64;
#[cfg(not(target_os = "linux"))]
use std::sync::{Condvar, PoisonError};
use std::{
    cell::Cell,
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

use crate::locked_state::LockedState;

pub mod clipper;
pub mod ddraw;
mod ddraw1;
mod ddraw2;
mod ddraw7;
mod flip_chain;
pub mod focus_window;
pub mod methods;
#[cfg(test)]
mod nolock_ddraw_tests;
pub mod palette;
mod present_origin;
mod rgba;
pub mod surface;
mod surface1;
mod surface7;
#[cfg(test)]
mod tests_attach;
#[cfg(test)]
mod tests_caps;
#[cfg(test)]
mod tests_clipper_vtable;
#[cfg(test)]
mod tests_color_key;
#[cfg(test)]
mod tests_coop_versions;
#[cfg(test)]
mod tests_cubemap;
#[cfg(test)]
mod tests_cubemap_release;
#[cfg(test)]
mod tests_dc_pitch;
#[cfg(test)]
mod tests_ddraw2;
#[cfg(test)]
mod tests_depth_fill;
#[cfg(test)]
mod tests_display_change;
#[cfg(test)]
mod tests_display_mode;
#[cfg(test)]
mod tests_dxt_create;
#[cfg(test)]
mod tests_enum_surfaces;
#[cfg(test)]
mod tests_exclusive_mode;
#[cfg(test)]
mod tests_flip_detach_ref;
#[cfg(test)]
mod tests_flip_texture;
#[cfg(test)]
mod tests_focus_window;
#[cfg(test)]
mod tests_getdc;
#[cfg(test)]
mod tests_getdc_lock;
#[cfg(test)]
mod tests_lock_desc_size;
#[cfg(test)]
mod tests_lock_rect;
#[cfg(test)]
mod tests_lost_device;
#[cfg(test)]
mod tests_lost_lock;
#[cfg(test)]
mod tests_pitch;
#[cfg(test)]
mod tests_present_origin;
#[cfg(test)]
mod tests_primary_palette;
#[cfg(test)]
mod tests_primary_present;
#[cfg(test)]
mod tests_raster;
#[cfg(test)]
mod tests_replaced_teardown;
#[cfg(test)]
mod tests_review_fixes;
#[cfg(test)]
mod tests_scanline_ifaces;
#[cfg(test)]
mod tests_setfocuswindow;
#[cfg(test)]
mod tests_to_rgba;
#[cfg(test)]
mod tests_two_objects;
#[cfg(test)]
mod tests_vidmem;
pub mod types;
#[cfg(test)]
mod wine_probe_tests;
#[cfg(test)]
mod wine_probe_tests_enum;

pub use clipper::IDirectDrawClipper;
pub use ddraw::*;
pub use ddraw1::*;
pub use ddraw2::*;
pub use ddraw7::*;
pub use palette::{IDirectDrawPalette, Palette};
pub use surface1::*;
pub use surface7::*;
pub use types::DD;

pub const VTABLES: [(&'static str, &[&str]); 12] = [
    ("IDirectDraw", IDirectDraw::VTABLE_ENTRIES),
    ("IDirectDrawSurface", IDirectDrawSurface::VTABLE_ENTRIES),
    ("IDirectDraw7", IDirectDraw7::VTABLE_ENTRIES),
    ("IDirectDrawSurface7", IDirectDrawSurface7::VTABLE_ENTRIES),
    ("IDirectDrawPalette", IDirectDrawPalette::VTABLE_ENTRIES),
    ("IDirectDraw2", IDirectDraw2::VTABLE_ENTRIES),
    ("IDirectDraw4", IDirectDraw4::VTABLE_ENTRIES),
    ("IDirectDrawSurface2", IDirectDrawSurface2::VTABLE_ENTRIES),
    ("IDirectDrawSurface3", IDirectDrawSurface3::VTABLE_ENTRIES),
    ("IDirectDrawSurface4", IDirectDrawSurface4::VTABLE_ENTRIES),
    ("IDirectDrawClipper", IDirectDrawClipper::VTABLE_ENTRIES),
    (
        "IDirectDrawGammaControl",
        IDirectDrawGammaControl::VTABLE_ENTRIES,
    ),
];

#[repr(C)]
#[derive(PartialEq, zerocopy::FromBytes)]
pub struct GUID(pub (u32, u16, u16, [u8; 8]));

impl std::fmt::Debug for GUID {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:04x}-",
            self.0.0,
            self.0.1,
            self.0.2,
            u16::from_le_bytes(self.0.3[..2].try_into().unwrap())
        )?;
        for b in &self.0.3[2..] {
            write!(f, "{:02x}", b)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct State {
    pub ddraw: Option<DirectDraw>,
    /// Earlier DirectDraw objects a later DirectDrawCreate replaced while they were still
    /// referenced: their interfaces stay callable with their own settings (get_ddraw, AddRef,
    /// Release, QueryInterface). What goes through `ddraw_iface` (d3dim's IDirect3D*, a
    /// surface's GetDDInterface, GetSurfaceFromDC) answers for the current object (faked! in
    /// `create`).
    pub replaced: Vec<DirectDraw>,
    /// Live surfaces keyed by their creation interface (`Surface::addr`).
    pub surfaces: HashMap<u32, Surface>,
    /// Map from any live surface COM interface pointer (`this`) to `Surface::addr`.
    pub surf_ifaces: HashMap<u32, u32>,
    /// Live palettes keyed by COM pointer (`Palette::addr`).
    pub palettes: HashMap<u32, Palette>,
    /// Live clippers keyed by COM pointer.
    pub clippers: HashMap<u32, clipper::Clipper>,
    /// Surfaces that currently have a GetDC DC out: `(Surface::addr, HDC)`.
    pub surface_dcs: Vec<(u32, crate::gdi32::HDC)>,
}

impl State {
    /// The live DirectDraw object of a generation (the object a surface was made by,
    /// Surface::ddraw_generation), current or replaced.
    pub fn ddraw_of_generation(&self, generation: u64) -> Option<&DirectDraw> {
        self.ddraw
            .as_ref()
            .filter(|dd| dd.generation == generation)
            .or_else(|| self.replaced.iter().find(|dd| dd.generation == generation))
    }

    pub fn ddraw_of_generation_mut(&mut self, generation: u64) -> Option<&mut DirectDraw> {
        if self
            .ddraw
            .as_ref()
            .is_some_and(|dd| dd.generation == generation)
        {
            return self.ddraw.as_mut();
        }
        self.replaced
            .iter_mut()
            .find(|dd| dd.generation == generation)
    }

    /// The live DirectDraw object `ptr` is an interface of, or None (a released or unknown
    /// object: callers answer DDERR_INVALIDOBJECT).
    pub fn get_ddraw(&self, ptr: u32) -> Option<&DirectDraw> {
        if ptr == 0 {
            return None;
        }
        self.ddraw
            .as_ref()
            .filter(|dd| dd.ifaces.contains(&ptr))
            .or_else(|| self.replaced.iter().find(|dd| dd.ifaces.contains(&ptr)))
    }

    pub fn get_ddraw_mut(&mut self, ptr: u32) -> Option<&mut DirectDraw> {
        if ptr == 0 {
            return None;
        }
        if self
            .ddraw
            .as_ref()
            .is_some_and(|dd| dd.ifaces.contains(&ptr))
        {
            return self.ddraw.as_mut();
        }
        self.replaced.iter_mut().find(|dd| dd.ifaces.contains(&ptr))
    }

    /// Resolve any live surface COM interface pointer `this` to `(Surface::addr, SurfIface)`.
    pub fn surface_addr(&self, this: u32) -> Option<(u32, SurfIface)> {
        let &addr = self.surf_ifaces.get(&this)?;
        let s = self.surfaces.get(&addr)?;
        let i = s.ifaces.iter().position(|&a| a == this)?;
        let iface = SurfIface::ALL.get(i).copied()?;
        Some((addr, iface))
    }

    pub fn surface(&self, addr: u32) -> Option<&Surface> {
        self.surfaces.get(&addr)
    }

    pub fn surface_mut(&mut self, addr: u32) -> Option<&mut Surface> {
        self.surfaces.get_mut(&addr)
    }

    pub fn insert_surface(&mut self, surf: Surface) {
        let addr = surf.addr;
        for a in surf.ifaces.0 {
            if a != 0 {
                self.surf_ifaces.insert(a, addr);
            }
        }
        self.surfaces.insert(addr, surf);
    }

    pub fn remove_surface(&mut self, addr: u32) -> Option<Surface> {
        let surf = self.surfaces.remove(&addr)?;
        for a in surf.ifaces.0 {
            if a != 0 {
                self.surf_ifaces.remove(&a);
            }
        }
        Some(surf)
    }

    /// The surface after `addr` in its flip ring (Wine's complex_array[0]).
    pub fn complex_next(&self, addr: u32) -> Option<u32> {
        let s = self.surfaces.get(&addr)?;
        let candidate = s
            .flip_next
            .filter(|n| self.surfaces.contains_key(n))
            .or_else(|| s.attached.filter(|n| self.surfaces.contains_key(n)))
            .or_else(|| s.ring_root.filter(|n| self.surfaces.contains_key(n)));
        candidate
    }

    /// Make `next` the surface after `addr` in its flip ring.
    pub fn set_complex_next(&mut self, addr: u32, next: Option<u32>) {
        let own = self.surfaces.get(&addr).and_then(|s| {
            s.attached
                .filter(|n| self.surfaces.contains_key(n))
                .or_else(|| s.ring_root.filter(|n| self.surfaces.contains_key(n)))
        });
        let link = match (next, own) {
            (Some(n), Some(o)) if n == o => None,
            (n, _) => n,
        };
        if let Some(s) = self.surfaces.get_mut(&addr) {
            s.flip_next = link;
        }
    }

    /// Whether surface `addr` is lost (Wine: ddraw_surface_is_lost).
    pub fn surface_is_lost(&self, addr: u32) -> bool {
        let Some(s) = self.surfaces.get(&addr) else {
            return false;
        };
        let can_be_lost = s.desc.ddsCaps.dwCaps.bits() & types::DDSCAPS::SYSTEMMEMORY.bits() == 0
            || s.desc.ddsCaps.dwCaps.bits()
                & (types::DDSCAPS::PRIMARYSURFACE.bits() | types::DDSCAPS::ZBUFFER.bits())
                != 0;
        if !can_be_lost {
            return false;
        }
        let device_not_ok = self
            .ddraw_of_generation(s.ddraw_generation)
            .is_some_and(|dd| dd.mode_changed || dd.device_lost);
        device_not_ok || s.is_lost
    }

    /// The current DirectDraw object's newest primary surface's palette as 256 RGB colors,
    /// used by `gdi32::GetSystemPaletteEntries` in 8-bpp mode.
    pub fn primary_palette_colours(&self) -> Option<Vec<u32>> {
        const DDSCAPS_PRIMARYSURFACE: u32 = 0x200;
        let generation = self.ddraw.as_ref()?.generation;
        let pal_addr = self
            .surfaces
            .values()
            .filter(|s| {
                s.ddraw_generation == generation
                    && s.desc.ddsCaps.dwCaps.bits() & DDSCAPS_PRIMARYSURFACE != 0
            })
            .max_by_key(|s| s.serial)?
            .palette?;
        let palette = self.palettes.get(&pal_addr)?;
        Some(
            (0..256)
                .map(|i| {
                    let (r, g, b) = palette.color(i);
                    u32::from_le_bytes([r, g, b, 0])
                })
                .collect(),
        )
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn lock() -> LockedState<State> {
    LockedState::from_or_init_ranked(
        &STATE,
        crate::gil::lock_audit::DDRAW,
        "ddraw::STATE",
        State::default,
    )
}

/// Primary surface palette colours, synchronized under the unified `ddraw` API lock.
pub(crate) fn primary_palette_colours() -> Option<Vec<u32>> {
    let _api = api_lock();
    lock().primary_palette_colours()
}

// ---- Unified whole-call lock for ddraw, d3dim, d3d6, and d3d8 (H78-H82, H102) ----
//
// Wine holds one reentrant mutex (`wined3d_mutex_lock` / `wined3d_mutex_unlock`) around every
// DirectDraw and legacy Direct3D API call (pixel reads/writes, GPU bridge uploads/readbacks,
// render-target/texture/state binding, and presentation included), dropping it only while guest
// code runs (enumeration callbacks, COM Release callbacks, window messages) or while blocking.
//
// When threads take turns (`!gil::parallel()`, including all web/wasm builds), only one guest
// thread runs at a time and calls cannot be interrupted except where they explicitly release the
// turn, so `api_lock()` returns a zero-cost no-op guard (identical to `main`; also resolves H109).
//
// In parallel mode, we use a classic 3-state futex lock (`0 = free`, `1 = locked, uncontended`,
// `2 = locked, waiters may exist`) paired with per-thread `API_DEPTH`:
// - Recursive re-entry on the owning thread: TLS load/store only (zero atomics).
// - Outermost uncontended acquire: single `compare_exchange(0 -> 1, Acquire)`.
// - Outermost uncontended release: single `swap(0, Release)`; wakes a waiter ONLY when the prior
//   state was `2` (never enters the kernel when uncontended).

static API_LOCK_STATE: AtomicU32 = AtomicU32::new(0);

#[cfg(test)]
pub(crate) static API_LOCK_ACQUIRES: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
pub(crate) static API_LOCK_WAKES: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static API_DEPTH: Cell<u32> = const { Cell::new(0) };
    #[cfg(any(debug_assertions, test))]
    static API_AUDIT: RefCell<Option<crate::gil::lock_audit::Guard>> = const { RefCell::new(None) };
}

#[cfg(not(target_os = "linux"))]
static API_WAIT_MU: Mutex<()> = Mutex::new(());
#[cfg(not(target_os = "linux"))]
static API_WAIT_CV: Condvar = Condvar::new();

#[cold]
#[inline(never)]
fn wait_contended() {
    #[cfg(target_os = "linux")]
    unsafe {
        // FUTEX_WAIT | FUTEX_PRIVATE_FLAG (128): sleep while API_LOCK_STATE == 2.
        libc::syscall(
            libc::SYS_futex,
            API_LOCK_STATE.as_ptr(),
            128,
            2u32,
            std::ptr::null::<libc::timespec>(),
        );
    }
    #[cfg(not(target_os = "linux"))]
    {
        let guard = API_WAIT_MU.lock().unwrap_or_else(PoisonError::into_inner);
        if API_LOCK_STATE.load(Ordering::Acquire) == 2 {
            drop(
                API_WAIT_CV
                    .wait(guard)
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
    }
}

#[cold]
#[inline(never)]
fn wake_waiter() {
    #[cfg(test)]
    API_LOCK_WAKES.fetch_add(1, Ordering::Relaxed);
    #[cfg(target_os = "linux")]
    unsafe {
        // FUTEX_WAKE | FUTEX_PRIVATE_FLAG (129): wake one waiter.
        libc::syscall(libc::SYS_futex, API_LOCK_STATE.as_ptr(), 129, 1);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _guard = API_WAIT_MU.lock().unwrap_or_else(PoisonError::into_inner);
        API_WAIT_CV.notify_one();
    }
}

#[cold]
#[inline(never)]
fn acquire_slow() {
    for _ in 0..40 {
        std::hint::spin_loop();
        if API_LOCK_STATE.load(Ordering::Relaxed) == 0
            && API_LOCK_STATE
                .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
        {
            return;
        }
    }
    loop {
        if API_LOCK_STATE.swap(2, Ordering::Acquire) == 0 {
            return;
        }
        wait_contended();
    }
}

/// Guard holding the unified reentrant `ddraw`/`d3dim`/`d3d6`/`d3d8` API lock (rank `DDRAW_API`).
#[must_use]
pub struct ApiLockGuard {
    active: bool,
}

/// Acquire the unified reentrant call lock for `ddraw`, `d3dim`, `d3d6`, and `d3d8`
/// (`lock_audit::DDRAW_API = 26`). Zero-cost no-op in turn-taking mode (and on wasm).
/// Reentrant on the owning thread; released when the outermost guard drops or temporarily inside
/// `without_api_lock`.
#[inline(always)]
pub fn api_lock() -> ApiLockGuard {
    if cfg!(target_family = "wasm") || !crate::gil::parallel() {
        return ApiLockGuard { active: false };
    }
    api_lock_parallel()
}

#[inline(never)]
fn api_lock_parallel() -> ApiLockGuard {
    let d = API_DEPTH.get();
    if d > 0 {
        API_DEPTH.set(d.saturating_add(1));
        return ApiLockGuard { active: true };
    }
    #[cfg(any(debug_assertions, test))]
    let audit = crate::gil::lock_audit::push(crate::gil::lock_audit::DDRAW_API, "ddraw::API_LOCK");
    #[cfg(test)]
    API_LOCK_ACQUIRES.fetch_add(1, Ordering::Relaxed);
    if API_LOCK_STATE
        .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        acquire_slow();
    }
    API_DEPTH.set(1);
    #[cfg(any(debug_assertions, test))]
    API_AUDIT.with(|a| *a.borrow_mut() = Some(audit));
    ApiLockGuard { active: true }
}

impl Drop for ApiLockGuard {
    #[inline(always)]
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        api_unlock_parallel();
    }
}

#[inline(never)]
fn api_unlock_parallel() {
    let d = API_DEPTH.get();
    if d == 0 {
        // Released by `without_api_lock` during an unwind (e.g. CallbackJump/panic).
        return;
    }
    if d > 1 {
        API_DEPTH.set(d - 1);
        return;
    }
    API_DEPTH.set(0);
    if API_LOCK_STATE.swap(0, Ordering::Release) != 1 {
        wake_waiter();
    }
    #[cfg(any(debug_assertions, test))]
    API_AUDIT.with(|a| *a.borrow_mut() = None);
}

/// Temporarily release the unified `ddraw`/`d3dim`/`d3d6`/`d3d8` API lock while running guest
/// code (enumeration/COM callbacks, window messages) or blocking waits, then reacquire it on normal
/// return. If `f` unwinds (including `CallbackJump` out of a callback), leaves the lock released
/// so outer `ApiLockGuard`s unwind cleanly without blocking or poisoning.
#[inline]
pub fn without_api_lock<R>(f: impl FnOnce() -> R) -> R {
    if cfg!(target_family = "wasm") || !crate::gil::parallel() {
        return f();
    }
    without_api_lock_parallel(f)
}

fn without_api_lock_parallel<R>(f: impl FnOnce() -> R) -> R {
    let saved = API_DEPTH.get();
    if saved == 0 {
        return f();
    }
    API_DEPTH.set(0);
    if API_LOCK_STATE.swap(0, Ordering::Release) != 1 {
        wake_waiter();
    }
    #[cfg(any(debug_assertions, test))]
    API_AUDIT.with(|a| *a.borrow_mut() = None);
    crate::gil::lock_audit::assert_none_held("ddraw::without_api_lock");

    struct Reacquire {
        saved: u32,
        was_panicking: bool,
    }
    impl Drop for Reacquire {
        fn drop(&mut self) {
            if std::thread::panicking() && !self.was_panicking {
                // Leave released on unwind (e.g. CallbackJump or panic inside callback).
                return;
            }
            #[cfg(any(debug_assertions, test))]
            let audit =
                crate::gil::lock_audit::push(crate::gil::lock_audit::DDRAW_API, "ddraw::API_LOCK");
            #[cfg(test)]
            API_LOCK_ACQUIRES.fetch_add(1, Ordering::Relaxed);
            if API_LOCK_STATE
                .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                acquire_slow();
            }
            API_DEPTH.set(self.saved);
            #[cfg(any(debug_assertions, test))]
            API_AUDIT.with(|a| *a.borrow_mut() = Some(audit));
        }
    }

    let _reacquire = Reacquire {
        saved,
        was_panicking: std::thread::panicking(),
    };
    f()
}

/// Compile-time helper for `#[win32_derive::dllexport]`: true for every export inside
/// `winapi::{ddraw, d3dim, d3d6, d3d8}` so each acquires the unified `ddraw::api_lock()` on entry.
pub const fn is_ddraw_api_module(path: &str) -> bool {
    let b = path.as_bytes();
    starts_with_mod(b, b"winapi::ddraw")
        || starts_with_mod(b, b"winapi::d3dim")
        || starts_with_mod(b, b"winapi::d3d6")
        || starts_with_mod(b, b"winapi::d3d8")
}

const fn starts_with_mod(path: &[u8], prefix: &[u8]) -> bool {
    if path.len() < prefix.len() {
        return false;
    }
    let mut i = 0;
    while i < prefix.len() {
        if path[i] != prefix[i] {
            return false;
        }
        i += 1;
    }
    path.len() == prefix.len()
        || (path.len() > prefix.len() + 1
            && path[prefix.len()] == b':'
            && path[prefix.len() + 1] == b':')
}
