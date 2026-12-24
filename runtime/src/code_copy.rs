//! Code that a program copies out of its image and runs from the copy.
//!
//! Some programs copy a routine into a buffer and call it there. Galaxy, the audio library of
//! Unreal-engine games, does this with its mixers. Nothing is translated at the buffer's
//! address. Dispatch of an address with no translation is already the cold path, so that is
//! where the copy is recognized, however it was made (`rep movs`, plain stores, the program's
//! own memcpy): the function table is searched for the one function whose bytes are at the
//! target, the match is recorded, and dispatch runs that function in place of the copy.
//!
//! That is only right while the copy is byte-identical to its original: position-independent
//! code with no patched-in constants. So every dispatch into a recorded copy compares the two
//! again. A copy the program changed (Galaxy's non-MMX mixer gets its tables' addresses written
//! into about 70 places, the first 0x102 bytes in) is run by the interpreter instead: its range
//! becomes interpretable code, and the interpreter decodes the bytes actually there.
//!
//! No copy is noted when it is made, so a copy costs the program nothing here.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use crate::{Context, FuncFn};

/// `len` bytes at `dst` that were found equal to the function at `src`.
struct CodeCopy {
    dst: u32,
    len: u32,
    src: u32,
}

/// How many bytes a changed copy must still share with one function alone to be taken for its
/// copy (more than the longest instruction, 15 bytes), and how many bytes at an address that
/// is like no function say what was there when it was searched (`Copies::missed`).
const PROBE: usize = 16;

struct Copies {
    found: Vec<CodeCopy>,
    /// Addresses searched with no function found to run, and the bytes they began with (as
    /// many as the function they were like, else PROBE): not searched again while those are
    /// there (the search reads the whole function table).
    missed: BTreeMap<u32, Box<[u8]>>,
}

/// `missed` is emptied at this size: only a program that makes code at many addresses gets
/// there, and it then searches again.
const MISSED_MAX: usize = 1 << 14;

static COPIES: Mutex<Copies> = Mutex::new(Copies {
    found: Vec::new(),
    missed: BTreeMap::new(),
});

/// The 4 KiB pages that hold translated code, as a bitmap over the address space (128 KiB):
/// one load answers for an address (the interpreter's rule for where code may be).
struct CodePages {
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
        CodePages { bits }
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

/// The translated functions as address ranges: each run of the table's blocks that belong to one
/// function, from its first block to where the next run starts. The last block's own end isn't
/// known here, so a run with no neighbour ends with the page its last block starts in. A block
/// without an entry (interp.rs `dropped`) names no function: it is part of the run before it,
/// and starts none. A run may so take in another function's block where two functions'
/// blocks meet; never too few bytes, which would take a copy changed behind them for whole.
struct Runs {
    /// The function table the runs describe (a program has one).
    table: usize,
    runs: Box<[(u32, u32)]>,
}

static RUNS: OnceLock<Runs> = OnceLock::new();

fn runs_of(funcs: &[(u32, FuncFn)]) -> Box<[(u32, u32)]> {
    let mut runs = Vec::new();
    let mut i = 0;
    let dropped = |i: usize| crate::interp::is_dropped_row(funcs[i].1);
    while i < funcs.len() {
        if dropped(i) {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < funcs.len() && (std::ptr::fn_addr_eq(funcs[j].1, funcs[i].1) || dropped(j)) {
            j += 1;
        }
        let page_end = (funcs[j - 1].0 | 0xfff).saturating_add(1);
        let end = funcs.get(j).map_or(page_end, |next| next.0.min(page_end));
        runs.push((funcs[i].0, end));
        i = j;
    }
    runs.into()
}

/// The bytes of a function's range that are its code: without the padding after it (int3, nop
/// or zero bytes up to the next function), which a program copying the function leaves behind.
/// (This can drop a last instruction's final bytes, like the 0 that ends `ret 4`: those few
/// are then not compared.)
fn code_of(range: &[u8]) -> &[u8] {
    let pad = |b: &u8| matches!(*b, 0xcc | 0x90 | 0);
    let n = range
        .iter()
        .rposition(|b| !pad(b))
        .map_or(0, |last| last + 1);
    &range[..n]
}

/// What the search makes of the bytes at an address.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Found {
    /// A whole copy of the function at `src` (`len` bytes of code), and of no other.
    Copy {
        src: u32,
        len: u32,
    },
    /// It begins like the function of `len` bytes at `src`, alone or among identical ones, but
    /// isn't known to be its copy: a changed copy, or one of several functions.
    Like {
        src: u32,
        len: u32,
    },
    Nothing,
}

impl Context {
    /// The guest bytes from `addr` on, at most `len`: fewer at the end of the guest's memory
    /// (or of the fold the address is in, with guest-fold).
    fn code_at(&self, addr: u32, len: u32) -> &[u8] {
        let bytes = &*self.memory.bytes;
        let at = crate::fold(addr);
        let room = u64::from(crate::memory::FOLD_MASK - at) + 1;
        let at = at as usize;
        let n = u64::from(len)
            .min(room)
            .min(bytes.len().saturating_sub(at) as u64) as usize;
        bytes.get(at..at + n).unwrap_or(&[])
    }

