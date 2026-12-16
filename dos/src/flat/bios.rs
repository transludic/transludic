//! BIOS services: video (int 10h), keyboard (int 16h), clock (int 1Ah), and the mouse driver
//! (int 33h).

use runtime::Context;

use super::{state, todo_once};

/// Real-mode segment bases for a service simulated through DPMI 0300h.
pub struct Real {
    pub es: u32,
    pub ds: u32,
}

pub fn int10(ctx: &mut Context) {
    int10_real(ctx, None)
}

pub fn int10_real(ctx: &mut Context, real: Option<&Real>) {
    let ah = ctx.cpu.regs.get_ah();
    let al = ctx.cpu.regs.get_al();
    // es:dx / es:edi buffers.
    let es = match real {
        Some(r) => r.es,
        None => ctx.seg_base(0),
    };
    match ah {
        0x00 => {
            let mode = al & 0x7f;
            log::info!("int 10h: set mode {mode:02x}h");
            super::idle::mode_set();
            state().vga.set_mode(mode, al & 0x80 == 0, &mut ctx.memory);
            // The BIOS data area: the mode and its text columns.
            ctx.memory.write::<u8>(0x449, mode);
            ctx.memory.write::<u16>(0x44a, columns(mode) as u16);
            // The page's size, page 0, and the character height (8 in mode 13h).
            let graphics = mode == 0x13;
            ctx.memory
                .write::<u16>(0x44c, if graphics { 0xfa00 } else { 4000 });
            ctx.memory.write::<u16>(0x44e, 0);
            ctx.memory.write::<u8>(0x462, 0);
            ctx.memory
                .write::<u16>(0x485, if graphics { 8 } else { 16 });
        }
        // Cursor shape, position: text mode only.
        0x01 | 0x02 => {}
        0x03 => {
            ctx.cpu.regs.set_dx(0);
            ctx.cpu.regs.set_cx(0x0607);
        }
        0x05 | 0x06 | 0x07 | 0x08 | 0x09 | 0x0a | 0x0b | 0x0c => {}
        // Teletype output.
        0x0e => super::vga::console_write(&[al]),
        // Current video mode (RBIL INT 10/AH=0Fh): AH = character columns, AL = the mode, BH =
        // the active page.
        0x0f => {
            let mode = state().vga.mode;
            ctx.cpu.regs.set_al(mode);
            ctx.cpu.regs.set_ah(columns(mode));
            ctx.cpu.regs.set_bh(0);
        }
        // Palette registers and the DAC.
        0x10 => match al {
            0x00 | 0x01 | 0x02 | 0x03 | 0x07 | 0x08 | 0x09 => {}
            // Set one DAC register bx to dh, ch, cl.
            0x10 => {
                let (r, g, b) = (
                    ctx.cpu.regs.get_dh(),
                    ctx.cpu.regs.get_ch(),
                    ctx.cpu.regs.get_cl(),
                );
                state().vga.set_dac(ctx.cpu.regs.get_bx() as u8, [r, g, b]);
            }
            // Set cx DAC registers from bx, from es:dx.
            0x12 => {
                let at = es.wrapping_add(dx_or_edx(ctx, real.is_some()));
                let (first, n) = (ctx.cpu.regs.get_bx(), ctx.cpu.regs.get_cx());
                let mut st = state();
                for i in 0..n as u32 {
                    let rgb = [
                        ctx.memory.read::<u8>(at + i * 3),
                        ctx.memory.read::<u8>(at + i * 3 + 1),
                        ctx.memory.read::<u8>(at + i * 3 + 2),
                    ];
                    st.vga.set_dac((first as u32 + i) as u8, rgb);
                }
            }
            // Read one DAC register.
            0x15 => {
                let [r, g, b] = state().vga.dac(ctx.cpu.regs.get_bx() as u8);
                ctx.cpu.regs.set_dh(r);
                ctx.cpu.regs.set_ch(g);
                ctx.cpu.regs.set_cl(b);
            }
            // Read cx DAC registers to es:dx.
            0x17 => {
                let at = es.wrapping_add(dx_or_edx(ctx, real.is_some()));
                let (first, n) = (ctx.cpu.regs.get_bx(), ctx.cpu.regs.get_cx());
                let st = state();
                for i in 0..n as u32 {
                    let rgb = st.vga.dac((first as u32 + i) as u8);
                    for (k, c) in rgb.iter().enumerate() {
                        ctx.memory.write::<u8>(at + i * 3 + k as u32, *c);
                    }
                }
            }
            _ => todo_once(format!("int 10h 10{al:02x}h")),
        },
        // Character generator: font info for 11h/30h.
        0x11 => {
            if al == 0x30 {
                ctx.cpu.regs.set_cx(16);
                ctx.cpu.regs.set_dl(24);
            }
        }
        // Alternate select: bl=10h EGA info -> a VGA with 256 KB.
        0x12 => {
            if ctx.cpu.regs.get_bl() == 0x10 {
                ctx.cpu.regs.set_bx(0x0003);
                ctx.cpu.regs.set_cx(0x0009);
            }
        }
        // Display combination: a VGA with a color monitor.
        0x1a => {
            ctx.cpu.regs.set_al(0x1a);
            ctx.cpu.regs.set_bx(0x0008);
        }
        // SVGA vendors' extensions (RBIL: AX=5Fxxh Chips & Technologies and Realtek,
        // AX=6Fxxh Video7 and HP Vectra): this is a plain VGA with VBE. Their installation
        // checks (5F00h: AL = 5Fh if supported; 6F00h BX=0000h: BX = 5637h 'V7' if present)
        // then fail: registers unchanged, as a BIOS without them leaves them. Logged.
        0x5f | 0x6f => super::info_once(format!(
            "int 10h {ah:02x}{al:02x}h: SVGA vendor extension, not present (registers unchanged)"
        )),
        // The EGA Register Interface Library (EGA.SYS: F0h-F7h, FAh interrogate): not
        // installed (RBIL INT 10/AH=FAh BX=0000h: BX = 0000h if not present); the other
        // functions reach the BIOS, which ignores them. Logged.
        0xf0..=0xf7 | 0xfa => {
            if ah == 0xfa {
                ctx.cpu.regs.set_bx(0);
            }
            super::info_once(format!(
                "int 10h {ah:02x}h: EGA Register Interface Library not installed"
            ));
        }
        // VESA BIOS extensions (VBE 2.0).
        0x4f => {
            let di = if real.is_some() {
                ctx.cpu.regs.get_di() as u32
            } else {
                ctx.cpu.regs.edi
            };
            vbe(ctx, al, es.wrapping_add(di));
        }
        _ => todo_once(format!("int 10h {ah:02x}h (al={al:02x})")),
    }
}

