//! Code that a program copies out of its image and runs from the copy.
//!
//! Some programs copy a routine into a buffer and call it there. Galaxy, the audio library of
//! Unreal-engine games, does this with its mixers. Nothing is translated at the buffer's
//! address, so `rep movs` records each copy whose source is the entry of a translated
//! function, and dispatch runs the original in place of the copy.
//!
//! That is only right while the copy is byte-identical to its source: position-independent
//! code with no patched-in constants. The first call into a copy checks this. A copy the
//! program patched after copying it (Galaxy's non-MMX mixer gets its tables' addresses written
//! into about 70 places) is run by the interpreter instead: its range becomes interpretable
//! code, and the interpreter decodes the bytes actually there.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::{Context, FuncFn};

struct CodeCopy {
    dst: u32,
    len: u32,
    src: u32,
    checked: bool,
    /// Differs from its source: not run as the source's translation.
    patched: bool,
}

impl CodeCopy {
    /// Whether the copy has a byte in `dst..=last`.
    fn overlaps(&self, dst: u32, last: u32) -> bool {
        self.dst <= last && dst <= last_byte(self.dst, self.len)
    }
}

/// The address of the last of the `len` (not 0) bytes at `dst`: the end is 0 for a range that
/// ends at 4 GiB, so ranges are compared by this (issue 2939). One that runs past 4 GiB is cut
/// off there.
#[inline]
fn last_byte(dst: u32, len: u32) -> u32 {
    dst.saturating_add(len.saturating_sub(1))
}

static COPIES: Mutex<Vec<CodeCopy>> = Mutex::new(Vec::new());

/// The 4 KiB pages that hold translated code, as a bitmap over the address space (128 KiB).
/// Nearly every `rep movs` copies data, and one load turns those away. Before it, a test
/// against the first and last block address let most of them through to a binary search
/// over every translated block, which took about 90% of `rep movs`' samples in Deus Ex.
struct CodePages {
    /// The function table the bitmap describes (a program has one).
    table: usize,
    bits: Box<[u64; PAGE_WORDS]>,
}

const PAGE_WORDS: usize = (1 << 20) / 64;
static CODE_PAGES: OnceLock<CodePages> = OnceLock::new();

impl CodePages {
    fn new(funcs: &[(u32, FuncFn)]) -> Self {
        let mut bits: Box<[u64; PAGE_WORDS]> =
            vec![0; PAGE_WORDS].into_boxed_slice().try_into().unwrap();
        for &(addr, _) in funcs {
            let page = (addr >> 12) as usize;
            bits[page / 64] |= 1 << (page % 64);
        }
        CodePages {
            table: funcs.as_ptr() as usize,
            bits,
        }
    }

    fn has_code(&self, addr: u32) -> bool {
        let page = (addr >> 12) as usize;
        self.bits[page / 64] & (1 << (page % 64)) != 0
    }
}

/// Whether the 4 KiB page holding `addr` has translated code (the interpreter only runs code
/// near translated code).
#[allow(dead_code)]
pub(crate) fn page_has_code(ctx: &Context, addr: u32) -> bool {
    let pages = CODE_PAGES.get_or_init(|| CodePages::new(ctx.funcs));
    pages.has_code(addr)
}

/// Note that `len` bytes at `dst` are a copy of the code at `src`. Replaces any earlier copy
/// the range overlaps.
pub(crate) fn record(dst: u32, len: u32, src: u32) {
    let mut copies = COPIES.lock().unwrap();
    copies.retain(|c| !c.overlaps(dst, last_byte(dst, len)));
    copies.push(CodeCopy {
        dst,
        len,
        src,
        checked: false,
        patched: false,
    });
    drop(copies);
    // Published after the record (Release; recheck's loads Acquire): a thread that sees the
    // span finds the record under the lock.
    SPAN_LO.fetch_min(dst, Ordering::Release);
    SPAN_LAST.fetch_max(last_byte(dst, len), Ordering::Release);
}

#[inline]
fn touches_span(dst: u32, len: u32) -> bool {
    len != 0
        && last_byte(dst, len) >= SPAN_LO.load(Ordering::Acquire)
        && dst <= SPAN_LAST.load(Ordering::Acquire)
}

/// Something other than code was copied over `len` bytes at `dst`: a copy record there may be
/// stale (issue 905). It is kept but compared again at its next dispatch (copied_code), which
/// hands it to the interpreter if its bytes no longer match the original's: a program that
/// patches an address into copied code (rep movsd of a few bytes) keeps running.
#[inline]
fn recheck(dst: u32, len: u32) {
    if touches_span(dst, len) {
        recheck_overlaps(dst, last_byte(dst, len));
    }
}

