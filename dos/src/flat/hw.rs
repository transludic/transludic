//! The PC's hardware as ports: the 8259 PIC, the 8253 PIT, the keyboard controller, CMOS, the
//! VGA registers, the Sound Blaster and DMA; and the host side (input, the ticker that
//! interrupts the program when the next timer tick is due).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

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
    /// Channel 2 (the speaker's, gated by port 61h bit 0): its count (N, 1-65536), and its
    /// programming. Programs time short delays on its output (61h bit 5).
    ch2_divisor: u32,
    ch2: Access,
    /// GATE 2 (port 61h bit 0; low until the first write), and the clocks channel 2 has
    /// counted since its count was loaded: `ch2_counted` before the current run, plus those
    /// since `ch2_since` while it runs (None: stopped, or in modes 1 and 5 not yet triggered).
    gate2: bool,
    ch2_counted: u64,
    ch2_since: Option<u64>,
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
            ch2: Access::default(),
            gate2: false,
            ch2_counted: 0,
            ch2_since: None,
            delivered: 0,
        }
    }
}

/// An 8254 counter's value in mode 2 (rate generator), `t` clocks after its count `n` (1-65536)
/// was loaded: n, n-1, ..., 1, then n again; 65536 reads as 0000h.
// provenance: clean 82C54 datasheet (Intersil FN2970) Mode 2, Figure 11; SPEC.md §2.2
fn mode2_count(n: u32, t: u64) -> u16 {
    let n = n as u64;
    let phase = t.checked_rem(n).unwrap_or(0);
    n.saturating_sub(phase) as u16
}

/// An 8254 counter's value in mode 3 (square wave), `t` clocks after its count `n` (1-65536)
/// was loaded. The period, n clocks, is two halves; each starts from n. Even n drops by 2 a
/// clock in each half of n/2. Odd n: the first half, (n+1)/2 clocks, drops by 1 and then by
/// 2; the second, (n-1)/2 clocks, by 3 and then by 2 (so odd values show). n = 1, below the
/// minimum count, reads 1 (SPEC.md §2.3's choice). 65536 reads as 0000h.
// provenance: clean 82C54 datasheet (Intersil FN2970) Mode 3, Figure 12, "Mode 3 Is Implemented As Follows"; SPEC.md §2.3
fn mode3_count(n: u32, t: u64) -> u16 {
    let n = n as u64;
    if n <= 1 {
        return n as u16;
    }
    let phase = t.checked_rem(n).unwrap_or(0);
    let first_half = n.div_ceil(2);
    // Clocks into the current half, and the value after its first clock.
    let (s, after_first) = if n & 1 == 0 {
        let s = phase.checked_rem(n >> 1).unwrap_or(0);
        (s, n.saturating_sub(2))
    } else if phase < first_half {
        (phase, n.saturating_sub(1))
    } else {
        (phase.saturating_sub(first_half), n.saturating_sub(3))
    };
    let v = if s == 0 {
        n
    } else {
        after_first.saturating_sub(s.saturating_sub(1).saturating_mul(2))
    };
    v as u16
}

fn pit_now() -> u64 {
    ns_to_pit(super::idle::pit_clock_ns())
}

