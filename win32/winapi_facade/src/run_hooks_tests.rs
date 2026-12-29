//! H628 (issue 3784): a single-image program started through `winapi::run` or `run_x64` has the
//! leaf crates' hooks before its first instruction, as one started through `program::run` does.
//! Nothing here may touch a leaf crate before the program runs: their first use registers them.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use runtime::{CodeMap, Cont, Context, EXEData, Mapping, Mappings, Memory, Regs};
use winapi_core::test_util::in_own_process_with_env;

const BASE: u32 = 0x40_0000;
const FORMAT: u32 = BASE + 0x400;
const OUT: u32 = BASE + 0x500;
const ARGS: u32 = BASE + 0x600;
/// The import slot of msvcrt's `_fmode`.
#[cfg(feature = "x64")]
const IAT: u32 = BASE + 0x700;

const ENV: &[(&str, &str)] = &[
    ("THESEUS_HEADLESS", "1"),
    ("SDL_VIDEODRIVER", "dummy"),
    ("SDL_AUDIODRIVER", "dummy"),
];

static RAN: AtomicBool = AtomicBool::new(false);

/// An exe's headers as far as its subsystem (a console program without sections).
fn image(_regs: &mut Regs, memory: &mut Memory, mappings: &mut Mappings) {
    for (desc, addr, section) in [("null page", 0, false), ("exe", BASE, true)] {
        mappings.reserve(Mapping {
            desc: desc.to_string(),
            addr,
            size: 0x1000,
            section,
        });
    }
    memory.write::<u16>(BASE, 0x5a4d);
    memory.write::<u32>(BASE + 0x3c, 0x80);
    let nt = BASE + 0x80;
    memory.write::<u32>(nt, 0x4550);
    memory.write::<u16>(nt + 4, 0x14c); // Machine: i386
    memory.write::<u16>(nt + 20, 0xe0); // SizeOfOptionalHeader
    memory.write::<u16>(nt + 24, 0x10b); // Magic: PE32
    memory.write::<u32>(nt + 24 + 56, 0x1000); // SizeOfImage
    memory.write::<u16>(nt + 24 + 68, 3); // Subsystem: console
}

/// The program: FormatMessageA with an insert, which the core asks winapi_msvcrt to format.
fn formats_an_insert(ctx: &mut Context) {
    const FROM_STRING_ARGUMENT_ARRAY: u32 = 0x400 | 0x2000;
    for (i, b) in b"%1!04d!\0".iter().enumerate() {
        ctx.memory.write::<u8>(FORMAT + i as u32, *b);
    }
    ctx.memory.write::<u64>(ARGS, 42);
    let n = crate::kernel32::FormatMessageA(
        ctx,
        FROM_STRING_ARGUMENT_ARRAY,
        FORMAT,
        0,
        0,
        OUT,
        0x40,
        ARGS,
    );
    let text: Vec<u8> = (0..n).map(|i| ctx.memory.read::<u8>(OUT + i)).collect();
    assert_eq!(String::from_utf8_lossy(&text), "0042");
}

fn exe(init: fn(&mut Regs, &mut Memory, &mut Mappings), entry: runtime::ContFn) -> EXEData {
    EXEData {
        image_base: BASE,
        resources: 0..0,
        blocks: CodeMap::EMPTY,
        funcs: CodeMap::EMPTY,
        init,
        entry_point: Cont(entry, 0),
    }
}

#[test]
fn run_installs_the_leaf_hooks() {
    fn entry(ctx: &mut Context) -> Cont {
        formats_an_insert(ctx);
        RAN.store(true, SeqCst);
        let ret = ctx.pop32();
        ctx.indirect32(ret)
    }
    in_own_process_with_env(
        concat!(module_path!(), "::run_installs_the_leaf_hooks"),
        ENV,
        || {
            crate::run(&exe(image, entry));
            assert!(RAN.load(SeqCst));
        },
    );
}

/// The same for a 64-bit program, which also imports a variable of msvcrt's: the loader binds
/// the import before the program starts.
#[cfg(feature = "x64")]
#[test]
fn run_x64_installs_the_leaf_hooks() {
    fn image64(regs: &mut Regs, memory: &mut Memory, mappings: &mut Mappings) {
        image(regs, memory, mappings);
        runtime::register_data_import(IAT, "msvcrt", "_fmode");
    }
    fn entry(ctx: &mut Context) -> Cont {
        assert_ne!(ctx.memory.read::<u64>(IAT), 0, "msvcrt!_fmode is bound");
        formats_an_insert(ctx);
        RAN.store(true, SeqCst);
        let ret = ctx.memory.read::<u64>(ctx.cpu64.regs.rsp as u32);
        ctx.cpu64.regs.rsp += 8;
        ctx.indirect32(ret as u32)
    }
    in_own_process_with_env(
        concat!(module_path!(), "::run_x64_installs_the_leaf_hooks"),
        ENV,
        || {
            crate::run_x64(&exe(image64, entry));
            assert!(RAN.load(SeqCst));
        },
    );
}
