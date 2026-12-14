//! int 21h (DOS) as DOS/4GW extends it: 32-bit registers and flat pointers (ds:edx, es:edi),
//! ECX byte counts. Reference: Ralf Brown's Interrupt List (RBIL), INT 21, per function; the
//! DOS/4GW extensions as the Watcom C library uses them (int386 with full registers).

use super::*;
use crate::flat::int21::int21;
use crate::flat::{SEL_CODE, SEL_PSP, vga};

/// Call int 21h with eax, and the other registers as set.
fn call(c: &mut Context, eax: u32) {
    c.cpu.regs.eax = eax;
    int21(c);
}

/// Create (3Ch) `name` (at linear 0x2000) with attributes 0: the handle.
fn create(c: &mut Context, name: &str) -> u16 {
    put_str(c, 0x2000, name);
    c.cpu.regs.ecx = 0;
    c.cpu.regs.edx = 0x2000;
    call(c, 0x3c00);
    assert!(!cf(c), "create {name}: error {:#x}", c.cpu.regs.get_ax());
    c.cpu.regs.get_ax()
}

/// Open (3Dh) `name` with access mode `mode`: the handle, or the DOS error.
fn open(c: &mut Context, name: &str, mode: u8) -> Result<u16, u16> {
    put_str(c, 0x2000, name);
    c.cpu.regs.edx = 0x2000;
    call(c, 0x3d00 | mode as u32);
    if cf(c) {
        Err(c.cpu.regs.get_ax())
    } else {
        Ok(c.cpu.regs.get_ax())
    }
}

/// Write (40h) `data` (staged at 0x3000) to handle `h`: CF and eax.
fn write(c: &mut Context, h: u16, data: &[u8]) -> (bool, u32) {
    c.memory.bytes[0x3000..0x3000 + data.len()].copy_from_slice(data);
    c.cpu.regs.set_bx(h);
    c.cpu.regs.ecx = data.len() as u32;
    c.cpu.regs.edx = 0x3000;
    call(c, 0x4000);
    (cf(c), c.cpu.regs.eax)
}

/// Read (3Fh) up to `n` bytes from handle `h` to 0x4000: the bytes read.
fn read(c: &mut Context, h: u16, n: u32) -> Vec<u8> {
    c.cpu.regs.set_bx(h);
    c.cpu.regs.ecx = n;
    c.cpu.regs.edx = 0x4000;
    call(c, 0x3f00);
    assert!(!cf(c), "read: error {:#x}", c.cpu.regs.get_ax());
    let got = c.cpu.regs.eax as usize;
    assert!(got <= n as usize);
    c.memory.bytes[0x4000..0x4000 + got].to_vec()
}

/// Seek (42h) handle `h`: origin, offset -> CF and DX:AX.
fn seek(c: &mut Context, h: u16, origin: u8, offset: i32) -> (bool, u32) {
    c.cpu.regs.set_bx(h);
    c.cpu.regs.set_cx((offset as u32 >> 16) as u16);
    c.cpu.regs.set_dx(offset as u16);
    call(c, 0x4200 | origin as u32);
    let pos = (c.cpu.regs.get_dx() as u32) << 16 | c.cpu.regs.get_ax() as u32;
    (cf(c), pos)
}

fn close(c: &mut Context, h: u16) -> bool {
    c.cpu.regs.set_bx(h);
    call(c, 0x3e00);
    !cf(c)
}

