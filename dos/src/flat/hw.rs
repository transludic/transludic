//! The PC's hardware as ports: the 8259 PIC, the 8253 PIT, the keyboard controller, CMOS, the
//! VGA registers, the Sound Blaster and DMA; and the host side (input, the ticker that
//! interrupts the program when the next timer tick is due).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::{Context, Memory};

use super::stats::{self, Stat};
use super::{bios, sb, script, state, todo_once};

const PIT_HZ: u64 = 1_193_182;

#[derive(Default)]
pub struct Pic {
    /// Interrupt mask registers (master, slave).
    pub mask: [u8; 2],
    /// IRQs being serviced (until the handler returns).
    in_service: u16,
}

impl Pic {
    fn masked(&self, irq: u8) -> bool {
        if irq < 8 {
            self.mask[0] & (1 << irq) != 0
        } else {
            self.mask[1] & (1 << (irq - 8)) != 0 || self.mask[0] & 4 != 0
        }
    }

    pub fn end_of_interrupt(&mut self, irq: u8) {
        self.in_service &= !(1 << irq);
    }
}

pub struct Pit {
    /// Channel 0's divisor (0 = 65536) and the PIT tick (at 1.193182 MHz) of its last
    /// interrupt.
    divisor: u32,
    last: u64,
    lobyte: Option<u8>,
    latch: Option<u16>,
    latch_hi: bool,
    /// PIT ticks of the timer interrupts delivered: the program's time, which stands still
    /// while it is stopped (scripted input waits by it).
    pub delivered: u64,
}

impl Default for Pit {
    fn default() -> Self {
        Pit {
            divisor: 65536,
            last: 0,
            lobyte: None,
            latch: None,
            latch_hi: false,
            delivered: 0,
        }
    }
}

fn pit_now() -> u64 {
    ns_to_pit(host::host().time_ns())
}

/// Nanoseconds to PIT ticks, without overflow: `ns * PIT_HZ` itself overflows a u64 after
/// about 4.3 hours (which stopped IRQ0 for good).
fn ns_to_pit(ns: u64) -> u64 {
    (ns as u128 * PIT_HZ as u128 / 1_000_000_000) as u64
}

impl Pit {
    fn out(&mut self, port: u16, v: u8) {
        match port {
            0x40 => match self.lobyte.take() {
                Some(lo) => {
                    let d = (v as u32) << 8 | lo as u32;
                    self.divisor = if d == 0 { 65536 } else { d };
                    self.last = pit_now();
                    log::info!(
                        "pit: channel 0 at {:.1} Hz",
                        PIT_HZ as f64 / self.divisor as f64
                    );
                }
                None => self.lobyte = Some(v),
            },
            0x43 => {
                if v >> 6 == 0 {
                    if (v >> 4) & 3 == 0 {
                        // Latch the counter.
                        let elapsed = pit_now().saturating_sub(self.last) % self.divisor as u64;
                        self.latch = Some((self.divisor as u64 - elapsed) as u16);
                        self.latch_hi = false;
                    } else {
                        self.lobyte = None;
                    }
                }
            }
            _ => {} // channels 1 and 2 (the PC speaker)
        }
    }

    fn in_(&mut self, port: u16) -> u8 {
        if port != 0x40 {
            return 0;
        }
        let v = self.latch.unwrap_or_else(|| {
            let elapsed = pit_now().saturating_sub(self.last) % self.divisor as u64;
            (self.divisor as u64 - elapsed) as u16
        });
        if self.latch_hi {
            self.latch = None;
            self.latch_hi = false;
            (v >> 8) as u8
        } else {
            self.latch_hi = true;
            v as u8
        }
    }

    /// Whether a tick is due; consumes it. A backlog of more than a few ticks (the program was
    /// stopped, or interrupts were off) is dropped rather than delivered in a burst.
    fn tick_due(&mut self) -> bool {
        self.tick_due_at(pit_now())
    }

    fn tick_due_at(&mut self, now: u64) -> bool {
        let d = self.divisor as u64;
        if now < self.last + d {
            return false;
        }
        if now > self.last + 8 * d {
            self.last = now.saturating_sub(d);
        }
        self.last += d;
        self.delivered += d;
        true
    }

