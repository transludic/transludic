//! The VGA: modes 03h (text, shown only as the console log) and 13h (320x200, 256 colors,
//! chained), the DAC, the registers programs poll or set, and presenting frames to the host;
//! and a VBE 2.0 BIOS's 8-bit modes with a linear framebuffer (int 10h 4Fxx in bios.rs).

use std::sync::Mutex;

use runtime::Memory;

/// The VBE linear framebuffer: its "physical" address (as the mode info gives it; DPMI 0800h
/// maps it), where it is in guest memory (above the DPMI heap, see mod.rs), and its size.
pub const LFB_PHYS: u32 = 0xe000_0000;
pub const LFB_BASE: u32 = 0x380_0000;
pub const VRAM: u32 = 4 << 20;

/// The VBE modes offered: number, width, height (8 bits per pixel, packed).
pub const VESA_MODES: [(u16, u32, u32); 4] = [
    (0x100, 640, 400),
    (0x101, 640, 480),
    (0x103, 800, 600),
    (0x105, 1024, 768),
];

/// Whether the guest memory (`mem_len` bytes: a real-mode program's is 1 MB) has room for
/// the framebuffer (else there is no VBE).
pub fn vesa_available(mem_len: usize) -> bool {
    let guest = (runtime::guest_size() as u64).min(mem_len as u64);
    guest >= (LFB_BASE + VRAM) as u64 + 0x10_0000
}

/// A VBE mode in use.
#[derive(Clone, Copy, Debug)]
pub struct Vesa {
    pub mode: u16,
    pub width: u32,
    pub height: u32,
    /// The display start (4F07h), bytes into the framebuffer.
    pub start: u32,
    /// Banked access (set without 4F02h's bit 14): window A at A0000h shows 64 KB of the
    /// framebuffer from `bank` * 64 KB (4F05h).
    pub banked: bool,
    pub bank: u32,
}

pub struct Vga {
    pub mode: u8,
    /// A VBE mode, if one is set (`mode` is then 0xff).
    pub vesa: Option<Vesa>,
    /// The window, its surface and the surface's size.
    window: Option<(host::Window, host::Surface, (u32, u32))>,
    /// The window's title (see super::window_title).
    pub title: String,
    /// The DAC: 6-bit R, G, B.
    dac: [[u8; 3]; 256],
    /// Port 0x3c8/0x3c7 index and the component (0-2) the next 0x3c9 access is.
    write_index: (u8, u8),
    read_index: (u8, u8),
    /// The DAC state (port 3C7h read): the last index written was the read index (3C7h).
    dac_reading: bool,
    /// The pixel mask (port 3C6h).
    dac_mask: u8,
    pub seq_index: u8,
    pub seq: [u8; 8],
    pub crtc_index: u8,
    pub crtc: [u8; 0x20],
    pub gc_index: u8,
    pub gc: [u8; 9],
    pub attr_flip: bool,
    pub attr_index: u8,
    /// Host time (ms) of the last frame presented, and how many have been.
    last_present: u32,
    pub frames: u64,
    /// Host time (ms) of the last frame the program finished (pace.rs), if it was presented then:
    /// while they come, the periodic present only shows palette changes between them.
    frame_done_at: Option<u32>,
    /// The last frame presented (pixels and palette), to skip presenting it again unchanged.
    shown: Vec<u8>,
    shown_palette: Vec<u8>,
    palette_dirty: bool,
    warned_unchained: bool,
}

impl Vga {
    pub fn new() -> Self {
        let mut dac = [[0u8; 3]; 256];
        for (i, c) in dac.iter_mut().enumerate() {
            let v = (i & 63) as u8;
            *c = [v, v, v];
        }
        Vga {
            mode: 3,
            vesa: None,
            window: None,
            title: String::new(),
            dac,
            write_index: (0, 0),
            read_index: (0, 0),
            dac_reading: false,
            dac_mask: 0xff,
            seq_index: 0,
            seq: [0; 8],
            crtc_index: 0,
            crtc: [0; 0x20],
            gc_index: 0,
            gc: [0; 9],
            attr_flip: false,
            attr_index: 0,
            last_present: 0,
            frames: 0,
            frame_done_at: None,
            shown: Vec::new(),
            shown_palette: Vec::new(),
            palette_dirty: true,
            warned_unchained: false,
        }
    }

