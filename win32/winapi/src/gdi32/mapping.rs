//! Mapping modes: a DC's window and viewport origins and extents, which map logical
//! coordinates (what a program draws at) to device coordinates (pixels), and LPtoDP/DPtoLP.
//! Wine: dlls/gdi32/dc.c (the Set/Get/Offset/Scale functions) and dlls/win32u/mapping.c
//! (set_map_mode, MAPPING_FixIsotropic, NtGdiScale*ExtEx, NtGdiTransformPoints), with
//! DC_UpdateXforms' world-to-viewport transform: the world transform (SetGraphicsMode,
//! Get/Set/ModifyWorldTransform: dlls/win32u/mapping.c NtGdiModifyWorldTransform, dlls/win32u/dc.c
//! NtGdiGetTransform, set_graphics_mode) followed by the window-to-viewport mapping.
//!
//! Drawing doesn't apply the mapping yet: a program that draws with a mapping other than the
//! identity draws at its logical coordinates as if they were pixels (faked, reported once a
//! DC's mapping stops being the identity).

use runtime::Context;

use crate::{POINT, gdi32::HDC};

pub const MM_TEXT: i32 = 1;
pub const MM_LOMETRIC: i32 = 2;
pub const MM_HIMETRIC: i32 = 3;
pub const MM_LOENGLISH: i32 = 4;
pub const MM_HIENGLISH: i32 = 5;
pub const MM_TWIPS: i32 = 6;
pub const MM_ISOTROPIC: i32 = 7;
pub const MM_ANISOTROPIC: i32 = 8;

pub const GM_COMPATIBLE: i32 = 1;
pub const GM_ADVANCED: i32 = 2;

/// An XFORM (wingdi.h: six FLOATs, eM11 eM12 eM21 eM22 eDx eDy): x' = x * m11 + y * m21 + dx,
/// y' = x * m12 + y * m22 + dy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Xform {
    pub m11: f32,
    pub m12: f32,
    pub m21: f32,
    pub m22: f32,
    pub dx: f32,
    pub dy: f32,
}

impl Xform {
    pub const IDENTITY: Xform = Xform {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        dx: 0.0,
        dy: 0.0,
    };

    /// `self` followed by `then` (Microsoft: CombineTransform; Wine: dlls/win32u/mapping.c
    /// combine_transform, in FLOATs).
    pub fn then(&self, then: &Xform) -> Xform {
        let (a, b) = (self, then);
        Xform {
            m11: a.m11 * b.m11 + a.m12 * b.m21,
            m12: a.m11 * b.m12 + a.m12 * b.m22,
            m21: a.m21 * b.m11 + a.m22 * b.m21,
            m22: a.m21 * b.m12 + a.m22 * b.m22,
            dx: a.dx * b.m11 + a.dy * b.m21 + b.dx,
            dy: a.dx * b.m12 + a.dy * b.m22 + b.dy,
        }
    }

    /// The inverse; None when the determinant is within 1e-12 of 0 (Wine: dlls/win32u/dc.c
    /// DC_InvertXform: the determinant in double, the results stored as FLOATs).
    pub fn invert(&self) -> Option<Xform> {
        let det = f64::from(self.m11 * self.m22 - self.m12 * self.m21);
        if det > -1e-12 && det < 1e-12 {
            return None;
        }
        let m11 = (f64::from(self.m22) / det) as f32;
        let m12 = (f64::from(-self.m12) / det) as f32;
        let m21 = (f64::from(-self.m21) / det) as f32;
        let m22 = (f64::from(self.m11) / det) as f32;
        Some(Xform {
            m11,
            m12,
            m21,
            m22,
            dx: -self.dx * m11 - self.dy * m21,
            dy: -self.dx * m12 - self.dy * m22,
        })
    }

    /// A point through the transform, rounded (Wine: NtGdiTransformPoints, GDI_ROUND of the
    /// double sums).
    fn apply(&self, p: POINT) -> POINT {
        let (x, y) = (f64::from(p.x), f64::from(p.y));
        POINT {
            x: round(x * f64::from(self.m11) + y * f64::from(self.m21) + f64::from(self.dx)),
            y: round(x * f64::from(self.m12) + y * f64::from(self.m22) + f64::from(self.dy)),
        }
    }

    /// The XFORM's bytes as a program reads them.
    fn to_words(self) -> [f32; 6] {
        [self.m11, self.m12, self.m21, self.m22, self.dx, self.dy]
    }

    fn from_words([m11, m12, m21, m22, dx, dy]: [f32; 6]) -> Xform {
        Xform {
            m11,
            m12,
            m21,
            m22,
            dx,
            dy,
        }
    }
}

/// A DC's mapping (Wine's DC_ATTR map_mode, wnd_org/ext, vport_org/ext, graphics_mode and the
/// DC's xformWorld2Wnd), MM_TEXT's identity in GM_COMPATIBLE by default (dlls/win32u/dc.c
/// set_initial_dc_state).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mapping {
    pub mode: i32,
    pub wnd_org: (i32, i32),
    pub wnd_ext: (i32, i32),
    pub vport_org: (i32, i32),
    pub vport_ext: (i32, i32),
    pub graphics_mode: i32,
    pub world: Xform,
    /// SetLayout's layout (Wine: DC_ATTR layout; LAYOUT_RTL mirrors x) and the width of the
    /// DC's visible rectangle the mirror uses (Wine reads vis_rect in DC_UpdateXforms; here it is
    /// taken when SetLayout runs and when a bitmap is selected).
    pub layout: u32,
    pub vis_width: i32,
}