/// A video mode's text columns: 40 in the 320-pixel-wide modes (00h, 01h, 04h, 05h, 0Dh,
/// 13h), else 80.
fn columns(mode: u8) -> u8 {
    match mode & 0x7f {
        0x00 | 0x01 | 0x04 | 0x05 | 0x0d | 0x13 => 40,
        _ => 80,
    }
}

/// Where the VBE info's strings and mode list are (real-mode memory, in the video BIOS's area).
const VBE_ROM: u32 = 0xc0000;
/// The VBE window function (4F01h's WinFuncPtr): a far return in the video BIOS, which DPMI
/// 0301h calls run as 4F05h (dpmi.rs real_mode_call).
pub const VBE_WINDOW_FN: (u16, u16) = (0xc000, 0x0100);

/// Whether `len` bytes at `buf` are in guest memory; logged when not (VBE refuses the call,
/// AX = 014Fh, rather than panic: issue 889).
fn fits(m: &runtime::Memory, buf: u32, len: usize) -> bool {
    let fits = (buf as usize)
        .checked_add(len)
        .is_some_and(|end| end <= m.bytes.len());
    if !fits {
        log::warn!("int 10h 4Fh: buffer {buf:#x}+{len:#x} past the end of memory: refused");
    }
    fits
}

/// The VbeInfoBlock's size: 512 bytes if the caller asked for "VBE2" in it, else 256.
fn vbe_info_len(m: &runtime::Memory, buf: u32) -> usize {
    let at = buf as usize;
    if m.bytes.get(at..at.saturating_add(4)) == Some(&b"VBE2"[..]) {
        512
    } else {
        256
    }
}

/// int 10h 4Fxx, function `al`; `buf` the linear address of es:di.
fn vbe(ctx: &mut Context, al: u8, buf: u32) {
    use super::vga::{LFB_BASE, LFB_PHYS, VESA_MODES, VRAM, Vesa};
    if !super::vga::vesa_available(ctx.memory.bytes.len()) {
        // No VBE on this machine (RBIL INT 10/AX=4F00h: AX = 4F00h-style failure, AH nonzero):
        // its framebuffer doesn't fit (a real-mode program's 1 MB + HMA, or a small wasm guest).
        super::info_once(
            "int 10h 4Fh (VESA): no room for a framebuffer in guest memory: no VBE".into(),
        );
        ctx.cpu.regs.set_ax(0x014f);
        return;
    }
    let mode_of = |m: u16| VESA_MODES.iter().find(|v| v.0 == m & 0x1ff).copied();
    let m = &mut ctx.memory;
    let ok = match al {
        // Controller info (VbeInfoBlock, 512 bytes if the caller asked for "VBE2").
        0x00 if !fits(m, buf, vbe_info_len(m, buf)) => false,
        0x00 => {
            let len = if &m.bytes[buf as usize..][..4] == b"VBE2" {
                512
            } else {
                256
            };
            m.bytes[buf as usize..][..len].fill(0);
            m.bytes[buf as usize..][..4].copy_from_slice(b"VESA");
            m.write::<u16>(buf + 4, 0x0200);
            // The OEM string and the mode list (ending in FFFFh), as far pointers.
            let oem = b"Theseus dos::flat VBE\0";
            m.bytes[VBE_ROM as usize..][..oem.len()].copy_from_slice(oem);
            let list = VBE_ROM + 0x40;
            for (i, v) in VESA_MODES.iter().enumerate() {
                m.write::<u16>(list + i as u32 * 2, v.0);
            }
            m.write::<u16>(list + VESA_MODES.len() as u32 * 2, 0xffff);
            let far = |a: u32| (a >> 4 << 16) | (a & 0xf);
            m.write::<u32>(buf + 6, far(VBE_ROM));
            m.write::<u32>(buf + 0xa, 0); // capabilities: 6-bit DAC, VGA compatible
            m.write::<u32>(buf + 0xe, far(list));
            m.write::<u16>(buf + 0x12, (VRAM >> 16) as u16);
            m.write::<u16>(buf + 0x14, 0x0100);
            true
        }
        // Mode info (ModeInfoBlock, 256 bytes).
        0x01 => match mode_of(ctx.cpu.regs.get_cx()) {
            Some(_) if !fits(m, buf, 256) => false,
            Some((_, w, h)) => {
                m.bytes[buf as usize..][..256].fill(0);
                // Supported, optional info, color, graphics, VGA compatible, linear framebuffer.
                m.write::<u16>(buf, 0x009b);
                m.write::<u8>(buf + 2, 0x07); // window A: exists, readable, writable
                m.write::<u16>(buf + 4, 64); // granularity, size (KB)
                m.write::<u16>(buf + 6, 64);
                m.write::<u16>(buf + 8, 0xa000);
                m.write::<u16>(buf + 0x10, w as u16); // bytes per line
                m.write::<u16>(buf + 0x12, w as u16);
                m.write::<u16>(buf + 0x14, h as u16);
                m.write::<u8>(buf + 0x16, 8);
                m.write::<u8>(buf + 0x17, 16);
                m.write::<u8>(buf + 0x18, 1); // planes
                m.write::<u8>(buf + 0x19, 8); // bits per pixel
                m.write::<u8>(buf + 0x1a, 1); // banks
                m.write::<u8>(buf + 0x1b, 4); // packed pixel
                m.write::<u8>(buf + 0x1d, (VRAM / (w * h)).min(64) as u8 - 1); // image pages - 1
                m.write::<u8>(buf + 0x1e, 1);
                m.write::<u32>(buf + 0x28, LFB_PHYS);
                let (seg, ofs) = VBE_WINDOW_FN;
                m.write::<u8>(seg as u32 * 16 + ofs as u32, 0xcb); // retf
                m.write::<u32>(buf + 0x0c, (seg as u32) << 16 | ofs as u32);
                true
            }
            None => false,
        },
        // Set mode bx (bit 14: linear framebuffer, bit 15: don't clear).
        0x02 => {
            let bx = ctx.cpu.regs.get_bx();
            if bx & 0x1ff < 0x100 {
                super::idle::mode_set();
                state()
                    .vga
                    .set_mode(bx as u8 & 0x7f, bx & 0x8000 == 0, &mut ctx.memory);
                true
            } else if let Some((mode, width, height)) = mode_of(bx) {
                super::idle::mode_set();
                // Without bit 14: banked, through window A (4F05h).
                let v = Vesa {
                    mode,
                    width,
                    height,
                    start: 0,
                    banked: bx & 0x4000 == 0,
                    bank: 0,
                };
                let mut st = state();
                st.vga.set_vesa(v, bx & 0x8000 == 0, &mut ctx.memory);
                if v.banked {
                    // Window A shows bank 0.
                    ctx.memory
                        .bytes
                        .copy_within(LFB_BASE as usize..LFB_BASE as usize + 0x10000, 0xa0000);
                }
                true
            } else {
                false
            }
        }
        0x03 => {
            let st = state();
            let mode = st.vga.vesa.map_or(st.vga.mode as u16, |v| {
                v.mode | if v.banked { 0 } else { 0x4000 }
            });
            drop(st);
            ctx.cpu.regs.set_bx(mode);
            true
        }
        // Display window control (4F05h): BH 00h set window BL (only A, 0) to DX (64 KB
        // units), 01h get it -> DX.
        0x05 => {
            let (bh, bl) = (ctx.cpu.regs.get_bh(), ctx.cpu.regs.get_bl());
            if bl != 0 {
                false
            } else if bh == 0 {
                let bank = ctx.cpu.regs.get_dx() as u32;
                state().vga.set_bank(bank, &mut ctx.memory)
            } else if bh == 1 {
                match state().vga.vesa.filter(|v| v.banked) {
                    Some(v) => {
                        ctx.cpu.regs.set_dx(v.bank as u16);
                        true
                    }
                    None => false,
                }
            } else {
                false
            }
        }
        // Logical scan line length: fixed at the mode's width.
        0x06 => match state().vga.vesa {
            Some(v) => {
                ctx.cpu.regs.set_bx(v.width as u16);
                ctx.cpu.regs.set_cx(v.width as u16);
                ctx.cpu.regs.set_dx((VRAM / v.width).min(0xffff) as u16);
                true
            }
            None => false,
        },
        // Display start: bl 0/80h set to (cx, dx), 1 get.
        0x07 => {
            let mut st = state();
            match &mut st.vga.vesa {
                Some(v) => {
                    if ctx.cpu.regs.get_bl() & 0x7f == 1 {
                        let (x, y) = (v.start % v.width, v.start / v.width);
                        ctx.cpu.regs.set_cx(x as u16);
                        ctx.cpu.regs.set_dx(y as u16);
                    } else {
                        let (x, y) = (ctx.cpu.regs.get_cx() as u32, ctx.cpu.regs.get_dx() as u32);
                        v.start = (y * v.width + x).min(VRAM - v.width * v.height);
                        // A page flip: the program finished a frame.
                        runtime::dos::note_frame();
                    }
                    true
                }
                None => false,
            }
        }
        // DAC width: 6 bits only.
        0x08 => {
            ctx.cpu.regs.set_bh(6);
            true
        }
        // Palette data: bl 0/80h set cx entries from dx, from es:di (blue, green, red, 0).
        0x09 => {
            let (first, n) = (ctx.cpu.regs.get_dx() as u32, ctx.cpu.regs.get_cx() as u32);
            let mut st = state();
            for i in 0..n.min(256) {
                let at = buf + i * 4;
                let i = ((first + i) & 0xff) as u8;
                if ctx.cpu.regs.get_bl() & 0x7f == 1 {
                    let [r, g, b] = st.vga.dac(i);
                    for (k, c) in [b, g, r, 0].into_iter().enumerate() {
                        ctx.memory.write::<u8>(at + k as u32, c);
                    }
                } else {
                    let c = |k| ctx.memory.read::<u8>(at + k);
                    st.vga.set_dac(i, [c(2), c(1), c(0)]);
                }
            }
            true
        }
        // No protected-mode interface (callers fall back to int 10h).
        0x0a => false,
        // No state save, no banked windows.
        _ => {
            todo_once(format!("int 10h 4f{al:02x}h (VESA)"));
            false
        }
    };
    log::debug!(
        "int 10h 4f{al:02x}h: bx={:04x} cx={:04x} dx={:04x} buf={buf:x} -> {ok}",
        ctx.cpu.regs.get_bx(),
        ctx.cpu.regs.get_cx(),
        ctx.cpu.regs.get_dx()
    );
    ctx.cpu.regs.set_ax(if ok { 0x004f } else { 0x014f });
}

