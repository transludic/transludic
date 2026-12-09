// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::{cell::RefCell, rc::Rc};

use runtime::*;

use super::types::*;
use crate::{
    RECT,
    ddraw::{GUID, ddraw1, ddraw7, state},
    gdi32, kernel32,
    user32::{self, HWND},
};

pub struct DirectDraw {
    pub addr: u32,
    pub bytes_per_pixel: u32,
    pub window: Option<Rc<RefCell<user32::Window>>>,
}

impl DirectDraw {
    pub fn set_cooperative_level(&mut self, _hwnd: HWND, _flags: u32) {
        // Before the program has a host window (Halo asks for DDSCL_NORMAL with no window, to
        // read the video memory), there is none to keep: the display stays the desktop's.
        self.window = user32::state().window.borrow().clone();
    }

    /// The display mode as (width, height, bytes per pixel): the window's size (the window is
    /// the display), which before SetCooperativeLevel is the host window's, or the desktop's
    /// (640x480, as user32's GetSystemMetrics) before there is one. `bytes_per_pixel` starts as
    /// 4 (32 bpp) until SetDisplayMode changes it.
    pub fn display_mode(&self) -> (u32, u32, u32) {
        let size = |w: &Rc<RefCell<user32::Window>>| {
            let w = w.borrow();
            (w.width, w.height)
        };
        let (width, height) = match &self.window {
            Some(window) => size(window),
            None => user32::state()
                .window
                .borrow()
                .as_ref()
                .map_or((640, 480), size),
        };
        (width, height, self.bytes_per_pixel)
    }
}

/// IDirectDrawSurface(7)::Release: drop a reference on the surface at `addr`, returning the
/// references left. At 0 the surface is freed, and a flipping chain dies with its root: the
/// chain's reference on the attached (back buffer) surface is dropped too, freeing it unless
/// the program still holds one (from GetAttachedSurface, which adds one, as real DirectDraw
/// does).
pub fn release_surface(mem: &mut Memory, addr: u32) -> u32 {
    let mut result = None;
    let mut next = Some(addr);
    while let Some(addr) = next.take() {
        let remaining = {
            let surfaces = state().surf.borrow();
            let Some(surface) = surfaces.get(&addr) else {
                break;
            };
            let mut surface = surface.borrow_mut();
            surface.refs = surface.refs.saturating_sub(1);
            surface.refs
        };
        result.get_or_insert(remaining);
        if remaining > 0 {
            break;
        }
        let Some(surface) = state().surf.borrow_mut().remove(&addr) else {
            break;
        };
        let mut surface = surface.borrow_mut();
        // The primary is gone: the window's GDI frames are shown again (Window::flush).
        if let Target::Window(window) = &surface.target {
            window.borrow_mut().ddraw_primary = false;
        }
        // Games recreate surfaces when changing screens, so returning the
        // pixels keeps the heap from growing without bound.
        if let Some(pixels) = surface.pixels.take() {
            kernel32::lock().process_heap.free(mem, pixels);
        }
        // Break the primary <-> attached cycle, so the surfaces themselves are dropped.
        surface.primary = None;
        if let Some(attached) = surface.attached.take() {
            let mut attached = attached.borrow_mut();
            attached.primary = None;
            next = Some(attached.addr);
        }
    }
    result.unwrap_or(0)
}

/// IDirectDrawSurface::AddAttachedSurface: attach `attach` to `this` as its back buffer. The
/// chain holds a reference on it (as real DirectDraw does), which releasing `this` drops
/// (release_surface). Errors as in Wine's ddraw: a surface can't be attached to itself
/// (DDERR_CANNOTATTACHSURFACE), nor attached twice, here or to another surface
/// (DDERR_SURFACEALREADYATTACHED). Wine extends a flipping chain when `this` already has a
/// back buffer; a surface here has one attachment, so the old one is detached and the chain's
/// reference on it released first, rather than leaked.
pub fn add_attached_surface(mem: &mut Memory, this: u32, attach: u32) -> DD {
    if this == attach {
        return DD::ERR_CANNOTATTACHSURFACE;
    }
    let old = {
        let surfaces = state().surf.borrow();
        let (Some(surface), Some(attached)) = (surfaces.get(&this), surfaces.get(&attach)) else {
            return DD::ERR_GENERIC;
        };
        if attached.borrow().primary.is_some() {
            return DD::ERR_SURFACEALREADYATTACHED;
        }
        let mut a = attached.borrow_mut();
        a.refs += 1;
        a.primary = Some(surface.clone());
        drop(a);
        surface.borrow_mut().attached.replace(attached.clone())
    };
    if let Some(old) = old {
        let addr = {
            let mut old = old.borrow_mut();
            old.primary = None;
            old.addr
        };
        drop(old);
        release_surface(mem, addr);
    }
    DD::OK
}

/// IDirectDrawSurface(7)::GetAttachedSurface: the attached surface's address, with a reference
/// added for the caller (it releases it).
pub fn get_attached_surface(addr: u32) -> Option<u32> {
    let surfaces = state().surf.borrow();
    let attached = surfaces.get(&addr)?.borrow().attached.clone()?;
    let mut attached = attached.borrow_mut();
    attached.refs += 1;
    Some(attached.addr)
}

struct SurfaceParams {
    is_primary: bool,
    width: u32,
    height: u32,
    bytes_per_pixel: u32,
}