/// 3Ch create, 40h write, 42h seek, 3Fh read, 3Eh close, 3Dh open (RBIL INT 21/AH=3Ch, 3Dh,
/// 3Eh, 3Fh, 40h, 42h): a file's bytes go out and come back; DX:AX is the new position from
/// the start for each origin; reads at the end return 0 bytes with CF clear; a closed handle
/// is invalid (error 06h).
#[test]
fn int21_3c_3d_3e_3f_40_42_file_io() {
    run(|| {
        let dir = drive_c("fileio");
        let mut c = ctx();
        let h = create(&mut c, "test.dat");
        assert!(h >= 5, "handles 0-4 are the standard devices");
        // Created files get upper-case names (files.rs), in C:\ (the test's directory).
        assert!(dir.join("TEST.DAT").exists());
        assert_eq!(write(&mut c, h, b"Hello, DOS!"), (false, 11));
        // 42h origin 1 (current), 0: the position after the write.
        assert_eq!(seek(&mut c, h, 1, 0), (false, 11));
        // Origin 0 (start).
        assert_eq!(seek(&mut c, h, 0, 7), (false, 7));
        assert_eq!(read(&mut c, h, 100), b"DOS!");
        // At the end: 0 bytes, not an error.
        assert_eq!(read(&mut c, h, 100), b"");
        // Origin 2 (end), -4.
        assert_eq!(seek(&mut c, h, 2, -4), (false, 7));
        assert_eq!(read(&mut c, h, 2), b"DO");
        // Origin 1, -9: back to 0.
        assert_eq!(seek(&mut c, h, 1, -9), (false, 0));
        assert_eq!(read(&mut c, h, 5), b"Hello");
        // A position past 64 KB comes back in DX.
        assert_eq!(seek(&mut c, h, 0, 0x12345), (false, 0x12345));
        assert!(close(&mut c, h));
        // Closed: 3Eh and 3Fh fail with 06h, invalid handle.
        assert!(!close(&mut c, h));
        assert_eq!(c.cpu.regs.get_ax(), 6);
        c.cpu.regs.set_bx(h);
        c.cpu.regs.ecx = 1;
        c.cpu.regs.edx = 0x4000;
        call(&mut c, 0x3f00);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 6);
        assert_eq!(std::fs::read(dir.join("TEST.DAT")).unwrap(), b"Hello, DOS!");

        // 3Dh: names match case-insensitively; read-only access (al = 0) can't write.
        let h = open(&mut c, "Test.Dat", 0).expect("open");
        assert_eq!(read(&mut c, h, 5), b"Hello");
        let (failed, _) = write(&mut c, h, b"x");
        assert!(failed, "a write to a read-only handle succeeded");
        assert!(close(&mut c, h));
        // Read/write access (al = 2): the write lands in place.
        let h = open(&mut c, "TEST.DAT", 2).expect("open");
        assert_eq!(seek(&mut c, h, 0, 7), (false, 7));
        assert_eq!(write(&mut c, h, b"dos"), (false, 3));
        assert!(close(&mut c, h));
        assert_eq!(std::fs::read(dir.join("TEST.DAT")).unwrap(), b"Hello, dos!");
        // 3Dh of a file that isn't there: 02h, file not found.
        assert_eq!(open(&mut c, "NONE.DAT", 0), Err(2));
        // 3Ch truncates an existing file.
        let h = create(&mut c, "TEST.DAT");
        assert!(close(&mut c, h));
        assert_eq!(std::fs::read(dir.join("TEST.DAT")).unwrap(), b"");
    });
}

/// 42h with an origin other than 0-2: error 01h, invalid function (RBIL INT 21/AH=42h).
/// 42h, 3Fh and 40h on a handle never opened: 06h.
#[test]
fn int21_42_errors() {
    run(|| {
        drive_c("seekerr");
        let mut c = ctx();
        let h = create(&mut c, "A.DAT");
        let (failed, _) = seek(&mut c, h, 3, 0);
        assert!(failed);
        assert_eq!(c.cpu.regs.get_ax(), 1);
        assert_eq!(seek(&mut c, 40, 0, 0).0, true);
        assert_eq!(c.cpu.regs.get_ax(), 6);
        assert_eq!(write(&mut c, 40, b"x").0, true);
        assert_eq!(c.cpu.regs.get_ax(), 6);
    });
}

/// 40h to handle 1 (stdout) and 2 (stderr) is console output: AX = the bytes written.
#[test]
fn int21_40_stdout() {
    run(|| {
        let mut c = ctx();
        vga::take_console();
        assert_eq!(write(&mut c, 1, b"to stdout"), (false, 9));
        assert_eq!(vga::take_console(), b"to stdout");
        assert_eq!(write(&mut c, 2, b"err"), (false, 3));
        assert_eq!(vga::take_console(), b"err");
    });
}

/// 41h delete (RBIL INT 21/AH=41h): the file goes; deleting it again is 02h, file not found.
#[test]
fn int21_41_delete() {
    run(|| {
        let dir = drive_c("delete");
        let mut c = ctx();
        let h = create(&mut c, "GONE.TMP");
        assert!(close(&mut c, h));
        put_str(&mut c, 0x2000, "gone.tmp");
        c.cpu.regs.edx = 0x2000;
        call(&mut c, 0x4100);
        assert!(!cf(&c));
        assert!(!dir.join("GONE.TMP").exists());
        call(&mut c, 0x4100);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 2);
    });
}

