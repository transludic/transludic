//! cpu_info's rule: the program's year, from its main exe's headers and strings, and the
//! processor speed and video memory of that year. The headers are made up here; the field offsets
//! are Microsoft's PE format (IMAGE_FILE_HEADER.TimeDateStamp, IMAGE_OPTIONAL_HEADER.Magic and
//! .SizeOfImage), the times `date -u -d '<year>-01-01' +%s`.

use super::*;
use crate::test_util::{context, in_own_process};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

const BASE: u32 = 0x40_0000;
const SIZE: u32 = 0x3000;
const PE32: u16 = 0x10b;
const PE32_PLUS: u16 = 0x20b;

/// 1 January, 00:00:00 UTC.
const Y1992: u32 = 694_224_000;
const Y1999: u32 = 915_148_800;
const Y2000: u32 = 946_684_800;
const Y2001: u32 = 978_307_200;
const Y2002: u32 = 1_009_843_200;
const Y2003: u32 = 1_041_379_200;
const Y2006: u32 = 1_136_073_600;
const Y2008: u32 = 1_199_145_600;
const Y2009: u32 = 1_230_768_000;
const Y2030: u32 = 1_893_456_000;
const Y2031: u32 = 1_924_992_000;

const MB: u32 = 1 << 20;

pub(super) fn put_headers(memory: &mut Memory, base: u32, stamp: u32, magic: u16) {
    memory.write::<u16>(base, 0x5a4d);
    memory.write::<u32>(base + 0x3c, 0x80);
    let pe = base + 0x80;
    memory.write::<u32>(pe, 0x4550);
    memory.write::<u32>(pe + 8, stamp);
    memory.write::<u16>(pe + 24, magic);
    memory.write::<u32>(pe + 24 + 56, SIZE);
}

/// The program with these headers and `text` at `at` in its image.
fn program(stamp: u32, magic: u16, at: u32, text: &[u8]) -> Program {
    let mut memory = Memory::leak_new(8 << 20);
    put_headers(&mut memory, BASE, stamp, magic);
    assert!(crate::guest::write_bytes(&mut memory, BASE + at, text));
    Program::read(&memory, BASE)
}

