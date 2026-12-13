//! VGA planar (unchained, mode X) memory (issue 1538): the runtime's vga_planar model as the dos
//! crate drives it through the sequencer, graphics controller and CRT controller ports. Expected
//! values follow the IBM VGA Technical Reference (PS/2 Hardware Interface Technical Reference,
//! Video Subsystem: Map Mask, Memory Mode, Set/Reset, Enable Set/Reset, Color Compare, Data
//! Rotate, Read Map Select, Graphics Mode, Color Don't Care, Bit Mask; CRT controller Offset,
//! Start Address, Line Compare; attribute controller Horizontal Pel Panning).
//!
//! Accesses go through what tc-generated code calls: a `Memory` from `unsafe_clone` with
//! `read`/`write` (translated loads and stores), and the context's string operations (movs,
//! stos and the bulk rep paths), in flat 32-bit and in real mode.

use super::*;
use crate::flat::hw::port_out;
use runtime::vga_planar;

fn out(c: &mut Context, port: u16, v: u8) {
    port_out(c, port, 8, v as u32);
}

fn seq(c: &mut Context, i: u8, v: u8) {
    out(c, 0x3c4, i);
    out(c, 0x3c5, v);
}

fn gc(c: &mut Context, i: u8, v: u8) {
    out(c, 0x3ce, i);
    out(c, 0x3cf, v);
}

fn crtc(c: &mut Context, i: u8, v: u8) {
    out(c, 0x3d4, i);
    out(c, 0x3d5, v);
}

fn plane(p: usize, off: usize) -> u8 {
    vga_planar::with(|st| st.planes[p][off])
}

/// Mode 13h, then Chain 4 off (sequencer Memory Mode 06h), as mode X programs do.
fn mode_x(c: &mut Context) {
    vga_planar::with(|st| *st = vga_planar::Planar::new());
    state().vga.set_mode(0x13, true, &mut c.memory);
    seq(c, 4, 0x06);
    assert!(vga_planar::active(), "Chain 4 off turns the planes on");
}

#[test]
fn map_mask_selects_planes_and_read_map_reads_one() {
    run(|| {
        let mut c = ctx();
        mode_x(&mut c);
        // A translated store: Memory from unsafe_clone, as generated code holds it.
        let mut mem = c.memory.unsafe_clone();
        seq(&mut c, 2, 0x02);
        mem.write::<u8>(0xa0010, 0x5a);
        seq(&mut c, 2, 0x0c);
        mem.write::<u8>(0xa0010, 0x33);
        assert_eq!(
            [0, 1, 2, 3].map(|p| plane(p, 0x10)),
            [0x00, 0x5a, 0x33, 0x33]
        );
        // Plain memory under the window is not written.
        assert_eq!(c.memory.bytes[0xa0010], 0);
        gc(&mut c, 4, 1);
        assert_eq!(mem.read::<u8>(0xa0010), 0x5a);
        gc(&mut c, 4, 3);
        assert_eq!(mem.read::<u8>(0xa0010), 0x33);
        // A dword store: 4 consecutive offsets of each enabled plane.
        seq(&mut c, 2, 0x01);
        mem.write::<u32>(0xa0100, 0x4433_2211);
        assert_eq!(
            [0x100, 0x101, 0x102, 0x103].map(|o| plane(0, o)),
            [0x11, 0x22, 0x33, 0x44]
        );
        gc(&mut c, 4, 0);
        assert_eq!(mem.read::<u32>(0xa0100), 0x4433_2211);
    });
}

#[test]
fn chain4_switch_moves_the_picture_both_ways() {
    run(|| {
        let mut c = ctx();
        vga_planar::with(|st| *st = vga_planar::Planar::new());
        state().vga.set_mode(0x13, true, &mut c.memory);
        // Chained: byte A is plane A & 3 at offset A & !3.
        c.memory.bytes[0xa0005] = 0x77;
        c.memory.bytes[0xa0006] = 0x66;
        seq(&mut c, 4, 0x06);
        assert_eq!(plane(1, 4), 0x77);
        assert_eq!(plane(2, 4), 0x66);
        vga_planar::with(|st| st.planes[3][8] = 0x99);
        seq(&mut c, 4, 0x0e);
        assert!(!vga_planar::active());
        assert_eq!(c.memory.bytes[0xa000b], 0x99);
        assert_eq!(c.memory.bytes[0xa0005], 0x77);
        // Chained again: stores are plain memory.
        c.memory.write::<u8>(0xa0020, 0x12);
        assert_eq!(c.memory.bytes[0xa0020], 0x12);
    });
}

