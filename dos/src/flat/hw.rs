//! The PC's hardware as ports: the 8259 PIC, the 8253 PIT, the keyboard controller, CMOS, the
//! VGA registers, the Sound Blaster and DMA; and the host side (input, the ticker that
//! interrupts the program when the next timer tick is due).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::{Context, Memory};

use super::stats::{self, Stat};
use super::{bios, sb, script, state, todo_once};

const PIT_HZ: u64 = 1_193_182;

/// The two 8259A interrupt controllers (master at 20h/21h, slave at A0h/A1h). Reference: the
/// Intel 8259A datasheet (ICW1-4, OCW1-3).
#[derive(Default)]
pub struct Pic {
    /// Interrupt mask registers (OCW1: master, slave).
    pub mask: [u8; 2],
    /// IRQs being serviced (until the handler returns).
    in_service: u16,
    /// OCW3's read register select: port 20h/A0h reads the ISR (true) or the IRR (false).
    read_isr: [bool; 2],
    /// An initialization sequence (ICW1 written): the ICWs still to come on the data port
    /// (2 = ICW2 next; 3 = ICW3; 4 = ICW4), and whether ICW3 and ICW4 are part of it.
    icw: [Option<(u8, bool, bool)>; 2],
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

    /// A write to the command port (20h, A0h) of controller `chip` (0 master, 1 slave).
    fn command(&mut self, chip: usize, v: u8) {
        let base = chip as u8 * 8;
        if v & 0x10 != 0 {
            // ICW1: start initialization. The IMR is cleared; ICW2 (and ICW3 unless single,
            // bit 1; ICW4 if bit 0) follow on the data port.
            self.mask[chip] = 0;
            self.in_service &= !(0xff << base);
            self.read_isr[chip] = false;
            self.icw[chip] = Some((2, v & 2 == 0, v & 1 != 0));
        } else if v & 0x08 == 0 {
            // OCW2: bits 7-5 R, SL, EOI; bits 2-0 the level for the specific forms.
            match v & 0xe0 {
                // Non-specific EOI (and rotate on non-specific EOI): the highest-priority IRQ
                // in service on this chip.
                0x20 | 0xa0 => {
                    let isr = self.in_service >> base & 0xff;
                    if isr != 0 {
                        self.end_of_interrupt(base + isr.trailing_zeros() as u8);
                    }
                }
                // Specific EOI (and rotate on specific EOI): level L2-L0.
                0x60 | 0xe0 => self.end_of_interrupt(base + (v & 7)),
                // No operation.
                0x40 => {}
                // Priority rotation (automatic, or set lowest priority): fixed priority here.
                _ => todo_once(format!("8259 OCW2 {v:02x}h (priority rotation)")),
            }
        } else {
            // OCW3: bit 1 = read register command, bit 0 = which (1 ISR, 0 IRR).
            if v & 2 != 0 {
                self.read_isr[chip] = v & 1 != 0;
            }
            if v & 0x44 != 0 {
                todo_once(format!("8259 OCW3 {v:02x}h (poll or special mask mode)"));
            }
        }
    }

    /// A write to the data port (21h, A1h): an ICW during initialization, else the mask (OCW1).
    fn data(&mut self, chip: usize, v: u8) {
        match self.icw[chip] {
            Some((2, icw3, icw4)) => {
                // ICW2: the vector base. The vectors stay at the PC's 08h and 70h.
                let default = if chip == 0 { 0x08 } else { 0x70 };
                if v & 0xf8 != default {
                    todo_once(format!(
                        "8259 ICW2: IRQ{} vectors moved to {v:02x}h (not emulated)",
                        chip * 8
                    ));
                }
                self.icw[chip] = match (icw3, icw4) {
                    (true, _) => Some((3, icw3, icw4)),
                    (false, true) => Some((4, icw3, icw4)),
                    (false, false) => None,
                };
            }
            Some((3, icw3, icw4)) => {
                self.icw[chip] = if icw4 { Some((4, icw3, icw4)) } else { None };
            }
            Some(_) => {
                // ICW4: 8086 mode expected; automatic EOI isn't emulated.
                if v & 2 != 0 {
                    todo_once("8259 ICW4: automatic EOI (not emulated)".into());
                }
                self.icw[chip] = None;
            }
            None => self.mask[chip] = v,
        }
    }

