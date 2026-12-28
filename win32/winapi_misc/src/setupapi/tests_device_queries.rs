// provenance: clean (the recorded rows of ticket 3625, probes doom30.c and more.c)
use runtime::Context;

use super::*;
use crate::kernel32::last_error;
use crate::recorded3625::{DOOM, MORE, MORE64, row};

const DATA: u32 = 0x1_0000;
const DETAIL: u32 = 0x1_0100;
const SIZE: u32 = 0x1_0800;
const SET: u32 = 1;
const BAD_SET: u32 = 0xffff_ffff;

fn context() -> Context {
    crate::test_util::context_of(0x2_0000)
}

#[test]
fn device_instance_id_errors_as_recorded() {
    let mut ctx = context();
    let data_size = 28;
    for (label, set, data, size) in [
        ("NULL data", SET, 0, data_size),
        ("bad set", BAD_SET, DATA, data_size),
        ("NULL set", 0, DATA, data_size),
        ("cbSize 4", SET, DATA, 4),
    ] {
        ctx.memory.write::<u32>(DATA, size);
        ctx.memory.write::<u32>(SIZE, 7);
        let ok = SetupDiGetDeviceInstanceIdW(&mut ctx, set, data, DETAIL, 100, SIZE);
        let got = format!("{ok}, error {:x}, ", last_error());
        let want = row(DOOM, &format!("SetupDiGetDeviceInstanceIdW {label}"));
        assert!(want.starts_with(&got), "{label}: {got:?} against {want:?}");
        assert_eq!(ctx.memory.read::<u32>(SIZE), 7);
    }
}

#[test]
fn interface_detail_errors_as_recorded() {
    let mut ctx = context();
    ctx.memory.write::<u32>(DATA, 28);
    ctx.memory.write::<u32>(DETAIL, 6);
    for (label, set, data) in [
        ("never enumerated", SET, DATA),
        ("NULL data", SET, 0),
        ("NULL set", 0, DATA),
        ("bad set", BAD_SET, DATA),
    ] {
        ctx.memory.write::<u32>(SIZE, 7);
        let ok = SetupDiGetDeviceInterfaceDetailW(&mut ctx, set, data, 0, 0, SIZE, 0);
        let got = format!(
            "{ok}, error {:x}, size {}",
            last_error(),
            ctx.memory.read::<u32>(SIZE)
        );
        assert_eq!(got, row(MORE, &format!("detail, {label}")), "{label}");
    }
    // The buffer's cbSize and a NULL buffer with a length: the recorded error.
    for (label, detail, detail_size, cb) in [
        ("cbSize 5", DETAIL, 1200, 5),
        ("NULL with a length", 0, 100, 6),
    ] {
        ctx.memory.write::<u32>(DETAIL, cb);
        ctx.memory.write::<u32>(SIZE, 7);
        let ok =
            SetupDiGetDeviceInterfaceDetailW(&mut ctx, SET, DATA, detail, detail_size, SIZE, 0);
        let got = format!(
            "{ok}, error {:x}, size {}",
            last_error(),
            ctx.memory.read::<u32>(SIZE)
        );
        assert_eq!(got, row(MORE, &format!("detail, {label}")), "{label}");
    }
    ctx.memory.write::<u32>(DATA, 4);
    let ok = SetupDiGetDeviceInterfaceDetailW(&mut ctx, SET, DATA, DETAIL, 1200, SIZE, 0);
    let got = format!(
        "{ok}, error {:x}, size {}",
        last_error(),
        ctx.memory.read::<u32>(SIZE)
    );
    assert_eq!(got, row(MORE, "detail, data cbSize 4"));
}

#[cfg(feature = "x64")]
#[test]
fn interface_detail_sizes_of_a_64_bit_caller() {
    let mut ctx = context();
    let call = |ctx: &mut Context, data_size: u32, cb: u32| {
        ctx.memory.write::<u32>(DATA, data_size);
        ctx.memory.write::<u32>(DETAIL, cb);
        let args = [SET.into(), DATA.into(), DETAIL.into(), 1200, SIZE.into(), 0];
        let ok = crate::test_util::call_win64(ctx, SetupDiGetDeviceInterfaceDetailW_win64, &args);
        assert_eq!(ok, 0);
        last_error()
    };
    let recorded = |label: &str| {
        let row = row(MORE64, &format!("detail, {label}"));
        if row.contains("error 6f8") {
            0x6f8
        } else {
            0x57
        }
    };
    assert_eq!(call(&mut ctx, 32, 5), recorded("cbSize 5"));
    // A 32-bit program's sizes are wrong for a 64-bit one.
    assert_eq!(call(&mut ctx, 32, 6), 0x6f8);
    assert_eq!(call(&mut ctx, 28, 8), recorded("data cbSize 4"));
    assert_eq!(call(&mut ctx, 32, 8), recorded("never enumerated"));
}
