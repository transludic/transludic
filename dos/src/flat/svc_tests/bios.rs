//! BIOS and driver services under DOS/4GW: int 10h (video, VBE), int 16h (keyboard), int 1Ah
//! (clock), int 33h (mouse), int 2Fh (multiplex), int 15h (system), and the interrupt
//! dispatch itself. References: RBIL INT 10, 16, 1A, 2F, 15; the Microsoft Mouse driver's
//! int 33h as RBIL lists it; VESA BIOS Extension (VBE) Core Functions 2.0.

use std::time::{Duration, Instant};

use super::*;
use crate::flat::bios::{int1a, int2f, int10, int15, int16, int33};

fn regs_ax(c: &mut Context, ax: u16) {
    c.cpu.regs.set_ax(ax);
}

/// int 10h 00h set video mode (RBIL INT 10/AH=00h): mode 13h is 320x200x256; video memory at
/// A0000h is cleared unless AL bit 7 is set; the BIOS data area records the mode (0449h) and
/// columns (044Ah); 0Fh then reports AL = the mode, AH = 40 columns, BH = page 0.
#[test]
fn int10_00_0f_set_get_mode() {
    run(|| {
        let mut c = ctx();
        c.memory.bytes[0xa0000..0xb0000].fill(0x77);
        regs_ax(&mut c, 0x0093); // 13h, don't clear
        int10(&mut c);
        assert_eq!(state().vga.mode, 0x13);
        assert!(c.memory.bytes[0xa0000..0xb0000].iter().all(|&b| b == 0x77));
        regs_ax(&mut c, 0x0013);
        int10(&mut c);
        assert!(c.memory.bytes[0xa0000..0xb0000].iter().all(|&b| b == 0));
        assert_eq!(c.memory.read::<u8>(0x449), 0x13);
        assert_eq!(c.memory.read::<u16>(0x44a), 40);
        regs_ax(&mut c, 0x0f00);
        c.cpu.regs.set_bh(5);
        int10(&mut c);
        assert_eq!(
            (
                c.cpu.regs.get_al(),
                c.cpu.regs.get_ah(),
                c.cpu.regs.get_bh()
            ),
            (0x13, 40, 0)
        );
        // Back to text mode 03h: 80 columns.
        regs_ax(&mut c, 0x0003);
        int10(&mut c);
        assert_eq!(c.memory.read::<u8>(0x449), 0x03);
        regs_ax(&mut c, 0x0f00);
        int10(&mut c);
        assert_eq!((c.cpu.regs.get_al(), c.cpu.regs.get_ah()), (0x03, 80));
    });
}

/// int 10h 10h, the DAC (RBIL INT 10/AX=1010h, 1012h, 1015h, 1017h): set one register (BX,
/// DH/CH/CL = R/G/B), set a block (BX first, CX count, ES:EDX the RGB triples), read one,
/// read a block; 6-bit values.
#[test]
fn int10_10_dac() {
    run(|| {
        let mut c = ctx();
        regs_ax(&mut c, 0x1010);
        c.cpu.regs.set_bx(7);
        c.cpu.regs.set_dh(10);
        c.cpu.regs.set_ch(20);
        c.cpu.regs.set_cl(30);
        int10(&mut c);
        assert_eq!(state().vga.dac(7), [10, 20, 30]);
        c.memory.bytes[0x2000..0x2009].copy_from_slice(&[1, 2, 3, 4, 5, 6, 63, 62, 61]);
        regs_ax(&mut c, 0x1012);
        c.cpu.regs.set_bx(100);
        c.cpu.regs.set_cx(3);
        c.cpu.regs.edx = 0x2000;
        int10(&mut c);
        assert_eq!(state().vga.dac(101), [4, 5, 6]);
        regs_ax(&mut c, 0x1015);
        c.cpu.regs.set_bx(102);
        int10(&mut c);
        assert_eq!(
            (
                c.cpu.regs.get_dh(),
                c.cpu.regs.get_ch(),
                c.cpu.regs.get_cl()
            ),
            (63, 62, 61)
        );
        regs_ax(&mut c, 0x1017);
        c.cpu.regs.set_bx(6);
        c.cpu.regs.set_cx(2);
        c.cpu.regs.edx = 0x3000;
        int10(&mut c);
        let rgb6 = state().vga.dac(6);
        assert_eq!(
            &c.memory.bytes[0x3000..0x3006],
            &[rgb6[0], rgb6[1], rgb6[2], 10, 20, 30]
        );
        // Attribute palette functions are accepted (00h-03h, 07h-09h).
        regs_ax(&mut c, 0x1000);
        int10(&mut c);
    });
}