/// SetLayout's flags (Wine: include/wingdi.h).
pub const LAYOUT_RTL: u32 = 1;

impl Default for Mapping {
    fn default() -> Self {
        Mapping {
            mode: MM_TEXT,
            wnd_org: (0, 0),
            wnd_ext: (1, 1),
            vport_org: (0, 0),
            vport_ext: (1, 1),
            graphics_mode: GM_COMPATIBLE,
            world: Xform::IDENTITY,
            layout: 0,
            vis_width: 0,
        }
    }
}

/// Wine: dlls/win32u/mapping.c muldiv (kernelbase MulDiv: rounded, -1 on overflow or a zero
/// divisor).
pub fn muldiv(a: i32, b: i32, c: i32) -> i32 {
    if c == 0 {
        return -1;
    }
    // (i64: every product and sum of two i32s fits.)
    let (a, c) = if c < 0 {
        ((a as i64).wrapping_neg(), (c as i64).wrapping_neg())
    } else {
        (a as i64, c as i64)
    };
    let p = a.wrapping_mul(b as i64);
    let half = c >> 1; // (c > 0)
    let r = if (a < 0) == ((b as i64) < 0) {
        p.wrapping_add(half).checked_div(c)
    } else {
        p.wrapping_sub(half).checked_div(c)
    };
    let Some(r) = r else {
        return -1;
    };
    if !(-2147483647..=2147483647).contains(&r) {
        -1
    } else {
        r as i32
    }
}

/// Wine's GDI_ROUND: floor(x + 0.5).
fn round(x: f64) -> i32 {
    (x + 0.5).floor() as i32
}

/// The device's size in millimetres and pixels (GetDeviceCaps HORZSIZE/VERTSIZE, HORZRES/
/// VERTRES: Wine dlls/win32u/mapping.c get_dc_virtual_size/res, no virtual resolution set).
fn device_size_res() -> ((i32, i32), (i32, i32)) {
    let caps = |i| super::device_caps(i);
    (
        (
            caps(super::GetDeviceCapsArg::HORZSIZE),
            caps(super::GetDeviceCapsArg::VERTSIZE),
        ),
        (
            caps(super::GetDeviceCapsArg::HORZRES),
            caps(super::GetDeviceCapsArg::VERTRES),
        ),
    )
}

impl Mapping {
    pub fn is_identity(&self) -> bool {
        *self
            == Mapping {
                mode: self.mode,
                graphics_mode: self.graphics_mode,
                vis_width: self.vis_width,
                ..Mapping::default()
            }
    }

    fn scalable(&self) -> bool {
        self.mode == MM_ISOTROPIC || self.mode == MM_ANISOTROPIC
    }

    /// Wine: dlls/win32u/mapping.c set_map_mode: the extents each mode implies; FALSE for an
    /// unknown mode. Setting MM_ISOTROPIC or MM_ANISOTROPIC again keeps the extents.
    pub fn set_mode(&mut self, mode: i32) -> bool {
        if mode == self.mode && self.scalable() {
            return true;
        }
        let (size, res) = device_size_res();
        let metric = |wx: i32, wy: i32| ((wx, wy), (res.0, res.1.wrapping_neg()));
        let (wnd, vport) = match mode {
            MM_TEXT => ((1, 1), (1, 1)),
            MM_LOMETRIC | MM_ISOTROPIC => metric(size.0.wrapping_mul(10), size.1.wrapping_mul(10)),
            MM_HIMETRIC => metric(size.0.wrapping_mul(100), size.1.wrapping_mul(100)),
            MM_LOENGLISH => metric(muldiv(1000, size.0, 254), muldiv(1000, size.1, 254)),
            MM_HIENGLISH => metric(muldiv(10000, size.0, 254), muldiv(10000, size.1, 254)),
            MM_TWIPS => metric(muldiv(14400, size.0, 254), muldiv(14400, size.1, 254)),
            MM_ANISOTROPIC => (self.wnd_ext, self.vport_ext),
            _ => return false,
        };
        self.wnd_ext = wnd;
        self.vport_ext = vport;
        // Wine: an RTL layout is always MM_ANISOTROPIC; the mode's extents still apply.
        if self.layout & LAYOUT_RTL == 0 {
            self.mode = mode;
        }
        true
    }

    /// Wine: dlls/win32u/dc.c NtGdiSetLayout: the layout as given, the previous one back; a
    /// change to a right-to-left layout makes the mode MM_ANISOTROPIC. `vis_width` is the DC's
    /// visible width now (DC_UpdateXforms' vis_rect).
    pub fn set_layout(&mut self, layout: u32, vis_width: i32) -> u32 {
        let old = std::mem::replace(&mut self.layout, layout);
        self.vis_width = vis_width;
        if layout != old && layout & LAYOUT_RTL != 0 {
            self.mode = MM_ANISOTROPIC;
        }
        old
    }

