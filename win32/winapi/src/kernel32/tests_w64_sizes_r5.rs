//! Which of two reasons a refused allocation, protection or view names. The expected answers are
//! read from the recordings testdata/sizes_last.wine.txt and sizes_last.w64.wine.txt.

use super::*;
use crate::test_util::{context_with, in_own_process};
use crate::{HANDLE, Ptr};
use runtime::Context;

const UNTOUCHED: u32 = 0xdead_beef;
const OUT: u32 = 0x4000;
const OFFSET: u32 = 0x4100;
const BASE: u32 = 0x4200;
const VIEW: u32 = 0x4300;
const ROWS: &str = include_str!("testdata/sizes_last.wine.txt");
const PROTECTED: [u32; 5] = [0x1000, 0x3000, 0x3001, 0x4000, 0x10_0000];

fn row<'a>(rows: &'a str, label: &str) -> &'a str {
    let found = rows
        .lines()
        .find_map(|l| l.strip_prefix(label)?.strip_prefix(": "));
    assert!(found.is_some(), "no row {label}");
    found.unwrap_or_default()
}

fn answer(ctx: &mut Context, made: bool) -> String {
    format!("{}, last error {:x}", u32::from(made), GetLastError(ctx))
}

fn process() -> Context {
    const SIZE: usize = 0x80_0000;
    let ctx = context_with(SIZE);
    crate::kernel32::init_state(0x40_0000, 0..0);
    let mut m = crate::kernel32::mappings();
    m.set_limit(SIZE);
    assert!(m.reserve_at("null".into(), 0, 0x10000));
    drop(m);
    ctx
}

#[test]
fn protecting_past_the_end_of_a_reservation() {
    in_own_process(
        concat!(module_path!(), "::protecting_past_the_end_of_a_reservation"),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let p = VirtualAlloc(ctx, Ptr::new(0), 0x3000, 0x2000, 4);
            assert_ne!(p, 0);
            for (what, protection) in [
                ("a reservation of 0x3000", 2),
                ("a reservation with its first page committed", 4),
            ] {
                for size in PROTECTED {
                    let label = format!("VirtualProtect of {what}, {size:#x} bytes");
                    SetLastError(ctx, UNTOUCHED);
                    let made = VirtualProtect(ctx, p, size, protection, OUT);
                    assert_eq!(answer(ctx, made), row(ROWS, &label), "{label}");
                }
                assert_eq!(VirtualAlloc(ctx, Ptr::new(p), 0x1000, 0x1000, 4), p);
            }
        },
    );
}

#[test]
fn a_misaligned_offset_comes_before_the_protection() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_misaligned_offset_comes_before_the_protection"
        ),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let anonymous = HANDLE::from_raw(u32::MAX);
            let section = CreateFileMappingA(ctx, anonymous, 0, 4, 0, 0x2_0000, 0);
            assert!(!section.is_null());
            for (of, handle) in [
                ("", section),
                (" of a bad handle", HANDLE::from_raw(0x1234)),
            ] {
                for offset in [0u32, 0x100] {
                    for protection in [4u32, 0x77, 0] {
                        ctx.memory.write::<u64>(OFFSET, offset.into());
                        ctx.memory.write::<u32>(BASE, 0);
                        ctx.memory.write::<u32>(VIEW, 0x1000);
                        let status = crate::ntdll::NtMapViewOfSection(
                            ctx, handle, anonymous, BASE, 0, 0, OFFSET, VIEW, 1, 0, protection,
                        );
                        let label = format!(
                            "NtMapViewOfSection{of} at offset 0x{offset:x}, protection 0x{protection:x}"
                        );
                        assert_eq!(format!("{status:x}"), row(ROWS, &label), "{label}");
                    }
                }
            }
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn a_huge_allocation_names_its_other_mistake() {
    use crate::test_util::call_win64;
    const ROWS_64: &str = include_str!("testdata/sizes_last.w64.wine.txt");
    const BIG: [u64; 4] = [
        0x7fff_fffe_0000,
        0x1_0000_0010,
        0x7fff_0000_0000_0010,
        u64::MAX,
    ];
    in_own_process(
        concat!(
            module_path!(),
            "::a_huge_allocation_names_its_other_mistake"
        ),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            // Not the lowest free address: 0x10000 + 0x7ffffffe0000 is exactly the end of the
            // address space, and the recording's block was higher.
            let p = VirtualAlloc(ctx, Ptr::new(0x20_0000), 0x3000, 0x2000, 4);
            assert_eq!(p, 0x20_0000);
            let mut check = |at: u32, size: u64, kind: u32, label: String| {
                SetLastError(ctx, UNTOUCHED);
                let args = [u64::from(at), size, u64::from(kind), 4];
                let made = call_win64(ctx, VirtualAlloc_win64, &args) != 0;
                assert_eq!(answer(ctx, made), row(ROWS_64, &label), "{label}");
            };
            for size in BIG {
                for kind in [0u32, 0x10, 0x4000, 0x8000] {
                    let label = format!("VirtualAlloc of {size:#x}, type {kind:#x}");
                    check(0, size, kind, label);
                }
                let label = format!("VirtualAlloc of {size:#x}, commit in a reservation");
                check(p, size, 0x1000, label);
                let label = format!("VirtualAlloc of {size:#x}, type 0 in a reservation");
                check(p, size, 0, label);
            }
        },
    );
}