/// int 10h's other functions: 03h the cursor (DX = position, CX = shape), 11h 30h font info
/// (CX bytes per character, DL rows - 1), 12h BL=10h EGA info (BH 00h colour, BL 03h 256
/// KB), 1Ah display combination (AL 1Ah supported, BL 08h VGA colour), 0Eh teletype (to the
/// console), 01h/02h/05h-0Ch accepted.
#[test]
fn int10_misc() {
    run(|| {
        let mut c = ctx();
        regs_ax(&mut c, 0x0300);
        int10(&mut c);
        assert_eq!((c.cpu.regs.get_dx(), c.cpu.regs.get_cx()), (0, 0x0607));
        regs_ax(&mut c, 0x1130);
        int10(&mut c);
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dl()), (16, 24));
        regs_ax(&mut c, 0x1200);
        c.cpu.regs.set_bl(0x10);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_bx(), 0x0003);
        regs_ax(&mut c, 0x1a00);
        int10(&mut c);
        assert_eq!((c.cpu.regs.get_al(), c.cpu.regs.get_bl()), (0x1a, 0x08));
        crate::flat::vga::take_console();
        regs_ax(&mut c, 0x0e41);
        int10(&mut c);
        assert_eq!(crate::flat::vga::take_console(), b"A");
        for ah in [0x01, 0x02, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c] {
            regs_ax(&mut c, ah << 8);
            int10(&mut c);
        }
    });
}

/// int 10h 4Fh, VBE 2.0: 00h controller info ("VESA", version 0200h, a mode list ending in
/// FFFFh), 01h mode info (attributes with the linear framebuffer bit, resolution, 8 bits per
/// pixel, the framebuffer's physical address), 02h set mode (bit 14: linear), 03h current
/// mode; AX = 004Fh on success, 014Fh on failure (an unknown mode).
#[test]
fn int10_4f_vbe() {
    run(|| {
        let mut c = ctx();
        c.memory.bytes[0x2000..0x2004].copy_from_slice(b"VBE2");
        regs_ax(&mut c, 0x4f00);
        c.cpu.regs.edi = 0x2000;
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
        assert_eq!(&c.memory.bytes[0x2000..0x2004], b"VESA");
        assert_eq!(c.memory.read::<u16>(0x2004), 0x0200);
        let far = c.memory.read::<u32>(0x200e);
        let mut list = (far >> 16) * 16 + (far & 0xffff);
        let mut modes = Vec::new();
        loop {
            let m = c.memory.read::<u16>(list);
            if m == 0xffff {
                break;
            }
            modes.push(m);
            list += 2;
            assert!(modes.len() < 100);
        }
        assert!(modes.contains(&0x101));
        regs_ax(&mut c, 0x4f01);
        c.cpu.regs.set_cx(0x101);
        c.cpu.regs.edi = 0x3000;
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
        assert_eq!(
            c.memory.read::<u16>(0x3000) & 0x80,
            0x80,
            "linear framebuffer"
        );
        assert_eq!(
            (c.memory.read::<u16>(0x3012), c.memory.read::<u16>(0x3014)),
            (640, 480)
        );
        assert_eq!(c.memory.read::<u8>(0x3019), 8);
        assert_eq!(c.memory.read::<u32>(0x3028), crate::flat::vga::LFB_PHYS);
        regs_ax(&mut c, 0x4f01);
        c.cpu.regs.set_cx(0x1ff);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x014f);
        regs_ax(&mut c, 0x4f02);
        c.cpu.regs.set_bx(0x4101);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
        regs_ax(&mut c, 0x4f03);
        int10(&mut c);
        assert_eq!((c.cpu.regs.get_ax(), c.cpu.regs.get_bx()), (0x004f, 0x4101));
        // 08h DAC width: 6 bits.
        regs_ax(&mut c, 0x4f08);
        int10(&mut c);
        assert_eq!((c.cpu.regs.get_ax(), c.cpu.regs.get_bh()), (0x004f, 6));
    });
}

/// int 16h 00h wait for a key (AH scan code, AL ASCII), 01h check (ZF clear and the key
/// left in the buffer if there is one, ZF set if not), 02h shift flags (AL = 0040:0017h).
#[test]
fn int16_keyboard() {
    run(|| {
        let mut c = ctx();
        regs_ax(&mut c, 0x0100);
        int16(&mut c);
        assert!(zf(&c), "no key");
        state().bios_keys.push_back((0x1c, 0x0d));
        regs_ax(&mut c, 0x0100);
        int16(&mut c);
        assert!(!zf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 0x1c0d);
        assert_eq!(state().bios_keys.len(), 1, "01h leaves it");
        regs_ax(&mut c, 0x0000);
        int16(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x1c0d);
        assert!(state().bios_keys.is_empty());
        c.memory.write::<u8>(0x417, 0x03);
        regs_ax(&mut c, 0x0200);
        int16(&mut c);
        assert_eq!(c.cpu.regs.get_al(), 0x03);
    });
}

