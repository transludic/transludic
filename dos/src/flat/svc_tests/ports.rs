//! The PC's hardware through its I/O ports, as the flat layer's port_in/port_out dispatch
//! them. References: the Intel 8259A (PIC) and 8254 (PIT) datasheets; IBM's VGA technical
//! reference (DAC 3C6h-3C9h, input status 3DAh, the indexed sequencer, graphics and CRT
//! controller registers); Creative's Sound Blaster Series Hardware Programming Guide (DSP
//! reset, commands, mixer); the AdLib/OPL2 detection sequence (Yamaha YM3812 timers); the
//! 8237 DMA controller; the MC146818 RTC/CMOS; the 8042 keyboard controller.

use std::time::{Duration, Instant};

use super::*;
use crate::flat::hw::{port_in, port_out};

fn out(c: &mut Context, port: u16, v: u8) {
    port_out(c, port, 8, v as u32);
}

fn inp(c: &mut Context, port: u16) -> u8 {
    port_in(c, port, 8) as u8
}

/// Make IRQ1 in service at the PIC, as its delivery does (the timer masked so it comes
/// first).
fn irq1_in_service(c: &mut Context) {
    out(c, 0x21, 0x01);
    let st = &mut *state();
    st.hw.kbd_queue.push_back(0x1e);
    assert_eq!(st.hw.next_irq(&mut st.sb, &c.memory), Some(1));
}

/// Read the in-service register (OCW3 0Bh, then a read of 20h).
fn isr(c: &mut Context) -> u8 {
    out(c, 0x20, 0x0b);
    inp(c, 0x20)
}

/// 21h/A1h: the interrupt mask registers (OCW1) read back as written.
#[test]
fn port_21_a1_pic_mask() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x21, 0xb8);
        out(&mut c, 0xa1, 0x7f);
        assert_eq!(inp(&mut c, 0x21), 0xb8);
        assert_eq!(inp(&mut c, 0xa1), 0x7f);
        assert_eq!(state().hw.pic.mask, [0xb8, 0x7f]);
    });
}

/// 20h: OCW2 non-specific EOI (20h) ends the highest-priority IRQ in service; a specific EOI
/// (60h + level) ends only that level; OCW3 0Bh/0Ah select what 20h reads (ISR, IRR).
#[test]
fn port_20_pic_eoi_and_ocw3() {
    run(|| {
        let mut c = ctx();
        irq1_in_service(&mut c);
        assert_eq!(isr(&mut c), 0x02);
        // Specific EOI of level 0: IRQ1 stays in service.
        out(&mut c, 0x20, 0x60);
        assert_eq!(isr(&mut c), 0x02);
        // Specific EOI of level 1.
        out(&mut c, 0x20, 0x61);
        assert_eq!(isr(&mut c), 0x00);
        state().hw.irq_returned(1);
        // Non-specific EOI.
        irq1_in_service(&mut c);
        out(&mut c, 0x20, 0x20);
        assert_eq!(isr(&mut c), 0x00);
        state().hw.irq_returned(1);
        // OCW3 0Ah: the IRR. A key waiting is IRQ1 requesting.
        state().hw.kbd_queue.push_back(0x9e);
        out(&mut c, 0x20, 0x0a);
        assert_eq!(inp(&mut c, 0x20) & 0x02, 0x02);
    });
}

/// 20h/21h: an initialization sequence (ICW1 11h: edge triggered, cascade, ICW4 needed; ICW2
/// the vector base, ICW3 the cascade, ICW4 8086 mode) is consumed by the controller, not
/// taken as masks; ICW1 clears the mask; the mask written after it is the mask.
#[test]
fn port_20_21_pic_initialization() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x21, 0xff);
        out(&mut c, 0x20, 0x11);
        assert_eq!(inp(&mut c, 0x21), 0x00, "ICW1 clears the IMR");
        out(&mut c, 0x21, 0x08); // ICW2: vectors 08h-0Fh
        out(&mut c, 0x21, 0x04); // ICW3: slave on IRQ2
        out(&mut c, 0x21, 0x01); // ICW4: 8086 mode
        assert_eq!(inp(&mut c, 0x21), 0x00);
        out(&mut c, 0x21, 0xfc);
        assert_eq!(inp(&mut c, 0x21), 0xfc);
        // Single mode (ICW1 bit 1) without ICW4: only ICW2 follows.
        out(&mut c, 0xa0, 0x12);
        out(&mut c, 0xa1, 0x70);
        out(&mut c, 0xa1, 0xef);
        assert_eq!(inp(&mut c, 0xa1), 0xef);
    });
}