    /// The program's time in milliseconds: see `delivered`.
    pub fn guest_ms(&self) -> u32 {
        (self.delivered * 1000 / PIT_HZ) as u32
    }

    /// When the next tick is due, in host milliseconds.
    fn next_due_ms(&self) -> u32 {
        ((self.last + self.divisor as u64) * 1000 / PIT_HZ) as u32
    }

    /// When the next tick is due, in host nanoseconds.
    fn next_due_ns(&self) -> u64 {
        ((self.last + self.divisor as u64) as u128 * 1_000_000_000 / PIT_HZ as u128) as u64
    }
}

#[derive(Default)]
pub struct Hardware {
    pub pic: Pic,
    pub pit: Pit,
    /// Scancodes waiting to be delivered through IRQ1 and port 60h.
    pub kbd_queue: VecDeque<u8>,
    pub port60: u8,
    /// The keyboard controller's output buffer is full: port60 holds a byte not yet read.
    kbd_full: bool,
    /// IRQ1's handler is running (from delivery until it returns, whether or not it sent the
    /// EOI first): port 60h reads in it see the delivered byte, not the next one.
    kbd_handler: bool,
    pub cmos_index: u8,
    /// Host time (ms) of the last host poll.
    last_poll: u32,
    /// The pointer's last absolute position (for programs that only see relative motion).
    last_abs: Option<(i32, i32)>,
}

impl Hardware {
    pub fn status(&self) -> String {
        format!(
            "pic mask={:02x?} isr={:04x} pit divisor={} kbd queue={}",
            self.pic.mask,
            self.pic.in_service,
            self.pit.divisor,
            self.kbd_queue.len()
        )
    }

    /// When the timer's next interrupt is due (host ns), if the program takes it.
    pub fn next_tick_ns(&self) -> Option<u64> {
        (!self.pic.masked(0)).then(|| self.pit.next_due_ns())
    }

    /// The next hardware interrupt to deliver, if any: marks it in service.
    pub fn next_irq(&mut self, sb: &mut sb::SoundBlaster, memory: &Memory) -> Option<u8> {
        if self.pic.in_service != 0 {
            return None;
        }
        let mut pick = None;
        if !self.pic.masked(0) && self.pit.tick_due() {
            pick = Some(0);
        } else if !self.pic.masked(1) && !self.kbd_queue.is_empty() {
            self.take_kbd();
            pick = Some(1);
        } else {
            sb.pump(memory, self.pit.delivered);
            // Edge-triggered, as on the ISA bus: once per block. The handler acknowledges it
            // (port 22Eh/22Fh); until then nothing new plays. A masked one stays raised.
            if !self.pic.masked(sb::IRQ) && sb.take_irq() {
                pick = Some(sb::IRQ);
            }
        }
        if let Some(irq) = pick {
            self.pic.in_service |= 1 << irq;
        }
        pick
    }

    /// IRQ1 delivers the next scancode: it moves into the output buffer.
    fn take_kbd(&mut self) {
        if let Some(b) = self.kbd_queue.pop_front() {
            self.port60 = b;
            self.kbd_full = true;
            self.kbd_handler = true;
        }
    }

    /// A hardware interrupt's handler returned (deliver_pending): the implicit end of interrupt.
    pub fn irq_returned(&mut self, irq: u8) {
        self.pic.end_of_interrupt(irq);
        if irq == 1 {
            self.kbd_handler = false;
        }
    }

    /// Whether IRQ1 is being serviced (in service at the PIC, or its handler still running).
    fn kbd_busy(&self) -> bool {
        self.kbd_handler || self.pic.in_service & 2 != 0
    }

    /// Port 60h: the byte in the output buffer, which the read empties. With the buffer
    /// already read and no IRQ1 being serviced, the next queued scancode moves in first:
    /// programs that poll (`while (inp(0x64) & 1) inp(0x60);`, with IRQ1 masked or interrupts
    /// off) drain the queue. In IRQ1's handler, reads see the byte delivered with it, so the
    /// handler sees every key once.
    pub fn read_60(&mut self) -> u8 {
        if !self.kbd_full && !self.kbd_busy() {
            if let Some(b) = self.kbd_queue.pop_front() {
                self.port60 = b;
            }
        }
        self.kbd_full = false;
        self.port60
    }