    /// Whether `addr` is on a page that holds translated code: code there that has no
    /// translation is the image's own (a function tc didn't find), never a copy.
    fn in_translated_page(&self, addr: u32) -> bool {
        let page = addr & !0xfff;
        let i = self.funcs.partition_point(|(a, _)| *a < page);
        self.funcs.get(i).is_some_and(|(a, _)| *a <= page | 0xfff)
    }

    /// The function whose code is at `pc`: every run of the table is compared with the bytes
    /// there. A copy must match a function whole, and no other function may begin with as many
    /// of the bytes at `pc` (a longer function that begins like a shorter one, or two alike).
    fn search(&self, pc: u32) -> Found {
        let cached = RUNS.get_or_init(|| Runs {
            table: self.funcs.as_ptr() as usize,
            runs: runs_of(self.funcs),
        });
        let own;
        let runs = if cached.table == self.funcs.as_ptr() as usize {
            &cached.runs
        } else {
            // (Another table than the program's first: tests.)
            own = runs_of(self.funcs);
            &own
        };
        let Some(&first) = self.code_at(pc, 1).first() else {
            return Found::Nothing;
        };
        // The longest common beginning: its length, the function, whether that is all of the
        // function, and how many functions share it.
        let mut best = (0usize, 0u32, 0u32, false);
        let mut ties = 0;
        for &(start, end) in runs.iter() {
            let range = self.code_at(start, end - start);
            if range.first() != Some(&first) {
                continue;
            }
            let code = code_of(range);
            if code.is_empty() {
                continue;
            }
            let here = self.code_at(pc, code.len() as u32);
            let same = code.iter().zip(here).take_while(|(a, b)| a == b).count();
            if same > best.0 {
                best = (same, start, code.len() as u32, same == code.len());
                ties = 1;
            } else if same == best.0 {
                ties += 1;
                // Of two that match as far, the whole one is named.
                if same == code.len() && !best.3 {
                    best = (same, start, code.len() as u32, true);
                }
            }
        }
        let (same, src, len, whole) = best;
        match (whole, ties) {
            (true, 1) => Found::Copy { src, len },
            (true, _) => Found::Like { src, len },
            (false, 1) if same >= PROBE => Found::Like { src, len },
            _ => Found::Nothing,
        }
    }

