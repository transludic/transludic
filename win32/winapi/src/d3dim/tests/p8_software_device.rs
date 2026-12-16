//! A software (RGB) device takes a palettized render target once it has a palette; a hardware
//! one refuses it (Windows, ddraw1.c 5034 and ddraw2.c 5537 test_rt_caps: Wine refuses both,
//! todo_wine; expected values are Windows').
// provenance: clean (expected values from Wine's ddraw2.c test_rt_caps)

use super::*;

const ENTRIES: u32 = 0x3000; // 256 PALETTEENTRYs

/// A 640x480 OFFSCREENPLAIN | 3DDEVICE surface of `caps` in test_rt_caps' p8_fmt.
fn p8_surface(ctx: &mut Context, dd: u32, caps: u32) -> u32 {
    fill(ctx, DESC, 108, 0);
    w32(ctx, DESC, 108);
    w32(ctx, DESC + 4, 0x1 | 0x2 | 0x4 | 0x1000); // CAPS | HEIGHT | WIDTH | PIXELFORMAT
    w32(ctx, DESC + 8, 480);
    w32(ctx, DESC + 12, 640);
    w32(ctx, DESC + 72, 32);
    w32(ctx, DESC + 76, 0x20 | 0x40); // DDPF_PALETTEINDEXED8 | DDPF_RGB
    w32(ctx, DESC + 84, 8);
    w32(ctx, DESC + 104, OFFSCREENPLAIN | DEVICE3D | caps);
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0) as u32, 0);
    r32(ctx, OUT)
}

/// test_rt_caps' two P8 3DDEVICE rows (placed by the driver, and in system memory) on
/// `device`: without a palette, then with one, through IDirect3D2::CreateDevice (ddraw2.c
/// 5537; Release frees it) and the surface's QueryInterface (ddraw1.c 5034; 5046: Release
/// leaves 1).
fn p8_rows(ctx: &mut Context, dd: u32, d3d2: u32, pal: u32, device: &str) {
    for caps in [0, SYSTEMMEMORY] {
        let s = p8_surface(ctx, dd, caps);
        fill(ctx, DESC, 108, 0);
        w32(ctx, DESC, 108);
        assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, s, DESC) as u32, 0);
        let vidmem = r32(ctx, DESC + 104) & VIDEOMEMORY != 0;
        let g = set_iid(ctx, device);
        assert_eq!(
            IDirect3D2::CreateDevice(ctx, d3d2, g, s, OUT),
            crate::d3dim::DDERR_NOPALETTEATTACHED,
            "{device} {caps:#x} without a palette"
        );
        assert_eq!(IDirectDrawSurface::SetPalette(ctx, s, pal) as u32, 0);
        let want = match device {
            "IID_IDirect3DRGBDevice" => 0,
            _ if vidmem => crate::d3dim::DDERR_INVALIDPIXELFORMAT,
            _ => crate::d3dim::D3DERR_SURFACENOTINVIDMEM,
        };
        let g = set_iid(ctx, device);
        let hr = IDirect3D2::CreateDevice(ctx, d3d2, g, s, OUT);
        assert_eq!(hr, want, "{device} {caps:#x} CreateDevice with a palette");
        if want == 0 {
            assert_eq!(IDirect3DDevice2::Release(ctx, r32(ctx, OUT)), 0);
        }
        let g = set_iid(ctx, device);
        let hr = IDirectDrawSurface::QueryInterface(ctx, s, g, OUT) as u32;
        assert_eq!(hr, want, "{device} {caps:#x} QueryInterface with a palette");
        if want == 0 {
            assert_eq!(IDirect3DDevice::Release(ctx, r32(ctx, OUT)), 1);
        }
        IDirectDrawSurface::Release(ctx, s);
    }
}

#[test]
fn software_device_takes_p8_target() {
    let name = concat!(module_path!(), "::software_device_takes_p8_target");
    in_own_process(name, || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        DirectDrawCreate(ctx, 0, OUT, 0);
        let dd = r32(ctx, OUT);
        IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
        let iid = set_iid(ctx, "IID_IDirect3D2");
        IDirectDraw::QueryInterface(ctx, dd, iid, OUT);
        let d3d2 = r32(ctx, OUT);
        fill(ctx, ENTRIES, 1024, 0);
        // DDPCAPS_8BIT | DDPCAPS_ALLOW256
        let hr = IDirectDraw::CreatePalette(ctx, dd, 0x4 | 0x40, ENTRIES, OUT, 0) as u32;
        assert_eq!(hr, 0);
        let pal = r32(ctx, OUT);
        p8_rows(ctx, dd, d3d2, pal, "IID_IDirect3DRGBDevice");
        p8_rows(ctx, dd, d3d2, pal, "IID_IDirect3DHALDevice");
    });
}
