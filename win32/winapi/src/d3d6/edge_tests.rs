//! DirectDraw surfaces at their edges: GetCaps through the older interface (a 4-byte DDSCAPS),
//! and 24-bit pixels written at the end of guest memory.

use super::*;
use crate::test_util::{context, in_own_process};

/// GetCaps on a surface handed out as an IDirectDrawSurface writes a DDSCAPS (4 bytes), not a
/// DDSCAPS2 (16): the caller's stack after its DDSCAPS stays as it was. One handed out only as
/// an IDirectDrawSurface4 gets the whole DDSCAPS2.
#[test]
fn get_caps_v1_writes_ddscaps_only() {
    in_own_process(
        concat!(module_path!(), "::get_caps_v1_writes_ddscaps_only"),
        || {
            let mut ctx = context();
            let (v1, v4, riid, ppv, caps) = (0x3000, 0x3010, 0x3100, 0x3110, 0x3200);
            for this in [v1, v4] {
                lock().surfaces.insert(
                    this,
                    Surf {
                        refs: 1,
                        caps: 0x1234,
                        caps2: 0x5678,
                        ..Default::default()
                    },
                );
            }
            // v1: the program asks for IDirectDrawSurface (as IDirectDraw::CreateSurface's
            // callers hold it).
            ctx.memory.write::<u32>(riid, IID_IDIRECTDRAWSURFACE);
            assert_eq!(
                IDirectDrawSurface4::QueryInterface(&mut ctx, v1, riid, ppv),
                DD_OK
            );
            ctx.memory.write::<u32>(riid, IID_IDIRECTDRAWSURFACE4);
            assert_eq!(
                IDirectDrawSurface4::QueryInterface(&mut ctx, v4, riid, ppv),
                DD_OK
            );

            ctx.memory[caps..][..16].fill(0xaa);
            assert_eq!(IDirectDrawSurface4::GetCaps(&mut ctx, v1, caps), DD_OK);
            assert_eq!(ctx.memory.read::<u32>(caps), 0x1234);
            assert!(
                ctx.memory[caps + 4..][..12].iter().all(|&b| b == 0xaa),
                "GetCaps through IDirectDrawSurface wrote past its DDSCAPS"
            );

            ctx.memory[caps..][..16].fill(0xaa);
            assert_eq!(IDirectDrawSurface4::GetCaps(&mut ctx, v4, caps), DD_OK);
            assert_eq!(ctx.memory.read::<[u32; 4]>(caps), [0x1234, 0x5678, 0, 0]);
        },
    );
}

/// A 24-bit pixel (a fill's or a Blt's) writes its 3 bytes only: the last pixel of a surface
/// that ends at the end of guest memory doesn't index past it, and a byte after a pixel inside
/// the memory is left alone.
#[test]
fn put_pixel_24bit_writes_three_bytes() {
    let mut ctx = context();
    let end = ctx.memory.bytes.len() as u32;
    put_pixel(&mut ctx, end - 3, 3, 0x11_22_33_44);
    assert_eq!(ctx.memory[end - 3..][..3], [0x44, 0x33, 0x22]);
    ctx.memory[0x2000..][..4].fill(0xaa);
    put_pixel(&mut ctx, 0x2000, 3, 0x0012_3456);
    assert_eq!(ctx.memory[0x2000..][..4], [0x56, 0x34, 0x12, 0xaa]);
}

/// A render target's shadow (what Unlock compares with) is copied whole only when the guest
/// pixels changed outside a Lock, not at every Lock: Locks in a row (the Dark Engine's cursor
/// draws into the front buffer) cost a comparison, and Unlock finds the rows that changed and
/// takes just those.
#[test]
fn shadow_copies_once_and_finds_changed_rows() {
    let (pitch, height) = (8usize, 4u32);
    let mut px = vec![0u8; pitch * height as usize];
    let mut sh = Shadow::default();
    assert!(sh.begin(0x1000, &px), "first Lock copies");
    assert_eq!(sh.end(&px, height), None, "nothing written");
    assert!(!sh.begin(0x1000, &px), "unchanged since: no copy");
    px[pitch + 3] = 7;
    px[2 * pitch] = 9;
    assert_eq!(sh.end(&px, height), Some((1, 2)));
    assert!(!sh.begin(0x1000, &px));
    assert_eq!(sh.end(&px, height), None, "the changed rows were taken");
    // A Lock of rows 3..=3: taken without comparing.
    px[3 * pitch + 1] = 5;
    sh.take_rows(&px, height, (3, 3));
    assert_eq!(sh.end(&px, height), None);
    // Changed outside a Lock: copied again.
    sh.valid = false;
    assert!(sh.begin(0x1000, &px));
}