    /// The translated address standing in for `pc`, when `pc` lies in a copy of translated code
    /// that still equals its original. Called for addresses that have no translation.
    pub(crate) fn copied_code(&self, pc: u32) -> Option<u32> {
        let mut copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = copies
            .found
            .iter()
            .position(|c| pc.wrapping_sub(c.dst) < c.len)
        {
            let c = &copies.found[i];
            if self.code_at(c.dst, c.len) == self.code_at(c.src, c.len) {
                return Some(c.src.wrapping_add(pc.wrapping_sub(c.dst)));
            }
            // Changed since it was found: the original's translation doesn't match it. Leave
            // it to the interpreter, which runs the bytes at the copy (without the interpreter,
            // dispatch fails on it as unknown code), unless it is another function's copy now.
            log::warn!(
                "the copy at {:#x} of the code at {:#x} ({} bytes) was modified: no longer run \
                 as the original",
                c.dst,
                c.src,
                c.len
            );
            crate::interp::add_code_range(c.dst, c.dst.saturating_add(c.len), false);
            copies.found.swap_remove(i);
        }
        if self.in_translated_page(pc) {
            return None;
        }
        if let Some(seen) = copies.missed.get(&pc) {
            if self.code_at(pc, seen.len() as u32) == &seen[..] {
                return None;
            }
        }
        let found = self.search(pc);
        let seen = match found {
            Found::Copy { src, len } => {
                log::info!("the code at {pc:#x} is a copy of {src:#x} ({len} bytes): run as it");
                copies.missed.remove(&pc);
                copies.found.push(CodeCopy { dst: pc, len, src });
                return Some(src);
            }
            Found::Like { src, len } => {
                log::warn!(
                    "the code at {pc:#x} begins like {src:#x} ({len} bytes) but is not its \
                     copy alone: interpreting it"
                );
                crate::interp::add_code_range(pc, pc.saturating_add(len), false);
                len
            }
            Found::Nothing => PROBE as u32,
        };
        if copies.missed.len() >= MISSED_MAX {
            copies.missed.clear();
        }
        copies.missed.insert(pc, self.code_at(pc, seen).into());
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CPU, Memory};

    fn f(_: &mut Context, pc: u32) -> u32 {
        pc
    }
    fn g(_: &mut Context, pc: u32) -> u32 {
        pc + 1
    }
    fn h(_: &mut Context, pc: u32) -> u32 {
        pc + 2
    }
    fn k(_: &mut Context, pc: u32) -> u32 {
        pc + 3
    }
    fn l(_: &mut Context, pc: u32) -> u32 {
        pc + 4
    }

    /// LONG: 40 bytes in two blocks. SHORT: `mov eax, 7; ret`. TWIN1 and TWIN2: the same 20
    /// bytes. STEM: 8 bytes that LONG also begins with.
    const LONG: u32 = 0x2000;
    const SHORT: u32 = 0x2040;
    const TWIN1: u32 = 0x2060;
    const TWIN2: u32 = 0x2080;
    const STEM: u32 = 0x20c0;
    static FUNCS: &[(u32, FuncFn)] = &[
        (LONG, f),
        (LONG + 0x10, f),
        (SHORT, g),
        (TWIN1, h),
        (TWIN2, k),
        (STEM, l),
    ];

    fn long() -> Vec<u8> {
        // No 0, 0x90 or 0xcc at the end: none of it is padding.
        (0..40).map(|i| 0x40 + i as u8).collect()
    }
    const SHORT_CODE: [u8; 6] = [0xb8, 7, 0, 0, 0, 0xc3];

    fn context() -> Context {
        let mut memory = Memory::leak_new(0x10_0000);
        memory[LONG..][..40].copy_from_slice(&long());
        // int3 padding up to SHORT, then SHORT and nops.
        memory[LONG + 40..][..24].fill(0xcc);
        memory[SHORT..][..6].copy_from_slice(&SHORT_CODE);
        memory[SHORT + 6..][..26].fill(0x90);
        for twin in [TWIN1, TWIN2] {
            for i in 0..20 {
                memory[twin + i] = 0x20 + i as u8;
            }
        }
        memory[STEM..][..8].copy_from_slice(&long()[..8]);
        Context::new(CPU::default(), 0, 0, memory, &[], FUNCS)
    }

    #[test]
    fn runs_and_padding() {
        let runs = runs_of(FUNCS);
        let want = [
            (LONG, SHORT),
            (SHORT, TWIN1),
            (TWIN1, TWIN2),
            (TWIN2, STEM),
            // No neighbour: to the end of its page.
            (STEM, 0x3000),
        ];
        assert_eq!(&runs[..], want);
        // A neighbour past the page of the last block: the page's end.
        let far: &[(u32, FuncFn)] = &[(0x1ff0, f), (0x5000, g), (u32::MAX - 3, h)];
        assert_eq!(
            &runs_of(far)[..],
            [(0x1ff0, 0x2000), (0x5000, 0x6000), (u32::MAX - 3, u32::MAX)]
        );
        assert_eq!(code_of(&[0xb8, 0, 0, 0, 0, 0xc3, 0xcc, 0x90, 0]).len(), 6);
        assert_eq!(code_of(&[0xc2, 4, 0, 0xcc]), [0xc2, 4]);
        assert!(code_of(&[0, 0x90, 0xcc]).is_empty());
        assert!(code_of(&[]).is_empty());
    }