    /// Wine: dlls/win32u/mapping.c MAPPING_FixIsotropic: the viewport extent shrunk on one axis
    /// so a logical unit is as long on both.
    pub fn fix_isotropic(&mut self) {
        let (size, res) = device_size_res();
        let xdim = (self.vport_ext.0 as f64 * size.0 as f64
            / (res.0 as f64 * self.wnd_ext.0 as f64))
            .abs();
        let ydim = (self.vport_ext.1 as f64 * size.1 as f64
            / (res.1 as f64 * self.wnd_ext.1 as f64))
            .abs();
        if xdim > ydim {
            let min = if self.vport_ext.0 >= 0 { 1 } else { -1 };
            self.vport_ext.0 = round(self.vport_ext.0 as f64 * ydim / xdim);
            if self.vport_ext.0 == 0 {
                self.vport_ext.0 = min;
            }
        } else {
            let min = if self.vport_ext.1 >= 0 { 1 } else { -1 };
            self.vport_ext.1 = round(self.vport_ext.1 as f64 * xdim / ydim);
            if self.vport_ext.1 == 0 {
                self.vport_ext.1 = min;
            }
        }
    }

    /// NtGdiComputeXformCoefficients: MM_ISOTROPIC's fix after an extent changes.
    pub fn recompute(&mut self) {
        if self.mode == MM_ISOTROPIC {
            self.fix_isotropic();
        }
    }

    /// Wine: dlls/win32u/dc.c construct_window_to_viewport (doubles stored as FLOATs). A
    /// right-to-left layout negates the x scale and mirrors the x offset in the visible width.
    fn wnd_to_vport(&self) -> Xform {
        let rtl = self.layout & LAYOUT_RTL != 0;
        let mut sx = self.vport_ext.0 as f64 / self.wnd_ext.0 as f64;
        if rtl {
            sx = -sx;
        }
        let sy = self.vport_ext.1 as f64 / self.wnd_ext.1 as f64;
        let mut dx = self.vport_org.0 as f64 - sx * self.wnd_org.0 as f64;
        if rtl {
            dx = f64::from(self.vis_width) - 1.0 - dx;
        }
        Xform {
            m11: sx as f32,
            m12: 0.0,
            m21: 0.0,
            m22: sy as f32,
            dx: dx as f32,
            dy: (self.vport_org.1 as f64 - sy * self.wnd_org.1 as f64) as f32,
        }
    }

    /// Wine: dlls/win32u/dc.c DC_UpdateXforms: xformWorld2Vport, the world transform followed
    /// by the window-to-viewport one.
    pub fn world_to_vport(&self) -> Xform {
        self.world.then(&self.wnd_to_vport())
    }

    /// Wine: dlls/win32u/mapping.c lp_to_dp (NtGdiTransformPoints(NtGdiLPtoDP)).
    pub fn lp_to_dp(&self, p: POINT) -> POINT {
        self.world_to_vport().apply(p)
    }

    /// Wine: dlls/win32u/mapping.c NtGdiTransformPoints(NtGdiDPtoLP): the inverse transform;
    /// None when it can't be inverted (vport2WorldValid false).
    pub fn dp_to_lp(&self, p: POINT) -> Option<POINT> {
        Some(self.world_to_vport().invert()?.apply(p))
    }
}

/// Run `f` on the DC's mapping; None for an invalid DC. A mapping that stops being the identity
/// is reported (drawing doesn't apply it).
fn with_mapping<R>(hdc: HDC, f: impl FnOnce(&mut Mapping) -> R) -> Option<R> {
    let mut gdi = super::lock();
    let Some(dc) = gdi.dcs.get_mut(hdc) else {
        drop(gdi);
        // (Wine: dlls/gdi32/dc.c get_dc_attr: ERROR_INVALID_HANDLE.)
        crate::kernel32::set_last_error(6);
        return None;
    };
    let r = f(&mut dc.mapping);
    if !dc.mapping.is_identity() {
        crate::faked::faked!(
            "gdi32",
            "mapping modes: a DC's window/viewport mapping is kept, but drawing ignores it"
        );
    }
    Some(r)
}

fn write_size(ctx: &mut Context, p: u32, s: (i32, i32)) {
    if p != 0 {
        ctx.memory.write::<[i32; 2]>(p, [s.0, s.1]);
    }
}

/// Whether the DC's window and viewport y extents differ in sign, so logical y grows upward:
/// DrawText then lays lines out downward by subtracting (Wine: dlls/user32/text.c DrawTextExW,
/// invert_y, set only in GM_COMPATIBLE: FALSE in GM_ADVANCED, issue 1479). FALSE for an
/// invalid DC.
pub fn dc_y_inverted(hdc: HDC) -> bool {
    with_mapping(hdc, |m| {
        m.graphics_mode == GM_COMPATIBLE && (m.wnd_ext.1 > 0) != (m.vport_ext.1 > 0)
    })
    .unwrap_or(false)
}

// Wine: dlls/gdi32/dc.c GetMapMode (0 for an invalid DC)
#[win32_derive::dllexport(nolock)]
pub fn GetMapMode(_ctx: &mut Context, hdc: HDC) -> i32 {
    with_mapping(hdc, |m| m.mode).unwrap_or(0)
}

// Wine: dlls/gdi32/dc.c SetMapMode (NtGdiGetAndSetDCDword(NtGdiSetMapMode): the old mode; 0 for
// an invalid DC or an unknown mode, win32u/mapping.c set_map_mode)
#[win32_derive::dllexport(nolock)]
pub fn SetMapMode(_ctx: &mut Context, hdc: HDC, mode: i32) -> i32 {
    with_mapping(hdc, |m| {
        let old = m.mode;
        if m.set_mode(mode) { old } else { 0 }
    })
    .unwrap_or(0)
}