/// What a program without any proof but its date gets.
fn dated(stamp: u32) -> (u32, u32) {
    let year = program(stamp, PE32, 0x1000, b"").year();
    (mhz_in(year), video_memory_in(year) / MB)
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// Every step of both tables, on its last and first second.
#[test]
fn each_step_by_the_date() {
    for (stamp, want) in [
        (1, (1000, 256)),
        (Y1992, (1000, 256)),
        (Y2000, (1000, 256)),
        (Y2001 - 1, (1000, 256)),
        (Y2001, (1500, 256)),
        (Y2002 - 1, (1500, 256)),
        (Y2002, (2000, 256)),
        (Y2003 - 1, (2000, 256)),
        (Y2003, (3000, 256)),
        (Y2006, (3000, 256)),
        (Y2009 - 1, (3000, 256)),
        (Y2009, (3000, 1024)),
        (Y2030, (3000, 1024)),
        (Y2031 - 1, (3000, 1024)),
        // Not a date from here on: no proof, so what a program without a date gets.
        (Y2031, (1000, 256)),
        (0x9abc_def0, (1000, 256)),
        (u32::MAX, (1000, 256)),
        // Missing.
        (0, (1000, 256)),
    ] {
        assert_eq!(dated(stamp), want, "{stamp}");
    }
}

#[test]
fn years_of_the_edges() {
    for (stamp, year) in [
        (0, 1970),
        (31_535_999, 1970),
        (31_536_000, 1971),
        (Y1999, 1999),
        (Y2000 - 1, 1999),
        (Y2000, 2000),
        (Y2001 - 1, 2000), // 31 December of a leap year
        (Y2001, 2001),
        (Y2008, 2008),
        (Y2009 - 1, 2008),
        (Y2031 - 1, 2030),
        (Y2031, 2031),
    ] {
        assert_eq!(year_of(stamp), year, "{stamp}");
    }
    assert!(year_of(u32::MAX) > Program::LAST_YEAR);
}

/// Each proof raises a missing, false or impossible date to its year, and never lowers a later
/// one.
#[test]
fn proofs_raise_the_year() {
    for (what, magic, text, year) in [
        ("Direct3D 8", PE32, &b"d3d8.dll"[..], 2001),
        ("Direct3D 9", PE32, b"d3d9.dll", 2003),
        ("64-bit", PE32_PLUS, b"", 2005),
        ("64-bit and Direct3D 9", PE32_PLUS, b"d3d9.dll", 2005),
    ] {
        for stamp in [0, Y1992, Y1999, Y2031, u32::MAX] {
            assert_eq!(
                program(stamp, magic, 0x1000, text).year(),
                year,
                "{what}, {stamp}"
            );
        }
        for (stamp, later) in [(Y2006, 2006), (Y2009, 2009), (Y2030, 2030)] {
            assert_eq!(
                program(stamp, magic, 0x1000, text).year(),
                later,
                "{what}, {stamp}"
            );
        }
    }
    // The last year of each that a proof still raises, and one it doesn't.
    for (stamp, text, year) in [
        (Y2001 - 1, &b"d3d8.dll"[..], 2001),
        (Y2002, b"d3d8.dll", 2002),
        (Y2002, b"d3d9.dll", 2003),
        (Y2003 - 1, b"d3d9.dll", 2003),
    ] {
        assert_eq!(program(stamp, PE32, 0x1000, text).year(), year, "{stamp}");
    }
}

/// How an exe names Direct3D: its import's DLL or function, or a string for LoadLibrary (A or W)
/// and GetProcAddress, anywhere in the image.
#[test]
fn names_that_prove_direct3d() {
    let found = |at: u32, text: &[u8]| program(0, PE32, at, text).direct3d;
    for (text, version) in [
        ("d3d9.dll", 9),
        ("D3D9.DLL", 9),
        ("c:\\windows\\system32\\d3d9.dll", 9),
        ("Direct3DCreate9", 9),
        ("Direct3DCreate9Ex", 9),
        ("d3d8.dll", 8),
        ("Direct3DCreate8", 8),
        ("d3d8.dll\0d3d9.dll", 9),
        ("d3d9.dll\0d3d8.dll", 9),
        ("ddraw.dll", 0),
        ("d3d10.dll", 0),
        ("d3d9", 0),
        ("d3dx9_27.dll", 0),
        ("d3d9 .dll", 0),
    ] {
        for at in [0x1000, 0x1001, 0x2f00] {
            assert_eq!(found(at, text.as_bytes()), version, "{text} at {at:#x}");
            assert_eq!(found(at, &utf16(text)), version, "UTF-16 {text} at {at:#x}");
        }
    }
    // The image's last bytes, and past its end.
    assert_eq!(found(SIZE - 8, b"d3d9.dll"), 9);
    assert_eq!(found(SIZE - 7, b"d3d9.dll"), 0);
    assert_eq!(found(SIZE, b"d3d9.dll"), 0);
}

/// Memory without PE headers, or with headers that lead out of it: no year.
#[test]
fn no_headers_no_year() {
    let mut memory = Memory::leak_new(8 << 20);
    assert_eq!(Program::read(&memory, BASE), Program::default());
    assert_eq!(Program::read(&memory, 0xffff_fff0), Program::default());
    put_headers(&mut memory, BASE, Y2006, PE32);
    memory.write::<u32>(BASE + 0x3c, u32::MAX);
    assert_eq!(Program::read(&memory, BASE), Program::default());
    memory.write::<u32>(BASE + 0x3c, 8 << 20);
    assert_eq!(Program::read(&memory, BASE), Program::default());
    assert_eq!(Program::default().year(), 0);
}

#[test]
fn a_card_with_less_memory_is_noted() {
    let note = |kib| card_memory_note(kib, 256 * MB);
    let small = "the graphics card has 128 MB of memory, the program is told 256 MB";
    assert_eq!(note(128 << 10).as_deref(), Some(small));
    assert!(note((256 << 10) - 1).is_some());
    for kib in [256 << 10, 16 << 20, i32::MAX, 0, -1] {
        assert_eq!(note(kib), None, "{kib}");
    }
}

/// PE32 or PE32+ headers dated 2009 with a debug directory of `len` bytes at `rva`, holding an
/// entry (IMAGE_DEBUG_DIRECTORY, 28 bytes, Type at +12) for each of `types`, and `text` in the
/// image.
fn program_with_debug(magic: u16, rva: u32, len: u32, types: &[u32], text: &[u8]) -> Program {
    let mut memory = Memory::leak_new(8 << 20);
    put_headers(&mut memory, BASE, Y2009, magic);
    let opt = BASE + 0x80 + 24;
    // NumberOfRvaAndSizes, then the 8-byte directories: 6 is IMAGE_DIRECTORY_ENTRY_DEBUG.
    let count = opt + if magic == PE32_PLUS { 108 } else { 92 };
    memory.write::<u32>(count, 16);
    memory.write::<u32>(count + 4 + 6 * 8, rva);
    memory.write::<u32>(count + 4 + 6 * 8 + 4, len);
    for (i, &ty) in (0..).zip(types) {
        memory.write::<u32>(BASE + rva + 28 * i + 12, ty);
    }
    assert!(crate::guest::write_bytes(&mut memory, BASE + 0x1000, text));
    Program::read(&memory, BASE)
}

/// "PE Format", IMAGE_DEBUG_TYPE_REPRO (16): the image was built so that the same input gives the
/// same bytes, and its time stamps are no dates. Only the proofs count then.
#[test]
fn a_reproducible_build_has_no_date() {
    const CODEVIEW: u32 = 2;
    const REPRO: u32 = 16;
    let seen = |p: Program| (mhz_in(p.year()), video_memory_in(p.year()) / MB);
    let year = |types: &[u32], text: &[u8]| {
        let len = 28 * types.len() as u32;
        program_with_debug(PE32, 0x2000, len, types, text).year()
    };
    assert_eq!(year(&[REPRO], b""), 0);
    let p = program_with_debug(PE32, 0x2000, 28, &[REPRO], b"");
    assert_eq!(seen(p), (1000, 256));
    assert_eq!(year(&[REPRO], b"d3d9.dll"), 2003);
    assert_eq!(year(&[REPRO], b"d3d8.dll"), 2001);
    assert_eq!(year(&[CODEVIEW], b""), 2009);
    assert_eq!(year(&[CODEVIEW, 13, REPRO], b""), 0);
    assert_eq!(year(&[], b""), 2009);
    // PE32+ has the directory 16 bytes further on.
    let wide = |ty| program_with_debug(PE32_PLUS, 0x2000, 28, &[ty], b"").year();
    assert_eq!((wide(REPRO), wide(CODEVIEW)), (2005, 2009));

    // A length that isn't a multiple of 28: the whole entries count.
    let len = |len| program_with_debug(PE32, 0x2000, len, &[CODEVIEW, REPRO], b"").year();
    assert_eq!([27, 28, 55, 56, 57].map(len), [2009, 2009, 2009, 0, 0]);
    // The image's last bytes, and a directory that reaches out of the image: it says nothing.
    let at = |rva, len| program_with_debug(PE32, rva, len, &[REPRO], b"").year();
    assert_eq!(at(SIZE - 28, 28), 0);
    assert_eq!(at(SIZE - 27, 28), 2009);
    assert_eq!(at(SIZE, 28), 2009);
    assert_eq!(
        program_with_debug(PE32, u32::MAX, 28, &[], b"").year(),
        2009
    );
    assert_eq!(
        program_with_debug(PE32, 0x2000, u32::MAX, &[], b"").year(),
        2009
    );
}

/// Only the directories that NumberOfRvaAndSizes counts exist.
#[test]
fn a_directory_past_the_count_says_nothing() {
    let mut memory = Memory::leak_new(8 << 20);
    put_headers(&mut memory, BASE, Y2009, PE32);
    let count = BASE + 0x80 + 24 + 92;
    memory.write::<[u32; 2]>(count + 4 + 6 * 8, [0x2000, 28]);
    memory.write::<u32>(BASE + 0x2000 + 12, 16);
    for (n, year) in [(0, 2009), (6, 2009), (7, 0), (16, 0)] {
        memory.write::<u32>(count, n);
        assert_eq!(Program::read(&memory, BASE).year(), year, "{n}");
    }
}

/// Make this process's program one of `stamp`, for tests of what follows its year.
pub(crate) fn set_program(stamp: u32) {
    let mut memory = Memory::leak_new(8 << 20);
    put_headers(&mut memory, BASE, stamp, PE32);
    init(&memory, BASE);
}

static STAMP: AtomicU32 = AtomicU32::new(0);

/// The test exe's image: headers with the stamp STAMP.
fn image(_regs: &mut runtime::Regs, memory: &mut Memory, mappings: &mut runtime::Mappings) {
    for (desc, addr, size) in [("null page", 0, 0x1000), ("exe", BASE, SIZE)] {
        mappings.reserve(runtime::Mapping {
            desc: desc.into(),
            addr,
            size,
            section: addr != 0,
        });
    }
    put_headers(memory, BASE, STAMP.load(Relaxed), PE32);
}

/// A single-exe program with the time stamp `stamp`, loaded as a translated one is.
pub(super) fn load_program(stamp: u32) -> Context {
    fn entry(_ctx: &mut Context) -> runtime::Cont {
        panic!("the test exe's entry point never runs")
    }
    let _test_host = context(); // SDL's dummy drivers
    STAMP.store(stamp, Relaxed);
    crate::load(&runtime::EXEData {
        image_base: BASE,
        resources: 0..0,
        blocks: runtime::CodeMap::EMPTY,
        funcs: runtime::CodeMap::EMPTY,
        init: image,
        entry_point: runtime::Cont(entry, 0),
    })
}

/// program::run, which starts every program of more than one module and pe-interp's, sets them
/// too, before any of the program's code: `register` is the first thing it calls of the program's.
#[test]
fn a_program_that_is_run_sets_them() {
    static EXE: runtime::ModuleData = runtime::ModuleData {
        name: "Year.exe",
        path: "C:\\Year.exe",
        base: BASE,
        size: SIZE,
        entry: BASE + 0x1000,
        is_dll: false,
        exports: &[],
        ordinals: &[],
        imports: &[],
        resources: 0..0,
        funcs: runtime::CodeMap::EMPTY,
        init: image,
    };
    struct Seen(u32, u32);
    fn register() {
        // Out of `run`, without a panic's message.
        std::panic::resume_unwind(Box::new(Seen(mhz(), video_memory())));
    }
    in_own_process(
        concat!(module_path!(), "::a_program_that_is_run_sets_them"),
        || {
            let _test_host = context(); // SDL's dummy drivers
            STAMP.store(Y2009, Relaxed);
            let run = || crate::program::run(&EXE, &[], runtime::CodeMap::EMPTY, register);
            let Err(out) = std::panic::catch_unwind(run) else {
                panic!("the program ran to its end");
            };
            let Ok(seen) = out.downcast::<Seen>() else {
                panic!("run ended before `register`");
            };
            assert_eq!((seen.0, seen.1), (3000, 1024 * MB));
        },
    );
}

/// Loading the program sets both values, once: Direct3D and WMI report them, DirectDraw's
/// don't follow.
#[test]
fn a_loaded_program_sets_them_once() {
    in_own_process(
        concat!(module_path!(), "::a_loaded_program_sets_them_once"),
        || {
            assert_eq!((mhz(), video_memory()), (1000, 256 * MB));
            let mut ctx = load_program(Y2009);
            assert_eq!((mhz(), video_memory()), (3000, 1024 * MB));
            let free = crate::d3d9::IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, 0);
            assert_eq!(free, 1024 * MB);
            assert_eq!(crate::wbemprox::adapter_ram(video_memory()), 1024 * MB);
            assert_eq!(DIRECTDRAW_VIDEO_MEMORY, 256 * MB);
            assert_eq!(DIRECTX6_VIDEO_MEMORY, 32 * MB);
            // Fixed for the run.
            put_headers(&mut ctx.memory, BASE, Y1999, PE32);
            init(&ctx.memory, BASE);
            assert_eq!((mhz(), video_memory()), (3000, 1024 * MB));
        },
    );
}