/// 43h/40h: channel 0's count in each access mode (control word bits 5-4: 3 low then high, 1
/// the low byte only, 2 the high byte only); a count of 0 is 65536.
#[test]
fn port_40_43_pit_channel0_count() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x43, 0x34); // channel 0, low/high, mode 2
        out(&mut c, 0x40, 0x9c);
        out(&mut c, 0x40, 0x2e);
        assert_eq!(state().hw.pit.divisor(), 0x2e9c); // 100 Hz
        out(&mut c, 0x43, 0x14); // low byte only
        out(&mut c, 0x40, 0x80);
        assert_eq!(state().hw.pit.divisor(), 0x80);
        out(&mut c, 0x43, 0x24); // high byte only
        out(&mut c, 0x40, 0x02);
        assert_eq!(state().hw.pit.divisor(), 0x200);
        out(&mut c, 0x43, 0x36); // low/high, mode 3
        out(&mut c, 0x40, 0x00);
        out(&mut c, 0x40, 0x00);
        assert_eq!(state().hw.pit.divisor(), 65536);
    });
}

/// 43h 00h latches channel 0's count; 40h then reads it low byte, high byte: between 1 and
/// the count programmed, and the same however long the reads are apart.
#[test]
fn port_40_43_pit_latch() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x43, 0x34);
        out(&mut c, 0x40, 0xff);
        out(&mut c, 0x40, 0xff);
        out(&mut c, 0x43, 0x00);
        let lo = inp(&mut c, 0x40);
        std::thread::sleep(Duration::from_millis(3));
        let hi = inp(&mut c, 0x40);
        let latched = (hi as u16) << 8 | lo as u16;
        assert!(latched >= 1);
        // The latch held through the sleep: latching again (3 ms = ~3580 PIT ticks later)
        // gives a different count, unless a whole period passed to the tick.
        out(&mut c, 0x43, 0x00);
        let again = inp(&mut c, 0x40) as u16 | (inp(&mut c, 0x40) as u16) << 8;
        assert_ne!(again, latched);
        // Unlatched reads go on counting down.
        let a = inp(&mut c, 0x40) as u16 | (inp(&mut c, 0x40) as u16) << 8;
        assert!(a >= 1);
    });
}

/// 61h and channel 2: bit 0 gates channel 2, bit 5 reads its output; in mode 0 (interrupt on
/// terminal count) the output is high once the count runs out after the gate rises. Bit 4 toggles with the DRAM refresh (every 15 us).
#[test]
fn port_61_42_channel2_and_refresh() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x61, 0x00);
        out(&mut c, 0x43, 0xb0); // channel 2, low/high, mode 0
        out(&mut c, 0x42, 0xff);
        out(&mut c, 0x42, 0xff); // 65535 ticks: 55 ms
        out(&mut c, 0x61, 0x01); // gate on, speaker off
        let v = inp(&mut c, 0x61);
        assert_eq!(v & 0x03, 0x01, "the bits written read back");
        // (Low while counting: hw.rs's tests check that on an explicit clock; here the
        // reads may be slower than the count.)
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(
            inp(&mut c, 0x61) & 0x20,
            0x20,
            "terminal count: output high"
        );
        // Channel 2's count reads back through 42h, latched.
        out(&mut c, 0x43, 0xb0);
        out(&mut c, 0x42, 0x00);
        out(&mut c, 0x42, 0x80);
        out(&mut c, 0x43, 0x80);
        let n = inp(&mut c, 0x42) as u16 | (inp(&mut c, 0x42) as u16) << 8;
        assert!(n <= 0x8000);
        // The refresh bit changes.
        let first = inp(&mut c, 0x61) & 0x10;
        let start = Instant::now();
        while inp(&mut c, 0x61) & 0x10 == first {
            assert!(
                start.elapsed() < Duration::from_secs(1),
                "bit 4 never toggles"
            );
        }
    });
}