/// Get{Window,Viewport}{Ext,Org}Ex: Wine dlls/gdi32/dc.c (FALSE for an invalid DC).
fn get_pair(ctx: &mut Context, hdc: HDC, out: u32, pick: fn(&Mapping) -> (i32, i32)) -> bool {
    match with_mapping(hdc, |m| pick(m)) {
        Some(v) => {
            write_size(ctx, out, v);
            true
        }
        None => false,
    }
}

// Wine: dlls/gdi32/dc.c GetWindowExtEx
#[win32_derive::dllexport(nolock)]
pub fn GetWindowExtEx(ctx: &mut Context, hdc: HDC, lpsize: u32) -> bool {
    get_pair(ctx, hdc, lpsize, |m| m.wnd_ext)
}

// Wine: dlls/gdi32/dc.c GetViewportExtEx
#[win32_derive::dllexport(nolock)]
pub fn GetViewportExtEx(ctx: &mut Context, hdc: HDC, lpsize: u32) -> bool {
    get_pair(ctx, hdc, lpsize, |m| m.vport_ext)
}

// Wine: dlls/gdi32/dc.c GetWindowOrgEx
#[win32_derive::dllexport(nolock)]
pub fn GetWindowOrgEx(ctx: &mut Context, hdc: HDC, lppoint: u32) -> bool {
    get_pair(ctx, hdc, lppoint, |m| m.wnd_org)
}

// Wine: dlls/gdi32/dc.c GetViewportOrgEx
#[win32_derive::dllexport(nolock)]
pub fn GetViewportOrgEx(ctx: &mut Context, hdc: HDC, lppoint: u32) -> bool {
    get_pair(ctx, hdc, lppoint, |m| m.vport_org)
}

/// Wine: dlls/gdi32/dc.c SetWindowExtEx/SetViewportExtEx: the old extent out; outside
/// MM_ISOTROPIC/MM_ANISOTROPIC nothing changes (TRUE); a zero extent is FALSE.
fn set_ext(ctx: &mut Context, hdc: HDC, x: i32, y: i32, out: u32, viewport: bool) -> bool {
    let r = with_mapping(hdc, |m| {
        let slot = if viewport { m.vport_ext } else { m.wnd_ext };
        if !m.scalable() {
            return (slot, true);
        }
        if x == 0 || y == 0 {
            return (slot, false);
        }
        if viewport {
            m.vport_ext = (x, y);
        } else {
            m.wnd_ext = (x, y);
        }
        m.recompute();
        (slot, true)
    });
    match r {
        Some((old, ok)) => {
            write_size(ctx, out, old);
            ok
        }
        None => false,
    }
}

// Wine: dlls/gdi32/dc.c SetWindowExtEx
#[win32_derive::dllexport(nolock)]
pub fn SetWindowExtEx(ctx: &mut Context, hdc: HDC, x: i32, y: i32, lpsz: u32) -> bool {
    set_ext(ctx, hdc, x, y, lpsz, false)
}

// Wine: dlls/gdi32/dc.c SetViewportExtEx
#[win32_derive::dllexport(nolock)]
pub fn SetViewportExtEx(ctx: &mut Context, hdc: HDC, x: i32, y: i32, lpsz: u32) -> bool {
    set_ext(ctx, hdc, x, y, lpsz, true)
}

/// Wine: dlls/gdi32/dc.c Set/Offset{Window,Viewport}OrgEx: the old origin out, then the new one
/// (offset: added to the old).
fn set_org(
    ctx: &mut Context,
    hdc: HDC,
    x: i32,
    y: i32,
    out: u32,
    viewport: bool,
    offset: bool,
) -> bool {
    let r = with_mapping(hdc, |m| {
        let slot = if viewport {
            &mut m.vport_org
        } else {
            &mut m.wnd_org
        };
        let old = *slot;
        *slot = if offset {
            (old.0.wrapping_add(x), old.1.wrapping_add(y))
        } else {
            (x, y)
        };
        old
    });
    match r {
        Some(old) => {
            write_size(ctx, out, old);
            true
        }
        None => false,
    }
}

// Wine: dlls/gdi32/dc.c SetWindowOrgEx
#[win32_derive::dllexport(nolock)]
pub fn SetWindowOrgEx(ctx: &mut Context, hdc: HDC, x: i32, y: i32, lppt: u32) -> bool {
    set_org(ctx, hdc, x, y, lppt, false, false)
}

// Wine: dlls/gdi32/dc.c SetViewportOrgEx
#[win32_derive::dllexport(nolock)]
pub fn SetViewportOrgEx(ctx: &mut Context, hdc: HDC, x: i32, y: i32, lppt: u32) -> bool {
    set_org(ctx, hdc, x, y, lppt, true, false)
}

// Wine: dlls/gdi32/dc.c OffsetWindowOrgEx
#[win32_derive::dllexport(nolock)]
pub fn OffsetWindowOrgEx(ctx: &mut Context, hdc: HDC, x: i32, y: i32, lppt: u32) -> bool {
    set_org(ctx, hdc, x, y, lppt, false, true)
}

// Wine: dlls/gdi32/dc.c OffsetViewportOrgEx
#[win32_derive::dllexport(nolock)]
pub fn OffsetViewportOrgEx(ctx: &mut Context, hdc: HDC, x: i32, y: i32, lppt: u32) -> bool {
    set_org(ctx, hdc, x, y, lppt, true, true)
}

