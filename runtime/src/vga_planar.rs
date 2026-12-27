//! VGA planar ("unchained", mode X) video memory: four 64 KB bit planes behind the CPU window at
//! A0000h-AFFFFh, written through the sequencer's map mask and the graphics controller's write
//! modes, read through its read map / colour compare, with the four latches loaded on every read
//! (issue 1538: Earthworm Jim and Gabriel Knight draw in mode X).
//!
//! The model is always compiled; guest accesses reach it only with the `vga_planar` feature
//! (memory.rs Memory::read/write, ops/string.rs bulk paths), which a DOS program's own workspace
//! turns on. Without the feature `HOOKED` is false, the dos crate never activates it, and
//! translated code's memory accesses are what they were.
//!
//! The dos crate owns the registers (hw.rs port writes) and mirrors the ones memory accesses
//! depend on here (`set_seq`, `set_gc`); it turns the model on when the sequencer's memory mode
//! clears Chain 4 and reads the planes to show the frame (vga.rs).
//!
//! Register semantics: IBM VGA Technical Reference (Personal System/2 Hardware Interface
//! Technical Reference, "Video Subsystem": Sequencer Map Mask / Memory Mode, Graphics Controller
//! Set/Reset, Enable Set/Reset, Color Compare, Data Rotate, Read Map Select, Graphics Mode, Color
//! Don't Care and Bit Mask registers).
// provenance: clean IBM VGA Technical Reference (PS/2 Hardware Interface Technical Reference, Video Subsystem)

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Whether guest memory accesses reach the planes (the `vga_planar` feature).
pub const HOOKED: bool = cfg!(feature = "vga_planar");

/// The CPU window onto the planes (Graphics Controller Miscellaneous register memory map 01b:
/// A0000h, 64 KB, which mode 13h and mode X use).
pub const WINDOW: u32 = 0xa0000;
pub const PLANE_SIZE: usize = 0x10000;

/// Non-zero while VGA planar mode is active (exported for IR-compiled DOS loads/stores).
#[unsafe(export_name = "tcir_vga_planar_active")]
pub static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Byte reads and writes the planes took since `take_counts` (THESEUS_DOS_STATS: the cost).
static READS: AtomicU64 = AtomicU64::new(0);
static WRITES: AtomicU64 = AtomicU64::new(0);
static STATE: Mutex<Option<Box<Planar>>> = Mutex::new(None);

/// The planes, the latches and the registers that decide what a CPU access does.
pub struct Planar {
    pub planes: [[u8; PLANE_SIZE]; 4],
    pub latch: [u8; 4],
    /// Sequencer index 02h: Map Mask (bits 0-3: planes written).
    pub map_mask: u8,
    /// Graphics Controller 00h: Set/Reset (bits 0-3).
    pub set_reset: u8,
    /// Graphics Controller 01h: Enable Set/Reset (bits 0-3).
    pub enable_set_reset: u8,
    /// Graphics Controller 02h: Color Compare (bits 0-3).
    pub color_compare: u8,
    /// Graphics Controller 03h: Data Rotate (bits 0-2 rotate count, bits 3-4 function select:
    /// 0 unmodified, 1 AND, 2 OR, 3 XOR with the latch).
    pub data_rotate: u8,
    /// Graphics Controller 04h: Read Map Select (bits 0-1).
    pub read_map: u8,
    /// Graphics Controller 05h: Graphics Mode (bits 0-1 write mode, bit 3 read mode).
    pub mode: u8,
    /// Graphics Controller 07h: Color Don't Care (bits 0-3).
    pub color_dont_care: u8,
    /// Graphics Controller 08h: Bit Mask.
    pub bit_mask: u8,
}

impl Planar {
    pub const fn new() -> Self {
        Planar {
            planes: [[0; PLANE_SIZE]; 4],
            latch: [0; 4],
            map_mask: 0x0f,
            set_reset: 0,
            enable_set_reset: 0,
            color_compare: 0,
            data_rotate: 0,
            read_map: 0,
            mode: 0,
            color_dont_care: 0x0f,
            bit_mask: 0xff,
        }
    }