/// 3C8h/3C9h: the DAC is written from an index, R, G, B in turn (6 bits each), the index
/// moving on after B; 3C7h/3C9h read it back the same way; 3C8h reads the write index; 3C7h
/// reads the DAC state (00b after a 3C8h write, 11b after a 3C7h one); 3C6h the pixel mask.
#[test]
fn port_3c6_3c9_vga_dac() {
    run(|| {
        let mut c = ctx();
        assert_eq!(inp(&mut c, 0x3c6), 0xff, "the pixel mask's default");
        out(&mut c, 0x3c8, 5);
        assert_eq!(inp(&mut c, 0x3c7) & 3, 0, "write mode");
        for v in [63, 32, 0, 1, 2, 0xff] {
            out(&mut c, 0x3c9, v);
        }
        assert_eq!(inp(&mut c, 0x3c8), 7);
        assert_eq!(state().vga.dac(5), [63, 32, 0]);
        assert_eq!(state().vga.dac(6), [1, 2, 63], "6 bits");
        out(&mut c, 0x3c7, 5);
        assert_eq!(inp(&mut c, 0x3c7) & 3, 3, "read mode");
        let got: Vec<u8> = (0..6).map(|_| inp(&mut c, 0x3c9)).collect();
        assert_eq!(got, [63, 32, 0, 1, 2, 63]);
        // Index 255 wraps to 0.
        out(&mut c, 0x3c8, 255);
        for v in [10, 11, 12, 13, 14, 15] {
            out(&mut c, 0x3c9, v);
        }
        assert_eq!(state().vga.dac(255), [10, 11, 12]);
        assert_eq!(state().vga.dac(0), [13, 14, 15]);
        out(&mut c, 0x3c6, 0xff);
        assert_eq!(inp(&mut c, 0x3c6), 0xff);
    });
}

/// 3DAh, input status 1: bit 3 is the vertical retrace (70 times a second), bit 0 display
/// disabled (set during the retrace too); reading it resets the attribute controller's
/// index/data flip-flop (3C0h).
#[test]
fn port_3da_vga_status() {
    run(|| {
        let mut c = ctx();
        let (mut retrace, mut active) = (false, false);
        let start = Instant::now();
        while !(retrace && active) {
            let v = inp(&mut c, 0x3da);
            if v & 8 != 0 {
                assert_eq!(v & 1, 1, "display disabled during the retrace");
                retrace = true;
            } else {
                active = true;
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "no retrace in 20 s"
            );
        }
        // The flip-flop: index, data, then (after a 3DAh read) index again.
        out(&mut c, 0x3c0, 0x10);
        out(&mut c, 0x3c0, 0x41);
        inp(&mut c, 0x3da);
        out(&mut c, 0x3c0, 0x31);
        assert_eq!(inp(&mut c, 0x3c0), 0x31, "the index register");
        out(&mut c, 0x3c0, 0x00);
        inp(&mut c, 0x3da);
        assert!(!state().vga.attr_flip);
    });
}

/// The indexed VGA registers: the sequencer (3C4h/3C5h), the graphics controller
/// (3CEh/3CFh) and the CRT controller (3D4h/3D5h) read back what was written at an index;
/// 3CCh reads the miscellaneous output (63h: colour, 25 MHz clock, as mode 13h sets).
#[test]
fn port_3c4_3ce_3d4_vga_indexed() {
    run(|| {
        let mut c = ctx();
        for (index_port, data_port, index, v) in [
            (0x3c4, 0x3c5, 0x02, 0x0f),
            (0x3c4, 0x3c5, 0x04, 0x06),
            (0x3ce, 0x3cf, 0x05, 0x40),
            (0x3ce, 0x3cf, 0x08, 0xff),
            (0x3d4, 0x3d5, 0x13, 0x28),
            (0x3d4, 0x3d5, 0x0c, 0x12),
        ] {
            out(&mut c, index_port, index);
            out(&mut c, data_port, v);
            assert_eq!(inp(&mut c, index_port), index);
            assert_eq!(inp(&mut c, data_port), v, "{index_port:x} index {index:x}");
        }
        // 16-bit writes: the index in the low byte, the data in the high one.
        port_out(&mut c, 0x3d4, 16, 0x1409);
        out(&mut c, 0x3d4, 0x09);
        assert_eq!(inp(&mut c, 0x3d5), 0x14);
        assert_eq!(inp(&mut c, 0x3cc), 0x63);
    });
}