/// Wine: dlls/win32u/mapping.c NtGdiScaleViewportExtEx/NtGdiScaleWindowExtEx: the old extent
/// out; in MM_ISOTROPIC/MM_ANISOTROPIC the extent times num / denom (truncated, 0 becomes 1),
/// a zero factor FALSE; other modes TRUE, unchanged.
fn scale_ext(ctx: &mut Context, hdc: HDC, f: [i32; 4], out: u32, viewport: bool) -> bool {
    let [xn, xd, yn, yd] = f;
    let r = with_mapping(hdc, |m| {
        let old = if viewport { m.vport_ext } else { m.wnd_ext };
        if !m.scalable() {
            return (old, true);
        }
        if xn == 0 || xd == 0 || yn == 0 || yd == 0 {
            return (old, false);
        }
        let scale = |v: i32, n: i32, d: i32| {
            let s = (v as i64)
                .wrapping_mul(n as i64)
                .checked_div(d as i64)
                .unwrap_or(0) as i32;
            if s == 0 { 1 } else { s }
        };
        let new = (scale(old.0, xn, xd), scale(old.1, yn, yd));
        if viewport {
            m.vport_ext = new;
        } else {
            m.wnd_ext = new;
        }
        m.recompute();
        (old, true)
    });
    match r {
        Some((old, ok)) => {
            write_size(ctx, out, old);
            ok
        }
        None => false,
    }
}

// Wine: dlls/gdi32/dc.c ScaleViewportExtEx -> win32u/mapping.c NtGdiScaleViewportExtEx
#[win32_derive::dllexport(nolock)]
pub fn ScaleViewportExtEx(
    ctx: &mut Context,
    hdc: HDC,
    xn: i32,
    xd: i32,
    yn: i32,
    yd: i32,
    lpsz: u32,
) -> bool {
    scale_ext(ctx, hdc, [xn, xd, yn, yd], lpsz, true)
}

// Wine: dlls/gdi32/dc.c ScaleWindowExtEx -> win32u/mapping.c NtGdiScaleWindowExtEx
#[win32_derive::dllexport(nolock)]
pub fn ScaleWindowExtEx(
    ctx: &mut Context,
    hdc: HDC,
    xn: i32,
    xd: i32,
    yn: i32,
    yd: i32,
    lpsz: u32,
) -> bool {
    scale_ext(ctx, hdc, [xn, xd, yn, yd], lpsz, false)
}

/// Wine: dlls/gdi32/dc.c LPtoDP/DPtoLP (NtGdiTransformPoints): each of the points in place;
/// FALSE for an invalid DC, or DPtoLP with a transform that can't be inverted.
fn transform(ctx: &mut Context, hdc: HDC, pts: u32, count: i32, to_device: bool) -> bool {
    let Some(m) = with_mapping(hdc, |m| *m) else {
        return false;
    };
    // (DPtoLP: an inverse transform that doesn't exist fails before any point changes.)
    if !to_device && m.dp_to_lp(POINT::default()).is_none() {
        return false;
    }
    let n = count.max(0) as u32;
    let Some(bytes) = n.checked_mul(8) else {
        return false;
    };
    if n != 0 && crate::guest::bytes(&ctx.memory, pts, bytes as usize).is_none() {
        crate::guest::bad_pointer(if to_device { "LPtoDP" } else { "DPtoLP" }, pts);
        return false;
    }
    for i in 0..n {
        let at = pts.wrapping_add(i.wrapping_mul(8));
        let [x, y] = ctx.memory.read::<[i32; 2]>(at);
        let p = POINT { x, y };
        let q = if to_device {
            m.lp_to_dp(p)
        } else {
            match m.dp_to_lp(p) {
                Some(q) => q,
                None => return false,
            }
        };
        ctx.memory.write::<[i32; 2]>(at, [q.x, q.y]);
    }
    true
}

// Wine: dlls/gdi32/dc.c LPtoDP (NtGdiTransformPoints(NtGdiLPtoDP))
#[win32_derive::dllexport(nolock)]
pub fn LPtoDP(ctx: &mut Context, hdc: HDC, lppt: u32, c: i32) -> bool {
    transform(ctx, hdc, lppt, c, true)
}

// Wine: dlls/gdi32/dc.c DPtoLP (NtGdiTransformPoints(NtGdiDPtoLP))
#[win32_derive::dllexport(nolock)]
pub fn DPtoLP(ctx: &mut Context, hdc: HDC, lppt: u32, c: i32) -> bool {
    transform(ctx, hdc, lppt, c, false)
}

const MWT_IDENTITY: u32 = 1;
const MWT_LEFTMULTIPLY: u32 = 2;
const MWT_RIGHTMULTIPLY: u32 = 3;
const MWT_SET: u32 = 4;

// Wine: dlls/gdi32/dc.c GetGraphicsMode (the DC's graphics_mode; 0 for an invalid DC)
#[win32_derive::dllexport(nolock)]
pub fn GetGraphicsMode(_ctx: &mut Context, hdc: HDC) -> i32 {
    with_mapping(hdc, |m| m.graphics_mode).unwrap_or(0)
}

// Wine: dlls/gdi32/dc.c SetGraphicsMode (NtGdiGetAndSetDCDword(NtGdiSetGraphicsMode): the
// previous mode, or 0) -> dlls/win32u/dc.c set_graphics_mode (the same mode again is TRUE; a
// mode outside GM_COMPATIBLE..=GM_ADVANCED is FALSE; the world transform is kept either way)
#[win32_derive::dllexport(nolock)]
pub fn SetGraphicsMode(_ctx: &mut Context, hdc: HDC, iMode: i32) -> i32 {
    with_mapping(hdc, |m| {
        let prev = m.graphics_mode;
        if iMode == prev {
            return prev;
        }
        if !(GM_COMPATIBLE..=GM_ADVANCED).contains(&iMode) {
            return 0;
        }
        m.graphics_mode = iMode;
        prev
    })
    .unwrap_or(0)
}

