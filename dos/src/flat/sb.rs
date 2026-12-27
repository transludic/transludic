//! A Sound Blaster 16 (DSP 4.05) at 220h with its two 8237 DMA controllers: digital audio from
//! the program's DMA buffer to the host's audio stream, with an interrupt at the end of each
//! DSP block.
//!
//! Playback is paced by the host: a block is taken from the DMA buffer when the host stream
//! has less than LEAD_MS queued, and only after the program acknowledged the previous block's
//! interrupt (it refills that part of the buffer in the handler).

use runtime::Memory;

use super::fm::Fm;
use super::todo_once;

/// IRQ and DMA channels, as in the BLASTER variable and the program's setup.
pub const IRQ: u8 = 5;
const LEAD_MS: u32 = 60;
/// Below this much queued the host is about to run dry (music alone while a block's interrupt
/// waits).
const DRY_MS: u32 = 10;

#[derive(Default, Clone, Copy, Debug)]
pub struct DmaChannel {
    base_addr: u16,
    base_count: u16,
    page: u8,
    /// Current position in units (bytes or words) from the base, and whether the channel
    /// auto-initializes at the end.
    pos: u32,
    auto_init: bool,
    masked: bool,
}

impl DmaChannel {
    fn new() -> Self {
        DmaChannel {
            masked: true,
            ..Default::default()
        }
    }
}

#[derive(Default)]
pub struct Dma {
    pub ch: [DmaChannel; 8],
    flip_flop: [bool; 2],
}

impl Dma {
    pub fn new() -> Self {
        Dma {
            ch: [DmaChannel::new(); 8],
            flip_flop: [false; 2],
        }
    }

    /// The physical address and length in bytes of a channel's buffer.
    fn buffer(&self, c: usize) -> (u32, u32) {
        let ch = &self.ch[c];
        if c >= 4 {
            let addr = ((ch.page as u32 & 0xfe) << 16) | ((ch.base_addr as u32) << 1);
            (addr, (ch.base_count as u32 + 1) * 2)
        } else {
            (
                ((ch.page as u32) << 16) | ch.base_addr as u32,
                ch.base_count as u32 + 1,
            )
        }
    }

    fn write16(ff: &mut bool, v: &mut u16, data: u8) {
        *v = if *ff {
            (*v & 0x00ff) | ((data as u16) << 8)
        } else {
            (*v & 0xff00) | data as u16
        };
        *ff = !*ff;
    }

    pub fn out(&mut self, port: u16, data: u8) {
        match port {
            0x00..=0x07 => {
                let c = (port / 2) as usize;
                let ch = &mut self.ch[c];
                if port & 1 == 0 {
                    Self::write16(&mut self.flip_flop[0], &mut ch.base_addr, data);
                } else {
                    Self::write16(&mut self.flip_flop[0], &mut ch.base_count, data);
                }
                ch.pos = 0;
            }
            0xc0..=0xce if port & 1 == 0 => {
                let c = 4 + ((port - 0xc0) / 4) as usize;
                let ch = &mut self.ch[c];
                if (port - 0xc0) & 2 == 0 {
                    Self::write16(&mut self.flip_flop[1], &mut ch.base_addr, data);
                } else {
                    Self::write16(&mut self.flip_flop[1], &mut ch.base_count, data);
                }
                ch.pos = 0;
            }
            // Single channel mask.
            0x0a => self.ch[(data & 3) as usize].masked = data & 4 != 0,
            0xd4 => self.ch[4 + (data & 3) as usize].masked = data & 4 != 0,
            // Mode: auto-init is bit 4.
            0x0b => self.ch[(data & 3) as usize].auto_init = data & 0x10 != 0,
            0xd6 => self.ch[4 + (data & 3) as usize].auto_init = data & 0x10 != 0,
            0x0c => self.flip_flop[0] = false,
            0xd8 => self.flip_flop[1] = false,
            // Master clear: everything masked.
            0x0d | 0xda => {
                let r = if port == 0x0d { 0..4 } else { 4..8 };
                for c in r {
                    self.ch[c].masked = true;
                }
                self.flip_flop[(port == 0xda) as usize] = false;
            }
            0x0e | 0xdc => {
                let r = if port == 0x0e { 0..4 } else { 4..8 };
                for c in r {
                    self.ch[c].masked = false;
                }
            }
            0x0f | 0xde => {
                let base = if port == 0x0f { 0 } else { 4 };
                for i in 0..4 {
                    self.ch[base + i].masked = data & (1 << i) != 0;
                }
            }
            0x87 => self.ch[0].page = data,
            0x83 => self.ch[1].page = data,
            0x81 => self.ch[2].page = data,
            0x82 => self.ch[3].page = data,
            0x8b => self.ch[5].page = data,
            0x89 => self.ch[6].page = data,
            0x8a => self.ch[7].page = data,
            0x8f => self.ch[4].page = data,
            _ => todo_once(format!("dma out {port:02x}h")),
        }
    }

