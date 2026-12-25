//! Tests for wglGetProcAddress on memory DCs vs window DCs (A4-02; Wine tests/opengl.c:2679, 2681).

use super::*;

fn write_cstr(ctx: &mut Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(addr.wrapping_add(i as u32), b);
    }
}

#[test]
fn memory_dc_returns_null_for_wgl_extensions() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::memory_dc_returns_null_for_wgl_extensions"
        ),
        || {
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x10000);
            let mut ctx = crate::test_util::context_with(0x40000);
            let name_arb = 0x4000u32;
            let name_ext = 0x4040u32;
            write_cstr(&mut ctx, name_arb, "wglGetExtensionsStringARB");
            write_cstr(&mut ctx, name_ext, "wglGetExtensionsStringEXT");

            // Register fake opengl32_core exports so lookup_export returns non-zero when allowed.
            crate::kernel32::register_export(
                "opengl32_core",
                "wglGetExtensionsStringARB",
                0x7000_0001,
            );
            crate::kernel32::register_export(
                "opengl32_core",
                "wglGetExtensionsStringEXT",
                0x7000_0002,
            );

            let h = contexts::create();
            assert!(contexts::make_current(h));

            // With no memory DC bound, window/bootstrap path returns the core WGL extension entry.
            STATE.lock().unwrap_or_else(|e| e.into_inner()).dc = 0;
            assert_eq!(wglGetProcAddress(&mut ctx, name_arb), 0x7000_0001);
            assert_eq!(wglGetProcAddress(&mut ctx, name_ext), 0x7000_0002);

            // Create a memory DC via CreateCompatibleDC(0): dc_window(mem_dc) == Some(0).
            let mem_dc = crate::gdi32::CreateCompatibleDC(&mut ctx, crate::gdi32::HDC::from_raw(0));
            assert_ne!(mem_dc.to_raw(), 0);
            assert_eq!(pixelformat::dc_window(mem_dc.to_raw()), Some(0));

            STATE.lock().unwrap_or_else(|e| e.into_inner()).dc = mem_dc.to_raw();
            assert_eq!(wglGetProcAddress(&mut ctx, name_arb), 0);
            assert_eq!(wglGetProcAddress(&mut ctx, name_ext), 0);

            STATE.lock().unwrap_or_else(|e| e.into_inner()).dc = 0;
            contexts::delete(h);
        },
    );
}