/// Gabriel Knight's VGA320.DRV copies within video memory through the latches: Bit Mask 0, then
/// `rep movsb` from A000h to A000h in real mode. Every byte read loads all four latches, and a
/// write under Bit Mask 0 stores the latches into the planes the map mask enables.
#[test]
fn real_mode_rep_movsb_latch_copy() {
    run(|| {
        let mut c = ctx();
        mode_x(&mut c);
        vga_planar::with(|st| {
            for p in 0..4 {
                for i in 0..16 {
                    st.planes[p][0x2000 + i] = (p * 0x40 + i) as u8;
                }
            }
        });
        seq(&mut c, 2, 0x0f);
        gc(&mut c, 8, 0x00);
        c.cpu.real_mode = true;
        c.cpu.regs.es = 0xa000;
        c.cpu.regs.esi = 0x2000;
        c.cpu.regs.edi = 0x3000;
        c.cpu.regs.ecx = 16;
        c.cpu.flags.remove(Flags::DF);
        c.rep16(runtime::Rep::REP, |ctx: &mut Context| ctx.movsb(0xa000));
        for p in 0..4 {
            for i in 0..16 {
                assert_eq!(
                    plane(p, 0x3000 + i),
                    (p * 0x40 + i) as u8,
                    "plane {p} byte {i}"
                );
            }
        }
        assert_eq!(c.cpu.regs.edi, 0x3010);
    });
}

/// The same copy in write mode 1 (the latches, whatever the CPU byte) through the flat 32-bit
/// `rep movsb`, whose bulk path must not copy plain memory under the window. (Byte moves: the
/// VGA's 8-bit accesses split a dword move into four reads, then four writes of the last
/// read's latches, so latch copies move bytes.)
#[test]
fn flat_rep_movsb_write_mode_1_copies_latches() {
    run(|| {
        let mut c = ctx();
        mode_x(&mut c);
        vga_planar::with(|st| {
            for p in 0..4 {
                for i in 0..8 {
                    st.planes[p][0x100 + i] = (0x10 * p + i + 1) as u8;
                }
            }
        });
        seq(&mut c, 2, 0x05);
        gc(&mut c, 5, 0x41);
        c.cpu.regs.esi = 0xa0100;
        c.cpu.regs.edi = 0xa0200;
        c.cpu.regs.ecx = 8;
        c.rep_movs32(1, SEL_DATA);
        for i in 0..8 {
            assert_eq!(plane(0, 0x200 + i), (i + 1) as u8);
            assert_eq!(plane(1, 0x200 + i), 0, "plane 1 is masked");
            assert_eq!(plane(2, 0x200 + i), (0x20 + i + 1) as u8);
        }
        assert_eq!(c.cpu.regs.ecx, 0);
        assert_eq!(c.cpu.regs.edi, 0xa0208);
    });
}

/// A 32-bit `rep stosd` clearing the screen with all planes enabled (EWJ 405b91).
#[test]
fn flat_rep_stosd_fills_every_enabled_plane() {
    run(|| {
        let mut c = ctx();
        mode_x(&mut c);
        seq(&mut c, 2, 0x0f);
        c.cpu.regs.edi = 0xa0000;
        c.cpu.regs.eax = 0x0403_0201;
        c.cpu.regs.ecx = 0x4000;
        c.rep_stos32(4);
        for p in 0..4 {
            assert_eq!(plane(p, 0), 1);
            assert_eq!(plane(p, 0xfffe), 3);
            assert_eq!(plane(p, 0xffff), 4);
        }
        assert_eq!(c.memory.bytes[0xa0000], 0, "plain memory untouched");
    });
}

