//! The Sound Blaster 16's FM chip, a YMF262 (OPL3), at 388h-38Bh (AdLib compatible) and at the
//! card's 220h-223h and 228h-229h: register latches, the status register and its two timers, and
//! the synthesized samples, which the DSP's output mixes in (sb.rs).
//!
//! Timing: register writes take effect at the program's time (the PIT ticks delivered, which is
//! when its music interrupt runs), so samples are rendered up to that time before each write. The
//! DSP's playback, paced by the host, takes them from a FIFO.
//!
//! The timers only serve detection: AudioLib starts timer 1 (80 us) and reads the status port 100
//! times (AL_DetectFM). So the chip's clock is port accesses (about 1 us each on ISA) as well as
//! host time.

use std::collections::VecDeque;

use super::opl3::Opl3;

/// PIT ticks per second (the program's clock).
const PIT_HZ: u64 = 1_193_182;
/// At most this much music waits for the DSP (samples at Opl3::RATE): more is dropped.
const FIFO_MAX: usize = Opl3::RATE as usize / 8;
/// What is kept after a drop.
const FIFO_KEEP: usize = Opl3::RATE as usize / 25;

pub struct Fm {
    chip: Opl3,
    /// The register latched by each address port (bank 0: 388h/220h/228h, bank 1: 38Ah/222h).
    addr: [u16; 2],
    /// Timer registers (02h, 03h), control (04h) and the status flags (bits 7-5).
    timer: [u8; 2],
    started: [Option<u64>; 2],
    masked: [bool; 2],
    flags: u8,
    /// The chip's clock in microseconds: port accesses.
    accesses: u64,
    /// Samples rendered since the start, and the program's time in samples.
    rendered: u64,
    /// Rendered samples the DSP hasn't taken yet.
    fifo: VecDeque<(i16, i16)>,
    /// Whether a note was ever keyed on: until then there is nothing to mix.
    pub active: bool,
    /// For the DSP's resampling: the fraction of an FM sample owed.
    frac: u64,
    #[cfg(not(target_family = "wasm"))]
    wav: Option<super::sb::WavDump>,
}

impl Fm {
    pub fn new() -> Self {
        Fm {
            chip: Opl3::new(),
            addr: [0; 2],
            timer: [0; 2],
            started: [None; 2],
            masked: [false; 2],
            flags: 0,
            accesses: 0,
            rendered: 0,
            fifo: VecDeque::new(),
            active: false,
            frac: 0,
            #[cfg(not(target_family = "wasm"))]
            wav: host::env_var("THESEUS_OPL_WAV")
                .map(|p| super::sb::WavDump::create(&p, Opl3::RATE)),
        }
    }

    /// Microseconds on the chip's clock.
    fn now_us(&self) -> u64 {
        self.accesses + host::host().time_ns() as u64 / 1000
    }

    /// Set the status flags of timers that expired.
    fn run_timers(&mut self) {
        let now = self.now_us();
        for t in 0..2 {
            let Some(start) = self.started[t] else {
                continue;
            };
            let unit = if t == 0 { 80 } else { 320 };
            if !self.masked[t] && now - start >= (256 - self.timer[t] as u64) * unit {
                self.flags |= 0x80 | (0x40 >> t);
            }
        }
    }

    /// Render up to the program's time `ticks` (PIT ticks).
    fn catch_up(&mut self, ticks: u64) {
        let due = ticks * Opl3::RATE as u64 / PIT_HZ;
        if !self.active {
            // Nothing has played: no need to render silence, just keep the time.
            self.rendered = self.rendered.max(due);
            return;
        }
        while self.rendered < due {
            self.push_sample();
        }
        if self.fifo.len() > FIFO_MAX {
            let drop = self.fifo.len() - FIFO_KEEP;
            self.fifo.drain(..drop);
        }
    }

    fn push_sample(&mut self) {
        let s = self.chip.generate();
        #[cfg(not(target_family = "wasm"))]
        if let Some(w) = &mut self.wav {
            w.put(&[s]);
        }
        self.fifo.push_back(s);
        self.rendered += 1;
    }

    pub fn read(&mut self, port: u16) -> u8 {
        self.accesses += 1;
        // Only the status port answers (the base address of either chip address).
        if port & 3 != 0 && port & 0xf != 8 {
            return 0xff;
        }
        self.run_timers();
        self.flags
    }

    /// `ticks`: the program's time (PIT ticks delivered).
    pub fn write(&mut self, port: u16, v: u8, ticks: u64) {
        self.accesses += 1;
        let bank = match port {
            0x38a | 0x38b | 0x222 | 0x223 => 1,
            _ => 0,
        };
        if port & 1 == 0 {
            self.addr[bank] = (bank as u16) << 8 | v as u16;
            return;
        }
        let reg = self.addr[bank];
        match reg {
            0x02 => self.timer[0] = v,
            0x03 => self.timer[1] = v,
            0x04 => {
                if v & 0x80 != 0 {
                    self.flags = 0;
                } else {
                    let now = self.now_us();
                    self.masked = [v & 0x40 != 0, v & 0x20 != 0];
                    for t in 0..2 {
                        if v & (1 << t) == 0 {
                            self.started[t] = None;
                        } else if self.started[t].is_none() {
                            self.started[t] = Some(now);
                        }
                    }
                }
                return;
            }
            _ => {}
        }
        if !self.active && (reg & 0xf0 == 0xb0 && v & 0x20 != 0 || reg == 0xbd && v & 0x1f != 0) {
            self.active = true;
        }
        self.catch_up(ticks);
        self.chip.write(reg, v);
    }

    /// Mix FM into `out` (stereo frames at `rate` Hz, added with saturation, at `gain` for left
    /// and right), taking the samples rendered up to the program's time `ticks`.
    pub fn mix(&mut self, out: &mut [(i16, i16)], rate: u32, ticks: u64, gain: (f32, f32)) {
        if !self.active {
            return;
        }
        self.catch_up(ticks);
        for o in out.iter_mut() {
            // FM samples for this output frame: Opl3::RATE / rate, the fraction carried.
            self.frac += Opl3::RATE as u64;
            let n = self.frac / rate as u64;
            self.frac %= rate as u64;
            let (mut l, mut r) = (0i32, 0i32);
            for _ in 0..n {
                // The DSP runs ahead of the program (it was stopped, or the host wants more):
                // render ahead rather than leave a gap.
                if self.fifo.is_empty() {
                    self.push_sample();
                }
                let (a, b) = self.fifo.pop_front().unwrap();
                l += a as i32;
                r += b as i32;
            }
            if n > 0 {
                let n = n as f32;
                o.0 = (o.0 as f32 + l as f32 / n * gain.0).clamp(-32768.0, 32767.0) as i16;
                o.1 = (o.1 as f32 + r as f32 / n * gain.1).clamp(-32768.0, 32767.0) as i16;
            }
        }
    }
}