impl DirectDraw {
    pub fn create_surface(
        &mut self,
        desc: &DDSURFACEDESC2,
        new_pointer: &mut dyn FnMut() -> u32,
    ) -> Rc<RefCell<Surface>> {
        let is_primary = desc.dwFlags.contains(DDSD::CAPS)
            && desc.ddsCaps.dwCaps.contains(DDSCAPS::PRIMARYSURFACE);

        let window = self.window.as_ref().unwrap().borrow();
        let width = if desc.dwFlags.contains(DDSD::WIDTH) {
            desc.dwWidth
        } else {
            window.width
        };
        let height = if desc.dwFlags.contains(DDSD::HEIGHT) {
            desc.dwHeight
        } else {
            window.height
        };
        drop(window);

        // An offscreen surface takes the display mode's format unless the app
        // asks for a specific one, which is what lets a palettized game blit
        // between its buffers without conversion.
        let bytes_per_pixel = if desc.dwFlags.contains(DDSD::PIXELFORMAT) {
            let bits = desc.ddpfPixelFormat.dwRGBBitCount;
            if bits == 0 {
                self.bytes_per_pixel
            } else {
                bits.div_ceil(8)
            }
        } else {
            self.bytes_per_pixel
        };

        let surface = self.create_one_surface(
            new_pointer(),
            &SurfaceParams {
                is_primary,
                width,
                height,
                bytes_per_pixel,
            },
        );

        if desc.dwFlags.contains(DDSD::CKSRCBLT) {
            surface.borrow_mut().src_color_key = Some(ColorKey {
                low: desc.ddckCKSrcBlt.dwColorSpaceLowValue,
                high: desc.ddckCKSrcBlt.dwColorSpaceHighValue,
            });
        }
        if desc.dwFlags.contains(DDSD::CKDESTBLT) {
            surface.borrow_mut().dst_color_key = Some(ColorKey {
                low: desc.ddckCKDestBlt.dwColorSpaceLowValue,
                high: desc.ddckCKDestBlt.dwColorSpaceHighValue,
            });
        }

        if let Some(count) = desc.back_buffer_count() {
            assert_eq!(count, 1);
            let back = self.create_one_surface(
                new_pointer(),
                &SurfaceParams {
                    is_primary: false,
                    width,
                    height,
                    bytes_per_pixel,
                },
            );
            back.borrow_mut().primary.replace(surface.clone());
            surface.borrow_mut().attached.replace(back);
        }

        surface
    }

    fn create_one_surface(&mut self, addr: u32, params: &SurfaceParams) -> Rc<RefCell<Surface>> {
        let window = self.window.as_ref().unwrap();
        let target = if params.is_primary {
            window.borrow_mut().ddraw_primary = true;
            Target::Window(window.clone())
        } else {
            let texture = window
                .borrow_mut()
                .host
                .create_surface(params.width, params.height);
            Target::Texture(texture)
        };

        let surf = Rc::new(RefCell::new(Surface {
            addr,
            refs: 1,
            width: params.width,
            height: params.height,
            bytes_per_pixel: params.bytes_per_pixel,
            target,
            primary: Default::default(),
            attached: Default::default(),
            pixels: None,
            palette: None,
            src_color_key: None,
            dst_color_key: None,
            screen: None,
            shown: None,
        }));
        // TODO: move surf to ddraw
        state().surf.borrow_mut().insert(addr, surf.clone());
        surf
    }
}

pub enum Target {
    Window(Rc<RefCell<user32::Window>>),
    Texture(host::Surface),
}

/// A DDCOLORKEY: the inclusive range of pixel values a blit treats as
/// transparent.
#[derive(Copy, Clone, Debug)]
pub struct ColorKey {
    pub low: u32,
    pub high: u32,
}

impl ColorKey {
    pub fn matches(&self, pixel: u32) -> bool {
        (self.low..=self.high).contains(&pixel)
    }
}

pub struct Surface {
    pub addr: u32,
    /// COM reference count. An app that balances AddRef/Release expects the
    /// surface to outlive the matching Release, so this has to be real.
    pub refs: u32,
    pub width: u32,
    pub height: u32,
    pub bytes_per_pixel: u32,
    pub target: Target,

    // How does surface attachment actually work?
    // Docs are unclear, and wine's comments are also full of speculation and frustration, ha.
    /// Present on surfaces attached to Target::Window
    pub primary: Option<Rc<RefCell<Surface>>>,
    /// Present on Target::Window, TODO should be vec
    pub attached: Option<Rc<RefCell<Surface>>>,

    /// Address of pixel data.
    pub pixels: Option<u32>,

    pub palette: Option<Rc<RefCell<Palette>>>,

    /// Pixel values that read as transparent when this surface is the source
    /// of a blit — how sprites get their transparent background.
    pub src_color_key: Option<ColorKey>,
    /// Pixel values that may be overwritten when this surface is the
    /// destination of a blit.
    pub dst_color_key: Option<ColorKey>,

    /// The host texture a primary surface's own pixels are shown through (see `present`).
    pub screen: Option<host::Surface>,
    /// The palettized pixels and palette last shown through `screen`, kept under
    /// THESEUS_PACE_2D to skip showing the same frame again (pace::unchanged).
    pub shown: Option<Vec<u8>>,
}