/// `recheck` after `rep movs` ran element by element and wrote `n` bytes: up from `dst`, or with
/// DF set (`down`) down from the element of `size` bytes at `dst`. Such a copy is never recorded
/// as code: one that smears its source over itself leaves both ranges equal, but neither like the
/// translated original.
pub(crate) fn recheck_loop(dst: u32, n: u64, size: u32, down: bool) {
    let n = u32::try_from(n).unwrap_or(u32::MAX);
    // (Cut off at address 0, this covers bytes past the element: compared once more, no harm.)
    let lo = if down {
        dst.saturating_sub(n.saturating_sub(size))
    } else {
        dst
    };
    recheck(lo, n);
}

#[cold]
fn recheck_overlaps(dst: u32, last: u32) {
    let mut copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
    for c in copies.iter_mut() {
        if c.overlaps(dst, last) {
            c.checked = false;
            c.patched = false;
        }
    }
}

/// The span of every recorded copy (lowest start, highest last byte; empty until one is): what a
/// bulk copy must touch to need recheck's lock, so ordinary memcpys stay lock-free.
static SPAN_LO: AtomicU32 = AtomicU32::new(u32::MAX);
static SPAN_LAST: AtomicU32 = AtomicU32::new(0);

impl Context {
    /// The translated address standing in for `pc`, when `pc` lies in copied code.
    pub(crate) fn copied_code(&self, pc: u32) -> Option<u32> {
        let mut copies = COPIES.lock().unwrap();
        let c = copies.iter_mut().find(|c| pc.wrapping_sub(c.dst) < c.len)?;
        if !c.checked {
            let len = c.len as usize;
            if self.memory[c.dst..][..len] != self.memory[c.src..][..len] {
                // Patched after the copy: the original's translation doesn't match it. Leave it
                // to the interpreter, which runs the bytes at the copy (without the interpreter,
                // dispatch fails on it as unknown code).
                log::warn!(
                    "code copied from {:#x} to {:#x} ({} bytes) was modified after the copy: \
                     interpreting the copy",
                    c.src,
                    c.dst,
                    c.len
                );
                c.patched = true;
                crate::interp::add_code_range(c.dst, c.dst.saturating_add(c.len), false);
            }
            c.checked = true;
        }
        if c.patched {
            return None;
        }
        Some(c.src.wrapping_add(pc.wrapping_sub(c.dst)))
    }

    #[inline]
    fn data_page(&self, src: u32) -> bool {
        CODE_PAGES.get().is_some_and(|pages| {
            pages.table == self.funcs.as_ptr() as usize && !pages.has_code(src)
        })
    }

    /// True only when a completed copy requires no bookkeeping. The
    /// destination span must be read after the bytes have landed.
    #[inline]
    pub(crate) fn untracked_copy(&self, dst: u32, len: u32, src: u32) -> bool {
        self.data_page(src) && !touches_span(dst, len)
    }

    /// `rep movs` copying `len` bytes from `src` to `dst`: record the copy if `src` is the
    /// entry of a translated function.
    #[inline]
    pub(crate) fn note_copy(&self, dst: u32, len: u32, src: u32) {
        if len == 0 {
            return;
        }
        if self.data_page(src) {
            recheck(dst, len);
            return;
        }
        self.note_possible_code(dst, len, src);
    }

