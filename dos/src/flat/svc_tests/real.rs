//! The real-mode layer (dos/src/lib.rs, dosapi.rs: 16-bit MZ and COM programs) on the shared
//! machine: its services are the flat layer's, reached through the IVT, with 16-bit registers
//! and segment:offset pointers. Each test calls the real-mode entry (`crate::service`, `int`,
//! `in_`/`out`, the IVT's BIOS handlers, hardware interrupts) with non-zero segments and
//! garbage in the high halves of the 32-bit registers, which must come back unchanged. The
//! arms these reach are shared with the flat layer, whose tests (int21.rs, bios.rs, ports.rs)
//! check them in depth; these check the real-mode adaptation of each arm the real-mode games
//! use, and the arms only real mode has. Reference: RBIL, per function.

use super::*;
use crate::dosapi::{SDA, SDA_SIZE, mcb};
use runtime::{Cont, EXEData};

/// The program's PSP segment in these tests, its MCB at PSP - 1.
const PSP: u16 = 0x1000;
/// The high halves the 32-bit registers carry into every call.
const HIGH: u32 = 0xdead_0000;

/// A real-mode context: crate::REAL_MEMORY, the IVT and BIOS data area as `load` sets them, the PSP at 1000h
/// with all memory its block, C:\ a fresh directory with `files`, and `blocks` (the BIOS's
/// handlers added), a stack at 0900:F000h.
pub(super) fn real_with(
    name: &str,
    files: &[(&str, &[u8])],
    blocks: &[(u32, runtime::ContFn)],
) -> Context {
    let mut mem = Memory::leak_new(crate::REAL_MEMORY);
    mem.null_page = false;
    crate::flat::setup_bios(&mut mem);
    let mut c = Context::new(
        CPU::default(),
        0,
        1,
        mem,
        runtime::CodeMap::join([runtime::CodeMap::made(blocks), crate::BIOS]),
        runtime::CodeMap::EMPTY,
    );
    c.cpu.real_mode = true;
    runtime::dos::set_if(true); // a program starts with interrupts on

    {
        let mut st = crate::state();
        st.psp_segment = PSP;
        st.first_mcb = PSP - 1;
        st.dta = (PSP, 0x80);
    }
    state().dta = PSP as u32 * 16 + 0x80;
    mcb::init(&mut c.memory, PSP - 1, PSP);
    let dir = drive_c(&format!("real-{name}"));
    for (n, d) in files {
        std::fs::write(dir.join(n), d).expect("write a test file");
    }
    c.cpu.regs.ss = 0x0900;
    c.cpu.regs.esp = 0xf000;
    c.cpu.regs.cs = 0x2000;
    c
}

fn real(name: &str, files: &[(&str, &[u8])]) -> Context {
    real_with(name, files, &[])
}

/// Garbage in the high halves of the registers (not ESP), as 386 code in a real-mode program
/// may leave.
fn dirty(c: &mut Context) {
    let r = &mut c.cpu.regs;
    for v in [
        &mut r.eax, &mut r.ebx, &mut r.ecx, &mut r.edx, &mut r.esi, &mut r.edi, &mut r.ebp,
    ] {
        *v = HIGH | (*v & 0xffff);
    }
}

fn assert_high(c: &Context) {
    let r = &c.cpu.regs;
    for (name, v) in [
        ("eax", r.eax),
        ("ebx", r.ebx),
        ("ecx", r.ecx),
        ("edx", r.edx),
        ("esi", r.esi),
        ("edi", r.edi),
        ("ebp", r.ebp),
    ] {
        assert_eq!(v & 0xffff_0000, HIGH, "{name}'s high half");
    }
}

/// `int n` with AX = ax, through the real-mode service entry; checks the high halves.
fn int(c: &mut Context, n: u8, ax: u16) {
    c.cpu.regs.set_ax(ax);
    dirty(c);
    assert!(crate::service(c, n).is_none());
    assert_high(c);
}

fn call(c: &mut Context, ax: u16) {
    int(c, 0x21, ax)
}

/// Put a string at 2000h:0010h and point DS:DX at it.
fn name(c: &mut Context, s: &str) {
    put_str(c, 0x20010, s);
    c.cpu.regs.ds = 0x2000;
    c.cpu.regs.set_dx(0x10);
}

fn ax(c: &Context) -> u16 {
    c.cpu.regs.get_ax()
}

/// 3Ch create, 40h write, 3Eh close, 3Dh open, 3Fh read, 42h seek, 43h attributes, 41h delete
/// (RBIL INT 21/AH=3Ch, 40h, 3Eh, 3Dh, 3Fh, 42h, 43h, 41h): a file written from DS:DX (CX
/// bytes) reads back in pieces at DS:DX, AX the count (0 at the end); DX:AX the position after
/// a seek from each origin, origin 3 01h; a closed handle 06h; a missing file 02h; 43h00h CX =
/// 20h (archive) for a file; deleted, it's gone (02h). Saved games are made this way.
#[test]
fn real_int21_3c_3d_3e_3f_40_41_42_43_files() {
    run(|| {
        let mut c = real("files", &[("DATA.BIN", b"0123456789abcdef")]);
        name(&mut c, "data.bin");
        call(&mut c, 0x3d00);
        assert!(!cf(&c));
        let h = ax(&c);
        assert!(h >= 5);
        let read = |c: &mut Context, n: u16| -> Vec<u8> {
            c.cpu.regs.set_bx(h);
            c.cpu.regs.set_cx(n);
            c.cpu.regs.ds = 0x3000;
            c.cpu.regs.set_dx(0x10);
            call(c, 0x3f00);
            assert!(!cf(c));
            let got = ax(c) as usize;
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
        assert_eq!(ax(&c), 1);
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x3e00);
        assert!(!cf(&c));
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x3e00);
        assert!(cf(&c));
        assert_eq!(ax(&c), 6);

        // Create SAVE.000, write 5 bytes from 3000:0040h, close; it reads back.
        name(&mut c, "SAVE.000");
        c.cpu.regs.set_cx(0);
        call(&mut c, 0x3c00);
        assert!(!cf(&c));
        let w = ax(&c);
        c.memory.bytes[0x30040..0x30045].copy_from_slice(b"hello");
        c.cpu.regs.set_bx(w);
        c.cpu.regs.set_cx(5);
        c.cpu.regs.ds = 0x3000;
        c.cpu.regs.set_dx(0x40);
        call(&mut c, 0x4000);
        assert!(!cf(&c));
        assert_eq!(ax(&c), 5);
        c.cpu.regs.set_bx(w);
        call(&mut c, 0x3e00);
        assert!(!cf(&c));
        let dir = state().files.root.clone();
        assert_eq!(std::fs::read(dir.join("SAVE.000")).unwrap(), b"hello");
        // Attributes: a file, 20h.
        name(&mut c, "SAVE.000");
        call(&mut c, 0x4300);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.get_cx(), 0x20);
        // Delete; gone.
        name(&mut c, "SAVE.000");
        call(&mut c, 0x4100);
        assert!(!cf(&c));
        call(&mut c, 0x4300);
        assert!(cf(&c));
        assert_eq!(ax(&c), 2);
        name(&mut c, "NONE.BIN");
        call(&mut c, 0x3d00);
        assert!(cf(&c));
        assert_eq!(ax(&c), 2);
    });
}