    /// The window and a surface of `width` x `height` pixels, shown at `scale`.
    fn ensure_window(&mut self, width: u32, height: u32, scale: u32) {
        match &mut self.window {
            Some((window, surface, size)) => {
                if *size != (width, height) {
                    window.resize(width * scale, height * scale);
                    *surface = window.create_surface(width, height);
                    *size = (width, height);
                }
            }
            None => {
                let mut window =
                    host::host().create_window(&self.title, width * scale, height * scale);
                let surface = window.create_surface(width, height);
                self.window = Some((window, surface, (width, height)));
            }
        }
    }

    pub fn set_mode(&mut self, mode: u8, clear: bool, memory: &mut Memory) {
        self.mode = mode;
        self.vesa = None;
        match mode {
            0x13 => {
                self.seq[4] = 0x0e; // chain 4
                self.seq[2] = 0x0f;
                if clear {
                    memory.bytes[0xa0000..0xb0000].fill(0);
                }
                self.ensure_window(320, 200, 2);
                // A frame drawn elsewhere and copied in whole (a quarter of the page at least:
                // a copy in pieces counts once, at its start).
                runtime::dos::watch_frame_copies(0xa0000, 16000);
            }
            0x03 => runtime::dos::watch_frame_copies(0, u32::MAX),
            m => super::todo_once(format!("video mode {m:02x}h")),
        }
        self.palette_dirty = true;
    }

    /// Set VBE mode `vesa` (its framebuffer cleared unless `clear` is false).
    pub fn set_vesa(&mut self, vesa: Vesa, clear: bool, memory: &mut Memory) {
        log::info!(
            "vga: VBE mode {:03x}h, {}x{}",
            vesa.mode,
            vesa.width,
            vesa.height
        );
        self.mode = 0xff;
        self.vesa = Some(vesa);
        if clear {
            memory.bytes[LFB_BASE as usize..][..VRAM as usize].fill(0);
        }
        runtime::note_guest_top(LFB_BASE + VRAM);
        self.ensure_window(vesa.width, vesa.height, 1);
        self.palette_dirty = true;
        runtime::dos::watch_frame_copies(LFB_BASE, vesa.width * vesa.height / 4);
    }

    /// Banked VBE modes: the framebuffer is LFB_BASE.., and window A (A0000h-AFFFFh) holds a
    /// copy of the bank it shows. Write the window back into the framebuffer (before the frame
    /// is shown, and before the bank changes).
    pub fn sync_window(&mut self, memory: &mut Memory) {
        if let Some(v) = self.vesa.filter(|v| v.banked) {
            let at = (LFB_BASE + v.bank * 0x10000) as usize;
            memory.bytes.copy_within(0xa0000..0xb0000, at);
        }
    }

    /// 4F05h: show bank `bank` (64 KB units) in window A; false if it's past the framebuffer
    /// or no banked mode is set.
    pub fn set_bank(&mut self, bank: u32, memory: &mut Memory) -> bool {
        match self.vesa {
            Some(v) if v.banked && bank < VRAM / 0x10000 => {
                self.sync_window(memory);
                let from = (LFB_BASE + bank * 0x10000) as usize;
                memory.bytes.copy_within(from..from + 0x10000, 0xa0000);
                self.vesa = Some(Vesa { bank, ..v });
                true
            }
            _ => false,
        }
    }

    pub fn set_dac(&mut self, index: u8, rgb: [u8; 3]) {
        self.dac[index as usize] = rgb.map(|c| c & 63);
        self.palette_dirty = true;
    }

    pub fn dac(&self, index: u8) -> [u8; 3] {
        self.dac[index as usize]
    }