    /// Port 64h: bit 0 (output buffer full) while port 60h has a byte to read, as read_60
    /// would take it.
    pub fn status_64(&self) -> u8 {
        let more = !self.kbd_busy() && !self.kbd_queue.is_empty();
        if self.kbd_full || more { 0x15 } else { 0x14 }
    }
}

fn cmos(index: u8) -> u8 {
    let bcd = |v: u8| ((v / 10) << 4) | (v % 10);
    let (h, m, s, _) = bios::time();
    let (y, mo, d, wd) = bios::date();
    match index & 0x7f {
        0x00 => bcd(s),
        0x02 => bcd(m),
        0x04 => bcd(h),
        0x06 => wd + 1,
        0x07 => bcd(d),
        0x08 => bcd(mo),
        0x09 => bcd((y % 100) as u8),
        0x32 => bcd((y / 100) as u8),
        0x0a => 0x26,
        0x0b => 0x02,
        0x0c => 0x00,
        0x0d => 0x80,
        0x10 => 0x40, // a 1.44 MB floppy
        0x14 => 0x2f,
        0x15 => 0x80, // 640 KB base memory
        0x16 => 0x02,
        0x17 | 0x30 => 0x00, // extended memory (KB), low
        0x18 | 0x31 => 0xfc, // 63 MB
        _ => 0,
    }
}

/// The VGA's input status register (3DAh): vertical retrace (bit 3) and display disabled
/// (bit 0) at 70 Hz from the host clock, the retrace about a twentieth of the frame.
///
/// Programs wait for the retrace by polling (for its end, then its start). When reads are further
/// apart than the retrace is long (a read can present a frame or run interrupt handlers), they
/// would miss most retraces; so a read after a retrace began since the previous one sees it,
/// unless the previous read already reported one.
///
/// Bit 0 also pulses with each scan line (31.5 kHz, set 4 us of every 31.7 us), which programs
/// poll between palette entries so that writing them causes no snow: Duke waits for its end and
/// then its start before every second entry, 256 waits per palette, and its screen tints (damage, pickups,
/// explosions) set a palette every frame. A browser's clock moves in steps (20 us in WebKit with
/// cross-origin isolation, 1 ms without), and on the host clock alone a wait for the 4 us pulse
/// lasted until a step happened to land in it: 100-200 us per wait, ~20 ms per palette in WebKit
/// (~250 ms with a 1 ms clock), which held Duke at ~35 frames a second whenever the screen was
/// tinted. So each read also moves the scan line's clock by the pulse's width: a poll can't step
/// over the pulse, a wait takes at most 8 reads however coarse the clock, and a palette takes
/// 1.5-4 ms, about what it took on the hardware.
fn vga_status() -> u8 {
    use std::sync::atomic::AtomicU64;
    // The frame of the last read, and whether that read reported the retrace (bit 63).
    static LAST: AtomicU64 = AtomicU64::new(0);
    // Reads so far: 4 us each on the scan line's clock.
    static READS: AtomicU64 = AtomicU64::new(0);
    const FRAME_NS: u64 = 14_285_714;
    const LINE_NS: u64 = 31_746;
    const PULSE_NS: u64 = 4_000;
    let now = host::host().time_ns() as u64;
    let (frame, t) = (now / FRAME_NS, now % FRAME_NS);
    let line = (t + READS.fetch_add(1, Ordering::Relaxed) * PULSE_NS) % LINE_NS;
    let last = LAST.load(Ordering::Relaxed);
    let missed = frame != (last & !(1 << 63)) && last >> 63 == 0;
    let v = if t < 700_000 || missed {
        0x09
    } else if line < PULSE_NS {
        0x01
    } else {
        0x00
    };
    LAST.store(frame | ((v as u64 & 8) << 60), Ordering::Relaxed);
    v
}

