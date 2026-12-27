use std::sync::Mutex;

use crate::{ABIReturn, FromABIParam, HANDLE, handle::Handles, locked_state::LockedState};

pub(crate) mod anydepth;
mod bitmap;
pub use bitmap::*;
// Explicit, so these names are exported in place of the glob-imported ones.
mod any_depth_calls;
pub use any_depth_calls::{
    SetDIBits, SetDIBits_POPS, SetDIBits_STUB, SetDIBits_stdcall, SetDIBitsToDevice,
    SetDIBitsToDevice_POPS, SetDIBitsToDevice_STUB, SetDIBitsToDevice_stdcall,
};
#[cfg(feature = "x64")]
pub use any_depth_calls::{SetDIBits_win64, SetDIBitsToDevice_win64};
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

/// How a retired guest pixel buffer must be freed once no in-flight GDI blit pins it (H55).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RetiredPixels {
    ProcessHeap,
    VirtualAlloc,
}

/// RAII pin keeping up to two guest pixel buffer addresses (e.g. source and destination of a
/// blit) alive across an unlocked GDI pixel pass so concurrent `Window::fit` or `DeleteObject`
/// defers freeing them until the pass finishes (H55).
/// Call [`Self::release`] at the end of the pass to immediately free any retired buffers; the
/// [`Drop`] fallback still decrements pin counts on early returns or panics so pins never leak.
pub(crate) struct PixelPin {
    addrs: [u32; 2],
    len: usize,
    released: bool,
}

impl PixelPin {
    pub(crate) fn release(mut self, ctx: &mut runtime::Context) {
        self.released = true;
        if self.len == 0 {
            return;
        }
        let retired = {
            let mut state = lock();
            state.unpin_pixels(&self.addrs[..self.len]);
            state.take_unpinned_retired()
        };
        free_retired_pixels(ctx, retired);
    }

    pub(crate) fn release_mem(mut self, memory: &mut runtime::Memory) {
        self.released = true;
        if self.len == 0 {
            return;
        }
        let heap_retired = {
            let mut state = lock();
            state.unpin_pixels(&self.addrs[..self.len]);
            state.take_unpinned_heap_retired()
        };
        if !heap_retired.is_empty() {
            let k = crate::kernel32::lock();
            for addr in heap_retired {
                k.process_heap.free(memory, addr);
            }
        }
    }
}

impl Drop for PixelPin {
    fn drop(&mut self) {
        if !self.released && self.len != 0 {
            lock().unpin_pixels(&self.addrs[..self.len]);
        }
    }
}

/// Free retired pixel allocations after releasing `gdi32::STATE`.
pub(crate) fn free_retired_pixels(ctx: &mut runtime::Context, retired: Vec<(u32, RetiredPixels)>) {
    for (addr, kind) in retired {
        if addr == 0 {
            continue;
        }
        match kind {
            RetiredPixels::ProcessHeap => {
                crate::kernel32::lock()
                    .process_heap
                    .free(&mut ctx.memory, addr);
            }
            RetiredPixels::VirtualAlloc => {
                const MEM_RELEASE: u32 = 0x8000;
                crate::kernel32::VirtualFree(ctx, crate::Ptr::new(addr), 0, MEM_RELEASE);
            }
        }
    }
}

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
    /// Guest pixel buffer addresses currently pinned by in-flight GDI drawing/blitting (H55).
    pub(crate) pinned_pixels: Vec<(u32, usize)>,
    /// Retired pixel buffers waiting for their pin count to reach zero before freeing (H55).
    pub(crate) retired_pixels: Vec<(u32, RetiredPixels)>,
}

impl State {
    /// Pin each non-zero unique guest pixel address in `addrs` while holding `gdi32::STATE`.
    /// Zero-cost no-op when threads take turns (and on wasm): a GDI drawing pass never hands
    /// over the turn while touching pixels (H107).
    pub(crate) fn pin_pixels(&mut self, addrs: &[u32]) -> PixelPin {
        if cfg!(target_family = "wasm") || !crate::gil::parallel() {
            return PixelPin {
                addrs: [0; 2],
                len: 0,
                released: true,
            };
        }
        let mut out = [0u32; 2];
        let mut len = 0usize;
        for &addr in addrs {
            if addr == 0 || out[..len].contains(&addr) || len >= out.len() {
                continue;
            }
            out[len] = addr;
            len += 1;
            if let Some((_, count)) = self.pinned_pixels.iter_mut().find(|(a, _)| *a == addr) {
                *count = count.saturating_add(1);
            } else {
                self.pinned_pixels.push((addr, 1));
            }
        }
        PixelPin {
            addrs: out,
            len,
            released: false,
        }
    }