    /// Writes to the DAC and attribute ports (0x3c0-0x3c9).
    pub fn dac_out(&mut self, port: u16, v: u8) {
        match port {
            // The pixel mask: ANDed with each pixel before the DAC; only FFh (all) is drawn so.
            0x3c6 => {
                if v != 0xff {
                    super::todo_once(format!("VGA pixel mask {v:02x}h (not applied)"));
                }
                self.dac_mask = v;
            }
            0x3c7 => {
                self.read_index = (v, 0);
                self.dac_reading = true;
            }
            0x3c8 => {
                self.write_index = (v, 0);
                self.dac_reading = false;
            }
            0x3c9 => {
                let (i, c) = self.write_index;
                self.dac[i as usize][c as usize] = v & 63;
                self.palette_dirty = true;
                self.write_index = if c == 2 {
                    (i.wrapping_add(1), 0)
                } else {
                    (i, c + 1)
                };
            }
            _ => {}
        }
    }

    pub fn dac_in(&mut self, port: u16) -> u8 {
        match port {
            0x3c6 => self.dac_mask,
            // DAC state: bits 1-0 are 00b in write mode, 11b in read mode.
            0x3c7 => {
                if self.dac_reading {
                    3
                } else {
                    0
                }
            }
            0x3c8 => self.write_index.0,
            0x3c9 => {
                let (i, c) = self.read_index;
                let v = self.dac[i as usize][c as usize];
                self.read_index = if c == 2 {
                    (i.wrapping_add(1), 0)
                } else {
                    (i, c + 1)
                };
                v
            }
            _ => 0xff,
        }
    }

    /// The DAC as the host's palette (R, G, B, 0), 6 bits widened to 8.
    fn palette(&self) -> [u8; 1024] {
        let mut p = [0u8; 1024];
        for (i, c) in self.dac.iter().enumerate() {
            for k in 0..3 {
                p[i * 4 + k] = (c[k] << 2) | (c[k] >> 4);
            }
        }
        p
    }

    /// The frame shown now as a PPM image (debugging).
    pub fn ppm(&self, memory: &Memory) -> Vec<u8> {
        let palette = self.palette();
        if let Some(v) = self.vesa {
            let pixels = &memory.bytes[(LFB_BASE + v.start) as usize..];
            return ppm(
                v.width,
                v.height,
                &pixels[..(v.width * v.height) as usize],
                &palette,
            );
        }
        let start = (((self.crtc[0x0c] as u32) << 8) | self.crtc[0x0d] as u32) * 4 % 0x10000;
        ppm(
            320,
            200,
            &memory.bytes[0xa0000 + start as usize..][..64000],
            &palette,
        )
    }

    /// Show the frame in the VGA window, at most 70 times a second (`force`: now). Periodic
    /// (poll_host) unless `force`; see frame_done.
    pub fn present(
        &mut self,
        memory: &Memory,
        now: u32,
        force: bool,
        cursor: Option<((i32, i32), super::bios::CursorShape)>,
    ) {
        if self.mode != 0x13 && self.vesa.is_none() {
            return;
        }
        if !force {
            if now.wrapping_sub(self.last_present) < 1000 / 70 {
                return;
            }
            // Frames come as the program finishes them (frame_done): in between, only a palette
            // change (a fade) is shown, at most every 25 ms.
            if self
                .frame_done_at
                .is_some_and(|t| now.wrapping_sub(t) < 250)
                && (!self.palette_dirty || now.wrapping_sub(self.last_present) < 25)
            {
                return;
            }
        }
        let (width, height, base) = match self.vesa {
            Some(v) => {
                let size = v.width * v.height;
                let start = v.start.min(VRAM - size);
                (v.width, v.height, (LFB_BASE + start) as usize)
            }
            None => {
                if self.seq[4] & 8 == 0 && !self.warned_unchained {
                    self.warned_unchained = true;
                    log::warn!(
                        "vga: unchained (mode X) memory is not emulated; frames show chained"
                    );
                }
                // The CRTC start address (pages in chained mode are 4-byte units).
                let start =
                    (((self.crtc[0x0c] as u32) << 8) | self.crtc[0x0d] as u32) * 4 % 0x10000;
                (320, 200, 0xa0000 + start as usize)
            }
        };
        self.last_present = now;
        let mut pixels = &memory.bytes[base..][..(width * height) as usize];
        // The mouse cursor (int 33h), over the frame in mode 13h.
        let with_cursor;
        if let (Some((at, shape)), None) = (cursor, self.vesa) {
            let mut buf = pixels.to_vec();
            draw_cursor(&mut buf, width, height, at, &shape);
            with_cursor = buf;
            pixels = &with_cursor;
        }
        let palette = self.palette();
        self.palette_dirty = false;
        if super::pace::on() {
            // The same frame again (a still screen the program keeps drawing): nothing to show.
            if self.shown == pixels && self.shown_palette == palette {
                super::stats::count(super::stats::Stat::Unchanged);
                return;
            }
            self.shown.clear();
            self.shown.extend_from_slice(pixels);
            self.shown_palette.clear();
            self.shown_palette.extend_from_slice(&palette);
        }
        if let Some((window, surface, _)) = &mut self.window {
            surface.set_indexed(pixels, width, &palette);
            window.render(surface);
        }
        self.frames += 1;
        super::stats::count(super::stats::Stat::Presented);
        dump_frame(self.frames, width, height, pixels, &palette);
    }

