//! ID3DXFont (D3DXCreateFontA/W, D3DXCreateFontIndirectA/W), after Wine's
//! dlls/d3dx9_36/font.c. The object, its description and device are Wine's; what Wine does
//! through GDI is missing here, because winapi's gdi32 has no font rasterizer: no
//! GetTextMetricsW, GetGlyphOutlineW or GetCharacterPlacementW, and DrawText needs an
//! ID3DXSprite too. So:
//! - the text metrics are synthesized from the description;
//! - GetDC has no DC to give;
//! - the glyph functions answer as Wine's do when GDI returns no glyph bitmaps;
//! - DrawText draws nothing.
//!
//! Each of these is a faked! site.

use super::*;
use crate::faked::faked;

/// include/d3dx9core.h IID_ID3DXFont.
pub const IID_ID3DXFONT: [u8; 16] = guid(
    0xd79dbb70,
    0x5f21,
    0x4d36,
    [0xbb, 0xc2, 0xff, 0x52, 0x5c, 0x21, 0x3c, 0xdc],
);

/// D3DXFONT_DESCW: Height, Width, Weight, MipLevels, Italic, then CharSet, OutputPrecision,
/// Quality, PitchAndFamily (bytes), then FaceName.
#[derive(Clone, Default)]
struct Desc {
    words: [u32; 5],
    bytes: [u8; 4],
    face: Vec<u16>,
}

#[derive(Clone)]
struct Font {
    refs: u32,
    device: u32,
    desc: Desc,
}

#[derive(Default)]
struct Fonts(HashMap<u32, Font>);
static FONTS: Mutex<Option<Fonts>> = Mutex::new(None);

fn fonts() -> LockedState<Fonts> {
    LockedState::from_or_init(&FONTS, Default::default)
}

fn font(this: u32) -> Option<Font> {
    fonts().0.get(&this).cloned()
}

/// Up to 32 characters of a NUL-terminated string at `p` (bytes or UTF-16 units), its terminator
/// excluded; an empty name for NULL.
fn face_name(ctx: &Context, p: u32, wide: bool) -> Vec<u16> {
    let mut v = Vec::new();
    if p == 0 {
        return v;
    }
    for i in 0..31u32 {
        let c = if wide {
            ctx.memory.read::<u16>(p.wrapping_add(i << 1))
        } else {
            // CP_ACP as Latin-1 (MultiByteToWideChar of an ASCII face name).
            ctx.memory.read::<u8>(p.wrapping_add(i)) as u16
        };
        if c == 0 {
            break;
        }
        v.push(c);
    }
    v
}

/// A D3DXFONT_DESCA/W at `p`.
fn read_desc(ctx: &Context, p: u32, wide: bool) -> Desc {
    Desc {
        words: ctx.memory.read(p),
        bytes: ctx.memory.read(p.wrapping_add(20)),
        face: face_name(ctx, p.wrapping_add(24), wide),
    }
}

fn write_desc(ctx: &mut Context, p: u32, d: &Desc, wide: bool) {
    ctx.memory.write::<[u32; 5]>(p, d.words);
    ctx.memory.write::<[u8; 4]>(p.wrapping_add(20), d.bytes);
    let face = p.wrapping_add(24);
    for i in 0..32u32 {
        let c = d.face.get(i as usize).copied().unwrap_or(0);
        if wide {
            ctx.memory.write::<u16>(face.wrapping_add(i << 1), c);
        } else {
            // WideCharToMultiByte to CP_ACP: Latin-1, '?' for what it can't hold.
            let b = if c < 0x100 { c as u8 } else { b'?' };
            ctx.memory.write::<u8>(face.wrapping_add(i), b);
        }
    }
}

/// D3DXCreateFontIndirectW's work.
// Wine: dlls/d3dx9_36/font.c D3DXCreateFontIndirectW (its CheckDeviceFormat of A8R8G8B8 always
// succeeds on winapi's device; its DC and HFONT aren't made, see the module comment)
fn create(ctx: &mut Context, device: u32, desc: Desc, out: u32) -> u32 {
    let obj = ID3DXFont::new(ctx);
    d3d9::addref(device);
    fonts().0.insert(
        obj,
        Font {
            refs: 1,
            device,
            desc,
        },
    );
    ctx.memory.write::<u32>(out, obj);
    S_OK
}