/// 44h 00h device information (RBIL INT 21/AX=4400h): DX bit 7 for the standard devices, clear
/// for a file (drive bits 2 = C:); 06h for a handle not open. 44h 07h output status: AL = FFh,
/// ready; 06h for a handle not open. Sierra's EMS check opens the "EMMXXXX0" device first:
/// there is none (02h), so it never calls int 67h.
#[test]
fn real_int21_4400_4407_ioctl() {
    run(|| {
        let mut c = real("ioctl", &[("A.TXT", b"x")]);
        for h in [0u16, 1, 2] {
            c.cpu.regs.set_bx(h);
            call(&mut c, 0x4400);
            assert!(!cf(&c));
            assert_eq!(c.cpu.regs.get_dx() & 0x83, 0x83);
        }
        name(&mut c, "A.TXT");
        call(&mut c, 0x3d00);
        let h = ax(&c);
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x4400);
        assert!(!cf(&c));
        let dx = c.cpu.regs.get_dx();
        assert_eq!(dx & 0x80, 0);
        assert_eq!(dx & 0x3f, 2);
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x4407);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.get_al(), 0xff);
        c.cpu.regs.set_bx(1);
        call(&mut c, 0x4407);
        assert_eq!(c.cpu.regs.get_al(), 0xff);
        c.cpu.regs.set_bx(30);
        call(&mut c, 0x4400);
        assert!(cf(&c));
        assert_eq!(ax(&c), 6);
        c.cpu.regs.set_bx(30);
        call(&mut c, 0x4407);
        assert!(cf(&c));
        assert_eq!(ax(&c), 6);
        name(&mut c, "EMMXXXX0");
        call(&mut c, 0x3d00);
        assert!(cf(&c));
        assert_eq!(ax(&c), 2, "no EMS device");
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
        let mut c = real("memory", &[]);
        c.cpu.regs.set_bx(0x100);
        call(&mut c, 0x4800);
        assert!(cf(&c));
        assert_eq!(ax(&c), 8);
        assert_eq!(c.cpu.regs.get_bx(), 0);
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
        c.cpu.regs.set_bx(0xffff);
        call(&mut c, 0x4800);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_bx(), mcb::TOP - free - 1);
        c.cpu.regs.set_bx(0x100);
        call(&mut c, 0x4800);
        assert!(!cf(&c));
        let a = ax(&c);
        assert_eq!(a, free + 1);
        assert_eq!(mcb(&c, a - 1), (b'M', PSP, 0x100));
        c.cpu.regs.set_bx(0x200);
        call(&mut c, 0x4800);
        let b = ax(&c);
        assert_eq!(b, a + 0x101);
        c.cpu.regs.es = a;
        c.cpu.regs.set_bx(0x180);
        call(&mut c, 0x4a00);
        assert!(cf(&c));
        assert_eq!((ax(&c), c.cpu.regs.get_bx()), (8, 0x100));
        c.cpu.regs.es = a;
        call(&mut c, 0x4900);
        assert!(!cf(&c));
        c.cpu.regs.es = a;
        call(&mut c, 0x4900);
        assert!(cf(&c));
        assert_eq!(ax(&c), 9);
        c.cpu.regs.set_bx(0x80);
        call(&mut c, 0x4800);
        assert_eq!(ax(&c), a);
        for seg in [a, b] {
            c.cpu.regs.es = seg;
            call(&mut c, 0x4900);
            assert!(!cf(&c));
        }
        c.cpu.regs.set_bx(mcb::TOP - free - 1);
        call(&mut c, 0x4800);
        assert!(!cf(&c), "the freed blocks joined");
        c.cpu.regs.es = ax(&c);
        call(&mut c, 0x4900);
        c.cpu.regs.es = PSP;
        c.cpu.regs.set_bx(0x2000);
        call(&mut c, 0x4a00);
        assert!(!cf(&c));
        assert_eq!(mcb(&c, PSP - 1).2, 0x2000);
        c.cpu.regs.es = 0x5000;
        call(&mut c, 0x4900);
        assert!(cf(&c));
        assert_eq!(ax(&c), 9);
    });
}

/// 4Ch terminate (RBIL INT 21/AH=4Ch): the program ends with code AL; int 20h with 0. 31h
/// terminate and stay resident (RBIL INT 21/AH=31h) ends the run, not the process: the
/// continuation is the run loop's end and the layer says it exited, memory kept (sbaitso calls
/// into what stayed resident).
#[test]
fn real_int21_4c_31_int20_exit() {
    run(|| {
        let mut c = real("exit", &[]);
        c.cpu.regs.set_ax(0x4c03);
        assert_eq!(
            exit_code_of(|| {
                let _ = crate::service(&mut c, 0x21);
            }),
            3
        );
        c.cpu.regs.set_ax(0x3107);
        c.cpu.regs.set_dx(0x100);
        c.memory.write::<u8>(0x20000, 0x5a);
        assert!(crate::service(&mut c, 0x21).is_some(), "the run ends");
        assert!(
            crate::state()
                .exited
                .load(std::sync::atomic::Ordering::Relaxed)
        );
        assert_eq!(c.memory.read::<u8>(0x20000), 0x5a, "memory kept");
        assert_eq!(
            exit_code_of(|| {
                let _ = crate::service(&mut c, 0x20);
            }),
            0
        );
    });
}

/// 25h set vector, 35h get vector (RBIL INT 21/AH=25h, 35h): the IVT's entry, DS:DX in, ES:BX
/// out; at first every vector is the BIOS's handler, F000:FE00h + n.
#[test]
fn real_int21_25_35_vectors() {
    run(|| {
        let mut c = real("vectors", &[]);
        c.cpu.regs.set_bx(0);
        call(&mut c, 0x3508);
        assert_eq!((c.cpu.regs.es, c.cpu.regs.get_bx()), (0xf000, 0xfe08));
        c.cpu.regs.ds = 0x1234;
        c.cpu.regs.set_dx(0x5678);
        call(&mut c, 0x2508);
        assert_eq!(
            (c.memory.read::<u16>(0x20), c.memory.read::<u16>(0x22)),
            (0x5678, 0x1234)
        );
        c.cpu.regs.es = 0;
        call(&mut c, 0x3508);
        assert_eq!((c.cpu.regs.es, c.cpu.regs.get_bx()), (0x1234, 0x5678));
    });
}

/// 1Ah set DTA, 2Fh get DTA (ES:BX as set; the PSP's 80h at first), 4Eh find first, 4Fh find
/// next (RBIL INT 21/AH=1Ah, 2Fh, 4Eh, 4Fh): matches fill the DTA at its segment:offset (21:
/// attribute, 1Ah: size, 1Eh: the name), in name order, then 12h (no more files); a DTA at
/// FFFF:FFF0h works (the high memory area).
#[test]
fn real_int21_1a_2f_4e_4f_find() {
    run(|| {
        let mut c = real(
            "find",
            &[
                ("RESOURCE.001", b"abc"),
                ("RESOURCE.002", b"de"),
                ("X.TXT", b""),
            ],
        );
        call(&mut c, 0x2f00);
        assert_eq!((c.cpu.regs.es, c.cpu.regs.get_bx()), (PSP, 0x80));
        c.cpu.regs.ds = 0x3000;
        c.cpu.regs.set_dx(0x100);
        call(&mut c, 0x1a00);
        call(&mut c, 0x2f00);
        assert_eq!((c.cpu.regs.es, c.cpu.regs.get_bx()), (0x3000, 0x100));
        name(&mut c, "RESOURCE.*");
        c.cpu.regs.set_cx(0);
        call(&mut c, 0x4e00);
        assert!(!cf(&c));
        let dta = 0x30100u32;
        assert_eq!(c.memory.read_str(dta + 0x1e), "RESOURCE.001");
        assert_eq!(c.memory.read::<u32>(dta + 0x1a), 3);
        assert_eq!(c.memory.read::<u8>(dta + 0x15), 0x20);
        call(&mut c, 0x4f00);
        assert!(!cf(&c));
        assert_eq!(c.memory.read_str(dta + 0x1e), "RESOURCE.002");
        call(&mut c, 0x4f00);
        assert!(cf(&c));
        assert_eq!(ax(&c), 0x12);
        // A DTA at the top of the high memory area (FFFF:FFF0h): filled there.
        c.cpu.regs.ds = 0xffff;
        c.cpu.regs.set_dx(0xfff0);
        call(&mut c, 0x1a00);
        name(&mut c, "RESOURCE.*");
        call(&mut c, 0x4e00);
        assert!(!cf(&c));
        assert_eq!(c.memory.read_str(0x10ffe0 + 0x1e), "RESOURCE.001");
    });
}

