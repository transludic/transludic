//! The VGA: modes 03h (text, shown only as the console log) and 13h (320x200, 256 colors,
//! chained), the DAC, the registers programs poll or set, and presenting frames to the host.

use std::sync::Mutex;

use runtime::Memory;

pub struct Vga {
    pub mode: u8,
    window: Option<(host::Window, host::Surface)>,
    /// The DAC: 6-bit R, G, B.
    dac: [[u8; 3]; 256],
    /// Port 0x3c8/0x3c7 index and the component (0-2) the next 0x3c9 access is.
    write_index: (u8, u8),
    read_index: (u8, u8),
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
            window: None,
            dac,
            write_index: (0, 0),
            read_index: (0, 0),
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
            palette_dirty: true,
            warned_unchained: false,
        }
    }

    pub fn set_mode(&mut self, mode: u8, clear: bool, memory: &mut Memory) {
        self.mode = mode;
        match mode {
            0x13 => {
                self.seq[4] = 0x0e; // chain 4
                self.seq[2] = 0x0f;
                if clear {
                    memory.bytes[0xa0000..0xb0000].fill(0);
                }
                if self.window.is_none() {
                    let mut window = host::host().create_window("Duke Nukem 3D", 640, 400);
                    let surface = window.create_surface(320, 200);
                    self.window = Some((window, surface));
                }
            }
            0x03 => {}
            m => super::todo_once(format!("video mode {m:02x}h")),
        }
        self.palette_dirty = true;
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
            0x3c7 => self.read_index = (v, 0),
            0x3c8 => self.write_index = (v, 0),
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
            0x3c7 => 0, // DAC state: in write mode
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

    /// Show the frame in the VGA window, at most `fps` times a second (`force`: now).
    pub fn present(&mut self, memory: &Memory, now: u32, force: bool) {
        if self.mode != 0x13 {
            return;
        }
        if !force && now.wrapping_sub(self.last_present) < 1000 / 70 {
            return;
        }
        if self.seq[4] & 8 == 0 && !self.warned_unchained {
            self.warned_unchained = true;
            log::warn!("vga: unchained (mode X) memory is not emulated; frames show chained");
        }
        self.last_present = now;
        // The CRTC start address (pages in chained mode are 4-byte units).
        let start = (((self.crtc[0x0c] as u32) << 8) | self.crtc[0x0d] as u32) * 4 % 0x10000;
        let base = 0xa0000 + start as usize;
        let pixels = &memory.bytes[base..base + 64000];
        let palette = self.palette();
        self.palette_dirty = false;
        if let Some((window, surface)) = &mut self.window {
            surface.set_indexed(pixels, 320, &palette);
            window.render(surface);
        }
        self.frames += 1;
        dump_frame(self.frames, pixels, &palette);
    }
}

/// THESEUS_SHOT_DIR=<dir> (native runs): every THESEUS_SHOT_EVERY-th presented frame (default
/// 70, about a second) to <dir>/frame-NNNNN.ppm.
fn dump_frame(n: u64, pixels: &[u8], palette: &[u8; 1024]) {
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
        let mut out = b"P6\n320 200\n255\n".to_vec();
        for &p in pixels {
            out.extend_from_slice(&palette[p as usize * 4..][..3]);
        }
        let _ = std::fs::write(format!("{dir}/frame-{n:05}.ppm"), out);
    }
    #[cfg(target_family = "wasm")]
    let _ = (n, pixels, palette);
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

pub fn flush_log() {
    let mut buf = CONSOLE.lock().unwrap();
    if !buf.is_empty() {
        log::info!("console: {}", String::from_utf8_lossy(&buf));
        buf.clear();
    }
}