    fn unpin_pixels(&mut self, addrs: &[u32]) {
        for &addr in addrs {
            if let Some(pos) = self.pinned_pixels.iter().position(|(a, _)| *a == addr) {
                if self.pinned_pixels[pos].1 <= 1 {
                    self.pinned_pixels.swap_remove(pos);
                } else {
                    self.pinned_pixels[pos].1 -= 1;
                }
            }
        }
    }

    pub(crate) fn is_pixels_pinned(&self, addr: u32) -> bool {
        addr != 0
            && self
                .pinned_pixels
                .iter()
                .any(|&(a, count)| a == addr && count > 0)
    }

    /// Retire a pixel buffer for freeing. Returns `true` if unpinned and safe to free now (after
    /// dropping `gdi32::STATE`); returns `false` if pinned and queued in `retired_pixels`.
    pub(crate) fn retire_pixels(&mut self, addr: u32, kind: RetiredPixels) -> bool {
        if addr == 0 {
            return false;
        }
        if self.is_pixels_pinned(addr) {
            if !self
                .retired_pixels
                .iter()
                .any(|&(a, k)| a == addr && k == kind)
            {
                self.retired_pixels.push((addr, kind));
            }
            false
        } else {
            true
        }
    }

    pub(crate) fn take_unpinned_retired(&mut self) -> Vec<(u32, RetiredPixels)> {
        let mut ready = Vec::new();
        let mut i = 0;
        while i < self.retired_pixels.len() {
            let (addr, kind) = self.retired_pixels[i];
            if !self.is_pixels_pinned(addr) {
                self.retired_pixels.swap_remove(i);
                ready.push((addr, kind));
            } else {
                i += 1;
            }
        }
        ready
    }

    fn take_unpinned_heap_retired(&mut self) -> Vec<u32> {
        let mut ready = Vec::new();
        let mut i = 0;
        while i < self.retired_pixels.len() {
            let (addr, kind) = self.retired_pixels[i];
            if kind == RetiredPixels::ProcessHeap && !self.is_pixels_pinned(addr) {
                self.retired_pixels.swap_remove(i);
                ready.push(addr);
            } else {
                i += 1;
            }
        }
        ready
    }

    /// Update every DC (active and SaveDC stack) and backing bitmap object that points at
    /// `old_pixels` to point at `new_surface` (`Some((w, h, pixels))`, or `None` for 0x0).
    /// Called by `user32::Window::fit` under `user32::STATE` (35) -> `gdi32::STATE` (36) (H55).
    pub(crate) fn repoint_window_dcs(
        &mut self,
        old_pixels: u32,
        new_surface: Option<(u32, u32, u32)>,
    ) {
        if old_pixels == 0 {
            return;
        }
        let replacement = std::sync::Arc::new(match new_surface {
            Some((w, h, px)) => Bitmap::new_simple(w, h, px),
            None => Bitmap::new_simple(0, 0, 0),
        });
        for (_, obj) in self.objects.iter_mut() {
            if let Object::Bitmap(bmp) = obj
                && bmp.pixels == old_pixels
            {
                *bmp = replacement.clone();
            }
        }
        for (_, dc) in self.dcs.iter_mut() {
            if dc.bitmap.1.pixels == old_pixels {
                dc.bitmap.1 = replacement.clone();
            }
            for saved in &mut dc.saved {
                if saved.bitmap.1.pixels == old_pixels {
                    saved.bitmap.1 = replacement.clone();
                }
            }
        }
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub type Lock = LockedState<State>;
pub fn lock() -> Lock {
    LockedState::from_or_init_ranked(
        &STATE,
        crate::gil::lock_audit::GDI32,
        "gdi32::STATE",
        || {
            // avoid low-numbered object handles to avoid conflicting with COLOR_* constants for HBRUSH
            let mut objects = Handles::new(0x1000);
            let default_bitmap = object::init_default_bitmap(&mut objects);
            State {
                objects,
                dcs: Default::default(),
                released: Default::default(),
                default_bitmap,
                pinned_pixels: Vec::new(),
                retired_pixels: Vec::new(),
            }
        },
    )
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
#[cfg(test)]
mod nolock_gdi_tests;
mod pen_dash;
mod scan_fill;
mod stroke;
#[cfg(test)]
mod tests_blit_depths;
#[cfg(all(test, feature = "x64"))]
mod tests_blit_depths_x64;
#[cfg(test)]
mod tests_blit_sinks;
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
#[cfg(all(test, feature = "x64"))]
mod tests_gamma_ramp_x64;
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
mod tests_pattern_races;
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