/// 19h current drive (AL = 2, C:), 0Bh input status (AL = 00h, FFh with a key waiting), 30h
/// version (AL.AH = 6.20), 47h current directory to DS:SI (no drive, no leading backslash;
/// FFFF:FFF0h too, in the high memory area),
/// 09h a '$'-terminated string from DS:DX to the console (RBIL INT 21/AH=19h, 0Bh, 30h, 47h,
/// 09h).
#[test]
fn real_int21_19_0b_30_47_09_misc() {
    run(|| {
        let mut c = real("misc", &[]);
        call(&mut c, 0x1900);
        assert_eq!(c.cpu.regs.get_al(), 2);
        call(&mut c, 0x0b00);
        assert_eq!(c.cpu.regs.get_al(), 0);
        state().bios_keys.push_back((0x1e, b'a'));
        call(&mut c, 0x0b00);
        assert_eq!(c.cpu.regs.get_al(), 0xff);
        call(&mut c, 0x3000);
        assert_eq!((c.cpu.regs.get_al(), c.cpu.regs.get_ah()), (6, 20));
        state().files.cwd = "GAME".into();
        c.cpu.regs.ds = 0x3000;
        c.cpu.regs.set_si(0x200);
        c.cpu.regs.set_dx(0);
        call(&mut c, 0x4700);
        assert!(!cf(&c));
        assert_eq!(c.memory.read_str(0x30200), "GAME");
        // The top of the high memory area (FFFF:FFF0h, 10FFE0h): there is memory there.
        c.cpu.regs.ds = 0xffff;
        c.cpu.regs.set_si(0xfff0);
        call(&mut c, 0x4700);
        assert!(!cf(&c));
        assert_eq!(c.memory.read_str(0x10ffe0), "GAME");
        c.cpu.regs.ds = 0x3000;
        super::super::vga::take_console();
        put_str(&mut c, 0x30300, "hi$");
        c.cpu.regs.set_dx(0x300);
        call(&mut c, 0x0900);
        assert_eq!(super::super::vga::take_console(), b"hi");
    });
}

/// 34h the InDOS flag's address -> ES:BX, 5D06h the swappable data area -> DS:SI, CX and DX
/// its sizes (RBIL INT 21/AH=34h, AX=5D06h: InDOS is the SDA's byte 01h); both flags clear (a
/// driver's interrupt never finds DOS busy). Another 5Dh function: 01h, CF set. 51h/62h: the
/// PSP's segment.
#[test]
fn real_int21_34_5d_51_62_dos_data() {
    run(|| {
        let mut c = real("sda", &[]);
        call(&mut c, 0x3400);
        let indos = (c.cpu.regs.es, c.cpu.regs.get_bx());
        assert_eq!(indos, (SDA.0, SDA.1 + 1));
        call(&mut c, 0x5d06);
        assert!(!cf(&c));
        assert_eq!((c.cpu.regs.ds, c.cpu.regs.get_si()), SDA);
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dx()), SDA_SIZE);
        let sda = SDA.0 as u32 * 16 + SDA.1 as u32;
        assert_eq!(c.memory.read::<u8>(sda), 0);
        assert_eq!(c.memory.read::<u8>(sda + 1), 0);
        call(&mut c, 0x5d0a);
        assert!(cf(&c));
        assert_eq!(ax(&c), 1);
        for f in [0x5100, 0x6200] {
            c.cpu.regs.set_bx(0);
            call(&mut c, f);
            assert_eq!(c.cpu.regs.get_bx(), PSP);
        }
    });
}

/// A small MZ file: header (2 paragraphs), its image `code` with one relocation at image
/// offset 0002h.
fn mz_file(code: &[u8]) -> Vec<u8> {
    let size = 32 + code.len();
    let mut f = vec![0u8; 32];
    f[0..2].copy_from_slice(b"MZ");
    f[2..4].copy_from_slice(&((size % 512) as u16).to_le_bytes());
    f[4..6].copy_from_slice(&(size.div_ceil(512) as u16).to_le_bytes());
    f[6..8].copy_from_slice(&1u16.to_le_bytes()); // one relocation
    f[8..10].copy_from_slice(&2u16.to_le_bytes()); // 2 paragraphs of header
    f[0x18..0x1a].copy_from_slice(&0x1cu16.to_le_bytes());
    f[0x1c..0x20].copy_from_slice(&[0x02, 0x00, 0x00, 0x00]); // 0000:0002
    f.extend_from_slice(code);
    f
}

/// 4B03h load overlay (RBIL INT 21/AX=4B03h): DS:DX the file, ES:BX {segment, relocation}: an
/// MZ file's image (not its header) lands at the segment with each relocated word plus the
/// factor; a file that isn't MZ lands whole; a missing one is 02h, a damaged MZ header 0Bh.
/// Running another program (4B00h) isn't supported: 02h, as the flat layer.
#[test]
fn real_int21_4b_overlay() {
    run(|| {
        let mut c = real(
            "overlay",
            &[
                ("OVL.EXE", &mz_file(&[0x90, 0x90, 0x34, 0x12, 0xcb])),
                ("RAW.BIN", b"raw!"),
                ("BAD.EXE", b"MZ\x00"),
            ],
        );
        let params = |c: &mut Context, seg: u16, relo: u16| {
            c.memory.write::<u16>(0x30000, seg);
            c.memory.write::<u16>(0x30002, relo);
            c.cpu.regs.es = 0x3000;
            c.cpu.regs.set_bx(0);
        };
        name(&mut c, "OVL.EXE");
        params(&mut c, 0x4000, 0x0100);
        call(&mut c, 0x4b03);
        assert!(!cf(&c));
        assert_eq!((ax(&c), c.cpu.regs.get_dx()), (0, 0));
        assert_eq!(
            &c.memory.bytes[0x40000..0x40005],
            &[0x90, 0x90, 0x34, 0x13, 0xcb]
        );
        name(&mut c, "RAW.BIN");
        params(&mut c, 0x4100, 0);
        call(&mut c, 0x4b03);
        assert!(!cf(&c));
        assert_eq!(&c.memory.bytes[0x41000..0x41004], b"raw!");
        name(&mut c, "NONE.EXE");
        call(&mut c, 0x4b03);
        assert!(cf(&c));
        assert_eq!(ax(&c), 2);
        name(&mut c, "BAD.EXE");
        call(&mut c, 0x4b03);
        assert!(cf(&c));
        assert_eq!(ax(&c), 0x0b);
        name(&mut c, "OVL.EXE");
        call(&mut c, 0x4b00);
        assert!(cf(&c));
        assert_eq!(ax(&c), 2);
    });
}