fn dx_or_edx(ctx: &Context, real: bool) -> u32 {
    if real {
        ctx.cpu.regs.get_dx() as u32
    } else {
        ctx.cpu.regs.edx
    }
}

/// Wait for a key through the BIOS buffer: (scancode, ascii).
pub fn wait_key(ctx: &mut Context) -> (u8, u8) {
    loop {
        super::hw::poll_host(ctx);
        if let Some(k) = state().bios_keys.pop_front() {
            return k;
        }
        super::deliver_pending(ctx);
        host::sleep_or_input(std::time::Duration::from_millis(5));
    }
}

pub fn int16(ctx: &mut Context) {
    let ah = ctx.cpu.regs.get_ah();
    match ah {
        0x00 | 0x10 => {
            super::idle::progress();
            let (scan, ascii) = wait_key(ctx);
            ctx.cpu.regs.set_ah(scan);
            ctx.cpu.regs.set_al(ascii);
        }
        0x01 | 0x11 => {
            super::hw::poll_host(ctx);
            let key = state().bios_keys.front().copied();
            match key {
                Some((scan, ascii)) => {
                    super::idle::progress();
                    ctx.cpu.regs.set_ah(scan);
                    ctx.cpu.regs.set_al(ascii);
                    ctx.cpu.flags.remove(runtime::Flags::ZF);
                }
                None => {
                    ctx.cpu.flags.insert(runtime::Flags::ZF);
                    super::idle::poll(ctx, super::idle::Poll::Key);
                }
            }
        }
        0x02 | 0x12 => {
            let flags = ctx.memory.read::<u8>(0x417);
            ctx.cpu.regs.set_al(flags);
        }
        // Set the typematic rate: the host's key repeat stays (logged).
        0x03 => super::info_once("int 16h 03h: typematic rate not applied (the host's)".into()),
        // Store a keystroke (CH scan code, CL ASCII) in the buffer: AL = 00h, or 01h if full
        // (RBIL INT 16/AH=05h; the BIOS buffer holds 15).
        0x05 => {
            let mut st = state();
            if st.bios_keys.len() >= 15 {
                ctx.cpu.regs.set_al(1);
            } else {
                st.bios_keys
                    .push_back((ctx.cpu.regs.get_ch(), ctx.cpu.regs.get_cl()));
                ctx.cpu.regs.set_al(0);
            }
        }
        _ => todo_once(format!("int 16h {ah:02x}h")),
    }
}

