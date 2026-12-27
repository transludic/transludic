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
    /// The window's size in pixels (the surface's at its scale): the native window's.
    pub window_size: (u32, u32),
    /// The surface's size in pixels: the frame the web page shows (it maps a touch to the
    /// frame's pixels, screen.ts frameBox), which host::Message::MouseTo's position is in.
    pub frame_size: (u32, u32),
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
    /// The attribute controller's registers (10h mode control, 13h horizontal pel panning...).
    pub attr: [u8; 0x15],
    /// The frame composed from the planes in planar (mode X) memory (present, ppm).
    planar_frame: Vec<u8>,
    planar_planes: Vec<u8>,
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
    /// The host didn't take the last frame (the web page was busy: Surface::post_indexed): the
    /// next periodic present shows the frame, whatever frame_done's gate says.
    owed: bool,
    /// The frame refused (pixels, palette, width), as it was then: the owed present sends this
    /// copy, not video memory, which a program drawing straight into A000h (no page flip) has
    /// half redrawn by then (a torn frame).
    owed_frame: (Vec<u8>, Vec<u8>, u32),
    /// A frame is on the surface and not on the display yet: when it was taken (host time, ms).
    to_show: Option<u32>,
    /// Finished frames are taken only; pace.rs shows them (`show`) at the frame's wait.
    show_later: bool,
    warned_unchained: bool,
}

