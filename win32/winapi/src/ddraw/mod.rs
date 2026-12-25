use std::{
    cell::{OnceCell, RefCell, RefMut},
    collections::HashMap,
    rc::Rc,
};

pub mod clipper;
pub mod ddraw;
mod ddraw1;
mod ddraw2;
mod ddraw7;
mod flip_chain;
pub mod focus_window;
pub mod methods;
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
    pub ddraw: RefCell<Option<DirectDraw>>,
    /// Earlier DirectDraw objects a later DirectDrawCreate replaced while they were still
    /// referenced: their interfaces stay callable with their own settings (get_ddraw, AddRef,
    /// Release, QueryInterface). What goes through `ddraw_iface` (d3dim's IDirect3D*, a
    /// surface's GetDDInterface, GetSurfaceFromDC) answers for the current object (faked! in
    /// `create`).
    pub replaced: RefCell<Vec<DirectDraw>>,
    pub surf: RefCell<HashMap<u32, Rc<RefCell<Surface>>>>,
    pub palette: RefCell<HashMap<u32, Rc<RefCell<Palette>>>>,
    pub clipper: RefCell<HashMap<u32, clipper::Clipper>>,
}

impl State {
    /// The live DirectDraw object of a generation (the object a surface was made by,
    /// Surface::ddraw_generation), current or replaced.
    pub fn ddraw_of_generation(&self, generation: u64) -> Option<RefMut<'_, DirectDraw>> {
        RefMut::filter_map(self.ddraw.borrow_mut(), |ddraw| {
            ddraw.as_mut().filter(|dd| dd.generation == generation)
        })
        .ok()
        .or_else(|| {
            RefMut::filter_map(self.replaced.borrow_mut(), |r| {
                r.iter_mut().find(|dd| dd.generation == generation)
            })
            .ok()
        })
    }

    /// The live DirectDraw object `ptr` is an interface of, or None (a released or unknown
    /// object: callers answer DDERR_INVALIDOBJECT).
    pub fn get_ddraw(&self, ptr: u32) -> Option<RefMut<'_, DirectDraw>> {
        if ptr == 0 {
            return None;
        }
        RefMut::filter_map(self.ddraw.borrow_mut(), |ddraw| {
            ddraw.as_mut().filter(|dd| dd.ifaces.contains(&ptr))
        })
        .ok()
        .or_else(|| {
            RefMut::filter_map(self.replaced.borrow_mut(), |r| {
                r.iter_mut().find(|dd| dd.ifaces.contains(&ptr))
            })
            .ok()
        })
    }
}

// TODO: reuse locking pattern from kernel32
struct StaticState(OnceCell<State>);
unsafe impl Sync for StaticState {}

static STATE: StaticState = StaticState(OnceCell::new());

pub fn state() -> &'static State {
    crate::gil::check_held("ddraw state");
    STATE.0.get_or_init(|| Default::default())
}