    /// Allocate a default `Planar` directly on the heap without placing the 256 KiB plane
    /// array on the stack or in the binary's initialized `.data` segment.
    pub fn new_boxed() -> Box<Self> {
        let boxed = Box::<Self>::new_zeroed();
        // Safety: every field of `Planar` is a `u8` or array of `u8`, so all-zero bytes are
        // a valid representation; the three non-zero VGA register defaults are set below.
        let mut st = unsafe { boxed.assume_init() };
        st.map_mask = 0x0f;
        st.color_dont_care = 0x0f;
        st.bit_mask = 0xff;
        st
    }

    /// A CPU read of plane offset `off`: all four latches load, then read mode 0 returns the
    /// read map's byte, read mode 1 the colour compare result (a 1 where the pixel's planes,
    /// those Color Don't Care selects, equal Color Compare).
    pub fn read(&mut self, off: usize) -> u8 {
        let off = off & (PLANE_SIZE - 1);
        for p in 0..4 {
            self.latch[p] = self.planes[p].get(off).copied().unwrap_or(0);
        }
        if self.mode & 8 == 0 {
            return self.latch[(self.read_map & 3) as usize];
        }
        let mut diff = 0u8;
        for p in 0..4 {
            if self.color_dont_care & (1 << p) != 0 {
                let want = if self.color_compare & (1 << p) != 0 {
                    0xff
                } else {
                    0
                };
                diff |= self.latch[p] ^ want;
            }
        }
        !diff
    }

    /// A CPU write of `v` at plane offset `off` in the current write mode.
    pub fn write(&mut self, off: usize, v: u8) {
        let off = off & (PLANE_SIZE - 1);
        let rotated = v.rotate_right((self.data_rotate & 7) as u32);
        let write_mode = self.mode & 3;
        for p in 0..4usize {
            if self.map_mask & (1 << p) == 0 {
                continue;
            }
            let latch = self.latch[p];
            let out = match write_mode {
                // Write mode 1: the latches, as loaded by the last read (latch copies).
                1 => latch,
                _ => {
                    let set = |on: bool| if on { 0xffu8 } else { 0 };
                    let (data, mask) = match write_mode {
                        // Write mode 0: the rotated byte, or Set/Reset where enabled.
                        0 => (
                            if self.enable_set_reset & (1 << p) != 0 {
                                set(self.set_reset & (1 << p) != 0)
                            } else {
                                rotated
                            },
                            self.bit_mask,
                        ),
                        // Write mode 2: bit p of the CPU byte, spread over the 8 pixels.
                        2 => (set(v & (1 << p) != 0), self.bit_mask),
                        // Write mode 3: Set/Reset, under the rotated byte ANDed with Bit Mask.
                        _ => (set(self.set_reset & (1 << p) != 0), rotated & self.bit_mask),
                    };
                    let alu = match (self.data_rotate >> 3) & 3 {
                        0 => data,
                        1 => data & latch,
                        2 => data | latch,
                        _ => data ^ latch,
                    };
                    (alu & mask) | (latch & !mask)
                }
            };
            if let Some(b) = self.planes[p].get_mut(off) {
                *b = out;
            }
        }
    }
}

