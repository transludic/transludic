// SPDX-License-Identifier: Apache-2.0
//! The machine as winapi reports it to the program: the processor's speed and the video memory,
//! which follow from when the program was built (`init`), and what the program's own cpuid says
//! the processor is (the strings of the registry's processor key).
//!
//! The rule (issue 3521): a program sees a good machine of its time. Its year is the only input;
//! neither the host nor the program's name is one.

use std::sync::OnceLock;

use runtime::{Context, Memory};

/// The processor's speed in MHz, wherever it is reported (the registry's ~MHz, powrprof's
/// MaxMhz, CurrentMhz and MhzLimit, DxDiag's). It is runtime's own rate: a program turns rdtsc's
/// ticks into time with the speed it reads, so the two must agree.
pub fn mhz() -> u32 {
    runtime::tsc_mhz()
}

/// The adapter's video memory in bytes, wherever Direct3D 8 and 9 or a query about the adapter
/// (DxDiag, WMI) reports it.
pub fn video_memory() -> u32 {
    video_memory_in(YEAR.get().copied().unwrap_or(0))
}

/// The video memory DirectDraw reports, whatever the year: what every DirectDraw program has
/// been run with.
pub(crate) const DIRECTDRAW_VIDEO_MEMORY: u32 = 256 << 20;
/// As DIRECTDRAW_VIDEO_MEMORY, for the DirectDraw objects of a DirectX 6 program (d3d6).
pub(crate) const DIRECTX6_VIDEO_MEMORY: u32 = 32 << 20;

/// The program's year (`Program::year`), set once by `init`.
static YEAR: OnceLock<u32> = OnceLock::new();

/// Take the program's year from its main exe, mapped at `base`. Called once, when the images are
/// in guest memory and before any of the program's code runs; a program that is never given (unit
/// tests, DOS) has 1000 MHz and 256 MB.
pub(crate) fn init(memory: &Memory, base: u32) {
    let year = Program::read(memory, base).year();
    if YEAR.set(year).is_err() {
        return;
    }
    runtime::set_tsc_mhz(mhz_in(year));
    let year = match year {
        0 => "unknown".to_string(),
        y => y.to_string(),
    };
    log::info!(
        "the program's year: {year}; it sees {} MHz and {} MB of video memory",
        mhz(),
        video_memory() >> 20
    );
}

/// Note a graphics card with less memory than the program is told of. `kib`: what the driver
/// says the card has, 0 if it doesn't.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn note_card_memory(kib: i32) {
    if let Some(note) = card_memory_note(kib, video_memory()) {
        log::warn!("{note}");
    }
}

#[cfg(not(target_family = "wasm"))]
fn card_memory_note(kib: i32, told: u32) -> Option<String> {
    let told = told >> 10;
    let has = u32::try_from(kib).ok().filter(|&k| k > 0 && k < told)?;
    Some(format!(
        "the graphics card has {} MB of memory, the program is told {} MB",
        has >> 10,
        told >> 10
    ))
}

/// About the fastest desktop processor on sale at the start of `year`; 1000 is the floor.
fn mhz_in(year: u32) -> u32 {
    match year {
        0..=2000 => 1000,
        2001 => 1500,
        2002 => 2000,
        _ => 3000,
    }
}

/// A good graphics card's memory in `year`, in bytes.
fn video_memory_in(year: u32) -> u32 {
    match year {
        0..=2008 => 256 << 20,
        _ => 1024 << 20,
    }
}

/// What the main exe says about when it was built.
#[derive(Debug, Default, PartialEq)]
struct Program {
    /// The file header's TimeDateStamp: seconds since 1970, UTC. 0 if the image says that its
    /// stamps are no dates (`reproducible`).
    stamp: u32,
    /// PE32+.
    is_64_bit: bool,
    /// The newest of Direct3D 8 and 9 the exe names, or 0.
    direct3d: u32,
}

impl Program {
    /// A stamp after this year isn't a date (reproducible builds put a hash there), and 0 is none.
    const LAST_YEAR: u32 = 2030;