/// Write modes 0 (Set/Reset, rotate, logical function, Bit Mask), 2 and 3; read mode 1.
#[test]
fn write_modes_and_colour_compare() {
    run(|| {
        let mut c = ctx();
        mode_x(&mut c);
        let mut mem = c.memory.unsafe_clone();
        seq(&mut c, 2, 0x0f);
        // Mode 0, Set/Reset 0101b enabled for planes 0 and 1: plane 0 all ones, plane 1 zeros,
        // planes 2-3 the CPU byte rotated right by 4 (0x12 -> 0x21).
        gc(&mut c, 0, 0x05);
        gc(&mut c, 1, 0x03);
        gc(&mut c, 3, 0x04);
        mem.write::<u8>(0xa0000, 0x12);
        assert_eq!([0, 1, 2, 3].map(|p| plane(p, 0)), [0xff, 0x00, 0x21, 0x21]);
        // XOR with the latches (loaded by a read) under Bit Mask F0h.
        gc(&mut c, 1, 0x00);
        gc(&mut c, 3, 0x18);
        gc(&mut c, 8, 0xf0);
        let _ = mem.read::<u8>(0xa0000);
        mem.write::<u8>(0xa0000, 0xff);
        // plane 0: (ff ^ ff) & f0 | ff & 0f = 0f; plane 1: (ff ^ 00) & f0 | 00 = f0;
        // planes 2, 3: (ff ^ 21) & f0 | 21 & 0f = d0 | 01 = d1.
        assert_eq!([0, 1, 2, 3].map(|p| plane(p, 0)), [0x0f, 0xf0, 0xd1, 0xd1]);
        // Write mode 2: bit p of the CPU byte to every pixel of plane p (Bit Mask FFh).
        gc(&mut c, 3, 0x00);
        gc(&mut c, 8, 0xff);
        gc(&mut c, 5, 0x42);
        mem.write::<u8>(0xa0001, 0x09);
        assert_eq!([0, 1, 2, 3].map(|p| plane(p, 1)), [0xff, 0x00, 0x00, 0xff]);
        // Write mode 3: Set/Reset (0110b) under CPU byte AND Bit Mask (0x3c & 0xff).
        gc(&mut c, 0, 0x06);
        gc(&mut c, 5, 0x43);
        let _ = mem.read::<u8>(0xa0002);
        mem.write::<u8>(0xa0002, 0x3c);
        assert_eq!([0, 1, 2, 3].map(|p| plane(p, 2)), [0x00, 0x3c, 0x3c, 0x00]);
        // Read mode 1: 1 where the pixel's colour (planes 3..0) equals Color Compare, among
        // the planes Color Don't Care selects. Offset 1 holds colour 1001b in all 8 pixels.
        gc(&mut c, 5, 0x48);
        gc(&mut c, 2, 0x09);
        gc(&mut c, 7, 0x0f);
        assert_eq!(mem.read::<u8>(0xa0001), 0xff);
        gc(&mut c, 2, 0x01);
        assert_eq!(mem.read::<u8>(0xa0001), 0x00);
        // Plane 3 ignored: 0001b matches 1001b.
        gc(&mut c, 7, 0x07);
        assert_eq!(mem.read::<u8>(0xa0001), 0xff);
    });
}

/// The shown frame: 320 pixels from 80 bytes a row (Offset 28h), the Start Address, 240 rows
/// (Vertical Display End 1DFh, Maximum Scan Line 1), Line Compare restarting at address 0, and
/// Horizontal Pel Panning (in 256-colour mode, register value 2 = one pixel), reset below the
/// split by Mode Control bit 5.
#[test]
fn frame_from_start_address_offset_split_and_panning() {
    run(|| {
        let mut c = ctx();
        mode_x(&mut c);
        // 240 lines: Vertical Display End 1DFh (bit 8 in Overflow bit 1), 2 scan lines a row.
        crtc(&mut c, 0x12, 0xdf);
        crtc(&mut c, 0x07, 0x02 | 0x10);
        crtc(&mut c, 0x09, 0x01);
        crtc(&mut c, 0x14, 0x00);
        crtc(&mut c, 0x17, 0xe3);
        crtc(&mut c, 0x13, 0x28);
        // Line compare at scan line 100h + 9Fh = 19Fh: rows from 208 (scan line 416) on show
        // address 0.
        crtc(&mut c, 0x18, 0x9f);
        crtc(&mut c, 0x0c, 0x12);
        crtc(&mut c, 0x0d, 0x34);
        vga_planar::with(|st| {
            for p in 0..4 {
                for (i, b) in st.planes[p].iter_mut().enumerate() {
                    *b = (i as u8).wrapping_mul(3).wrapping_add(p as u8 * 0x40);
                }
            }
        });
        let pixel = |x: u32, base: u32| -> u8 {
            let a = (base + x / 4) as usize & 0xffff;
            (a as u8).wrapping_mul(3).wrapping_add((x & 3) as u8 * 0x40)
        };
        let mut st = state();
        let vga = &mut st.vga;
        // Panning 2 (one pixel); Mode Control bit 5 set: no panning below the split.
        vga.attr[0x13] = 2;
        vga.attr[0x10] = 0x61;
        let (w, h) = vga.compose_planar();
        assert_eq!((w, h), (320, 240));
        let frame = vga.planar_frame().to_vec();
        let at = |x: u32, y: u32| frame[(y * w + x) as usize];
        let start = 0x1234;
        assert_eq!(at(0, 0), pixel(1, start));
        assert_eq!(at(5, 10), pixel(6, start + 10 * 80));
        assert_eq!(at(319, 207), pixel(320, start + 207 * 80));
        assert_eq!(at(0, 208), pixel(0, 0));
        assert_eq!(at(7, 239), pixel(7, 31 * 80));
    });
}