/// 44h 00h, get device information (RBIL INT 21/AX=4400h): DX bit 7 set for a character
/// device (with bit 0 for the console's input, bit 1 its output), clear for a disk file,
/// whose bits 5-0 are the drive (0 = A:, 2 = C:); an unopened handle is 06h.
#[test]
fn int21_4400_device_info() {
    run(|| {
        drive_c("ioctl");
        let mut c = ctx();
        for h in [0u16, 1, 2] {
            c.cpu.regs.set_bx(h);
            call(&mut c, 0x4400);
            assert!(!cf(&c));
            let dx = c.cpu.regs.get_dx();
            assert_ne!(dx & 0x80, 0, "handle {h}: a character device");
            assert_eq!(dx & 3, 3, "handle {h}: the console (stdin and stdout bits)");
        }
        let h = create(&mut c, "F.DAT");
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x4400);
        assert!(!cf(&c));
        let dx = c.cpu.regs.get_dx();
        assert_eq!(dx & 0x80, 0, "a file");
        assert_eq!(dx & 0x3f, 2, "on C:");
        c.cpu.regs.set_bx(40);
        call(&mut c, 0x4400);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 6);
    });
}

/// 48h allocate, 4Ah resize, 49h free, under DOS/4GW (RBIL INT 21/AH=48h, 49h, 4Ah; DOS/4GW:
/// EBX paragraphs, the block a selector in AX): the selector's base is the block, which is
/// zeroed; blocks don't overlap; a request too large fails with 08h and EBX = the largest
/// available; freeing twice fails with 09h; 4Ah of the program's own block (the PSP) succeeds.
#[test]
fn int21_48_49_4a_memory() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.ebx = 0x100; // 4 KB
        call(&mut c, 0x4800);
        assert!(!cf(&c));
        let a = c.cpu.regs.get_ax();
        let base_a = runtime::dos::seg_base_of(a);
        c.memory.bytes[base_a as usize..][..0x1000].fill(0xaa);
        c.cpu.regs.ebx = 0x100;
        call(&mut c, 0x4800);
        assert!(!cf(&c));
        let b = c.cpu.regs.get_ax();
        assert_ne!(a, b);
        let base_b = runtime::dos::seg_base_of(b);
        assert!(
            base_b >= base_a + 0x1000 || base_b + 0x1000 <= base_a,
            "blocks overlap"
        );
        assert!(
            c.memory.bytes[base_b as usize..][..0x1000]
                .iter()
                .all(|&x| x == 0)
        );
        // Too large: 08h, EBX = the most there is (in paragraphs), which then succeeds.
        c.cpu.regs.ebx = 0x0fff_ffff;
        call(&mut c, 0x4800);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 8);
        let most = c.cpu.regs.ebx;
        assert!(most > 0 && most < 0x0fff_ffff);
        // 4Ah: shrink a block in place.
        c.set_sreg(0, b);
        c.cpu.regs.ebx = 0x80;
        call(&mut c, 0x4a00);
        assert!(!cf(&c));
        // 49h frees a; again: 09h, invalid memory block.
        c.set_sreg(0, a);
        call(&mut c, 0x4900);
        assert!(!cf(&c));
        c.set_sreg(0, a);
        call(&mut c, 0x4900);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 9);
        // 4Ah of the program's block (es = the PSP): Watcom's startup shrinks it.
        c.set_sreg(0, SEL_PSP);
        c.cpu.regs.ebx = 0x1000;
        call(&mut c, 0x4a00);
        assert!(!cf(&c));
        c.set_sreg(0, SEL_DATA);
    });
}

