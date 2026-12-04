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
            ctx.memory.write::<u8>(0x449, mode);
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
        0x0f => {
            ctx.cpu.regs.set_al(state().vga.mode);
            ctx.cpu.regs.set_ah(80);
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
        // VESA BIOS extensions: not present (the program falls back to VGA modes).
        0x4f => {
            todo_once(format!("int 10h 4f{al:02x}h (VESA): not supported"));
            ctx.cpu.regs.set_ax(0x014f);
        }
        _ => todo_once(format!("int 10h {ah:02x}h (al={al:02x})")),
    }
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
        0x03 | 0x05 => {}
        _ => todo_once(format!("int 16h {ah:02x}h")),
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
        0x0001 | 0x0002 => {}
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
        0x0007 => {
            m.range_x = (
                ctx.cpu.regs.get_cx() as i16 as i32,
                ctx.cpu.regs.get_dx() as i16 as i32,
            )
        }
        0x0008 => {
            m.range_y = (
                ctx.cpu.regs.get_cx() as i16 as i32,
                ctx.cpu.regs.get_dx() as i16 as i32,
            )
        }
        // Motion counters since the last call.
        0x000b => {
            let (dx, dy) = std::mem::take(&mut m.mickeys);
            ctx.cpu.regs.set_cx(dx.clamp(-32768, 32767) as u16);
            ctx.cpu.regs.set_dx(dy.clamp(-32768, 32767) as u16);
        }
        0x0007..=0x0010 | 0x0013 | 0x001a | 0x001d | 0x0024 => {
            if ax == 0x0024 {
                ctx.cpu.regs.set_bx(0x0626); // version 6.26
                ctx.cpu.regs.set_cx(0x0400); // PS/2
            }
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