    /// A read of the command port: the IRR or the ISR, as OCW3 selected. The IRR shows the
    /// requests known without consuming them: the keyboard's queue (IRQ1).
    fn read(&self, chip: usize, kbd_waiting: bool) -> u8 {
        if self.read_isr[chip] {
            (self.in_service >> (chip * 8)) as u8
        } else if chip == 0 && kbd_waiting {
            0x02
        } else {
            0
        }
    }
}

/// One 8253/8254 counter's programming: its access mode (control word bits 5-4: 1 the low
/// byte, 2 the high byte, 3 low then high), mode (bits 3-1), the byte pending of a low/high
/// write, a latched count and which byte of a low/high read is next. Reference: the Intel 8254
/// datasheet.
#[derive(Clone, Copy)]
struct Access {
    access: u8,
    mode: u8,
    lobyte: Option<u8>,
    latch: Option<u16>,
    read_hi: bool,
}

impl Default for Access {
    fn default() -> Self {
        Access {
            access: 3,
            mode: 3,
            lobyte: None,
            latch: None,
            read_hi: false,
        }
    }
}

impl Access {
    /// A control word for this counter (not a latch command): access and mode, and the
    /// byte sequences start over.
    fn control(&mut self, v: u8) {
        self.access = (v >> 4) & 3;
        self.mode = match (v >> 1) & 7 {
            6 => 2,
            7 => 3,
            m => m,
        };
        self.lobyte = None;
        self.latch = None;
        self.read_hi = false;
    }

    /// A data write: the new count (0 = 65536) once complete.
    fn write(&mut self, v: u8) -> Option<u32> {
        let d = match self.access {
            1 => v as u32,
            2 => (v as u32) << 8,
            _ => match self.lobyte.take() {
                Some(lo) => (v as u32) << 8 | lo as u32,
                None => {
                    self.lobyte = Some(v);
                    return None;
                }
            },
        };
        Some(if d == 0 { 65536 } else { d })
    }

    /// A data read of count `now` (the latched one if latched).
    fn read(&mut self, now: u16) -> u8 {
        let v = self.latch.unwrap_or(now);
        match self.access {
            1 => {
                self.latch = None;
                v as u8
            }
            2 => {
                self.latch = None;
                (v >> 8) as u8
            }
            _ => {
                if self.read_hi {
                    self.latch = None;
                    self.read_hi = false;
                    (v >> 8) as u8
                } else {
                    self.read_hi = true;
                    v as u8
                }
            }
        }
    }
}

pub struct Pit {
    /// Channel 0's divisor (0 = 65536) and the PIT tick (at 1.193182 MHz) of its last
    /// interrupt.
    divisor: u32,
    last: u64,
    ch0: Access,
    /// Channel 2 (the speaker's, gated by port 61h bit 0): its count, when it was loaded or
    /// its gate rose, and its programming. Programs time short delays on its output (61h bit 5).
    ch2_divisor: u32,
    ch2_start: u64,
    ch2: Access,
    /// Channel 2's gate (port 61h bit 0), and its count held while the gate is low: the 8254
    /// doesn't count then (DOSBox timer.cpp read_counter returns last_counter while !gate,
    /// set_gate captures it as the gate falls).
    ch2_gate: bool,
    ch2_held: u16,
    /// PIT ticks of the timer interrupts delivered: the program's time, which stands still
    /// while it is stopped (scripted input waits by it).
    pub delivered: u64,
}

