// SPDX-License-Identifier: Apache-2.0
//! Every place that reports the processor's speed reports the rate rdtsc counts at
//! (cpu_info::mhz): programs turn rdtsc's ticks into time with it. The registry's ~MHz,
//! powrprof's MaxMhz, CurrentMhz and MhzLimit (PROCESSOR_POWER_INFORMATION,
//! learn.microsoft.com/en-us/windows/win32/power/processor-power-information-str), and
//! DxDiag_SystemInfo's szProcessorEnglish, "... (N CPUs), ~NMHz" (dlls/dxdiagn/tests/container.c
//! test_DxDiag_SystemInfo names the property).

use super::*;
use crate::cpu_info::mhz;
use crate::dxdiagn::{IDxDiagContainer, IDxDiagProvider};
use crate::test_util::{context, in_own_process};

fn wide(ctx: &mut Context, at: u32, s: &str) -> u32 {
    let b: Vec<u8> = s
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, at, &b);
    at
}

fn registry_mhz(ctx: &mut Context) -> u32 {
    let (name, out, ty, size, data) = (0x2000, 0x2100, 0x2104, 0x2108, 0x2110);
    crate::guest::write_bytes(
        &mut ctx.memory,
        name,
        b"HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0\0",
    );
    assert_eq!(
        crate::advapi32::RegOpenKeyExA(ctx, 0x8000_0002, name, 0, 0x2_0019, out),
        0
    );
    let key = ctx.memory.read::<u32>(out);
    crate::guest::write_bytes(&mut ctx.memory, name, b"~MHz\0");
    ctx.memory.write::<u32>(size, 4);
    assert_eq!(
        crate::advapi32::RegQueryValueExA(ctx, key, name, 0, ty, data, size),
        0
    );
    ctx.memory.read::<u32>(data)
}

fn dxdiag_processor(ctx: &mut Context) -> String {
    for (i, m) in IDxDiagProvider::EXPORTS
        .iter()
        .chain(IDxDiagContainer::EXPORTS)
        .enumerate()
    {
        crate::kernel32::register_export("dxdiagn", m, 0x100u32.wrapping_add(i as u32));
    }
    let (riid, out, params, name, var) = (0x2200, 0x2210, 0x2220, 0x2300, 0x2400);
    // IID_IDxDiagProvider (include/dxdiag.h): {9C6B4CB0-23F8-49CC-A3ED-45A55000A6D2}.
    crate::guest::write_bytes(
        &mut ctx.memory,
        riid,
        &[
            0xb0, 0x4c, 0x6b, 0x9c, 0xf8, 0x23, 0xcc, 0x49, 0xa3, 0xed, 0x45, 0xa5, 0x50, 0x00,
            0xa6, 0xd2,
        ],
    );
    let created = crate::dxdiagn::create(ctx, riid);
    assert!(created.is_ok(), "{created:?}");
    let provider = created.unwrap_or_default();
    // DXDIAG_INIT_PARAMS: its size, DXDIAG_DX9_SDK_VERSION.
    ctx.memory.write::<[u32; 4]>(params, [16, 111, 0, 0]);
    assert_eq!(IDxDiagProvider::Initialize(ctx, provider, params), 0);
    assert_eq!(IDxDiagProvider::GetRootContainer(ctx, provider, out), 0);
    let root = ctx.memory.read::<u32>(out);
    let path = wide(ctx, name, "DxDiag_SystemInfo");
    assert_eq!(IDxDiagContainer::GetChildContainer(ctx, root, path, out), 0);
    let system = ctx.memory.read::<u32>(out);
    let prop = wide(ctx, name, "szProcessorEnglish");
    assert_eq!(IDxDiagContainer::GetProp(ctx, system, prop, var), 0);
    // VT_BSTR.
    assert_eq!(ctx.memory.read::<u16>(var), 8);
    let bstr = ctx.memory.read::<u32>(var + 8);
    ctx.memory.read_wstr(bstr).to_string_lossy()
}

fn every_place_says(speed: u32) {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    assert_eq!(mhz(), speed);
    assert_eq!(registry_mhz(&mut ctx), speed);
    // ProcessorInformation: Number, MaxMhz, CurrentMhz, MhzLimit, two idle states.
    assert_eq!(CallNtPowerInformation(&mut ctx, 11, 0, 0, 0x3000, 24), 0);
    assert_eq!(
        ctx.memory.read::<[u32; 6]>(0x3000),
        [0, speed, speed, speed, 0, 0]
    );
    let cpu = dxdiag_processor(&mut ctx);
    assert!(cpu.ends_with(&format!(", ~{speed}MHz")), "{cpu}");
}

/// No program given: 1000 MHz.
#[test]
fn one_speed_everywhere() {
    in_own_process(concat!(module_path!(), "::one_speed_everywhere"), || {
        every_place_says(1000);
    });
}

/// rdtsc's rate as a program of 2003 sets it: every place follows.
#[test]
fn every_place_follows_the_rate() {
    in_own_process(
        concat!(module_path!(), "::every_place_follows_the_rate"),
        || {
            runtime::set_tsc_mhz(3000);
            every_place_says(3000);
        },
    );
}