/// int 10h (RBIL INT 10): 00h sets mode 13h (the BIOS data area's mode 13h, 40 columns) and
/// back to 03h (80 columns); 0Fh reads it (AL mode, AH columns); 0Eh teletype to the console;
/// 1012h sets CX DAC registers from ES:DX, 1017h reads them to ES:DX (segment:offset); no VBE
/// in a real-mode machine's memory (4F00h: AX = 014Fh).
#[test]
fn real_int10_00_0f_0e_10_4f() {
    run(|| {
        let mut c = real("int10", &[]);
        int(&mut c, 0x10, 0x0013);
        assert_eq!(c.memory.read::<u8>(0x449), 0x13);
        int(&mut c, 0x10, 0x0f00);
        assert_eq!((c.cpu.regs.get_al(), c.cpu.regs.get_ah()), (0x13, 40));
        // Palette: 2 entries from 3000:0010h, read back to 3000:0100h.
        c.memory.bytes[0x30010..0x30016].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        c.cpu.regs.es = 0x3000;
        c.cpu.regs.set_dx(0x10);
        c.cpu.regs.set_bx(0x20);
        c.cpu.regs.set_cx(2);
        int(&mut c, 0x10, 0x1012);
        assert_eq!(state().vga.dac(0x21), [4, 5, 6]);
        c.cpu.regs.set_dx(0x100);
        c.cpu.regs.set_bx(0x20);
        c.cpu.regs.set_cx(2);
        int(&mut c, 0x10, 0x1017);
        assert_eq!(&c.memory.bytes[0x30100..0x30106], &[1, 2, 3, 4, 5, 6]);
        super::super::vga::take_console();
        int(&mut c, 0x10, 0x0e41);
        assert_eq!(super::super::vga::take_console(), b"A");
        c.cpu.regs.set_di(0x200);
        int(&mut c, 0x10, 0x4f00);
        assert_eq!(ax(&c), 0x014f);
        int(&mut c, 0x10, 0x0003);
        int(&mut c, 0x10, 0x0f00);
        assert_eq!((c.cpu.regs.get_al(), c.cpu.regs.get_ah()), (0x03, 80));
    });
}

/// int 16h (RBIL INT 16): 01h peeks (ZF clear, AX the key; ZF set with none), 00h takes it (AH
/// scan code, AL ASCII), 02h the shift flags (0040:0017h).
#[test]
fn real_int16_00_01_02_keyboard() {
    run(|| {
        let mut c = real("int16", &[]);
        int(&mut c, 0x16, 0x0100);
        assert!(zf(&c));
        state().bios_keys.push_back((0x1c, b'\r'));
        int(&mut c, 0x16, 0x0100);
        assert!(!zf(&c));
        assert_eq!(ax(&c), 0x1c0d);
        int(&mut c, 0x16, 0x0000);
        assert_eq!(ax(&c), 0x1c0d);
        int(&mut c, 0x16, 0x0100);
        assert!(zf(&c));
        c.memory.write::<u8>(0x417, 0x03);
        int(&mut c, 0x16, 0x0200);
        assert_eq!(c.cpu.regs.get_al(), 0x03);
    });
}

/// int 1Ah 00h ticks since midnight in CX:DX (RBIL INT 1A/AH=00h), below a day's 1800B0h; int
/// 15h 86h waits CX:DX microseconds, CF clear (RBIL INT 15/AH=86h).
#[test]
fn real_int1a_00_int15_86_clock() {
    run(|| {
        let mut c = real("clock", &[]);
        int(&mut c, 0x1a, 0x0000);
        let t = (c.cpu.regs.get_cx() as u32) << 16 | c.cpu.regs.get_dx() as u32;
        assert!(t < 0x1800b0);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(1000);
        c.cpu.flags.insert(Flags::CF);
        int(&mut c, 0x15, 0x8600);
        assert!(!cf(&c));
    });
}

/// The mouse handler block (3000:0020h): records AX (the events) and CX at 0000:0600h and
/// returns far.
fn mouse_handler(c: &mut Context) -> Cont {
    let (ax, cx) = (c.cpu.regs.get_ax(), c.cpu.regs.get_cx());
    c.memory.write::<u16>(0x600, ax);
    c.memory.write::<u16>(0x602, cx);
    c.retf16(0)
}

/// int 33h (RBIL INT 33): 0000h reset (AX = FFFFh, BX = 3 buttons), 0004h/0003h position,
/// 0009h the cursor's masks from ES:DX, 000Ch the event handler at ES:DX: a press calls it
/// as a real-mode far procedure with AX = the events (bit 1: left pressed), CX the x.
#[test]
fn real_int33_0000_0003_0009_000c_mouse() {
    run(|| {
        let mut c = real_with("int33", &[], &[(0x30020, mouse_handler)]);
        int(&mut c, 0x33, 0x0000);
        assert_eq!((ax(&c), c.cpu.regs.get_bx()), (0xffff, 3));
        c.cpu.regs.set_cx(100);
        c.cpu.regs.set_dx(50);
        int(&mut c, 0x33, 0x0004);
        int(&mut c, 0x33, 0x0003);
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dx()), (100, 50));
        for i in 0..32u32 {
            c.memory
                .write::<u16>(0x40010 + i * 2, 0x1111 * (i as u16 % 15 + 1));
        }
        c.cpu.regs.es = 0x4000;
        c.cpu.regs.set_dx(0x10);
        c.cpu.regs.set_bx(1);
        c.cpu.regs.set_cx(2);
        int(&mut c, 0x33, 0x0009);
        let shape = state().mouse.shape;
        assert_eq!(shape.screen[0], 0x1111);
        assert_eq!(shape.cursor[0], 0x1111 * (16 % 15 + 1));
        assert_eq!(shape.hot, (1, 2));
        c.cpu.regs.es = 0x3000;
        c.cpu.regs.set_dx(0x20);
        c.cpu.regs.set_cx(0x02);
        int(&mut c, 0x33, 0x000c);
        state().mouse.button(0, true);
        super::super::bios::mouse_events(&mut c);
        assert_eq!(c.memory.read::<u16>(0x600), 0x02, "left pressed");
        assert_eq!(c.memory.read::<u16>(0x602), 100);
        assert_eq!(c.cpu.regs.esp, 0xf000, "the stack is back");
    });
}

/// int 2Fh in a real-mode program (RBIL INT 2F): 1686h, 1687h (no DPMI host), 4300h (no XMS
/// driver): registers unchanged.
#[test]
fn real_int2f_1686_1687_4300_not_installed() {
    run(|| {
        let mut c = real("int2f", &[]);
        for f in [0x1686, 0x1687, 0x4300] {
            int(&mut c, 0x2f, f);
            assert_eq!(ax(&c), f);
        }
    });
}

/// The other vectors served (RBIL INT 11, 12, 67, 03, 1B, 1C, 23, 24): 11h the equipment
/// word from 0040:0010h (as the program set it), 12h the KB of conventional memory (640); 67h
/// no EMS driver (registers unchanged); 03h, 1Bh, 1Ch, 23h return at once; 24h AL = 00h
/// (ignore the critical error); 08h-0Fh, 70h-77h the hardware interrupts' BIOS defaults; a
/// vector nothing serves leaves the registers unchanged.
#[test]
fn real_vectors_11_12_67_misc() {
    run(|| {
        let mut c = real("vectors-misc", &[]);
        int(&mut c, 0x11, 0);
        assert_eq!(
            ax(&c),
            0x0023,
            "a floppy, an FPU (issue 1730), colour 80x25"
        );
        c.memory.write::<u16>(0x410, 0x0031);
        int(&mut c, 0x11, 0);
        assert_eq!(ax(&c), 0x0031);
        int(&mut c, 0x12, 0);
        assert_eq!(ax(&c), 640);
        int(&mut c, 0x67, 0x4000);
        assert_eq!(ax(&c), 0x4000, "no EMM: AH nonzero");
        for n in [0x03, 0x1b, 0x1c, 0x23, 0x99] {
            c.cpu.regs.set_bx(0x1234);
            int(&mut c, n, 0x5555);
            assert_eq!((ax(&c), c.cpu.regs.get_bx()), (0x5555, 0x1234));
        }
        int(&mut c, 0x24, 0x0102);
        assert_eq!(c.cpu.regs.get_al(), 0);
        // int 08h by software: the BIOS's timer handler counts a tick; 09h (the keyboard's)
        // does nothing more.
        let t = c.memory.read::<u32>(0x46c);
        int(&mut c, 0x08, 0);
        assert_eq!(c.memory.read::<u32>(0x46c), t + 1);
        int(&mut c, 0x09, 0x1234);
        assert_eq!(ax(&c), 0x1234);
    });
}

