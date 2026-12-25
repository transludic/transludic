//! Tests for SystemTimeToFileTime range validation, FileTimeToDosDateTime NULL/range/2s
//! round-up, and QueryIdleProcessorCycleTime(Ex) (A1-08 + A1-34).

use super::*;
use crate::Ptr;
use crate::test_util::context;

const ST: u32 = 0x2000;
const FT: u32 = 0x2100;
const DATE: u32 = 0x2200;
const TIME: u32 = 0x2204;

fn write_st(
    ctx: &mut runtime::Context,
    y: u16,
    m: u16,
    d: u16,
    hh: u16,
    mm: u16,
    ss: u16,
    ms: u16,
) {
    for (i, v) in [y, m, 0, d, hh, mm, ss, ms].iter().enumerate() {
        ctx.memory.write::<u16>(ST + (i as u32) * 2, *v);
    }
}

#[test]
fn system_time_to_file_time_validates_ranges() {
    let mut ctx = context();
    for (y, m, d, hh, mm, ss, ms) in [
        (1600, 12, 31, 23, 59, 59, 999),
        (1980, 0, 1, 0, 0, 0, 0),
        (1980, 13, 1, 0, 0, 0, 0),
        (1999, 2, 29, 0, 0, 0, 0),
        (1980, 1, 1, 24, 0, 0, 0),
        (1980, 1, 1, 0, 60, 0, 0),
        (1980, 1, 1, 0, 0, 60, 0),
        (1980, 1, 1, 0, 0, 0, 1000),
    ] {
        write_st(&mut ctx, y, m, d, hh, mm, ss, ms);
        set_last_error(0xdead_beef);
        assert!(
            !SystemTimeToFileTime(&mut ctx, ST, FT),
            "{y}-{m}-{d} {hh}:{mm}:{ss}.{ms}"
        );
        assert_eq!(last_error(), 87);
    }
    // 2000-02-29 is valid (leap year) and 1601-01-01 is valid (epoch).
    write_st(&mut ctx, 2000, 2, 29, 0, 0, 0, 0);
    assert!(SystemTimeToFileTime(&mut ctx, ST, FT));
    write_st(&mut ctx, 1601, 1, 1, 0, 0, 0, 0);
    assert!(SystemTimeToFileTime(&mut ctx, ST, FT));
    assert_eq!(ctx.memory.read::<u64>(FT), 0);
}

#[test]
fn filetime_to_dos_datetime_validation_and_rounding() {
    let mut ctx = context();
    ctx.memory.write::<u64>(FT, 0);
    // NULL out-pointers fail with ERROR_INVALID_PARAMETER.
    for (d, t) in [(0, 0), (DATE, 0), (0, TIME)] {
        set_last_error(0xdead_beef);
        assert!(!FileTimeToDosDateTime(
            &mut ctx,
            Ptr::new(FT),
            Ptr::new(d),
            Ptr::new(t)
        ));
        assert_eq!(last_error(), 87);
    }
    // Pre-1980 fails with ERROR_INVALID_PARAMETER.
    set_last_error(0xdead_beef);
    assert!(!FileTimeToDosDateTime(
        &mut ctx,
        Ptr::new(FT),
        Ptr::new(DATE),
        Ptr::new(TIME)
    ));
    assert_eq!(last_error(), 87);

    // 2000-01-01 10:20:22.001 rounds up to 10:20:24 (sec field 12).
    write_st(&mut ctx, 2000, 1, 1, 10, 20, 22, 1);
    assert!(SystemTimeToFileTime(&mut ctx, ST, FT));
    assert!(FileTimeToDosDateTime(
        &mut ctx,
        Ptr::new(FT),
        Ptr::new(DATE),
        Ptr::new(TIME)
    ));
    let t = ctx.memory.read::<u16>(TIME);
    assert_eq!((t >> 5) & 0x3f, 20);
    assert_eq!(t & 0x1f, 12);

    // 2000-01-01 10:20:59.000 rounds up to 10:21:00.
    write_st(&mut ctx, 2000, 1, 1, 10, 20, 59, 0);
    assert!(SystemTimeToFileTime(&mut ctx, ST, FT));
    assert!(FileTimeToDosDateTime(
        &mut ctx,
        Ptr::new(FT),
        Ptr::new(DATE),
        Ptr::new(TIME)
    ));
    let t = ctx.memory.read::<u16>(TIME);
    assert_eq!((t >> 5) & 0x3f, 21);
    assert_eq!(t & 0x1f, 0);

    // 2000-01-01 10:20:22.000 stays 10:20:22 (sec field 11).
    write_st(&mut ctx, 2000, 1, 1, 10, 20, 22, 0);
    assert!(SystemTimeToFileTime(&mut ctx, ST, FT));
    assert!(FileTimeToDosDateTime(
        &mut ctx,
        Ptr::new(FT),
        Ptr::new(DATE),
        Ptr::new(TIME)
    ));
    assert_eq!(ctx.memory.read::<u16>(TIME) & 0x1f, 11);
}

#[test]
fn query_idle_processor_cycle_time_behaviour() {
    let mut ctx = context();
    let len_ptr = 0x2400;
    let buf_ptr = 0x2500;
    let expected = super::extra::NUMBER_OF_PROCESSORS * 8;

    // size == 0, buf == NULL -> fills required size, preserves LastError.
    ctx.memory.write::<u32>(len_ptr, 0);
    set_last_error(0xdead_beef);
    assert!(QueryIdleProcessorCycleTime(&mut ctx, len_ptr, 0));
    assert_eq!(last_error(), 0xdead_beef);
    assert_eq!(ctx.memory.read::<u32>(len_ptr), expected);

    // size == 4, buf == NULL -> leaves size == 4, returns TRUE.
    ctx.memory.write::<u32>(len_ptr, 4);
    set_last_error(0xdead_beef);
    assert!(QueryIdleProcessorCycleTime(&mut ctx, len_ptr, 0));
    assert_eq!(last_error(), 0xdead_beef);
    assert_eq!(ctx.memory.read::<u32>(len_ptr), 4);

    // size == 64, buf != NULL -> writes cycles and sets size = expected.
    ctx.memory.write::<u32>(len_ptr, 64);
    set_last_error(0xdead_beef);
    assert!(QueryIdleProcessorCycleTimeEx(&mut ctx, 0, len_ptr, buf_ptr));
    assert_eq!(last_error(), 0xdead_beef);
    assert_eq!(ctx.memory.read::<u32>(len_ptr), expected);
}