/// Writes to the primary surface sooner than PRIMARY_PRESENT_MS after a present are held for
/// the message pump (flush_primary), not dropped; across the clock's wrap too. Writes into a
/// surface that isn't the primary present nothing.
#[test]
fn primary_present_due() {
    assert!(present_due(100, 85));
    assert!(!present_due(100, 90));
    assert!(present_due(5, u32::MAX - 20)); // the clock wrapped
    in_own_process(concat!(module_path!(), "::primary_present_due"), || {
        let mut ctx = context();
        lock().primary = 0x3000;
        // Not the primary: nothing pending, no present (which would need a device).
        primary_written(&mut ctx, 0x4000);
        assert!(!PRIMARY_PENDING.load(std::sync::atomic::Ordering::Relaxed));
        // The primary written right after a present: held for the pump.
        LAST_PRESENT.store(host::host().time(), std::sync::atomic::Ordering::Relaxed);
        primary_written(&mut ctx, 0x3000);
        assert!(PRIMARY_PENDING.load(std::sync::atomic::Ordering::Relaxed));
        // The primary gone: the pump drops what was held.
        lock().primary = 0;
        LAST_PRESENT.store(
            host::host().time().wrapping_sub(100),
            std::sync::atomic::Ordering::Relaxed,
        );
        flush_primary(&mut ctx);
        assert!(!PRIMARY_PENDING.load(std::sync::atomic::Ordering::Relaxed));
    });
}

/// Before SetDisplayMode, GetDisplayMode reports the mode a primary surface is made in
/// (display_mode), not another one. The mode itself diverges from Wine's (the desktop's) on
/// purpose and is logged as faked (issue 500), so no value is asserted here: only that the two
/// agree, as Wine's primary and GetDisplayMode do (dlls/ddraw/surface.c ddraw_surface_create
/// sizes a primary from wined3d_output_get_display_mode, as ddraw7_GetDisplayMode reports).
#[test]
fn display_mode_default_agrees() {
    in_own_process(
        concat!(module_path!(), "::display_mode_default_agrees"),
        || {
            let mut ctx = context();
            let desc = 0x2000;
            ctx.memory.write::<u32>(desc, 124);
            assert_eq!(IDirectDraw4::GetDisplayMode(&mut ctx, 0, desc), DD_OK);
            let (h, w, pitch) = (
                ctx.memory.read::<u32>(desc + 8),
                ctx.memory.read::<u32>(desc + 12),
                ctx.memory.read::<u32>(desc + 16),
            );
            let (dw, dh, bpp) = display_mode();
            assert_eq!((w, h, pitch), (dw, dh, dw * bpp / 8));
            // The default is ours, not Wine's: it must be in the faked-feature registry.
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.1 == "ddraw" && s.2.contains("before SetDisplayMode")),
                "the default display mode is not logged as faked"
            );
        },
    );
}

/// IDirect3DTexture2::Load between textures of different sizes fails with
/// D3DERR_TEXTURE_LOAD_FAILED and copies nothing, as Wine's d3d_texture2_Load ("Error in surface
/// sizes"); between same-sized ones it succeeds.
#[test]
fn texture_load_of_another_size_fails() {
    in_own_process(
        concat!(module_path!(), "::texture_load_of_another_size_fails"),
        || {
            let mut ctx = context();
            let (big, small, same) = (0x3000, 0x3010, 0x3020);
            for (this, w) in [(big, 64), (small, 32), (same, 64)] {
                lock().surfaces.insert(
                    this,
                    Surf {
                        refs: 1,
                        width: w,
                        height: w,
                        ..Default::default()
                    },
                );
            }
            assert_eq!(
                d3d::IDirect3DTexture2::Load(&mut ctx, big, small),
                0x8876_02d5,
                "D3DERR_TEXTURE_LOAD_FAILED"
            );
            assert_eq!(d3d::IDirect3DTexture2::Load(&mut ctx, big, same), DD_OK);
        },
    );
}