/// The block after the `int` (2000:0102h): marks 0000:0610h and stops.
fn after_int(c: &mut Context) -> Cont {
    c.memory.write::<u8>(0x610, 1);
    Cont(Context::return_from_x86, 0)
}

/// The program's int 21h handler (2000:0200h): counts at 0000:0612h, sets CF (to see that the
/// BIOS's service's flags win: 4407h clears it), then chains to the vector it replaced (saved at 0000:0614h) with
/// a far jump.
fn hook21(c: &mut Context) -> Cont {
    let n = c.memory.read::<u8>(0x612);
    c.memory.write::<u8>(0x612, n + 1);
    c.cpu.flags.insert(Flags::CF);
    let (ofs, seg) = (c.memory.read::<u16>(0x614), c.memory.read::<u16>(0x616));
    c.jmpf16(seg, ofs)
}

/// Run continuations until `after_int` marked its byte (at most 10).
fn run_until_after(c: &mut Context, mut k: Cont) {
    for _ in 0..10 {
        if c.memory.read::<u8>(0x610) == 1 {
            return;
        }
        k = k.0(c);
    }
    panic!("never reached the instruction after the int");
}

/// `int n` goes through the IVT: with the BIOS's handler there, the service runs and execution
/// continues after the `int`, the stack untouched. A program that hooked the vector gets an
/// interrupt frame and its handler; chaining to the old vector (the BIOS's handler,
/// F000:FE21h) runs the service, which returns as `retf 2`: to the instruction after the `int`,
/// the frame gone, the service's flags (CF clear from 4407h) standing.
#[test]
fn real_int_through_ivt_and_bios_handler() {
    run(|| {
        let mut c = real_with("ivt", &[], &[(0x20102, after_int), (0x20200, hook21)]);
        c.cpu.regs.set_ax(0x1900);
        let k = crate::int(&mut c, 0x102, 0x21);
        run_until_after(&mut c, k);
        assert_eq!(c.cpu.regs.get_al(), 2);
        assert_eq!(c.cpu.regs.esp, 0xf000);
        // Hook int 21h, keeping the old vector.
        let old = crate::ivt(&mut c.memory)[0x21];
        c.memory.write::<u16>(0x614, old.ofs);
        c.memory.write::<u16>(0x616, old.seg);
        crate::ivt(&mut c.memory)[0x21] = runtime::SegOfs::new(0x2000, 0x200);
        c.memory.write::<u8>(0x610, 0);
        c.cpu.regs.set_ax(0x4407);
        c.cpu.regs.set_bx(1);
        let k = crate::int(&mut c, 0x102, 0x21);
        run_until_after(&mut c, k);
        assert_eq!(c.memory.read::<u8>(0x612), 1, "the program's handler ran");
        assert_eq!(c.cpu.regs.get_al(), 0xff, "then the BIOS's service");
        assert!(!cf(&c), "the service's flags");
        assert_eq!(c.cpu.regs.esp, 0xf000, "the frame is gone");
        assert_eq!(c.cpu.regs.cs, 0x2000);
    });
}

/// The program's keyboard interrupt handler (1000:0300h): reads port 60h into 0000:0620h,
/// acknowledges the PIC, irets.
fn kbd_handler(c: &mut Context) -> Cont {
    let b = crate::in_(c, 0x60);
    c.memory.write::<u8>(0x620, b);
    crate::out(c, 0x20, 0x20);
    c.iret16()
}

/// Hardware interrupts in a real-mode program (the shared PIC and PIT, flat/hw.rs) go to the
/// IVT: IRQ1 (a key) calls the program's int 09h handler with an interrupt frame, which reads
/// the scancode from port 60h; IRQ0 at the BIOS's handler counts the tick at 0040:006Ch. A
/// masked IRQ isn't delivered.
#[test]
fn real_irq_through_ivt() {
    run(|| {
        let mut c = real_with("irq", &[], &[(0x10300, kbd_handler)]);
        crate::ivt(&mut c.memory)[9] = runtime::SegOfs::new(0x1000, 0x300);
        crate::out(&mut c, 0x21, 0xff); // everything masked
        state().hw.kbd_queue.push_back(0x1e);
        super::super::deliver_pending(&mut c);
        assert_eq!(c.memory.read::<u8>(0x620), 0, "masked");
        crate::out(&mut c, 0x21, 0xfd); // IRQ1 only
        super::super::deliver_pending(&mut c);
        assert_eq!(c.memory.read::<u8>(0x620), 0x1e);
        assert_eq!(c.cpu.regs.esp, 0xf000);
        assert_eq!(c.cpu.regs.cs, 0x2000);
        // The timer at the BIOS's handler: ticks counted.
        crate::out(&mut c, 0x43, 0x34);
        crate::out(&mut c, 0x40, 0x00);
        crate::out(&mut c, 0x40, 0x01); // 256: ~4.7 kHz
        crate::out(&mut c, 0x21, 0xfe);
        let before = c.memory.read::<u32>(0x46c);
        std::thread::sleep(std::time::Duration::from_millis(5));
        super::super::deliver_pending(&mut c);
        assert!(c.memory.read::<u32>(0x46c) > before);
    });
}

/// Port I/O from a real-mode program reaches the shared machine (flat/hw.rs; ports.rs checks
/// each device): the PIC's mask (21h), the VGA's DAC (3C8h/3C9h write, 3C7h/3C9h read) and its
/// sequencer through a word write (3C4h: index in AL, data in AH), the Sound Blaster's DSP reset
/// (226h, then 22Eh/22Ah: AAh), the OPL's status (388h), the game port (201h: no joystick,
/// FFh); a port nothing answers reads FFh (logged).
#[test]
fn real_ports_shared_machine() {
    run(|| {
        let mut c = real("ports", &[]);
        crate::out(&mut c, 0x21, 0xb8);
        assert_eq!(crate::in_(&mut c, 0x21), 0xb8);
        crate::out(&mut c, 0x3c8, 7);
        for v in [10, 20, 30] {
            crate::out(&mut c, 0x3c9, v);
        }
        crate::out(&mut c, 0x3c7, 7);
        let rgb: Vec<u8> = (0..3).map(|_| crate::in_(&mut c, 0x3c9)).collect();
        assert_eq!(rgb, [10, 20, 30]);
        crate::out16(&mut c, 0x3c4, 0x0f02);
        assert_eq!(state().vga.seq[2], 0x0f);
        assert_eq!(crate::in16(&mut c, 0x3c4) & 0xff, 0x02);
        crate::out(&mut c, 0x226, 1);
        crate::out(&mut c, 0x226, 0);
        assert!(crate::in_(&mut c, 0x22e) & 0x80 != 0);
        assert_eq!(crate::in_(&mut c, 0x22a), 0xaa);
        let _ = crate::in_(&mut c, 0x388);
        assert_eq!(crate::in_(&mut c, 0x201), 0xff);
        assert_eq!(crate::in_(&mut c, 0x2a0), 0xff);
        crate::out(&mut c, 0x2a0, 0x12);
    });
}