/// The Sound Blaster DSP (base 220h): a reset (1 then 0 to 226h) leaves AAh to read at 22Ah,
/// with 22Eh bit 7 saying data is there; 22Ch bit 7 clear when it takes commands; E1h is the
/// version (4.05, an SB16); E0h answers the inverse of its argument; F2h raises the 8-bit
/// interrupt, which reading 22Eh acknowledges.
#[test]
fn port_22x_sb_dsp() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x226, 1);
        out(&mut c, 0x226, 0);
        assert_eq!(inp(&mut c, 0x22e) & 0x80, 0x80);
        assert_eq!(inp(&mut c, 0x22a), 0xaa);
        assert_eq!(inp(&mut c, 0x22e) & 0x80, 0, "read: nothing more");
        assert_eq!(inp(&mut c, 0x22c) & 0x80, 0, "ready for a command");
        out(&mut c, 0x22c, 0xe1);
        assert_eq!((inp(&mut c, 0x22a), inp(&mut c, 0x22a)), (4, 5));
        out(&mut c, 0x22c, 0xe0);
        out(&mut c, 0x22c, 0x5a);
        assert_eq!(inp(&mut c, 0x22a), 0xa5);
        out(&mut c, 0x22c, 0xf2);
        assert!(state().sb.irq_pending());
        inp(&mut c, 0x22e);
        assert!(!state().sb.irq_pending());
        // 40h: the time constant -> sample rate (1000000 / (256 - tc)).
        out(&mut c, 0x22c, 0x40);
        out(&mut c, 0x22c, 0xa6); // 256 - 166 = 90: 11111 Hz
    });
}

/// The SB16 mixer (224h index, 225h data): registers read back; 80h/81h report IRQ 5 and DMA
/// 1/5 as BLASTER says; writing register 00h resets the mixer.
#[test]
fn port_224_225_sb_mixer() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x224, 0x80);
        assert_eq!(inp(&mut c, 0x225), 0x02, "IRQ 5");
        out(&mut c, 0x224, 0x81);
        assert_eq!(inp(&mut c, 0x225), 0x22, "DMA 1 and 5");
        out(&mut c, 0x224, 0x32);
        let default = inp(&mut c, 0x225);
        out(&mut c, 0x225, 0x80);
        assert_eq!(inp(&mut c, 0x225), 0x80);
        assert_eq!(inp(&mut c, 0x224), 0x32);
        out(&mut c, 0x224, 0x00);
        out(&mut c, 0x225, 0x00);
        out(&mut c, 0x224, 0x32);
        assert_eq!(inp(&mut c, 0x225), default, "reset to the default");
    });
}

/// The OPL timers, the standard AdLib detection (at 388h/389h, and the card's own 220h/221h
/// and 228h/229h): reset both timers and the IRQ (register 4: 60h, 80h), the status reads
/// 00h in bits 7-5; start timer 1 at FFh (80 us), wait, and the status reads C0h (IRQ, timer
/// 1 expired).
#[test]
fn port_388_opl_detection() {
    run(|| {
        let mut c = ctx();
        for (addr, data) in [(0x388, 0x389), (0x220, 0x221), (0x228, 0x229)] {
            let reg = |c: &mut Context, r: u8, v: u8| {
                out(c, addr, r);
                out(c, data, v);
            };
            reg(&mut c, 4, 0x60);
            reg(&mut c, 4, 0x80);
            assert_eq!(inp(&mut c, addr) & 0xe0, 0x00, "{addr:x}");
            reg(&mut c, 2, 0xff);
            reg(&mut c, 4, 0x21);
            std::thread::sleep(Duration::from_millis(1));
            assert_eq!(inp(&mut c, addr) & 0xe0, 0xc0, "{addr:x}");
            reg(&mut c, 4, 0x60);
            reg(&mut c, 4, 0x80);
        }
    });
}

/// The 8237 DMA controller (00h-0Fh, page registers 81h-8Fh): channel 1's address and count
/// are written low byte, high byte after a flip-flop clear (0Ch) and read back the same way;
/// its page register reads back.
#[test]
fn port_dma_registers() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x0a, 0x05); // mask channel 1
        out(&mut c, 0x0c, 0x00); // clear the flip-flop
        out(&mut c, 0x02, 0x34);
        out(&mut c, 0x02, 0x12);
        out(&mut c, 0x03, 0xff);
        out(&mut c, 0x03, 0x0f);
        out(&mut c, 0x83, 0x05);
        out(&mut c, 0x0b, 0x59); // channel 1: single, auto-init, read (memory to device)
        out(&mut c, 0x0c, 0x00);
        assert_eq!((inp(&mut c, 0x02), inp(&mut c, 0x02)), (0x34, 0x12));
        assert_eq!((inp(&mut c, 0x03), inp(&mut c, 0x03)), (0xff, 0x0f));
        assert_eq!(inp(&mut c, 0x83), 0x05);
    });
}