impl Default for Pit {
    fn default() -> Self {
        Pit {
            divisor: 65536,
            last: 0,
            ch0: Access::default(),
            ch2_divisor: 65536,
            ch2_start: 0,
            ch2: Access::default(),
            ch2_gate: false,
            ch2_held: 0,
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

/// A periodic counter's count `elapsed` PIT ticks into its run with `divisor` (1-65536): mode 3
/// (square wave) counts down by 2 through each half of the period, so the count read back is
/// even and goes round twice per period (8254 datasheet, mode 3; DOSBox timer.cpp read_counter:
/// `tmp = fmod(index, delay) * 2`, less a period in the second half, `& 0xFFFE`); mode 2 (and
/// the others treated as periodic) count down by 1 once per period.
fn periodic_count(mode: u8, divisor: u32, elapsed: u64) -> u16 {
    let d = u64::from(divisor.max(1));
    let phase = elapsed.checked_rem(d).unwrap_or(0);
    if mode == 3 {
        let twice = phase.wrapping_mul(2);
        let into_half = if twice >= d {
            twice.wrapping_sub(d)
        } else {
            twice
        };
        (d.wrapping_sub(into_half) as u16) & 0xfffe
    } else {
        d.wrapping_sub(phase) as u16
    }
}

impl Pit {
    fn out(&mut self, port: u16, v: u8) {
        self.out_at(port, v, pit_now())
    }

    fn out_at(&mut self, port: u16, v: u8, now: u64) {
        match port {
            0x40 => {
                if let Some(d) = self.ch0.write(v) {
                    self.divisor = d;
                    self.last = now;
                    log::info!(
                        "pit: channel 0 at {:.1} Hz",
                        PIT_HZ as f64 / self.divisor as f64
                    );
                }
            }
            0x42 => {
                if let Some(d) = self.ch2.write(v) {
                    self.ch2_divisor = d;
                    self.ch2_start = now;
                    if !self.ch2_gate {
                        self.ch2_held = d as u16; // loaded, not counting yet
                    }
                }
            }
            0x43 => match (v >> 6, (v >> 4) & 3) {
                // Counter latch commands.
                (0, 0) => {
                    self.ch0.latch = Some(self.count0(now));
                    self.ch0.read_hi = false;
                }
                (2, 0) => {
                    self.ch2.latch = Some(self.count2(now));
                    self.ch2.read_hi = false;
                }
                (0, _) => {
                    self.ch0.control(v);
                    if !matches!(self.ch0.mode, 2 | 3) {
                        todo_once(format!(
                            "pit: channel 0 mode {} (only the periodic modes 2 and 3 interrupt)",
                            self.ch0.mode
                        ));
                    }
                }
                (2, _) => self.ch2.control(v),
                // Channel 1 (DRAM refresh) isn't there to program; 3 is the 8254's
                // read-back command.
                _ => todo_once(format!("pit: control word {v:02x}h")),
            },
            // Channel 1: DRAM refresh.
            _ => todo_once(format!("pit: write {v:02x}h to port {port:02x}h")),
        }
    }

    /// Channel 0's count (1-65536): the timer interrupt's period in PIT ticks.
    pub fn divisor(&self) -> u32 {
        self.divisor
    }

    fn count0(&self, now: u64) -> u16 {
        periodic_count(self.ch0.mode, self.divisor, now.saturating_sub(self.last))
    }

    fn count2(&self, now: u64) -> u16 {
        if !self.ch2_gate {
            return self.ch2_held;
        }
        let elapsed = now.saturating_sub(self.ch2_start);
        match self.ch2.mode {
            // One-shot modes count down once, then on from FFFFh.
            0 | 1 | 4 | 5 => (self.ch2_divisor as u64).wrapping_sub(elapsed) as u16,
            mode => periodic_count(mode, self.ch2_divisor, elapsed),
        }
    }

    /// Channel 2's gate (port 61h bit 0) to `on`: rising, the count starts again from the
    /// divisor; falling, it holds where it is.
    pub fn set_gate2(&mut self, on: bool, now: u64) {
        if on && !self.ch2_gate {
            self.ch2_start = now;
        } else if !on && self.ch2_gate {
            self.ch2_held = self.count2(now);
        }
        self.ch2_gate = on;
    }

    /// Channel 2's output (port 61h bit 5) while its gate is high: mode 0 (interrupt on
    /// terminal count) goes high when the count runs out; mode 3 (square wave) is high for
    /// the first half of each period; mode 2 (rate generator) is low for one clock per period.
    fn out2(&self, now: u64) -> bool {
        let elapsed = now.saturating_sub(self.ch2_start);
        let d = self.ch2_divisor as u64;
        match self.ch2.mode {
            0 | 1 => elapsed >= d,
            2 => elapsed % d != d - 1,
            _ => elapsed % d < d.div_ceil(2),
        }
    }

    fn in_(&mut self, port: u16) -> u8 {
        self.in_at(port, pit_now())
    }

    fn in_at(&mut self, port: u16, now: u64) -> u8 {
        match port {
            0x40 => {
                let c = self.count0(now);
                self.ch0.read(c)
            }
            0x42 => {
                let c = self.count2(now);
                self.ch2.read(c)
            }
            // The control port is write-only; channel 1 isn't emulated.
            _ => {
                todo_once(format!("pit: read of port {port:02x}h"));
                0xff
            }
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
    /// Port 61h's writable bits: 0 channel 2's gate, 1 the speaker's data enable.
    pub port61: u8,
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

    /// The PC speaker's tone (Hz), if it sounds one: port 61h's gate (bit 0) and speaker data
    /// enable (bit 1) on, with timer channel 2 in a periodic mode (2 or 3) driving it. With the
    /// gate off and bit 1 toggled by the program (sampled speech through the speaker) nothing
    /// is played (logged).
    pub fn speaker_tone(&self) -> Option<u32> {
        match self.port61 & 3 {
            3 if matches!(self.pit.ch2.mode, 2 | 3) => {
                Some((PIT_HZ / self.pit.ch2_divisor as u64) as u32)
            }
            3 => None,
            2 => {
                super::info_once(
                    "PC speaker driven directly (port 61h bit 1, gate off): not played".into(),
                );
                None
            }
            _ => None,
        }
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

/// Ports of devices this machine doesn't have, which programs probe for: the monochrome
/// adapter (3B4h/3B5h CRTC, 3B8h mode, 3BFh Hercules config), SVGA chipsets' extensions
/// (3CDh Tseng segment select, 3D6h/3D7h and 3DEh/3DFh Paradise/Oak/Trident, 1CEh/1CFh ATI,
/// 46E8h, 103h), the 8514/A and S3 (42ECh, 42EDh, 52ECh) and the PC's Super I/O or POST ports
/// (14h, 4Eh-56h).
fn absent(port: u16) -> bool {
    matches!(
        port,
        0x14 | 0x4e
            ..=0x56
                | 0x103
                | 0x1ce
                | 0x1cf
                | 0x3b4
                | 0x3b5
                | 0x3b8
                | 0x3bf
                | 0x3cd
                | 0x3d6
                | 0x3d7
                | 0x3de
                | 0x3df
                | 0x42ec
                | 0x42ed
                | 0x46e8
                | 0x52ec
    )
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
        let hi = port_in(ctx, port.wrapping_add(1), 8);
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
        0x20 | 0xa0 => {
            let kbd = !st.hw.kbd_queue.is_empty();
            st.hw.pic.read((port == 0xa0) as usize, kbd)
        }
        0x21 => st.hw.pic.mask[0],
        0xa1 => st.hw.pic.mask[1],
        0x40..=0x43 => st.hw.pit.in_(port),
        0x60 => st.hw.read_60(),
        // Port B: the gate and speaker bits as written, the DRAM refresh toggle (bit 4, every
        // 15 us) and timer channel 2's output (bit 5, while its gate is on).
        0x61 => {
            let now = host::host().time_ns();
            let refresh = ((now / 15_000) & 1) as u8;
            let out2 = st.hw.port61 & 1 != 0 && st.hw.pit.out2(ns_to_pit(now));
            st.hw.port61 & 0x0f | refresh << 4 | (out2 as u8) << 5
        }
        // Keyboard controller status: output buffer full while a byte waits.
        0x64 => st.hw.status_64(),
        0x71 => cmos(st.hw.cmos_index),
        // The FM chip: AdLib ports, and the card's own (220h-223h, 228h-229h).
        0x388..=0x38b | 0x220..=0x223 | 0x228 | 0x229 => st.sb.fm.read(port),
        0x224..=0x22f => st.sb.in_(port),
        0x3c4 => st.vga.seq_index,
        0x3c5 => st.vga.seq[(st.vga.seq_index & 7) as usize],
        0x3c6..=0x3c9 => st.vga.dac_in(port),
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
        // The parallel ports (LPT at 378h, 278h, 3BCh: data, status, control): none on this
        // machine (the BIOS data area lists no LPT), an empty bus.
        0x278..=0x27a | 0x378..=0x37a | 0x3bc..=0x3be => {
            drop(st);
            super::info_once(format!("in {port:04x}h: no parallel port (reads FFh)"));
            return 0xff;
        }
        // MPU-401, GUS and others: nothing there.
        0x330 | 0x331 => 0xff,
        // Devices this machine (a plain VGA, no monochrome adapter, no SVGA chipset or 8514,
        // no Super I/O) doesn't have, which programs probe: an empty bus reads FFh.
        p if absent(p) => {
            drop(st);
            super::info_once(format!("in {p:04x}h: no device there (reads FFh)"));
            return 0xff;
        }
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
        port_out(ctx, port.wrapping_add(1), 8, (value >> 8) & 0xff);
        return;
    }
    let v = value as u8;
    crate::services::note_port(port, true);
    let mut st = state();
    match port {
        0x00..=0x0f | 0x80..=0x8f | 0xc0..=0xdf => st.sb.dma.out(port, v),
        // PIC commands: EOIs, OCW3, initialization.
        0x20 | 0xa0 => st.hw.pic.command((port == 0xa0) as usize, v),
        0x21 | 0xa1 => st.hw.pic.data((port == 0xa1) as usize, v),
        0x40..=0x43 => {
            st.hw.pit.out(port, v);
            let hw = &st.hw;
            update_ticker(hw);
            let tone = st.hw.speaker_tone();
            st.sb.speaker = tone;
        }
        0x60 | 0x64 => {} // keyboard LEDs and commands
        // Port B: channel 2's gate (bit 0; rising, it restarts the count) and the speaker.
        0x61 => {
            st.hw.pit.set_gate2(v & 1 != 0, pit_now());
            st.hw.port61 = v & 0x0f;
            let tone = st.hw.speaker_tone();
            st.sb.speaker = tone;
        }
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
        0x3c6..=0x3c9 => st.vga.dac_out(port, v),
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
        0x201 | 0x330 | 0x331 => {}
        // No parallel port (see port_in).
        0x278..=0x27a | 0x378..=0x37a | 0x3bc..=0x3be => {
            drop(st);
            super::info_once(format!("out {port:04x}h: no parallel port (ignored)"));
        }
        // Clear the FPU's busy latch (386/486 with an external coprocessor): nothing to do.
        0xf0 => {}
        // The read-only miscellaneous output port (3CCh): writes go nowhere on a VGA.
        0x3cc => {}
        p if absent(p) => {
            drop(st);
            super::info_once(format!("out {p:04x}h: no device there (ignored)"));
        }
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
    {
        let st = &mut *st;
        st.vga.sync_window(&mut ctx.memory);
        let cursor = st.mouse.cursor();
        st.vga.present(&ctx.memory, now, false, cursor);
        #[cfg(not(target_family = "wasm"))]
        if let Some(first) = trace_mem(&ctx.memory, st.vga.frames) {
            trace_shot(&st.vga, &ctx.memory, first, st.vga.frames);
        }
        let ticks = st.hw.pit.delivered;
        st.sb.pump(&ctx.memory, ticks);
    }
    drop(st);
    stats::log(now);
    bios::mouse_events(ctx);
}

/// The program finished a frame (pace.rs): present it now (and trace it).
pub fn present_frame(ctx: &mut Context, now: u32) {
    let mut st = state();
    let st = &mut *st;
    st.vga.sync_window(&mut ctx.memory);
    let cursor = st.mouse.cursor();
    st.vga.frame_done(&ctx.memory, now, cursor);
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

    /// The 8254's counts on an explicit clock (PIT ticks): channel 0 counts down from its
    /// divisor, restarting each period; a latch (43h 00h) holds the count until both bytes
    /// are read; the access modes read low byte only (1), high byte only (2) or both (3).
    #[test]
    fn pit_channel0_counts_and_latches() {
        let mut pit = Pit::default();
        pit.out_at(0x43, 0x34, 0); // channel 0, low/high, mode 2
        pit.out_at(0x40, 0x00, 1000);
        pit.out_at(0x40, 0x10, 1000); // 4096, loaded at t = 1000
        assert_eq!(pit.divisor(), 0x1000);
        let read16 =
            |pit: &mut Pit, now| pit.in_at(0x40, now) as u16 | (pit.in_at(0x40, now) as u16) << 8;
        assert_eq!(read16(&mut pit, 1000), 0x1000);
        assert_eq!(read16(&mut pit, 1100), 0x1000 - 100);
        assert_eq!(
            read16(&mut pit, 1000 + 0x1000 + 5),
            0x1000 - 5,
            "the next period"
        );
        // Latched at t = 1200: the reads later see 4096 - 200.
        pit.out_at(0x43, 0x00, 1200);
        assert_eq!(pit.in_at(0x40, 3000), 0x38);
        assert_eq!(pit.in_at(0x40, 3500), 0x0f);
        // The latch is released: the count moves again.
        assert_eq!(read16(&mut pit, 1300), 0x1000 - 300);
        // Low byte only, high byte only.
        pit.out_at(0x43, 0x14, 0);
        assert_eq!(pit.in_at(0x40, 1300), (0x1000u16 - 300) as u8);
        assert_eq!(
            pit.in_at(0x40, 1300),
            (0x1000u16 - 300) as u8,
            "no flip-flop"
        );
        pit.out_at(0x43, 0x24, 0);
        assert_eq!(pit.in_at(0x40, 1300), ((0x1000u16 - 300) >> 8) as u8);
    }

    /// Channel 2 (gated from t = 0): mode 0's output is low until the count runs out, then
    /// high, and the count goes on down from FFFFh; mode 3's output is high for the first
    /// half of each period.
    #[test]
    fn pit_channel2_output() {
        let mut pit = Pit::default();
        pit.set_gate2(true, 0);
        pit.out_at(0x43, 0xb0, 0); // channel 2, low/high, mode 0
        pit.out_at(0x42, 100, 0);
        pit.out_at(0x42, 0, 0);
        assert!(!pit.out2(0));
        assert!(!pit.out2(99));
        assert!(pit.out2(100));
        assert!(pit.out2(5000), "stays high");
        pit.out_at(0x43, 0x80, 50); // latch
        let c = pit.in_at(0x42, 60) as u16 | (pit.in_at(0x42, 60) as u16) << 8;
        assert_eq!(c, 50);
        let c = pit.in_at(0x42, 101) as u16 | (pit.in_at(0x42, 101) as u16) << 8;
        assert_eq!(c, 0xffff, "past zero: from FFFFh on");
        pit.out_at(0x43, 0xb6, 0); // mode 3
        pit.out_at(0x42, 10, 0);
        pit.out_at(0x42, 0, 0);
        let wave: Vec<bool> = (0..20).map(|t| pit.out2(t)).collect();
        assert_eq!(
            &wave[..10],
            [
                true, true, true, true, true, false, false, false, false, false
            ]
        );
        assert_eq!(&wave[10..], &wave[..10]);
    }

    /// Mode 3 (square wave) counts down by 2 through each half of the period, so the count
    /// read back is even and goes round twice per period (8254 datasheet, mode 3; DOSBox
    /// timer.cpp read_counter's mode 3: `tmp = fmod(index, delay) * 2`, less the period in the
    /// second half, `& 0xFFFE`). Channel 0 and channel 2 alike.
    #[test]
    fn pit_mode3_counts_by_two() {
        let mut pit = Pit::default();
        pit.out_at(0x43, 0x36, 0); // channel 0, low/high, mode 3
        pit.out_at(0x40, 10, 0);
        pit.out_at(0x40, 0, 0);
        let read0 =
            |pit: &mut Pit, now| pit.in_at(0x40, now) as u16 | (pit.in_at(0x40, now) as u16) << 8;
        let counts: Vec<u16> = (0..12).map(|t| read0(&mut pit, t)).collect();
        assert_eq!(counts, [10, 8, 6, 4, 2, 10, 8, 6, 4, 2, 10, 8]);
        pit.out_at(0x43, 0x36, 0);
        pit.out_at(0x40, 11, 0);
        pit.out_at(0x40, 0, 0);
        assert_eq!(read0(&mut pit, 0), 10, "odd counts read even");
        pit.set_gate2(true, 0);
        pit.out_at(0x43, 0xb6, 0); // channel 2, mode 3
        pit.out_at(0x42, 10, 0);
        pit.out_at(0x42, 0, 0);
        let c = pit.in_at(0x42, 3) as u16 | (pit.in_at(0x42, 3) as u16) << 8;
        assert_eq!(c, 4);
    }

    /// Channel 2 doesn't count while its gate (port 61h bit 0) is low: the count holds where
    /// the gate fell (or at the value loaded while it was low), and the gate rising starts it
    /// from the divisor again (8254 datasheet, GATE; DOSBox timer.cpp read_counter returns
    /// last_counter while !gate, set_gate captures it as the gate falls).
    #[test]
    fn pit_channel2_gate_holds_the_count() {
        let mut pit = Pit::default();
        pit.out_at(0x43, 0xb4, 0); // channel 2, low/high, mode 2
        pit.out_at(0x42, 0x00, 0);
        pit.out_at(0x42, 0x10, 0); // 4096, gate low
        let read2 =
            |pit: &mut Pit, now| pit.in_at(0x42, now) as u16 | (pit.in_at(0x42, now) as u16) << 8;
        assert_eq!(read2(&mut pit, 500), 0x1000, "loaded, not counting");
        pit.set_gate2(true, 1000);
        assert_eq!(read2(&mut pit, 1100), 0x1000 - 100);
        pit.set_gate2(false, 1200);
        assert_eq!(
            read2(&mut pit, 1900),
            0x1000 - 200,
            "held while the gate is low"
        );
        pit.set_gate2(true, 2000);
        assert_eq!(
            read2(&mut pit, 2000),
            0x1000,
            "restarted by the gate rising"
        );
    }
}
