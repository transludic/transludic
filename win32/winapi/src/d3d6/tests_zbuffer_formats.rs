//! IDirect3D3::EnumZBufferFormats (issue 1852): as Wine's d3d7_EnumZBufferFormats, the depth
//! formats and then X8D24 a second time with dwZBufferBitDepth 24 (the tail Vista and newer
//! enumerate, Wine bug 22434), stopping when the callback returns D3DENUMRET_CANCEL; a NULL
//! callback is DDERR_INVALIDPARAMS.

// provenance: clean (expected values are the DDPIXELFORMATs d3d7_EnumZBufferFormats documents; no Wine test code)

use super::*;
use crate::test_util::{CALLBACK_2, ON_CALLBACK, context_with, in_own_process};
use std::{cell::RefCell, rc::Rc};

/// The DDPIXELFORMATs the callback saw; it answers `ret` (1 = D3DENUMRET_OK).
fn enumerate(ctx: &mut Context, ret: u32) -> (u32, Vec<[u32; 8]>) {
    let seen: Rc<RefCell<Vec<[u32; 8]>>> = Rc::default();
    let s = seen.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            assert_eq!(a[1], 0x77, "the context is passed through");
            s.borrow_mut().push(ctx.memory.read::<[u32; 8]>(a[0]));
            ctx.cpu.regs.eax = ret;
        }))
    });
    let hr = IDirect3D3::EnumZBufferFormats(ctx, 0, 0, CALLBACK_2, 0x77);
    ON_CALLBACK.with(|c| *c.borrow_mut() = None);
    let v = seen.borrow().clone();
    (hr, v)
}

#[test]
fn zbuffer_formats_end_with_the_24_bit_x8d24() {
    in_own_process(
        concat!(
            module_path!(),
            "::zbuffer_formats_end_with_the_24_bit_x8d24"
        ),
        || {
            let mut ctx = context_with(0x40_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap =
                crate::heap::Heap::new(0x1_0000, 0x40_0000 - 0x1_0000);
            let (hr, seen) = enumerate(ctx, 1);
            assert_eq!(hr, 0);
            // dwSize, DDPF_ZBUFFER, fourcc, dwZBufferBitDepth, dwStencilBitDepth, dwZBitMask,
            // dwStencilBitMask, 0.
            let depth: Vec<(u32, u32, u32)> = seen.iter().map(|p| (p[3], p[4], p[5])).collect();
            assert_eq!(
                depth,
                [
                    (16, 0, 0xffff),
                    (32, 0, 0x00ff_ffff),
                    (32, 8, 0x00ff_ffff),
                    (24, 0, 0x00ff_ffff),
                ]
            );
            // dwSize 32; DDPF_ZBUFFER, with DDPF_STENCILBUFFER (0x4000) on D24S8 only.
            let flags: Vec<(u32, u32)> = seen.iter().map(|p| (p[0], p[1])).collect();
            assert_eq!(flags, [(32, 0x400), (32, 0x400), (32, 0x4400), (32, 0x400)]);
            // D3DENUMRET_CANCEL from the first callback: nothing more, D3D_OK.
            let (hr, seen) = enumerate(ctx, 0);
            assert_eq!((hr, seen.len()), (0, 1));
            // A NULL callback.
            assert_eq!(IDirect3D3::EnumZBufferFormats(ctx, 0, 0, 0, 0), 0x8007_0057);
        },
    );
}
