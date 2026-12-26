// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// num_colours, DrawDibBegin, DrawDibDraw follow Wine's dlls/msvfw32/drawdib.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/msvfw32/drawdib.c:
//   Copyright 2000 Bradley Baetz
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! msvfw32.dll (Video for Windows): the installable-compressor API and the MCI video window.
//! A browser page has no Video for Windows codecs installed (no drivers32 entries) and winapi
//! has no MCI AVI player, so ICOpen finds no codec, as Wine on a machine without one, and
//! MCIWndCreate makes no window (reported).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use runtime::Context;

/// ICERR_BADHANDLE (-8).
const ICERR_BADHANDLE: u32 = (-8i32) as u32;

const BI_RGB: u32 = 0;
const SRCCOPY: u32 = 0x00cc_0020;

const DDF_UPDATE: u32 = 0x0002;
const DDF_SAME_HDC: u32 = 0x0004;
const DDF_SAME_DRAW: u32 = 0x0008;
const DDF_DONTDRAW: u32 = 0x0010;
const DDF_BUFFER: u32 = 0x0040;
const DDF_BACKGROUNDPAL: u32 = 0x0200;
const DDF_NOTKEYFRAME: u32 = 0x0400;

struct DrawDibEntry {
    begun: bool,
    hdc: u32,
    dx_dst: i32,
    dy_dst: i32,
    dx_src: i32,
    dy_src: i32,
    bi_header: [u8; 40],
    saved_bmi: Vec<u8>,
    saved_bits: Vec<u8>,
    saved_width: i32,
    saved_height: i32,
}

impl DrawDibEntry {
    fn new() -> Self {
        Self {
            begun: false,
            hdc: 0,
            dx_dst: 0,
            dy_dst: 0,
            dx_src: 0,
            dy_src: 0,
            bi_header: [0u8; 40],
            saved_bmi: Vec::new(),
            saved_bits: Vec::new(),
            saved_width: 0,
            saved_height: 0,
        }
    }

    fn reset(&mut self) {
        self.begun = false;
        self.hdc = 0;
        self.bi_header = [0u8; 40];
        self.saved_bmi = Vec::new();
        self.saved_bits = Vec::new();
        self.saved_width = 0;
        self.saved_height = 0;
    }
}

struct DrawDibTable {
    next_handle: u32,
    entries: HashMap<u32, DrawDibEntry>,
}

static DRAWDIB: LazyLock<Mutex<DrawDibTable>> = LazyLock::new(|| {
    Mutex::new(DrawDibTable {
        next_handle: 1,
        entries: HashMap::new(),
    })
});

fn drawdib_lock() -> std::sync::MutexGuard<'static, DrawDibTable> {
    DRAWDIB
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Clone, Copy)]
struct DibInfo {
    bi_size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    clr_used: u32,
    raw: [u8; 40],
}

fn read_dib_info(mem: &runtime::Memory, lpbi: u32) -> Option<DibInfo> {
    if lpbi == 0 {
        return None;
    }
    let bytes = crate::guest::bytes(mem, lpbi, 40)?;
    let raw: [u8; 40] = bytes.try_into().ok()?;
    let u32_at = |o: usize| -> Option<u32> {
        let s = raw.get(o..o.checked_add(4)?)?;
        Some(u32::from_le_bytes(s.try_into().ok()?))
    };
    let u16_at = |o: usize| -> Option<u16> {
        let s = raw.get(o..o.checked_add(2)?)?;
        Some(u16::from_le_bytes(s.try_into().ok()?))
    };
    Some(DibInfo {
        bi_size: u32_at(0)?,
        width: u32_at(4)? as i32,
        height: u32_at(8)? as i32,
        planes: u16_at(12)?,
        bit_count: u16_at(14)?,
        compression: u32_at(16)?,
        clr_used: u32_at(32)?,
        raw,
    })
}

// provenance: wine-port dlls/msvfw32/drawdib.c num_colours (LGPL-2.1-or-later)
fn num_colours(info: &DibInfo) -> u32 {
    if info.clr_used != 0 {
        info.clr_used
    } else if info.bit_count <= 8 {
        1u32.checked_shl(u32::from(info.bit_count)).unwrap_or(0)
    } else {
        0
    }
}