/// HRESULT (IDirect3DDevice9 *device; INT height; UINT width; UINT weight; UINT miplevels;
/// BOOL italic; DWORD charset; DWORD precision; DWORD quality; DWORD pitchandfamily;
/// const char *facename; ID3DXFont **font)
// Wine: dlls/d3dx9_36/font.c D3DXCreateFontA
#[win32_derive::dllexport]
pub fn D3DXCreateFontA(
    ctx: &mut Context,
    device: u32,
    height: u32,
    width: u32,
    weight: u32,
    miplevels: u32,
    italic: u32,
    charset: u32,
    precision: u32,
    quality: u32,
    pitchandfamily: u32,
    facename: u32,
    font: u32,
) -> u32 {
    note("D3DXCreateFontA");
    create_font(
        ctx,
        device,
        [height, width, weight, miplevels, italic],
        [charset, precision, quality, pitchandfamily],
        facename,
        false,
        font,
    )
}

/// HRESULT (IDirect3DDevice9 *device; INT height; UINT width; UINT weight; UINT miplevels;
/// BOOL italic; DWORD charset; DWORD precision; DWORD quality; DWORD pitchandfamily;
/// const WCHAR *facename; ID3DXFont **font)
// Wine: dlls/d3dx9_36/font.c D3DXCreateFontW
#[win32_derive::dllexport]
pub fn D3DXCreateFontW(
    ctx: &mut Context,
    device: u32,
    height: u32,
    width: u32,
    weight: u32,
    miplevels: u32,
    italic: u32,
    charset: u32,
    precision: u32,
    quality: u32,
    pitchandfamily: u32,
    facename: u32,
    font: u32,
) -> u32 {
    note("D3DXCreateFontW");
    create_font(
        ctx,
        device,
        [height, width, weight, miplevels, italic],
        [charset, precision, quality, pitchandfamily],
        facename,
        true,
        font,
    )
}

fn create_font(
    ctx: &mut Context,
    device: u32,
    words: [u32; 5],
    bytes: [u32; 4],
    facename: u32,
    wide: bool,
    out: u32,
) -> u32 {
    if device == 0 || out == 0 {
        return D3DERR_INVALIDCALL;
    }
    let desc = Desc {
        words,
        // Wine's D3DXFONT_DESC stores BYTEs.
        bytes: bytes.map(|b| b as u8),
        face: face_name(ctx, facename, wide),
    };
    create(ctx, device, desc, out)
}

/// HRESULT (IDirect3DDevice9 *device; const D3DXFONT_DESCA *desc; ID3DXFont **font)
// Wine: dlls/d3dx9_36/font.c D3DXCreateFontIndirectA
#[win32_derive::dllexport]
pub fn D3DXCreateFontIndirectA(ctx: &mut Context, device: u32, desc: u32, font: u32) -> u32 {
    note("D3DXCreateFontIndirectA");
    if device == 0 || desc == 0 || font == 0 {
        return D3DERR_INVALIDCALL;
    }
    let d = read_desc(ctx, desc, false);
    create(ctx, device, d, font)
}

/// HRESULT (IDirect3DDevice9 *device; const D3DXFONT_DESCW *desc; ID3DXFont **font)
// Wine: dlls/d3dx9_36/font.c D3DXCreateFontIndirectW
#[win32_derive::dllexport]
pub fn D3DXCreateFontIndirectW(ctx: &mut Context, device: u32, desc: u32, font: u32) -> u32 {
    note("D3DXCreateFontIndirectW");
    if device == 0 || desc == 0 || font == 0 {
        return D3DERR_INVALIDCALL;
    }
    let d = read_desc(ctx, desc, true);
    create(ctx, device, d, font)
}

