//! 43h read: the 8254's control word register is write-only. The Intel 8254 datasheet's
//! Read/Write Operations Summary (Table 1) makes a read with A1 A0 = 11 a no-operation with the
//! data bus 3-stated, which a PC reads as FFh; the read changes no counter's latch or read/write
//! flip-flop. Issue 2140 (the import gate's `dos!port:0x43/in`, and `dos16!port:0x43/in`).

use super::*;
use crate::flat::hw::{port_in, port_out};

fn out(c: &mut Context, port: u16, v: u8) {
    port_out(c, port, 8, v as u32);
}

fn inp(c: &mut Context, port: u16) -> u8 {
    port_in(c, port, 8) as u8
}

/// 43h reads FFh at reset and after any control word: the word written never reads back.
#[test]
fn port_43_read_is_floating_bus() {
    run(|| {
        let mut c = ctx();
        assert_eq!(inp(&mut c, 0x43), 0xff);
        for cw in [0x34, 0x36, 0xb0, 0xb6, 0x00, 0x80] {
            out(&mut c, 0x43, cw);
            assert_eq!(inp(&mut c, 0x43), 0xff, "after control word {cw:02x}h");
        }
    });
}

/// A 43h read between the two bytes of a count leaves the read/write flip-flop and the latch
/// alone. Channel 2 with its gate low (61h bit 0) holds its count, so the bytes are known.
#[test]
fn port_43_read_leaves_counter_state() {
    run(|| {
        let mut c = ctx();
        out(&mut c, 0x61, 0x00); // gate 2 low: the count holds
        out(&mut c, 0x43, 0xb0); // channel 2, low then high byte, mode 0
        out(&mut c, 0x42, 0x34);
        out(&mut c, 0x42, 0x12);
        // Unlatched: low byte, a 43h read, then the high byte.
        assert_eq!(inp(&mut c, 0x42), 0x34);
        assert_eq!(inp(&mut c, 0x43), 0xff);
        assert_eq!(inp(&mut c, 0x42), 0x12);
        // Latched (counter latch command 80h): 43h reads before and between keep the latch.
        out(&mut c, 0x43, 0x80);
        assert_eq!(inp(&mut c, 0x43), 0xff);
        assert_eq!(inp(&mut c, 0x42), 0x34);
        assert_eq!(inp(&mut c, 0x43), 0xff);
        assert_eq!(inp(&mut c, 0x42), 0x12);
    });
}