    /// LONG with its second block dropped (no entry): still one function of 40 bytes, and a
    /// copy changed behind that block is no whole copy (review 2.1).
    #[cfg(feature = "interp")]
    #[test]
    fn a_dropped_block_is_part_of_its_function() {
        static DROPS: &[(u32, FuncFn)] = &[
            (LONG - 0x10, crate::interp::dropped),
            (LONG, f),
            (LONG + 0x10, crate::interp::dropped),
            (SHORT, g),
            (SHORT + 4, crate::interp::dropped),
        ];
        let runs = runs_of(DROPS);
        assert_eq!(&runs[..], [(LONG, SHORT), (SHORT, 0x3000)]);
        let mut ctx = context();
        ctx.funcs = DROPS;
        let at = 0x8_0000u32;
        let mut patched = long();
        patched[0x20] ^= 1;
        ctx.memory[at..][..40].copy_from_slice(&patched);
        assert_eq!(ctx.search(at), Found::Like { src: LONG, len: 40 });
        ctx.memory[at..][..40].copy_from_slice(&long());
        assert_eq!(ctx.search(at), Found::Copy { src: LONG, len: 40 });
    }

    #[test]
    fn search_names_the_one_function() {
        let mut ctx = context();
        let at = 0x8_0000u32;
        let put = |ctx: &mut Context, at: u32, bytes: &[u8]| {
            ctx.memory[at..][..bytes.len()].copy_from_slice(bytes)
        };
        // A whole copy, whatever follows it.
        put(&mut ctx, at, &long());
        put(&mut ctx, at + 40, &[0xee; 8]);
        assert_eq!(ctx.search(at), Found::Copy { src: LONG, len: 40 });
        // The padding after a function is no part of it.
        put(&mut ctx, at + 0x100, &SHORT_CODE);
        put(&mut ctx, at + 0x106, &[0xee; 8]);
        let short = Found::Copy { src: SHORT, len: 6 };
        assert_eq!(ctx.search(at + 0x100), short);
        // One byte short of whole: not a copy; 39 bytes are LONG's alone.
        let mut patched = long();
        patched[39] ^= 1;
        put(&mut ctx, at + 0x200, &patched);
        let like = Found::Like { src: LONG, len: 40 };
        assert_eq!(ctx.search(at + 0x200), like);
        // Changed PROBE bytes in: still taken for LONG's. One byte earlier: for nothing.
        for (i, want) in [(PROBE, like), (PROBE - 1, Found::Nothing)] {
            let mut patched = long();
            patched[i] ^= 1;
            put(&mut ctx, at + 0x300, &patched);
            assert_eq!(ctx.search(at + 0x300), want, "changed at {i}");
        }
        // A changed short function is nothing known.
        put(&mut ctx, at + 0x400, &[0xb8, 8, 0, 0, 0, 0xc3]);
        assert_eq!(ctx.search(at + 0x400), Found::Nothing);
        // Two functions alike: neither is named as the original.
        let twin: Vec<u8> = (0..20).map(|i| 0x20 + i).collect();
        put(&mut ctx, at + 0x500, &twin);
        let found = ctx.search(at + 0x500);
        assert!(matches!(found, Found::Like { len: 20, .. }), "{found:?}");
        // All of STEM, which LONG begins with too: either's, so neither's. A longer beginning
        // of LONG is LONG's.
        put(&mut ctx, at + 0x600, &long()[..8]);
        let found = ctx.search(at + 0x600);
        assert_eq!(found, Found::Like { src: STEM, len: 8 });
        put(&mut ctx, at + 0x700, &long()[..30]);
        assert_eq!(ctx.search(at + 0x700), like);
        // Zeros, and addresses past the guest's memory or at the end of the address space.
        for at in [at + 0x800, 0x10_0000, 0xffff_fff0, u32::MAX] {
            assert_eq!(ctx.search(at), Found::Nothing, "{at:#x}");
        }
        // The last bytes of memory: a copy cut off by its end is none.
        put(&mut ctx, 0x10_0000 - 6, &SHORT_CODE);
        assert_eq!(ctx.search(0x10_0000 - 6), short);
        put(&mut ctx, 0x10_0000 - 5, &SHORT_CODE[..5]);
        assert_eq!(ctx.search(0x10_0000 - 5), Found::Nothing);
    }