/// 4Ah of the program's flat block (es = its data or code selector; Watcom's DOS/4G sbrk: EBX =
/// the block's new size in 4 KB pages from linear 0, so the first call is the image's end) grows
/// and shrinks the program's break. The break and DPMI 0501h's blocks share one budget, the
/// extended memory below the VBE framebuffer (RBIL INT 21/AH=4Ah: on failure CF, AX = 08h and
/// EBX = the most the block can have; DPMI 0.9 0500h/0501h): the break never reaches a 0501h
/// block, the framebuffer or past the guest; 0501h never hands out memory below the break; and a
/// refused request leaves the break where it was (issue 1510: System Shock's grab-until-refused
/// probe ran the break through the heap and the framebuffer).
#[test]
fn int21_4a_flat_break_budget() {
    run(|| {
        let mut c = ctx();
        let (start, end) = {
            let st = state();
            (st.heap.base(), st.heap.end())
        };
        assert!(end <= vga::LFB_BASE && end as usize <= runtime::guest_size());
        let image = start - 0x20_0000; // an image ending 2 MB below the heap
        state().prog_top = image;
        let pages = |b: u32| b / 0x1000;
        let resize = |c: &mut Context, sel: u16, to: u32| {
            c.set_sreg(0, sel);
            c.cpu.regs.ebx = to;
            call(c, 0x4a00);
        };
        // The image's own size, then a page more, then up to the arena: fine.
        resize(&mut c, SEL_DATA, pages(image));
        assert!(!cf(&c));
        resize(&mut c, SEL_DATA, pages(image) + 1);
        assert!(!cf(&c));
        resize(&mut c, SEL_CODE, pages(start));
        assert!(!cf(&c));
        // Into the arena: 0500h's largest block shrinks by as much.
        let largest = |c: &mut Context| {
            c.set_sreg(0, SEL_DATA);
            c.cpu.regs.edi = 0x3000;
            c.cpu.regs.eax = 0x0500;
            crate::flat::dpmi::int31(c);
            c.memory.read::<u32>(0x3000)
        };
        assert_eq!(largest(&mut c), end - start);
        resize(&mut c, SEL_DATA, pages(start) + 0x100);
        assert!(!cf(&c));
        assert_eq!(largest(&mut c), end - start - 0x10_0000);
        // Past the budget: refused with 08h, EBX = the most there is (absolute pages), and the
        // break stays: the arena still starts after the last granted size.
        resize(&mut c, SEL_DATA, pages(end) + 1);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 8);
        assert_eq!(c.cpu.regs.ebx, pages(end));
        assert_eq!(largest(&mut c), end - start - 0x10_0000);
        // A huge request (the probe's) doesn't wrap.
        resize(&mut c, SEL_DATA, 0xffff_ffff);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.ebx, pages(end));
        // 0501h allocates above the break, never below it.
        c.cpu.regs.set_bx(0);
        c.cpu.regs.set_cx(0x1000);
        c.cpu.regs.eax = 0x0501;
        crate::flat::dpmi::int31(&mut c);
        assert!(!cf(&c));
        let block = (u32::from(c.cpu.regs.get_bx()) << 16) | u32::from(c.cpu.regs.get_cx());
        assert!(
            block >= start + 0x10_0000,
            "0501h block {block:#x} below the break"
        );
        // The break can't grow into it: EBX = up to the block.
        resize(&mut c, SEL_DATA, pages(block) + 1);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 8);
        assert_eq!(c.cpu.regs.ebx, pages(block));
        resize(&mut c, SEL_DATA, pages(block));
        assert!(!cf(&c));
        // Shrinking gives the arena back to 0501h (it fits below the block again).
        resize(&mut c, SEL_DATA, pages(image));
        assert!(!cf(&c));
        assert!(largest(&mut c) >= block - start);
        // Free the block: the whole budget is the break's again.
        c.cpu.regs.esi = block >> 16;
        c.cpu.regs.edi = block & 0xffff;
        c.cpu.regs.eax = 0x0502;
        crate::flat::dpmi::int31(&mut c);
        assert!(!cf(&c));
        resize(&mut c, SEL_DATA, pages(end));
        assert!(!cf(&c));
        assert_eq!(largest(&mut c), 0);
        c.set_sreg(0, SEL_DATA);
    });
}

/// 4Ch terminate with return code (RBIL INT 21/AH=4Ch): the program ends with code AL.
#[test]
fn int21_4c_exit() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.eax = 0x4c07;
        assert_eq!(exit_code_of(|| int21(&mut c)), 7);
        assert_eq!(state().exit_code, Some(7));
        c.cpu.regs.eax = 0x4c00;
        assert_eq!(exit_code_of(|| int21(&mut c)), 0);
    });
}

/// 01h read a character with echo, 07h/08h without (RBIL INT 21/AH=01h, 07h, 08h): AL = the
/// key's ASCII code, waiting for one; 01h also writes it to standard output.
#[test]
fn int21_01_07_08_char_input() {
    run(|| {
        let mut c = ctx();
        vga::take_console();
        state()
            .bios_keys
            .extend([(0x1e, b'a'), (0x30, b'b'), (0x2e, b'c')]);
        call(&mut c, 0x0100);
        assert_eq!(c.cpu.regs.get_al(), b'a');
        assert_eq!(vga::take_console(), b"a");
        call(&mut c, 0x0800);
        assert_eq!(c.cpu.regs.get_al(), b'b');
        call(&mut c, 0x0700);
        assert_eq!(c.cpu.regs.get_al(), b'c');
        assert_eq!(vga::take_console(), b"", "08h and 07h don't echo");
        assert!(state().bios_keys.is_empty());
    });
}