/// TEXTMETRIC synthesized from the description: a cell of |Height| (16 for 0), ascent 4/5 of it,
/// half-height average width.
fn metrics(ctx: &mut Context, d: &Desc, out: u32, wide: bool) {
    let [height, _, weight, _, italic] = d.words;
    let h = (height as i32).unsigned_abs();
    let h = if h == 0 { 16 } else { h };
    let ascent = h.wrapping_mul(4).checked_div(5).unwrap_or(0);
    let weight = if weight == 0 { 400 } else { weight };
    let longs: [u32; 11] = [
        h,
        ascent,
        h.wrapping_sub(ascent),
        0,
        0,
        h >> 1,
        h,
        weight,
        0,
        96,
        96,
    ];
    ctx.memory.write::<[u32; 11]>(out, longs);
    let chars = out.wrapping_add(44);
    let flags_at = if wide {
        // tmFirstChar, tmLastChar, tmDefaultChar, tmBreakChar as WCHARs.
        ctx.memory
            .write::<[u16; 4]>(chars, [0x20, 0xfffc, 0x1f, 0x20]);
        chars.wrapping_add(8)
    } else {
        ctx.memory.write::<[u8; 4]>(chars, [0x20, 0xff, 0x1f, 0x20]);
        chars.wrapping_add(4)
    };
    let [charset, _, _, pitch] = d.bytes;
    ctx.memory
        .write::<[u8; 5]>(flags_at, [(italic != 0) as u8, 0, 0, pitch, charset]);
}

pub mod ID3DXFont {
    use super::*;