    /// The year of the stamp, raised to what the program itself proves: a missing or false date
    /// (Delphi's linker writes 1992 into every exe) is corrected by it. 0 if nothing tells it.
    fn year(&self) -> u32 {
        let stamped = match year_of(self.stamp) {
            y if self.stamp == 0 || y > Self::LAST_YEAR => 0,
            y => y,
        };
        let direct3d = match self.direct3d {
            9 => 2003,
            8 => 2001,
            _ => 0,
        };
        let bits = if self.is_64_bit { 2005 } else { 0 };
        stamped.max(direct3d).max(bits)
    }

    /// From the exe's image in guest memory. Without PE headers there, it proves nothing.
    fn read(memory: &Memory, base: u32) -> Program {
        let image = |at: u32, len: usize| crate::guest::bytes(memory, base.checked_add(at)?, len);
        let u16_at = |at: u32| Some(u16::from_le_bytes(image(at, 2)?.try_into().ok()?));
        let u32_at = |at: u32| Some(u32::from_le_bytes(image(at, 4)?.try_into().ok()?));
        let headers = || {
            let pe = u32_at(0x3c)?;
            let field = |at: u32| pe.checked_add(at);
            if u16_at(0)? != 0x5a4d || u32_at(pe)? != 0x4550 {
                return None;
            }
            // IMAGE_FILE_HEADER.TimeDateStamp; IMAGE_OPTIONAL_HEADER.Magic, .SizeOfImage (the
            // same offset in PE32 and PE32+).
            let stamp = u32_at(field(8)?)?;
            let is_64_bit = u16_at(field(24)?)? == 0x20b;
            let size = u32_at(field(80)?)?;
            // .NumberOfRvaAndSizes, then .DataDirectory[IMAGE_DIRECTORY_ENTRY_DEBUG].
            let count = field(if is_64_bit { 24 + 108 } else { 24 + 92 })?;
            let debug = || {
                if u32_at(count)? <= 6 {
                    return None;
                }
                let entry = count.checked_add(4 + 6 * 8)?;
                let (rva, len) = (u32_at(entry)?, u32_at(entry.checked_add(4)?)?);
                if rva.checked_add(len)? > size {
                    return None;
                }
                image(rva, len as usize)
            };
            let stamp = match debug() {
                Some(d) if reproducible(d) => 0,
                _ => stamp,
            };
            Some((stamp, is_64_bit, size))
        };
        let Some((stamp, is_64_bit, size)) = headers() else {
            return Program::default();
        };
        let mut program = Program {
            stamp,
            is_64_bit,
            direct3d: 0,
        };
        // Searched only when Direct3D 9 could raise the year.
        if program.year() < 2003 {
            program.direct3d = direct3d_named(image(0, size as usize).unwrap_or(&[]));
        }
        program
    }
}

/// Whether a debug directory (whole IMAGE_DEBUG_DIRECTORY entries of 28 bytes) has an entry of
/// type IMAGE_DEBUG_TYPE_REPRO: the linker's /Brepro, whose stamps are a hash of the contents.
fn reproducible(debug: &[u8]) -> bool {
    const REPRO: [u8; 4] = 16u32.to_le_bytes();
    debug
        .chunks_exact(28)
        .any(|e| e.get(12..16) == Some(&REPRO))
}

/// The newest of Direct3D 8 and 9 that `image` names, or 0: its DLL or its create function, as an
/// import (the import table's names lie in the image) or as a string for LoadLibrary and
/// GetProcAddress, in any case, ASCII or UTF-16.
fn direct3d_named(image: &[u8]) -> u32 {
    const NAMES: [(&[u8], u32); 4] = [
        (b"d3d9.dll", 9),
        (b"direct3dcreate9", 9),
        (b"d3d8.dll", 8),
        (b"direct3dcreate8", 8),
    ];
    let ascii = |at: &[u8], name: &[u8]| {
        at.get(..name.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(name))
    };
    let wide = |at: &[u8], name: &[u8]| {
        let mut units = at.chunks_exact(2);
        name.iter().all(|c| {
            units
                .next()
                .is_some_and(|u| matches!(u, [l, 0] if l.eq_ignore_ascii_case(c)))
        })
    };
    let mut newest = 0;
    for (i, c) in image.iter().enumerate() {
        if !c.eq_ignore_ascii_case(&b'd') {
            continue;
        }
        let at = image.get(i..).unwrap_or(&[]);
        for (name, version) in NAMES {
            if version > newest && (ascii(at, name) || wide(at, name)) {
                newest = version;
            }
        }
        if newest == 9 {
            break;
        }
    }
    newest
}