impl Surface {
    pub fn lock(&mut self, mem: &mut Memory) -> u32 {
        match self.pixels {
            Some(addr) => addr,
            None => {
                let size = self.width * self.height * self.bytes_per_pixel;
                let addr = kernel32::lock().process_heap.alloc(mem, size);
                // scribble on pixels so we can see it
                mem[addr..][..size as usize].fill(0x8F);
                self.pixels = Some(addr);
                addr
            }
        }
    }

    pub fn unlock(&mut self, mem: &mut Memory) {
        match self.target {
            // Writes to the primary surface go straight to the screen.
            Target::Window(_) => self.present(mem),
            Target::Texture(_) => self.update_texture(mem, &None),
        }
    }

    /// Convert this surface's pixels to the RGBA the host wants, using
    /// `palette` for palettized formats. Borrows the pixels directly when they
    /// are already RGBA. Returns None when there is nothing to show, e.g. an
    /// 8-bit surface with no palette attached yet.
    fn to_rgba<'a>(
        &self,
        mem: &'a Memory,
        palette: &Option<Rc<RefCell<Palette>>>,
    ) -> Option<std::borrow::Cow<'a, [u8]>> {
        let addr = self.pixels?;
        let size = self.width * self.height * self.bytes_per_pixel;
        let pixels = &mem[addr..][..size as usize];
        Some(match self.bytes_per_pixel {
            1 => {
                let palette = palette.as_ref()?;
                let entries = &palette.borrow().entries;
                let mut buf = Vec::with_capacity(pixels.len() * 4);
                for &p in pixels {
                    let entry = &entries[p as usize];
                    // ABGR8888 layout: R,G,B,A in byte order, opaque (a web page's canvas
                    // honors alpha).
                    buf.push(entry.peRed);
                    buf.push(entry.peGreen);
                    buf.push(entry.peBlue);
                    buf.push(0xff);
                }
                buf.into()
            }
            2 => {
                // RGB565, the standard 16-bit display format.
                let mut buf = Vec::with_capacity(pixels.len() * 2);
                for pixel in pixels.chunks_exact(2) {
                    let pixel = u16::from_le_bytes([pixel[0], pixel[1]]);
                    let (r, g, b) = (pixel >> 11, (pixel >> 5) & 0x3f, pixel & 0x1f);
                    // Replicate the high bits into the low ones so full-scale
                    // values stay full-scale.
                    buf.push((r << 3 | r >> 2) as u8);
                    buf.push((g << 2 | g >> 4) as u8);
                    buf.push((b << 3 | b >> 2) as u8);
                    buf.push(0xff);
                }
                buf.into()
            }
            4 => pixels.into(),
            bpp => {
                log::warn!("unsupported surface format: {bpp} bytes per pixel");
                return None;
            }
        })
    }

    /// This surface's pixels as the host takes them: 8-bit ones as palette indices plus the
    /// palette's colors (the host looks them up as it draws, so a frame crosses as a quarter of
    /// the bytes), others as RGBA. None when there is nothing to show (see to_rgba).
    fn frame<'a>(
        &self,
        mem: &'a Memory,
        palette: &Option<Rc<RefCell<Palette>>>,
    ) -> Option<Frame<'a>> {
        if self.bytes_per_pixel != 1 {
            return self.to_rgba(mem, palette).map(Frame::Rgba);
        }
        let addr = self.pixels?;
        let mut colors = [0u8; 1024];
        for (c, e) in colors
            .chunks_exact_mut(4)
            .zip(&palette.as_ref()?.borrow().entries)
        {
            c.copy_from_slice(&[e.peRed, e.peGreen, e.peBlue, 0xff]);
        }
        let pixels = &mem[addr..][..(self.width * self.height) as usize];
        Some(Frame::Indexed(pixels, colors))
    }

    // App can write pixels to back buffer but attach palette to front buffer,
    // so take palette as an argument.
    fn update_texture(&mut self, mem: &mut Memory, palette: &Option<Rc<RefCell<Palette>>>) {
        let Some(frame) = self.frame(mem, palette) else {
            return;
        };
        let width = self.width;
        match &mut self.target {
            Target::Window(_) => unreachable!(),
            Target::Texture(texture) => frame.send(texture, width),
        }
    }

    /// Present this surface's own pixel buffer to the window it targets, used
    /// when an app draws directly to the primary surface (via Lock or Blt)
    /// instead of flipping, or changes its palette. No-op for non-primary surfaces.
    pub fn present(&mut self, mem: &mut Memory) {
        let Target::Window(window) = &self.target else {
            return;
        };
        let Some(frame) = self.frame(mem, &self.palette) else {
            return;
        };
        if let Frame::Indexed(pixels, colors) = &frame {
            if crate::pace::unchanged(&mut self.shown, pixels, colors) {
                host::heartbeat();
                crate::idle::progress(crate::idle::Progress::Frame);
                crate::pace::presented();
                return;
            }
        }
        let (width, height) = (self.width, self.height);
        let mut window = window.borrow_mut();
        let screen = self
            .screen
            .get_or_insert_with(|| window.host.create_surface(width, height));
        frame.send(screen, width);
        window.host.render(screen);
        crate::idle::progress(crate::idle::Progress::Frame);
        crate::pace::presented();
        user32::dump_frame(width, height, || self.to_rgba(mem, &self.palette));
    }

    pub fn flip(&mut self, mem: &mut Memory) {
        // "Flip can be called only for a surface that has the DDSCAPS_FLIP and DDSCAPS_FRONTBUFFER capabilities."
        let Target::Window(window) = &self.target else {
            unreachable!()
        };

        let mut back = self.attached.as_ref().unwrap().borrow_mut();
        if self.palette.is_some() {
            back.update_texture(mem, &self.palette);
        }
        let Target::Texture(texture) = &mut back.target else {
            unreachable!()
        };

        let mut window = window.borrow_mut();
        window.host.render(texture);
        crate::idle::progress(crate::idle::Progress::Frame);
        crate::pace::presented();
    }
}