/// 25h set and 35h get an interrupt vector (RBIL INT 21/AH=25h, 35h; DOS/4GW: the
/// protected-mode vector, DS:EDX in, ES:EBX out).
#[test]
fn int21_25_35_vectors() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.edx = 0x0045_6789;
        call(&mut c, 0x2509);
        assert_eq!(state().pm_vectors[9], (SEL_DATA, 0x0045_6789));
        c.set_sreg(0, 0);
        c.cpu.regs.ebx = 0;
        call(&mut c, 0x3509);
        assert_eq!(c.get_sreg(0), SEL_DATA);
        assert_eq!(c.cpu.regs.ebx, 0x0045_6789);
        // Another vector is untouched.
        call(&mut c, 0x350a);
        assert_ne!(c.cpu.regs.ebx, 0x0045_6789);
    });
}

/// The local wall clock as (seconds since midnight, hundredths), and the date.
fn wall() -> (u64, u64) {
    let (ms, offset_min) = host::wall_clock();
    let local_ms = ms as i64 + offset_min as i64 * 60_000;
    let ms_of_day = local_ms.rem_euclid(86_400_000) as u64;
    (ms_of_day / 1000, ms_of_day % 1000 / 10)
}

/// 2Ch get time (RBIL INT 21/AH=2Ch): CH hours, CL minutes, DH seconds, DL hundredths, the
/// host's local time.
#[test]
fn int21_2c_time() {
    run(|| {
        let mut c = ctx();
        let (before, _) = wall();
        call(&mut c, 0x2c00);
        let (after, _) = wall();
        let r = &c.cpu.regs;
        let (h, m, s, cs) = (r.get_ch(), r.get_cl(), r.get_dh(), r.get_dl());
        assert!(h < 24 && m < 60 && s < 60 && cs < 100, "{h}:{m}:{s}.{cs}");
        let secs = h as u64 * 3600 + m as u64 * 60 + s as u64;
        // Midnight may pass between the readings.
        assert!(
            (before..=after).contains(&secs) || after < before,
            "{secs} not in {before}..={after}"
        );
    });
}

/// 2Ah get date (RBIL INT 21/AH=2Ah): CX year, DH month, DL day, AL day of the week (0 =
/// Sunday), consistent with each other.
#[test]
fn int21_2a_date() {
    run(|| {
        let mut c = ctx();
        call(&mut c, 0x2a00);
        let r = &c.cpu.regs;
        let (y, mo, d, wd) = (r.get_cx(), r.get_dh(), r.get_dl(), r.get_al());
        assert!(y >= 1980 && (1..=12).contains(&mo) && (1..=31).contains(&d) && wd < 7);
        // Zeller-style check of the weekday (Sakamoto's method).
        let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let yy = if mo < 3 { y - 1 } else { y } as u32;
        let dow = (yy + yy / 4 - yy / 100 + yy / 400 + t[mo as usize - 1] + d as u32) % 7;
        assert_eq!(wd as u32, dow);
    });
}

/// 30h get DOS version (RBIL INT 21/AH=30h): 6.20 in AL.AH, BX = CX = 0. EBX = 'PHAR' is
/// Watcom's startup asking for Phar Lap 386|DOS-Extender (RBIL: Phar Lap answers 'DX' in EAX's
/// high word); DOS/4GW passes the call to DOS, so the high word stays 0 and the startup goes on
/// to its DOS/4G check (FF00h). A 'DX' answer set Watcom's _Extender to Phar Lap (issue 1734).
#[test]
fn int21_30_version() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.ebx = 0x1234;
        call(&mut c, 0x3000);
        assert_eq!(c.cpu.regs.eax, 0x1406);
        assert_eq!(c.cpu.regs.get_bx(), 0);
        c.cpu.regs.ebx = 0x5048_4152;
        call(&mut c, 0x3000);
        assert_eq!(c.cpu.regs.eax, 0x1406);
        assert_eq!(c.cpu.regs.get_bx(), 0);
        assert_eq!(c.cpu.regs.ebx >> 16, 0x5048);
    });
}

/// FF00h with DX = 0078h, the DOS/4G installation check and version (RBIL INT 21/AX=FF00h
/// DX=0078h, DH=00h): installed, EAX = 4734FFFFh ('G4'), CF clear. Other DOS/4G kernel
/// functions: invalid, CF set.
#[test]
fn int21_ff_dos4g() {
    run(|| {
        let mut c = ctx();
        c.cpu.flags.insert(Flags::CF);
        c.cpu.regs.edx = 0x0078;
        call(&mut c, 0xff00);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.eax, 0x4734_ffff);
        assert_ne!(c.cpu.regs.get_al(), 0);
        c.cpu.regs.edx = 0x0c00;
        call(&mut c, 0xff00);
        assert!(cf(&c));
    });
}