fn validate_dib_info(info: &DibInfo) -> bool {
    if info.bi_size < 40 {
        return false;
    }
    if info.compression != BI_RGB {
        crate::faked::faked!(
            "msvfw32",
            "DrawDib: compressed DIBs have no Video for Windows codec installed, returning FALSE"
        );
        return false;
    }
    // Wine: dlls/msvfw32/drawdib.c DrawDibBegin: rejects biHeight <= 0 ("we don't draw inverted
    // DIBs") and invalid dimensions/depths (CreateDIBSection fails).
    if info.width <= 0 || info.height <= 0 || info.planes != 1 {
        return false;
    }
    matches!(info.bit_count, 1 | 4 | 8 | 16 | 24 | 32)
}

/// DrawDibOpen: allocate a new DrawDib context handle.
// Wine: dlls/msvfw32/drawdib.c DrawDibOpen
#[win32_derive::dllexport]
pub fn DrawDibOpen(_ctx: &mut Context) -> u32 {
    let mut table = drawdib_lock();
    while table.next_handle == 0 || table.entries.contains_key(&table.next_handle) {
        table.next_handle = table.next_handle.wrapping_add(1);
    }
    let h = table.next_handle;
    table.next_handle = table.next_handle.wrapping_add(1);
    table.entries.insert(h, DrawDibEntry::new());
    h
}

/// DrawDibClose: close and release a DrawDib context handle.
// Wine: dlls/msvfw32/drawdib.c DrawDibClose
#[win32_derive::dllexport]
pub fn DrawDibClose(_ctx: &mut Context, hdd: u32) -> bool {
    drawdib_lock().entries.remove(&hdd).is_some()
}

/// Same `< 2 GiB` ceiling as CreateDIBSection (gdi32/extra.rs), preventing 32-bit/wasm32
/// overflows or unbounded host allocations from damaged or malicious guest headers.
const MAX_DIB_IMAGE_BYTES: u64 = 0x7fff_ffff;

fn dib_image_bytes(info: &DibInfo) -> Option<usize> {
    let w = u64::try_from(info.width).ok()?;
    let h = u64::try_from(info.height).ok()?;
    let stride = w.checked_mul(u64::from(info.bit_count))?.checked_add(31)? >> 5;
    let size = stride.checked_mul(4)?.checked_mul(h)?;
    if size == 0 || size > MAX_DIB_IMAGE_BYTES {
        return None;
    }
    usize::try_from(size).ok()
}

fn packed_bmi_slice<'a>(mem: &'a runtime::Memory, lpbi: u32, info: &DibInfo) -> Option<&'a [u8]> {
    let colours = num_colours(info).min(256);
    let bmi_size = usize::try_from(info.bi_size.checked_add(colours.checked_mul(4)?)?).ok()?;
    crate::guest::bytes(mem, lpbi, bmi_size)
}

/// Copies `src` into `dst`, reusing `dst`'s existing allocation when capacity already fits
/// and allocating fallibly via `try_reserve_exact` otherwise so OOM returns `false` cleanly.
fn copy_into_vec_fallible(dst: &mut Vec<u8>, src: &[u8]) -> bool {
    dst.clear();
    if dst.capacity() < src.len() && dst.try_reserve_exact(src.len()).is_err() {
        return false;
    }
    dst.extend_from_slice(src);
    true
}

#[allow(clippy::too_many_arguments)]
fn stretch_saved_frame(
    ctx: &mut Context,
    hdd: u32,
    hdc: u32,
    x_dst: i32,
    y_dst: i32,
    dx_dst: i32,
    dy_dst: i32,
    x_src: i32,
    dib_y_src: i32,
    dx_src: i32,
    dy_src: i32,
    bmi_len: usize,
    bits_len: usize,
) -> bool {
    const MEM_COMMIT_RESERVE: u32 = 0x3000;
    const MEM_RELEASE: u32 = 0x8000;
    const PAGE_READWRITE: u32 = 4;
    if bmi_len == 0 || bits_len == 0 {
        return false;
    }
    let Some(total) = bmi_len.checked_add(bits_len) else {
        return false;
    };
    let Ok(total_u32) = u32::try_from(total.max(4)) else {
        return false;
    };
    if u64::from(total_u32) > MAX_DIB_IMAGE_BYTES {
        return false;
    }
    let Ok(bmi_len_u32) = u32::try_from(bmi_len) else {
        return false;
    };
    let tmp = crate::kernel32::VirtualAlloc(
        ctx,
        crate::Ptr::new(0),
        total_u32,
        MEM_COMMIT_RESERVE,
        PAGE_READWRITE,
    );
    if tmp == 0 {
        return false;
    }
    let Some(bits_addr) = tmp.checked_add(bmi_len_u32) else {
        crate::kernel32::VirtualFree(ctx, crate::Ptr::new(tmp), 0, MEM_RELEASE);
        return false;
    };
    // Stage directly from the entry's owned buffers into the temporary guest buffer without
    // making intermediate host clones.
    let ok = {
        let table = drawdib_lock();
        if let Some(entry) = table.entries.get(&hdd)
            && entry.saved_bmi.len() == bmi_len
            && entry.saved_bits.len() == bits_len
        {
            crate::guest::write_bytes(&mut ctx.memory, tmp, &entry.saved_bmi)
                && crate::guest::write_bytes(&mut ctx.memory, bits_addr, &entry.saved_bits)
        } else {
            false
        }
    };
    let ret = if ok {
        crate::gdi32::StretchDIBits(
            ctx,
            crate::HANDLE::from_raw(hdc),
            x_dst,
            y_dst,
            dx_dst,
            dy_dst,
            x_src,
            dib_y_src,
            dx_src,
            dy_src,
            bits_addr,
            tmp,
            0, // DIB_RGB_COLORS
            SRCCOPY,
        )
    } else {
        0
    };
    crate::kernel32::VirtualFree(ctx, crate::Ptr::new(tmp), 0, MEM_RELEASE);
    ret != 0
}