/// A surface's pixels for the host (Surface::frame).
enum Frame<'a> {
    /// Palette indices, and the palette as R, G, B, 0xff.
    Indexed(&'a [u8], [u8; 1024]),
    Rgba(std::borrow::Cow<'a, [u8]>),
}

impl Frame<'_> {
    fn send(&self, texture: &mut host::Surface, width: u32) {
        match self {
            Frame::Indexed(pixels, palette) => texture.set_indexed(pixels, width, palette),
            Frame::Rgba(pixels) => texture.set_pixels(pixels, width * 4),
        }
    }
}

pub struct Palette {
    pub entries: Vec<PALETTEENTRY>,
}

/// The surfaces that have a DC out (GetDC until ReleaseDC), and the DC.
static SURFACE_DCS: std::sync::Mutex<Vec<(u32, gdi32::HDC)>> = std::sync::Mutex::new(Vec::new());

/// A surface's pixels as a GDI bitmap in its own format (wined3d texture_get_dc makes a DIB
/// section of the texture's format): 8-bit with its palette, 16-bit RGB565, else 32-bit RGBA.
fn surface_bitmap(surface: &Surface, pixels: u32) -> gdi32::Bitmap {
    let mut bmp = gdi32::Bitmap::new_simple(surface.width, surface.height, pixels);
    match surface.bytes_per_pixel {
        1 => {
            bmp.bit_count = 8;
            bmp.palette = surface
                .palette
                .as_ref()
                .map(|p| {
                    p.borrow()
                        .entries
                        .iter()
                        .map(|e| gdi32::COLORREF::from_rgb(e.peRed, e.peGreen, e.peBlue))
                        .collect()
                })
                .unwrap_or_default();
        }
        2 => {
            bmp.bit_count = 16;
            bmp.masks = [0xf800, 0x07e0, 0x001f];
        }
        _ => {}
    }
    bmp
}

/// IDirectDrawSurface*::GetDC: a DC over the surface's memory, until ReleaseDC. Wine:
/// dlls/ddraw/surface.c ddraw_surface7_GetDC (NULL: DDERR_INVALIDPARAMS; a second one:
/// DDERR_DCALREADYCREATED; the 8-bit palette applied to the DC).
pub fn get_dc(ctx: &mut Context, this: u32, lphdc: u32) -> DD {
    if lphdc == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let mut dcs = SURFACE_DCS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if dcs.iter().any(|&(s, _)| s == this) {
        return DD::ERR_DCALREADYCREATED;
    }
    let surfaces = state().surf.borrow_mut();
    let Some(surface) = surfaces.get(&this) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let mut surface = surface.borrow_mut();
    let pixels = surface.lock(&mut ctx.memory);
    let bmp = surface_bitmap(&surface, pixels);
    if bmp.bit_count == 8 && bmp.palette.is_empty() {
        crate::faked::faked!(
            "ddraw",
            "GetDC of an 8-bit surface without a palette: drawn with black"
        );
    }
    let hdc = gdi32::lock().new_memory_dc(bmp);
    ctx.memory.write(lphdc, hdc.to_raw());
    dcs.push((this, hdc));
    DD::OK
}

/// IDirectDrawSurface*::ReleaseDC: what was drawn goes to the surface (and the screen for the
/// primary, as Unlock). Wine: dlls/ddraw/surface.c ddraw_surface7_ReleaseDC (no DC out:
/// DDERR_NODC).
pub fn release_dc(ctx: &mut Context, this: u32, hdc: gdi32::HDC) -> DD {
    let mut dcs = SURFACE_DCS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(at) = dcs.iter().position(|&(s, _)| s == this) else {
        return DD::ERR_NODC;
    };
    dcs.remove(at);
    gdi32::lock().release_dc(hdc);
    let surfaces = state().surf.borrow_mut();
    if let Some(surface) = surfaces.get(&this) {
        surface.borrow_mut().unlock(&mut ctx.memory);
    }
    DD::OK
}

/// The pixel format of a surface or display mode with this many bits per pixel: 8 is
/// palettized, 16 is RGB565 (what Surface::to_rgba converts 2-byte pixels from), anything else
/// the 32-bit format.
pub fn pixel_format(bpp: u32) -> DDPIXELFORMAT {
    if bpp == 16 {
        return DDPIXELFORMAT {
            dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
            dwFlags: 0x40, // DDPF_RGB
            dwFourCC: 0,
            dwRGBBitCount: 16,
            dwRBitMask: 0xf800,
            dwGBitMask: 0x07e0,
            dwBBitMask: 0x001f,
            dwRGBAlphaBitMask: 0,
        };
    }
    if bpp != 8 {
        return get_pixel_format();
    }
    DDPIXELFORMAT {
        dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
        dwFlags: 0x40 | 0x20, // DDPF_RGB | DDPF_PALETTEINDEXED8
        dwFourCC: 0,
        dwRGBBitCount: 8,
        dwRBitMask: 0,
        dwGBitMask: 0,
        dwBBitMask: 0,
        dwRGBAlphaBitMask: 0,
    }
}