/// The keyboard controller: 64h bit 0 says a byte waits at 60h; reading 60h takes it.
#[test]
fn port_60_64_keyboard() {
    run(|| {
        let mut c = ctx();
        assert_eq!(inp(&mut c, 0x64) & 1, 0);
        state().hw.kbd_queue.extend([0x1c, 0x9c]);
        assert_eq!(inp(&mut c, 0x64) & 1, 1);
        assert_eq!(inp(&mut c, 0x60), 0x1c);
        assert_eq!(inp(&mut c, 0x60), 0x9c);
        assert_eq!(inp(&mut c, 0x64) & 1, 0);
        // Commands and LEDs are accepted.
        out(&mut c, 0x64, 0xae);
        out(&mut c, 0x60, 0xed);
    });
}

/// The RTC/CMOS (70h index, 71h data): status register A 26h (32 kHz base, 1024 Hz), B 02h
/// (24-hour, BCD); time fields in BCD; base memory 640 KB (15h/16h = 0280h).
#[test]
fn port_70_71_cmos() {
    run(|| {
        let mut c = ctx();
        let reg = |c: &mut Context, i: u8| {
            out(c, 0x70, i);
            inp(c, 0x71)
        };
        assert_eq!(reg(&mut c, 0x0a), 0x26);
        assert_eq!(reg(&mut c, 0x0b), 0x02);
        assert_eq!((reg(&mut c, 0x15), reg(&mut c, 0x16)), (0x80, 0x02));
        // Extended memory: the default 16 MB machine's 15 MB (3C00h KB), as the DPMI heap is
        // sized (issue 1860), in 17h/18h and 30h/31h alike.
        assert_eq!((reg(&mut c, 0x17), reg(&mut c, 0x18)), (0x00, 0x3c));
        assert_eq!((reg(&mut c, 0x30), reg(&mut c, 0x31)), (0x00, 0x3c));
        for i in [0x00, 0x02, 0x04, 0x07, 0x08, 0x09] {
            let v = reg(&mut c, i);
            assert!(
                v & 0x0f < 10 && v >> 4 < 10,
                "register {i:x}: {v:#x} isn't BCD"
            );
        }
        out(&mut c, 0x71, 0x00); // writes are accepted
    });
}

/// Devices that aren't there answer as an empty bus: the game port (201h: no joystick,
/// buttons up, axes timed out) and the MPU-401 (330h/331h); writes to them and to the printer
/// port (378h) are accepted.
#[test]
fn port_absent_devices() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x201, 0);
        assert_eq!(inp(&mut c, 0x201), 0xff);
        assert_eq!(inp(&mut c, 0x331), 0xff);
        assert_eq!(inp(&mut c, 0x330), 0xff);
        out(&mut c, 0x331, 0x3f);
        out(&mut c, 0x378, 0x00);
        // VGA input status 0 and the attribute controller's data read: 0.
        assert_eq!(inp(&mut c, 0x3c2), 0);
        out(&mut c, 0x3c2, 0x63);
        inp(&mut c, 0x3da);
        assert_eq!(inp(&mut c, 0x3c1), 0);
    });
}

/// TESTS.md G8 (SPEC.md §2.5, §2.6): through the port path, channel 2 loaded in mode 2 with
/// its gate low (61h bit 0 clear) doesn't count: two reads of 42h at least 1 ms apart both
/// give the count, 0200h.
#[test]
fn port_42_61_g8_channel2_gate_low_holds() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x43, 0xb4);
        out(&mut c, 0x42, 0x00);
        out(&mut c, 0x42, 0x02);
        out(&mut c, 0x61, 0x00);
        let first = inp(&mut c, 0x42) as u16 | (inp(&mut c, 0x42) as u16) << 8;
        std::thread::sleep(Duration::from_millis(2));
        let second = inp(&mut c, 0x42) as u16 | (inp(&mut c, 0x42) as u16) << 8;
        assert_eq!((first, second), (0x0200, 0x0200));
    });
}