    /// Dispatch's view: the original's address while the copy equals it, at each call.
    #[test]
    fn copy_followed_while_it_is_one() {
        let mut ctx = context();
        let at = 0x9_0000u32;
        // Nothing there yet.
        assert_eq!(ctx.copied_code(at), None);
        // (However the bytes get there: no copy is noted when it is made.)
        ctx.memory[at..][..40].copy_from_slice(&long());
        assert_eq!(ctx.copied_code(at), Some(LONG));
        assert_eq!(ctx.copied_code(at + 0x10), Some(LONG + 0x10));
        assert_eq!(ctx.copied_code(at + 40), None, "past the copy");
        // Patched in its last byte, with a plain store: no longer LONG, at any address in it.
        ctx.memory[at + 39] ^= 1;
        assert_eq!(ctx.copied_code(at + 0x10), None);
        assert_eq!(ctx.copied_code(at), None);
        // Restored: found again.
        ctx.memory[at + 39] ^= 1;
        assert_eq!(ctx.copied_code(at), Some(LONG));
        // Another function copied over it.
        ctx.memory[at..][..40].fill(0xee);
        ctx.memory[at..][..6].copy_from_slice(&SHORT_CODE);
        assert_eq!(ctx.copied_code(at), Some(SHORT));
        assert_eq!(ctx.copied_code(at + 0x10), None);
    }

    /// An address searched in vain is searched again only once its first bytes change.
    #[test]
    fn misses_are_remembered_by_their_bytes() {
        let missed = |at: u32| COPIES.lock().unwrap().missed.get(&at).cloned();
        let mut ctx = context();
        let at = 0xa_0000u32;
        ctx.memory[at..][..4].copy_from_slice(&[1, 2, 3, 4]);
        assert_eq!(ctx.copied_code(at), None);
        let mut seen = [0; PROBE];
        seen[..4].copy_from_slice(&[1, 2, 3, 4]);
        assert_eq!(missed(at).as_deref(), Some(&seen[..]));
        // A longer beginning of LONG: remembered as long as LONG, so that completing it later
        // is seen.
        ctx.memory[at..][..30].copy_from_slice(&long()[..30]);
        assert_eq!(ctx.copied_code(at), None);
        assert_eq!(missed(at).map(|seen| seen.len()), Some(40));
        ctx.memory[at..][..40].copy_from_slice(&long());
        assert_eq!(ctx.copied_code(at), Some(LONG));
        assert_eq!(missed(at), None);
        ctx.memory[at..][..6].copy_from_slice(&SHORT_CODE);
        assert_eq!(ctx.copied_code(at), Some(SHORT));
        assert_eq!(missed(at), None);
    }

    /// Code on a page that has translated code is the image's own: never taken for a copy,
    /// even where it equals a function (the same bytes call or jump elsewhere from there).
    #[test]
    fn code_in_the_image_is_no_copy() {
        let mut ctx = context();
        let at = LONG + 0x800;
        ctx.memory[at..][..6].copy_from_slice(&SHORT_CODE);
        assert_eq!(ctx.search(at), Found::Copy { src: SHORT, len: 6 });
        assert_eq!(ctx.copied_code(at), None);
        assert!(ctx.in_translated_page(0x2fff) && ctx.in_translated_page(0x2000));
        assert!(!ctx.in_translated_page(0x1fff) && !ctx.in_translated_page(0x3000));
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