/// DrawDibEnd: clear the active drawing state of a DrawDib context.
// Wine: dlls/msvfw32/drawdib.c DrawDibEnd
#[win32_derive::dllexport]
pub fn DrawDibEnd(_ctx: &mut Context, hdd: u32) -> bool {
    let mut table = drawdib_lock();
    let Some(entry) = table.entries.get_mut(&hdd) else {
        return false;
    };
    entry.reset();
    true
}

/// DrawDibBegin: prepare a DrawDib context for drawing a DIB format onto `hdc`.
// Wine: dlls/msvfw32/drawdib.c DrawDibBegin
// provenance: wine-port dlls/msvfw32/drawdib.c DrawDibBegin (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn DrawDibBegin(
    ctx: &mut Context,
    hdd: u32,
    hdc: u32,
    dxDst: i32,
    dyDst: i32,
    lpbi: u32,
    dxSrc: i32,
    dySrc: i32,
    wFlags: u32,
) -> bool {
    if wFlags & !DDF_BUFFER != 0 {
        crate::faked::faked!(
            "msvfw32",
            "DrawDibBegin: flags other than DDF_BUFFER are ignored"
        );
    }
    // Wine: dlls/msvfw32/drawdib.c DrawDibBegin validates hdd and ends any active session
    // before checking lpbi, so a failing DrawDibBegin never leaves the earlier session active.
    {
        let mut table = drawdib_lock();
        let Some(entry) = table.entries.get_mut(&hdd) else {
            return false;
        };
        if entry.begun {
            entry.reset();
        }
    }
    let Some(info) = read_dib_info(&ctx.memory, lpbi) else {
        return false;
    };
    if !validate_dib_info(&info) {
        return false;
    }
    let Some(bmi_slice) = packed_bmi_slice(&ctx.memory, lpbi, &info) else {
        return false;
    };
    // Refuse oversized/damaged headers (>= 2 GiB) before committing to the session.
    // Don't pre-allocate and zero-fill saved_bits here; DrawDibDraw allocates/reuses it
    // fallibly when an actual frame is copied.
    if dib_image_bytes(&info).is_none() {
        return false;
    }
    let mut table = drawdib_lock();
    let Some(entry) = table.entries.get_mut(&hdd) else {
        return false;
    };
    if !copy_into_vec_fallible(&mut entry.saved_bmi, bmi_slice) {
        return false;
    }
    entry.begun = true;
    entry.hdc = hdc;
    entry.dx_dst = dxDst;
    entry.dy_dst = dyDst;
    entry.dx_src = dxSrc;
    entry.dy_src = dySrc;
    entry.bi_header = info.raw;
    entry.saved_bits = Vec::new();
    entry.saved_width = info.width;
    entry.saved_height = info.height;
    true
}