impl Default for Planar {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether CPU accesses to the window go to the planes now.
#[inline(always)]
pub fn active() -> bool {
    HOOKED && ACTIVE.load(Ordering::Relaxed)
}

/// Whether `addr` is in the window while the planes are on.
#[inline(always)]
pub fn hit(addr: u32) -> bool {
    addr.wrapping_sub(WINDOW) < PLANE_SIZE as u32 && active()
}

/// Whether a `size`-byte access at `addr` overlaps the window while the planes are on
/// (including accesses straddling `0x9FFFF`/`0xA0000` or `0xAFFFF`/`0xB0000`).
#[inline(always)]
pub fn hit_range(addr: u32, size: u32) -> bool {
    let extra = size.saturating_sub(1);
    addr.wrapping_sub(WINDOW - extra) < PLANE_SIZE as u32 + extra && active()
}

/// Whether [addr, addr + len) touches the window while the planes are on (bulk copies take the
/// element path then).
#[inline(always)]
pub fn overlaps(addr: u32, len: u64) -> bool {
    active()
        && (addr as u64) < WINDOW as u64 + PLANE_SIZE as u64
        && addr as u64 + len > WINDOW as u64
}

/// Run `f` on the planar state.
pub fn with<R>(f: impl FnOnce(&mut Planar) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = guard.get_or_insert_with(Planar::new_boxed);
    f(st)
}

/// A CPU read of `len` (at most `N`) bytes at `addr` (in the window): byte by byte, as the VGA's 8-bit
/// accesses do (a word or dword read leaves the latches of its last byte).
#[cold]
#[inline(never)]
pub fn read_bytes<const N: usize>(addr: u32, len: usize, memory: &[u8]) -> [u8; N] {
    let mut out = [0u8; N];
    READS.fetch_add(len.min(N) as u64, Ordering::Relaxed);
    with(|st| {
        for (i, b) in out.iter_mut().enumerate().take(len) {
            let a = addr.wrapping_add(i as u32);
            *b = match a.checked_sub(WINDOW) {
                Some(off) if off < PLANE_SIZE as u32 => st.read(off as usize),
                _ => memory.get(a as usize).copied().unwrap_or(0),
            };
        }
    });
    out
}

/// A CPU write of `bytes` at `addr` (in the window), byte by byte. Bytes past the window's end
/// (an access straddling AFFFFh) go to plain memory.
#[cold]
#[inline(never)]
pub fn write_bytes(addr: u32, bytes: &[u8], memory: &mut [u8]) {
    WRITES.fetch_add(bytes.len() as u64, Ordering::Relaxed);
    with(|st| {
        for (i, &v) in bytes.iter().enumerate() {
            let a = addr.wrapping_add(i as u32);
            match a.checked_sub(WINDOW) {
                Some(off) if off < PLANE_SIZE as u32 => st.write(off as usize, v),
                _ => {
                    if let Some(m) = memory.get_mut(a as usize) {
                        *m = v;
                    }
                }
            }
        }
    });
}

/// The planes' byte reads and writes since the last call.
pub fn take_counts() -> (u64, u64) {
    (
        READS.swap(0, Ordering::Relaxed),
        WRITES.swap(0, Ordering::Relaxed),
    )
}

/// Sequencer register `index` written with `v` (the dos crate's port 3C5h).
pub fn set_seq(index: u8, v: u8) {
    if index == 2 {
        with(|st| st.map_mask = v & 0x0f);
    }
}

/// Graphics Controller register `index` written with `v` (port 3CFh).
pub fn set_gc(index: u8, v: u8) {
    with(|st| match index {
        0 => st.set_reset = v & 0x0f,
        1 => st.enable_set_reset = v & 0x0f,
        2 => st.color_compare = v & 0x0f,
        3 => st.data_rotate = v & 0x1f,
        4 => st.read_map = v & 3,
        5 => st.mode = v,
        7 => st.color_dont_care = v & 0x0f,
        8 => st.bit_mask = v,
        _ => {}
    });
}

/// Turn the planes on or off (Chain 4 cleared or set). The window's bytes move between plain
/// memory and the planes as Chain 4 addresses them: CPU address A is plane A & 3 at offset
/// A & !3, so a chained picture survives the switch both ways. `window` is the 64 KB of plain
/// memory at A0000h.
pub fn set_active(on: bool, window: &mut [u8]) {
    if !HOOKED || on == ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    with(|st| {
        for (a, b) in window.iter_mut().enumerate().take(PLANE_SIZE) {
            let (p, off) = (a & 3, a & !3);
            if let Some(x) = st.planes[p].get_mut(off) {
                if on {
                    *x = *b;
                } else {
                    *b = *x;
                }
            }
        }
    });
    ACTIVE.store(on, Ordering::Relaxed);
}

/// A copy of the four planes (to compose the frame shown).
pub fn snapshot(out: &mut Vec<u8>) {
    with(|st| {
        out.clear();
        for p in &st.planes {
            out.extend_from_slice(p);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxed_matches_const_defaults() {
        let a = Planar::new_boxed();
        assert_eq!(a.map_mask, 0x0f);
        assert_eq!(a.set_reset, 0);
        assert_eq!(a.enable_set_reset, 0);
        assert_eq!(a.color_compare, 0);
        assert_eq!(a.data_rotate, 0);
        assert_eq!(a.read_map, 0);
        assert_eq!(a.mode, 0);
        assert_eq!(a.color_dont_care, 0x0f);
        assert_eq!(a.bit_mask, 0xff);
        assert_eq!(a.latch, [0; 4]);
        assert!(a.planes.iter().all(|p| p.iter().all(|&b| b == 0)));
    }
}