/// int 1Ah 00h ticks since midnight (CX:DX, 18.2 a second), 02h RTC time and 04h date in
/// BCD, CF clear.
#[test]
fn int1a_clock() {
    run(|| {
        let mut c = ctx();
        regs_ax(&mut c, 0x0000);
        int1a(&mut c);
        let ticks = (c.cpu.regs.get_cx() as u32) << 16 | c.cpu.regs.get_dx() as u32;
        assert!(ticks <= 0x1800b0, "a day is 1800B0h ticks");
        regs_ax(&mut c, 0x0200);
        int1a(&mut c);
        assert!(!cf(&c));
        let bcd = |v: u8| (v >> 4) * 10 + (v & 0xf);
        let (h, m, s) = (
            bcd(c.cpu.regs.get_ch()),
            bcd(c.cpu.regs.get_cl()),
            bcd(c.cpu.regs.get_dh()),
        );
        assert!(h < 24 && m < 60 && s < 60);
        let secs = h as u32 * 3600 + m as u32 * 60 + s as u32;
        let from_ticks = (ticks as f64 / 18.2065) as u32;
        assert!(
            // The two reads are moments apart (minutes allowed for a frozen test slice).
            from_ticks.abs_diff(secs) <= 600 || secs < 600,
            "{from_ticks} vs {secs}"
        );
        regs_ax(&mut c, 0x0400);
        int1a(&mut c);
        assert!(!cf(&c));
        assert!(bcd(c.cpu.regs.get_ch()) >= 19);
        assert!((1..=12).contains(&bcd(c.cpu.regs.get_dh())));
        assert!((1..=31).contains(&bcd(c.cpu.regs.get_dl())));
    });
}

/// int 33h, the mouse: 0000h reset (AX FFFFh installed, BX buttons), 0003h position and
/// buttons, 0004h set position, 0005h/0006h press/release counts (and where), 0007h/0008h the
/// ranges (the pointer moves into them), 000Bh motion counters since the last call, 001Bh
/// sensitivity, 0024h version.
#[test]
fn int33_mouse() {
    run(|| {
        let mut c = ctx();
        regs_ax(&mut c, 0x0000);
        int33(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0xffff);
        assert_eq!(c.cpu.regs.get_bx(), 3);
        regs_ax(&mut c, 0x0004);
        c.cpu.regs.set_cx(100);
        c.cpu.regs.set_dx(50);
        int33(&mut c);
        regs_ax(&mut c, 0x0003);
        int33(&mut c);
        assert_eq!(
            (
                c.cpu.regs.get_bx(),
                c.cpu.regs.get_cx(),
                c.cpu.regs.get_dx()
            ),
            (0, 100, 50)
        );
        state().mouse.button(0, true);
        state().mouse.button(0, false);
        state().mouse.button(0, true);
        regs_ax(&mut c, 0x0005);
        c.cpu.regs.set_bx(0);
        int33(&mut c);
        assert_eq!(
            (c.cpu.regs.get_ax(), c.cpu.regs.get_bx()),
            (1, 2),
            "down now, pressed twice"
        );
        regs_ax(&mut c, 0x0005);
        c.cpu.regs.set_bx(0);
        int33(&mut c);
        assert_eq!(c.cpu.regs.get_bx(), 0, "counts reset by the call");
        regs_ax(&mut c, 0x0006);
        c.cpu.regs.set_bx(0);
        int33(&mut c);
        assert_eq!(c.cpu.regs.get_bx(), 1);
        regs_ax(&mut c, 0x0007);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(80);
        int33(&mut c);
        regs_ax(&mut c, 0x0008);
        c.cpu.regs.set_cx(10);
        c.cpu.regs.set_dx(20);
        int33(&mut c);
        regs_ax(&mut c, 0x0003);
        int33(&mut c);
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dx()), (80, 20));
        state().mouse.motion(-5, 7);
        regs_ax(&mut c, 0x000b);
        int33(&mut c);
        assert_eq!(
            (c.cpu.regs.get_cx() as i16, c.cpu.regs.get_dx() as i16),
            (-5, 7)
        );
        regs_ax(&mut c, 0x000b);
        int33(&mut c);
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dx()), (0, 0));
        regs_ax(&mut c, 0x001b);
        int33(&mut c);
        assert_eq!(
            (
                c.cpu.regs.get_bx(),
                c.cpu.regs.get_cx(),
                c.cpu.regs.get_dx()
            ),
            (50, 50, 50)
        );
        regs_ax(&mut c, 0x0024);
        int33(&mut c);
        assert_eq!((c.cpu.regs.get_bx(), c.cpu.regs.get_ch()), (0x0626, 0x04));
        // Hide the cursor and the cursor-appearance functions are accepted.
        for ax in [0x0002, 0x0009, 0x000a, 0x0010, 0x001d] {
            regs_ax(&mut c, ax);
            int33(&mut c);
        }
    });
}

