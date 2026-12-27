//! Hooks for flat 32-bit DOS programs (LE images under an emulated DOS extender, see tc's
//! WindowsModule::flat_dos): translated code calls these for `int`, `in`, `out` and segment
//! registers, and the platform layer (the dos crate) installs what they do. Translated modules
//! depend only on runtime, so the hooks are function pointers set at startup.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::Context;

pub struct Hooks {
    /// `int n`; the address of the next instruction is given for diagnostics.
    pub int: fn(&mut Context, u8, u32),
    /// `in` of 8, 16 or 32 bits.
    pub port_in: fn(&mut Context, u16, usize) -> u32,
    /// `out` of 8, 16 or 32 bits.
    pub port_out: fn(&mut Context, u16, usize, u32),
    /// `descriptor` below, for a selector that isn't null.
    pub descriptor: fn(u16) -> Option<Descriptor>,
}

/// What lsl and lar answer for a selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    /// The offset of the segment's last byte.
    pub limit: u32,
    /// The descriptor's second dword, the bits lar loads (00F0FF00h).
    pub rights: u32,
}

static HOOKS: OnceLock<Hooks> = OnceLock::new();

pub fn set_hooks(hooks: Hooks) {
    let _ = HOOKS.set(hooks);
}

/// Whether the hooks are installed (a flat DOS program is running).
pub fn installed() -> bool {
    HOOKS.get().is_some()
}

fn hooks() -> &'static Hooks {
    HOOKS.get().expect("runtime::dos hooks not installed")
}

#[inline(never)]
pub fn int(ctx: &mut Context, n: u8, next_ip: u32) {
    ctx.cpu.fpu.to_plain();
    (hooks().int)(ctx, n, next_ip)
}

#[inline(never)]
pub fn port_in(ctx: &mut Context, port: u16, size: usize) -> u32 {
    (hooks().port_in)(ctx, port, size)
}

#[inline(never)]
pub fn port_out(ctx: &mut Context, port: u16, size: usize, value: u32) {
    (hooks().port_out)(ctx, port, size, value)
}

/// The descriptor of `selector` in the extender's tables; None where there is none, and for the
/// null selectors (0 to 3).
pub fn descriptor(selector: u16) -> Option<Descriptor> {
    if selector & !3 == 0 {
        return None;
    }
    (hooks().descriptor)(selector)
}

/// Whether `selector` with descriptor access byte `access` is visible at CPL 3 (Intel SDM
/// vol. 2A LAR/LSL, vol. 2C VERR/VERW): non-conforming descriptors require CPL (3) <= DPL and
/// RPL <= DPL; conforming code segments (S=1, code, C=1) are visible at any privilege level.
fn visible_at_ring3(selector: u16, access: u8) -> bool {
    if access & 0x1c == 0x1c {
        return true;
    }
    let dpl = (access >> 5) & 3;
    let rpl = (selector & 3) as u8;
    const CPL: u8 = 3;
    CPL <= dpl && rpl <= dpl
}

/// VERR (`write = false`) and VERW (`write = true`) for a flat DOS selector (Intel SDM vol. 2C
/// VERR/VERW): null/missing and system (S = 0) descriptors fail; non-conforming descriptors
/// require CPL (3) <= DPL and RPL <= DPL; data segments are readable and writable iff W is set;
/// code segments are readable iff R is set and never writable.
pub fn verify_selector(selector: u16, write: bool) -> bool {
    let Some(desc) = descriptor(selector) else {
        return false;
    };
    let access = (desc.rights >> 8) as u8;
    if access & 0x10 == 0 || !visible_at_ring3(selector, access) {
        return false;
    }
    let is_code = access & 0x08 != 0;
    if write {
        !is_code && access & 0x02 != 0
    } else {
        !is_code || access & 0x02 != 0
    }
}

/// LAR (`for_lsl = false`) and LSL (`for_lsl = true`) descriptor lookup with Intel SDM vol. 2A
/// Tables 3-54 and 3-56 type and privilege checks: non-conforming descriptors must satisfy
/// CPL (3) <= DPL and RPL <= DPL, and system descriptors (S = 0) must have a type valid for
/// the instruction (TSS/LDT for both; call/task gates for LAR only).
pub fn accessible_descriptor(selector: u16, for_lsl: bool) -> Option<Descriptor> {
    let desc = descriptor(selector)?;
    let access = (desc.rights >> 8) as u8;
    if !visible_at_ring3(selector, access) {
        return None;
    }
    if access & 0x10 == 0 {
        let ty = access & 0x0f;
        let valid = if for_lsl {
            matches!(ty, 1 | 2 | 3 | 9 | 11)
        } else {
            matches!(ty, 1 | 2 | 3 | 4 | 5 | 9 | 11 | 12)
        };
        if !valid {
            return None;
        }
    }
    Some(desc)
}

