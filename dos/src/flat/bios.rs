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
            state().vga.set_mode(mode, al & 0x80 == 0, &mut ctx.memory);
            // The BIOS data area: the mode and its text columns.
            ctx.memory.write::<u8>(0x449, mode);
            ctx.memory.write::<u16>(0x44a, columns(mode) as u16);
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

/// int 10h 4Fxx, function `al`; `buf` the linear address of es:di.
fn vbe(ctx: &mut Context, al: u8, buf: u32) {
    use super::vga::{LFB_PHYS, VESA_MODES, VRAM, Vesa};
    if !super::vga::vesa_available() {
        todo_once("int 10h 4Fh (VESA): no room for a framebuffer in guest memory".into());
        ctx.cpu.regs.set_ax(0x014f);
        return;
    }
    let mode_of = |m: u16| VESA_MODES.iter().find(|v| v.0 == m & 0x1ff).copied();
    let m = &mut ctx.memory;
    let ok = match al {
        // Controller info (VbeInfoBlock, 512 bytes if the caller asked for "VBE2").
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
                true
            }
            None => false,
        },
        // Set mode bx (bit 14: linear framebuffer, bit 15: don't clear).
        0x02 => {
            let bx = ctx.cpu.regs.get_bx();
            if bx & 0x1ff < 0x100 {
                state()
                    .vga
                    .set_mode(bx as u8 & 0x7f, bx & 0x8000 == 0, &mut ctx.memory);
                true
            } else if let Some((mode, width, height)) = mode_of(bx) {
                if bx & 0x4000 == 0 {
                    todo_once(
                        "VBE banked (windowed) access: only the linear framebuffer is emulated"
                            .into(),
                    );
                }
                let v = Vesa {
                    mode,
                    width,
                    height,
                    start: 0,
                };
                state().vga.set_vesa(v, bx & 0x8000 == 0, &mut ctx.memory);
                true
            } else {
                false
            }
        }
        0x03 => {
            let st = state();
            let mode = st.vga.vesa.map_or(st.vga.mode as u16, |v| v.mode | 0x4000);
            drop(st);
            ctx.cpu.regs.set_bx(mode);
            true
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
            let (scan, ascii) = wait_key(ctx);
            ctx.cpu.regs.set_ah(scan);
            ctx.cpu.regs.set_al(ascii);
        }
        0x01 | 0x11 => {
            super::hw::poll_host(ctx);
            match state().bios_keys.front().copied() {
                Some((scan, ascii)) => {
                    ctx.cpu.regs.set_ah(scan);
                    ctx.cpu.regs.set_al(ascii);
                    ctx.cpu.flags.remove(runtime::Flags::ZF);
                }
                None => ctx.cpu.flags.insert(runtime::Flags::ZF),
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
        // MS Windows - get device API entry point (BX = VxD ID): ES:DI = 0000h:0000h, none.
        0x1684 => {
            ctx.set_sreg(0, 0);
            ctx.cpu.regs.edi = 0;
        }
        // DPMI - detect mode: AX = 0000h, in protected mode under DPMI (as the program is).
        0x1686 => ctx.cpu.regs.set_ax(0),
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
        // Ticks since midnight.
        0x00 => {
            let (h, m, s, cs) = time();
            let secs = h as f64 * 3600.0 + m as f64 * 60.0 + s as f64 + cs as f64 / 100.0;
            let ticks = (secs * 18.2065) as u32;
            ctx.cpu.regs.set_cx((ticks >> 16) as u16);
            ctx.cpu.regs.set_dx(ticks as u16);
            ctx.cpu.regs.set_al(0);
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

fn bcd(v: u8) -> u8 {
    ((v / 10) << 4) | (v % 10)
}

/// The mouse driver's state.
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
}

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
        }
    }
}

impl Mouse {
    pub fn motion(&mut self, dx: i32, dy: i32) {
        self.mickeys.0 += dx;
        self.mickeys.1 += dy;
        self.x = (self.x + dx).clamp(self.range_x.0, self.range_x.1);
        self.y = (self.y + dy).clamp(self.range_y.0, self.range_y.1);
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
        let bit = 1 << index;
        if down {
            self.buttons |= bit;
            let p = &mut self.presses[index];
            *p = (p.0.wrapping_add(1), self.x, self.y);
        } else {
            self.buttons &= !bit;
            let r = &mut self.releases[index];
            *r = (r.0.wrapping_add(1), self.x, self.y);
        }
    }
}

pub fn int33(ctx: &mut Context) {
    super::hw::poll_host(ctx);
    let ax = ctx.cpu.regs.get_ax();

    let mut st = state();
    let m = &mut st.mouse;
    match ax {
        // Reset: installed, 3 buttons.
        0x0000 | 0x0021 => {
            *m = Mouse::default();
            ctx.cpu.regs.set_ax(0xffff);
            ctx.cpu.regs.set_bx(3);
        }
        // Show the cursor, call an event handler, mickey/pixel ratio, double-speed threshold,
        // sensitivity: not emulated (no cursor is drawn, no handler called, motion is the
        // host's), logged.
        0x0001 | 0x000c | 0x000f | 0x0013 | 0x001a => {
            drop(st);
            todo_once(format!("int 33h {ax:04x}h (not emulated)"));
        }
        // Hide the cursor: none is drawn.
        0x0002 => {}
        0x0003 => {
            ctx.cpu.regs.set_bx(m.buttons);
            ctx.cpu.regs.set_cx(m.x as u16);
            ctx.cpu.regs.set_dx(m.y as u16);
        }
        0x0004 => {
            m.x = ctx.cpu.regs.get_cx() as i16 as i32;
            m.y = ctx.cpu.regs.get_dx() as i16 as i32;
        }
        0x0005 | 0x0006 => {
            let b = (ctx.cpu.regs.get_bx() as usize).min(2);
            let (n, x, y) = if ax == 5 {
                std::mem::take(&mut m.presses[b])
            } else {
                std::mem::take(&mut m.releases[b])
            };
            ctx.cpu.regs.set_ax(m.buttons);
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
        // Motion counters since the last call.
        0x000b => {
            let (dx, dy) = std::mem::take(&mut m.mickeys);
            ctx.cpu.regs.set_cx(dx.clamp(-32768, 32767) as u16);
            ctx.cpu.regs.set_dx(dy.clamp(-32768, 32767) as u16);
        }
        // Cursor shapes, light pen emulation, the exclusion area, the display page: they only
        // change how the cursor would be drawn, and none is.
        0x0009 | 0x000a | 0x000d | 0x000e | 0x0010 | 0x001d => {}
        // Driver version and type (RBIL INT 33/AX=0024h): BX = version (6.26), CH = type
        // (04h PS/2), CL = IRQ (00h for PS/2).
        0x0024 => {
            ctx.cpu.regs.set_bx(0x0626);
            ctx.cpu.regs.set_cx(0x0400);
        }
        0x001b => {
            ctx.cpu.regs.set_bx(50);
            ctx.cpu.regs.set_cx(50);
            ctx.cpu.regs.set_dx(50);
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
        m.motion(10_000, -10_000);
        assert_eq!((m.x, m.y), (600, -50));
        m.motion(-10_000, 10_000);
        assert_eq!((m.x, m.y), (100, 150));
        // Mickeys count the full motion regardless of the range.
        assert_eq!(m.mickeys, (0, 0));
        // A new range pulls the pointer into it.
        m.set_range(false, 200, 300);
        assert_eq!(m.x, 200);
    }
}