/// DrawDibDraw: draw an uncompressed DIB onto `hdc` via StretchDIBits, keeping an owned copy
/// of the last frame's header, colour table, and bits for `DDF_UPDATE` (as Wine's DIBSection).
// Wine: dlls/msvfw32/drawdib.c DrawDibDraw
// provenance: wine-port dlls/msvfw32/drawdib.c DrawDibDraw (LGPL-2.1-or-later)
#[win32_derive::dllexport]
#[allow(clippy::too_many_arguments)]
pub fn DrawDibDraw(
    ctx: &mut Context,
    hdd: u32,
    hdc: u32,
    xDst: i32,
    yDst: i32,
    dxDst: i32,
    dyDst: i32,
    lpbi: u32,
    lpBits: u32,
    xSrc: i32,
    ySrc: i32,
    dxSrc: i32,
    dySrc: i32,
    wFlags: u32,
) -> bool {
    let known = DDF_SAME_HDC
        | DDF_SAME_DRAW
        | DDF_NOTKEYFRAME
        | DDF_UPDATE
        | DDF_DONTDRAW
        | DDF_BACKGROUNDPAL
        | DDF_BUFFER;
    if wFlags & !known != 0 {
        crate::faked::faked!(
            "msvfw32",
            "DrawDibDraw: unsupported DDF_* flags are ignored"
        );
    }
    if wFlags & DDF_BACKGROUNDPAL != 0 {
        crate::faked::faked!(
            "msvfw32",
            "DrawDibDraw: DDF_BACKGROUNDPAL palette realization is ignored"
        );
    }
    let is_update = wFlags & DDF_UPDATE != 0;
    if is_update {
        let update_state = {
            let table = drawdib_lock();
            let Some(entry) = table.entries.get(&hdd) else {
                return false;
            };
            if !entry.begun {
                None
            } else {
                let eff_hdc = if wFlags & DDF_SAME_HDC != 0 || hdc == 0 {
                    entry.hdc
                } else {
                    hdc
                };
                Some((
                    eff_hdc,
                    entry.dx_src,
                    entry.dy_src,
                    entry.dx_dst,
                    entry.dy_dst,
                    entry.saved_width,
                    entry.saved_height,
                    entry.saved_bmi.len(),
                    entry.saved_bits.len(),
                ))
            }
        };
        if let Some((
            eff_hdc,
            eff_dx_src,
            eff_dy_src,
            eff_dx_dst,
            eff_dy_dst,
            width,
            height,
            bmi_len,
            bits_len,
        )) = update_state
        {
            if wFlags & DDF_DONTDRAW != 0 {
                return true;
            }
            let dx_src = if eff_dx_src == -1 { width } else { eff_dx_src };
            let dy_src = if eff_dy_src == -1 { height } else { eff_dy_src };
            let dx_dst = if eff_dx_dst == -1 { dx_src } else { eff_dx_dst };
            let dy_dst = if eff_dy_dst == -1 { dy_src } else { eff_dy_dst };
            let dib_y_src = height.saturating_sub(ySrc.saturating_add(dy_src));
            return stretch_saved_frame(
                ctx, hdd, eff_hdc, xDst, yDst, dx_dst, dy_dst, xSrc, dib_y_src, dx_src, dy_src,
                bmi_len, bits_len,
            );
        }
        // DDF_UPDATE on a context that hasn't begun (or whose earlier DrawDibBegin failed):
        // without a header we cannot begin.
        if lpbi == 0 {
            return false;
        }
    }

    let (saved_hdc, saved_header, need_begin) = {
        let table = drawdib_lock();
        let Some(entry) = table.entries.get(&hdd) else {
            return false;
        };
        let eff_hdc = if (wFlags & DDF_SAME_HDC != 0) && entry.begun {
            entry.hdc
        } else {
            hdc
        };
        let mut reopen = !entry.begun;
        if !reopen && (wFlags & DDF_SAME_HDC == 0) && entry.hdc != eff_hdc {
            reopen = true;
        }
        if !reopen
            && (wFlags & DDF_SAME_DRAW == 0)
            && (entry.dx_src != dxSrc
                || entry.dy_src != dySrc
                || entry.dx_dst != dxDst
                || entry.dy_dst != dyDst)
        {
            reopen = true;
        }
        (eff_hdc, entry.bi_header, reopen)
    };
    let Some(info) = read_dib_info(&ctx.memory, lpbi) else {
        return false;
    };
    if !validate_dib_info(&info) {
        return false;
    }
    let need_begin = need_begin || ((wFlags & DDF_SAME_DRAW == 0) && saved_header != info.raw);
    if need_begin && !DrawDibBegin(ctx, hdd, saved_hdc, dxDst, dyDst, lpbi, dxSrc, dySrc, 0) {
        return false;
    }
    let bits_addr = if lpBits != 0 {
        lpBits
    } else {
        let Some(off) = info
            .bi_size
            .checked_add(num_colours(&info).saturating_mul(4))
        else {
            return false;
        };
        let Some(addr) = lpbi.checked_add(off) else {
            return false;
        };
        addr
    };
    // Keep our own copy of the frame header, colour table, and bits so a subsequent DDF_UPDATE
    // stays valid even if the caller reuses or frees its buffers (matching Wine's DIBSection).
    // Reuse the existing Vec capacity when frame dimensions match and allocate fallibly.
    let Some(image_bytes) = dib_image_bytes(&info) else {
        return false;
    };
    if let (Some(bmi_slice), Some(src_slice)) = (
        packed_bmi_slice(&ctx.memory, lpbi, &info),
        crate::guest::bytes(&ctx.memory, bits_addr, image_bytes),
    ) && let Some(entry) = drawdib_lock().entries.get_mut(&hdd)
    {
        if !copy_into_vec_fallible(&mut entry.saved_bmi, bmi_slice)
            || !copy_into_vec_fallible(&mut entry.saved_bits, src_slice)
        {
            return false;
        }
        entry.bi_header = info.raw;
        entry.saved_width = info.width;
        entry.saved_height = info.height;
    }
    if wFlags & DDF_DONTDRAW != 0 {
        return true;
    }
    let dx_src = if dxSrc == -1 { info.width } else { dxSrc };
    let dy_src = if dySrc == -1 { info.height } else { dySrc };
    let dx_dst = if dxDst == -1 { dx_src } else { dxDst };
    let dy_dst = if dyDst == -1 { dy_src } else { dyDst };
    // DrawDibDraw's ySrc is top-down (as StretchBlt on a DIBSection in Wine's drawdib.c),
    // whereas StretchDIBits measures ySrc from the bottom for bottom-up DIBs (biHeight > 0).
    let dib_y_src = info.height.saturating_sub(ySrc.saturating_add(dy_src));
    let ret = crate::gdi32::StretchDIBits(
        ctx,
        crate::HANDLE::from_raw(saved_hdc),
        xDst,
        yDst,
        dx_dst,
        dy_dst,
        xSrc,
        dib_y_src,
        dx_src,
        dy_src,
        bits_addr,
        lpbi,
        0, // DIB_RGB_COLORS
        SRCCOPY,
    );
    ret != 0
}