/// EnumDisplayModes lists every mode at 8 bits per pixel too (palettized), as Wine's
/// ddraw7_EnumDisplayModes does (B8G8R8X8, B5G6R5, P8): the Dark Engine's software renderer
/// takes 640x480x8. A filter on the bit count keeps only that depth's modes.
#[test]
fn display_modes_include_8_bit() {
    let all = listed_modes((None, None, None));
    assert!(all.contains(&(640, 480, 8)));
    assert!(all.contains(&(640, 480, 16)) && all.contains(&(640, 480, 32)));
    // The modes reported before the 8-bit ones were added keep their places.
    assert_eq!(all[0], (640, 480, 16));
    let eight = listed_modes((None, None, Some(8)));
    assert_eq!(eight.len(), MODES.len());
    assert!(eight.iter().all(|&(_, _, bpp)| bpp == 8));
    assert_eq!(
        listed_modes((Some(640), Some(480), Some(8))),
        vec![(640, 480, 8)]
    );
}

/// An 8-bit mode's primary surface and back buffer are kept in guest memory (not GL render
/// targets: their pixels are palette indices), and a palette attached to the primary is the
/// screen's: its SetEntries marks the palettized chain for conversion again, with opaque
/// colors (a screen palette's peFlags aren't alpha).
#[test]
fn palettized_primary_and_screen_palette() {
    in_own_process(
        concat!(module_path!(), "::palettized_primary_and_screen_palette"),
        || {
            let mut ctx = context();
            // Releasing surfaces frees their memory: a process heap.
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            let caps = DDSCAPS_PRIMARYSURFACE | DDSCAPS_FLIP | DDSCAPS_COMPLEX;
            assert_eq!(
                surface_usage(caps, fmt::P8),
                0,
                "a P8 primary is a GL render target"
            );
            assert_eq!(
                surface_usage(DDSCAPS_BACKBUFFER | DDSCAPS_3DDEVICE, fmt::P8),
                0
            );
            assert_eq!(surface_usage(caps, fmt::R5G6B5), USAGE_RT);
            assert_eq!(surface_usage(DDSCAPS_ZBUFFER, fmt::D16), USAGE_DS);

            let (primary, back, pal, other, table) = (0x3000, 0x3010, 0x3100, 0x3110, 0x5000);
            for (this, c) in [(primary, caps), (back, DDSCAPS_BACKBUFFER)] {
                put_object(this, Kind::Surface, d3d9::surface(64, 32, fmt::P8, 0, 0, 0));
                lock().surfaces.insert(
                    this,
                    Surf {
                        refs: 1,
                        caps: c,
                        width: 64,
                        height: 32,
                        format: fmt::P8,
                        obj: this,
                        attached: if this == primary { vec![back] } else { vec![] },
                        ..Default::default()
                    },
                );
            }
            lock().primary = primary;
            let mut entries = [[0u8; 4]; 256];
            for (i, e) in entries.iter_mut().enumerate() {
                *e = [i as u8, 0, 0, 0x04];
            }
            lock().palettes.insert(pal, entries);
            lock().palettes.insert(other, entries);
            assert_eq!(
                IDirectDrawSurface4::SetPalette(&mut ctx, primary, pal),
                DD_OK
            );
            assert_eq!(lock().screen_palette, pal);
            let screen = (*d3d9::lock().screen_palette).clone().unwrap();
            assert_eq!(screen.0[7], [7, 0, 0, 0xff]);
            assert_eq!(screen.1, vec![primary, back]);
            // The screen's palette isn't the texture palette (issue 503): a P8 texture's own
            // palette doesn't change the screen's colors.
            assert!(!d3d9::lock().palettes.contains_key(&0));

            for s in [primary, back] {
                d3d9::lock().objects.get_mut(&s).unwrap().dirty = false;
            }
            ctx.memory.write::<[u8; 4]>(table, [1, 2, 3, 0]);
            // Another palette's entries don't touch the screen's colors or its surfaces.
            assert_eq!(
                IDirectDrawPalette::SetEntries(&mut ctx, other, 0, 0, 1, table),
                DD_OK
            );
            assert!(!d3d9::lock().objects[&back].dirty);
            assert_eq!(
                IDirectDrawPalette::SetEntries(&mut ctx, pal, 0, 0, 1, table),
                DD_OK
            );
            for s in [primary, back] {
                assert!(d3d9::lock().objects[&s].dirty, "{s:#x} not converted again");
            }
            let screen = (*d3d9::lock().screen_palette).clone().unwrap();
            assert_eq!(screen.0[0], [1, 2, 3, 0xff]);
            // A texture's palette set after the screen's leaves the screen's colors (issue 503).
            let tex = 0x3020;
            put_object(tex, Kind::Surface, d3d9::surface(8, 8, fmt::P8, 0, 0, 0));
            lock().surfaces.insert(
                tex,
                Surf {
                    refs: 1,
                    caps: DDSCAPS_TEXTURE,
                    width: 8,
                    height: 8,
                    format: fmt::P8,
                    obj: tex,
                    ..Default::default()
                },
            );
            assert_eq!(IDirectDrawSurface4::SetPalette(&mut ctx, tex, other), DD_OK);
            assert_eq!((*d3d9::lock().screen_palette).clone().unwrap(), screen);
            assert_eq!(
                d3d9::lock().palettes[&0][0],
                [1, 2, 3, 0],
                "the texture palette, as set"
            );
            // A texture showing the screen's palette takes its new entries too (F5).
            assert_eq!(IDirectDrawSurface4::SetPalette(&mut ctx, tex, pal), DD_OK);
            ctx.memory.write::<[u8; 4]>(table, [9, 8, 7, 0]);
            assert_eq!(
                IDirectDrawPalette::SetEntries(&mut ctx, pal, 0, 0, 1, table),
                DD_OK
            );
            assert_eq!(d3d9::lock().palettes[&0][0], [9, 8, 7, 0]);
            assert_eq!(
                (*d3d9::lock().screen_palette).clone().unwrap().0[0],
                [9, 8, 7, 0xff]
            );
            // The screen's objects follow the primary chain (F4): a back buffer attached later
            // is converted, one deleted isn't, and none are once the primary is gone.
            let back2 = 0x3030;
            put_object(
                back2,
                Kind::Surface,
                d3d9::surface(64, 32, fmt::P8, 0, 0, 0),
            );
            lock().surfaces.insert(
                back2,
                Surf {
                    refs: 1,
                    // Offscreen plain: Wine's ddraw_surface4_AddAttachedSurface attaches only
                    // primaries and offscreen plain surfaces to a primary (and Z buffers).
                    caps: DDSCAPS_BACKBUFFER | DDSCAPS_OFFSCREENPLAIN,
                    width: 64,
                    height: 32,
                    format: fmt::P8,
                    obj: back2,
                    ..Default::default()
                },
            );
            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(&mut ctx, primary, back2),
                DD_OK
            );
            assert_eq!(
                (*d3d9::lock().screen_palette).clone().unwrap().1,
                vec![primary, back, back2]
            );
            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(&mut ctx, primary, 0, back2),
                DD_OK
            );
            assert_eq!(
                (*d3d9::lock().screen_palette).clone().unwrap().1,
                vec![primary, back]
            );
            while lock().surfaces.contains_key(&primary) {
                surface_release(&mut ctx, primary);
            }
            assert!(d3d9::lock().screen_palette.is_none());
        },
    );
}