    /// The program finished a frame (pace.rs): show it now.
    pub fn frame_done(
        &mut self,
        memory: &Memory,
        now: u32,
        cursor: Option<((i32, i32), super::bios::CursorShape)>,
    ) {
        self.frame_done_at = Some(now);
        self.present(memory, now, true, cursor);
    }
}

/// Draw the mouse cursor over a frame (`width` x `height`, a byte a pixel) with its top-left
/// at `at`, as the mouse driver does in mode 13h: where a screen mask bit is 0 the pixel is
/// ANDed to 0, where a cursor mask bit is 1 it is XORed with 0Fh (white).
pub fn draw_cursor(
    buf: &mut [u8],
    width: u32,
    height: u32,
    at: (i32, i32),
    shape: &super::bios::CursorShape,
) {
    for row in 0..16 {
        for col in 0..16 {
            let (x, y) = (at.0 + col, at.1 + row);
            if !(0..width as i32).contains(&x) || !(0..height as i32).contains(&y) {
                continue;
            }
            let bit = 0x8000u16 >> col;
            let p = &mut buf[(y as u32 * width + x as u32) as usize];
            if shape.screen[row as usize] & bit == 0 {
                *p = 0;
            }
            if shape.cursor[row as usize] & bit != 0 {
                *p ^= 0x0f;
            }
        }
    }
}

/// THESEUS_SHOT_DIR=<dir> (native runs): every THESEUS_SHOT_EVERY-th presented frame (default
/// 70, about a second) to <dir>/frame-NNNNN.ppm.
fn dump_frame(n: u64, width: u32, height: u32, pixels: &[u8], palette: &[u8; 1024]) {
    #[cfg(not(target_family = "wasm"))]
    {
        let Ok(dir) = std::env::var("THESEUS_SHOT_DIR") else {
            return;
        };
        let every = std::env::var("THESEUS_SHOT_EVERY")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(70u64);
        if n % every.max(1) != 0 {
            return;
        }
        let _ = std::fs::write(
            format!("{dir}/frame-{n:05}.ppm"),
            ppm(width, height, pixels, palette),
        );
    }
    #[cfg(target_family = "wasm")]
    let _ = (n, width, height, pixels, palette);
}

fn ppm(width: u32, height: u32, pixels: &[u8], palette: &[u8; 1024]) -> Vec<u8> {
    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    for &p in pixels {
        out.extend_from_slice(&palette[p as usize * 4..][..3]);
    }
    out
}

/// Text the program writes to the console (stdout, int 10h teletype): its log, by line.
static CONSOLE: Mutex<Vec<u8>> = Mutex::new(Vec::new());

pub fn console_write(bytes: &[u8]) {
    let mut buf = CONSOLE.lock().unwrap();
    for &b in bytes {
        match b {
            b'\n' => {
                let line = String::from_utf8_lossy(&buf).trim_end().to_string();
                log::info!("console: {line}");
                buf.clear();
            }
            b'\r' => {}
            b => buf.push(b),
        }
    }
}

/// Unit tests: what the console has been sent since the last call (lines and the unfinished
/// one).
#[cfg(test)]
pub fn take_console() -> Vec<u8> {
    std::mem::take(&mut *CONSOLE.lock().unwrap())
}

pub fn flush_log() {
    let mut buf = CONSOLE.lock().unwrap();
    if !buf.is_empty() {
        log::info!("console: {}", String::from_utf8_lossy(&buf));
        buf.clear();
    }
}
