//! The real-mode layer's int 21h (dos/src/dosapi.rs, 16-bit MZ programs): 16-bit registers,
//! DS:DX-style segment:offset pointers. Reference: RBIL INT 21, per function.

use std::collections::HashMap;

use super::*;
use crate::dosapi::{int21, mcb};

/// The program's PSP segment in these tests, its MCB at PSP - 1.
const PSP: u16 = 0x1000;

/// A real-mode context: 1 MB, the PSP at 1000h with all memory its block (as `load`), and
/// files served from `files`.
fn real(files: &[(&str, &[u8])]) -> Context {
    let mut c = Context::new(CPU::default(), 0, 1, Memory::leak_new(1 << 20), &[], &[]);
    c.cpu.real_mode = true;
    let files: HashMap<String, Vec<u8>> = files
        .iter()
        .map(|(n, d)| (n.to_ascii_uppercase(), d.to_vec()))
        .collect();
    let mut st = crate::state();
    st.psp_segment = PSP;
    st.read_file = Some(Box::new(move |name| {
        files.get(&name.to_ascii_uppercase()).cloned()
    }));
    drop(st);
    mcb::init(&mut c.memory, PSP - 1, PSP);
    c
}

fn call(c: &mut Context, ax: u16) {
    c.cpu.regs.set_ax(ax);
    let next = int21(c);
    assert!(next.is_none());
}

/// Put a string at 2000h:0000h and point DS:DX at it.
fn name(c: &mut Context, s: &str) {
    put_str(c, 0x20000, s);
    c.cpu.regs.ds = 0x2000;
    c.cpu.regs.set_dx(0);
}

/// 3Dh open (access 0), 3Fh read, 42h seek, 3Eh close (RBIL INT 21/AH=3Dh, 3Fh, 42h, 3Eh):
/// a file's bytes come back in pieces at DS:DX, AX the count (0 at the end); DX:AX is the
/// position after a seek from each origin; a closed handle is invalid (06h); a missing file
/// is 02h; write access to these read-only files is 05h; an access code above 2 is 0Ch.
#[test]
fn real_int21_3d_3e_3f_42_files() {
    run(|| {
        let mut c = real(&[("DATA.BIN", b"0123456789abcdef")]);
        name(&mut c, "data.bin");
        call(&mut c, 0x3d00);
        assert!(!cf(&c));
        let h = c.cpu.regs.get_ax();
        assert!(h >= 5);
        let read = |c: &mut Context, n: u16| -> Vec<u8> {
            c.cpu.regs.set_bx(h);
            c.cpu.regs.set_cx(n);
            c.cpu.regs.ds = 0x3000;
            c.cpu.regs.set_dx(0x10);
            call(c, 0x3f00);
            assert!(!cf(c));
            let got = c.cpu.regs.get_ax() as usize;
            c.memory.bytes[0x30010..0x30010 + got].to_vec()
        };
        assert_eq!(read(&mut c, 4), b"0123");
        assert_eq!(read(&mut c, 4), b"4567");
        let seek = |c: &mut Context, origin: u8, ofs: i32| -> (bool, u32) {
            c.cpu.regs.set_bx(h);
            c.cpu.regs.set_cx((ofs as u32 >> 16) as u16);
            c.cpu.regs.set_dx(ofs as u16);
            call(c, 0x4200 | origin as u16);
            (
                cf(c),
                (c.cpu.regs.get_dx() as u32) << 16 | c.cpu.regs.get_ax() as u32,
            )
        };
        assert_eq!(seek(&mut c, 1, 2), (false, 10));
        assert_eq!(read(&mut c, 100), b"abcdef");
        assert_eq!(read(&mut c, 100), b"", "at the end: 0 bytes");
        assert_eq!(seek(&mut c, 2, -3), (false, 13));
        assert_eq!(read(&mut c, 1), b"d");
        assert_eq!(seek(&mut c, 0, 0), (false, 0));
        assert_eq!(read(&mut c, 2), b"01");
        assert_eq!(seek(&mut c, 3, 0).0, true, "origin 3");
        assert_eq!(c.cpu.regs.get_ax(), 1);
        // Close; again: 06h; reading it: 06h.
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x3e00);
        assert!(!cf(&c));
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x3e00);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 6);
        c.cpu.regs.set_bx(h);
        c.cpu.regs.set_cx(1);
        call(&mut c, 0x3f00);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 6);
        assert_eq!(seek(&mut c, 0, 0).0, true);
        assert_eq!(c.cpu.regs.get_ax(), 6);
        // The closed handle is reused.
        name(&mut c, "DATA.BIN");
        call(&mut c, 0x3d00);
        assert_eq!(c.cpu.regs.get_ax(), h);
        // Errors.
        name(&mut c, "NONE.BIN");
        call(&mut c, 0x3d00);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 2);
        name(&mut c, "DATA.BIN");
        call(&mut c, 0x3d02);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 5);
        call(&mut c, 0x3d03);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 0x0c);
    });
}

