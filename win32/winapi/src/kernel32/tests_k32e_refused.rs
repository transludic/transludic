//! CrySystem's Direct3D 10 probes (REFUSED_PROCS in dll.rs): LoadLibrary of d3d10.dll and
//! dxgi.dll fails with ERROR_MOD_NOT_FOUND, as on Windows XP where neither exists; where a layout
//! has the module but no dynamic export, GetProcAddress of D3D10CreateDevice and
//! CreateDXGIFactory is NULL with ERROR_PROC_NOT_FOUND (Wine's kernel32 tests module.c
//! testGetProcAddress_Wrong for a missing name), each logged on its own soft site.

use super::*;
use crate::Ptr;

#[test]
fn direct3d10_probes_are_refused() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::direct3d10_probes_are_refused"),
        || {
            let mut ctx = crate::test_util::context();
            ctx.memory = runtime::Memory::leak_new(0x3_0000);
            ctx.memory.null_page = false;
            init_state(0x40_0000, 0..0);
            let put = |ctx: &mut runtime::Context, at: u32, s: &str| {
                for (j, b) in s.bytes().chain([0]).enumerate() {
                    ctx.memory.write::<u8>(at + j as u32, b);
                }
                at
            };
            // Not installed: ERROR_MOD_NOT_FOUND (126).
            for (i, dll) in ["d3d10.dll", "dxgi.dll"].into_iter().enumerate() {
                let at = put(&mut ctx, 0x2_0000 + 0x100 * i as u32, dll);
                set_last_error(0);
                assert_eq!(LoadLibraryA(&mut ctx, Ptr::new(at)), 0, "{dll}");
                assert_eq!(last_error(), 126, "{dll}");
            }
            let (d3d10, dxgi) = {
                let mut k = lock();
                k.dlls.register_module("d3d10");
                k.dlls.register_module("dxgi");
                (
                    k.dlls.load_library("d3d10.dll"),
                    k.dlls.load_library("dxgi.dll"),
                )
            };
            assert!(d3d10 != 0 && dxgi != 0);
            for (i, (module, name)) in [(d3d10, "D3D10CreateDevice"), (dxgi, "CreateDXGIFactory")]
                .into_iter()
                .enumerate()
            {
                assert!(super::dll::REFUSED_PROCS.contains(&name));
                let at = put(&mut ctx, 0x2_1000 + 0x100 * i as u32, name);
                set_last_error(0);
                assert_eq!(GetProcAddress(&mut ctx, module, Ptr::new(at)), 0, "{name}");
                assert_eq!(last_error(), 127, "{name}");
                let site = crate::faked::snapshot()
                    .into_iter()
                    .find(|(_, area, what, _)| {
                        *area == "kernel32" && what.contains(&format!(", {name}) where the layout"))
                    });
                let (kind, _, _, n) = site.unwrap_or_else(|| panic!("{name} not logged"));
                assert_eq!((kind, n), ("missing-export", 1), "{name}");
            }
        },
    );
}