pub fn port_in(ctx: &mut Context, port: u16, size: usize) -> u32 {
    if size == 16 {
        let lo = port_in(ctx, port, 8);
        let hi = port_in(ctx, port + 1, 8);
        return lo | hi << 8;
    }
    crate::services::note_port(port, false);
    if stats::on() {
        match port {
            0x3da | 0x3ba => stats::count(Stat::Retrace),
            0x40..=0x42 => stats::count(Stat::Pit),
            0x60 | 0x64 => stats::count(Stat::Kbd),
            0x61 => stats::count(Stat::Port61),
            _ => {}
        }
    }
    let mut st = state();
    let v: u8 = match port {
        0x00..=0x0f | 0x80..=0x8f | 0xc0..=0xdf => st.sb.dma.in_(port),
        0x20 | 0xa0 => 0,
        0x21 => st.hw.pic.mask[0],
        0xa1 => st.hw.pic.mask[1],
        0x40..=0x43 => st.hw.pit.in_(port),
        0x60 => st.hw.read_60(),
        // Port B (speaker, refresh toggle).
        0x61 => {
            let t = host::host().time_ns() as u64 / 15_000;
            ((t & 1) << 4) as u8
        }
        // Keyboard controller status: output buffer full while a byte waits.
        0x64 => st.hw.status_64(),
        0x71 => cmos(st.hw.cmos_index),
        // The FM chip: AdLib ports, and the card's own (220h-223h, 228h-229h).
        0x388..=0x38b | 0x220..=0x223 | 0x228 | 0x229 => st.sb.fm.read(port),
        0x224..=0x22f => st.sb.in_(port),
        0x3c4 => st.vga.seq_index,
        0x3c5 => st.vga.seq[(st.vga.seq_index & 7) as usize],
        0x3c7..=0x3c9 => st.vga.dac_in(port),
        0x3cc => 0x63, // misc output: color
        0x3ce => st.vga.gc_index,
        0x3cf => st.vga.gc[(st.vga.gc_index as usize).min(8)],
        0x3d4 => st.vga.crtc_index,
        0x3d5 => st.vga.crtc[(st.vga.crtc_index & 0x1f) as usize],
        0x3da | 0x3ba => {
            st.vga.attr_flip = false;
            drop(st);
            // Programs spin on the retrace: let time pass for them.
            super::deliver_pending(ctx);
            return vga_status() as u32;
        }
        0x3c0 => st.vga.attr_index,
        0x3c1 => 0,
        0x3c2 => 0,
        // The game port: no joystick.
        0x201 => 0xff,
        // MPU-401, GUS and others: nothing there.
        0x330 | 0x331 => 0xff,
        _ => {
            drop(st);
            todo_once(format!("in {port:04x}h"));
            return 0xff;
        }
    };
    v as u32
}

pub fn port_out(ctx: &mut Context, port: u16, size: usize, value: u32) {
    if size == 16 {
        port_out(ctx, port, 8, value & 0xff);
        port_out(ctx, port + 1, 8, (value >> 8) & 0xff);
        return;
    }
    let v = value as u8;
    crate::services::note_port(port, true);
    let mut st = state();
    match port {
        0x00..=0x0f | 0x80..=0x8f | 0xc0..=0xdf => st.sb.dma.out(port, v),
        // EOI (and other PIC commands).
        0x20 | 0xa0 => {
            if v & 0x20 != 0 {
                let base = if port == 0xa0 { 8 } else { 0 };
                let isr = st.hw.pic.in_service >> base & 0xff;
                if isr != 0 {
                    let irq = base + isr.trailing_zeros() as u8;
                    st.hw.pic.end_of_interrupt(irq);
                }
            }
        }
        0x21 => st.hw.pic.mask[0] = v,
        0xa1 => st.hw.pic.mask[1] = v,
        0x40..=0x43 => {
            st.hw.pit.out(port, v);
            let hw = &st.hw;
            update_ticker(hw);
        }
        0x60 | 0x64 => {} // keyboard LEDs and commands
        0x61 => {}
        0x70 => st.hw.cmos_index = v,
        0x71 => {}
        0x388..=0x38b | 0x220..=0x223 | 0x228 | 0x229 => {
            let ticks = st.hw.pit.delivered;
            st.sb.fm.write(port, v, ticks)
        }
        0x224..=0x22f => st.sb.out(port, v),
        0x3c0 => {
            if !st.vga.attr_flip {
                st.vga.attr_index = v;
            }
            st.vga.attr_flip = !st.vga.attr_flip;
        }
        0x3c2 => {}
        0x3c4 => st.vga.seq_index = v,
        0x3c5 => {
            let i = (st.vga.seq_index & 7) as usize;
            st.vga.seq[i] = v;
        }
        0x3c6 => {} // DAC mask
        0x3c7..=0x3c9 => st.vga.dac_out(port, v),
        0x3ce => st.vga.gc_index = v,
        0x3cf => {
            let i = (st.vga.gc_index as usize).min(8);
            st.vga.gc[i] = v;
        }
        0x3d4 => st.vga.crtc_index = v,
        0x3d5 => {
            let i = (st.vga.crtc_index & 0x1f) as usize;
            st.vga.crtc[i] = v;
        }
        0x201 | 0x330 | 0x331 | 0x378 => {}
        _ => {
            drop(st);
            todo_once(format!("out {port:04x}h"));
        }
    }
}