    com_methods!(
        "ID3DXFont",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "GetDescA",
            "GetDescW",
            "GetTextMetricsA",
            "GetTextMetricsW",
            "GetDC",
            "GetGlyphData",
            "PreloadCharacters",
            "PreloadGlyphs",
            "PreloadTextA",
            "PreloadTextW",
            "DrawTextA",
            "DrawTextW",
            "OnLostDevice",
            "OnResetDevice",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void **out)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_QueryInterface: IID_ID3DXFont and IUnknown.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
        note("ID3DXFont::QueryInterface");
        query(ctx, this, riid, out, &[IID_ID3DXFONT], AddRef, true)
    }

    /// ULONG ()
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXFont::AddRef");
        fonts().0.get_mut(&this).map_or(0, |f| {
            f.refs = f.refs.wrapping_add(1);
            f.refs
        })
    }

    /// ULONG ()
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_Release: the device released with the last
    // reference.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXFont::Release");
        let mut st = fonts();
        let Some(f) = st.0.get_mut(&this) else {
            return 0;
        };
        f.refs = f.refs.saturating_sub(1);
        let refs = f.refs;
        if refs == 0
            && let Some(f) = st.0.remove(&this)
        {
            drop(st);
            d3d9::release(ctx, f.device);
        }
        refs
    }

    /// HRESULT (IDirect3DDevice9 **device)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_GetDevice
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, device: u32) -> u32 {
        note("ID3DXFont::GetDevice");
        let Some(f) = font(this) else {
            return D3DERR_INVALIDCALL;
        };
        if device == 0 {
            return D3DERR_INVALIDCALL;
        }
        ctx.memory.write::<u32>(device, f.device);
        d3d9::addref(f.device);
        S_OK
    }

    /// HRESULT (D3DXFONT_DESCA *desc)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_GetDescA
    #[win32_derive::dllexport]
    pub fn GetDescA(ctx: &mut Context, this: u32, desc: u32) -> u32 {
        note("ID3DXFont::GetDescA");
        let Some(f) = font(this) else {
            return D3DERR_INVALIDCALL;
        };
        if desc == 0 {
            return D3DERR_INVALIDCALL;
        }
        write_desc(ctx, desc, &f.desc, false);
        S_OK
    }

    /// HRESULT (D3DXFONT_DESCW *desc)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_GetDescW
    #[win32_derive::dllexport]
    pub fn GetDescW(ctx: &mut Context, this: u32, desc: u32) -> u32 {
        note("ID3DXFont::GetDescW");
        let Some(f) = font(this) else {
            return D3DERR_INVALIDCALL;
        };
        if desc == 0 {
            return D3DERR_INVALIDCALL;
        }
        write_desc(ctx, desc, &f.desc, true);
        S_OK
    }

    /// BOOL (TEXTMETRICA *metrics)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_GetTextMetricsA is GDI's GetTextMetricsA of the
    // font's DC; winapi's gdi32 has no font metrics, so they are synthesized.
    #[win32_derive::dllexport]
    pub fn GetTextMetricsA(ctx: &mut Context, this: u32, metrics: u32) -> u32 {
        note("ID3DXFont::GetTextMetricsA");
        text_metrics(ctx, this, metrics, false)
    }

    /// BOOL (TEXTMETRICW *metrics)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_GetTextMetricsW (as GetTextMetricsA)
    #[win32_derive::dllexport]
    pub fn GetTextMetricsW(ctx: &mut Context, this: u32, metrics: u32) -> u32 {
        note("ID3DXFont::GetTextMetricsW");
        text_metrics(ctx, this, metrics, true)
    }

    fn text_metrics(ctx: &mut Context, this: u32, out: u32, wide: bool) -> u32 {
        let Some(f) = font(this) else {
            return 0;
        };
        if out == 0 {
            return 0;
        }
        faked!(
            "d3dx9",
            "ID3DXFont::GetTextMetrics: synthesized from the description (no GDI font metrics in winapi)"
        );
        super::metrics(ctx, &f.desc, out, wide);
        1
    }

    /// HDC ()
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_GetDC returns the font's memory DC; there is none
    // here.
    #[win32_derive::dllexport]
    pub fn GetDC(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXFont::GetDC");
        faked!(
            "d3dx9",
            "ID3DXFont::GetDC: NULL (no GDI DC with the font selected in winapi)"
        );
        0
    }

    /// HRESULT (UINT glyph; IDirect3DTexture9 **texture; RECT *black_box; POINT *cell_inc)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_GetGlyphData: after PreloadGlyphs, a glyph GDI
    // gave no bitmap for is D3D_OK with no texture.
    #[win32_derive::dllexport]
    pub fn GetGlyphData(
        ctx: &mut Context,
        this: u32,
        _glyph: u32,
        texture: u32,
        black_box: u32,
        cell_inc: u32,
    ) -> u32 {
        note("ID3DXFont::GetGlyphData");
        if font(this).is_none() {
            return D3DERR_INVALIDCALL;
        }
        faked!(
            "d3dx9",
            "ID3DXFont::GetGlyphData: no glyph bitmaps (GetGlyphOutlineW missing in winapi): no texture, empty box"
        );
        if texture != 0 {
            ctx.memory.write::<u32>(texture, 0);
        }
        if black_box != 0 {
            ctx.memory.write::<[u32; 4]>(black_box, [0; 4]);
        }
        if cell_inc != 0 {
            ctx.memory.write::<[u32; 2]>(cell_inc, [0; 2]);
        }
        S_OK
    }

    /// HRESULT (UINT first; UINT last)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_PreloadCharacters: D3D_OK, glyphs GDI can't
    // render skipped.
    #[win32_derive::dllexport]
    pub fn PreloadCharacters(_ctx: &mut Context, _this: u32, _first: u32, _last: u32) -> u32 {
        note("ID3DXFont::PreloadCharacters");
        preload()
    }

    /// HRESULT (UINT first; UINT last)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_PreloadGlyphs (as PreloadCharacters)
    #[win32_derive::dllexport]
    pub fn PreloadGlyphs(_ctx: &mut Context, _this: u32, _first: u32, _last: u32) -> u32 {
        note("ID3DXFont::PreloadGlyphs");
        preload()
    }

    /// HRESULT (const char *string; INT count)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_PreloadTextA: NULL string and count 0 is D3D_OK,
    // another NULL string D3DERR_INVALIDCALL, else PreloadGlyphs of the text's glyphs.
    #[win32_derive::dllexport]
    pub fn PreloadTextA(_ctx: &mut Context, _this: u32, string: u32, count: u32) -> u32 {
        note("ID3DXFont::PreloadTextA");
        preload_text(string, count)
    }

    /// HRESULT (const WCHAR *string; INT count)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_PreloadTextW (as PreloadTextA)
    #[win32_derive::dllexport]
    pub fn PreloadTextW(_ctx: &mut Context, _this: u32, string: u32, count: u32) -> u32 {
        note("ID3DXFont::PreloadTextW");
        preload_text(string, count)
    }

    fn preload_text(string: u32, count: u32) -> u32 {
        match (string, count) {
            (0, 0) => S_OK,
            (0, _) => D3DERR_INVALIDCALL,
            _ => preload(),
        }
    }

    fn preload() -> u32 {
        faked!(
            "d3dx9",
            "ID3DXFont::Preload*: no glyph bitmaps (GetGlyphOutlineW missing in winapi): D3D_OK, nothing loaded"
        );
        S_OK
    }

    /// INT (ID3DXSprite *sprite; const char *string; INT count; RECT *rect; DWORD format;
    /// D3DCOLOR color)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_DrawTextA: NULL string or count 0 is 0; the text
    // is laid out with GetCharacterPlacementW and drawn as sprites of the glyph textures. None
    // of that exists in winapi: nothing drawn, 0 (Wine's failure answer).
    #[win32_derive::dllexport]
    pub fn DrawTextA(
        _ctx: &mut Context,
        _this: u32,
        _sprite: u32,
        string: u32,
        count: u32,
        _rect: u32,
        _format: u32,
        _color: u32,
    ) -> u32 {
        note("ID3DXFont::DrawTextA");
        draw(string, count)
    }

    /// INT (ID3DXSprite *sprite; const WCHAR *string; INT count; RECT *rect; DWORD format;
    /// D3DCOLOR color)
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_DrawTextW (as DrawTextA)
    #[win32_derive::dllexport]
    pub fn DrawTextW(
        _ctx: &mut Context,
        _this: u32,
        _sprite: u32,
        string: u32,
        count: u32,
        _rect: u32,
        _format: u32,
        _color: u32,
    ) -> u32 {
        note("ID3DXFont::DrawTextW");
        draw(string, count)
    }

    fn draw(string: u32, count: u32) -> u32 {
        if string == 0 || count == 0 {
            return 0;
        }
        faked!(
            "d3dx9",
            "ID3DXFont::DrawText: nothing drawn, 0 (no GDI glyphs, GetCharacterPlacementW or ID3DXSprite in winapi)"
        );
        0
    }

    /// HRESULT ()
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_OnLostDevice is a stub: D3D_OK.
    #[win32_derive::dllexport]
    pub fn OnLostDevice(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXFont::OnLostDevice");
        faked!(
            "d3dx9",
            "ID3DXFont::OnLostDevice: Wine's stub (font.c): D3D_OK"
        );
        S_OK
    }

    /// HRESULT ()
    // Wine: dlls/d3dx9_36/font.c ID3DXFontImpl_OnResetDevice is a stub: D3D_OK.
    #[win32_derive::dllexport]
    pub fn OnResetDevice(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXFont::OnResetDevice");
        faked!(
            "d3dx9",
            "ID3DXFont::OnResetDevice: Wine's stub (font.c): D3D_OK"
        );
        S_OK
    }
}