/// Files supplied by the embedding program (crate::set_read_file, sbaitso's BLASTER.DRV) are
/// all the files there are, read-only: 3Dh opens one (3Fh reads it, 42h seeks), a name it
/// doesn't supply is 02h, opening one for writing or creating one 05h; 4B03h loads from them.
#[test]
fn real_supplied_files() {
    run(|| {
        let mut c = real("supplied", &[("HOST.TXT", b"host")]);
        crate::set_read_file(|name| match name {
            "BLASTER.DRV" => Some(b"drv!".to_vec()),
            _ => None,
        });
        name(&mut c, "BLASTER.DRV");
        call(&mut c, 0x3d00);
        assert!(!cf(&c));
        let h = ax(&c);
        c.cpu.regs.set_bx(h);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(0);
        call(&mut c, 0x4202);
        assert_eq!(ax(&c), 4, "its size");
        c.cpu.regs.set_bx(h);
        c.cpu.regs.set_dx(0);
        call(&mut c, 0x4200);
        c.cpu.regs.set_bx(h);
        c.cpu.regs.set_cx(10);
        c.cpu.regs.ds = 0x3000;
        c.cpu.regs.set_dx(0);
        call(&mut c, 0x3f00);
        assert_eq!(ax(&c), 4);
        assert_eq!(&c.memory.bytes[0x30000..0x30004], b"drv!");
        c.cpu.regs.set_bx(h);
        c.cpu.regs.set_cx(1);
        call(&mut c, 0x4000);
        assert!(cf(&c), "read-only");
        name(&mut c, "HOST.TXT");
        call(&mut c, 0x3d00);
        assert!(cf(&c));
        assert_eq!(ax(&c), 2, "only the supplied files");
        name(&mut c, "BLASTER.DRV");
        call(&mut c, 0x3d02);
        assert_eq!((cf(&c), ax(&c)), (true, 5));
        call(&mut c, 0x3c00);
        assert_eq!((cf(&c), ax(&c)), (true, 5));
        c.memory.write::<u16>(0x31000, 0x4000);
        c.memory.write::<u16>(0x31002, 0);
        c.cpu.regs.es = 0x3100;
        c.cpu.regs.set_bx(0);
        call(&mut c, 0x4b03);
        assert!(!cf(&c));
        assert_eq!(&c.memory.bytes[0x40000..0x40004], b"drv!");
    });
}

// The DOS memory arena (clean-room redo, issue 698): TESTS.md T1-T4, from SPEC.md §1 (RBIL INT
// 21/AH=48h, 49h, 4Ah, 52h's Table 01628).

/// The PSP of the arena cases (TESTS.md).
const APSP: u16 = 0x2100;

/// One memory control block: its segment, type byte, owner and size.
type Mcb = (u16, u8, u16, u16);

/// TESTS.md's "Arena A": its first MCB is 3000h.
const ARENA_A: [Mcb; 6] = [
    (0x3000, b'M', 0x2100, 0x0020),
    (0x3021, b'M', 0x0000, 0x0008),
    (0x302a, b'M', 0x0000, 0x0005),
    (0x3030, b'M', 0x2100, 0x0040),
    (0x3071, b'M', 0x0000, 0x0100),
    (0x3172, b'Z', 0x2100, 0x0010),
];

fn put_mcb(c: &mut Context, (seg, typ, owner, size): Mcb) {
    let a = seg as usize * 16;
    c.memory.bytes[a] = typ;
    c.memory.bytes[a + 1..a + 3].copy_from_slice(&owner.to_le_bytes());
    c.memory.bytes[a + 3..a + 5].copy_from_slice(&size.to_le_bytes());
}

/// MCB(seg) = (type, owner, size).
fn get_mcb(c: &Context, seg: u16) -> (u8, u16, u16) {
    let a = seg as usize * 16;
    let m = &c.memory.bytes[a..a + 5];
    (
        m[0],
        u16::from_le_bytes([m[1], m[2]]),
        u16::from_le_bytes([m[3], m[4]]),
    )
}

/// A real-mode machine whose current PSP is 2100h and whose chain is `mcbs`, written straight
/// into memory, starting at the first one's segment.
fn arena(name: &str, mcbs: &[Mcb]) -> Context {
    let mut c = real(&format!("arena-{name}"), &[]);
    {
        let mut st = crate::state();
        st.psp_segment = APSP;
        st.first_mcb = mcbs[0].0;
    }
    for &m in mcbs {
        put_mcb(&mut c, m);
    }
    c
}

fn arena_a(name: &str) -> Context {
    arena(name, &ARENA_A)
}

/// Every MCB of Arena A except those at `except` is as it was.
fn arena_a_kept(c: &Context, except: &[u16]) {
    for &(seg, typ, owner, size) in &ARENA_A {
        if !except.contains(&seg) {
            assert_eq!(get_mcb(c, seg), (typ, owner, size), "MCB({seg:04x})");
        }
    }
}

/// No MCB in `c`'s Arena A memory is owned by the PSP besides Arena A's own.
fn no_new_psp_block(c: &Context) {
    let mut seg = 0x3000u16;
    loop {
        let (typ, owner, size) = get_mcb(c, seg);
        let orig = ARENA_A.iter().find(|m| m.0 == seg);
        if owner == APSP {
            assert!(
                orig.is_some_and(|m| m.2 == APSP),
                "a new PSP block at {seg:04x}"
            );
        }
        if typ == b'Z' {
            break;
        }
        seg = seg + size + 1;
    }
}

/// 48h with BX = `bx`.
fn alloc48(c: &mut Context, bx: u16) {
    c.cpu.regs.set_bx(bx);
    call(c, 0x4800);
}

fn free49(c: &mut Context, es: u16) {
    c.cpu.regs.es = es;
    call(c, 0x4900);
}

fn resize4a(c: &mut Context, es: u16, bx: u16) {
    c.cpu.regs.es = es;
    c.cpu.regs.set_bx(bx);
    call(c, 0x4a00);
}

fn bx(c: &Context) -> u16 {
    c.cpu.regs.get_bx()
}

fn dummy_entry(_: &mut Context) -> Cont {
    Cont(dummy_entry, 0)
}