/// int 2Fh: 1600h, no Windows (AL = 00h); 1686h, in protected mode under DPMI (AX = 0);
/// 1684h, no VxD API (ES:DI = 0:0); the installation checks of EGA.SYS and MVSOUND.SYS
/// (BC00h-BC04h) and AX=FA00h-FA22h: not installed, registers unchanged.
#[test]
fn int2f_multiplex() {
    run(|| {
        let mut c = ctx();
        regs_ax(&mut c, 0x1600);
        int2f(&mut c);
        assert_eq!(c.cpu.regs.get_al(), 0);
        regs_ax(&mut c, 0x1686);
        int2f(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0);
        regs_ax(&mut c, 0x1684);
        c.cpu.regs.set_bx(0x0009);
        c.cpu.regs.edi = 0x1234;
        int2f(&mut c);
        assert_eq!((c.get_sreg(0), c.cpu.regs.edi), (0, 0));
        c.set_sreg(0, SEL_DATA);
        for ax in [
            0xbc00, 0xbc02, 0xbc03, 0xbc04, 0xfa00, 0xfa1e, 0xfa1f, 0xfa20, 0xfa21, 0xfa22,
        ] {
            regs_ax(&mut c, ax);
            c.cpu.regs.ebx = 0x3f3f;
            c.cpu.regs.ecx = 0;
            c.cpu.regs.edx = 0;
            let before = c.cpu.regs;
            int2f(&mut c);
            let after = c.cpu.regs;
            assert_eq!(
                (
                    after.eax, after.ebx, after.ecx, after.edx, after.esi, after.edi
                ),
                (
                    before.eax, before.ebx, before.ecx, before.edx, before.esi, before.edi
                ),
                "{ax:04x}h"
            );
            // MVSOUND's check: BX ^ CX ^ DX isn't 'MV'.
            assert_ne!((after.ebx ^ after.ecx ^ after.edx) as u16, 0x4d56);
        }
    });
}

/// int 15h 86h wait (RBIL INT 15/AH=86h): CX:DX microseconds; CF clear when done, and at
/// least that long has passed.
#[test]
fn int15_86_wait() {
    run(|| {
        let mut c = ctx();
        c.cpu.flags.insert(Flags::CF);
        regs_ax(&mut c, 0x8600);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(20_000);
        let start = Instant::now();
        int15(&mut c);
        assert!(!cf(&c));
        assert!(start.elapsed() >= Duration::from_millis(20));
    });
}

/// The interrupt dispatch (`int n` from translated code): int 11h equipment list (AX 0023h:
/// a floppy, an FPU and colour 80x25, the BIOS data area's 0410h; issue 1730), int 12h conventional memory (AX =
/// 640 KB), int 03h (a breakpoint, nothing), int 06h with no handler (the BIOS's iret), and
/// the vectors with services reach them (int 21h here).
#[test]
fn dispatch_vectors() {
    run(|| {
        let mut c = ctx();
        crate::flat::setup_bios(&mut c.memory);
        crate::flat::interrupt(&mut c, 0x11, 0);
        assert_eq!(c.cpu.regs.get_ax(), 0x0023);
        crate::flat::interrupt(&mut c, 0x12, 0);
        assert_eq!(c.cpu.regs.get_ax(), 640);
        c.cpu.regs.eax = 0x1234_5678;
        crate::flat::interrupt(&mut c, 0x03, 0);
        assert_eq!(c.cpu.regs.eax, 0x1234_5678);
        crate::flat::interrupt(&mut c, 0x06, 0);
        assert_eq!(c.cpu.regs.eax, 0x1234_5678);
        c.cpu.regs.eax = 0x3000;
        crate::flat::interrupt(&mut c, 0x21, 0);
        assert_eq!(c.cpu.regs.get_ax(), 0x1406);
        c.cpu.regs.eax = 0x0400;
        crate::flat::interrupt(&mut c, 0x31, 0);
        assert_eq!(c.cpu.regs.get_ax(), 0x005a);
        c.cpu.regs.eax = 0x0f00;
        crate::flat::interrupt(&mut c, 0x10, 0);
        assert_eq!(c.cpu.regs.get_al(), state().vga.mode);
        state().bios_keys.push_back((0x1e, b'a'));
        c.cpu.regs.eax = 0x0100;
        crate::flat::interrupt(&mut c, 0x16, 0);
        assert!(!zf(&c));
        c.cpu.regs.eax = 0x0200;
        crate::flat::interrupt(&mut c, 0x1a, 0);
        assert!(!cf(&c));
        c.cpu.regs.eax = 0x0000;
        crate::flat::interrupt(&mut c, 0x33, 0);
        assert_eq!(c.cpu.regs.get_ax(), 0xffff);
        c.cpu.regs.eax = 0x1600;
        crate::flat::interrupt(&mut c, 0x2f, 0);
        assert_eq!(c.cpu.regs.get_al(), 0);
        c.cpu.regs.eax = 0x8600;
        c.cpu.regs.ecx = 0;
        c.cpu.regs.edx = 10;
        crate::flat::interrupt(&mut c, 0x15, 0);
        assert!(!cf(&c));
    });
}