/// When the program's next timer tick is due (host ms + 1, 0 for none): the host's ticker
/// requests a runtime interrupt then (see runtime::interrupt).
static DUE: AtomicU32 = AtomicU32::new(0);

pub fn start_ticker() {
    host::host().start_ticker(&runtime::interrupt::MAX_DEPTH, &DUE, 0);
}

pub fn update_ticker(hw: &Hardware) {
    // Ticks of the 18.2 Hz BIOS default come due too, but only matter once the program
    // reprogrammed the timer; either way the ticker drives the frame presentation and input.
    let due = hw
        .pit
        .next_due_ms()
        .min(host::host().time().wrapping_add(15));
    DUE.store(due.wrapping_add(1), Ordering::Relaxed);
}

/// A key's ASCII code for the BIOS buffer (unshifted US layout).
fn ascii(scan: u8, shift: bool) -> u8 {
    const ROW: &[u8; 0x3a] =
        b"\0\x1b1234567890-=\x08\tqwertyuiop[]\r\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
    const SHIFTED: &[u8; 0x3a] =
        b"\0\x1b!@#$%^&*()_+\x08\tQWERTYUIOP{}\r\0ASDFGHJKL:\"~\0|ZXCVBNM<>?\0*\0 ";
    let t = if shift { SHIFTED } else { ROW };
    t.get(scan as usize).copied().unwrap_or(0)
}

/// Take the host's input (and scripted input): keys become scancodes for IRQ1 and the BIOS
/// buffer; the mouse moves the driver's state. Also presents the frame and feeds audio. At
/// most every few milliseconds.
pub fn poll_host(ctx: &mut Context) {
    let now = host::host().time();
    {
        let mut st = state();
        if now.wrapping_sub(st.hw.last_poll) < 4 {
            return;
        }
        st.hw.last_poll = now;
    }
    let guest_ms = state().hw.pit.guest_ms();
    let mut msgs = script::due_events(guest_ms);
    while let Some(m) = host::host().poll() {
        msgs.push(m);
    }
    let mut st = state();
    for msg in msgs {
        let up = matches!(msg, host::Message::KeyUp(_) | host::Message::MouseUp(_));
        match msg {
            host::Message::KeyDown(k) | host::Message::KeyUp(k) => {
                if k.extended {
                    st.hw.kbd_queue.push_back(0xe0);
                }
                st.hw
                    .kbd_queue
                    .push_back(k.scancode | if up { 0x80 } else { 0 });
                // Shift state for the BIOS (0040:0017).
                let bit = match k.scancode {
                    0x2a => 2,
                    0x36 => 1,
                    0x1d => 4,
                    0x38 => 8,
                    _ => 0,
                };
                let flags = ctx.memory.read::<u8>(0x417);
                ctx.memory
                    .write::<u8>(0x417, if up { flags & !bit } else { flags | bit });
                if !up && st.bios_keys.len() < 16 {
                    let a = ascii(k.scancode, flags & 3 != 0);
                    st.bios_keys.push_back((k.scancode, a));
                }
            }
            host::Message::MouseMotion(dx, dy) => st.mouse.motion(dx, dy),
            host::Message::MouseMove(m) => {
                if m.x != host::AT_CURSOR {
                    let (x, y) = (m.x as i32, m.y as i32);
                    if let Some((lx, ly)) = st.hw.last_abs {
                        st.mouse.motion(x - lx, y - ly);
                    }
                    st.hw.last_abs = Some((x, y));
                }
            }
            // A touch or a pointer without lock, at a frame pixel: motion from the last
            // position, except when homed (a finger landing), which must not turn the view.
            // A fresh reference (the pointer entered, the page came back): no motion.
            host::Message::MouseRebase { x, y } => st.hw.last_abs = Some((x, y)),
            host::Message::MouseTo { x, y, home } => {
                if let Some((lx, ly)) = st.hw.last_abs.filter(|_| !home) {
                    st.mouse.motion(x - lx, y - ly);
                }
                st.hw.last_abs = Some((x, y));
            }
            host::Message::MouseDown(m) | host::Message::MouseUp(m) => {
                let down = !up;
                let index = if m.button.contains(host::MouseButton::Right) {
                    1
                } else if m.button.contains(host::MouseButton::Middle) {
                    2
                } else {
                    0
                };
                st.mouse.button(index, down);
            }
            #[cfg(not(target_family = "wasm"))]
            host::Message::Quit => {
                drop(st);
                super::exit(0);
            }
            _ => {}
        }
    }
    let st = &mut *st;
    st.vga.present(&ctx.memory, now, false);
    #[cfg(not(target_family = "wasm"))]
    if let Some(first) = trace_mem(&ctx.memory, st.vga.frames) {
        trace_shot(&st.vga, &ctx.memory, first, st.vga.frames);
    }
    let ticks = st.hw.pit.delivered;
    st.sb.pump(&ctx.memory, ticks);
    stats::log(now);
}