/// DMA channel 0's address register (port 0000h) set to 1234h, its flip-flop clear.
fn dma0_at_1234(c: &mut Context) {
    out(c, 0x0c, 0);
    out(c, 0x00, 0x34);
    out(c, 0x00, 0x12);
    out(c, 0x0c, 0);
}

/// TESTS.md W1 (SPEC.md §3): a word read at port FFFFh takes its high byte from port 0000h
/// (the port number wraps), without a fault: the same bytes two byte reads give.
#[test]
fn port_ffff_w1_word_in_wraps() {
    run(|| {
        let mut c = ctx();
        dma0_at_1234(&mut c);
        let word = port_in(&mut c, 0xffff, 16);
        dma0_at_1234(&mut c);
        let lo = inp(&mut c, 0xffff);
        let hi = inp(&mut c, 0x0000);
        assert_eq!(hi, 0x34, "port 0000h: DMA channel 0's address, low byte");
        assert_eq!(word, lo as u32 | (hi as u32) << 8);
    });
}

/// TESTS.md W2 (SPEC.md §3): a word write of 5A00h at port FFFFh writes 00h to FFFFh and 5Ah
/// to port 0000h (DMA channel 0's address, low byte), without a fault.
#[test]
fn port_ffff_w2_word_out_wraps() {
    run(|| {
        let mut c = ctx();
        dma0_at_1234(&mut c);
        port_out(&mut c, 0xffff, 16, 0x5a00);
        out(&mut c, 0x0c, 0);
        let lo = inp(&mut c, 0x0000);
        let hi = inp(&mut c, 0x0000);
        assert_eq!((lo, hi), (0x5a, 0x12));
    });
}

/// Issue 1733: a doubleword port access covers four consecutive byte ports (Intel SDM vol. 1
/// ch. 19): out dx,eax at 3C8h sets the DAC write index (3C8h) and writes one component (3C9h),
/// and the higher bytes go to 3CAh/3CBh; in eax,dx at 3C4h reads the sequencer index and data
/// and the DAC mask and state, not one byte.
#[test]
fn port_dword_access_is_four_byte_ports() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x3c4, 0x02);
        out(&mut c, 0x3c5, 0x0f);
        port_out(&mut c, 0x3c8, 32, 0x0000_2a05);
        // DAC entry 5's red is 2Ah: read it back through 3C7h/3C9h.
        out(&mut c, 0x3c7, 0x05);
        assert_eq!(inp(&mut c, 0x3c9), 0x2a);
        let v = port_in(&mut c, 0x3c4, 32);
        assert_eq!(v & 0xffff, 0x0f02, "sequencer index 02h and map mask 0Fh");
        assert_eq!(
            (v >> 16) & 0xff,
            inp(&mut c, 0x3c6) as u32,
            "DAC mask in byte 2"
        );
    });
}

/// Issue 1732: indices past a plain VGA's registers (SVGA probes: Paradise GC 0Fh, S3 CRTC
/// 38h, sequencer 06h) don't alias onto real ones (bit mask, line compare, memory mode) and
/// don't read back what was written.
#[test]
fn vga_out_of_range_indices_dont_alias() {
    run(|| {
        let mut c = ctx();
        let reg = |c: &mut Context, idx: u16, i: u8, v: u8| {
            out(c, idx, i);
            out(c, idx + 1, v);
        };
        let read = |c: &mut Context, idx: u16, i: u8| {
            out(c, idx, i);
            inp(c, idx + 1)
        };
        reg(&mut c, 0x3ce, 0x08, 0xaa);
        reg(&mut c, 0x3ce, 0x0f, 0x05);
        assert_eq!(read(&mut c, 0x3ce, 0x08), 0xaa, "bit mask kept");
        assert_ne!(read(&mut c, 0x3ce, 0x0f), 0x05, "no Paradise PR5");
        reg(&mut c, 0x3d4, 0x18, 0x77);
        reg(&mut c, 0x3d4, 0x38, 0x48);
        assert_eq!(read(&mut c, 0x3d4, 0x18), 0x77, "line compare kept");
        assert_ne!(read(&mut c, 0x3d4, 0x38), 0x48, "no S3 lock register");
        reg(&mut c, 0x3c4, 0x06, 0x12);
        assert_ne!(
            read(&mut c, 0x3c4, 0x06),
            0x12,
            "no extension sequencer register"
        );
    });
}