pub fn get_pixel_format() -> DDPIXELFORMAT {
    DDPIXELFORMAT {
        dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
        dwFlags: 0x00000040,
        dwFourCC: 0,
        dwRGBBitCount: 32,
        dwRBitMask: 0x0000_00FF,
        dwGBitMask: 0x0000_FF00,
        dwBBitMask: 0x00FF_0000,
        dwRGBAlphaBitMask: 0xFF00_0000,
    }
}

/// DirectDrawEnumerateExA: one device, the primary display driver (a NULL GUID, which
/// DirectDrawCreate(Ex) takes). Halo enumerates before creating DirectDraw to read the video
/// memory. The callback is LPDDENUMCALLBACKEXA (GUID*, description, driver name, context,
/// HMONITOR); its strings live in guest memory allocated once.
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateExA(
    ctx: &mut Context,
    lpCallback: u32,
    lpContext: u32,
    dwFlags: u32,
) -> DD {
    // Wine: dlls/ddraw/main.c DirectDrawEnumerateExA: flags other than DDENUM_ATTACHED-
    // SECONDARYDEVICES, DETACHEDSECONDARYDEVICES and NONDISPLAYDEVICES are invalid. (Secondary
    // devices: there are none.)
    if dwFlags & !0x7 != 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let (desc, name) = enum_strings(ctx);
    ctx.call_guest(
        Cont(Context::enter_func, lpCallback),
        &[0, desc, name, lpContext, 0],
    );
    DD::OK
}

/// The enumerated device's description and driver name, in guest memory allocated once.
fn enum_strings(ctx: &mut Context) -> (u32, u32) {
    static STRINGS: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *STRINGS.get_or_init(|| {
        // (Short constant strings: their lengths can't overflow.)
        let mut put = |s: &[u8]| {
            let len = (s.len() as u32).saturating_add(1);
            let a = crate::kernel32::lock()
                .process_heap
                .alloc(&mut ctx.memory, len);
            crate::guest::write_bytes(&mut ctx.memory, a, s);
            crate::guest::write_bytes(&mut ctx.memory, a.wrapping_add(s.len() as u32), &[0]);
            a
        };
        (put(b"Primary Display Driver"), put(b"display"))
    })
}