/// 02h and 06h (DL other than FFh) write DL to standard output, AL = the character (RBIL);
/// 09h writes a '$'-terminated string at DS:EDX, AL = 24h.
#[test]
fn int21_02_06_09_output() {
    run(|| {
        let mut c = ctx();
        vga::take_console();
        c.cpu.regs.edx = b'H' as u32;
        call(&mut c, 0x0200);
        assert_eq!(c.cpu.regs.get_al(), b'H');
        c.cpu.regs.edx = b'i' as u32;
        call(&mut c, 0x0600);
        assert_eq!(c.cpu.regs.get_al(), b'i');
        c.memory.bytes[0x2000..0x2007].copy_from_slice(b" there$");
        c.cpu.regs.edx = 0x2000;
        call(&mut c, 0x0900);
        assert_eq!(c.cpu.regs.get_al(), b'$');
        assert_eq!(vga::take_console(), b"Hi there");
    });
}

/// 06h with DL = FFh reads a key without waiting: ZF clear and AL the character, or ZF set
/// (AL = 00h) if none; 0Bh: AL = FFh if a character waits, else 00h; 0Ch flushes the buffer
/// and then runs function AL (here 06h).
#[test]
fn int21_06_0b_0c_input_status() {
    run(|| {
        let mut c = ctx();
        call(&mut c, 0x0b00);
        assert_eq!(c.cpu.regs.get_al(), 0);
        c.cpu.regs.edx = 0xff;
        call(&mut c, 0x0600);
        assert!(zf(&c));
        assert_eq!(c.cpu.regs.get_al(), 0);
        state().bios_keys.extend([(0x1e, b'a'), (0x30, b'b')]);
        call(&mut c, 0x0b00);
        assert_eq!(c.cpu.regs.get_al(), 0xff);
        c.cpu.regs.edx = 0xff;
        call(&mut c, 0x0600);
        assert!(!zf(&c));
        assert_eq!(c.cpu.regs.get_al(), b'a');
        // 0Ch: the waiting 'b' is flushed, so 06h finds nothing.
        c.cpu.regs.edx = 0xff;
        call(&mut c, 0x0c06);
        assert!(zf(&c));
        assert!(state().bios_keys.is_empty());
    });
}

/// Drives and the DTA: 0Eh select drive (AL = the number of drive letters), 19h current
/// drive (2 = C:), 1Ah set and 2Fh get the disk transfer area (ES:EBX); 36h free space (AX
/// sectors per cluster, BX free clusters, CX bytes per sector, DX total clusters, free <=
/// total); 2Bh/2Dh set date/time answer AL = 00h.
#[test]
fn int21_0e_19_1a_2f_36_2b_2d_drives() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.edx = 2;
        call(&mut c, 0x0e00);
        assert!(c.cpu.regs.get_al() >= 3);
        call(&mut c, 0x1900);
        assert_eq!(c.cpu.regs.get_al(), 2);
        c.cpu.regs.edx = 0x5000;
        call(&mut c, 0x1a00);
        c.set_sreg(0, 0);
        call(&mut c, 0x2f00);
        assert_eq!((c.get_sreg(0), c.cpu.regs.ebx), (SEL_DATA, 0x5000));
        c.cpu.regs.edx = 3;
        call(&mut c, 0x3600);
        let r = &c.cpu.regs;
        assert!(r.get_ax() > 0 && r.get_cx() == 512 && r.get_bx() <= r.get_dx());
        call(&mut c, 0x2b00);
        assert_eq!(c.cpu.regs.get_al(), 0);
        call(&mut c, 0x2d00);
        assert_eq!(c.cpu.regs.get_al(), 0);
    });
}