/// ICOpen: no compressor of any type is installed: NULL.
// Wine: dlls/msvfw32/msvideo_main.c ICOpen (fccHandler 0: the first ICInfo entry that opens;
// else a registered driver, then OpenDriver("<type>.<handler>", "drivers32"): none, 0)
#[win32_derive::dllexport]
pub fn ICOpen(_ctx: &mut Context, fccType: u32, fccHandler: u32, wMode: u32) -> u32 {
    crate::faked::faked!(
        "msvfw32",
        "ICOpen: no Video for Windows codec installed (NULL, Wine's answer without one)"
    );
    let fourcc = |v: u32| String::from_utf8_lossy(&v.to_le_bytes()).into_owned();
    log::warn!(
        "ICOpen({:?}, {:?}, {wMode:#x}): no codec installed",
        fourcc(fccType),
        fourcc(fccHandler)
    );
    0
}

/// ICClose: ICERR_BADHANDLE (no compressor is ever open).
// Wine: dlls/msvfw32/msvideo_main.c ICClose (MSVIDEO_GetHicPtr fails: ICERR_BADHANDLE)
#[win32_derive::dllexport]
pub fn ICClose(_ctx: &mut Context, hic: u32) -> u32 {
    let _ = hic;
    ICERR_BADHANDLE
}

/// ICSendMessage: ICERR_BADHANDLE (no compressor is ever open).
// Wine: dlls/msvfw32/msvideo_main.c ICSendMessage (MSVIDEO_GetHicPtr fails: ICERR_BADHANDLE)
#[win32_derive::dllexport]
pub fn ICSendMessage(_ctx: &mut Context, hic: u32, msg: u32, dw1: u32, dw2: u32) -> u32 {
    let _ = (hic, msg, dw1, dw2);
    ICERR_BADHANDLE
}