// Wine: dlls/ddraw/main.c DirectDrawEnumerateA
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateA(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> DD {
    let (desc, name) = enum_strings(ctx);
    ctx.call_guest(
        Cont(Context::enter_func, lpCallback),
        &[0, desc, name, lpContext],
    );
    DD::OK
}

/// Not implemented on Windows. Wine: dlls/ddraw/main.c DirectDrawEnumerateW.
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateW(_ctx: &mut Context, lpCallback: u32, _lpContext: u32) -> DD {
    if lpCallback == 0 {
        DD::ERR_INVALIDPARAMS
    } else {
        DD::ERR_UNSUPPORTED
    }
}

/// Not implemented on Windows. Wine: dlls/ddraw/main.c DirectDrawEnumerateExW.
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateExW(
    _ctx: &mut Context,
    _lpCallback: u32,
    _lpContext: u32,
    _dwFlags: u32,
) -> DD {
    DD::ERR_UNSUPPORTED
}

// Wine: dlls/ddraw/main.c DirectDrawCreate (DDRAW_Create for IDirectDraw).
#[win32_derive::dllexport]
pub fn DirectDrawCreate(ctx: &mut Context, lpGUID: u32, lplpDD: u32, pUnkOuter: u32) -> DD {
    create(ctx, lpGUID, lplpDD, None, pUnkOuter)
}

#[win32_derive::dllexport]
pub fn DirectDrawCreateEx(
    ctx: &mut Context,
    lpGuid: u32,
    lplpDD: u32,
    iid: u32,
    pUnkOuter: u32,
) -> DD {
    // Wine: dlls/ddraw/main.c DirectDrawCreateEx: only IDirectDraw7, else DDERR_INVALIDPARAMS.
    let iid = crate::Ptr::<GUID>::new(iid).read(&ctx.memory);
    if iid != Some(ddraw7::IID_IDirectDraw7) {
        return DD::ERR_INVALIDPARAMS;
    }
    create(ctx, lpGuid, lplpDD, iid, pUnkOuter)
}

/// Wine: dlls/ddraw/main.c DDRAW_Create: the driver GUID picks a device type (any other value
/// is the default HAL), *out is cleared first, and aggregation is refused.
fn create(ctx: &mut Context, _guid: u32, lplpDD: u32, iid: Option<GUID>, outer: u32) -> DD {
    if lplpDD != 0 {
        ctx.memory.write(lplpDD, 0u32);
    }
    if outer != 0 {
        return DD::CLASS_E_NOAGGREGATION;
    }
    let addr: u32 = match iid {
        None => ddraw1::IDirectDraw::new(ctx),
        Some(_) => ddraw7::IDirectDraw7::new(ctx),
    };

    let mut ddraw = state().ddraw.borrow_mut();
    if ddraw.is_some() {
        // One DirectDraw object at a time (Release doesn't count references): a program that
        // made one before, released or not, gets a new one in its place. Wine keeps each.
        crate::faked::faked!(
            "ddraw",
            "a second DirectDraw object replaces the first (one object at a time)"
        );
    }
    *ddraw = Some(DirectDraw {
        addr,
        bytes_per_pixel: 4,
        window: None,
    });

    ctx.memory.write(lplpDD, addr);
    DD::OK
}

pub fn read_rect(ctx: &Context, addr: u32) -> Option<RECT> {
    if addr == 0 {
        None
    } else {
        crate::Ptr::<RECT>::new(addr).read(&ctx.memory)
    }
}

/// Copy a rect between two surfaces (which may be the same one; the copy
/// stages through a temporary buffer).
///
/// With a `color_key`, source pixels inside its range are left alone in the
/// destination, which is how sprites get transparent backgrounds.
pub fn blit_copy(
    ctx: &mut Context,
    dst_ptr: u32,
    dst_rect: Option<RECT>,
    src_ptr: u32,
    src_rect: Option<RECT>,
    color_key: Option<ColorKey>,
) {
    let src_rc = state().surf.borrow_mut().get(&src_ptr).unwrap().clone();
    let dst_rc = state().surf.borrow_mut().get(&dst_ptr).unwrap().clone();

    let (rows, row_bytes, row_count, bpp) = {
        let mut src = src_rc.borrow_mut();
        let addr = src.lock(&mut ctx.memory);
        let bpp = src.bytes_per_pixel;
        let stride = src.width * bpp;
        let rect = src_rect
            .unwrap_or_else(|| RECT::from_size(src.width, src.height))
            .clip_to_size(src.width, src.height);
        let row_bytes = ((rect.right - rect.left).max(0) as u32 * bpp) as usize;
        let row_count = (rect.bottom - rect.top).max(0) as usize;
        let mut rows = Vec::with_capacity(row_bytes * row_count);
        for y in rect.top..rect.bottom {
            let start = addr + y as u32 * stride + rect.left as u32 * bpp;
            rows.extend_from_slice(&ctx.memory[start..][..row_bytes]);
        }
        (rows, row_bytes, row_count, bpp)
    };

    let mut dst = dst_rc.borrow_mut();
    if dst.bytes_per_pixel != bpp {
        log::warn!("blit between different pixel formats");
        return;
    }
    let addr = dst.lock(&mut ctx.memory);
    let stride = dst.width * bpp;
    let want = dst_rect.unwrap_or_else(|| RECT::from_size(dst.width, dst.height));
    let rect = want.clip_to_size(dst.width, dst.height);
    // Whatever the clip took off the top and left has to come off the
    // source as well, otherwise the image slides instead of being cropped.
    let skip_x = (rect.left - want.left).max(0) as usize * bpp as usize;
    let skip_y = (rect.top - want.top).max(0) as usize;
    // No stretching: copy 1:1, clipped to both rects.
    let copy_bytes = row_bytes
        .saturating_sub(skip_x)
        .min(((rect.right - rect.left).max(0) as u32 * bpp) as usize);
    let copy_rows = row_count
        .saturating_sub(skip_y)
        .min((rect.bottom - rect.top).max(0) as usize);
    for i in 0..copy_rows {
        let dst_start = addr + (rect.top + i as i32) as u32 * stride + rect.left as u32 * bpp;
        let row = &rows[(i + skip_y) * row_bytes + skip_x..][..copy_bytes];
        match color_key {
            None => ctx.memory[dst_start..][..copy_bytes].copy_from_slice(row),
            Some(key) => {
                for (x, pixel) in row.chunks_exact(bpp as usize).enumerate() {
                    let value = match bpp {
                        1 => pixel[0] as u32,
                        2 => u16::from_le_bytes(pixel.try_into().unwrap()) as u32,
                        4 => u32::from_le_bytes(pixel.try_into().unwrap()),
                        _ => {
                            log::warn!("colorkey blit at {bpp} bytes per pixel");
                            return;
                        }
                    };
                    if key.matches(value) {
                        continue;
                    }
                    let at = dst_start + x as u32 * bpp;
                    ctx.memory[at..][..bpp as usize].copy_from_slice(pixel);
                }
            }
        }
    }
    dst.present(&mut ctx.memory);
}

pub fn surface_src_color_key(surface: u32) -> Option<ColorKey> {
    let surfaces = state().surf.borrow();
    let key = surfaces.get(&surface)?.borrow().src_color_key;
    if key.is_none() {
        log::warn!("blit asked for a source color key, but none is set");
    }
    key
}

pub fn blt(
    ctx: &mut Context,
    this: u32,
    lpDstRect: u32,
    lpDDSrcSurface: u32,
    lpSrcRect: u32,
    dwFlags: u32,
    lpDDBLTFX: u32,
) -> DD {
    const DDBLT_COLORFILL: u32 = 0x0400;
    const DDBLT_KEYSRC: u32 = 0x8000;
    const DDBLT_KEYSRCOVERRIDE: u32 = 0x0001_0000;
    const DDBLT_WAIT: u32 = 0x0100_0000;
    const KNOWN: u32 = DDBLT_COLORFILL | DDBLT_KEYSRC | DDBLT_KEYSRCOVERRIDE | DDBLT_WAIT;
    if dwFlags & !KNOWN != 0 {
        log::warn!("Blt: ignoring flags {:#x}", dwFlags & !KNOWN);
    }

    let dst_rect = read_rect(ctx, lpDstRect);
    if dwFlags & DDBLT_COLORFILL != 0 {
        // DDBLTFX.dwFillColor is at offset 80.
        let color = ctx.memory.read::<u32>(lpDDBLTFX + 80);
        let dst_rc = state().surf.borrow_mut().get(&this).unwrap().clone();
        let mut dst = dst_rc.borrow_mut();
        let bpp = dst.bytes_per_pixel;
        let rect = dst_rect
            .unwrap_or_else(|| RECT::from_size(dst.width, dst.height))
            .clip_to_size(dst.width, dst.height);
        let addr = dst.lock(&mut ctx.memory);
        let stride = dst.width * bpp;
        for y in rect.top..rect.bottom {
            let start = addr + y as u32 * stride + rect.left as u32 * bpp;
            let width_bytes = ((rect.right - rect.left).max(0) as u32 * bpp) as usize;
            match bpp {
                1 => ctx.memory[start..][..width_bytes].fill(color as u8),
                4 => {
                    for x in 0..(rect.right - rect.left).max(0) as u32 {
                        ctx.memory.write::<u32>(start + x * 4, color);
                    }
                }
                _ => todo!("Blt colorfill bpp {bpp}"),
            }
        }
        dst.present(&mut ctx.memory);
        return DD::OK;
    }

    let color_key = if dwFlags & DDBLT_KEYSRCOVERRIDE != 0 {
        // DDBLTFX.ddckSrcColorkey, past the z-buffer and alpha fields.
        Some(ColorKey {
            low: ctx.memory.read::<u32>(lpDDBLTFX + 92),
            high: ctx.memory.read::<u32>(lpDDBLTFX + 96),
        })
    } else if dwFlags & DDBLT_KEYSRC != 0 {
        surface_src_color_key(lpDDSrcSurface)
    } else {
        None
    };

    let src_rect = read_rect(ctx, lpSrcRect);
    blit_copy(ctx, this, dst_rect, lpDDSrcSurface, src_rect, color_key);
    DD::OK
}

pub fn blt_fast(
    ctx: &mut Context,
    this: u32,
    dwX: u32,
    dwY: u32,
    lpDDSrcSurface: u32,
    lpSrcRect: u32,
    dwTrans: u32,
) -> DD {
    const DDBLTFAST_SRCCOLORKEY: u32 = 0x0001;
    const DDBLTFAST_DESTCOLORKEY: u32 = 0x0002;
    const DDBLTFAST_WAIT: u32 = 0x0010;
    const KNOWN: u32 = DDBLTFAST_SRCCOLORKEY | DDBLTFAST_DESTCOLORKEY | DDBLTFAST_WAIT;
    if dwTrans & !KNOWN != 0 {
        log::warn!("BltFast: ignoring flags {:#x}", dwTrans & !KNOWN);
    }
    if dwTrans & DDBLTFAST_DESTCOLORKEY != 0 {
        // Would need to test the destination pixel rather than the source;
        // no caller has needed it.
        log::warn!("BltFast: destination color key not supported");
    }
    let color_key = if dwTrans & DDBLTFAST_SRCCOLORKEY != 0 {
        surface_src_color_key(lpDDSrcSurface)
    } else {
        None
    };

    let src_rect = read_rect(ctx, lpSrcRect);
    let (w, h) = match &src_rect {
        Some(r) => ((r.right - r.left).max(0), (r.bottom - r.top).max(0)),
        None => {
            let src = state()
                .surf
                .borrow_mut()
                .get(&lpDDSrcSurface)
                .unwrap()
                .clone();
            let src = src.borrow();
            (src.width as i32, src.height as i32)
        }
    };
    let dst_rect = RECT {
        left: dwX as i32,
        top: dwY as i32,
        right: dwX as i32 + w,
        bottom: dwY as i32 + h,
    };
    blit_copy(
        ctx,
        this,
        Some(dst_rect),
        lpDDSrcSurface,
        src_rect,
        color_key,
    );
    DD::OK
}

pub fn set_color_key(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
    let key = if lpDDColorKey == 0 {
        None
    } else {
        // DDCOLORKEY: dwColorSpaceLowValue, dwColorSpaceHighValue.
        Some(ColorKey {
            low: ctx.memory.read::<u32>(lpDDColorKey),
            high: ctx.memory.read::<u32>(lpDDColorKey + 4),
        })
    };
    let surfaces = state().surf.borrow();
    let Some(surface) = surfaces.get(&this) else {
        return DD::ERR_GENERIC;
    };
    let mut surface = surface.borrow_mut();
    if dwFlags & (DDCKEY_SRCOVERLAY | DDCKEY_DESTOVERLAY) != 0 {
        log::warn!("SetColorKey: overlays are not supported");
    }
    if dwFlags & DDCKEY_DESTBLT != 0 {
        surface.dst_color_key = key;
    } else {
        surface.src_color_key = key;
    }
    DD::OK
}

pub fn get_color_key(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
    let key = {
        let surfaces = state().surf.borrow();
        let Some(surface) = surfaces.get(&this) else {
            return DD::ERR_GENERIC;
        };
        let surface = surface.borrow();
        if dwFlags & DDCKEY_DESTBLT != 0 {
            surface.dst_color_key
        } else {
            surface.src_color_key
        }
    };
    let Some(key) = key else {
        return DD::ERR_NOCOLORKEY;
    };
    ctx.memory.write::<u32>(lpDDColorKey, key.low);
    ctx.memory.write::<u32>(lpDDColorKey + 4, key.high);
    DD::OK
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Releasing the primary surface lets the window's GDI frames show again: its
    /// ddraw_primary flag (which keeps GDI pixels off a DirectDraw screen) was never cleared,
    /// so a program going back to GDI after DirectDraw showed nothing new.
    #[test]
    fn primary_release_clears_ddraw_primary() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::primary_release_clears_ddraw_primary"),
            || {
                let mut ctx = crate::test_util::context();
                crate::user32::create_host_window("t", 640, 480);
                let window = crate::user32::state().window.borrow().clone().unwrap();
                let mut dd = DirectDraw {
                    addr: 0x3000,
                    bytes_per_pixel: 4,
                    window: Some(window.clone()),
                };
                let params = SurfaceParams {
                    is_primary: true,
                    width: 640,
                    height: 480,
                    bytes_per_pixel: 4,
                };
                dd.create_one_surface(0x3100, &params);
                assert!(window.borrow().ddraw_primary);
                assert_eq!(release_surface(&mut ctx.memory, 0x3100), 0);
                assert!(!window.borrow().ddraw_primary);
            },
        );
    }

    /// 16-bit surfaces and modes are RGB565, as Surface::to_rgba reads them; 8 is palettized
    /// and 32 the 32-bit format.
    #[test]
    fn pixel_formats() {
        let f = pixel_format(16);
        assert_eq!((f.dwFlags, f.dwRGBBitCount), (0x40, 16));
        assert_eq!(
            (
                f.dwRBitMask,
                f.dwGBitMask,
                f.dwBBitMask,
                f.dwRGBAlphaBitMask
            ),
            (0xf800, 0x07e0, 0x001f, 0)
        );
        assert_eq!(f.dwSize, std::mem::size_of::<DDPIXELFORMAT>() as u32);
        assert_eq!(pixel_format(8).dwRGBBitCount, 8);
        assert_eq!(pixel_format(8).dwFlags, 0x60);
        assert_eq!(pixel_format(32).dwRGBBitCount, 32);
    }

    /// GetDC hands out a DC over the surface in its own format (16-bit here, text drawn as
    /// RGB565), once until ReleaseDC; Wine's errors for a second GetDC, a ReleaseDC without
    /// one, and a NULL pointer.
    #[test]
    fn surface_get_dc_as_wine() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::surface_get_dc_as_wine"),
            || {
                let mut ctx = crate::test_util::context();
                crate::gdi32::font::use_wine_fonts();
                crate::user32::create_host_window("t", 640, 480);
                let window = crate::user32::state().window.borrow().clone().unwrap();
                let mut dd = DirectDraw {
                    addr: 0x3000,
                    bytes_per_pixel: 2,
                    window: Some(window.clone()),
                };
                let params = SurfaceParams {
                    is_primary: false,
                    width: 32,
                    height: 20,
                    bytes_per_pixel: 2,
                };
                let surf = dd.create_one_surface(0x3100, &params);
                const PIXELS: u32 = 0x9000;
                surf.borrow_mut().pixels = Some(PIXELS);
                crate::guest::bytes_mut(&mut ctx.memory, PIXELS, 32 * 20 * 2)
                    .unwrap()
                    .fill(0xff);
                assert_eq!(
                    get_dc(&mut ctx, 0x3100, 0) as u32,
                    DD::ERR_INVALIDPARAMS as u32
                );
                assert_eq!(get_dc(&mut ctx, 0x3100, 0x2000) as u32, DD::OK as u32);
                assert_eq!(
                    get_dc(&mut ctx, 0x3100, 0x2004) as u32,
                    DD::ERR_DCALREADYCREATED as u32
                );
                let hdc = gdi32::HDC::from_raw(ctx.memory.read::<u32>(0x2000));
                gdi32::SetBkMode(&mut ctx, hdc, 1);
                let h: Vec<u8> = "H".encode_utf16().flat_map(u16::to_le_bytes).collect();
                crate::guest::write_bytes(&mut ctx.memory, 0x2100, &h);
                assert!(gdi32::TextOutW(&mut ctx, hdc, 0, 0, 0x2100, 1));
                assert_eq!(release_dc(&mut ctx, 0x3100, hdc) as u32, DD::OK as u32);
                assert_eq!(
                    release_dc(&mut ctx, 0x3100, hdc) as u32,
                    DD::ERR_NODC as u32
                );
                let px = crate::guest::bytes(&ctx.memory, PIXELS, 32 * 20 * 2).unwrap();
                let black = px.chunks_exact(2).filter(|p| *p == [0, 0]).count();
                let other = px
                    .chunks_exact(2)
                    .filter(|p| *p != [0, 0] && *p != [0xff, 0xff])
                    .count();
                assert!(black > 10, "ink {black}");
                assert_eq!(other, 0, "1-bit text, 16-bit pixels");
            },
        );
    }
}