// Wine: dlls/gdi32/dc.c GetWorldTransform -> dlls/win32u/dc.c NtGdiGetTransform(0x203): the
// DC's world transform (xformWorld2Wnd); FALSE for an invalid DC.
#[win32_derive::dllexport(nolock)]
pub fn GetWorldTransform(ctx: &mut Context, hdc: HDC, lpxf: u32) -> bool {
    let Some(world) = with_mapping(hdc, |m| m.world) else {
        return false;
    };
    if crate::guest::bytes(&ctx.memory, lpxf, 24).is_none() {
        crate::guest::bad_pointer("GetWorldTransform", lpxf);
        return false;
    }
    ctx.memory.write::<[f32; 6]>(lpxf, world.to_words());
    true
}

/// Wine: dlls/win32u/mapping.c NtGdiModifyWorldTransform: MWT_IDENTITY resets the world
/// transform; MWT_LEFTMULTIPLY puts `xf` before it, MWT_RIGHTMULTIPLY after it (in any graphics
/// mode); MWT_SET replaces it only in GM_ADVANCED and with eM11 * eM22 != eM12 * eM21. FALSE for
/// a NULL transform (but MWT_IDENTITY's), an unknown mode, or an invalid DC (dlls/gdi32/dc.c
/// get_dc_attr, checked first).
fn modify_world(ctx: &mut Context, hdc: HDC, lpxf: u32, mode: u32, who: &str) -> bool {
    if with_mapping(hdc, |_| ()).is_none() {
        return false;
    }
    if lpxf == 0 && mode != MWT_IDENTITY {
        return false;
    }
    let xf = if lpxf == 0 {
        Xform::IDENTITY
    } else if crate::guest::bytes(&ctx.memory, lpxf, 24).is_none() {
        crate::guest::bad_pointer(who, lpxf);
        return false;
    } else {
        Xform::from_words(ctx.memory.read::<[f32; 6]>(lpxf))
    };
    with_mapping(hdc, |m| match mode {
        MWT_IDENTITY => {
            m.world = Xform::IDENTITY;
            true
        }
        MWT_LEFTMULTIPLY => {
            m.world = xf.then(&m.world);
            true
        }
        MWT_RIGHTMULTIPLY => {
            m.world = m.world.then(&xf);
            true
        }
        MWT_SET => {
            let ok = m.graphics_mode == GM_ADVANCED && xf.m11 * xf.m22 != xf.m12 * xf.m21;
            if ok {
                m.world = xf;
            }
            ok
        }
        _ => false,
    })
    .unwrap_or(false)
}

// Wine: dlls/gdi32/dc.c ModifyWorldTransform -> NtGdiModifyWorldTransform (modify_world)
#[win32_derive::dllexport(nolock)]
pub fn ModifyWorldTransform(ctx: &mut Context, hdc: HDC, lpxf: u32, mode: u32) -> bool {
    modify_world(ctx, hdc, lpxf, mode, "ModifyWorldTransform")
}

// Wine: dlls/gdi32/dc.c SetWorldTransform -> NtGdiModifyWorldTransform(MWT_SET) (modify_world)
#[win32_derive::dllexport(nolock)]
pub fn SetWorldTransform(ctx: &mut Context, hdc: HDC, lpxf: u32) -> bool {
    modify_world(ctx, hdc, lpxf, MWT_SET, "SetWorldTransform")
}

#[cfg(test)]
#[path = "tests_world_transform.rs"]
mod tests_world_transform;