/// A taken frame not shown within this (ms: a refresh and a little) is shown at the next poll.
const SHOW_BY_MS: u32 = 20;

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
            window_size: (640, 400),
            frame_size: (320, 200),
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
            attr: [0; 0x15],
            planar_frame: Vec::new(),
            planar_planes: Vec::new(),
            last_present: 0,
            frames: 0,
            frame_done_at: None,
            shown: Vec::new(),
            shown_palette: Vec::new(),
            palette_dirty: true,
            owed: false,
            owed_frame: (Vec::new(), Vec::new(), 0),
            to_show: None,
            show_later: false,
            warned_unchained: false,
        }
    }

    /// The window and a surface of `width` x `height` pixels, shown at `scale`.
    fn ensure_window(&mut self, width: u32, height: u32, scale: u32) {
        self.window_size = (width.saturating_mul(scale), height.saturating_mul(scale));
        self.frame_size = (width, height);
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
                // Chain 4 again: the planes (if mode X had them on) back into plain memory.
                if let Some(window) = memory.bytes.get_mut(0xa0000..0xb0000) {
                    runtime::vga_planar::set_active(false, window);
                }
                self.seq[4] = 0x0e; // chain 4
                self.seq[2] = 0x0f;
                runtime::vga_planar::set_seq(2, 0x0f);
                // Mode 13h's CRTC as the BIOS programs it (IBM VGA Technical Reference, BIOS
                // mode 13h parameter table): 40 characters (320 pixels), 400 scan lines shown
                // as 200 rows (maximum scan line 1), offset 28h, doubleword addressing.
                self.crtc[0x01] = 0x4f;
                self.crtc[0x07] = 0x1f;
                self.crtc[0x09] = 0x41;
                self.crtc[0x12] = 0x8f;
                self.crtc[0x13] = 0x28;
                self.crtc[0x14] = 0x40;
                self.crtc[0x17] = 0xa3;
                self.crtc[0x18] = 0xff;
                self.attr[0x10] = 0x41;
                self.attr[0x13] = 0;
                self.crtc[0x0c] = 0;
                self.crtc[0x0d] = 0;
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

    /// Sequencer data (3C5h) at the current index. Memory Mode (04h) bit 3 is Chain 4: clearing
    /// it in a 256-colour mode turns planar (mode X) memory on, when the program's build has the
    /// runtime's vga_planar feature (vga_planar.rs); setting it turns it off again.
    pub fn seq_out(&mut self, v: u8, memory: &mut Memory) {
        let Some(i) = vga_reg("sequencer", self.seq_index, SEQ_REGS) else {
            return;
        };
        if let Some(r) = self.seq.get_mut(i) {
            *r = v;
        }
        if !runtime::vga_planar::HOOKED {
            return;
        }
        runtime::vga_planar::set_seq(i as u8, v);
        if i == 4 && self.mode == 0x13 && self.vesa.is_none() {
            if v & 4 == 0 {
                // Odd/even host addressing (text modes' plane pairs) isn't modelled.
                super::todo_once(
                    "vga: odd/even host addressing (sequencer 04h bit 2 clear) with planar memory"
                        .into(),
                );
            }
            if let Some(window) = memory.bytes.get_mut(0xa0000..0xb0000) {
                runtime::vga_planar::set_active(v & 8 == 0, window);
            }
        }
    }

    /// Sequencer data read (3C5h) at the current index.
    pub fn seq_in(&self) -> u8 {
        vga_reg("sequencer", self.seq_index, SEQ_REGS)
            .and_then(|i| self.seq.get(i).copied())
            .unwrap_or(0xff)
    }

    /// Graphics controller data read (3CFh) at the current index.
    pub fn gc_in(&self) -> u8 {
        vga_reg("graphics controller", self.gc_index, GC_REGS)
            .and_then(|i| self.gc.get(i).copied())
            .unwrap_or(0xff)
    }

    /// CRT controller data read (3D5h) at the current index.
    pub fn crtc_in(&self) -> u8 {
        vga_reg("CRT controller", self.crtc_index, CRTC_REGS)
            .and_then(|i| self.crtc.get(i).copied())
            .unwrap_or(0xff)
    }

    /// Graphics controller data (3CFh) at the current index.
    pub fn gc_out(&mut self, v: u8) {
        let Some(i) = vga_reg("graphics controller", self.gc_index, GC_REGS) else {
            return;
        };
        if let Some(r) = self.gc.get_mut(i) {
            *r = v;
        }
        if runtime::vga_planar::HOOKED {
            runtime::vga_planar::set_gc(i as u8, v);
            // Miscellaneous (06h) bits 2-3: the window. Planar memory is modelled at A0000h-AFFFFh
            // only (memory map 01b, as mode 13h and mode X set it).
            if i == 6 && (v >> 2) & 3 != 1 && runtime::vga_planar::active() {
                super::todo_once(format!(
                    "vga: graphics controller memory map {}b with planar memory (only A0000h 64 KB is modelled)",
                    (v >> 2) & 3
                ));
            }
        }
    }

    /// CRT controller data (3D5h) at the current index. In planar memory the program flips pages
    /// and scrolls by the start address (0Ch/0Dh), not by copying a frame in: the low byte, which
    /// it writes last, finishes a frame (pace.rs, as a copy into A0000h does in chained mode).
    pub fn crtc_out(&mut self, v: u8) {
        let Some(i) = vga_reg("CRT controller", self.crtc_index, CRTC_REGS) else {
            return;
        };
        if let Some(r) = self.crtc.get_mut(i) {
            *r = v;
        }
        if i == 0x0d && runtime::vga_planar::active() {
            runtime::dos::note_frame();
        }
    }

    /// Attribute controller data (the 3C0h write after the index).
    pub fn attr_out(&mut self, v: u8) {
        if let Some(r) = self.attr.get_mut((self.attr_index & 0x1f) as usize) {
            *r = v;
        }
    }

    /// 3C1h: the attribute controller register at the current index.
    pub fn attr_in(&self) -> u8 {
        self.attr
            .get((self.attr_index & 0x1f) as usize)
            .copied()
            .unwrap_or(0)
    }

    /// The frame planar memory shows, composed into `planar_frame`: (width, height). From the
    /// CRT controller as the IBM VGA Technical Reference describes its registers: Horizontal
    /// Display End (01h) characters of 4 pixels in 256-colour mode, Vertical Display End (12h,
    /// overflow 07h bits 1 and 6) scan lines, Maximum Scan Line (09h bits 0-4, bit 7 double
    /// scan) scan lines a row, Offset (13h) times 2 address units a row, Start Address (0Ch/0Dh),
    /// Line Compare (18h, 07h bit 4, 09h bit 6: the scan line after which the address restarts
    /// at 0), byte/word/doubleword addressing (17h bit 6, 14h bit 6), and the attribute
    /// controller's Horizontal Pel Panning (13h; in 256-colour mode in steps of 2 = 1 pixel),
    /// which Mode Control (10h) bit 5 resets below the line compare.
    // provenance: clean IBM VGA Technical Reference (CRT Controller and Attribute Controller registers)
    pub fn compose_planar(&mut self) -> (u32, u32) {
        let c = |i: usize| self.crtc.get(i).copied().unwrap_or(0) as u32;
        let width = (c(0x01).saturating_add(1).saturating_mul(4)).clamp(8, 1024);
        let lines = c(0x12) | ((c(0x07) & 2) << 7) | ((c(0x07) & 0x40) << 3);
        let lines = lines.saturating_add(1);
        let per_row = (c(0x09) & 0x1f).wrapping_add(1).wrapping_shl(c(0x09) >> 7);
        let height = lines.checked_div(per_row).unwrap_or(lines).clamp(1, 1024);
        let line_compare = c(0x18) | ((c(0x07) & 0x10) << 4) | ((c(0x09) & 0x40) << 3);
        let shift = if c(0x14) & 0x40 != 0 {
            2
        } else if c(0x17) & 0x40 == 0 {
            super::todo_once("vga: word addressing (CRTC 17h bit 6 clear) with planar memory: shown without the address rotation".into());
            1
        } else {
            0
        };
        let stride = c(0x13).wrapping_mul(2);
        let start = (c(0x0c) << 8) | c(0x0d);
        let pan_reg = self.attr.get(0x13).copied().unwrap_or(0) as u32 & 0x0f;
        let pan = if pan_reg < 8 { pan_reg >> 1 } else { 0 };
        let pan_resets = self.attr.get(0x10).copied().unwrap_or(0) & 0x20 != 0;
        runtime::vga_planar::snapshot(&mut self.planar_planes);
        let planes = &self.planar_planes;
        let size = runtime::vga_planar::PLANE_SIZE as u32;
        const PLANE_MASK: u32 = runtime::vga_planar::PLANE_SIZE as u32 - 1;
        self.planar_frame.clear();
        self.planar_frame
            .resize(width.saturating_mul(height) as usize, 0);
        let mut split_row = None;
        for row in 0..height {
            let scan = row.saturating_mul(per_row);
            if split_row.is_none() && scan > line_compare {
                split_row = Some(row);
            }
            let (base, pan) = match split_row {
                Some(r) => (
                    row.wrapping_sub(r).wrapping_mul(stride),
                    if pan_resets { 0 } else { pan },
                ),
                None => (start.wrapping_add(row.wrapping_mul(stride)), pan),
            };
            let out = row.wrapping_mul(width);
            for x in 0..width {
                let px = x.wrapping_add(pan);
                let addr = base.wrapping_add(px >> 2).wrapping_shl(shift) & PLANE_MASK;
                let plane = (px & 3).wrapping_mul(size);
                let v = planes
                    .get(plane.wrapping_add(addr) as usize)
                    .copied()
                    .unwrap_or(0);
                if let Some(o) = self.planar_frame.get_mut(out.wrapping_add(x) as usize) {
                    *o = v;
                }
            }
        }
        (width, height)
    }

    /// The frame compose_planar made last.
    pub fn planar_frame(&self) -> &[u8] {
        &self.planar_frame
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
        if !self.due(now, force) {
            return;
        }
        let planar = self.vesa.is_none() && runtime::vga_planar::active();
        let (width, height, base) = match self.vesa {
            Some(v) => {
                let size = v.width * v.height;
                let start = v.start.min(VRAM - size);
                (v.width, v.height, (LFB_BASE + start) as usize)
            }
            None if planar => {
                let (w, h) = self.compose_planar();
                self.ensure_window(w, h, 2);
                (w, h, 0)
            }
            None => {
                if self.seq[4] & 8 == 0 && !self.warned_unchained {
                    self.warned_unchained = true;
                    log::warn!(
                        "vga: unchained (mode X) memory is not emulated (the program's build lacks the \
                         runtime's vga_planar feature); frames show chained"
                    );
                }
                // The CRTC start address (pages in chained mode are 4-byte units).
                let start =
                    (((self.crtc[0x0c] as u32) << 8) | self.crtc[0x0d] as u32) * 4 % 0x10000;
                (320, 200, 0xa0000 + start as usize)
            }
        };
        self.last_present = now;
        let frame = std::mem::take(&mut self.planar_frame);
        let mut pixels = if planar {
            &frame[..]
        } else {
            &memory.bytes[base..][..(width * height) as usize]
        };
        // The mouse cursor (int 33h), over the frame in mode 13h.
        let with_cursor;
        if let (Some((at, shape)), None) = (cursor, self.vesa) {
            let mut buf = pixels.to_vec();
            draw_cursor(&mut buf, width, height, at, &shape);
            with_cursor = buf;
            pixels = &with_cursor;
        }
        let mut palette = self.palette();
        self.palette_dirty = false;
        // A refused frame, owed: the copy taken then (see owed_frame), if it still fits the
        // window. A finished frame (`force`) replaces it.
        let owed = std::mem::take(&mut self.owed_frame);
        if sends_owed(self.owed, force, &owed, width, pixels.len()) {
            pixels = &owed.0;
            if let Ok(p) = <[u8; 1024]>::try_from(owed.1.as_slice()) {
                palette = p;
            }
        }
        // The same frame again (a still screen the program keeps drawing): nothing to show.
        if super::pace::on() && self.unchanged(pixels, &palette) {
            super::stats::count(super::stats::Stat::Unchanged);
            return;
        }
        if let Some((_, surface, _)) = &mut self.window {
            if !surface.post_indexed(pixels, width, &palette) {
                self.refused(pixels, &palette, width);
                self.planar_frame = frame;
                return;
            }
        }
        self.to_show = Some(now);
        self.owed = false;
        self.frames += 1;
        super::stats::count(super::stats::Stat::Presented);
        dump_frame(self.frames, width, height, pixels, &palette);
        dump_memory(self.frames, &memory.bytes);
        self.planar_frame = frame;
        if !(force && self.show_later) {
            self.show();
        }
    }

    /// Put the frame taken last on the display, if it isn't there yet. Natively this waits for
    /// the display's refresh (a vsync'd present), up to a whole frame's time.
    pub fn show(&mut self) {
        if self.to_show.take().is_none() {
            return;
        }
        if let Some((window, surface, _)) = &mut self.window {
            window.render(surface);
        }
        #[cfg(test)]
        super::idle::display_refresh();
    }

    /// Whether a frame taken more than a refresh ago is still not shown (a program that makes no
    /// call where pace.rs could show it).
    pub fn show_overdue(&self, now: u32) -> bool {
        self.to_show
            .is_some_and(|t| now.wrapping_sub(t) > SHOW_BY_MS)
    }

    /// Whether present shows a frame now: `force` (frame_done) always; else at most 70 times a
    /// second, and while the program finishes frames (frame_done), only a palette change (a fade)
    /// in between, at most every 25 ms, or a frame the host didn't take (owed).
    fn due(&self, now: u32, force: bool) -> bool {
        if force {
            return true;
        }
        if now.wrapping_sub(self.last_present) < PRESENT_MS {
            return false;
        }
        self.owed
            || !self
                .frame_done_at
                .is_some_and(|t| now.wrapping_sub(t) < 250)
            || (self.palette_dirty && now.wrapping_sub(self.last_present) >= 25)
    }

    /// Whether this frame (pixels and palette) is the one shown last; if not, it is now.
    fn unchanged(&mut self, pixels: &[u8], palette: &[u8]) -> bool {
        if self.shown == pixels && self.shown_palette == palette {
            return true;
        }
        self.shown.clear();
        self.shown.extend_from_slice(pixels);
        self.shown_palette.clear();
        self.shown_palette.extend_from_slice(palette);
        false
    }

    /// The host didn't take the frame (post_indexed: the web page is busy, issue 1916): it
    /// isn't shown, so the next periodic present sends it again, even unchanged.
    fn refused(&mut self, pixels: &[u8], palette: &[u8], width: u32) {
        self.shown.clear();
        self.shown_palette.clear();
        self.owed = true;
        let (frame, pal, w) = &mut self.owed_frame;
        frame.clear();
        frame.extend_from_slice(pixels);
        pal.clear();
        pal.extend_from_slice(palette);
        *w = width;
        super::stats::count(super::stats::Stat::Refused);
        log::debug!(
            "vga: frame {} refused by the host (page busy): owed",
            self.frames.wrapping_add(1)
        );
    }

    /// The program finished a frame (pace.rs): take it, and show it now unless `later` (then
    /// pace.rs calls `show`).
    pub fn frame_done(
        &mut self,
        memory: &Memory,
        now: u32,
        cursor: Option<((i32, i32), super::bios::CursorShape)>,
        later: bool,
    ) {
        self.frame_done_at = Some(now);
        self.show_later = later;
        self.present(memory, now, true, cursor);
    }
}

