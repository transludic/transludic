//! Code that a program copies out of its image and runs from the copy.
//!
//! Some programs copy a routine into a buffer and call it there. Galaxy, the audio library of
//! Unreal-engine games, does this with its mixers. Nothing is translated at the buffer's
//! address, so `rep movs` records each copy whose source is the entry of a translated
//! function, and dispatch runs the original in place of the copy.
//!
//! That is only right while the copy is byte-identical to its source: position-independent
//! code with no patched-in constants. The first call into a copy checks this.

use std::sync::Mutex;

use crate::Context;

struct CodeCopy {
    dst: u32,
    len: u32,
    src: u32,
    checked: bool,
}

static COPIES: Mutex<Vec<CodeCopy>> = Mutex::new(Vec::new());

/// Note that `len` bytes at `dst` are a copy of the code at `src`. Replaces any earlier copy
/// the range overlaps.
pub(crate) fn record(dst: u32, len: u32, src: u32) {
    let mut copies = COPIES.lock().unwrap();
    copies.retain(|c| c.dst >= dst.wrapping_add(len) || dst >= c.dst.wrapping_add(c.len));
    copies.push(CodeCopy {
        dst,
        len,
        src,
        checked: false,
    });
}

impl Context {
    /// The translated address standing in for `pc`, when `pc` lies in copied code.
    pub(crate) fn copied_code(&self, pc: u32) -> Option<u32> {
        let mut copies = COPIES.lock().unwrap();
        let c = copies.iter_mut().find(|c| pc.wrapping_sub(c.dst) < c.len)?;
        if !c.checked {
            let (dst, src, len) = (c.dst as usize, c.src as usize, c.len as usize);
            let bytes = &self.memory.bytes;
            if bytes[dst..dst + len] != bytes[src..src + len] {
                panic!(
                    "code copied from {:#x} to {:#x} was modified after the copy; \
                     the translation of the original doesn't match it",
                    c.src, c.dst
                );
            }
            c.checked = true;
        }
        Some(c.src + (pc - c.dst))
    }

    /// `rep movs` copying `len` bytes from `src` to `dst`: record the copy if `src` is the
    /// entry of a translated function.
    #[inline]
    pub(crate) fn note_copy(&self, dst: u32, len: u32, src: u32) {
        let (Some(first), Some(last)) = (self.funcs.first(), self.funcs.last()) else {
            return;
        };
        if src < first.0 || src > last.0 {
            return;
        }
        if self
            .funcs
            .binary_search_by_key(&src, |(addr, _)| *addr)
            .is_ok()
        {
            log::info!("code at {src:#x} copied to {dst:#x} ({len} bytes)");
            record(dst, len, src);
        }
    }
}