/// int 2Fh, the multiplex interrupt: no TSRs, no Windows, and no DPMI host to switch to (we
/// are it). A function no TSR answers reaches the BIOS's default handler, an iret: the
/// registers come back unchanged, which is how installation checks see "not installed".
/// References: RBIL INT 2F.
pub fn int2f(ctx: &mut Context) {
    let ax = ctx.cpu.regs.get_ax();
    match ax {
        // MS Windows - enhanced mode installation check: AL = 00h, neither Windows 3+ enhanced
        // mode nor Windows/386 2.x running.
        0x1600 => ctx.cpu.regs.set_al(0),
        // MS Windows, DPMI - release current virtual machine time slice (RBIL INT 2F/AX=1680h):
        // AL = 00h, supported. The program is idle: wait for the next interrupt (idle.rs).
        0x1680 => {
            ctx.cpu.regs.set_al(0);
            super::idle::poll(ctx, super::idle::Poll::Yield);
        }
        // MS Windows - get device API entry point (BX = VxD ID): ES:DI = 0000h:0000h, none.
        0x1684 => {
            ctx.set_sreg(0, 0);
            ctx.cpu.regs.edi = 0;
        }
        // DPMI - detect mode (RBIL INT 2F/AX=1686h): a real-mode program runs with no DPMI
        // host (nothing answers: AX stays nonzero, "real mode"); a flat program is in
        // protected mode under DPMI: AX = 0000h.
        0x1686 if ctx.cpu.real_mode => super::info_once(
            "int 2fh 1686h: real mode, no DPMI host (AX unchanged, nonzero)".into(),
        ),
        0x1686 => ctx.cpu.regs.set_ax(0),
        // DPMI - installation check (RBIL INT 2F/AX=1687h: AX = 0000h if installed): a
        // real-mode program has no DPMI host to switch to (the flat layer's is the extender a
        // flat program was bound to, not one a real-mode program can enter): AX unchanged.
        0x1687 => super::info_once(
            "int 2fh 1687h: no DPMI host for a real-mode switch (AX unchanged)".into(),
        ),
        // XMS - installation check (RBIL INT 2F/AX=4300h: AL = 80h if an XMS driver is
        // installed): none (no HIMEM.SYS; flat programs get extended memory from DPMI): AL
        // unchanged.
        0x4300 => super::info_once("int 2fh 4300h: no XMS driver (AL unchanged)".into()),
        // Not installed, registers unchanged: EGA.SYS (BC00h: AL stays 00h, OK to install) and
        // MediaVision MVSOUND.SYS (BC00h with BX=3F3Fh: BX^CX^DX isn't 4D56h 'MV'; BC02h-BC04h:
        // AX isn't 4D56h); AX=FA00h-FA22h, "Multiplex - ??? - INSTALLATION CHECK???" in RBIL
        // (WinEmacs, Matlab), no product here.
        0xbc00..=0xbc04 | 0xfa00..=0xfa22 => {
            super::info_once(format!(
                "int 2fh {ax:04x}h: not installed (registers unchanged)"
            ));
        }
        _ => todo_once(format!("int 2fh ax={ax:04x}")),
    }
}

/// int 15h, the BIOS's system services. References: RBIL INT 15.
pub fn int15(ctx: &mut Context) {
    let ax = ctx.cpu.regs.get_ax();
    match ax {
        // Wait CX:DX microseconds (RBIL INT 15/AH=86h "BIOS - WAIT (AT,PS)"): CF clear when
        // the wait completed. Hardware interrupts come due meanwhile and are delivered after.
        0x8600..=0x86ff => {
            let us = (ctx.cpu.regs.get_cx() as u64) << 16 | ctx.cpu.regs.get_dx() as u64;
            host::sleep(std::time::Duration::from_micros(us));
            ctx.cpu.flags.remove(runtime::Flags::CF);
        }
        _ => {
            // Unsupported: CF set, AH = 86h (RBIL: "function not supported").
            todo_once(format!("int 15h ax={ax:04x}"));
            ctx.cpu.regs.set_ah(0x86);
            ctx.cpu.flags.insert(runtime::Flags::CF);
        }
    }
}

/// (year, month, day, weekday) of the host's clock (local time).
pub fn date() -> (u16, u8, u8, u8) {
    let (secs, _) = clock();
    let days = (secs / 86400) as i64;
    // provenance-begin: other-LicenseRef-PublicDomain Howard Hinnant, "chrono-Compatible Low-Level Date Algorithms" (howardhinnant.github.io/date_algorithms.html: "Consider these donated to the public domain.") civil_from_days (LicenseRef-PublicDomain)
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    // provenance-end
    let y = if m <= 2 { y + 1 } else { y };
    let wd = (days + 4).rem_euclid(7);
    (y as u16, m as u8, d as u8, wd as u8)
}

/// (hours, minutes, seconds, hundredths).
pub fn time() -> (u8, u8, u8, u8) {
    let (secs, ms) = clock();
    let s = secs % 86400;
    (
        (s / 3600) as u8,
        (s / 60 % 60) as u8,
        (s % 60) as u8,
        (ms / 10) as u8,
    )
}

/// Seconds since 1970 in local time, and milliseconds.
fn clock() -> (u64, u32) {
    let (t, offset_min) = host::wall_clock();
    let local = t / 1000.0 + offset_min as f64 * 60.0;
    (local as u64, (t % 1000.0) as u32)
}

pub fn int1a(ctx: &mut Context) {
    let ah = ctx.cpu.regs.get_ah();
    match ah {
        // Ticks since midnight (CX:DX); AL nonzero if midnight passed since the last read,
        // which the read clears (RBIL INT 1A/AH=00h). The count comes from the host's clock,
        // so midnight is where that count wrapped since the last read (the BDA's flag at
        // 0040:0070h, which the timer interrupt's own count sets, is cleared with it).
        0x00 => {
            let adjust = state().tick_adjust;
            let ticks = (clock_ticks() as i64 + adjust).rem_euclid(TICKS_PER_DAY as i64) as u32;
            ctx.cpu.regs.set_cx((ticks >> 16) as u16);
            ctx.cpu.regs.set_dx(ticks as u16);
            let last = state().last_1a_ticks.replace(ticks);
            let midnight = last.is_some_and(|l| ticks < l);
            ctx.memory.write::<u8>(0x470, 0);
            ctx.cpu.regs.set_al(midnight as u8);
        }
        // Set the tick count to CX:DX (RBIL INT 1A/AH=01h): 00h counts on from it; the BIOS
        // data area's count (006Ch) too.
        0x01 => {
            let set = (ctx.cpu.regs.get_cx() as u32) << 16 | ctx.cpu.regs.get_dx() as u32;
            state().tick_adjust = set as i64 - clock_ticks() as i64;
            ctx.memory.write::<u32>(0x46c, set);
            ctx.memory.write::<u8>(0x470, 0);
        }
        // RTC time and date, BCD.
        0x02 => {
            let (h, m, s, _) = time();
            ctx.cpu.regs.set_ch(bcd(h));
            ctx.cpu.regs.set_cl(bcd(m));
            ctx.cpu.regs.set_dh(bcd(s));
            ctx.cpu.flags.remove(runtime::Flags::CF);
        }
        0x04 => {
            let (y, mo, d, _) = date();
            ctx.cpu.regs.set_ch(bcd((y / 100) as u8));
            ctx.cpu.regs.set_cl(bcd((y % 100) as u8));
            ctx.cpu.regs.set_dh(bcd(mo));
            ctx.cpu.regs.set_dl(bcd(d));
            ctx.cpu.flags.remove(runtime::Flags::CF);
        }
        _ => todo_once(format!("int 1ah {ah:02x}h")),
    }
}

