// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! The probe doom30.c's canvas: a 24 x 14, 32-bit top-down DIB section in a memory DC, printed
//! as the probe prints it.

use runtime::Context;

use crate::{Ptr, gdi32};

pub(crate) const W: u32 = 24;
pub(crate) const H: u32 = 14;
const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_0100;

/// A process with a heap, for drawing tests (run them in their own process).
pub(crate) fn process() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

pub(crate) struct Canvas {
    pub dc: gdi32::HDC,
    pub bits: u32,
}

impl Canvas {
    pub fn new(ctx: &mut Context) -> Canvas {
        let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
        let mut bi = Vec::new();
        bi.extend_from_slice(&40u32.to_le_bytes());
        bi.extend_from_slice(&(W as i32).to_le_bytes());
        bi.extend_from_slice(&(-(H as i32)).to_le_bytes());
        bi.extend_from_slice(&1u16.to_le_bytes());
        bi.extend_from_slice(&32u16.to_le_bytes());
        bi.extend_from_slice(&[0; 24]);
        assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
        let bm = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
        assert!(!bm.is_null());
        let bits = ctx.memory.read::<u32>(BITS_OUT);
        gdi32::SelectObject(ctx, dc, bm);
        let canvas = Canvas { dc, bits };
        canvas.clear(ctx);
        canvas
    }

    pub fn clear(&self, ctx: &mut Context) {
        for i in 0..W * H {
            ctx.memory.write::<u32>(self.bits + i * 4, 0x00ff_ffff);
        }
    }

    pub fn picture(&self, ctx: &Context) -> Vec<String> {
        (0..H)
            .map(|y| {
                (0..W)
                    .map(|x| {
                        match ctx.memory.read::<u32>(self.bits + (y * W + x) * 4) & 0xff_ffff {
                            0xff_ffff => '.',
                            0xff_0000 => 'R',
                            0x00_ff00 => 'G',
                            0x00_00ff => 'B',
                            0 => '#',
                            0x80_8080 => '8',
                            0xc0_c0c0 => 'c',
                            0xa0_a0a0 => 'a',
                            0xe3_e3e3 => 'e',
                            _ => '?',
                        }
                    })
                    .collect()
            })
            .collect()
    }
}