/// int 16h 05h stores a keystroke (CH scan code, CL ASCII) for 00h to read (AL = 00h; 01h
/// once the 15-key buffer is full); 03h (typematic rate) is accepted.
#[test]
fn int16_03_05_store_key() {
    run(|| {
        let mut c = ctx();
        regs_ax(&mut c, 0x0500);
        c.cpu.regs.set_cx(0x2c7a);
        int16(&mut c);
        assert_eq!(c.cpu.regs.get_al(), 0);
        regs_ax(&mut c, 0x0000);
        int16(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x2c7a);
        for _ in 0..15 {
            regs_ax(&mut c, 0x0500);
            int16(&mut c);
            assert_eq!(c.cpu.regs.get_al(), 0);
        }
        regs_ax(&mut c, 0x0500);
        int16(&mut c);
        assert_eq!(c.cpu.regs.get_al(), 1, "full");
        regs_ax(&mut c, 0x0305);
        c.cpu.regs.set_bx(0);
        int16(&mut c);
    });
}

/// VBE 06h logical scan line (BX bytes, CX pixels, DX lines in video memory), 07h display
/// start (BL 00h set CX:DX, 01h get it back), 09h palette data (BL 00h set CX entries from
/// DX at ES:EDI as blue, green, red, 0; 01h get), 0Ah protected-mode interface: none (AX =
/// 014Fh, callers fall back to int 10h).
#[test]
fn int10_4f_06_07_09_0a_vbe() {
    run(|| {
        let mut c = ctx();
        regs_ax(&mut c, 0x4f02);
        c.cpu.regs.set_bx(0x4101);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
        regs_ax(&mut c, 0x4f06);
        c.cpu.regs.set_bl(1);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
        assert_eq!((c.cpu.regs.get_bx(), c.cpu.regs.get_cx()), (640, 640));
        assert!(c.cpu.regs.get_dx() >= 480 * 2, "room for two pages");
        regs_ax(&mut c, 0x4f07);
        c.cpu.regs.set_bx(0x0000);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(480);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
        regs_ax(&mut c, 0x4f07);
        c.cpu.regs.set_bx(0x0001);
        c.cpu.regs.set_cx(99);
        c.cpu.regs.set_dx(99);
        int10(&mut c);
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dx()), (0, 480));
        c.memory.bytes[0x2000..0x2008].copy_from_slice(&[3, 2, 1, 0, 30, 20, 10, 0]);
        regs_ax(&mut c, 0x4f09);
        c.cpu.regs.set_bx(0x0000);
        c.cpu.regs.set_cx(2);
        c.cpu.regs.set_dx(40);
        c.cpu.regs.edi = 0x2000;
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
        assert_eq!(state().vga.dac(40), [1, 2, 3]);
        assert_eq!(state().vga.dac(41), [10, 20, 30]);
        regs_ax(&mut c, 0x4f09);
        c.cpu.regs.set_bx(0x0001);
        c.cpu.regs.set_cx(1);
        c.cpu.regs.set_dx(41);
        c.cpu.regs.edi = 0x3000;
        int10(&mut c);
        assert_eq!(&c.memory.bytes[0x3000..0x3003], &[30, 20, 10]);
        regs_ax(&mut c, 0x4f0a);
        int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x014f);
    });
}