/// Timer ticks in a day (the BIOS's count wraps at 1800B0h).
const TICKS_PER_DAY: u32 = 0x1800b0;

/// The host's local time of day in BIOS timer ticks (18.2065 a second).
fn clock_ticks() -> u32 {
    let (h, m, s, cs) = time();
    let secs = h as f64 * 3600.0 + m as f64 * 60.0 + s as f64 + cs as f64 / 100.0;
    (secs * 18.2065) as u32
}

fn bcd(v: u8) -> u8 {
    ((v / 10) << 4) | (v % 10)
}

// provenance: clean fact: the default INT 33h graphics cursor, the standard arrow (RBIL INT 33/AX=0009h, define graphics cursor): a standard bitmap, not taken from DOSBox (user, 2026-12-08; issue 0668)
/// The default graphics cursor: an arrow, its screen mask (ANDed) and cursor mask (XORed),
/// a row per word, bit 15 the leftmost pixel; the hot spot at its tip (0, 0).
const ARROW: ([u16; 16], [u16; 16]) = (
    [
        0x3fff, 0x1fff, 0x0fff, 0x07ff, 0x03ff, 0x01ff, 0x00ff, 0x007f, 0x003f, 0x001f, 0x01ff,
        0x10ff, 0x30ff, 0xf87f, 0xf87f, 0xfc7f,
    ],
    [
        0x0000, 0x4000, 0x6000, 0x7000, 0x7800, 0x7c00, 0x7e00, 0x7f00, 0x7f80, 0x7c00, 0x6c00,
        0x4600, 0x0600, 0x0300, 0x0300, 0x0000,
    ],
);

/// The graphics cursor's shape (int 33h 0009h): screen mask, cursor mask, hot spot.
#[derive(Clone, Copy)]
pub struct CursorShape {
    pub screen: [u16; 16],
    pub cursor: [u16; 16],
    pub hot: (i16, i16),
}

/// The mouse driver's state. References: RBIL INT 33 (the Microsoft Mouse driver's
/// functions).
pub struct Mouse {
    pub x: i32,
    pub y: i32,
    pub buttons: u16,
    /// Motion since the last read of the motion counters (mickeys).
    pub mickeys: (i32, i32),
    pub range_x: (i32, i32),
    pub range_y: (i32, i32),
    /// Presses and releases per button since the last query: (count, x, y).
    pub presses: [(u16, i32, i32); 3],
    pub releases: [(u16, i32, i32); 3],
    /// The cursor flag: shown when 0; 0001h increments it (to 0 at most), 0002h decrements
    /// it; -1 after a reset.
    pub cursor_flag: i32,
    pub shape: CursorShape,
    /// The event handler (000Ch): its call mask and selector:offset (protected mode, DOS/4GW).
    pub handler: Option<(u16, u16, u32)>,
    /// Events since the handler was last called (the call mask's bits).
    pub events: u16,
    /// Mickeys per 8 pixels, horizontal and vertical (000Fh; 8 and 16 after a reset).
    pub ratio: (i32, i32),
    /// Sensitivity (001Ah): horizontal, vertical (1-100, 50 normal), double-speed threshold.
    pub sensitivity: (u16, u16, u16),
    /// The double-speed threshold in mickeys a second (0013h; 64 after a reset).
    pub threshold: u32,
    /// Fractions of a pixel carried between motions, and the host time (ms) of the last one.
    frac: (f32, f32),
    last_ms: Option<u32>,
    /// Whether the last motion was doubled: a motion at the same host time as it (a batch split
    /// by a button) takes the same decision rather than looking instantaneous (issue 1868).
    last_double: bool,
    /// Buttons pressed that the program hasn't read yet (0003h, 0005h, the handler), and
    /// releases held back until it has: a tap's press and release can come in one host batch, or
    /// faster than a slow program polls 0003h (a frame at 5 fps), and a program that polls the
    /// button state would never see the click.
    unseen: u16,
    held_up: u16,
    /// The program has read the motion counters (000Bh): it may draw its cursor from them (Sam
    /// & Max), so a touch must move the counters, not only the position.
    reads_counters: bool,
    /// Motion for the next 000Bh reads, one each, after a finger landed (place): far up and left,
    /// which pins a cursor the program drives from the counters in the top-left corner however
    /// it scales them, then from there to the finger. `stage_polls` counts the button reads
    /// while it waits, so a program that stopped reading the counters gets its buttons anyway.
    staged: std::collections::VecDeque<(i32, i32)>,
    stage_polls: u32,
    /// Button events that came while motion was staged: the press goes where the cursor ends.
    held_buttons: Vec<(usize, bool)>,
}

/// A move larger than any screen in mickeys, within 000Bh's 16 bits.
const PIN_MICKEYS: i32 = 16000;
/// Button reads (0003h, 0005h, 0006h) after which staged motion no longer holds buttons back.
const STAGE_POLLS: u32 = 16;
/// Button events held behind staged motion at most: one more ends the staging.
const HELD_MAX: usize = 16;

impl Default for Mouse {
    fn default() -> Self {
        Mouse {
            x: 320,
            y: 100,
            buttons: 0,
            mickeys: (0, 0),
            range_x: (0, 639),
            range_y: (0, 199),
            presses: Default::default(),
            releases: Default::default(),
            cursor_flag: -1,
            shape: CursorShape {
                screen: ARROW.0,
                cursor: ARROW.1,
                hot: (0, 0),
            },
            handler: None,
            events: 0,
            ratio: (8, 16),
            sensitivity: (50, 50, 50),
            threshold: 64,
            frac: (0.0, 0.0),
            last_ms: None,
            last_double: false,
            unseen: 0,
            held_up: 0,
            reads_counters: false,
            staged: Default::default(),
            stage_polls: 0,
            held_buttons: Vec::new(),
        }
    }
}