    // Keep the lookup, log arguments and copy record out of the common
    // data-copy path. A page containing code can still hold ordinary data.
    #[cold]
    fn note_possible_code(&self, dst: u32, len: u32, src: u32) {
        CODE_PAGES.get_or_init(|| CodePages::new(self.funcs));
        if self
            .funcs
            .binary_search_by_key(&src, |(addr, _)| *addr)
            .is_ok()
        {
            log::info!("code at {src:#x} copied to {dst:#x} ({len} bytes)");
            record(dst, len, src);
        } else {
            recheck(dst, len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(_: &mut Context, pc: u32) -> u32 {
        pc
    }

    /// Issue 905: a rep movs of non-code over a recorded copy has the copy compared again at
    /// its next dispatch (it may now differ from the original); one elsewhere, or of 0 bytes,
    /// leaves it alone.
    #[test]
    fn non_code_copy_over_a_copy_rechecks_it() {
        let checked = |a: u32| {
            COPIES
                .lock()
                .unwrap()
                .iter()
                .find(|c| c.dst == a)
                .map(|c| c.checked)
        };
        record(0x7100_0000, 16, 0x401000);
        record(0x7200_0000, 16, 0x401000);
        for c in COPIES.lock().unwrap().iter_mut() {
            if c.dst == 0x7100_0000 || c.dst == 0x7200_0000 {
                c.checked = true;
            }
        }
        let ctx = crate::test_context();
        ctx.note_copy(0x7100_0004, 4, 0x1234);
        ctx.note_copy(0x7200_0004, 0, 0x1234);
        assert_eq!(
            checked(0x7100_0000),
            Some(false),
            "overwritten: kept, compared again"
        );
        assert_eq!(checked(0x7200_0000), Some(true), "0 bytes: untouched");
        ctx.note_copy(0x7300_0000, 64, 0x1234);
        assert_eq!(checked(0x7200_0000), Some(true), "elsewhere: untouched");

        // A second context copying up to the boundary must leave the cached
        // validation intact. A one-byte overlap invalidates it.
        std::thread::spawn(move || {
            let other = crate::test_context();
            other.note_copy(0x71ff_fffc, 4, 0x2000);
            assert_eq!(checked(0x7200_0000), Some(true));
            other.note_copy(0x71ff_fffd, 4, 0x2000);
        })
        .join()
        .unwrap();
        assert_eq!(checked(0x7200_0000), Some(false));
    }

    /// Issue 2939: ranges that end exactly at 4 GiB, whose end wraps to 0.
    #[test]
    fn copies_ending_at_4_gib() {
        // `checked` of the records at the top of the address space, by address; then all checked.
        let take = || {
            let mut copies = COPIES.lock().unwrap();
            let top = copies.iter_mut().filter(|c| c.dst >= 0xffff_ff00);
            let mut seen: Vec<_> = top
                .map(|c| (c.dst, c.src, std::mem::replace(&mut c.checked, true)))
                .collect();
            seen.sort();
            seen
        };
        const LOW: u32 = 0xffff_ff00;
        const TOP: u32 = 0xffff_fff0;
        let ctx = crate::test_context();
        record(LOW, 16, 0x401000);
        record(TOP, 16, 0x401000);
        take();
        // (the range copied to, whether it touches LOW's 16 bytes, TOP's 16 bytes)
        for (dst, len, low, top) in [
            (TOP, 16, false, true),
            (TOP + 8, 8, false, true),
            (u32::MAX, 1, false, true),
            (TOP - 8, 8, false, false),
            (LOW, 0x100, true, true),
            (LOW + 16, 0xe0, false, false),
        ] {
            ctx.note_copy(dst, len, 0x1234);
            let want = [(LOW, 0x401000, !low), (TOP, 0x401000, !top)];
            assert_eq!(take(), want, "{len} bytes at {dst:#x}");
        }
        // A new record replaces the one it overlaps.
        record(TOP + 8, 8, 0x402000);
        assert_eq!(take(), [(LOW, 0x401000, true), (TOP + 8, 0x402000, false)]);
    }

    /// The bytes an element loop wrote: with DF set, the element at `dst` and those below it.
    #[test]
    fn element_loop_ranges() {
        const AT: u32 = 0x7500_0000;
        record(AT, 16, 0x401000);
        for (dst, n, size, down, touched) in [
            (AT + 16, 4, 4, true, false),
            (AT + 16, 8, 4, true, true),
            (AT - 4, 8, 4, true, false),
            (AT, 1, 1, true, true),
            (AT - 4, 4, 4, false, false),
            (AT - 4, 5, 1, false, true),
            (AT + 4, 0, 4, true, false),
        ] {
            let set = |to| {
                let mut copies = COPIES.lock().unwrap();
                let c = copies.iter_mut().find(|c| c.dst == AT).unwrap();
                std::mem::replace(&mut c.checked, to)
            };
            set(true);
            recheck_loop(dst, n, size, down);
            assert_eq!(!set(true), touched, "{n} bytes at {dst:#x}, down {down}");
        }
    }

    #[test]
    fn code_pages() {
        let funcs: &[(u32, FuncFn)] = &[
            (0x401000, f),
            (0x401ff0, f),
            (0x1062_0dc0, f),
            (u32::MAX, f),
        ];
        let pages = CodePages::new(funcs);
        for a in [0x401000, 0x401fff, 0x1062_0000, 0x1062_0dc0, 0x1062_0fff] {
            assert!(pages.has_code(a), "{a:#x}");
        }
        assert!(pages.has_code(0xffff_f000));
        for a in [0, 0x400fff, 0x402000, 0x1062_1000, 0xffff_efff] {
            assert!(!pages.has_code(a), "{a:#x}");
        }
    }
}