/// Nanoseconds to PIT ticks, without overflow: `ns * PIT_HZ` itself overflows a u64 after
/// about 4.3 hours (which stopped IRQ0 for good).
fn ns_to_pit(ns: u64) -> u64 {
    (ns as u128 * PIT_HZ as u128 / 1_000_000_000) as u64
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
                    self.load2(d, now);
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

    /// Channel 2's count `n` written (its last byte) at clock `now`: loaded at once (SPEC.md
    /// §2.1's choice). In modes 0, 2, 3 and 4 it counts from now if GATE 2 is high, and holds
    /// at N until the gate rises if it is low; in modes 1 and 5 it waits for a trigger (a
    /// rising gate), reading N until then (SPEC.md §2.5's choice).
    // provenance: clean 82C54 datasheet (Intersil FN2970) mode definitions, Figure 15; SPEC.md §2.1, §2.5
    fn load2(&mut self, n: u32, now: u64) {
        self.ch2_divisor = n;
        self.ch2_counted = 0;
        self.ch2_since = match self.ch2.mode {
            1 | 5 => None,
            _ => self.gate2.then_some(now),
        };
    }

    /// The clocks channel 2 has counted since its count was loaded (or last retriggered).
    // provenance: clean 82C54 datasheet (Intersil FN2970) Figure 15 (counting only while gated); SPEC.md §2.1, §2.5
    fn t2(&self, now: u64) -> u64 {
        let running = self.ch2_since.map_or(0, |s| now.saturating_sub(s));
        self.ch2_counted.saturating_add(running)
    }

    /// GATE 2 set to `level` at clock `now` (port 61h bit 0; AT Technical Reference). From
    /// the 82C54's Figure 15 (Gate Pin Operations Summary): low stops the count in modes 0, 2,
    /// 3 and 4 (holding it), and doesn't matter in 1 and 5; rising resumes modes 0 and 4 from
    /// the held count, and in modes 1, 2, 3 and 5 reloads N and counts from it.
    // provenance: clean 82C54 datasheet (Intersil FN2970) Figure 15, the per-mode GATE paragraphs; SPEC.md §2.5
    pub fn set_gate2(&mut self, level: bool, now: u64) {
        if level == self.gate2 {
            return;
        }
        match (level, self.ch2.mode) {
            (true, 0 | 4) => {
                if self.ch2_since.is_none() {
                    self.ch2_since = Some(now);
                }
            }
            (true, _) => {
                self.ch2_counted = 0;
                self.ch2_since = Some(now);
            }
            (false, 1 | 5) => {}
            (false, _) => {
                self.ch2_counted = self.t2(now);
                self.ch2_since = None;
            }
        }
        self.gate2 = level;
    }

    /// Channel 0's count (1-65536): the timer interrupt's period in PIT ticks.
    pub fn divisor(&self) -> u32 {
        self.divisor
    }

    /// Channel 0's count. Its gate is tied high (AT Technical Reference), so it counts on
    /// from its load; `last`, the start of the current timer period, is a whole number of
    /// periods after the load (tick_due moves it by the divisor), so counting from it gives
    /// the same value and keeps the count in step with IRQ0. Modes 2 and 3 read back as the
    /// 82C54 counts (SPEC.md §2.4); other modes keep the rate generator's count.
    // provenance: clean IBM PC/AT Technical Reference (GATE 0 tied high), 82C54 datasheet (Intersil FN2970) Modes 2 and 3; SPEC.md §2.4
    fn count0(&self, now: u64) -> u16 {
        let t = now.saturating_sub(self.last);
        match self.ch0.mode {
            3 => mode3_count(self.divisor, t),
            _ => mode2_count(self.divisor, t),
        }
    }

    /// Channel 2's count: modes 0, 1, 4 and 5 count down once and on from FFFFh (the 82C54's
    /// "Operation Common To All Modes"); 2 and 3 periodically.
    // provenance: clean 82C54 datasheet (Intersil FN2970) modes 0-5; SPEC.md §2.2, §2.3, §2.5
    fn count2(&self, now: u64) -> u16 {
        let t = self.t2(now);
        match self.ch2.mode {
            2 => mode2_count(self.ch2_divisor, t),
            3 => mode3_count(self.ch2_divisor, t),
            _ => (self.ch2_divisor as u64).wrapping_sub(t) as u16,
        }
    }

    /// Channel 2's output (port 61h bit 5): mode 0 (interrupt on terminal count) goes high when
    /// the count runs out; mode 3 (square wave) is high for the first half of each period; mode
    /// 2 (rate generator) is low for one clock per period. In modes 2 and 3 a low gate sets it
    /// high at once (82C54 Figure 15); in the others the port 61h read shows it only while the
    /// gate is high (`read_61_at`), as before.
    // provenance: clean 82C54 datasheet (Intersil FN2970) Figure 15 (mode 2/3 gate low: OUT high); SPEC.md §2.5
    fn out2(&self, now: u64) -> bool {
        let t = self.t2(now);
        let d = self.ch2_divisor as u64;
        let phase = t.checked_rem(d).unwrap_or(0);
        match self.ch2.mode {
            2 | 3 if !self.gate2 => true,
            0 | 1 => t >= d,
            2 => phase != d.saturating_sub(1),
            _ => phase < d.div_ceil(2),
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
            // The control word register can't be read: the 8254 datasheet's read/write summary
            // (Table 1) makes a read with A1 A0 = 11 a no-operation that leaves the data bus
            // 3-stated, and an undriven PC bus reads all ones. Nothing changes: no latch, status
            // or read/write flip-flop of a counter. (The read-back command is a write here.)
            // provenance: clean Intel 8254 datasheet (231164) Table 1, Read/Write Operations Summary
            0x43 => 0xff,
            // Channel 1 (DRAM refresh) isn't emulated.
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
    /// THESEUS_DOS_COUNTER_CURSOR=1 (the page's PROGRAMS entry, the native iter script): the
    /// program draws its cursor from the motion counters (Sam & Max), so a finger landing stages
    /// them (Mouse::place). Off by default: Duke Nukem 3D and Shadow Warrior turn by 000Bh, and
    /// a click must not turn the view.
    pub counter_cursor: bool,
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

    /// A write of `v` to port 61h at PIT clock `now`: bit 0 drives GATE 2 (AT Technical
    /// Reference; SPEC.md §2.6), bit 1 the speaker.
    // provenance: clean IBM PC/AT Technical Reference (port 61h); SPEC.md §2.6
    pub fn write_61_at(&mut self, v: u8, now: u64) {
        self.pit.set_gate2(v & 1 != 0, now);
        self.port61 = v & 0x0f;
    }

    /// Port 61h read at host time `now_ns`: the gate and speaker bits as written, the DRAM
    /// refresh toggle (bit 4, every 15 us) and timer channel 2's output (bit 5): in modes 2
    /// and 3 OUT itself (high while the gate is low, 82C54 Figure 15); in the others while its
    /// gate is on, as before.
    // provenance: clean IBM PC/AT Technical Reference (port 61h bit 5: timer 2 OUT), 82C54 datasheet (Intersil FN2970) Figure 15; SPEC.md §2.5, §2.6
    pub fn read_61_at(&self, now_ns: u64) -> u8 {
        let refresh = (now_ns.checked_div(15_000).unwrap_or(0) & 1) as u8;
        let gated = self.port61 & 1 != 0 || matches!(self.pit.ch2.mode, 2 | 3);
        let out2 = gated && self.pit.out2(ns_to_pit(now_ns));
        self.port61 & 0x0f | refresh << 4 | (out2 as u8) << 5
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
        // Extended memory in KB, (machine MB - 1) x 1024, at most FFFFh: the machine the DPMI
        // heap is sized for (super::pool_end; 16 MB unless THESEUS_DOS_RAM_MB: issue 1860).
        0x17 | 0x30 => extended_kb(super::machine_ram_mb()) as u8,
        0x18 | 0x31 => (extended_kb(super::machine_ram_mb()) >> 8) as u8,
        _ => 0,
    }
}

/// CMOS 17h/18h (and 30h/31h): the extended memory above the first MB, in KB (16 bits).
pub(crate) fn extended_kb(mb: u32) -> u16 {
    mb.saturating_sub(1).saturating_mul(1024).min(0xffff) as u16
}

/// The VGA's input status register (3DAh): vertical retrace (bit 3) and display disabled
/// (bit 0) at 70 Hz from the host clock, the retrace about a twentieth of the frame.
///
/// Programs wait for the retrace by polling (for its end, then its start). When reads are further
/// apart than the retrace is long (a read can present a frame or run interrupt handlers), they
/// would miss most retraces; so a read after a retrace began since the previous one sees it,
/// unless the previous read already reported one. That retrace starts at the read (the frame
/// clock's phase moves; Retrace), so it lasts its length and the next comes a frame later.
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
static RETRACE: Retrace = Retrace::new();

fn vga_status() -> u8 {
    RETRACE.status(super::idle::clock_ns())
}

/// Host ns from `host_ns` until the retrace bit (3DAh bit 3) next changes (idle.rs).
pub fn retrace_change_in(host_ns: u64) -> u64 {
    RETRACE.change_in(host_ns)
}

/// The next poll_host reads the host's input at once (an idle wait ended early for it).
pub fn poll_soon() {
    let mut st = state();
    st.hw.last_poll = st.hw.last_poll.wrapping_sub(4);
}

/// The 3DAh timing state (vga_status): the frame of the last read and whether it reported the
/// retrace (bit 63), the reads so far (the scan line's clock), and the frame clock's phase.
pub(crate) struct Retrace {
    last: AtomicU64,
    reads: AtomicU64,
    /// Nanoseconds the frame clock runs behind the host's: a retrace a read reports because it
    /// missed one (see vga_status) after a stall starts at that read, so the retrace lasts its length from
    /// there and the next one comes a whole frame later, as on the hardware. Before (issue 1539)
    /// it was reported mid-frame and the next read saw it end at once, so a program timing
    /// retrace start to retrace start (Earthworm Jim's refresh test, 4056ef) measured a part of
    /// a frame and quit ("above 85 Hz").
    phase: AtomicU64,
    /// Host time of the last read.
    last_ns: AtomicU64,
}

impl Retrace {
    pub(crate) const fn new() -> Self {
        Retrace {
            last: AtomicU64::new(0),
            reads: AtomicU64::new(0),
            phase: AtomicU64::new(0),
            last_ns: AtomicU64::new(0),
        }
    }

    const FRAME_NS: u64 = 14_285_714;
    const RETRACE_NS: u64 = 700_000;

    /// Host ns from `host_ns` until the retrace begins or ends (the frame clock's next edge).
    pub(crate) fn change_in(&self, host_ns: u64) -> u64 {
        let now = host_ns.saturating_sub(self.phase.load(Ordering::Relaxed));
        let t = now.checked_rem(Self::FRAME_NS).unwrap_or(0);
        if t < Self::RETRACE_NS {
            Self::RETRACE_NS.saturating_sub(t)
        } else {
            Self::FRAME_NS.saturating_sub(t)
        }
    }

    // provenance: clean IBM VGA Technical Reference (Input Status Register One, 3DAh)
    pub(crate) fn status(&self, host_ns: u64) -> u8 {
        const FRAME_NS: u64 = Retrace::FRAME_NS;
        const LINE_NS: u64 = 31_746;
        const PULSE_NS: u64 = 4_000;
        const RETRACE_NS: u64 = Retrace::RETRACE_NS;
        const STALL_NS: u64 = 2_000_000;
        let gap = host_ns.saturating_sub(self.last_ns.swap(host_ns, Ordering::Relaxed));
        let now = host_ns.saturating_sub(self.phase.load(Ordering::Relaxed));
        let (frame, t) = (
            now.checked_div(FRAME_NS).unwrap_or(0),
            now.checked_rem(FRAME_NS).unwrap_or(0),
        );
        let pulses = self
            .reads
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(PULSE_NS);
        let line = t.wrapping_add(pulses).checked_rem(LINE_NS).unwrap_or(0);
        let last = self.last.load(Ordering::Relaxed);
        let missed = frame != (last & !(1 << 63)) && last >> 63 == 0;
        let (frame, v) = if t < RETRACE_NS {
            (frame, 0x09)
        } else if missed {
            // After a stall (no read for longer than the retrace's own length plus a coarse
            // clock's step) the retrace starts now: the frame clock moves back by `t`. Reads
            // closer together (a poll on a browser's 1 ms clock that stepped over the retrace)
            // keep the phase, so the rate stays 70 Hz.
            if gap > STALL_NS {
                self.phase.fetch_add(t, Ordering::Relaxed);
            }
            (frame, 0x09)
        } else if line < PULSE_NS {
            (frame, 0x01)
        } else {
            (frame, 0x00)
        };
        self.last
            .store(frame | ((v as u64 & 8) << 60), Ordering::Relaxed);
        v
    }
}

/// The byte ports a `size`-bit access covers: 1, 2 or 4 (Intel SDM vol. 1 ch. 19: a word or
/// doubleword port is 2 or 4 consecutive byte ports).
fn port_bytes(size: usize) -> u16 {
    match size {
        16 => 2,
        32 => 4,
        _ => 1,
    }
}

/// A port read of `size` bits. A 16- or 32-bit one reads `port` (the low byte) and the next
/// ports (the higher bytes; Intel SDM vol. 1 ch. 19; issue 1733 for 32-bit); after FFFFh the
/// port number wraps to 0000h (SPEC.md §3's choice).
// provenance: clean Intel SDM vol. 1 ch. 19 "Input/Output", vol. 2 IN; SPEC.md §3
pub fn port_in(ctx: &mut Context, port: u16, size: usize) -> u32 {
    super::idle::io();
    let n = port_bytes(size);
    if n > 1 {
        let mut v = 0;
        for i in 0..n {
            v |= port_in(ctx, port.wrapping_add(i), 8).wrapping_shl(u32::from(i).wrapping_mul(8));
        }
        return v;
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
        0x40..=0x42 => {
            drop(st);
            super::idle::poll(ctx, super::idle::Poll::Pit);
            state().hw.pit.in_(port)
        }
        0x43 => st.hw.pit.in_(port),
        0x60 => st.hw.read_60(),
        // Port B: the gate and speaker bits, the refresh toggle and channel 2's output.
        0x61 => st.hw.read_61_at(host::host().time_ns()),
        // Keyboard controller status: output buffer full while a byte waits.
        0x64 => st.hw.status_64(),
        0x71 => cmos(st.hw.cmos_index),
        // The FM chip: AdLib ports, and the card's own (220h-223h, 228h-229h).
        0x388..=0x38b | 0x220..=0x223 | 0x228 | 0x229 => st.sb.fm.read(port),
        0x224..=0x22f => st.sb.in_(port),
        0x3c4 => st.vga.seq_index,
        0x3c5 => st.vga.seq_in(),
        0x3c6..=0x3c9 => st.vga.dac_in(port),
        0x3cc => 0x63, // misc output: color
        0x3ce => st.vga.gc_index,
        0x3cf => st.vga.gc_in(),
        0x3d4 => st.vga.crtc_index,
        0x3d5 => st.vga.crtc_in(),
        0x3da | 0x3ba => {
            st.vga.attr_flip = false;
            drop(st);
            // Programs spin on the retrace: let time pass for them.
            super::idle::poll(ctx, super::idle::Poll::Retrace);
            super::deliver_pending(ctx);
            let v = vga_status();
            super::idle::retrace_read(v);
            return v as u32;
        }
        0x3c0 => st.vga.attr_index,
        0x3c1 => st.vga.attr_in(),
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

/// A port write of `size` bits. A 16- or 32-bit one writes the low byte to `port` and the
/// higher bytes to the next ports (Intel SDM vol. 1 ch. 19; issue 1733 for 32-bit); after
/// FFFFh the port number wraps to 0000h (SPEC.md §3's choice).
// provenance: clean Intel SDM vol. 1 ch. 19 "Input/Output", vol. 2 OUT; SPEC.md §3
pub fn port_out(ctx: &mut Context, port: u16, size: usize, value: u32) {
    super::idle::io();
    let n = port_bytes(size);
    if n > 1 {
        for i in 0..n {
            port_out(
                ctx,
                port.wrapping_add(i),
                8,
                value.wrapping_shr(u32::from(i).wrapping_mul(8)) & 0xff,
            );
        }
        return;
    }
    let v = value as u8;
    crate::services::note_port(port, true);
    if !state().in_irq {
        super::idle::port_written(port, v);
    }
    if stats::on() {
        match port {
            0x22c | 0x24c => stats::count(Stat::Dsp),
            0x388..=0x38b | 0x220..=0x223 | 0x228 | 0x229 => stats::count(Stat::Opl),
            _ => {}
        }
    }
    let mut st = state();
    match port {
        0x00..=0x0f | 0x80..=0x8f | 0xc0..=0xdf => {
            st.sb.dma.out(port, v);
            if matches!(port, 0x0a | 0xd4) && st.sb.work_ready() && !st.hw.pic.masked(sb::IRQ) {
                runtime::interrupt::request();
            }
        }
        // PIC commands: EOIs, OCW3, initialization.
        0x20 | 0xa0 => {
            st.hw.pic.command((port == 0xa0) as usize, v);
            if st.hw.pic.in_service == 0
                && ((st.sb.irq_raised() && !st.hw.pic.masked(sb::IRQ))
                    || (!st.hw.kbd_queue.is_empty() && !st.hw.pic.masked(1)))
            {
                runtime::interrupt::request();
            }
        }
        0x21 | 0xa1 => {
            st.hw.pic.data((port == 0xa1) as usize, v);
            if st.hw.pic.in_service == 0
                && ((st.sb.irq_raised() && !st.hw.pic.masked(sb::IRQ))
                    || (!st.hw.kbd_queue.is_empty() && !st.hw.pic.masked(1)))
            {
                runtime::interrupt::request();
            }
        }
        0x40..=0x43 => {
            st.hw.pit.out(port, v);
            let hw = &st.hw;
            update_ticker(hw);
            let tone = st.hw.speaker_tone();
            st.sb.speaker = tone;
        }
        0x60 | 0x64 => {} // keyboard LEDs and commands
        // Port B: channel 2's gate (bit 0, write_61_at) and the speaker.
        0x61 => {
            st.hw.write_61_at(v, pit_now());
            let tone = st.hw.speaker_tone();
            st.sb.speaker = tone;
        }
        0x70 => st.hw.cmos_index = v,
        0x71 => {}
        0x388..=0x38b | 0x220..=0x223 | 0x228 | 0x229 => {
            let ticks = st.hw.pit.delivered;
            st.sb.fm.write(port, v, ticks)
        }
        0x224..=0x22f => {
            let was_ready = st.sb.work_ready();
            st.sb.out(port, v);
            if (st.sb.irq_raised() || (!was_ready && st.sb.work_ready()))
                && !st.hw.pic.masked(sb::IRQ)
            {
                runtime::interrupt::request();
            }
        }
        0x3c0 => {
            if !st.vga.attr_flip {
                st.vga.attr_index = v;
            } else {
                st.vga.attr_out(v);
            }
            st.vga.attr_flip = !st.vga.attr_flip;
        }
        0x3c2 => {}
        0x3c4 => st.vga.seq_index = v,
        0x3c5 => st.vga.seq_out(v, &mut ctx.memory),
        0x3c6..=0x3c9 => st.vga.dac_out(port, v),
        0x3ce => st.vga.gc_index = v,
        0x3cf => st.vga.gc_out(v),
        0x3d4 => st.vga.crtc_index = v,
        0x3d5 => st.vga.crtc_out(v),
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
    host::set_ticker_due(&DUE, due.wrapping_add(1));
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

/// A key press's BIOS keystroke (scan code, ASCII) under the shift state `flags` (0040:0017h:
/// bits 0-1 Shift, 2 Ctrl, 3 Alt), as the BIOS's int 09h stores it (RBIL INT 16/AH=00h's
/// keystroke table; issue 1731): Alt gives ASCII 00h (digits and -= move to scans 78h-83h, F1-F10
/// to 68h-71h); Ctrl gives the control code (Ctrl+C 03h, Ctrl+[ 1Bh, Ctrl+Enter 0Ah, Ctrl+2 00h,
/// F1-F10 to 5Eh-67h, the cursor keys to their own scans: Left 73h, Right 74h, Home 77h, End
/// 75h, PgUp 84h, PgDn 76h, Up 8Dh, Down 91h; Ctrl+Space 3920h, Ctrl+Esc 011Bh; any other key
/// (scan, 00h)); Shift+F1-F10 is 54h-5Dh.
fn bios_key(scan: u8, flags: u8) -> Option<(u8, u8)> {
    let fkey = (0x3b..=0x44).contains(&scan);
    if flags & 8 != 0 {
        return Some(match scan {
            0x02..=0x0d => (scan.wrapping_add(0x76), 0),
            _ if fkey => (scan.wrapping_add(0x2d), 0),
            _ => (scan, 0),
        });
    }
    if flags & 4 != 0 {
        if fkey {
            return Some((scan.wrapping_add(0x23), 0));
        }
        let cursor = match scan {
            0x4b => Some(0x73),
            0x4d => Some(0x74),
            0x47 => Some(0x77),
            0x4f => Some(0x75),
            0x49 => Some(0x84),
            0x51 => Some(0x76),
            0x48 => Some(0x8d),
            0x50 => Some(0x91),
            _ => None,
        };
        if let Some(s) = cursor {
            return Some((s, 0));
        }
        let a = ascii(scan, false);
        return match a {
            b'a'..=b'z' | b'[' | b'\\' | b']' => Some((scan, a & 0x1f)),
            b'\r' => Some((scan, 0x0a)),
            0x08 => Some((scan, 0x7f)),
            b'-' => Some((scan, 0x1f)),
            b'6' => Some((scan, 0x1e)),
            b' ' | 0x1b => Some((scan, a)),
            _ => Some((scan, 0)),
        };
    }
    if flags & 3 != 0 && fkey {
        return Some((scan.wrapping_add(0x19), 0));
    }
    Some((scan, ascii(scan, flags & 3 != 0)))
}

/// A key pressed or released: its scancode (E0-prefixed for an extended key) for IRQ1; the
/// shift state at 0040:0017h; and, for a press, a keystroke in the BIOS buffer. The shift,
/// Ctrl, Alt and lock keys change the shift state only: the BIOS's int 09h puts no keystroke
/// in the buffer for them (IBM PC AT Technical Reference, BIOS keyboard routine; RBIL INT 09,
/// INT 16/AH=00h and MEM 0040h:0017h; issue 1152).
pub(super) fn key_event(
    st: &mut super::State,
    memory: &mut Memory,
    scancode: u8,
    extended: bool,
    up: bool,
) {
    if extended {
        st.hw.kbd_queue.push_back(0xe0);
    }
    st.hw
        .kbd_queue
        .push_back(scancode | if up { 0x80 } else { 0 });
    // Shift state for the BIOS (0040:0017).
    let bit = match scancode {
        0x2a => 2,
        0x36 => 1,
        0x1d => 4,
        0x38 => 8,
        _ => 0,
    };
    let flags = memory.read::<u8>(0x417);
    memory.write::<u8>(0x417, if up { flags & !bit } else { flags | bit });
    // Caps, Num and Scroll Lock state (0040:0017h bits 6, 5, 4) isn't tracked: the keys'
    // events can't tell it (WebKit sends Caps Lock on as a keydown alone and off as a keyup
    // alone), so it needs the host's modifier state (issue 1198).
    // Left/right Shift, Ctrl, Alt, Caps Lock, Num Lock, Scroll Lock.
    let modifier = matches!(scancode, 0x2a | 0x36 | 0x1d | 0x38 | 0x3a | 0x45 | 0x46);
    if !up
        && !modifier
        && st.bios_keys.len() < 16
        && let Some(k) = bios_key(scancode, flags)
    {
        st.bios_keys.push_back(k);
    }
}

/// A batch of the host's input (poll_host). True if it asked to quit.
pub(crate) fn take_input(
    st: &mut super::State,
    memory: &mut Memory,
    msgs: Vec<host::Message>,
) -> bool {
    // One host time for the whole batch: a flush before a button and the final one must not
    // straddle a millisecond tick (dt = 1 ms would double the motion after the button).
    let now = host::host().time();
    // The batch's relative motion, as one report (issue 1868): the host's events come in
    // batches (every 4 ms at most, more on the web, where the page queues them), and all of a
    // batch's events would share one time, so the double-speed check (Mouse::motion_at) saw
    // every event after a batch's first as instantaneous, and doubled it: the pointer's gain
    // jumped between 1x and 2x with how events happened to batch. A mouse reports its motion
    // at a steady rate, summed between reports; so does this, once per batch, flushed before
    // a button or an absolute move in it (a button lands where the pointer was then); keys
    // (the browser's auto-repeat among them) don't split it.
    // The flag is only set natively (Quit).
    #[cfg_attr(target_family = "wasm", allow(unused_mut))]
    let mut quit = false;
    let mut moved: Option<(i32, i32)> = None;
    for msg in msgs {
        let up = matches!(msg, host::Message::KeyUp(_) | host::Message::MouseUp(_));
        let flush = matches!(
            msg,
            host::Message::MouseDown(_) | host::Message::MouseUp(_) | host::Message::MouseTo { .. }
        );
        if flush {
            if let Some((dx, dy)) = moved.take() {
                st.mouse.motion_at(dx, dy, now);
            }
        }
        let mut add = |dx: i32, dy: i32| {
            let m = moved.get_or_insert((0, 0));
            *m = (m.0.saturating_add(dx), m.1.saturating_add(dy));
        };
        match msg {
            host::Message::KeyDown(k) | host::Message::KeyUp(k) => {
                key_event(st, memory, k.scancode, k.extended, up)
            }
            host::Message::MouseMotion(dx, dy) => add(dx, dy),
            host::Message::MouseMove(m) => {
                if m.x != host::AT_CURSOR {
                    let (x, y) = (m.x as i32, m.y as i32);
                    if let Some((lx, ly)) = st.hw.last_abs {
                        add(x.saturating_sub(lx), y.saturating_sub(ly));
                    }
                    st.hw.last_abs = Some((x, y));
                }
            }
            // A touch or a pointer without lock, at a frame pixel: motion from the last
            // position, except when homed (a finger landing), which must not turn the view.
            // A fresh reference (the pointer entered, the page came back): no motion.
            host::Message::MouseRebase { x, y } => st.hw.last_abs = Some((x, y)),
            host::Message::MouseTo { x, y, home } => mouse_to(st, x, y, home),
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
            host::Message::Quit => quit = true,
            _ => {}
        }
    }
    if let Some((dx, dy)) = moved {
        st.mouse.motion_at(dx, dy, now);
    }
    quit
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
    if take_input(&mut st, &mut ctx.memory, msgs) {
        #[cfg(not(target_family = "wasm"))]
        {
            drop(st);
            super::exit(0);
        }
    }
    {
        let st = &mut *st;
        st.vga.sync_window(&mut ctx.memory);
        let cursor = st.mouse.cursor();
        if st.vga.show_overdue(now) {
            st.vga.show();
        }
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

/// The program finished a frame (pace.rs): take it, show it now or `later`, and trace it.
pub fn present_frame(ctx: &mut Context, now: u32, later: bool) {
    let mut st = state();
    let st = &mut *st;
    st.vga.sync_window(&mut ctx.memory);
    let cursor = st.mouse.cursor();
    st.vga.frame_done(&ctx.memory, now, cursor, later);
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
    /// CMOS's extended memory is (MB - 1) x 1024 KB, at most FFFFh (issue 1860).
    #[test]
    fn extended_kb_of_the_machine() {
        assert_eq!(super::extended_kb(16), 0x3c00);
        assert_eq!(super::extended_kb(64), 0xfc00);
        assert_eq!(super::extended_kb(1000), 0xffff);
        assert_eq!(super::extended_kb(0), 0);
    }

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

    /// Ctrl and Alt change the BIOS keystroke (issue 1731; RBIL INT 16/AH=00h table).
    #[test]
    fn bios_keystroke_ctrl_alt() {
        assert_eq!(bios_key(0x2e, 0), Some((0x2e, b'c')));
        assert_eq!(bios_key(0x2e, 1), Some((0x2e, b'C')));
        assert_eq!(bios_key(0x2e, 4), Some((0x2e, 0x03)), "Ctrl+C");
        assert_eq!(bios_key(0x2d, 8), Some((0x2d, 0x00)), "Alt+X");
        assert_eq!(bios_key(0x02, 8), Some((0x78, 0x00)), "Alt+1");
        assert_eq!(bios_key(0x3b, 8), Some((0x68, 0x00)), "Alt+F1");
        assert_eq!(bios_key(0x3b, 4), Some((0x5e, 0x00)), "Ctrl+F1");
        assert_eq!(bios_key(0x3b, 2), Some((0x54, 0x00)), "Shift+F1");
        assert_eq!(bios_key(0x1c, 4), Some((0x1c, 0x0a)), "Ctrl+Enter");
        assert_eq!(bios_key(0x1a, 4), Some((0x1a, 0x1b)), "Ctrl+[");
        assert_eq!(bios_key(0x03, 4), Some((0x03, 0x00)), "Ctrl+2");
        assert_eq!(bios_key(0x04, 4), Some((0x04, 0x00)), "Ctrl+3");
        // Review round 1: Ctrl with the cursor keys, Space and Esc still store a keystroke.
        assert_eq!(bios_key(0x4b, 4), Some((0x73, 0)), "Ctrl+Left");
        assert_eq!(bios_key(0x4d, 4), Some((0x74, 0)), "Ctrl+Right");
        assert_eq!(bios_key(0x47, 4), Some((0x77, 0)), "Ctrl+Home");
        assert_eq!(bios_key(0x4f, 4), Some((0x75, 0)), "Ctrl+End");
        assert_eq!(bios_key(0x49, 4), Some((0x84, 0)), "Ctrl+PgUp");
        assert_eq!(bios_key(0x51, 4), Some((0x76, 0)), "Ctrl+PgDn");
        assert_eq!(bios_key(0x39, 4), Some((0x39, 0x20)), "Ctrl+Space");
        assert_eq!(bios_key(0x01, 4), Some((0x01, 0x1b)), "Ctrl+Esc");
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
        pit.set_gate2(true, 0); // port 61h bit 0 set at t = 0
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
    // The 8254's read-back and GATE 2 (clean-room redo, issue 698): TESTS.md P1-P7, G1-G7,
    // from SPEC.md §2 (the 82C54 datasheet's modes 2 and 3, Figure 15; port 61h per the AT
    // Technical Reference). Times are PIT clocks, decimal.

    /// A latch-free read of the 16-bit count (low, then high) of `port` at clock `t`.
    fn read16(pit: &mut Pit, port: u16, t: u64) -> u16 {
        pit.in_at(port, t) as u16 | (pit.in_at(port, t) as u16) << 8
    }

    /// Control word `ctl`, then count `n` (low, high) written to `port` at clock `t`.
    fn load(pit: &mut Pit, ctl: u8, port: u16, n: u16, t: u64) {
        pit.out_at(0x43, ctl, t);
        pit.out_at(port, n as u8, t);
        pit.out_at(port, (n >> 8) as u8, t);
    }

    /// Channel 0's reads at clocks 0.. after `ctl` and count `n` at 0.
    fn ch0_reads(ctl: u8, n: u16, upto: u64) -> Vec<u16> {
        let mut pit = Pit::default();
        load(&mut pit, ctl, 0x40, n, 0);
        (0..upto).map(|t| read16(&mut pit, 0x40, t)).collect()
    }

    /// TESTS.md P1: mode 2 counts N..1 and reloads.
    #[test]
    fn pit_p1_ch0_mode2() {
        assert_eq!(ch0_reads(0x34, 6, 8), [6, 5, 4, 3, 2, 1, 6, 5]);
    }

    /// TESTS.md P2: mode 3, even N: down by 2 in each half.
    #[test]
    fn pit_p2_ch0_mode3_even() {
        assert_eq!(ch0_reads(0x36, 6, 8), [6, 4, 2, 6, 4, 2, 6, 4]);
    }

    /// TESTS.md P3: mode 3, odd N: a first half of (N+1)/2 clocks, then (N-1)/2.
    #[test]
    fn pit_p3_ch0_mode3_odd() {
        assert_eq!(ch0_reads(0x36, 7, 10), [7, 6, 4, 2, 7, 4, 2, 7, 6, 4]);
    }

    /// TESTS.md P4: mode 3, N = 3.
    #[test]
    fn pit_p4_ch0_mode3_three() {
        assert_eq!(ch0_reads(0x36, 3, 6), [3, 2, 3, 3, 2, 3]);
    }

    /// TESTS.md P5: mode 3, N = 0 (65536), which reads 0000h.
    #[test]
    fn pit_p5_ch0_mode3_65536() {
        let mut pit = Pit::default();
        load(&mut pit, 0x36, 0x40, 0, 0);
        let reads: Vec<u16> = [0, 1, 32767, 32768, 32769]
            .into_iter()
            .map(|t| read16(&mut pit, 0x40, t))
            .collect();
        assert_eq!(reads, [0x0000, 0xfffe, 0x0002, 0x0000, 0xfffe]);
    }

    /// TESTS.md P6: mode 3, N = 1 always reads 1 (the chosen behaviour).
    #[test]
    fn pit_p6_ch0_mode3_one() {
        let mut pit = Pit::default();
        load(&mut pit, 0x36, 0x40, 1, 0);
        let reads: Vec<u16> = [0, 5, 100]
            .into_iter()
            .map(|t| read16(&mut pit, 0x40, t))
            .collect();
        assert_eq!(reads, [1, 1, 1]);
    }

    /// TESTS.md P7: mode 3, N = 9: odd values are not masked.
    #[test]
    fn pit_p7_ch0_mode3_nine() {
        assert_eq!(ch0_reads(0x36, 9, 9), [9, 8, 6, 4, 2, 9, 6, 4, 2]);
    }

    /// gate(L, t): port 61h bit 0 written at clock `t` (the other bits 0).
    fn gate(hw: &mut Hardware, level: bool, t: u64) {
        hw.write_61_at(level as u8, t);
    }

    /// TESTS.md G1: mode 2 holds with the gate low, and restarts from N when it rises.
    #[test]
    fn pit_g1_ch2_mode2_gate() {
        let mut hw = Hardware::default();
        load(&mut hw.pit, 0xb4, 0x42, 0x300, 100);
        let mut got = vec![read16(&mut hw.pit, 0x42, 400)];
        gate(&mut hw, true, 500);
        got.push(read16(&mut hw.pit, 0x42, 600));
        gate(&mut hw, false, 650);
        got.push(read16(&mut hw.pit, 0x42, 900));
        gate(&mut hw, true, 1000);
        got.push(read16(&mut hw.pit, 0x42, 1000));
        got.push(read16(&mut hw.pit, 0x42, 1010));
        assert_eq!(got, [0x0300, 0x029c, 0x026a, 0x0300, 0x02f6]);
    }

    /// TESTS.md G2: mode 0 holds with the gate low, resumes without a reload, and wraps past
    /// 0000h to FFFFh.
    #[test]
    fn pit_g2_ch2_mode0_hold_resume_wrap() {
        let mut hw = Hardware::default();
        gate(&mut hw, true, 0);
        load(&mut hw.pit, 0xb0, 0x42, 0x50, 0);
        let mut got = vec![read16(&mut hw.pit, 0x42, 48)];
        gate(&mut hw, false, 48);
        got.push(read16(&mut hw.pit, 0x42, 144));
        gate(&mut hw, true, 160);
        got.push(read16(&mut hw.pit, 0x42, 176));
        got.push(read16(&mut hw.pit, 0x42, 240));
        assert_eq!(got, [0x0020, 0x0020, 0x0010, 0xffd0]);
    }

    /// TESTS.md G3: mode 3 holds with the gate low and restarts from N when it rises.
    #[test]
    fn pit_g3_ch2_mode3_gate() {
        let mut hw = Hardware::default();
        gate(&mut hw, true, 0);
        load(&mut hw.pit, 0xb6, 0x42, 8, 0);
        let mut got: Vec<u16> = (0..3).map(|t| read16(&mut hw.pit, 0x42, t)).collect();
        gate(&mut hw, false, 3);
        got.push(read16(&mut hw.pit, 0x42, 3));
        got.push(read16(&mut hw.pit, 0x42, 10));
        gate(&mut hw, true, 11);
        got.push(read16(&mut hw.pit, 0x42, 11));
        got.push(read16(&mut hw.pit, 0x42, 12));
        assert_eq!(got, [8, 6, 4, 2, 2, 8, 6]);
    }

    /// TESTS.md G4: mode 1 reads N until triggered; a falling gate doesn't stop it; a rising
    /// one retriggers.
    #[test]
    fn pit_g4_ch2_mode1_trigger() {
        let mut hw = Hardware::default();
        load(&mut hw.pit, 0xb2, 0x42, 0x40, 0);
        let mut got = vec![read16(&mut hw.pit, 0x42, 10)];
        gate(&mut hw, true, 20);
        got.push(read16(&mut hw.pit, 0x42, 30));
        gate(&mut hw, false, 40);
        got.push(read16(&mut hw.pit, 0x42, 50));
        gate(&mut hw, true, 60);
        got.push(read16(&mut hw.pit, 0x42, 60));
        got.push(read16(&mut hw.pit, 0x42, 70));
        assert_eq!(got, [0x0040, 0x0036, 0x0022, 0x0040, 0x0036]);
    }

    /// TESTS.md G5: mode 0, a count written with the gate low reads N.
    #[test]
    fn pit_g5_ch2_mode0_loaded_gate_low() {
        let mut hw = Hardware::default();
        gate(&mut hw, false, 0);
        load(&mut hw.pit, 0xb0, 0x42, 0x25, 5);
        assert_eq!(read16(&mut hw.pit, 0x42, 50), 0x0025);
    }

    /// The host nanosecond that is PIT clock `t` (the first one ns_to_pit maps to it).
    fn pit_to_ns(t: u64) -> u64 {
        (t * 1_000_000_000).div_ceil(PIT_HZ)
    }

    /// TESTS.md G6: in mode 3, OUT (port 61h bit 5) goes high when the gate drops, even in the
    /// second half.
    #[test]
    fn pit_g6_ch2_mode3_gate_low_out_high() {
        let mut hw = Hardware::default();
        gate(&mut hw, true, 0);
        load(&mut hw.pit, 0xb6, 0x42, 8, 0);
        assert_eq!(ns_to_pit(pit_to_ns(5)), 5);
        assert_eq!(
            hw.read_61_at(pit_to_ns(5)) & 0x20,
            0,
            "second half: OUT low"
        );
        gate(&mut hw, false, 5);
        assert_eq!(hw.read_61_at(pit_to_ns(5)) & 0x20, 0x20);
    }

    /// TESTS.md G7: before any port 61h write the gate is low: channel 2 doesn't count.
    #[test]
    fn pit_g7_ch2_gate_starts_low() {
        let mut hw = Hardware::default();
        load(&mut hw.pit, 0xb4, 0x42, 0x10, 0);
        assert_eq!(read16(&mut hw.pit, 0x42, 100), 0x0010);
    }
}

/// host::Message::MouseTo (a touch, or a pointer without lock, at pixel (x, y) of the page's
/// frame, the surface: deusex-web issue 1672): the pointer goes there (Mouse::place: the cursor under the finger, a tap clicks what is
/// there; deusex-web issue 1657); the motion counters get the pixels moved since the last
/// position, none when homed (a finger landing), unless the program opted in to staged
/// counters (`counter_cursor`).
pub(crate) fn mouse_to(st: &mut super::State, x: i32, y: i32, home: bool) {
    // The frame's pixels to the window's, which the pointer's range and the counters are
    // worked out in (mode 13h is shown at 2x natively; the page's frame is the surface: a tap
    // at frame (160, 100) of a 320x200 frame is the window's (320, 200), its middle).
    let size = st.vga.window_size;
    let frame = st.vga.frame_size;
    let up = |v: i32, to: u32, from: u32| -> i32 {
        i32::try_from(
            i64::from(v)
                .saturating_mul(i64::from(to))
                .checked_div(i64::from(from.max(1)))
                .unwrap_or(0),
        )
        .unwrap_or(if v < 0 { i32::MIN } else { i32::MAX })
    };
    // The counters get the frame pixels moved, as before the scaling: a 3D view's turn rate
    // (Duke Nukem 3D, published, turns by them without pointer lock) stays what it was.
    let moved = st.hw.last_abs.filter(|_| !home);
    let mickeys = moved.map_or((0, 0), |(lx, ly)| (x.wrapping_sub(lx), y.wrapping_sub(ly)));
    st.hw.last_abs = Some((x, y));
    let at = (up(x, size.0, frame.0), up(y, size.1, frame.1));
    let stage = home && st.hw.counter_cursor;
    st.mouse.place(at, size, mickeys, stage);
}