impl Mouse {
    /// The host's motion, in mickeys (`now`: host ms). The mickey counters count it as it is;
    /// the pointer moves by it scaled: by the mickey/pixel ratios relative to their defaults
    /// (the host's motion is already in screen units: at the defaults a mickey is a pixel of
    /// the driver's 640x200 space, as before), by the sensitivity (50 = 1x), and doubled while
    /// the speed is above the double-speed threshold.
    pub fn motion_at(&mut self, dx: i32, dy: i32, now: u32) {
        self.mickeys.0 += dx;
        self.mickeys.1 += dy;
        let dt = self.last_ms.map_or(u32::MAX, |t| now.wrapping_sub(t));
        self.last_ms = Some(now);
        let speed = u64::from(dx.unsigned_abs().max(dy.unsigned_abs()))
            .saturating_mul(1000)
            .checked_div(u64::from(dt.max(1)))
            .unwrap_or(0)
            .min(u64::from(u32::MAX)) as u32;
        // Same host time as the last motion: part of its report, split off (by a button).
        let doubled = if dt == 0 {
            self.last_double
        } else {
            speed > self.threshold
        };
        self.last_double = doubled;
        let double = if doubled { 2.0 } else { 1.0 };
        let sx = 8.0 / self.ratio.0 as f32 * self.sensitivity.0 as f32 / 50.0 * double;
        let sy = 16.0 / self.ratio.1 as f32 * self.sensitivity.1 as f32 / 50.0 * double;
        let fx = self.frac.0 + dx as f32 * sx;
        let fy = self.frac.1 + dy as f32 * sy;
        let (px, py) = (fx.trunc() as i32, fy.trunc() as i32);
        self.frac = (fx - px as f32, fy - py as f32);
        let (ox, oy) = (self.x, self.y);
        self.x = (self.x + px).clamp(self.range_x.0, self.range_x.1);
        self.y = (self.y + py).clamp(self.range_y.0, self.range_y.1);
        if (self.x, self.y) != (ox, oy) || dx != 0 || dy != 0 {
            self.events |= 1;
        }
        if mouse_trace() {
            log::info!(
                "mouse: motion t={now} dt={dt} d=({dx},{dy}) speed={speed} x{double} -> ({},{})",
                self.x,
                self.y
            );
        }
    }

    pub fn motion(&mut self, dx: i32, dy: i32) {
        self.motion_at(dx, dy, host::host().time())
    }

    /// Put the pointer at pixel (fx, fy) of the page's `size` (w, h) frame: a touch, or a pointer
    /// without lock (host::Message::MouseTo). The frame maps linearly onto the range (0007h/0008h,
    /// or the reset's 640x200), so a program that reads the position (0003h, the handler's CX/DX)
    /// draws its cursor under the finger and a tap clicks what is there; a mouse has no absolute
    /// position, but a real driver's pointer sits where the user moved it, which is what this
    /// stands for. `mickeys` is the motion counters' share as before (the frame pixels moved since
    /// the last position; none when a finger lands, which must not turn a 3D view: Duke).
    ///
    /// `stage` (a finger landing, for a program opted in with THESEUS_DOS_COUNTER_CURSOR: hw.rs
    /// counter_cursor) for a program that reads the counters (000Bh): the counters are staged
    /// instead (see `staged`), as user32's cursor_to homes a DirectInput cursor: the
    /// way from the range's top-left corner to the pointer is in mickeys at the program's mickey
    /// ratio (000Fh; RBIL INT 33/AX=000Fh: mickeys per 8 pixels, 8 and 16 after a reset), what a
    /// driver's counters would have counted for that motion: twice the pixels vertically by
    /// default. (Sam & Max halves both counters for its 320x200 cursor: the finger's 640x200
    /// point is 2x and 1x of its pixels, which only these ratios give.) Buttons wait for it
    /// (`held_buttons`).
    pub fn place(
        &mut self,
        (fx, fy): (i32, i32),
        (w, h): (u32, u32),
        mickeys: (i32, i32),
        stage: bool,
    ) {
        let map = |f: i32, n: u32, (a, b): (i32, i32)| -> i32 {
            // (i64 from 32-bit values: no overflow; max/min, not clamp: no bounds to cross.)
            let n = i64::from(n.max(1));
            let (a, b) = (i64::from(a), i64::from(b));
            let span = b.saturating_sub(a).saturating_add(1);
            let at = i64::from(f)
                .min(n.saturating_sub(1))
                .max(0)
                .saturating_mul(span)
                .checked_div(n)
                .unwrap_or(0);
            a.saturating_add(at).min(b).max(a) as i32
        };
        self.mickeys.0 = self.mickeys.0.wrapping_add(mickeys.0);
        self.mickeys.1 = self.mickeys.1.wrapping_add(mickeys.1);
        let (x, y) = (map(fx, w, self.range_x), map(fy, h, self.range_y));
        if (x, y) != (self.x, self.y) || mickeys != (0, 0) {
            self.events |= 1;
        }
        (self.x, self.y) = (x, y);
        self.frac = (0.0, 0.0);
        if stage && self.reads_counters {
            super::info_once(
                "int 33h: a finger landing stages synthetic motion counters (top-left, then to \
                 the finger) for a cursor drawn from them (THESEUS_DOS_COUNTER_CURSOR)"
                    .into(),
            );
            let to = |d: i32, ratio: i32, per: i32| -> i32 {
                i64::from(d)
                    .saturating_mul(i64::from(ratio.max(1)))
                    .checked_div(i64::from(per))
                    .unwrap_or(0)
                    .min(i64::from(PIN_MICKEYS))
                    .max(0) as i32
            };
            self.staged.clear();
            self.staged.push_back((-PIN_MICKEYS, -PIN_MICKEYS));
            self.staged.push_back((
                to(x.saturating_sub(self.range_x.0), self.ratio.0, 8),
                to(y.saturating_sub(self.range_y.0), self.ratio.1, 8),
            ));
            self.stage_polls = 0;
            self.events |= 1;
        }
    }

    /// int 33h 000Bh: the motion counters since the last read, or the next staged motion.
    pub fn read_counters(&mut self) -> (i32, i32) {
        self.reads_counters = true;
        let moved = std::mem::take(&mut self.mickeys);
        let Some(step) = self.staged.pop_front() else {
            return moved;
        };
        // (Motion that came while staging is dropped: the staged motion already ends under the
        // finger.)
        if moved != (0, 0) {
            super::info_once(
                "int 33h: motion that came while the counters were staged is dropped".into(),
            );
        }
        if self.staged.is_empty() {
            self.release_held();
        }
        step
    }

    /// A button read (0003h, 0005h, 0006h) while motion is staged: after STAGE_POLLS of them
    /// without the counters read, the program isn't reading them now and gets its buttons.
    fn button_poll(&mut self) {
        if self.staged.is_empty() {
            return;
        }
        self.stage_polls = self.stage_polls.saturating_add(1);
        if self.stage_polls >= STAGE_POLLS {
            super::info_once(format!(
                "int 33h: staged counters ended after {STAGE_POLLS} button reads without 000Bh: \
                 the held buttons go now"
            ));
            self.end_staging();
        }
    }

    /// The program has a handler for buttons (000Ch, a mask with button bits): it takes its
    /// buttons from the handler, not after counter reads it may never make, so staged motion
    /// holds nothing back from it.
    fn handler_poll(&mut self) {
        if self.staged.is_empty() {
            return;
        }
        super::info_once(
            "int 33h: staged counters ended for a button handler (000Ch): the held buttons go \
             now"
            .into(),
        );
        self.end_staging();
    }

