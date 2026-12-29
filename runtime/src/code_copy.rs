//! Code that a program copies out of its image and runs from the copy.
//!
//! Some programs copy a routine into a buffer and call it there. Galaxy, the audio library of
//! Unreal-engine games, does this with its mixers. Nothing is translated at the buffer's
//! address. Dispatch of an address with no translation is already the cold path, so that is
//! where the copy is recognized, however it was made (`rep movs`, plain stores, the program's
//! own memcpy): the function table is searched for the one function whose bytes are at the
//! target, the match is recorded, and dispatch runs that function in place of the copy.
//!
//! That is only right for position-independent code: a function that jumps or calls out of itself
//! by a relative address goes elsewhere from the copy than the original does (a jump thunk, or a
//! function copied together with one it calls, which the program then patches). Such a function is
//! no copy's original (`Context::own_len`), and the interpreter runs the bytes at the copy.
//!
//! It is also only right while the copy is byte-identical to its original, with no patched-in
//! constants. So every dispatch into a recorded copy compares the two
//! again. A copy the program changed (Galaxy's non-MMX mixer gets its tables' addresses written
//! into about 70 places, the first 0x102 bytes in) is run by the interpreter instead: its range
//! becomes interpretable code, and the interpreter decodes the bytes actually there.
//!
//! No copy is noted when it is made, so a copy costs the program nothing here.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use crate::{CodeMap, Context, FuncFn};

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

/// One run of consecutive blocks belonging to the same code-map function (plus any `dropped`
/// non-entry rows immediately following it).
struct Run {
    start: u32,
    last: u32,
    upper: u32,
    keep: bool,
    blocks_start: u32,
    blocks_end: u32,
}

/// The translated functions as address ranges: each run of the table's blocks that belong to one
/// function, from its first block to where the next run starts (clamped at search time to the
/// last block's own end). A block without an entry (interp.rs `dropped`) names no function: it is
/// part of the run before it, and starts none. `IR_FLAGS_KEEP` rows (middle entries, split chunks)
/// start their own runs unless they share a function id with the run before them, and are joined
/// onto the preceding run at search time only when that run's code actually reaches them.
struct Runs {
    /// The function table the runs describe (a program has one).
    table: usize,
    runs: Box<[Run]>,
    /// Every block row in the table: `(addr, is_dropped)`, grouped by run.
    blocks: Box<[(u32, bool)]>,
}

static RUNS: OnceLock<Runs> = OnceLock::new();

fn build_runs(funcs: CodeMap<FuncFn>) -> Runs {
    // (first block, last block, function id, keep, blocks_start, blocks_end)
    let mut raw: Vec<(u32, u32, usize, bool, u32, u32)> = Vec::new();
    let mut blocks: Vec<(u32, bool)> = Vec::new();
    for (addr, f) in funcs.iter_entries() {
        let dropped = crate::interp::is_only_dropped_row(f);
        let keep = matches!(
            f,
            crate::codemap::FuncEntry::Ir {
                flags: crate::codemap::IR_FLAGS_KEEP,
                ..
            }
        );
        match raw.last_mut() {
            Some((_, last, g, _, _, blocks_end)) if dropped || *g == f.id() => {
                blocks.push((addr, dropped));
                *last = addr;
                *blocks_end = blocks.len() as u32;
            }
            _ if dropped => {}
            _ => {
                let blocks_start = blocks.len() as u32;
                blocks.push((addr, dropped));
                raw.push((addr, addr, f.id(), keep, blocks_start, blocks.len() as u32));
            }
        }
    }
    let runs = (0..raw.len())
        .map(|i| {
            let (start, last, _, keep, blocks_start, blocks_end) = raw[i];
            let page_end = (last | 0xfff).saturating_add(1);
            let upper = raw.get(i + 1).map_or(page_end, |next| next.0.min(page_end));
            Run {
                start,
                last,
                upper,
                keep,
                blocks_start,
                blocks_end,
            }
        })
        .collect();
    Runs {
        table: funcs.id(),
        runs,
        blocks: blocks.into_boxed_slice(),
    }
}

#[cfg(test)]
fn runs_of(funcs: CodeMap<FuncFn>) -> Box<[(u32, u32)]> {
    let table = build_runs(funcs);
    table.runs.iter().map(|r| (r.start, r.upper)).collect()
}