/// Directories (RBIL INT 21/AH=39h, 3Ah, 3Bh, 47h): make, change into (47h then gives the
/// path without drive or leading backslash, upper case), change back, remove; removing one
/// that isn't there fails (03h), as does changing into it.
#[test]
fn int21_39_3a_3b_47_directories() {
    run(|| {
        let dir = drive_c("dirs");
        let mut c = ctx();
        let path = |c: &mut Context, s: &str| {
            put_str(c, 0x2000, s);
            c.cpu.regs.edx = 0x2000;
        };
        path(&mut c, "SAVES");
        call(&mut c, 0x3900);
        assert!(!cf(&c));
        assert!(dir.join("SAVES").is_dir());
        path(&mut c, "saves");
        call(&mut c, 0x3b00);
        assert!(!cf(&c));
        c.cpu.regs.esi = 0x3000;
        c.cpu.regs.edx = 0;
        call(&mut c, 0x4700);
        assert!(!cf(&c));
        assert_eq!(c.memory.read_str(0x3000), "SAVES");
        // A file made now lands in it.
        let h = create(&mut c, "GAME.SAV");
        assert!(close(&mut c, h));
        assert!(dir.join("SAVES").join("GAME.SAV").exists());
        path(&mut c, "\\");
        call(&mut c, 0x3b00);
        assert!(!cf(&c));
        c.cpu.regs.esi = 0x3000;
        call(&mut c, 0x4700);
        assert_eq!(c.memory.read_str(0x3000), "");
        path(&mut c, "NOPE");
        call(&mut c, 0x3b00);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 3);
        std::fs::remove_file(dir.join("SAVES").join("GAME.SAV")).unwrap();
        path(&mut c, "SAVES");
        call(&mut c, 0x3a00);
        assert!(!cf(&c));
        assert!(!dir.join("SAVES").exists());
        call(&mut c, 0x3a00);
        assert!(cf(&c));
    });
}

/// 43h 00h get attributes (RBIL INT 21/AX=4300h): CX 20h (archive) for a file, 10h for a
/// directory; 02h if it isn't there. 56h rename (DS:EDX to ES:EDI); 57h 00h file date and
/// time (CX time, DX date: a valid date); 68h commit.
#[test]
fn int21_43_56_57_68_file_info() {
    run(|| {
        let dir = drive_c("info");
        let mut c = ctx();
        let h = create(&mut c, "OLD.TXT");
        std::fs::create_dir(dir.join("SUB")).unwrap();
        put_str(&mut c, 0x2000, "OLD.TXT");
        c.cpu.regs.edx = 0x2000;
        call(&mut c, 0x4300);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.get_cx(), 0x20);
        put_str(&mut c, 0x2000, "sub");
        call(&mut c, 0x4300);
        assert_eq!(c.cpu.regs.get_cx(), 0x10);
        put_str(&mut c, 0x2000, "NONE.TXT");
        call(&mut c, 0x4300);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 2);
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x5700);
        assert!(!cf(&c));
        let date = c.cpu.regs.get_dx();
        assert!((1..=12).contains(&(date >> 5 & 15)) && (1..=31).contains(&(date & 31)));
        c.cpu.regs.set_bx(h);
        call(&mut c, 0x6800);
        assert!(!cf(&c));
        assert!(close(&mut c, h));
        put_str(&mut c, 0x2000, "OLD.TXT");
        put_str(&mut c, 0x2100, "NEW.TXT");
        c.cpu.regs.edx = 0x2000;
        c.cpu.regs.edi = 0x2100;
        call(&mut c, 0x5600);
        assert!(!cf(&c));
        assert!(dir.join("NEW.TXT").exists() && !dir.join("OLD.TXT").exists());
    });
}

/// 4Eh find first, 4Fh find next (RBIL INT 21/AH=4Eh, 4Fh): each match of DS:EDX's pattern in
/// the DTA (attribute at 15h, size at 1Ah, the name upper case at 1Eh), one per call, then
/// 12h (no more files); directories only when CX asks for them (10h).
#[test]
fn int21_4e_4f_find() {
    run(|| {
        let dir = drive_c("find");
        std::fs::write(dir.join("a.dat"), b"12345").unwrap();
        std::fs::write(dir.join("B.DAT"), b"").unwrap();
        std::fs::write(dir.join("c.txt"), b"").unwrap();
        std::fs::create_dir(dir.join("D.DAT")).unwrap();
        let mut c = ctx();
        c.cpu.regs.edx = 0x5000;
        call(&mut c, 0x1a00);
        put_str(&mut c, 0x2000, "*.DAT");
        c.cpu.regs.edx = 0x2000;
        c.cpu.regs.ecx = 0;
        call(&mut c, 0x4e00);
        let mut found = Vec::new();
        while !cf(&c) {
            found.push((
                c.memory.read_str(0x501e),
                c.memory.read::<u8>(0x5015),
                c.memory.read::<u32>(0x501a),
            ));
            call(&mut c, 0x4f00);
        }
        assert_eq!(c.cpu.regs.get_ax(), 0x12);
        // DOS returns directory order, which isn't defined: compare as a set.
        found.sort();
        assert_eq!(
            found,
            [
                ("A.DAT".to_string(), 0x20, 5),
                ("B.DAT".to_string(), 0x20, 0)
            ]
        );
        c.cpu.regs.edx = 0x2000;
        c.cpu.regs.ecx = 0x10;
        call(&mut c, 0x4e00);
        let mut n = 0;
        while !cf(&c) {
            n += 1;
            call(&mut c, 0x4f00);
        }
        assert_eq!(n, 3, "with directories");
    });
}