/// Base addresses of the descriptor table's selectors (index = selector >> 3): the DOS
/// extender's LDT, flat selectors at base 0. IR-compiled code reads the table itself
/// (theseus-jit's Op::SegBase), whatever the features: without `seg-bases` it stays all zero
/// (`set_seg_base`), which is what `seg_base_of` answers then.
#[unsafe(export_name = "tcir_seg_bases")]
pub static SEG_BASES: [AtomicU32; 8192] = [const { AtomicU32::new(0) }; 8192];

/// Give `selector` a base. Nothing without the `seg-bases` feature (the dos crate turns it on):
/// every selector's base is 0 then, for `seg_base_of` and for IR-compiled code alike.
pub fn set_seg_base(selector: u16, base: u32) {
    if cfg!(feature = "seg-bases") {
        SEG_BASES[(selector >> 3) as usize].store(base, Ordering::Relaxed);
    }
}

#[inline(always)]
pub fn seg_base_of(selector: u16) -> u32 {
    if cfg!(feature = "seg-bases") {
        SEG_BASES[(selector >> 3) as usize].load(Ordering::Relaxed)
    } else {
        0
    }
}

impl Context {
    /// Segment register by index (es cs ss ds fs gs).
    pub fn get_sreg(&self, n: u8) -> u16 {
        let r = &self.cpu.regs;
        match n {
            0 => r.es,
            1 => r.cs,
            2 => r.ss,
            3 => r.ds,
            4 => r.fs,
            _ => r.gs,
        }
    }

    pub fn set_sreg(&mut self, n: u8, v: u16) {
        let r = &mut self.cpu.regs;
        match n {
            0 => r.es = v,
            1 => r.cs = v,
            2 => r.ss = v,
            3 => r.ds = v,
            4 => r.fs = v,
            _ => r.gs = v,
        }
    }

    /// The base of the selector in a segment register (flat DOS programs).
    pub fn seg_base(&self, n: u8) -> u32 {
        seg_base_of(self.get_sreg(n))
    }
}

/// The interrupt flag (cli/sti, pushfd/popfd): hardware interrupts are delivered only while
/// it is set.
static IF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[inline]
pub fn set_if(on: bool) {
    IF.store(on, Ordering::Relaxed);
}

/// Where the interrupt flag was last cleared (for diagnosing a program left with interrupts
/// off).
pub static LAST_CLEAR: AtomicU32 = AtomicU32::new(0);

/// set_if from translated code at `ip`.
#[inline]
pub fn set_if_at(on: bool, ip: u32) {
    if !on {
        LAST_CLEAR.store(ip, Ordering::Relaxed);
    }
    set_if(on);
}

#[inline]
pub fn interrupts_enabled() -> bool {
    IF.load(Ordering::Relaxed)
}

/// IF as its eflags bit (0x200), for pushfd.
#[inline]
pub fn if_bit() -> u32 {
    if interrupts_enabled() { 0x200 } else { 0 }
}

/// A flat DOS program's frames: the copy of a whole frame into video memory (e.g. Build's
/// back buffer to 0xa0000) marks one finished. Watched copies start at `dst` and are at least
/// `min_len` bytes (0: none watched); the dos crate sets it for the video mode.
static FRAME_DST: AtomicU32 = AtomicU32::new(0);
static FRAME_MIN: AtomicU32 = AtomicU32::new(u32::MAX);
/// Frames finished since the dos crate last took them (take_frames).
static FRAMES: AtomicU32 = AtomicU32::new(0);

pub fn watch_frame_copies(dst: u32, min_len: u32) {
    FRAME_MIN.store(min_len, Ordering::Relaxed);
    FRAME_DST.store(dst, Ordering::Relaxed);
}

/// A bulk copy of `len` bytes to `dst` (rep movs): if it is a frame's, count it and request an
/// interrupt, so the dos crate sees the frame finished at the program's next call (where the
/// guest's state is all in its Context), not inside the string instruction.
#[inline]
pub fn copied(dst: u32, len: u32) {
    if dst == FRAME_DST.load(Ordering::Relaxed) && len >= FRAME_MIN.load(Ordering::Relaxed) {
        FRAMES.fetch_add(1, Ordering::Relaxed);
        crate::interrupt::request();
    }
}

/// A frame finished another way (a page flip): as `copied` for a watched copy.
pub fn note_frame() {
    FRAMES.fetch_add(1, Ordering::Relaxed);
    crate::interrupt::request();
}

/// Frames finished since the last call.
pub fn take_frames() -> u32 {
    FRAMES.swap(0, Ordering::Relaxed)
}