    fn end_staging(&mut self) {
        self.staged.clear();
        self.release_held();
    }

    fn release_held(&mut self) {
        for (index, down) in std::mem::take(&mut self.held_buttons) {
            self.button(index, down);
        }
    }

    /// int 33h 07h/08h: the range of x (or y), the bounds in either order; the pointer moves
    /// into it.
    pub fn set_range(&mut self, vertical: bool, a: i32, b: i32) {
        let range = (a.min(b), a.max(b));
        if vertical {
            self.range_y = range;
            self.y = self.y.clamp(range.0, range.1);
        } else {
            self.range_x = range;
            self.x = self.x.clamp(range.0, range.1);
        }
    }

    pub fn button(&mut self, index: usize, down: bool) {
        if !self.staged.is_empty() {
            if self.held_buttons.len() < HELD_MAX {
                // The cursor is still on its way under the finger: the click waits for it.
                self.held_buttons.push((index, down));
                return;
            }
            super::info_once(format!(
                "int 33h: {HELD_MAX} button events held behind staged counters: the staging \
                 ends and they go now"
            ));
            self.end_staging();
        }
        let bit = 1 << index;
        if down && self.held_up & bit != 0 {
            // A held-back release goes first: the program sees this press as a new one.
            self.held_up &= !bit;
            self.unseen &= !bit;
            self.button(index, false);
        }
        if !down && self.unseen & bit != 0 {
            // Not read yet: the button stays down until the program has seen it (seen).
            self.held_up |= bit;
            return;
        }
        if down {
            self.unseen |= bit;
            self.buttons |= bit;
            let p = &mut self.presses[index];
            *p = (p.0.wrapping_add(1), self.x, self.y);
        } else {
            self.buttons &= !bit;
            let r = &mut self.releases[index];
            *r = (r.0.wrapping_add(1), self.x, self.y);
        }
        // Event bits: 1/2 left pressed/released, 3/4 right, 5/6 middle.
        self.events |= 1 << (1 + index * 2 + if down { 0 } else { 1 });
    }

    /// Button events queued behind staged motion.
    #[cfg(test)]
    pub fn held_count(&self) -> usize {
        self.held_buttons.len()
    }

    /// The program read the buttons (0003h, 0005h, its handler): the releases held back for it
    /// happen now.
    pub fn seen(&mut self) {
        self.unseen = 0;
        let held = std::mem::take(&mut self.held_up);
        for index in 0..3 {
            if held & (1 << index) != 0 {
                self.button(index, false);
            }
        }
    }

    /// The cursor to draw over the frame, if shown: its top-left pixel in a 320-pixel mode
    /// (the driver's x is in 640ths) and its shape.
    pub fn cursor(&self) -> Option<((i32, i32), CursorShape)> {
        (self.cursor_flag >= 0).then(|| {
            (
                (
                    self.x / 2 - self.shape.hot.0 as i32,
                    self.y - self.shape.hot.1 as i32,
                ),
                self.shape,
            )
        })
    }
}

/// THESEUS_DOS_MOUSE_TRACE=1: log each motion the driver takes (its speed and whether it was
/// doubled), each 0003h read and each handler call (issue 1868).
pub fn mouse_trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_DOS_MOUSE_TRACE").is_some_and(|v| v != "0"))
}

/// Call the program's mouse event handler (000Ch) if events it asked for happened: a far
/// call (it returns with retf) with AX = the events, BX the buttons, CX/DX the position, SI/DI
/// the motion counters (RBIL INT 33/AX=000Ch). Not again while one runs.
pub fn mouse_events(ctx: &mut Context) {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if RUNNING.load(std::sync::atomic::Ordering::Relaxed) {
        // One runs: the events wait for the next call after it.
        return;
    }
    // A flat program's real-mode code runs in the interpreter (DPMI 0300h-0302h, a reflected
    // IRQ): its handler is protected-mode code, which can't be called from there as a real-mode
    // far call (issue 1725). The events wait until the real-mode code is done.
    if super::dpmi::in_real_code() {
        return;
    }
    let call = {
        let mut st = state();
        let m = &mut st.mouse;
        let Some((mask, seg, ofs)) = m.handler else {
            m.events = 0;
            return;
        };
        // RBIL INT 33/AX=000Ch: mask bits 1-6 are the button presses and releases.
        let buttons_mask = mask & 0x7e != 0;
        if buttons_mask {
            m.handler_poll();
        }
        let events = std::mem::take(&mut m.events) & mask;
        let call = (events != 0).then(|| (events, m.buttons, m.x, m.y, m.mickeys, seg, ofs));
        if call.is_some() && buttons_mask {
            // The handler sees the buttons now; a release held back comes as the next event.
            // (A motion-only handler isn't a button read: 0003h still has to see the press.)
            m.seen();
        }
        call
    };
    let Some((events, buttons, x, y, mickeys, seg, ofs)) = call else {
        return;
    };
    if mouse_trace() {
        log::info!(
            "mouse: handler t={} events={events:x} buttons={buttons} at ({x},{y}) mickeys {mickeys:?}",
            host::host().time()
        );
    }
    if RUNNING.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let saved = (ctx.cpu.regs, ctx.cpu.flags);
    let r = &mut ctx.cpu.regs;
    r.eax = events as u32;
    r.ebx = buttons as u32;
    r.ecx = x as u32 & 0xffff;
    r.edx = y as u32 & 0xffff;
    r.esi = mickeys.0 as u32 & 0xffff;
    r.edi = mickeys.1 as u32 & 0xffff;
    if ctx.cpu.real_mode {
        // A real-mode program's handler: a far procedure at seg:ofs.
        crate::call_far16(ctx, seg, ofs as u16);
    } else {
        super::call_far(ctx, ofs);
    }
    (ctx.cpu.regs, ctx.cpu.flags) = saved;
    RUNNING.store(false, std::sync::atomic::Ordering::Relaxed);
}

