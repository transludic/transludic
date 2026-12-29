// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
use runtime::Context;

use super::*;
use crate::recorded3625::{DOOM, row};
use crate::test_util::in_own_process;

const OUT: u32 = 0x1_0000;
const NAME: u32 = 0x1_0100;

fn process() -> Context {
    let ctx = crate::test_util::context_of(0x4_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x1_0000);
    ctx
}

/// The BSTR at `at` and its length in characters.
fn bstr(ctx: &Context, at: u32) -> (String, u32) {
    let len = ctx.memory.read::<u32>(at - 4) / 2;
    let units: Vec<u16> = (0..len)
        .map(|i| ctx.memory.read::<u16>(at + 2 * i))
        .collect();
    (String::from_utf16_lossy(&units), len)
}

#[test]
fn var_bstr_from_date_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::var_bstr_from_date_as_recorded"),
        || {
            let mut ctx = process();
            let dates = [
                0.0,
                0.25,
                0.5,
                1.0,
                2.5,
                -1.0,
                -1.25,
                25569.0,
                36526.75,
                36526.0,
                2958465.999,
                2958466.0,
                -657434.0,
                -657435.0,
                37257.123456,
                36585.0,
            ];
            for (i, date) in dates.into_iter().enumerate() {
                for flags in [0u32, 1, 2, 3, 0x8000_0000, 0x40] {
                    ctx.memory.write::<u32>(OUT, 1);
                    let hr = VarBstrFromDate(&mut ctx, date, 0x409, flags, OUT);
                    let (text, len) = if hr == 0 {
                        let at = ctx.memory.read::<u32>(OUT);
                        bstr(&ctx, at)
                    } else {
                        ("-".into(), 0)
                    };
                    let label = format!("VarBstrFromDate row {i} flags {flags:x}");
                    let got = format!("{hr:x} \"{text}\" len {len}");
                    assert_eq!(got, row(DOOM, &label), "{label}");
                }
            }
            for (label, lcid) in [("German", 0x407), ("LCID 0", 0)] {
                let hr = VarBstrFromDate(&mut ctx, 36526.75, lcid, 0, OUT);
                let at = ctx.memory.read::<u32>(OUT);
                let got = format!("{hr:x} \"{}\"", bstr(&ctx, at).0);
                assert_eq!(got, row(DOOM, &format!("VarBstrFromDate {label}")));
            }
            let hr = VarBstrFromDate(&mut ctx, 1.0, 0x409, 0, 0);
            assert_eq!(format!("{hr:x}"), row(DOOM, "VarBstrFromDate NULL"));
        },
    );
}

#[test]
fn load_type_lib_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::load_type_lib_as_recorded"),
        || {
            let mut ctx = process();
            let name: Vec<u8> = "nosuch.tlb\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, NAME, &name);
            ctx.memory.write::<u32>(OUT, 1);
            let hr = LoadTypeLib(&mut ctx, NAME, OUT);
            let t = ctx.memory.read::<u32>(OUT);
            let got = format!(
                "{hr:x}, *t NULL {}, unchanged {}",
                u32::from(t == 0),
                u32::from(t == 1)
            );
            assert_eq!(got, row(DOOM, "LoadTypeLib nosuch.tlb"));
            let hr = LoadTypeLib(&mut ctx, 0, OUT);
            assert_eq!(format!("{hr:x}"), row(DOOM, "LoadTypeLib NULL name"));
            let hr = LoadTypeLib(&mut ctx, NAME, 0);
            assert_eq!(format!("{hr:x}"), row(DOOM, "LoadTypeLib NULL result"));
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn oleaut32_out_pointers_of_a_64_bit_caller() {
    in_own_process(
        concat!(module_path!(), "::oleaut32_out_pointers_of_a_64_bit_caller"),
        || {
            let mut ctx = process();
            ctx.memory.write::<u64>(OUT, 0xcccc_cccc_cccc_cccc);
            let hr = crate::test_util::call_win64(
                &mut ctx,
                LoadTypeLib_win64,
                &[NAME.into(), OUT.into()],
            );
            assert_eq!(hr, u64::from(0x8002_9c4au32));
            assert_eq!(ctx.memory.read::<u64>(OUT), 0);
        },
    );
}