/// IDirectDrawSurface4::GetDC as Wine's ddraw_surface7_GetDC/ReleaseDC (ddraw4.c test_getdc's
/// errors): a DC over the surface's memory in its format, once until ReleaseDC
/// (DDERR_DCALREADYCREATED; ReleaseDC without one DDERR_NODC; a NULL pointer
/// DDERR_INVALIDPARAMS), and a format GDI can't draw refused with *dc NULL. Text drawn through
/// it lands as RGB565; an 8-bit surface takes the primary's palette.
#[test]
fn surface_get_dc_as_wine() {
    in_own_process(concat!(module_path!(), "::surface_get_dc_as_wine"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        crate::gdi32::font::use_wine_fonts();
        let (s565, dxt, p8, primary, pal) = (0x3000, 0x3010, 0x3020, 0x3030, 0x3100);
        for (this, format, caps) in [
            (s565, fmt::R5G6B5, 0),
            (dxt, u32::from_le_bytes(*b"DXT1"), 0),
            (p8, fmt::P8, 0),
            (primary, fmt::P8, DDSCAPS_PRIMARYSURFACE),
        ] {
            put_object(this, Kind::Surface, d3d9::surface(32, 16, format, 0, 0, 0));
            lock().surfaces.insert(
                this,
                Surf {
                    refs: 1,
                    caps,
                    width: 32,
                    height: 16,
                    format,
                    obj: this,
                    palette: if this == primary { pal } else { 0 },
                    ..Default::default()
                },
            );
        }
        lock().primary = primary;
        let mut entries = [[0u8; 4]; 256];
        entries[1] = [0xff, 0xff, 0xff, 0];
        lock().palettes.insert(pal, entries);

        let (dc_at, dc2_at) = (0x2000, 0x2004);
        use IDirectDrawSurface4 as S;
        assert_eq!(S::GetDC(&mut ctx, s565, 0), DDERR_INVALIDPARAMS);
        ctx.memory.write::<u32>(dc_at, 0x1234);
        assert_eq!(S::GetDC(&mut ctx, dxt, dc_at), DDERR_CANTCREATEDC);
        assert_eq!(ctx.memory.read::<u32>(dc_at), 0);
        assert_eq!(S::ReleaseDC(&mut ctx, s565, 0x1234), DDERR_NODC);

        assert_eq!(S::GetDC(&mut ctx, s565, dc_at), DD_OK);
        let dc = ctx.memory.read::<u32>(dc_at);
        assert_eq!(S::GetDC(&mut ctx, s565, dc2_at), DDERR_DCALREADYCREATED);
        let (bits, _) = d3d9::object_data(&mut ctx, s565).unwrap();
        crate::guest::bytes_mut(&mut ctx.memory, bits, 32 * 16 * 2)
            .unwrap()
            .fill(0xff);
        let hdc = crate::gdi32::HDC::from_raw(dc);
        crate::gdi32::SetBkMode(&mut ctx, hdc, 1);
        let h: Vec<u8> = "H".encode_utf16().flat_map(u16::to_le_bytes).collect();
        crate::guest::write_bytes(&mut ctx.memory, 0x2100, &h);
        assert!(crate::gdi32::TextOutW(&mut ctx, hdc, 0, 0, 0x2100, 1));
        assert_eq!(S::ReleaseDC(&mut ctx, s565, dc), DD_OK);
        assert_eq!(S::ReleaseDC(&mut ctx, s565, dc), DDERR_NODC);
        assert!(surf(s565).unwrap().lock.is_none(), "unlocked again");
        let px = crate::guest::bytes(&ctx.memory, bits, 32 * 16 * 2).unwrap();
        let ink = px.chunks_exact(2).filter(|p| *p == [0, 0]).count();
        assert!(ink > 8, "ink {ink}");
        assert!(px.chunks_exact(2).all(|p| p == [0, 0] || p == [0xff, 0xff]));

        // An 8-bit surface without a palette of its own draws with the primary's: white is 1.
        assert_eq!(S::GetDC(&mut ctx, p8, dc_at), DD_OK);
        let dc = ctx.memory.read::<u32>(dc_at);
        let hdc = crate::gdi32::HDC::from_raw(dc);
        let rect = 0x2200;
        ctx.memory.write::<[i32; 4]>(rect, [0, 0, 4, 1]);
        crate::gdi32::SetBkColor(&mut ctx, hdc, 0x00ff_ffff);
        assert!(crate::gdi32::ExtTextOutW(
            &mut ctx, hdc, 0, 0, 2, rect, 0, 0, 0
        ));
        assert_eq!(S::ReleaseDC(&mut ctx, p8, dc), DD_OK);
        let (bits, _) = d3d9::object_data(&mut ctx, p8).unwrap();
        assert_eq!(
            crate::guest::bytes(&ctx.memory, bits, 4).unwrap(),
            &[1, 1, 1, 1]
        );
    });
}
