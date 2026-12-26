use std::sync::Mutex;

use crate::{ABIReturn, FromABIParam, HANDLE, handle::Handles, locked_state::LockedState};

mod bitmap;
pub use bitmap::*;
mod blends;
pub use blends::*;
mod dc;
mod fon;
pub mod font;
mod text;
pub use dc::*;
#[cfg(test)]
mod tests_dc_conformance;
#[cfg(test)]
mod tests_dc_errors;
#[cfg(test)]
mod tests_dc_state;
#[cfg(test)]
mod tests_save_dc;
pub use text::*;
mod extra;
pub use extra::*;
mod misc;
pub use misc::*;
mod object;
pub use object::*;
mod pixelformat;
pub use pixelformat::*;
mod print;
pub use print::*;
mod dibits;
pub use dibits::*;

pub type HGDIOBJ = HANDLE;
pub type HBRUSH = HGDIOBJ;
pub type HPEN = HGDIOBJ;

pub struct State {
    pub dcs: Handles<DC>,
    pub objects: Handles<Object>,
    /// Window DCs ReleaseDC/EndPaint gave back, newest last, as (HDC, HWND): Wine's DCEs keep
    /// their window when released (win32u/dce.c release_dc), so the handle still names it
    /// (WindowFromDC, SwapBuffers, wglMakeCurrent) until the window goes. Bounded, as Wine's
    /// DCE cache is.
    pub released: std::collections::VecDeque<(u32, u32)>,
    /// Stock 1x1 monochrome default bitmap (Wine: STOCK_LAST + 1, DEFAULT_BITMAP).
    pub(crate) default_bitmap: HBITMAP,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub type Lock = LockedState<State>;
pub fn lock() -> Lock {
    LockedState::from_or_init(&STATE, || {
        // avoid low-numbered object handles to avoid conflicting with COLOR_* constants for HBRUSH
        let mut objects = Handles::new(0x1000);
        let default_bitmap = object::init_default_bitmap(&mut objects);
        State {
            objects,
            dcs: Default::default(),
            released: Default::default(),
            default_bitmap,
        }
    })
}

#[derive(Debug, Copy, Clone, Default)]
pub struct COLORREF(u32);

impl FromABIParam for COLORREF {
    fn from_abi(val: u32) -> Self {
        Self(val)
    }
}

impl Into<ABIReturn> for COLORREF {
    fn into(self) -> ABIReturn {
        ABIReturn::from(self.0)
    }
}

impl COLORREF {
    pub fn to_pixel(&self) -> [u8; 4] {
        let [r, g, b] = self.to_rgb();
        [r, g, b, 0xff]
    }

    pub fn as_win32(&self) -> u32 {
        self.0
    }

    pub fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self(u32::from_le_bytes([r, g, b, 0]))
    }

    pub fn to_rgb(&self) -> [u8; 3] {
        let [r, g, b, _] = self.0.to_le_bytes();
        [r, g, b]
    }
}

mod mapping;
pub use mapping::*;
mod dcobj;
pub use dcobj::*;
mod unimpl;
pub use unimpl::*;
mod metafile;
pub use metafile::*;
mod emf_play;
mod metafile_disk;
#[cfg(test)]
mod tests_deferred_delete;
#[cfg(test)]
mod tests_metafile_disk;
pub use emf_play::*;
mod palette;
pub use palette::*;
mod polygon_rgn_wine;
mod stretch_wine;
pub use stretch_wine::*;
mod regions;
pub use regions::*;
mod bounds;
pub use bounds::*;
mod clip_region;
#[cfg(test)]
mod tests_bounds;
#[cfg(test)]
mod tests_decode_rle;
#[cfg(test)]
mod tests_layout;
#[cfg(test)]
mod tests_region_create;
#[cfg(test)]
mod tests_set_dibits;
#[cfg(test)]
mod tests_set_dibits_to_device;
#[cfg(test)]
mod tests_system_palette;
#[cfg(test)]
mod tests_system_palette_8bpp;
pub use clip_region::*;
mod ddb_bits;
pub use ddb_bits::*;
pub(crate) mod draw_clip;
mod refusals;
mod shape_refusals;
mod shapes;
mod shapes_wine;
#[cfg(test)]
mod tests_bitmap_indirect;
#[cfg(test)]
mod tests_blends;
#[cfg(test)]
mod tests_blt_rop;
#[cfg(test)]
mod tests_clip_draw;
#[cfg(test)]
mod tests_clip_region;
#[cfg(test)]
mod tests_ddb_bits;
#[cfg(test)]
mod tests_metafile_clip;
#[cfg(test)]
mod tests_mono_blit;
#[cfg(test)]
mod tests_shape_refusals;
#[cfg(test)]
mod tests_shapes;
pub use refusals::*;
pub use shape_refusals::*;
pub use shapes::*;
mod clip;
pub use clip::*;
mod brush;
pub use brush::*;
mod wmf_play;
pub use wmf_play::*;
pub(crate) mod fill;
#[cfg(test)]
mod font_language_tests;
mod pattern;
mod pen;
pub use pen::*;
mod ext_pen;
pub use ext_pen::*;
mod hatch;
mod pen_dash;
mod scan_fill;
mod stroke;
#[cfg(test)]
mod tests_brush;
#[cfg(test)]
mod tests_char_dimensions;
#[cfg(test)]
mod tests_color_space;
#[cfg(test)]
mod tests_compat_dc;
#[cfg(test)]
mod tests_create_dibitmap;
#[cfg(test)]
mod tests_current_object;
#[cfg(test)]
mod tests_ddb32;
#[cfg(test)]
mod tests_ddraw_dc_pitch;
#[cfg(test)]
mod tests_dib_pal_colors;
#[cfg(test)]
mod tests_exttextout_pdy;
#[cfg(test)]
mod tests_far_dashes;
#[cfg(test)]
mod tests_fix_brush_org;
#[cfg(test)]
mod tests_font_conformance;
#[cfg(test)]
mod tests_gdi_misc_apis;
#[cfg(test)]
mod tests_gdifix;
#[cfg(test)]
mod tests_get_pixel;
#[cfg(test)]
mod tests_glyph_a_cp;
#[cfg(test)]
mod tests_glyph_cp;
#[cfg(test)]
mod tests_hatch;
#[cfg(test)]
mod tests_memory_dib;
#[cfg(test)]
mod tests_meta_random_rgn;
#[cfg(test)]
mod tests_patblt;
#[cfg(test)]
mod tests_pattern_brush;
#[cfg(test)]
mod tests_pen;
#[cfg(test)]
mod tests_pen_alternate;
#[cfg(test)]
mod tests_pen_pictures;
#[cfg(test)]
mod tests_pen_rules;
#[cfg(test)]
mod tests_pens;
#[cfg(test)]
mod tests_rectangle;
#[cfg(test)]
mod tests_reset_dc;
#[cfg(test)]
mod tests_resize_palette;
#[cfg(test)]
mod tests_screen_dc_draw;
#[cfg(test)]
mod tests_select_bitmap;
#[cfg(test)]
mod tests_set_pixel;
#[cfg(test)]
mod tests_stretch_rop;
#[cfg(test)]
mod tests_strict_gate;
#[cfg(test)]
mod tests_symbol_cmap;
#[cfg(test)]
mod tests_text_cp;
#[cfg(test)]
mod tests_text_cp_bench;
#[cfg(test)]
mod tests_wmf_caps;
mod wide_line;