/// The bytes of a function's range that are its code: without the padding after it (int3, nop
/// or zero bytes up to the next function), which a program copying the function leaves behind.
/// Up to four zero bytes stay: they can be the last instruction's (`ret 4`, or a jump of less
/// than 64 KiB).
fn code_of(range: &[u8]) -> &[u8] {
    let pad = |b: &u8| matches!(*b, 0xcc | 0x90 | 0);
    let Some(last) = range.iter().rposition(|b| !pad(b)) else {
        return &[];
    };
    let zeros = range[last + 1..].iter().take(4).take_while(|b| **b == 0);
    &range[..last + 1 + zeros.count()]
}

/// How many bytes the function in `range` runs, if it does the same wherever they are: no
/// relative jump or call leaves them, control doesn't run past their end, and nothing reads the
/// address it runs at (a call of the next instruction, an operand relative to rip). `blocks`: the
/// offsets its translated blocks start at, in order. The code is decoded from those, so that a
/// jump table between them isn't taken for code. `bits`: the code's bitness.
fn own_code(range: &[u8], blocks: &[u32], bits: u32) -> Option<u32> {
    use iced_x86::{Decoder, DecoderOptions, FlowControl};
    let (mut end, mut far) = (0, 0);
    for (k, &block) in blocks.iter().enumerate() {
        let stop = blocks.get(k + 1).map_or(u64::MAX, |b| u64::from(*b));
        let mut at = u64::from(block);
        while at < stop {
            // (By offset: a jump to before the function wraps, to far past its end.)
            let code = range.get(at as usize..)?;
            let i = Decoder::with_ip(bits, code, at, DecoderOptions::NONE).decode();
            if i.is_invalid() || i.is_ip_rel_memory_operand() {
                return None;
            }
            let next = at + i.len() as u64;
            end = end.max(next);
            let near = i.near_branch_target();
            match i.flow_control() {
                FlowControl::Next | FlowControl::IndirectCall | FlowControl::Exception => {}
                // int3 is the padding after a call that doesn't return.
                FlowControl::Interrupt if i.code() != iced_x86::Code::Int3 => {}
                FlowControl::Interrupt | FlowControl::Return | FlowControl::IndirectBranch => break,
                // A jump to an address with its segment: the same from anywhere.
                FlowControl::UnconditionalBranch if i.is_jmp_far() => break,
                FlowControl::Call if i.is_call_far() => {}
                FlowControl::UnconditionalBranch => {
                    far = far.max(near);
                    break;
                }
                FlowControl::ConditionalBranch => far = far.max(near),
                FlowControl::Call if near != next => far = far.max(near),
                FlowControl::Call | FlowControl::XbeginXabortXend => return None,
            }
            at = next;
        }
    }
    (far < end).then_some(end as u32)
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
    /// can't be run as it: a changed copy, one of several functions, or a copy of one that does
    /// something else where it was copied to (`own_code`).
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
        self.funcs.on_page(addr)
    }

    fn code_bits(&self) -> u32 {
        match (self.cpu.long_mode(), self.cpu.real_mode) {
            (true, _) => 64,
            (_, true) => 16,
            _ => 32,
        }
    }

    /// `own_code` of the function whose range is [start, end). Decoded each time a whole copy is
    /// found: that is rare, and costs little beside the search.
    fn own_len(&self, start: u32, end: u32) -> Option<u32> {
        let rows = self.funcs.iter_entries().map(|(a, _)| a);
        let blocks: Vec<u32> = rows
            .skip_while(|a| *a < start)
            .take_while(|a| *a < end)
            .map(|a| a - start)
            .collect();
        own_code(self.code_at(start, end - start), &blocks, self.code_bits())
    }

    /// Whether the decoded code of `blocks` in `[start, end)` falls through or branches into the
    /// immediately following `[end, next_end)` `IR_FLAGS_KEEP` run (same function's middle entry
    /// or split chunk).
    fn reaches_next(&self, start: u32, blocks: &[(u32, bool)], end: u32, next_end: u32) -> bool {
        use iced_x86::{Decoder, DecoderOptions, FlowControl};
        let bits = self.code_bits();
        let range = self.code_at(start, end.saturating_sub(start));
        let end_off = u64::from(end.saturating_sub(start));
        let next_end_off = u64::from(next_end.saturating_sub(start));
        for (k, &(block, _)) in blocks.iter().enumerate() {
            let mut at = u64::from(block.saturating_sub(start));
            let stop = blocks
                .get(k + 1)
                .map_or(end_off, |&(b, _)| u64::from(b.saturating_sub(start)));
            let mut fell_through = true;
            while at < stop {
                let Some(code) = range.get(at as usize..) else {
                    fell_through = false;
                    break;
                };
                let i = Decoder::with_ip(bits, code, at, DecoderOptions::NONE).decode();
                if i.is_invalid() || i.code() == iced_x86::Code::Int3 {
                    fell_through = false;
                    break;
                }
                let next = at + i.len() as u64;
                let near = i.near_branch_target();
                match i.flow_control() {
                    FlowControl::Next | FlowControl::IndirectCall | FlowControl::Exception => {
                        if i.code() == iced_x86::Code::Ud2 {
                            fell_through = false;
                            break;
                        }
                    }
                    FlowControl::Interrupt => {}
                    FlowControl::Return | FlowControl::IndirectBranch => {
                        fell_through = false;
                        break;
                    }
                    FlowControl::UnconditionalBranch => {
                        if !i.is_jmp_far() && near >= end_off && near < next_end_off {
                            return true;
                        }
                        fell_through = false;
                        break;
                    }
                    FlowControl::ConditionalBranch => {
                        if near >= end_off && near < next_end_off {
                            return true;
                        }
                    }
                    FlowControl::Call => {
                        if !i.is_call_far() && near >= end_off && near < next_end_off {
                            return true;
                        }
                    }
                    FlowControl::XbeginXabortXend => {
                        fell_through = false;
                        break;
                    }
                }
                at = next;
            }
            if fell_through && at >= end_off {
                return true;
            }
        }
        false
    }

    /// The end of the last block starting at `last_block` (at most `upper`): stops at the end of a
    /// non-fallthrough terminator (`ret`, `jmp`, indirect `jmp`, `ud2`) or before `int3` / invalid
    /// bytes, so trailing data or untranslated code before the next run or page end isn't taken as
    /// part of the function.
    fn last_block_end(&self, last_block: u32, upper: u32) -> u32 {
        use iced_x86::{Decoder, DecoderOptions, FlowControl};
        let bits = self.code_bits();
        let code = self.code_at(last_block, upper.saturating_sub(last_block));
        let mut at = 0usize;
        while at < code.len() {
            let i = Decoder::with_ip(bits, &code[at..], at as u64, DecoderOptions::NONE).decode();
            if i.is_invalid() || i.code() == iced_x86::Code::Int3 {
                break;
            }
            at += i.len();
            if matches!(
                i.flow_control(),
                FlowControl::Return
                    | FlowControl::UnconditionalBranch
                    | FlowControl::IndirectBranch
            ) || i.code() == iced_x86::Code::Ud2
            {
                break;
            }
        }
        last_block.saturating_add(at as u32)
    }

    /// The function or inner block whose code is at `pc`: every block start of the table is
    /// compared with the bytes there. A copy must match a function/block whole, and no other may
    /// begin with as many of the bytes at `pc` (a longer function that begins like a shorter one,
    /// or two alike). And it must do the same at `pc` as where it is (`own_code`). Any match of
    /// `PROBE` or more bytes (even on a tie) is `Found::Like`, so copied code runs in the
    /// interpreter instead of failing as unknown.
    fn search(&self, pc: u32) -> Found {
        let cached = RUNS.get_or_init(|| build_runs(self.funcs));
        let own;
        let table = if cached.table == self.funcs.id() {
            cached
        } else {
            // (Another table than the program's first: tests.)
            own = build_runs(self.funcs);
            &own
        };
        let Some(&first) = self.code_at(pc, 1).first() else {
            return Found::Nothing;
        };
        // The longest common beginning: its length, the block and end of its range, code length,
        // whether that is all of the block/function, whether the block is dropped, and how many
        // share it.
        let mut best = (0usize, (0u32, 0u32), 0u32, false, false);
        let mut ties = 0usize;
        for (i, run) in table.runs.iter().enumerate() {
            let blocks = &table.blocks[run.blocks_start as usize..run.blocks_end as usize];
            if !blocks
                .iter()
                .any(|&(b, _)| self.code_at(b, 1).first() == Some(&first))
            {
                continue;
            }
            let mut last_block = run.last;
            let mut upper = run.upper;
            let mut j = i + 1;
            while let Some(next) = table.runs.get(j) {
                if !next.keep || next.start != upper {
                    break;
                }
                let cur_blocks =
                    &table.blocks[run.blocks_start as usize..table.runs[j - 1].blocks_end as usize];
                if !self.reaches_next(run.start, cur_blocks, upper, next.upper) {
                    break;
                }
                last_block = next.last;
                upper = next.upper;
                j += 1;
            }
            let end = self.last_block_end(last_block, upper);
            for &(b, is_dropped) in blocks {
                let range = self.code_at(b, end.saturating_sub(b));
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
                    best = (
                        same,
                        (b, end),
                        code.len() as u32,
                        same == code.len(),
                        is_dropped,
                    );
                    ties = 1;
                } else if same == best.0 {
                    ties += 1;
                    // Of two that match as far, the whole one is named.
                    if same == code.len() && !best.3 {
                        best = (same, (b, end), code.len() as u32, true, is_dropped);
                    } else if !best.3 {
                        best.2 = best.2.max(code.len() as u32);
                    }
                }
            }
        }
        let (same, (src, end), len, whole, is_dropped) = best;
        match (whole, ties) {
            (true, 1) if !is_dropped => match self.own_len(src, end) {
                // (Its last instruction may end in bytes that `code_of` took for padding.)
                Some(own) if self.code_at(src, own) == self.code_at(pc, own) => Found::Copy {
                    src,
                    len: len.max(own),
                },
                _ => Found::Like { src, len },
            },
            (true, _) => Found::Like { src, len },
            (false, _) if same >= PROBE => Found::Like { src, len },
            _ => Found::Nothing,
        }
    }

    /// The translated address standing in for `pc`, when `pc` lies in a copy of translated code
    /// that still equals its original. Called for addresses that have no translation.
    pub(crate) fn copied_code(&self, pc: u32) -> Option<u32> {
        // A 64-bit program's first 64 KiB can't be read, and what calls into them is refused by name.
        if self.cpu.long_mode() && (pc as usize) < crate::ZERO_BASE_MIN {
            return None;
        }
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
                    "the code at {pc:#x} is like {src:#x} ({len} bytes) but can't be run as it: \
                     interpreting it"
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
#[path = "tests_perf_fix1_code_copy.rs"]
mod tests_perf_fix1_code_copy;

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
    /// bytes. STEM: 8 bytes that LONG also begins with. int3 after each.
    const LONG: u32 = 0x2000;
    const SHORT: u32 = 0x2040;
    const TWIN1: u32 = 0x2060;
    const TWIN2: u32 = 0x2080;
    const STEM: u32 = 0x20c0;
    const FUNCS: &[(u32, FuncFn)] = &[
        (LONG, f),
        (LONG + 0x10, f),
        (SHORT, g),
        (TWIN1, h),
        (TWIN2, k),
        (STEM, l),
    ];

    fn long() -> Vec<u8> {
        // inc, dec, push and pop of the registers, then ret.
        let mut code: Vec<u8> = (0..40).map(|i| 0x40 + i % 32).collect();
        code[39] = 0xc3;
        code
    }
    const SHORT_CODE: [u8; 6] = [0xb8, 7, 0, 0, 0, 0xc3];

    fn context() -> Context {
        let mut memory = Memory::leak_new(0x10_0000);
        memory[LONG..][..40].copy_from_slice(&long());
        // int3 padding up to SHORT, then SHORT and nops.
        memory[LONG + 40..][..24].fill(0xcc);
        memory[SHORT..][..6].copy_from_slice(&SHORT_CODE);
        memory[SHORT + 6..][..26].fill(0x90);
        memory[TWIN1..][..0x80].fill(0xcc);
        for twin in [TWIN1, TWIN2] {
            for i in 0..20 {
                memory[twin + i] = 0x20 + i as u8;
            }
        }
        memory[STEM..][..8].copy_from_slice(&long()[..8]);
        Context::new(
            CPU::default(),
            0,
            0,
            memory,
            CodeMap::EMPTY,
            CodeMap::made(FUNCS),
        )
    }

    #[test]
    fn runs_and_padding() {
        let runs = runs_of(CodeMap::made(FUNCS));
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
            &runs_of(CodeMap::made(far))[..],
            [(0x1ff0, 0x2000), (0x5000, 0x6000), (u32::MAX - 3, u32::MAX)]
        );
        assert_eq!(code_of(&[0xb8, 0, 0, 0, 0, 0xc3, 0xcc, 0x90, 0]).len(), 6);
        // Zero bytes can be the last instruction's: up to four stay.
        assert_eq!(code_of(&[0xc2, 4, 0, 0xcc]), [0xc2, 4, 0]);
        assert_eq!(code_of(&[0xe9, 0x10, 0x20, 0, 0, 0x90, 0]).len(), 5);
        assert_eq!(code_of(&[0xc3, 0, 0, 0, 0, 0, 0]).len(), 5);
        assert!(code_of(&[0, 0x90, 0xcc]).is_empty());
        assert!(code_of(&[]).is_empty());
    }

    /// The functions that do the same wherever their bytes are, and the length of their code.
    #[test]
    fn functions_that_stay_inside() {
        let cases: &[(&[u8], &[u32], Option<u32>)] = &[
            // mov eax, 7; ret. Then with padding, and `ret 4`.
            (&SHORT_CODE, &[0], Some(6)),
            (&[0xc3, 0xcc, 0, 0], &[0], Some(1)),
            (&[0xc2, 4, 0, 0xcc], &[0], Some(3)),
            // A loop: dec ecx; jnz to the dec; ret.
            (&[0x49, 0x75, 0xfd, 0xc3], &[0, 3], Some(4)),
            // The target is the first byte past the end, and the last byte.
            (&[0x74, 1, 0xc3, 0xcc], &[0, 2], None),
            (&[0x74, 1, 0x40, 0xc3], &[0, 2], Some(4)),
            // jmp to before the function, and to past it: a thunk.
            (&[0xeb, 0xf0, 0xcc], &[0], None),
            (&[0xe9, 0x10, 0x20, 0, 0, 0xcc], &[0], None),
            // A call out of it; one through a pointer; one of itself.
            (&[0xe8, 1, 0, 0, 0, 0xc3], &[0, 5], None),
            (&[0xff, 0x15, 0, 0x40, 0, 0, 0xc3], &[0, 6], Some(7)),
            (
                &[0x48, 0xe8, 0xfa, 0xff, 0xff, 0xff, 0xc3],
                &[0, 6],
                Some(7),
            ),
            // call the next instruction; pop eax: it reads its own address.
            (&[0xe8, 0, 0, 0, 0, 0x58, 0xc3], &[0, 5], None),
            // It runs on into the function after it.
            (&[0xba, 9, 0, 0, 0], &[0], None),
            // jmp [eax*4 + table], the table (a jump out, were it code), then a block.
            (
                &[0xff, 0x24, 0x85, 7, 0, 0x40, 0, 0xe9, 0xb, 0x40, 0, 0xc3],
                &[0, 11],
                Some(12),
            ),
        ];
        for (range, blocks, want) in cases {
            assert_eq!(own_code(range, blocks, 32), *want, "{range:02x?}");
        }
        // 64-bit code: mov eax, [rip]; ret.
        assert_eq!(own_code(&[0x8b, 5, 0, 0, 0, 0, 0xc3], &[0], 64), None);
        assert_eq!(own_code(&[0x48, 0x89, 0xc8, 0xc3], &[0], 64), Some(4));
    }

    /// Review R1 (issue 3146): a jump that begins like a thunk is not its copy, and a copy of
    /// the thunk itself jumps elsewhere than the thunk. A last byte that looks like padding is
    /// compared too.
    #[test]
    fn a_jump_is_no_copy_of_a_thunk() {
        const THUNK: u32 = 0x4000;
        const BACK: u32 = 0x4010;
        static JUMPS: &[(u32, FuncFn)] = &[(THUNK, f), (BACK, g), (BACK + 1, g)];
        let mut ctx = context();
        ctx.funcs = CodeMap::made(JUMPS);
        ctx.memory[THUNK..][..0x1000].fill(0xcc);
        ctx.memory[THUNK..][..5].copy_from_slice(&[0xe9, 0x10, 0x20, 0, 0]);
        // ret, 109 nops, and a jump back to the ret, 0x90 (-112) from its end.
        ctx.memory[BACK] = 0xc3;
        ctx.memory[BACK + 1..][..109].fill(0x90);
        ctx.memory[BACK + 110..][..2].copy_from_slice(&[0xeb, 0x90]);
        let at = 0xb_0000u32;
        ctx.memory[at..][..5].copy_from_slice(&[0xe9, 0x10, 0x20, 0x3b, 0]);
        assert_eq!(ctx.search(at), Found::Nothing);
        ctx.memory[at..][..5].copy_from_slice(&[0xe9, 0x10, 0x20, 0, 0]);
        assert_eq!(ctx.search(at), Found::Like { src: THUNK, len: 5 });
        assert_eq!(ctx.copied_code(at), None);

        let back = ctx.memory[BACK..][..112].to_vec();
        ctx.memory[at..][..112].copy_from_slice(&back);
        assert_eq!(
            ctx.search(at),
            Found::Copy {
                src: BACK,
                len: 112
            }
        );
        ctx.memory[at + 111] = 0x91;
        assert_eq!(
            ctx.search(at),
            Found::Like {
                src: BACK,
                len: 111
            }
        );
    }

    /// LONG with its second block dropped (no entry): still one function of 40 bytes, and a
    /// copy changed behind that block is no whole copy (review 2.1).
    #[test]
    fn a_dropped_block_is_part_of_its_function() {
        static DROPS: &[(u32, FuncFn)] = &[
            (LONG - 0x10, crate::interp::dropped),
            (LONG, f),
            (LONG + 0x10, crate::interp::dropped),
            (SHORT, g),
            (SHORT + 4, crate::interp::dropped),
        ];
        let drops = CodeMap::made(DROPS);
        let runs = runs_of(drops);
        assert_eq!(&runs[..], [(LONG, SHORT), (SHORT, 0x3000)]);
        let mut ctx = context();
        ctx.funcs = drops;
        let at = 0x8_0000u32;
        let mut patched = long();
        patched[0x20] ^= 1;
        ctx.memory[at..][..40].copy_from_slice(&patched);
        assert_eq!(ctx.search(at), Found::Like { src: LONG, len: 40 });
        ctx.memory[at..][..40].copy_from_slice(&long());
        assert_eq!(ctx.search(at), Found::Copy { src: LONG, len: 40 });
    }

    /// H186: an IR-refused function (`interp::refused`) must still bound the preceding
    /// function's run and start a run of its own, unlike `interp::dropped` intra-function blocks.
    #[test]
    fn a_refused_function_bounds_runs_and_keeps_its_own_run() {
        const REFUSED: u32 = LONG + 0x30;
        // mov eax, 0x12345678; add eax, 1; ret
        const REFUSED_CODE: [u8; 9] = [0xb8, 0x78, 0x56, 0x34, 0x12, 0x83, 0xc0, 0x01, 0xc3];
        static TABLE: &[(u32, FuncFn)] = &[
            (LONG, f),
            (LONG + 0x10, crate::interp::dropped),
            (REFUSED, crate::interp::refused),
            (REFUSED + 5, crate::interp::refused),
            (SHORT, g),
        ];
        let map = CodeMap::made(TABLE);
        let runs = runs_of(map);
        assert_eq!(
            &runs[..],
            [(LONG, REFUSED), (REFUSED, SHORT), (SHORT, 0x3000)]
        );

        let mut ctx = context();
        ctx.funcs = map;
        ctx.memory[REFUSED..][..REFUSED_CODE.len()].copy_from_slice(&REFUSED_CODE);
        ctx.memory[REFUSED + REFUSED_CODE.len() as u32..SHORT].fill(0xcc);

        // A heap copy of LONG matches LONG whole (not swallowed into REFUSED).
        let at = 0x8_0000u32;
        ctx.memory[at..][..40].copy_from_slice(&long());
        assert_eq!(ctx.search(at), Found::Copy { src: LONG, len: 40 });

        // A heap copy of REFUSED matches REFUSED whole (has its own run).
        let at2 = 0x8_0100u32;
        ctx.memory[at2..][..REFUSED_CODE.len()].copy_from_slice(&REFUSED_CODE);
        assert_eq!(
            ctx.search(at2),
            Found::Copy {
                src: REFUSED,
                len: REFUSED_CODE.len() as u32,
            }
        );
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
}