/// The program finished a frame (pace.rs): present it now (and trace it).
pub fn present_frame(ctx: &mut Context, now: u32) {
    let mut st = state();
    let st = &mut *st;
    st.vga.frame_done(&ctx.memory, now);
    #[cfg(not(target_family = "wasm"))]
    if let Some(first) = trace_mem(&ctx.memory, st.vga.frames) {
        trace_shot(&st.vga, &ctx.memory, first, st.vga.frames);
    }
}

/// THESEUS_TRACE_MEM=<file>:<hex addr>,... (native runs, debugging): after each frame presented,
/// a line with the frame number and the u32s at those addresses, when they changed: e.g. a
/// demo's remaining input count and the player's position, to compare runs. Returns the first
/// value when the line is written.
#[cfg(not(target_family = "wasm"))]
fn trace_mem(memory: &Memory, frame: u64) -> Option<u32> {
    use std::io::Write;
    struct Trace {
        file: std::fs::File,
        addrs: Vec<u32>,
        last: Vec<u32>,
    }
    static TRACE: std::sync::Mutex<Option<Option<Trace>>> = std::sync::Mutex::new(None);
    let mut t = TRACE.lock().unwrap();
    let t = t.get_or_insert_with(|| {
        let spec = host::env_var("THESEUS_TRACE_MEM")?;
        let (path, addrs) = spec.rsplit_once(':')?;
        let addrs = addrs
            .split(',')
            .filter_map(|a| u32::from_str_radix(a.trim_start_matches("0x"), 16).ok())
            .collect();
        Some(Trace {
            file: std::fs::File::create(path).ok()?,
            addrs,
            last: Vec::new(),
        })
    });
    let t = t.as_mut()?;
    let vals: Vec<u32> = t.addrs.iter().map(|&a| memory.read::<u32>(a)).collect();
    if vals == t.last {
        return None;
    }
    let line: Vec<String> = vals.iter().map(|v| (*v as i32).to_string()).collect();
    let _ = writeln!(t.file, "{frame} {}", line.join(" "));
    t.last = vals;
    t.last.first().copied()
}

