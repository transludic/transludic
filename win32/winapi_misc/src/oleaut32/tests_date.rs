//! Unit tests for oleaut32 variant date/time conversions (`VarUdateFromDate`, `VarDateFromUdate`,
//! `SystemTimeToVariantTime`, `VariantTimeToSystemTime`, `DosDateTimeToVariantTime`,
//! `VariantTimeToDosDateTime`).

use super::*;
use crate::test_util::context;

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const VAR_TIMEVALUEONLY: u32 = 0x0001;
const VAR_DATEVALUEONLY: u32 = 0x0002;

fn eq_double(a: f64, b: f64) -> bool {
    (a - b).abs() / (1.0 + a.abs() + b.abs()) < 1e-12
}

fn write_st(
    ctx: &mut Context,
    addr: u32,
    y: u16,
    m: u16,
    dow: u16,
    d: u16,
    h: u16,
    mn: u16,
    s: u16,
    ms: u16,
) {
    let fields = [y, m, dow, d, h, mn, s, ms];
    for (i, v) in fields.into_iter().enumerate() {
        ctx.memory
            .write::<u16>(addr.wrapping_add((i * 2) as u32), v);
    }
}

fn read_udate_fields(ctx: &Context, addr: u32) -> (u16, u16, u16, u16, u16, u16, u16, u16, u16) {
    let r = |i: u32| ctx.memory.read::<u16>(addr.wrapping_add(i * 2));
    (r(0), r(1), r(2), r(3), r(4), r(5), r(6), r(7), r(8))
}

#[test]
fn var_udate_and_date_roundtrip() {
    let mut ctx = context();
    let ud_addr = 0x2000u32;
    let out_addr = 0x2040u32;

    // 1 Jan 1980, epoch 30 Dec 1899, min 1 Jan 100, max 31 Dec 9999.
    assert_eq!(VarUdateFromDate(&mut ctx, 29221.0, 0, ud_addr), S_OK);
    assert_eq!(
        read_udate_fields(&ctx, ud_addr),
        (1980, 1, 2, 1, 0, 0, 0, 0, 1)
    );

    assert_eq!(VarUdateFromDate(&mut ctx, 0.0, 0, ud_addr), S_OK);
    assert_eq!(
        read_udate_fields(&ctx, ud_addr),
        (1899, 12, 6, 30, 0, 0, 0, 0, 364)
    );

    assert_eq!(VarUdateFromDate(&mut ctx, -657_434.0, 0, ud_addr), S_OK);
    assert_eq!(
        read_udate_fields(&ctx, ud_addr),
        (100, 1, 5, 1, 0, 0, 0, 0, 1)
    );

    assert_eq!(VarUdateFromDate(&mut ctx, 2_958_465.0, 0, ud_addr), S_OK);
    assert_eq!(
        read_udate_fields(&ctx, ud_addr),
        (9999, 12, 5, 31, 0, 0, 0, 0, 365)
    );

    // Pre-epoch negative date with time component (-5.25 -> 25 Dec 1899 06:00:00).
    assert_eq!(VarUdateFromDate(&mut ctx, -5.25, 0, ud_addr), S_OK);
    assert_eq!(
        read_udate_fields(&ctx, ud_addr),
        (1899, 12, 1, 25, 6, 0, 0, 0, 359)
    );
    assert_eq!(VarDateFromUdate(&mut ctx, ud_addr, 0, out_addr), S_OK);
    assert!(eq_double(ctx.memory.read::<f64>(out_addr), -5.25));

    // Flags: VAR_TIMEVALUEONLY and VAR_DATEVALUEONLY.
    assert_eq!(
        VarDateFromUdate(&mut ctx, ud_addr, VAR_TIMEVALUEONLY, out_addr),
        S_OK
    );
    assert!(eq_double(ctx.memory.read::<f64>(out_addr), 0.25));
    assert_eq!(
        VarDateFromUdate(&mut ctx, ud_addr, VAR_DATEVALUEONLY, out_addr),
        S_OK
    );
    assert!(eq_double(ctx.memory.read::<f64>(out_addr), -5.0));

    // Out-of-range dates and NaN fail with E_INVALIDARG.
    assert_eq!(
        VarUdateFromDate(&mut ctx, -657_435.0, 0, ud_addr),
        E_INVALIDARG
    );
    assert_eq!(
        VarUdateFromDate(&mut ctx, 2_958_466.0, 0, ud_addr),
        E_INVALIDARG
    );
    assert_eq!(
        VarUdateFromDate(&mut ctx, f64::NAN, 0, ud_addr),
        E_INVALIDARG
    );

    // Rolled month/day/year (e.g. 0/1/1980 -> 31/12/1979 = 29220.0; 1/13/1980 -> 29587.0).
    write_st(&mut ctx, ud_addr, 1980, 1, 0, 0, 0, 0, 0, 0);
    ctx.memory.write::<u16>(ud_addr + 16, 0);
    assert_eq!(VarDateFromUdate(&mut ctx, ud_addr, 0, out_addr), S_OK);
    assert!(eq_double(ctx.memory.read::<f64>(out_addr), 29220.0));

    write_st(&mut ctx, ud_addr, 1980, 13, 0, 1, 0, 0, 0, 0);
    assert_eq!(VarDateFromUdate(&mut ctx, ud_addr, 0, out_addr), S_OK);
    assert!(eq_double(ctx.memory.read::<f64>(out_addr), 29587.0));
}