/// TESTS.md T1.1, T1.2, T1.3: the loader (`load`'s body) makes the environment an 'M' block
/// owned by the PSP that reaches the program's 'Z' block, and starts the chain at it; 49h frees
/// it with ES = PSP:2Ch, and 48h then reuses it first.
#[test]
fn real_arena_t1_1_to_t1_3_load_environment_block() {
    run(|| {
        let exe = EXEData {
            image_base: (APSP as u32) << 4,
            resources: 0..0,
            blocks: runtime::CodeMap::EMPTY,
            funcs: runtime::CodeMap::EMPTY,
            init: |_, _, _| {},
            entry_point: Cont(dummy_entry, 0),
        };
        let mut c = crate::load_image(&exe, None);
        let p = crate::state().psp_segment;
        assert_eq!(p, APSP);
        let e = c.memory.read::<u16>((p as u32) * 16 + 0x2c);
        let size = (p - 1) - e;
        // T1.1.
        assert_eq!(get_mcb(&c, e - 1), (b'M', p, size));
        let prog = get_mcb(&c, p - 1);
        assert_eq!((prog.0, prog.1), (b'Z', p));
        assert_eq!(crate::state().first_mcb, e - 1);
        // The environment's bytes (up to the program name's NUL) fit in the block.
        let env = &c.memory.bytes[e as usize * 16..];
        let len = env.windows(2).position(|w| w == [0, 0]).unwrap() + 2;
        assert!(size as usize * 16 >= len);
        // T1.2.
        c.cpu.regs.ss = 0x0900;
        c.cpu.regs.esp = 0xf000;
        free49(&mut c, e);
        assert!(!cf(&c));
        assert_eq!(get_mcb(&c, e - 1).1, 0);
        assert_eq!(get_mcb(&c, p - 1), prog);
        // T1.3.
        assert!(size > 0x11);
        alloc48(&mut c, 0x10);
        assert!(!cf(&c));
        assert_eq!(ax(&c), e);
        assert_eq!(get_mcb(&c, e - 1), (b'M', p, 0x10));
        assert_eq!(get_mcb(&c, e + 0x10), (b'M', 0, size - 0x11));
    });
}

/// TESTS.md T1.4: with PSP:2Ch = 0 there is no environment block: the chain starts at the
/// program's MCB, and 49h with ES = 0 is 09h.
#[test]
fn real_arena_t1_4_no_environment_block() {
    run(|| {
        let mut c = real("arena-t1-4", &[]);
        c.memory.write::<u16>((APSP as u32) * 16 + 0x2c, 0);
        let first = crate::dosapi::mcb::setup(&mut c.memory, APSP, 0, 0x80);
        assert_eq!(first, APSP - 1);
        {
            let mut st = crate::state();
            st.psp_segment = APSP;
            st.first_mcb = first;
        }
        free49(&mut c, 0);
        assert!(cf(&c));
        assert_eq!(ax(&c), 9);
        // An environment larger than the room below the PSP: no block either.
        let first = crate::dosapi::mcb::setup(&mut c.memory, APSP, APSP - 2, 0x40);
        assert_eq!(first, APSP - 1);
    });
}

/// TESTS.md T2.1: the two free blocks at 3021h/302Ah are joined and taken whole.
#[test]
fn real_arena_t2_1_alloc_joined_whole() {
    run(|| {
        let mut c = arena_a("t2-1");
        alloc48(&mut c, 0x0e);
        assert!(!cf(&c));
        assert_eq!(ax(&c), 0x3022);
        assert_eq!(get_mcb(&c, 0x3021), (b'M', APSP, 0x0e));
        arena_a_kept(&c, &[0x3021, 0x302a]);
    });
}

/// TESTS.md T2.2: first fit past a block too small (joined during the scan), then a split.
#[test]
fn real_arena_t2_2_alloc_first_fit_split() {
    run(|| {
        let mut c = arena_a("t2-2");
        alloc48(&mut c, 0x0f);
        assert!(!cf(&c));
        assert_eq!(ax(&c), 0x3072);
        assert_eq!(get_mcb(&c, 0x3021), (b'M', 0, 0x0e));
        assert_eq!(get_mcb(&c, 0x3071), (b'M', APSP, 0x0f));
        assert_eq!(get_mcb(&c, 0x3081), (b'M', 0, 0xf0));
    });
}

/// TESTS.md T2.3: nothing large enough: 08h, BX = the largest free block.
#[test]
fn real_arena_t2_3_alloc_too_large() {
    run(|| {
        let mut c = arena_a("t2-3");
        alloc48(&mut c, 0x101);
        assert!(cf(&c));
        assert_eq!(ax(&c), 8);
        assert_eq!(bx(&c), 0x100);
        no_new_psp_block(&c);
    });
}

/// TESTS.md T2.4: one paragraph left over becomes a free MCB of size 0.
#[test]
fn real_arena_t2_4_alloc_one_paragraph_left() {
    run(|| {
        let mut c = arena_a("t2-4");
        alloc48(&mut c, 0x0d);
        assert!(!cf(&c));
        assert_eq!(ax(&c), 0x3022);
        assert_eq!(get_mcb(&c, 0x3021), (b'M', APSP, 0x0d));
        assert_eq!(get_mcb(&c, 0x302f), (b'M', 0, 0));
        arena_a_kept(&c, &[0x3021, 0x302a]);
    });
}

/// TESTS.md T2.5: BX = 0 gives a block of size 0.
#[test]
fn real_arena_t2_5_alloc_zero() {
    run(|| {
        let mut c = arena_a("t2-5");
        alloc48(&mut c, 0);
        assert!(!cf(&c));
        assert_eq!(ax(&c), 0x3022);
        assert_eq!(get_mcb(&c, 0x3021), (b'M', APSP, 0));
        assert_eq!(get_mcb(&c, 0x3022), (b'M', 0, 0x0d));
    });
}

/// TESTS.md T2.6: a damaged MCB on the way: 07h.
#[test]
fn real_arena_t2_6_alloc_damaged() {
    run(|| {
        let mut c = arena_a("t2-6");
        c.memory.bytes[0x30300] = 0;
        alloc48(&mut c, 0x50);
        assert!(cf(&c));
        assert_eq!(ax(&c), 7);
    });
}

/// TESTS.md T2.7: a successor past FFFFh is damage (07h), without a fault.
#[test]
fn real_arena_t2_7_alloc_successor_past_ffff() {
    run(|| {
        let mut c = arena("t2-7", &[(0xf000, b'M', APSP, 0x0fff)]);
        alloc48(&mut c, 1);
        assert!(cf(&c));
        assert_eq!(ax(&c), 7);
    });
}

/// TESTS.md T2.8: splitting the last block: the rest is the new 'Z'.
#[test]
fn real_arena_t2_8_alloc_split_last() {
    run(|| {
        let mut c = arena("t2-8", &[(0x4000, b'Z', 0, 0x80)]);
        alloc48(&mut c, 0x20);
        assert!(!cf(&c));
        assert_eq!(ax(&c), 0x4001);
        assert_eq!(get_mcb(&c, 0x4000), (b'M', APSP, 0x20));
        assert_eq!(get_mcb(&c, 0x4021), (b'Z', 0, 0x5f));
    });
}

/// TESTS.md T2.9: nothing free: 08h, BX = 0.
#[test]
fn real_arena_t2_9_alloc_nothing_free() {
    run(|| {
        let mut c = arena("t2-9", &[(0x4000, b'Z', APSP, 0x80)]);
        alloc48(&mut c, 1);
        assert!(cf(&c));
        assert_eq!(ax(&c), 8);
        assert_eq!(bx(&c), 0);
        assert_eq!(get_mcb(&c, 0x4000), (b'Z', APSP, 0x80));
    });
}

/// TESTS.md T3.1: 49h frees without joining the free block after it.
#[test]
fn real_arena_t3_1_free_no_join() {
    run(|| {
        let mut c = arena_a("t3-1");
        free49(&mut c, 0x3031);
        assert!(!cf(&c));
        assert_eq!(get_mcb(&c, 0x3030), (b'M', 0, 0x40));
        assert_eq!(get_mcb(&c, 0x3071), (b'M', 0, 0x100));
        arena_a_kept(&c, &[0x3030]);
    });
}

/// TESTS.md T3.2: no MCB at ES - 1: 09h.
#[test]
fn real_arena_t3_2_free_not_a_block() {
    run(|| {
        let mut c = arena_a("t3-2");
        free49(&mut c, 0x3025);
        assert!(cf(&c));
        assert_eq!(ax(&c), 9);
        arena_a_kept(&c, &[]);
    });
}