/// MCIWndCreateA: no MCI video window (winapi has neither the MCIWndClass window nor an MCI
/// AVI device): NULL, reported. Wine creates the window and opens `szFile` in it.
/// VFWAPIV is cdecl: the caller pops the four arguments (msvfw32.spec).
// Wine: dlls/msvfw32/mciwnd.c MCIWndCreateA -> MCIWndCreateW (MCIWndRegisterClass, then
// CreateWindowExW(mciWndClassW, ...) with the file as the create parameter);
// dlls/msvfw32/msvfw32.spec (cdecl MCIWndCreate, MCIWndCreateA, MCIWndCreateW)
#[win32_derive::dllexport(cdecl)]
pub fn MCIWndCreateA(
    ctx: &mut Context,
    hwndParent: u32,
    hInstance: u32,
    dwStyle: u32,
    szFile: u32,
) -> u32 {
    let _ = (hwndParent, hInstance, dwStyle);
    crate::faked::faked!(
        "msvfw32",
        "MCIWndCreate: no MCI video window or AVI player, NULL returned; Wine creates the window"
    );
    let file = if szFile == 0 {
        String::new()
    } else {
        crate::guest::cstr(&ctx.memory, szFile)
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default()
    };
    log::warn!("MCIWndCreateA({file:?}): no MCI video window, NULL");
    0
}

/// MCIWndCreate: cdecl alias for MCIWndCreateA (msvfw32.spec).
// Wine: dlls/msvfw32/msvfw32.spec MCIWndCreate -> MCIWndCreateA (cdecl)
#[win32_derive::dllexport(cdecl)]
pub fn MCIWndCreate(
    ctx: &mut Context,
    hwndParent: u32,
    hInstance: u32,
    dwStyle: u32,
    szFile: u32,
) -> u32 {
    MCIWndCreateA(ctx, hwndParent, hInstance, dwStyle, szFile)
}

fn read_wstr_safe(mem: &runtime::Memory, addr: u32) -> String {
    let mut units = Vec::new();
    for i in 0u32..4096 {
        let Some(p) = addr.checked_add(i.saturating_mul(2)) else {
            break;
        };
        let Some(b) = crate::guest::bytes(mem, p, 2) else {
            break;
        };
        let u = <[u8; 2]>::try_from(b).map_or(0, u16::from_le_bytes);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    String::from_utf16_lossy(&units)
}

/// MCIWndCreateW: wide-character cdecl counterpart of MCIWndCreateA.
// Wine: dlls/msvfw32/mciwnd.c MCIWndCreateW (VFWAPIV / cdecl)
#[win32_derive::dllexport(cdecl)]
pub fn MCIWndCreateW(
    ctx: &mut Context,
    hwndParent: u32,
    hInstance: u32,
    dwStyle: u32,
    szFile: u32,
) -> u32 {
    let _ = (hwndParent, hInstance, dwStyle);
    crate::faked::faked!(
        "msvfw32",
        "MCIWndCreate: no MCI video window or AVI player, NULL returned; Wine creates the window"
    );
    let file = if szFile == 0 {
        String::new()
    } else {
        read_wstr_safe(&ctx.memory, szFile)
    };
    log::warn!("MCIWndCreateW({file:?}): no MCI video window, NULL");
    0
}

#[cfg(test)]
#[path = "msvfw32_tests_drawdib.rs"]
mod tests_drawdib;

#[cfg(test)]
#[path = "msvfw32_tests_mciwnd.rs"]
mod tests_mciwnd;

#[cfg(test)]
mod tests {
    use super::*;

    /// No codec opens (Wine's tests/msvfw.c test_OpenCase opens 'vidc'/'cvid', which a machine
    /// without them fails); closing or messaging a handle that isn't open is ICERR_BADHANDLE.
    #[test]
    fn no_codecs() {
        let mut ctx = crate::test_util::context();
        let vidc = u32::from_le_bytes(*b"vidc");
        let cvid = u32::from_le_bytes(*b"cvid");
        assert_eq!(ICOpen(&mut ctx, vidc, cvid, 2), 0);
        assert_eq!(ICOpen(&mut ctx, vidc, 0, 2), 0);
        assert_eq!(ICClose(&mut ctx, 0), ICERR_BADHANDLE);
        assert_eq!(ICClose(&mut ctx, 0x1234), ICERR_BADHANDLE);
        assert_eq!(
            ICSendMessage(&mut ctx, 0x1234, 0x4000, 0, 0),
            ICERR_BADHANDLE
        );
    }

    /// MCIWndCreateA: NULL, with or without a file.
    #[test]
    fn mci_window() {
        let mut ctx = crate::test_util::context();
        crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"intro.avi\0");
        assert_eq!(MCIWndCreateA(&mut ctx, 0, 0, 0, 0x2000), 0);
        assert_eq!(MCIWndCreateA(&mut ctx, 0, 0, 0, 0), 0);
    }
}