/// The year, UTC, of `stamp` seconds since 1970.
fn year_of(stamp: u32) -> u32 {
    let mut left = stamp;
    let mut year = 1970;
    loop {
        // (Right up to 2100, which isn't a leap year.)
        let length = if year % 4 == 0 {
            366 * 86_400
        } else {
            365 * 86_400
        };
        if left < length {
            return year;
        }
        left = left.saturating_sub(length);
        year = year.saturating_add(1);
    }
}

#[cfg(test)]
#[path = "kernel32/tests_tsc_rate.rs"]
mod tests_tsc_rate;

#[cfg(test)]
#[path = "kernel32/tests_program_year.rs"]
pub(crate) mod tests_program_year;

/// What cpuid says the program runs on.
pub(crate) struct Processor {
    /// Leaf 0's vendor string.
    pub(crate) vendor: String,
    /// "x86 Family F Model M Stepping S" ("Intel64 Family ..." for a 64-bit program), from
    /// leaf 1's signature. The spelling is the one
    /// tools/wineprobe/advapi32_processor.c recorded; there a 32-bit program reads "Intel64"
    /// too, the system being 64-bit. "x86" for a 32-bit program is our choice.
    pub(crate) identifier: String,
    /// The processor's name. cpuid has no brand string (leaves 0x8000_0002-4), so this is the
    /// identifier and the vendor.
    pub(crate) name: String,
}

pub(crate) fn processor(ctx: &mut Context) -> Processor {
    let [_, ebx, ecx, edx] = cpuid(ctx, 0);
    let vendor: String = [ebx, edx, ecx]
        .iter()
        .flat_map(|r| r.to_le_bytes())
        .map(char::from)
        .collect();
    let [signature, ..] = cpuid(ctx, 1);
    // The signature's fields (CPUID's processor signature): the extended family counts for
    // family 15, the extended model for families 6 and 15.
    let base_family = (signature >> 8) & 0xf;
    let extended_family = if base_family == 0xf {
        (signature >> 20) & 0xff
    } else {
        0
    };
    let family = base_family.saturating_add(extended_family);
    let extended_model = if base_family == 6 || base_family == 0xf {
        (signature >> 16) & 0xf
    } else {
        0
    };
    let model = (extended_model << 4) | ((signature >> 4) & 0xf);
    let stepping = signature & 0xf;
    let architecture = if ctx.cpu.long_mode() {
        "Intel64"
    } else {
        "x86"
    };
    let identifier = format!("{architecture} Family {family} Model {model} Stepping {stepping}");
    let name = format!("{identifier}, {vendor}");
    Processor {
        vendor,
        identifier,
        name,
    }
}

/// eax, ebx, ecx and edx of the cpuid the program executes for `leaf`; its registers are left
/// as they were.
fn cpuid(ctx: &mut Context, leaf: u32) -> [u32; 4] {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let r = &ctx.cpu64.regs;
        let saved = (r.rax, r.rbx, r.rcx, r.rdx);
        ctx.cpu64.regs.rax = u64::from(leaf);
        ctx.cpuid64();
        let r = &mut ctx.cpu64.regs;
        let result = [r.rax as u32, r.rbx as u32, r.rcx as u32, r.rdx as u32];
        (r.rax, r.rbx, r.rcx, r.rdx) = saved;
        return result;
    }
    // 32-bit programs: with the x64 feature they are translated with tc --sse (cpuid_sse2), as
    // kernel32's IsProcessorFeaturePresent assumes (kernel32/vista.rs).
    runtime::cpuid_leaf(cfg!(feature = "x64"), leaf)
}