/// IOCTL 44h: 01h set device information (accepted), 08h removable media (AX = 1: fixed),
/// 09h remote drive (DX bit 12 clear: local), 0Eh logical drive map (AL = 0: one letter).
#[test]
fn int21_44_01_08_09_0e_ioctl() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_bx(1);
        c.cpu.regs.edx = 0x80d3;
        call(&mut c, 0x4401);
        assert!(!cf(&c));
        c.cpu.regs.set_bl(3);
        call(&mut c, 0x4408);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 1);
        call(&mut c, 0x4409);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.get_dx() & 0x1000, 0);
        call(&mut c, 0x440e);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.get_al(), 0);
    });
}

/// Process functions: 4Bh exec fails (no other programs: CF set); 4Dh the child's return
/// code (AX = 0); 51h and 62h the PSP (BX = DOS/4GW's PSP selector); 59h extended error
/// information (AX = 0: none).
#[test]
fn int21_4b_4d_51_62_59_process() {
    run(|| {
        let mut c = ctx();
        put_str(&mut c, 0x2000, "C:\\COMMAND.COM");
        c.cpu.regs.edx = 0x2000;
        call(&mut c, 0x4b00);
        assert!(cf(&c));
        call(&mut c, 0x4d00);
        assert_eq!(c.cpu.regs.get_ax(), 0);
        for ah in [0x51, 0x62] {
            c.cpu.regs.ebx = 0;
            call(&mut c, ah << 8);
            assert_eq!(c.cpu.regs.get_bx(), SEL_PSP);
        }
        c.cpu.regs.ebx = 0;
        call(&mut c, 0x5900);
        assert_eq!(c.cpu.regs.get_ax(), 0);
    });
}

/// TESTS.md E1 (SPEC.md §4): AH = EDh and F3h, which no DOS lists, answer as DOS's null
/// functions do: AL = 00h, every other register and CF as on entry; through the flat entry
/// and the real-mode one.
#[test]
fn int21_ed_f3_e1_null_answer() {
    run(|| {
        for real in [false, true] {
            for ah in [0xedu8, 0xf3] {
                for al in [0x00u8, 0x3c, 0xff] {
                    for carry in [false, true] {
                        let mut c = ctx();
                        c.cpu.real_mode = real;
                        let r = &mut c.cpu.regs;
                        r.eax = 0x5555_0000 | (ah as u32) << 8 | al as u32;
                        r.ebx = 0x2468;
                        r.ecx = 0x1357;
                        r.edx = 0x9abc;
                        r.esi = 0x0f0f;
                        r.edi = 0xf0f0;
                        r.ebp = 0x7777;
                        r.ds = 0x1111;
                        r.es = 0x2222;
                        c.cpu.flags.set(runtime::Flags::CF, carry);
                        let before = c.cpu.regs;
                        let flags = c.cpu.flags;
                        if real {
                            assert!(crate::service(&mut c, 0x21).is_none());
                        } else {
                            int21(&mut c);
                        }
                        let r = &c.cpu.regs;
                        let case = format!("real={real} ah={ah:02x} al={al:02x} cf={carry}");
                        assert_eq!(r.eax, before.eax & !0xff, "{case}: AL = 0, the rest kept");
                        assert_eq!(
                            (r.ebx, r.ecx, r.edx, r.esi, r.edi, r.ebp, r.ds, r.es),
                            (
                                0x2468, 0x1357, 0x9abc, 0x0f0f, 0xf0f0, 0x7777, 0x1111, 0x2222
                            ),
                            "{case}"
                        );
                        assert_eq!(c.cpu.flags, flags, "{case}: flags, CF included");
                    }
                }
            }
        }
    });
}

/// TESTS.md E2 (the no-silent-stubs rule): AH = EDh twice logs its "not provided" line once.
#[test]
fn int21_ed_e2_logged_once() {
    run(|| {
        let mut c = ctx();
        for _ in 0..2 {
            call(&mut c, 0xed00);
        }
        assert_eq!(crate::flat::info_logged("int 21h edh"), 1);
    });
}