/// Wine's dlls/gdi32/tests/mapping.c checks: test_world_transform's GM_COMPATIBLE half (the GM_ADVANCED
/// half: tests_world_transform.rs), test_isotropic_mapping
/// (test_SetWindowExt/test_SetViewportExt) and the Scale/Offset functions' rules
/// (dlls/win32u/mapping.c, dlls/gdi32/dc.c). Expected values come from the Wine tests, in terms of
/// GetDeviceCaps as there.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::gdi32::{CreateCompatibleDC, DeleteDC, GetDeviceCapsArg as C, device_caps};

    const OUT: u32 = 0x2000;

    /// mapping.c rough_match: within 0.5%.
    fn rough(got: i32, expected: i32) -> bool {
        muldiv(got - expected, 1000, expected).abs() <= 5
    }

    fn ext(ctx: &mut Context, f: fn(&mut Context, HDC, u32) -> bool, hdc: HDC) -> (i32, i32) {
        assert!(f(ctx, hdc, OUT));
        let [x, y] = ctx.memory.read::<[i32; 2]>(OUT);
        (x, y)
    }

    fn lp_to_dp(ctx: &mut Context, hdc: HDC) -> (i32, i32) {
        ctx.memory.write::<[i32; 2]>(OUT + 0x10, [1000, 1000]);
        assert!(LPtoDP(ctx, hdc, OUT + 0x10, 1));
        let [x, y] = ctx.memory.read::<[i32; 2]>(OUT + 0x10);
        (x, y)
    }

    /// test_world_transform: MM_TEXT's identity, MM_LOMETRIC's extents and LPtoDP, back to
    /// MM_TEXT; SetViewportExtEx outside the scalable modes only reports the old extent;
    /// MM_ANISOTROPIC keeps the extents and takes a negative viewport.
    #[test]
    fn world_transform_compatible() {
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        let hdc = CreateCompatibleDC(ctx, HDC::null());
        let (size_cx, size_cy) = (device_caps(C::HORZSIZE), device_caps(C::VERTSIZE));
        let (res_x, res_y) = (device_caps(C::HORZRES), device_caps(C::VERTRES));
        let (dpi_x, dpi_y) = (device_caps(C::LOGPIXELSX), device_caps(C::LOGPIXELSY));
        assert!(size_cx > 0 && size_cy > 0);

        assert_eq!(ext(ctx, GetViewportExtEx, hdc), (1, 1));
        assert_eq!(ext(ctx, GetWindowExtEx, hdc), (1, 1));
        assert_eq!(lp_to_dp(ctx, hdc), (1000, 1000));

        assert_eq!(SetMapMode(ctx, hdc, MM_LOMETRIC), MM_TEXT);
        assert_eq!(ext(ctx, GetViewportExtEx, hdc), (res_x, -res_y));
        let (wx, wy) = ext(ctx, GetWindowExtEx, hdc);
        assert!(
            rough(wx, size_cx * 10) || rough(wx, muldiv(res_x, 254, dpi_x)),
            "{wx}"
        );
        assert!(
            rough(wy, size_cy * 10) || rough(wy, muldiv(res_y, 254, dpi_y)),
            "{wy}"
        );
        let (x, y) = lp_to_dp(ctx, hdc);
        assert!(rough(x, muldiv(1000 / 10, res_x, size_cx)), "{x}");
        assert!(rough(y, -muldiv(1000 / 10, res_y, size_cy)), "{y}");
        assert_eq!(GetMapMode(ctx, hdc), MM_LOMETRIC);

        assert_eq!(SetMapMode(ctx, hdc, MM_TEXT), MM_LOMETRIC);
        assert_eq!(ext(ctx, GetViewportExtEx, hdc), (1, 1));
        assert_eq!(ext(ctx, GetWindowExtEx, hdc), (1, 1));
        assert_eq!(lp_to_dp(ctx, hdc), (1000, 1000));

        ctx.memory.write::<[u32; 2]>(OUT, [0xdeadbeef; 2]);
        assert!(SetViewportExtEx(ctx, hdc, -1, -1, OUT));
        assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [1, 1]);
        assert_eq!(
            ext(ctx, GetViewportExtEx, hdc),
            (1, 1),
            "MM_TEXT: unchanged"
        );

        assert_eq!(SetMapMode(ctx, hdc, MM_ANISOTROPIC), MM_TEXT);
        assert_eq!(ext(ctx, GetViewportExtEx, hdc), (1, 1));
        assert_eq!(ext(ctx, GetWindowExtEx, hdc), (1, 1));
        ctx.memory.write::<[u32; 2]>(OUT, [0xdeadbeef; 2]);
        assert!(SetViewportExtEx(ctx, hdc, -1, -1, OUT));
        assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [1, 1]);
        assert_eq!(ext(ctx, GetViewportExtEx, hdc), (-1, -1));
        assert_eq!(lp_to_dp(ctx, hdc), (-1000, -1000));

        // An unknown mode: 0, the mode unchanged (win32u/mapping.c set_map_mode's default).
        assert_eq!(SetMapMode(ctx, hdc, 0), 0);
        assert_eq!(SetMapMode(ctx, hdc, 9), 0);
        assert_eq!(GetMapMode(ctx, hdc), MM_ANISOTROPIC);
        DeleteDC(ctx, hdc);
        // An invalid DC: 0 / FALSE (dlls/gdi32/dc.c, get_dc_attr fails).
        let hdc = HDC::from_raw(0x7777_0000);
        assert_eq!(GetMapMode(ctx, hdc), 0);
        assert_eq!(SetMapMode(ctx, hdc, MM_TEXT), 0);
        assert!(!GetWindowExtEx(ctx, hdc, OUT));
        assert!(!LPtoDP(ctx, hdc, OUT, 1));
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(!GetWindowExtEx(ctx, hdc, OUT));
        assert_eq!(crate::kernel32::GetLastError(ctx), 6); // ERROR_INVALID_HANDLE
    }

    fn set_window_ext(ctx: &mut Context, hdc: HDC, cx: i32, cy: i32, vp: (i32, i32)) {
        let org = (
            ext(ctx, GetWindowOrgEx, hdc),
            ext(ctx, GetViewportOrgEx, hdc),
        );
        SetWindowExtEx(ctx, hdc, cx, cy, 0);
        assert_eq!(ext(ctx, GetWindowExtEx, hdc), (cx, cy));
        let v = ext(ctx, GetViewportExtEx, hdc);
        assert!(
            rough(v.0, vp.0) && rough(v.1, vp.1),
            "viewport {v:?}, expected {vp:?}"
        );
        assert_eq!(
            (
                ext(ctx, GetWindowOrgEx, hdc),
                ext(ctx, GetViewportOrgEx, hdc)
            ),
            org
        );
    }

    fn set_viewport_ext(ctx: &mut Context, hdc: HDC, cx: i32, cy: i32, vp: (i32, i32)) {
        let before = (
            ext(ctx, GetWindowOrgEx, hdc),
            ext(ctx, GetViewportOrgEx, hdc),
            ext(ctx, GetWindowExtEx, hdc),
        );
        SetViewportExtEx(ctx, hdc, cx, cy, 0);
        let v = ext(ctx, GetViewportExtEx, hdc);
        assert!(
            rough(v.0, vp.0) && rough(v.1, vp.1),
            "viewport {v:?}, expected {vp:?}"
        );
        let after = (
            ext(ctx, GetWindowOrgEx, hdc),
            ext(ctx, GetViewportOrgEx, hdc),
            ext(ctx, GetWindowExtEx, hdc),
        );
        assert_eq!(after, before);
    }

    /// test_isotropic_mapping, step for step.
    #[test]
    fn isotropic_mapping() {
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        let hdc = CreateCompatibleDC(ctx, HDC::null());
        SetMapMode(ctx, hdc, MM_ISOTROPIC);
        let win = ext(ctx, GetWindowExtEx, hdc);
        let vp = ext(ctx, GetViewportExtEx, hdc);
        let (wx, wy, vx, vy) = (win.0, win.1, vp.0, vp.1);
        set_viewport_ext(ctx, hdc, 10 * vx, 10 * vy, (10 * vx, 10 * vy));
        set_window_ext(ctx, hdc, wx, wy, (10 * vx, 10 * vy));
        set_window_ext(ctx, hdc, 2 * wx, wy, (10 * vx, 5 * vy));
        set_window_ext(ctx, hdc, wx, wy, (5 * vx, 5 * vy));
        set_viewport_ext(ctx, hdc, 4 * vx, 2 * vy, (2 * vx, 2 * vy));
        set_viewport_ext(ctx, hdc, vx, 2 * vy, (vx, vy));
        set_viewport_ext(ctx, hdc, 2 * vx, 2 * vy, (2 * vx, 2 * vy));
        set_viewport_ext(ctx, hdc, 4 * vx, 2 * vy, (2 * vx, 2 * vy));
        set_window_ext(ctx, hdc, 4 * wx, 2 * wy, (2 * vx, vy));
        set_viewport_ext(ctx, hdc, -2 * vx, -4 * vy, (-2 * vx, -vy));
        set_viewport_ext(ctx, hdc, -2 * vx, -vy, (-2 * vx, -vy));
        set_window_ext(ctx, hdc, -4 * wx, -2 * wy, (-2 * vx, -vy));
        set_window_ext(ctx, hdc, 4 * wx, -4 * wy, (-vx, -vy));
        DeleteDC(ctx, hdc);
    }

    /// Origins (dlls/gdi32/dc.c Set/Offset*OrgEx: the old origin out, any mode) and the scale
    /// functions (win32u/mapping.c NtGdiScale*ExtEx: the old extent out; only in the scalable
    /// modes, truncated, a 0 result 1, a zero factor FALSE); DPtoLP inverts LPtoDP.
    #[test]
    fn origins_and_scaling() {
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        let hdc = CreateCompatibleDC(ctx, HDC::null());
        assert!(SetWindowOrgEx(ctx, hdc, 10, 20, OUT));
        assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [0, 0]);
        assert!(OffsetWindowOrgEx(ctx, hdc, 5, -5, OUT));
        assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [10, 20]);
        assert_eq!(ext(ctx, GetWindowOrgEx, hdc), (15, 15));
        assert!(SetViewportOrgEx(ctx, hdc, 100, 200, 0));
        assert!(OffsetViewportOrgEx(ctx, hdc, 1, 2, OUT));
        assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [100, 200]);
        assert_eq!(ext(ctx, GetViewportOrgEx, hdc), (101, 202));
        // MM_TEXT: device = logical - window origin + viewport origin.
        assert_eq!(lp_to_dp(ctx, hdc), (1000 - 15 + 101, 1000 - 15 + 202));
        ctx.memory.write::<[i32; 2]>(OUT + 0x10, [1086, 1187]);
        assert!(DPtoLP(ctx, hdc, OUT + 0x10, 1));
        assert_eq!(ctx.memory.read::<[i32; 2]>(OUT + 0x10), [1000, 1000]);

        // Scaling outside MM_ISOTROPIC/MM_ANISOTROPIC: TRUE, the old extent, nothing changes.
        assert!(ScaleViewportExtEx(ctx, hdc, 2, 1, 2, 1, OUT));
        assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [1, 1]);
        assert_eq!(ext(ctx, GetViewportExtEx, hdc), (1, 1));
        SetMapMode(ctx, hdc, MM_ANISOTROPIC);
        SetWindowExtEx(ctx, hdc, 100, 50, 0);
        SetViewportExtEx(ctx, hdc, 10, 10, 0);
        assert!(ScaleViewportExtEx(ctx, hdc, 3, 2, 1, 3, OUT));
        assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [10, 10]);
        assert_eq!(
            ext(ctx, GetViewportExtEx, hdc),
            (15, 3),
            "10*3/2, 10*1/3 truncated"
        );
        assert!(ScaleWindowExtEx(ctx, hdc, 1, 1000, -1, 2, OUT));
        assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [100, 50]);
        assert_eq!(ext(ctx, GetWindowExtEx, hdc), (1, -25), "0 becomes 1");
        assert!(!ScaleWindowExtEx(ctx, hdc, 0, 1, 1, 1, 0));
        assert!(!ScaleViewportExtEx(ctx, hdc, 1, 1, 1, 0, 0));
        assert!(!SetWindowExtEx(ctx, hdc, 0, 5, 0), "a zero extent");
        DeleteDC(ctx, hdc);
    }
}