    /// Reads of the current address and count (programs read them for the play position).
    pub fn in_(&mut self, port: u16) -> u8 {
        let (c, ff, is_addr) = match port {
            0x00..=0x07 => ((port / 2) as usize, 0, port & 1 == 0),
            0xc0..=0xce => (4 + ((port - 0xc0) / 4) as usize, 1, (port - 0xc0) & 2 == 0),
            0x08 | 0xd0 => return 0, // status
            0x87 => return self.ch[0].page,
            0x83 => return self.ch[1].page,
            0x81 => return self.ch[2].page,
            0x82 => return self.ch[3].page,
            0x8f => return self.ch[4].page,
            0x8b => return self.ch[5].page,
            0x89 => return self.ch[6].page,
            0x8a => return self.ch[7].page,
            _ => return 0xff,
        };
        let ch = &self.ch[c];
        let v = if is_addr {
            ch.base_addr.wrapping_add(ch.pos as u16)
        } else {
            ch.base_count.wrapping_sub(ch.pos as u16)
        };
        let hi = self.flip_flop[ff];
        self.flip_flop[ff] = !hi;
        if hi { (v >> 8) as u8 } else { v as u8 }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Format {
    bits16: bool,
    stereo: bool,
    signed: bool,
}

pub struct SoundBlaster {
    pub dma: Dma,
    /// DSP input (command and its argument bytes) and output.
    cmd: Vec<u8>,
    out: std::collections::VecDeque<u8>,
    reset_latch: bool,
    rate: u32,
    /// `rate` came from a time constant (40h): on SB Pro stereo that counts both channels'
    /// samples, so frames go at half of it (issue 1788).
    rate_tc: bool,
    /// A DSP 80h silence block (frames) waiting to play; its end raises the 8-bit interrupt.
    silence: Option<u32>,
    block_len: u32,
    /// The running transfer: format, block length in units of its DMA channel, auto-init;
    /// and how far into the block playback is.
    transfer: Option<(Format, u32, bool)>,
    paused: bool,
    block_pos: u32,
    pub mixer_index: u8,
    mixer: [u8; 256],
    /// Interrupt status (mixer 82h): bit 0 an 8-bit, bit 1 a 16-bit block ended.
    pub irq_status: u8,
    /// A block ended and its interrupt hasn't been delivered: the edge on the IRQ line. The
    /// interrupt is raised once per block (not again while the handler hasn't acknowledged
    /// it); acknowledging or resetting before delivery withdraws it.
    irq_raised: bool,
    stream: Option<(host::AudioStream, u32)>,
    scratch: Vec<u8>,
    frames: Vec<(i16, i16)>,
    /// The FM chip (music), mixed into the output.
    pub fm: Fm,
    /// The PC speaker's square wave (Hz), mixed in too, and its phase (0-1).
    pub speaker: Option<u32>,
    speaker_phase: f32,
    /// THESEUS_WAV=<path>: everything sent to the host, also to a WAV file (native only).
    #[cfg(not(target_family = "wasm"))]
    wav: Option<WavDump>,
    /// Why the last pump sent no digital block (logged when it changes), and the last DSP
    /// command: to see where playback stands.
    gate: &'static str,
    last_cmd: u8,
    irq_wait: u32,
}

impl SoundBlaster {
    pub fn new() -> Self {
        let mut mixer = [0u8; 256];
        mixer_defaults(&mut mixer);
        mixer[0x80] = 0x02; // IRQ 5
        mixer[0x81] = 0x22; // DMA 1 and 5
        SoundBlaster {
            dma: Dma::new(),
            cmd: Vec::new(),
            out: Default::default(),
            reset_latch: false,
            rate: 11025,
            rate_tc: false,
            silence: None,
            block_len: 0x800,
            transfer: None,
            paused: false,
            block_pos: 0,
            mixer_index: 0,
            mixer,
            irq_status: 0,
            irq_raised: false,
            stream: None,
            scratch: Vec::new(),
            frames: Vec::new(),
            fm: Fm::new(),
            speaker: None,
            speaker_phase: 0.0,
            #[cfg(not(target_family = "wasm"))]
            wav: None,
            gate: "",
            last_cmd: 0,
            irq_wait: 0,
        }
    }

    /// The frames last sent to the host (tests).
    #[cfg(test)]
    pub fn last_sent(&self) -> &[(i16, i16)] {
        &self.frames
    }

    /// Note why pump stands where it does, logged when that changes.
    fn set_gate(&mut self, gate: &'static str) {
        if self.gate != gate {
            log::info!(
                "sb: pump {gate} (last DSP command {:02x}h, transfer {:?})",
                self.last_cmd,
                self.transfer
            );
            self.gate = gate;
        }
    }

    pub fn irq_pending(&self) -> bool {
        self.irq_status & 3 != 0
    }

    /// Whether an IRQ edge is currently raised and waiting to be delivered to the CPU.
    pub fn irq_raised(&self) -> bool {
        self.irq_raised
    }

    /// Whether the Sound Blaster has an IRQ raised or an unpaused transfer/silence ready to pump.
    pub fn work_ready(&self) -> bool {
        self.irq_raised || self.silence.is_some() || (self.transfer.is_some() && !self.paused)
    }

    /// Whether a block's interrupt is waiting to be delivered; taking it delivers it.
    pub fn take_irq(&mut self) -> bool {
        std::mem::take(&mut self.irq_raised)
    }

    fn ack(&mut self, bits: u8) {
        self.irq_status &= !bits;
        if !self.irq_pending() {
            self.irq_raised = false;
        }
    }

    pub fn in_(&mut self, port: u16) -> u8 {
        match port & 0xf {
            0x5 => {
                self.mixer[self.mixer_index as usize]
                    | if self.mixer_index == 0x82 {
                        self.irq_status
                    } else {
                        0
                    }
            }
            0x4 => self.mixer_index,
            0xa => self.out.pop_front().unwrap_or(0xff),
            0xc => 0x00, // ready for a command
            0xe => {
                // Data available, and the 8-bit interrupt's acknowledge.
                self.ack(1);
                if self.out.is_empty() { 0x00 } else { 0x80 }
            }
            0xf => {
                self.ack(2);
                0xff
            }
            _ => 0xff,
        }
    }

    pub fn out(&mut self, port: u16, v: u8) {
        match port & 0xf {
            0x4 => self.mixer_index = v,
            0x5 => {
                if self.mixer_index == 0x00 {
                    mixer_defaults(&mut self.mixer);
                } else if self.mixer_index != 0x82 {
                    self.mixer[self.mixer_index as usize] = v;
                }
            }
            0x6 => {
                if v & 1 != 0 {
                    self.reset_latch = true;
                } else if self.reset_latch {
                    self.reset_latch = false;
                    self.cmd.clear();
                    self.out.clear();
                    self.out.push_back(0xaa);
                    self.transfer = None;
                    self.silence = None;
                    self.irq_status = 0;
                    self.irq_raised = false;
                }
            }
            0xc => {
                self.cmd.push(v);
                self.command();
            }
            _ => {}
        }
    }

    /// Run the DSP command in `cmd` once all its argument bytes are there.
    fn command(&mut self) {
        let c = self.cmd[0];
        let args = match c {
            // 04h/0Fh, 05h/0Eh: SB16 ASP mode, codec parameter, register set/get (issue 1787).
            0x04 | 0x0f | 0x10 | 0x40 | 0xe0 | 0xe4 | 0x38 => 1,
            0x05 | 0x0e | 0x14 | 0x16 | 0x17 | 0x24 | 0x41 | 0x42 | 0x48 | 0x74..=0x77 | 0x80 => 2,
            0xb0..=0xcf => 3,
            _ => 0,
        };
        if self.cmd.len() < 1 + args {
            return;
        }
        let a = std::mem::take(&mut self.cmd);
        self.last_cmd = c;
        let len16 = |lo: u8, hi: u8| (lo as u32 | (hi as u32) << 8) + 1;
        match c {
            0x10 => {} // direct DAC
            0x40 => {
                let tc = a.get(1).copied().unwrap_or(0) as u32;
                self.rate = 1_000_000u32
                    .checked_div(256u32.saturating_sub(tc))
                    .unwrap_or(1_000_000);
                self.rate_tc = true;
            }
            0x41 | 0x42 => {
                let b = |i: usize| a.get(i).copied().unwrap_or(0) as u32;
                self.rate = (b(1) << 8) | b(2);
                self.rate_tc = false;
            }
            // Silence for length samples (no DMA), then the 8-bit interrupt.
            0x80 => self.silence = Some(len16(a[1], a[2])),
            // No ASP on this card: the arguments are taken, nothing is answered.
            0x04 | 0x05 | 0x0e | 0x0f => todo_once(format!("SB16 ASP command {c:02x}h")),
            0x48 => self.block_len = len16(a[1], a[2]),
            // 8-bit single cycle / auto-init (DSP 1-3 style, mono unless the SB Pro mixer says).
            0x14 | 0x1c | 0x90 | 0x91 => {
                if c == 0x14 {
                    self.block_len = len16(a[1], a[2]);
                }
                let stereo = self.mixer[0x0e] & 2 != 0;
                self.start(
                    Format {
                        bits16: false,
                        stereo,
                        signed: false,
                    },
                    self.block_len,
                    matches!(c, 0x1c | 0x90),
                );
            }
            // SB16 transfers: command (bit 3 = 8-bit/16-bit family, bit 2 auto-init), mode
            // (bit 4 signed, bit 5 stereo), length - 1 in samples.
            0xb0..=0xcf => {
                let fmt = Format {
                    bits16: c & 0xf0 == 0xb0,
                    stereo: a[1] & 0x20 != 0,
                    signed: a[1] & 0x10 != 0,
                };
                if c & 8 != 0 {
                    todo_once(format!("SB16 recording ({c:02x}h)"));
                } else {
                    self.start(fmt, len16(a[2], a[3]), c & 4 != 0);
                }
            }
            0xd0 | 0xd5 => self.paused = true,
            0xd4 | 0xd6 => self.paused = false,
            0xd9 | 0xda => {
                if let Some(t) = &mut self.transfer {
                    t.2 = false;
                }
            }
            0xd1 | 0xd3 => {}
            0xd8 => self.out.push_back(0xff),
            0xe0 => self.out.push_back(!a[1]),
            0xe1 => {
                self.out.push_back(4);
                self.out.push_back(5);
            }
            0xe3 => {
                for &b in b"COPYRIGHT (C) CREATIVE TECHNOLOGY LTD, 1992.\0" {
                    self.out.push_back(b);
                }
            }
            0xe4 => self.mixer[0xff] = a[1],
            0xe8 => self.out.push_back(self.mixer[0xff]),
            0xf2 | 0xf3 => {
                self.irq_status |= if c == 0xf2 { 1 } else { 2 };
                self.irq_raised = true;
            }
            _ => todo_once(format!("SB DSP command {c:02x}h")),
        }
    }

    fn start(&mut self, fmt: Format, block_len: u32, auto: bool) {
        log::info!(
            "sb: play {fmt:?} at {} Hz, blocks of {block_len}, auto-init {auto}",
            self.rate
        );
        self.transfer = Some((fmt, block_len, auto));
        self.block_pos = 0;
        self.paused = false;
    }

    /// Feed the host stream from the DMA buffer: whole DSP blocks while the host has less than
    /// LEAD_MS queued and no block's interrupt is waiting to be acknowledged.
    /// The host stream at `rate` (made, or remade for a new rate), and whether it wants more
    /// (less than LEAD_MS queued).
    fn stream_wants(&mut self, rate: u32) -> bool {
        if self.stream.as_ref().is_none_or(|(_, r)| *r != rate) {
            let s = host::host().create_audio_stream(host::AudioSpec {
                sample_rate: rate,
                channels: 2,
            });
            s.resume();
            self.stream = Some((s, rate));
        }
        let lead = rate * 4 * LEAD_MS / 1000;
        self.stream.as_ref().unwrap().0.queued_bytes() < lead
    }

    /// Send `self.frames` to the host, with the FM chip's music mixed in: each at its mixer
    /// volume (voice 32h/33h, FM 34h/35h; the master volume is left to the host).
    fn send(&mut self, rate: u32, ticks: u64) {
        let voice = (gain(self.mixer[0x32]), gain(self.mixer[0x33]));
        if voice != (1.0, 1.0) {
            for f in &mut self.frames {
                *f = ((f.0 as f32 * voice.0) as i16, (f.1 as f32 * voice.1) as i16);
            }
        }
        let fm = (gain(self.mixer[0x34]), gain(self.mixer[0x35]));
        self.fm.mix(&mut self.frames, rate, ticks, fm);
        self.mix_speaker(rate);
        self.scratch.clear();
        for &(l, r) in &self.frames {
            self.scratch.extend_from_slice(&l.to_le_bytes());
            self.scratch.extend_from_slice(&r.to_le_bytes());
        }
        #[cfg(not(target_family = "wasm"))]
        {
            if self.wav.is_none() {
                self.wav = host::env_var("THESEUS_WAV").map(|p| WavDump::create(&p, rate));
            }
            if let Some(w) = &mut self.wav {
                w.put(&self.frames);
            }
        }
        self.stream.as_ref().unwrap().0.put_data(&self.scratch);
    }

    /// Add the PC speaker's square wave (at a quarter of full scale) to `frames` at `rate` Hz.
    fn mix_speaker(&mut self, rate: u32) {
        let Some(hz) = self.speaker else {
            return;
        };
        let step = hz as f32 / rate as f32;
        for f in &mut self.frames {
            let v: i16 = if self.speaker_phase < 0.5 {
                8192
            } else {
                -8192
            };
            *f = (f.0.saturating_add(v), f.1.saturating_add(v));
            self.speaker_phase = (self.speaker_phase + step).fract();
        }
    }

    /// The music (and the speaker) alone, in 10 ms blocks, up to LEAD_MS queued; with
    /// `dry_only`, only while the host has less than DRY_MS left.
    fn music_alone(&mut self, ticks: u64, dry_only: bool) {
        if !self.fm.active && self.speaker.is_none() {
            return;
        }
        let rate = self.stream.as_ref().map_or(22050, |s| s.1);
        // Bytes (16-bit stereo) and frames per 10 ms block at `rate`.
        let dry = rate
            .saturating_mul(4 * DRY_MS)
            .checked_div(1000)
            .unwrap_or(0);
        let block = (rate as usize).checked_div(100).unwrap_or(0);
        while self.stream_wants(rate)
            && (!dry_only
                || self
                    .stream
                    .as_ref()
                    .is_some_and(|s| s.0.queued_bytes() < dry))
        {
            self.frames.clear();
            self.frames.resize(block, (0, 0));
            self.send(rate, ticks);
        }
    }

    /// Frames per second for a transfer in `stereo`: the 40h time constant's rate counts the
    /// samples of both channels (Creative: tc = 256 - 1000000 / (channels * rate)).
    fn frame_rate(&self, stereo: bool) -> u32 {
        if self.rate_tc && stereo {
            self.rate >> 1
        } else {
            self.rate
        }
    }

    /// The running transfer's frame rate (tests).
    #[cfg(test)]
    pub fn play_rate(&self) -> Option<u32> {
        self.transfer.map(|(fmt, _, _)| self.frame_rate(fmt.stereo))
    }

    /// Whether the DSP has bytes for the program to read (tests).
    #[cfg(test)]
    pub fn dsp_output_pending(&self) -> bool {
        !self.out.is_empty()
    }

    /// Feed the host. `ticks`: the program's time (PIT ticks delivered), for the FM music.
    pub fn pump(&mut self, memory: &Memory, ticks: u64) {
        if let Some(n) = self.silence
            && !self.irq_pending()
        {
            self.set_gate("silence");
            let rate = self.frame_rate(false).clamp(4000, 48000);
            if !self.stream_wants(rate) {
                return;
            }
            self.frames.clear();
            self.frames.resize(n as usize, (0, 0));
            self.send(rate, ticks);
            self.silence = None;
            self.irq_status |= 1;
            self.irq_raised = true;
            return;
        }
        let Some((fmt, block_len, auto)) = self.transfer else {
            self.set_gate("idle");
            self.music_alone(ticks, false);
            return;
        };
        // While no digital block can go out, the music (and the speaker) still play: on the
        // card the FM chip reaches the mixer on its own path, whatever the DSP does (issue
        // 1662: a driver that pauses the DSP after a sample, or stops its DMA, and leaves the
        // transfer there).
        if self.paused {
            self.set_gate("paused");
            self.music_alone(ticks, false);
            return;
        }
        if self.irq_pending() {
            self.irq_wait = self.irq_wait.saturating_add(1);
            if self.irq_wait > 5000 {
                self.set_gate("waits for an interrupt acknowledge");
            }
            // Between blocks this is the normal state (the handler refills the buffer, then
            // the next block goes out): music alone only once the host has run dry, so a
            // late acknowledge doesn't put gaps into the digital stream.
            self.music_alone(ticks, true);
            return;
        }
        self.irq_wait = 0;
        let c = if fmt.bits16 { 5 } else { 1 };
        if self.dma.ch[c].masked {
            self.set_gate("dma masked");
            self.music_alone(ticks, false);
            return;
        }
        self.set_gate("playing");
        let rate = self.frame_rate(fmt.stereo).clamp(4000, 48000);
        if !self.stream_wants(rate) {
            return;
        }
        // One block: from the DMA channel's position, wrapping at its end.
        let (addr, len) = self.dma.buffer(c);
        let unit = if c >= 4 { 2 } else { 1 };
        let bytes = block_len * unit;
        self.frames.clear();
        let frame = (if fmt.bits16 { 2 } else { 1 }) * (if fmt.stereo { 2 } else { 1 });
        let mut raw = Vec::with_capacity(bytes as usize);
        let ch = &mut self.dma.ch[c];
        let mut pos = ch.pos * unit;
        // The page register reaches 16 MB; guest memory may be smaller (a real-mode program's
        // is 1.1 MB). A buffer byte past its end reads as nothing: its frame is silence
        // (logged once), never a panic (issue 888).
        let mut outside = false;
        for _ in 0..bytes {
            let b = memory
                .bytes
                .get((addr + pos % len.max(1)) as usize)
                .copied();
            outside |= b.is_none();
            raw.push(b);
            pos += 1;
        }
        if outside {
            super::info_once(format!(
                "sb: DMA channel {c} buffer {addr:#x}+{len:#x} is past the end of memory: silence"
            ));
        }
        let end = pos >= len;
        ch.pos = (pos % len.max(1)) / unit;
        for f in raw.chunks_exact(frame) {
            if f.iter().any(Option::is_none) {
                self.frames.push((0, 0));
                continue;
            }
            let mut fb = [0u8; 4]; // a frame is at most 16-bit stereo
            for (d, b) in fb.iter_mut().zip(f) {
                *d = b.unwrap_or(0);
            }
            let f = &fb;
            let sample = |i: usize| -> i16 {
                if fmt.bits16 {
                    let v = i16::from_le_bytes([f[i * 2], f[i * 2 + 1]]);
                    if fmt.signed {
                        v
                    } else {
                        (v as u16 ^ 0x8000) as i16
                    }
                } else {
                    let v = f[i];
                    let v = if fmt.signed {
                        v as i8 as i16
                    } else {
                        v as i16 - 128
                    };
                    v << 8
                }
            };
            let (l, r) = if fmt.stereo {
                (sample(0), sample(1))
            } else {
                (sample(0), sample(0))
            };
            self.frames.push((l, r));
        }
        self.send(rate, ticks);
        self.irq_status |= if fmt.bits16 { 2 } else { 1 };
        self.irq_raised = true;
        if !auto {
            self.transfer = None;
        }
        if end && !self.dma.ch[c].auto_init {
            self.dma.ch[c].masked = true;
        }
    }
}

/// The SB16 mixer's volumes after a reset (master, voice, FM: level 24 of 31).
fn mixer_defaults(mixer: &mut [u8; 256]) {
    for r in 0x30..=0x35 {
        mixer[r] = 0xc0;
    }
}

/// An SB16 mixer volume register (level in bits 7-3, 2 dB steps down from 31) as a gain.
fn gain(reg: u8) -> f32 {
    let level = reg >> 3;
    if level == 0 {
        0.0
    } else {
        10f32.powf(-((31 - level) as f32) / 10.0)
    }
}

/// A 16-bit stereo WAV file written as samples come (debugging and checks: THESEUS_WAV,
/// THESEUS_OPL_WAV). The header's sizes are brought up to date every second of audio, since the
/// program may end without unwinding.
#[cfg(not(target_family = "wasm"))]
pub struct WavDump {
    file: std::fs::File,
    rate: u32,
    frames: u64,
    buf: Vec<u8>,
}

#[cfg(not(target_family = "wasm"))]
impl WavDump {
    pub fn create(path: &str, rate: u32) -> Self {
        let file = std::fs::File::create(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        log::info!("audio: writing {rate} Hz to {path}");
        let mut w = WavDump {
            file,
            rate,
            frames: 0,
            buf: Vec::new(),
        };
        w.flush();
        w
    }

    pub fn put(&mut self, frames: &[(i16, i16)]) {
        for &(l, r) in frames {
            self.buf.extend_from_slice(&l.to_le_bytes());
            self.buf.extend_from_slice(&r.to_le_bytes());
        }
        if self.buf.len() >= self.rate as usize * 4 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        use std::io::{Seek, SeekFrom, Write};
        self.frames += self.buf.len() as u64 / 4;
        let data = (self.frames * 4) as u32;
        let mut h = Vec::with_capacity(44);
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&(36 + data).to_le_bytes());
        h.extend_from_slice(b"WAVEfmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&2u16.to_le_bytes());
        h.extend_from_slice(&self.rate.to_le_bytes());
        h.extend_from_slice(&(self.rate * 4).to_le_bytes());
        h.extend_from_slice(&4u16.to_le_bytes());
        h.extend_from_slice(&16u16.to_le_bytes());
        h.extend_from_slice(b"data");
        h.extend_from_slice(&data.to_le_bytes());
        let _ = self.file.seek(SeekFrom::End(0));
        let _ = self.file.write_all(&self.buf);
        self.buf.clear();
        let _ = self.file.seek(SeekFrom::Start(0));
        let _ = self.file.write_all(&h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irq_once_per_block() {
        let mut sb = SoundBlaster::new();
        // DSP F2h (force an 8-bit interrupt): raised once, however long it goes unacknowledged.
        sb.out(0x22c, 0xf2);
        assert!(sb.irq_pending());
        assert!(sb.take_irq());
        assert!(!sb.take_irq());
        assert!(sb.irq_pending());
        sb.in_(0x22e);
        assert!(!sb.irq_pending());
        assert!(!sb.take_irq());
        // Acknowledged before delivery: withdrawn.
        sb.out(0x22c, 0xf3);
        sb.in_(0x22f);
        assert!(!sb.take_irq());
        // A DSP reset withdraws it too.
        sb.out(0x22c, 0xf2);
        sb.out(0x226, 1);
        sb.out(0x226, 0);
        assert!(!sb.take_irq());
    }
}