/// THESEUS_TRACE_SHOT=<n>:<dir> (with THESEUS_TRACE_MEM): the frame, as
/// <dir>/f<frame>-v<value>.ppm,
/// whenever the first traced value changes to one in 1..=n (e.g. a demo's last inputs);
/// `<n>/<step>:<dir>` only to multiples of step.
#[cfg(not(target_family = "wasm"))]
fn trace_shot(vga: &super::vga::Vga, memory: &Memory, first: u32, frame: u64) {
    let Some(spec) = host::env_var("THESEUS_TRACE_SHOT") else {
        return;
    };
    let Some((n, dir)) = spec.split_once(':') else {
        return;
    };
    // <n>/<step>: only values that are multiples of step.
    let (n, step) = n.split_once('/').unwrap_or((n, "1"));
    let step = step.parse::<u32>().unwrap_or(1).max(1);
    if (1..=n.parse::<u32>().unwrap_or(0)).contains(&first) && first % step == 0 {
        let _ = std::fs::write(
            format!("{dir}/f{frame:06}-v{first:05}.ppm"),
            vga.ppm(memory),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ns_to_pit_no_overflow() {
        // The old product overflowed at ~4.3 h; check far beyond it, and that it agrees with it
        // below.
        assert_eq!(ns_to_pit(0), 0);
        assert_eq!(ns_to_pit(1_000_000_000), PIT_HZ);
        let small = 3_600_000_000_000u64; // 1 h
        assert_eq!(ns_to_pit(small), small * PIT_HZ / 1_000_000_000);
        let five_h = 5 * 3_600_000_000_000u64;
        assert!(five_h.checked_mul(PIT_HZ).is_none());
        assert_eq!(ns_to_pit(five_h), 5 * 3600 * PIT_HZ);
        let year = 365 * 24 * 3_600_000_000_000u64;
        assert_eq!(ns_to_pit(year), 365 * 24 * 3600 * PIT_HZ);
        // Monotonic across the old overflow point.
        let edge = u64::MAX / PIT_HZ;
        assert!(ns_to_pit(edge + 1) >= ns_to_pit(edge));
    }

    /// IRQ1's delivery as next_irq does it (without the PIT and the Sound Blaster).
    fn deliver_kbd(hw: &mut Hardware) -> Option<u8> {
        if hw.pic.in_service != 0 || hw.kbd_queue.is_empty() {
            return None;
        }
        hw.take_kbd();
        hw.pic.in_service |= 2;
        Some(hw.port60)
    }

    #[test]
    fn kbd_polling_drains_queue() {
        let mut hw = Hardware::default();
        assert_eq!(hw.status_64() & 1, 0);
        hw.kbd_queue.extend([0x1e, 0x9e, 0x1c]);
        let mut seen = Vec::new();
        let mut n = 0;
        while hw.status_64() & 1 != 0 {
            seen.push(hw.read_60());
            n += 1;
            assert!(n < 10, "spins");
        }
        assert_eq!(seen, [0x1e, 0x9e, 0x1c]);
        assert!(hw.kbd_queue.is_empty());
        // Reading again repeats the last byte, as the hardware does.
        assert_eq!(hw.read_60(), 0x1c);
    }

    #[test]
    fn kbd_irq_sees_every_key_once() {
        let mut hw = Hardware::default();
        hw.kbd_queue.extend([0x1e, 0x9e, 0x1c]);
        let mut seen = Vec::new();
        // Handler: read 60h, then EOI (port 20h), reading 60h again and polling 64h after it.
        while let Some(_) = deliver_kbd(&mut hw) {
            assert_eq!(hw.status_64() & 1, 1);
            seen.push(hw.read_60());
            assert_eq!(hw.status_64() & 1, 0); // in the handler: the next waits for IRQ1
            hw.pic.end_of_interrupt(1);
            assert_eq!(hw.read_60(), *seen.last().unwrap());
            while hw.status_64() & 1 != 0 {
                hw.read_60();
            }
            hw.irq_returned(1);
        }
        assert_eq!(seen, [0x1e, 0x9e, 0x1c]);
        // The other order: EOI first, then the read.
        hw.kbd_queue.extend([0x2a, 0xaa]);
        let mut seen = Vec::new();
        while let Some(_) = deliver_kbd(&mut hw) {
            hw.pic.end_of_interrupt(1);
            seen.push(hw.read_60());
            seen.push(hw.read_60());
            hw.irq_returned(1);
        }
        assert_eq!(seen, [0x2a, 0x2a, 0xaa, 0xaa]);
    }

    #[test]
    fn ticks_continue_past_old_overflow() {
        // A 120 Hz timer keeps ticking at a faked host time of 5 h (and on past the point where
        // the old product wrapped to small values).
        let mut pit = Pit {
            divisor: 9943,
            ..Default::default()
        };
        let start = 5 * 3_600_000_000_000u64;
        let mut ticks = 0;
        for ms in 0..1000u64 {
            if pit.tick_due_at(ns_to_pit(start + ms * 1_000_000)) {
                ticks += 1;
            }
        }
        // The first call drops the backlog; then ~120 in the second.
        assert!((118..=122).contains(&ticks), "{ticks}");
    }
}
