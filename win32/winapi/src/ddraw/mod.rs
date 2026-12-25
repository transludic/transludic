use std::{collections::HashMap, sync::Mutex};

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

/// Temporarily acquire `WINAPI_GIL` around `user32::state()` calls from `nolock` ddraw
/// functions (must be called at rank 0 — never while holding `ddraw::STATE`). Removed once
/// `user32::State` moves to `LockedState`.
#[inline]
pub(crate) fn with_user32<R>(f: impl FnOnce() -> R) -> R {
    let _g = crate::gil::enter("ddraw user32");
    f()
}
