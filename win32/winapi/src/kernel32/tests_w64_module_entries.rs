// SPDX-License-Identifier: Apache-2.0
//! The caller's MODULEENTRY32(W): modBaseAddr and hModule are pointers, so a 64-bit program's is
//! wider. Offsets, sizes, values and the refusal of a short dwSize are recorded in both widths
//! under Wine 12 (testdata/heap_tail_modules{,.w64}.wine.txt, "MODULEENTRY32: 568; ...",
//! "Module32First, dwSize one short: 0, error 122", "Module32First: 1, ...").
// provenance: clean (recorded values; tlhelp32.h)

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const ME: u32 = 0x2000;
const FILL: u8 = 0xaa;

static EXE: runtime::ModuleData = runtime::ModuleData {
    name: "wide.exe",
    path: "C:\\Game\\wide.exe",
    base: 0x40_0000,
    size: 0x3000,
    entry: 0x40_1000,
    is_dll: false,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

/// sizeof and the members' offsets.
struct Layout {
    size: u32,
    base: u32,
    base_size: u32,
    module: u32,
    name: u32,
    path: u32,
}

fn process(long_mode: bool) -> Context {
    #[cfg_attr(not(feature = "x64"), allow(unused_mut))]
    let mut ctx = context();
    init_state(0x40_0000, 0..0);
    crate::program::set_modules_for_tests(&[&EXE]);
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = long_mode;
    }
    #[cfg(not(feature = "x64"))]
    let _ = long_mode;
    ctx
}

fn text(ctx: &Context, at: u32, wide: bool) -> String {
    if wide {
        ctx.memory.read_wstr(at).to_string_lossy()
    } else {
        ctx.memory.read_str(at)
    }
}

fn check(long_mode: bool, wide: bool, l: &Layout) {
    let mut ctx = process(long_mode);
    let ctx = &mut ctx;
    let me = GetCurrentProcessId(ctx);
    let snap = CreateToolhelp32Snapshot(ctx, 8, 0); // TH32CS_SNAPMODULE
    assert_ne!(snap, u32::MAX);
    let first = |ctx: &mut Context, size: u32| {
        for at in 0..l.size + 16 {
            ctx.memory.write::<u8>(ME + at, FILL);
        }
        ctx.memory.write::<u32>(ME, size);
        set_last_error(0xdead_beef);
        if wide {
            Module32FirstW(ctx, snap, ME)
        } else {
            Module32First(ctx, snap, ME)
        }
    };
    assert!(first(ctx, l.size));
    let pointer = |at: u32| {
        if long_mode {
            ctx.memory.read::<u64>(ME + at)
        } else {
            u64::from(ctx.memory.read::<u32>(ME + at))
        }
    };
    assert_eq!(ctx.memory.read::<u32>(ME), l.size, "dwSize");
    assert_eq!(ctx.memory.read::<u32>(ME + 8), me, "th32ProcessID");
    assert_eq!(pointer(l.base), 0x40_0000, "modBaseAddr");
    let base_size = ctx.memory.read::<u32>(ME + l.base_size);
    assert_eq!(base_size, 0x3000, "modBaseSize");
    assert_eq!(pointer(l.module), 0x40_0000, "hModule");
    assert_eq!(text(ctx, ME + l.name, wide), "wide.exe", "szModule");
    let path = text(ctx, ME + l.path, wide);
    assert!(path.ends_with("\\wide.exe"), "szExePath: {path}");
    assert_eq!(ctx.memory.read::<u8>(ME + l.size), FILL, "past the struct");

    assert!(!first(ctx, l.size - 1), "dwSize one short");
    assert_eq!(last_error(), 122); // ERROR_INSUFFICIENT_BUFFER
}

#[test]
fn a_32_bit_program() {
    in_own_process(concat!(module_path!(), "::a_32_bit_program"), || {
        let mut l = Layout {
            size: 548,
            base: 20,
            base_size: 24,
            module: 28,
            name: 32,
            path: 288,
        };
        check(false, false, &l);
        (l.size, l.path) = (1064, 544);
        check(false, true, &l);
    });
}

#[cfg(feature = "x64")]
const WIDE: Layout = Layout {
    size: 568,
    base: 24,
    base_size: 32,
    module: 40,
    name: 48,
    path: 304,
};

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_program() {
    in_own_process(concat!(module_path!(), "::a_64_bit_program"), || {
        check(true, false, &WIDE);
    });
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_program_w() {
    in_own_process(concat!(module_path!(), "::a_64_bit_program_w"), || {
        let l = Layout {
            size: 1080,
            path: 560,
            ..WIDE
        };
        check(true, true, &l);
    });
}