#[cfg(test)]
mod tests {
    //! Wine's tests/core.c test_ID3DXFont: creation arguments, GetDevice, GetDesc; and the
    //! answers where GDI is missing.
    use super::super::image_tests::big_context;
    use super::*;
    use crate::test_util::in_own_process;

    const DEV: u32 = 0x77;
    const OUT: u32 = 0x3000;
    const DESC: u32 = 0x3100;
    const NAME: u32 = 0x3200;
    const FW_BOLD: u32 = 700;

    fn name(ctx: &mut Context, s: &[u8]) -> u32 {
        let mut v = s.to_vec();
        v.push(0);
        assert!(crate::guest::write_bytes(&mut ctx.memory, NAME, &v));
        NAME
    }

    #[test]
    fn font() {
        in_own_process(concat!(module_path!(), "::font"), || {
            let mut ctx = big_context();
            unsafe {
                ID3DXFont::VTABLE = crate::test_util::RET;
            }
            let c = &mut ctx;
            let tahoma = name(c, b"Tahoma");
            let create = |c: &mut Context, dev, h, face, out| {
                D3DXCreateFontA(c, dev, h, 0, 0, 0, 0, 1, 0, 0, 0, face, out)
            };
            for (h, face) in [(12, tahoma), (0, tahoma), (12, 0)] {
                assert_eq!(create(c, DEV, h, face, OUT), S_OK);
                let f = c.memory.read::<u32>(OUT);
                assert_eq!(ID3DXFont::Release(c, f), 0);
            }
            let empty = name(c, b"");
            assert_eq!(create(c, DEV, 12, empty, OUT), S_OK);
            let f = c.memory.read::<u32>(OUT);
            ID3DXFont::Release(c, f);
            let tahoma = name(c, b"Tahoma");
            assert_eq!(create(c, 0, 12, tahoma, OUT), D3DERR_INVALIDCALL);
            assert_eq!(create(c, DEV, 12, tahoma, 0), D3DERR_INVALIDCALL);
            assert_eq!(create(c, 0, 12, tahoma, 0), D3DERR_INVALIDCALL);

            // D3DXCreateFontIndirectA's arguments.
            c.memory.write::<[u32; 5]>(DESC, [12, 0, 0, 0, 0]);
            assert_eq!(D3DXCreateFontIndirectA(c, DEV, DESC, OUT), S_OK);
            let f = c.memory.read::<u32>(OUT);
            ID3DXFont::Release(c, f);
            assert_eq!(D3DXCreateFontIndirectA(c, 0, DESC, OUT), D3DERR_INVALIDCALL);
            assert_eq!(D3DXCreateFontIndirectA(c, DEV, 0, OUT), D3DERR_INVALIDCALL);
            assert_eq!(D3DXCreateFontIndirectA(c, DEV, DESC, 0), D3DERR_INVALIDCALL);

            // GetDevice, GetDesc.
            let tahoma = name(c, b"Tahoma");
            assert_eq!(
                D3DXCreateFontA(c, DEV, 12, 8, FW_BOLD, 2, 1, 0, 1, 2, 3, tahoma, OUT),
                S_OK
            );
            let f = c.memory.read::<u32>(OUT);
            assert_eq!(ID3DXFont::GetDevice(c, f, 0), D3DERR_INVALIDCALL);
            assert_eq!(ID3DXFont::GetDevice(c, f, OUT), S_OK);
            assert_eq!(c.memory.read::<u32>(OUT), DEV);
            assert_eq!(ID3DXFont::GetDescA(c, f, 0), D3DERR_INVALIDCALL);
            assert_eq!(ID3DXFont::GetDescA(c, f, DESC), S_OK);
            assert_eq!(c.memory.read::<[u32; 5]>(DESC), [12, 8, FW_BOLD, 2, 1]);
            assert_eq!(c.memory.read::<[u8; 4]>(DESC + 20), [0, 1, 2, 3]);
            assert_eq!(c.memory.read_str(DESC + 24), "Tahoma");
            assert_eq!(ID3DXFont::GetDescW(c, f, DESC), S_OK);
            assert_eq!(
                c.memory.read::<[u16; 7]>(DESC + 24),
                [84, 97, 104, 111, 109, 97, 0]
            );

            // Where GDI is missing.
            assert_eq!(ID3DXFont::GetTextMetricsA(c, f, DESC), 1);
            assert_eq!(c.memory.read::<[u32; 2]>(DESC), [12, 9]);
            assert_eq!(ID3DXFont::DrawTextA(c, f, 0, 0, 1, 0, 0, 0), 0);
            assert_eq!(ID3DXFont::DrawTextA(c, f, 0, NAME, 0, 0, 0, 0), 0);
            assert_eq!(ID3DXFont::PreloadTextA(c, f, 0, 0), S_OK);
            assert_eq!(ID3DXFont::PreloadTextA(c, f, 0, 1), D3DERR_INVALIDCALL);
            assert_eq!(ID3DXFont::PreloadTextW(c, f, 0, 1), D3DERR_INVALIDCALL);
            assert_eq!(ID3DXFont::PreloadTextA(c, f, NAME, 3), S_OK);
            assert_eq!(ID3DXFont::Release(c, f), 0);
        });
    }
}