/// TESTS.md T3.3: a block already free: 09h, left as it is.
#[test]
fn real_arena_t3_3_free_already_free() {
    run(|| {
        let mut c = arena_a("t3-3");
        free49(&mut c, 0x3022);
        assert!(cf(&c));
        assert_eq!(ax(&c), 9);
        arena_a_kept(&c, &[]);
    });
}

/// TESTS.md T3.4: 49h checks only its own MCB: damage elsewhere isn't 07h.
#[test]
fn real_arena_t3_4_free_ignores_damage_elsewhere() {
    run(|| {
        let mut c = arena_a("t3-4");
        c.memory.bytes[0x31720] = 0;
        free49(&mut c, 0x3031);
        assert!(!cf(&c));
        assert_eq!(get_mcb(&c, 0x3030).1, 0);
    });
}

/// TESTS.md T4.1: shrinking: the remainder joins the free block after it.
#[test]
fn real_arena_t4_1_shrink_joins_remainder() {
    run(|| {
        let mut c = arena_a("t4-1");
        resize4a(&mut c, 0x3031, 0x10);
        assert!(!cf(&c));
        assert_eq!(get_mcb(&c, 0x3030), (b'M', APSP, 0x10));
        assert_eq!(get_mcb(&c, 0x3041), (b'M', 0, 0x130));
        assert_eq!(get_mcb(&c, 0x3172), (b'Z', APSP, 0x10));
    });
}

/// TESTS.md T4.2: growing into the free neighbour; its rest stays free.
#[test]
fn real_arena_t4_2_grow_into_neighbour() {
    run(|| {
        let mut c = arena_a("t4-2");
        resize4a(&mut c, 0x3031, 0x80);
        assert!(!cf(&c));
        assert_eq!(get_mcb(&c, 0x3030), (b'M', APSP, 0x80));
        assert_eq!(get_mcb(&c, 0x30b1), (b'M', 0, 0xc0));
    });
}

/// TESTS.md T4.3: too large: 08h, BX = the most, and the block already that size.
#[test]
fn real_arena_t4_3_grow_too_large_takes_most() {
    run(|| {
        let mut c = arena_a("t4-3");
        resize4a(&mut c, 0x3031, 0x150);
        assert!(cf(&c));
        assert_eq!(ax(&c), 8);
        assert_eq!(bx(&c), 0x141);
        assert_eq!(get_mcb(&c, 0x3030), (b'M', APSP, 0x141));
        assert_eq!(0x3030 + 0x141 + 1, 0x3172);
        assert_eq!(get_mcb(&c, 0x3172), (b'Z', APSP, 0x10));
    });
}

/// TESTS.md T4.4: growing into two free blocks joined, taking them whole.
#[test]
fn real_arena_t4_4_grow_into_joined_neighbours() {
    run(|| {
        let mut c = arena_a("t4-4");
        resize4a(&mut c, 0x3001, 0x2f);
        assert!(!cf(&c));
        assert_eq!(get_mcb(&c, 0x3000), (b'M', APSP, 0x2f));
        assert_eq!(get_mcb(&c, 0x3030), (b'M', APSP, 0x40));
    });
}

/// TESTS.md T4.5: the last block has no neighbour: 08h, BX = its size, unchanged.
#[test]
fn real_arena_t4_5_grow_last_block() {
    run(|| {
        let mut c = arena_a("t4-5");
        resize4a(&mut c, 0x3173, 0x11);
        assert!(cf(&c));
        assert_eq!(ax(&c), 8);
        assert_eq!(bx(&c), 0x10);
        arena_a_kept(&c, &[]);
    });
}

/// TESTS.md T4.6: a used neighbour: 08h, BX = its own size, unchanged.
#[test]
fn real_arena_t4_6_grow_into_used() {
    run(|| {
        let mut c = arena_a("t4-6");
        put_mcb(&mut c, (0x3021, b'M', 0x2200, 0x0008));
        resize4a(&mut c, 0x3001, 0x21);
        assert!(cf(&c));
        assert_eq!(ax(&c), 8);
        assert_eq!(bx(&c), 0x20);
        assert_eq!(get_mcb(&c, 0x3000), (b'M', APSP, 0x20));
        assert_eq!(get_mcb(&c, 0x3021), (b'M', 0x2200, 0x08));
        arena_a_kept(&c, &[0x3021]);
    });
}

/// TESTS.md T4.7: no MCB at ES - 1: 09h.
#[test]
fn real_arena_t4_7_resize_not_a_block() {
    run(|| {
        let mut c = arena_a("t4-7");
        resize4a(&mut c, 0x3025, 0x10);
        assert!(cf(&c));
        assert_eq!(ax(&c), 9);
        arena_a_kept(&c, &[]);
    });
}

/// TESTS.md T4.8: too large, the neighbour the last block: the block takes it whole and
/// becomes 'Z'.
#[test]
fn real_arena_t4_8_grow_takes_last_neighbour() {
    run(|| {
        let mut c = arena(
            "t4-8",
            &[(0x5000, b'M', APSP, 0x10), (0x5011, b'Z', 0, 0x20)],
        );
        resize4a(&mut c, 0x5001, 0x40);
        assert!(cf(&c));
        assert_eq!(ax(&c), 8);
        assert_eq!(bx(&c), 0x31);
        assert_eq!(get_mcb(&c, 0x5000), (b'Z', APSP, 0x31));
    });
}

/// TESTS.md T4.9: a damaged neighbour: 07h, the block unchanged.
#[test]
fn real_arena_t4_9_resize_damaged_neighbour() {
    run(|| {
        let mut c = arena("t4-9", &[(0x5000, b'M', APSP, 0x10)]);
        c.memory.bytes[0x50110] = 0;
        resize4a(&mut c, 0x5001, 0x11);
        assert!(cf(&c));
        assert_eq!(ax(&c), 7);
        assert_eq!(get_mcb(&c, 0x5000), (b'M', APSP, 0x10));
    });
}

/// TESTS.md T4.10: a neighbour past FFFFh: 07h, without a fault.
#[test]
fn real_arena_t4_10_resize_neighbour_past_ffff() {
    run(|| {
        let mut c = arena("t4-10", &[(0x6000, b'M', APSP, 0xfff0)]);
        resize4a(&mut c, 0x6001, 0xfff1);
        assert!(cf(&c));
        assert_eq!(ax(&c), 7);
        assert_eq!(get_mcb(&c, 0x6000), (b'M', APSP, 0xfff0));
    });
}

/// TESTS.md T4.11: the same size: nothing changes.
#[test]
fn real_arena_t4_11_resize_same_size() {
    run(|| {
        let mut c = arena_a("t4-11");
        resize4a(&mut c, 0x3031, 0x40);
        assert!(!cf(&c));
        arena_a_kept(&c, &[]);
    });
}

/// TESTS.md T4.12: shrink, then grow back over the joined free block, to the last block.
#[test]
fn real_arena_t4_12_shrink_then_grow() {
    run(|| {
        let mut c = arena_a("t4-12");
        resize4a(&mut c, 0x3031, 0x10);
        assert!(!cf(&c));
        assert_eq!(get_mcb(&c, 0x3030), (b'M', APSP, 0x10));
        assert_eq!(get_mcb(&c, 0x3041), (b'M', 0, 0x130));
        resize4a(&mut c, 0x3031, 0x141);
        assert!(!cf(&c));
        assert_eq!(get_mcb(&c, 0x3030), (b'M', APSP, 0x141));
        assert_eq!(get_mcb(&c, 0x3172), (b'Z', APSP, 0x10));
    });
}