/// Whether a present re-sends the owed copy of a refused frame (`owed`: Vga::owed_frame), not
/// video memory: a periodic present while a frame is owed (a finished frame, `force`, replaces
/// it), when the copy fits the window (`width`, `len` bytes: no mode change since).
fn sends_owed(
    owed: bool,
    force: bool,
    copy: &(Vec<u8>, Vec<u8>, u32),
    width: u32,
    len: usize,
) -> bool {
    owed && !force && copy.2 == width && copy.0.len() == len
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
        let Ok(dir) = envvar::var("THESEUS_SHOT_DIR") else {
            return;
        };
        let every = envvar::var("THESEUS_SHOT_EVERY")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(70u64);
        if n.checked_rem(every.max(1)) != Some(0) {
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

/// THESEUS_MEMDUMP=<dir> (native): guest memory's first 16 MB to <dir>/mem-<frame>.bin every
/// THESEUS_MEMDUMP_EVERY (350) presented frames. A diff of the dumps against the image finds the
/// instructions the program rewrites at run time (deusex-web tools/smcsites.py, which writes
/// tc's --smc-sites-file; issue 1591).
fn dump_memory(n: u64, bytes: &[u8]) {
    #[cfg(not(target_family = "wasm"))]
    {
        let Ok(dir) = envvar::var("THESEUS_MEMDUMP") else {
            return;
        };
        let every = envvar::var("THESEUS_MEMDUMP_EVERY")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(350u64);
        if n.checked_rem(every.max(1)) != Some(0) {
            return;
        }
        // At most THESEUS_MEMDUMP_MAX (40) dumps of up to 16 MB each.
        let max = envvar::var("THESEUS_MEMDUMP_MAX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(40u64);
        if n.checked_div(every.max(1)).is_none_or(|k| k > max) {
            return;
        }
        let len = bytes.len().min(16 << 20);
        let _ = std::fs::write(
            format!("{dir}/mem-{n:05}.bin"),
            bytes.get(..len).unwrap_or(&[]),
        );
    }
    #[cfg(target_family = "wasm")]
    let _ = (n, bytes);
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

/// The least time (ms) between two periodic presents: at most 70 a second.
const PRESENT_MS: u32 = 14; // 1000 / 70

/// The VGA's register counts (IBM VGA Technical Reference: sequencer 00h-04h, graphics
/// controller 00h-08h, CRT controller 00h-18h).
const SEQ_REGS: u8 = 5;
const GC_REGS: u8 = 9;
const CRTC_REGS: u8 = 0x19;

/// The register at `index` if a plain VGA has it. Past the last one (an SVGA chipset's
/// extension registers, which programs probe: Paradise GC 0Fh, S3 CRTC 38h) there is nothing:
/// writes go nowhere, reads give FFh, and neither aliases onto a real register (issue 1732).
fn vga_reg(unit: &str, index: u8, count: u8) -> Option<usize> {
    if index < count {
        Some(index as usize)
    } else {
        super::info_once(format!(
            "vga: {unit} register {index:02x}h: none on a plain VGA (writes ignored, reads FFh)"
        ));
        None
    }
}

#[cfg(test)]
mod present_tests {
    use super::Vga;

    /// A frame the host didn't take (the web page busy with WebGL's setup, issue 1916) is sent
    /// again by the next periodic present: a still screen isn't skipped as unchanged, and the
    /// gate that holds periodic presents back between finished frames lets it through.
    #[test]
    fn refused_frame_is_sent_again() {
        let mut vga = Vga::new();
        let (pixels, palette) = (vec![7u8; 64], vec![1u8; 1024]);
        // A finished frame shown at 1000 (frame_done: forced).
        assert!(vga.due(1000, true));
        vga.last_present = 1000;
        vga.frame_done_at = Some(1000);
        vga.palette_dirty = false;
        assert!(!vga.unchanged(&pixels, &palette));
        // Taken: the periodic presents after it wait for the next finished frame, and the same
        // frame again is unchanged.
        assert!(!vga.due(1020, false));
        assert!(vga.unchanged(&pixels, &palette));
        // Refused: due at the next 70 Hz tick (not before), and not unchanged.
        vga.refused(&pixels, &palette, 8);
        assert!(!vga.due(1010, false));
        assert!(vga.due(1020, false));
        assert!(!vga.unchanged(&pixels, &palette));
    }

    /// Review of 1916: the owed present re-sends the refused frame as it was, not video memory,
    /// which a program drawing straight into A000h has half redrawn by then (a torn frame). A
    /// finished frame, or a mode change (another size), replaces it.
    #[test]
    fn owed_present_sends_the_refused_copy() {
        let mut vga = Vga::new();
        let mut live = vec![7u8; 64];
        let palette = vec![1u8; 1024];
        vga.refused(&live, &palette, 8);
        // The program draws on into video memory.
        live[..32].fill(9);
        let copy = &vga.owed_frame;
        assert_eq!(
            (copy.0.as_slice(), copy.1.as_slice(), copy.2),
            (&[7u8; 64][..], &palette[..], 8)
        );
        assert!(super::sends_owed(vga.owed, false, copy, 8, live.len()));
        assert!(
            !super::sends_owed(vga.owed, true, copy, 8, live.len()),
            "a finished frame"
        );
        assert!(
            !super::sends_owed(vga.owed, false, copy, 16, 256),
            "another mode"
        );
        assert!(
            !super::sends_owed(false, false, copy, 8, live.len()),
            "nothing owed"
        );
    }
}