pub fn int33(ctx: &mut Context) {
    super::hw::poll_host(ctx);
    let ax = ctx.cpu.regs.get_ax();
    // Which driver functions a program uses (once each): how it reads the mouse decides what a
    // touch must change (the position, the motion counters, the handler's registers).
    static SEEN: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
    if ax < 64 {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if *seen & (1 << ax) == 0 {
            *seen |= 1 << ax;
            log::info!("int 33h {ax:04x}h: first call");
        }
    }

    let mut st = state();
    let m = &mut st.mouse;
    match ax {
        // Reset (0000h hardware and software, 0021h software): installed (AX FFFFh), 3
        // buttons; the cursor hidden, centred, the arrow; no handler; default ratios.
        0x0000 | 0x0021 => {
            log::debug!("int 33h {ax:04x}h: reset");
            *m = Mouse::default();
            ctx.cpu.regs.set_ax(0xffff);
            ctx.cpu.regs.set_bx(3);
        }
        // Show the cursor: the flag counts up to 0, where it shows (drawn over the frame as it
        // is presented, not into video memory: a difference from the real driver, which
        // saves and restores what it covers).
        0x0001 => m.cursor_flag = (m.cursor_flag + 1).min(0),
        // Hide it.
        0x0002 => m.cursor_flag -= 1,
        0x0003 => {
            if mouse_trace() {
                log::info!(
                    "mouse: 0003h t={} -> ({},{}) buttons {}",
                    host::host().time(),
                    m.x,
                    m.y,
                    m.buttons
                );
            }
            ctx.cpu.regs.set_bx(m.buttons);
            ctx.cpu.regs.set_cx(m.x as u16);
            ctx.cpu.regs.set_dx(m.y as u16);
            m.seen();
            m.button_poll();
            drop(st);
            super::idle::poll(ctx, super::idle::Poll::Mouse);
        }
        0x0004 => {
            m.x = ctx.cpu.regs.get_cx() as i16 as i32;
            m.y = ctx.cpu.regs.get_dx() as i16 as i32;
            if mouse_trace() {
                log::info!("mouse: 0004h to ({},{})", m.x, m.y);
            }
        }
        0x0005 | 0x0006 => {
            let b = (ctx.cpu.regs.get_bx() as usize).min(2);
            let (n, x, y) = if ax == 5 {
                std::mem::take(&mut m.presses[b])
            } else {
                std::mem::take(&mut m.releases[b])
            };
            ctx.cpu.regs.set_ax(m.buttons);
            // (A release held back for this read counts in the next 0006h.)
            m.seen();
            m.button_poll();
            ctx.cpu.regs.set_bx(n);
            ctx.cpu.regs.set_cx(x as u16);
            ctx.cpu.regs.set_dx(y as u16);
        }
        // Horizontal/vertical range: cx and dx in either order, as the real drivers take them.
        0x0007 | 0x0008 => {
            let (a, b) = (
                ctx.cpu.regs.get_cx() as i16 as i32,
                ctx.cpu.regs.get_dx() as i16 as i32,
            );
            m.set_range(ax == 8, a, b);
        }
        // The graphics cursor (0009h): BX/CX the hot spot, ES:EDX (ES:DX in real mode) 16
        // words of screen mask then 16 of cursor mask.
        0x0009 => {
            let at = super::lin(ctx, 0, ctx.cpu.regs.edx);
            let word = |i: u32| ctx.memory.read::<u16>(at + i * 2);
            m.shape = CursorShape {
                screen: std::array::from_fn(|i| word(i as u32)),
                cursor: std::array::from_fn(|i| word(16 + i as u32)),
                hot: (ctx.cpu.regs.get_bx() as i16, ctx.cpu.regs.get_cx() as i16),
            };
        }
        // Motion counters since the last call.
        0x000b => {
            let (dx, dy) = m.read_counters();
            ctx.cpu.regs.set_cx(dx.clamp(-32768, 32767) as u16);
            ctx.cpu.regs.set_dx(dy.clamp(-32768, 32767) as u16);
        }
        // The event handler (000Ch): CX the call mask, ES:EDX the handler (DOS/4GW: a
        // protected-mode far procedure; in a real-mode program ES:DX, a real-mode one); a
        // mask of 0 disables it. Called from the host poll (mouse_events).
        0x000c => {
            let mask = ctx.cpu.regs.get_cx();
            let ofs = if ctx.cpu.real_mode {
                ctx.cpu.regs.get_dx() as u32
            } else {
                ctx.cpu.regs.edx
            };
            m.handler = (mask != 0).then(|| (mask, ctx.get_sreg(0), ofs));
            m.events = 0;
        }
        // Mickey/pixel ratio (000Fh): CX horizontal, DX vertical mickeys per 8 pixels.
        0x000f => {
            m.ratio = (
                (ctx.cpu.regs.get_cx() as i32).max(1),
                (ctx.cpu.regs.get_dx() as i32).max(1),
            );
            let ratio = m.ratio;
            drop(st);
            super::info_once(format!(
                "int 33h 000fh: mickey ratio {ratio:?} per 8 pixels"
            ));
        }
        // Double-speed threshold (0013h): DX mickeys a second, 0 the default (64).
        0x0013 => {
            let t = ctx.cpu.regs.get_dx() as u32;
            m.threshold = if t == 0 { 64 } else { t };
            let t = m.threshold;
            drop(st);
            super::info_once(format!(
                "int 33h 0013h: double-speed threshold {t} mickeys/s"
            ));
        }
        // Set sensitivity (001Ah): BX horizontal, CX vertical (1-100), DX the double-speed
        // threshold's.
        0x001a => {
            let c = |v: u16| v.clamp(1, 100);
            m.sensitivity = (
                c(ctx.cpu.regs.get_bx()),
                c(ctx.cpu.regs.get_cx()),
                c(ctx.cpu.regs.get_dx()),
            );
        }
        // Get sensitivity (001Bh).
        0x001b => {
            let (h, v, d) = m.sensitivity;
            ctx.cpu.regs.set_bx(h);
            ctx.cpu.regs.set_cx(v);
            ctx.cpu.regs.set_dx(d);
        }
        // The text cursor, light pen emulation, the exclusion area, the display page: they
        // only matter to a cursor drawn in text modes or on other pages, which isn't done.
        0x000a | 0x000d | 0x000e | 0x0010 | 0x001d => {}
        // Driver version and type (RBIL INT 33/AX=0024h): BX = version (6.26), CH = type
        // (04h PS/2), CL = IRQ (00h for PS/2).
        0x0024 => {
            ctx.cpu.regs.set_bx(0x0626);
            ctx.cpu.regs.set_cx(0x0400);
        }
        _ => {
            drop(st);
            todo_once(format!("int 33h {ax:04x}h"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_range_either_order() {
        let mut m = Mouse::default();
        // Reversed bounds (min > max): stored ordered, and motion doesn't panic.
        m.set_range(false, 600, 100);
        assert_eq!(m.range_x, (100, 600));
        m.set_range(true, 150, -50);
        assert_eq!(m.range_y, (-50, 150));
        m.motion_at(10_000, -10_000, 0);
        assert_eq!((m.x, m.y), (600, -50));
        m.motion_at(-10_000, 10_000, 10_000);
        assert_eq!((m.x, m.y), (100, 150));
        // Mickeys count the full motion regardless of the range.
        assert_eq!(m.mickeys, (0, 0));
        // A new range pulls the pointer into it.
        m.set_range(false, 200, 300);
        assert_eq!(m.x, 200);
    }
}