#[test]
fn system_time_and_dos_datetime_conversions() {
    let mut ctx = context();
    let st_addr = 0x2100u32;
    let dt_addr = 0x2140u32;
    let dos_d_addr = 0x2160u32;
    let dos_t_addr = 0x2164u32;

    // SystemTimeToVariantTime / VariantTimeToSystemTime.
    write_st(&mut ctx, st_addr, 1980, 1, 0, 1, 0, 0, 0, 0);
    assert_eq!(SystemTimeToVariantTime(&mut ctx, st_addr, dt_addr), 1);
    assert!(eq_double(ctx.memory.read::<f64>(dt_addr), 29221.0));

    // Y2K cutoff: 0..=49 -> 2000..=2049, 50..=99 -> 1950..=1999.
    write_st(&mut ctx, st_addr, 49, 1, 0, 1, 0, 0, 0, 0);
    assert_eq!(SystemTimeToVariantTime(&mut ctx, st_addr, dt_addr), 1);
    assert!(eq_double(ctx.memory.read::<f64>(dt_addr), 54424.0));
    write_st(&mut ctx, st_addr, 50, 1, 0, 1, 0, 0, 0, 0);
    assert_eq!(SystemTimeToVariantTime(&mut ctx, st_addr, dt_addr), 1);
    assert!(eq_double(ctx.memory.read::<f64>(dt_addr), 18264.0));

    // Invalid month/day/year -> FALSE.
    write_st(&mut ctx, st_addr, 1980, 13, 0, 1, 0, 0, 0, 0);
    assert_eq!(SystemTimeToVariantTime(&mut ctx, st_addr, dt_addr), 0);
    write_st(&mut ctx, st_addr, 1980, 1, 0, 32, 0, 0, 0, 0);
    assert_eq!(SystemTimeToVariantTime(&mut ctx, st_addr, dt_addr), 0);
    write_st(&mut ctx, st_addr, (-1i16) as u16, 1, 0, 1, 0, 0, 0, 0);
    assert_eq!(SystemTimeToVariantTime(&mut ctx, st_addr, dt_addr), 0);

    // Max date rounding check (2958465.999999 -> 31 Dec 9999 23:59:59).
    assert_eq!(
        VariantTimeToSystemTime(&mut ctx, 2_958_465.999999, st_addr),
        1
    );
    assert_eq!(ctx.memory.read::<u16>(st_addr), 9999);
    assert_eq!(ctx.memory.read::<u16>(st_addr + 2), 12);
    assert_eq!(ctx.memory.read::<u16>(st_addr + 6), 31);
    assert_eq!(ctx.memory.read::<u16>(st_addr + 8), 23);
    assert_eq!(ctx.memory.read::<u16>(st_addr + 10), 59);
    assert_eq!(ctx.memory.read::<u16>(st_addr + 12), 59);

    // M21: single rounding of seconds — 0.4996s rounds down to 0s (not double-rounded to 500ms -> 1s),
    // while 0.5004s rounds up to 1s.
    assert_eq!(
        VariantTimeToSystemTime(&mut ctx, 1.0 + 0.4996 / 86_400.0, st_addr),
        1
    );
    assert_eq!(ctx.memory.read::<u16>(st_addr + 8), 0);
    assert_eq!(ctx.memory.read::<u16>(st_addr + 10), 0);
    assert_eq!(ctx.memory.read::<u16>(st_addr + 12), 0);
    assert_eq!(
        VariantTimeToSystemTime(&mut ctx, 1.0 + 0.5004 / 86_400.0, st_addr),
        1
    );
    assert_eq!(ctx.memory.read::<u16>(st_addr + 8), 0);
    assert_eq!(ctx.memory.read::<u16>(st_addr + 10), 0);
    assert_eq!(ctx.memory.read::<u16>(st_addr + 12), 1);

    // X7: exact half-seconds near day 45000 round up to the next whole second (matching Wine's
    // 1e-11 day epsilon compensation in VarUdateFromDate).
    for s in 0u32..500 {
        let dt = 45_000.0 + (f64::from(s) + 0.5) / 86_400.0;
        assert_eq!(VariantTimeToSystemTime(&mut ctx, dt, st_addr), 1);
        let h = u32::from(ctx.memory.read::<u16>(st_addr + 8));
        let m = u32::from(ctx.memory.read::<u16>(st_addr + 10));
        let sec = u32::from(ctx.memory.read::<u16>(st_addr + 12));
        let got = h * 3_600 + m * 60 + sec;
        assert_eq!(got, s + 1, "day 45000 + ({s} + 0.5)/86400");
    }

    // DosDateTimeToVariantTime / VariantTimeToDosDateTime.
    let mk_dos_date =
        |d: u16, m: u16, y: u16| (d & 0x1f) | ((m & 0xf) << 5) | (((y - 1980) & 0x7f) << 9);
    let mk_dos_time =
        |h: u16, mn: u16, s: u16| ((s >> 1) & 0x1f) | ((mn & 0x3f) << 5) | ((h & 0x1f) << 11);

    let d1980 = mk_dos_date(1, 1, 1980);
    let t0 = mk_dos_time(0, 0, 0);
    assert_eq!(DosDateTimeToVariantTime(&mut ctx, d1980, t0, dt_addr), 1);
    assert!(eq_double(ctx.memory.read::<f64>(dt_addr), 29221.0));

    // Invalid DOS fields -> FALSE.
    assert_eq!(
        DosDateTimeToVariantTime(&mut ctx, mk_dos_date(1, 13, 1980), t0, dt_addr),
        0
    );
    assert_eq!(
        DosDateTimeToVariantTime(&mut ctx, d1980, mk_dos_time(24, 0, 0), dt_addr),
        0
    );

    // Round-trip VariantTimeToDosDateTime and out-of-range checks.
    assert_eq!(
        VariantTimeToDosDateTime(&mut ctx, 29221.0, dos_d_addr, dos_t_addr),
        1
    );
    assert_eq!(ctx.memory.read::<u16>(dos_d_addr), d1980);
    assert_eq!(ctx.memory.read::<u16>(dos_t_addr), t0);
    assert_eq!(
        VariantTimeToDosDateTime(&mut ctx, 29220.0, dos_d_addr, dos_t_addr),
        0
    );
    assert_eq!(
        VariantTimeToDosDateTime(&mut ctx, 73415.0, dos_d_addr, dos_t_addr),
        0
    );
}