/// 44h 00h device information (RBIL INT 21/AX=4400h): DX bit 7 for the standard devices
/// (the console's with bits 0-1), for a file bit 7 clear, the drive (2 = C:) in bits 5-0, bit
/// 6 set (not written); 06h for a handle not open. 44h 07h output status: AL = FFh, ready.
#[test]
fn real_int21_4400_4407_ioctl() {
    run(|| {
        let mut c = real(&[("A.TXT", b"x")]);
        for h in [0u16, 1, 2] {
            c.cpu.regs.set_bx(h);
            call(&mut c, 0x4400);
            assert!(!cf(&c));
            assert_eq!(c.cpu.regs.get_dx() & 0x83, 0x83);
        }
        name(&mut c, "A.TXT");
        call(&mut c, 0x3d00);
        let h = c.cpu.regs.get_ax();
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x4400);
        assert!(!cf(&c));
        let dx = c.cpu.regs.get_dx();
        assert_eq!(dx & 0x80, 0);
        assert_eq!(dx & 0x3f, 2);
        assert_eq!(dx & 0x40, 0x40);
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x4407);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.get_al(), 0xff);
        c.cpu.regs.set_bx(30);
        call(&mut c, 0x4400);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 6);
    });
}

/// 4Ah resize, 48h allocate, 49h free (RBIL INT 21/AH=48h, 49h, 4Ah): the program holds all
/// of conventional memory at first, so 48h fails (08h, BX = the largest free: none) until it
/// shrinks its block; then blocks come from what it gave back, first fit, each with its
/// memory control block a paragraph before ('M', owner = the PSP, size); freeing twice is
/// 09h; freed neighbours join; growing into a used block fails with BX = the most it can
/// have.
#[test]
fn real_int21_48_49_4a_memory() {
    run(|| {
        let mut c = real(&[]);
        c.cpu.regs.set_bx(0x100);
        call(&mut c, 0x4800);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 8);
        assert_eq!(c.cpu.regs.get_bx(), 0);
        // Shrink the program to 1000h paragraphs (64 KB).
        c.cpu.regs.es = PSP;
        c.cpu.regs.set_bx(0x1000);
        call(&mut c, 0x4a00);
        assert!(!cf(&c));
        let mcb = |c: &Context, seg: u16| {
            let a = seg as usize * 16;
            let m = &c.memory.bytes[a..a + 5];
            (
                m[0],
                u16::from_le_bytes([m[1], m[2]]),
                u16::from_le_bytes([m[3], m[4]]),
            )
        };
        assert_eq!(mcb(&c, PSP - 1), (b'M', PSP, 0x1000));
        let free = PSP + 0x1000;
        assert_eq!(mcb(&c, free), (b'Z', 0, mcb::TOP - free - 1));
        // Too large: 08h, BX = the largest free block.
        c.cpu.regs.set_bx(0xffff);
        call(&mut c, 0x4800);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_bx(), mcb::TOP - free - 1);
        // Two blocks, back to back.
        c.cpu.regs.set_bx(0x100);
        call(&mut c, 0x4800);
        assert!(!cf(&c));
        let a = c.cpu.regs.get_ax();
        assert_eq!(a, free + 1);
        assert_eq!(mcb(&c, a - 1), (b'M', PSP, 0x100));
        c.cpu.regs.set_bx(0x200);
        call(&mut c, 0x4800);
        let b = c.cpu.regs.get_ax();
        assert_eq!(b, a + 0x101);
        // a can't grow into b: 08h, BX = its size (nothing free after it).
        c.cpu.regs.es = a;
        c.cpu.regs.set_bx(0x180);
        call(&mut c, 0x4a00);
        assert!(cf(&c));
        assert_eq!((c.cpu.regs.get_ax(), c.cpu.regs.get_bx()), (8, 0x100));
        // Free a; again: 09h.
        c.cpu.regs.es = a;
        call(&mut c, 0x4900);
        assert!(!cf(&c));
        c.cpu.regs.es = a;
        call(&mut c, 0x4900);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 9);
        // A smaller block fits in a's place (first fit).
        c.cpu.regs.set_bx(0x80);
        call(&mut c, 0x4800);
        assert_eq!(c.cpu.regs.get_ax(), a);
        // Free everything: one free block again after the program's.
        for seg in [a, b] {
            c.cpu.regs.es = seg;
            call(&mut c, 0x4900);
            assert!(!cf(&c));
        }
        c.cpu.regs.set_bx(mcb::TOP - free - 1);
        call(&mut c, 0x4800);
        assert!(!cf(&c), "the freed blocks joined");
        // The program grows back into it once freed.
        c.cpu.regs.es = c.cpu.regs.get_ax();
        call(&mut c, 0x4900);
        c.cpu.regs.es = PSP;
        c.cpu.regs.set_bx(0x2000);
        call(&mut c, 0x4a00);
        assert!(!cf(&c));
        assert_eq!(mcb(&c, PSP - 1).2, 0x2000);
        // Not a block: 09h.
        c.cpu.regs.es = 0x5000;
        call(&mut c, 0x4900);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 9);
    });
}

/// 4Ch terminate (RBIL INT 21/AH=4Ch): the program ends with code AL.
#[test]
fn real_int21_4c_exit() {
    run(|| {
        let mut c = real(&[]);
        c.cpu.regs.set_ax(0x4c03);
        assert_eq!(
            exit_code_of(|| {
                let _ = int21(&mut c);
            }),
            3
        );
    });
}
