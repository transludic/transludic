// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// CANNED_MHZ, power_capabilities, levels restate Wine's test data (found by the provenance review,
// issue 628 follow-up); the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/ntdll/unix/system.c:
//   Copyright 1996-1998 Marcus Meissner
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! powrprof.dll: CallNtPowerInformation, which forwards to ntdll's NtPowerInformation. The
//! answers are Wine's on a desktop without a battery whose CPU speed it can't read (a browser
//! exposes neither): Wine's canned 1000 MHz processor and its XP-desktop power capabilities.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

const STATUS_SUCCESS: u32 = 0;
const STATUS_NOT_IMPLEMENTED: u32 = 0xc000_0002;
const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
const STATUS_BUFFER_TOO_SMALL: u32 = 0xc000_0023;

// POWER_INFORMATION_LEVEL (Wine: include/winnt.h).
const SYSTEM_POWER_CAPABILITIES: u32 = 4;
const SYSTEM_BATTERY_STATE: u32 = 5;
const PROCESSOR_INFORMATION: u32 = 11;
const SYSTEM_EXECUTION_STATE: u32 = 16;

const SIZEOF_POWER_CAPABILITIES: u32 = 76;
const SIZEOF_BATTERY_STATE: u32 = 32;
const SIZEOF_PROCESSOR_POWER_INFORMATION: u32 = 24;
const ES_USER_PRESENT: u32 = 4;
// provenance: wine-data dlls/ntdll/unix/system.c NtPowerInformation ProcessorInformation (line 4704, cannedMHz; case at 4702) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine's `cannedMHz`, when it can read no frequency.
const CANNED_MHZ: u32 = 1000;
/// The processors kernel32's GetSystemInfo reports.
const CPU_COUNT: u32 = 1;

// provenance: wine-data dlls/ntdll/unix/system.c NtPowerInformation SystemPowerCapabilities (lines 4645-4683) (LGPL-2.1-or-later)
/// The bytes of SYSTEM_POWER_CAPABILITIES as Wine fills it (offsets per include/winnt.h; the
/// spare fields, which Wine leaves as they were, zero).
fn power_capabilities() -> [u8; SIZEOF_POWER_CAPABILITIES as usize] {
    let mut c = [0u8; SIZEOF_POWER_CAPABILITIES as usize];
    // PowerButtonPresent, SystemS1, SystemS4, SystemS5, HiberFilePresent, FullWake.
    for i in [0, 3, 6, 7, 8, 9] {
        if let Some(b) = c.get_mut(i) {
            *b = 1;
        }
    }
    let mut put = |at: usize, v: &[u8]| {
        for (d, s) in c.iter_mut().skip(at).zip(v) {
            *d = *s;
        }
    };
    put(15, &[100, 100]); // ProcessorMinThrottle, ProcessorMaxThrottle
    put(21, &[1]); // DiskSpinDown
    put(64, &2u32.to_le_bytes()); // RtcWake = PowerSystemSleeping1
    c
}

/// CallNtPowerInformation: NtPowerInformation's answer for `InformationLevel`.
// Wine: dlls/powrprof/powrprof.c CallNtPowerInformation -> dlls/ntdll/unix/system.c
// NtPowerInformation (SystemPowerCapabilities: the XP-desktop values, STATUS_BUFFER_TOO_SMALL
// below its size; SystemBatteryState: zeroed, AcOnLine TRUE with no battery found;
// SystemExecutionState: ES_USER_PRESENT, an input buffer STATUS_INVALID_PARAMETER;
// ProcessorInformation: one PROCESSOR_POWER_INFORMATION per CPU, cannedMHz when no frequency
// can be read, no output or size 0 STATUS_INVALID_PARAMETER, room for fewer CPUs
// STATUS_BUFFER_TOO_SMALL; any other level STATUS_NOT_IMPLEMENTED)
#[win32_derive::dllexport]
pub fn CallNtPowerInformation(
    ctx: &mut Context,
    InformationLevel: u32,
    lpInputBuffer: u32,
    nInputBufferSize: u32,
    lpOutputBuffer: u32,
    nOutputBufferSize: u32,
) -> u32 /* NTSTATUS */ {
    let mut write = |bytes: &[u8]| {
        if crate::guest::write_bytes(&mut ctx.memory, lpOutputBuffer, bytes) {
            STATUS_SUCCESS
        } else {
            STATUS_INVALID_PARAMETER // (Windows would fault on an unmapped buffer)
        }
    };
    match InformationLevel {
        SYSTEM_POWER_CAPABILITIES => {
            if nOutputBufferSize < SIZEOF_POWER_CAPABILITIES {
                return STATUS_BUFFER_TOO_SMALL;
            }
            write(&power_capabilities())
        }
        SYSTEM_BATTERY_STATE => {
            if nOutputBufferSize < SIZEOF_BATTERY_STATE {
                return STATUS_BUFFER_TOO_SMALL;
            }
            crate::faked::faked!(
                "powrprof",
                "CallNtPowerInformation(SystemBatteryState): no battery, on AC (Wine's answer when it finds none; the browser's Battery API isn't read)"
            );
            let mut state = [0u8; SIZEOF_BATTERY_STATE as usize];
            state[0] = 1; // AcOnLine
            write(&state)
        }
        SYSTEM_EXECUTION_STATE => {
            if lpInputBuffer != 0 {
                return STATUS_INVALID_PARAMETER;
            }
            write(&ES_USER_PRESENT.to_le_bytes())
        }
        PROCESSOR_INFORMATION => {
            if lpOutputBuffer == 0 || nOutputBufferSize == 0 {
                return STATUS_INVALID_PARAMETER;
            }
            if nOutputBufferSize.checked_div(SIZEOF_PROCESSOR_POWER_INFORMATION) < Some(CPU_COUNT) {
                return STATUS_BUFFER_TOO_SMALL;
            }
            crate::faked::faked!(
                "powrprof",
                "CallNtPowerInformation(ProcessorInformation): 1000 MHz (Wine's cannedMHz when it can't read the CPU's speed; a browser can't)"
            );
            let mut info = Vec::new();
            for cpu in 0..CPU_COUNT {
                // Number, MaxMhz, CurrentMhz, MhzLimit, MaxIdleState, CurrentIdleState.
                for v in [cpu, CANNED_MHZ, CANNED_MHZ, CANNED_MHZ, 0, 0] {
                    info.extend_from_slice(&v.to_le_bytes());
                }
            }
            write(&info)
        }
        _ => {
            log::warn!(
                "CallNtPowerInformation({InformationLevel}, {lpInputBuffer:#x}, \
                 {nInputBufferSize:#x}, ..): STATUS_NOT_IMPLEMENTED, as Wine"
            );
            STATUS_NOT_IMPLEMENTED
        }
    }
}

/// GetActivePwrScheme, ReadProcessorPwrScheme, SetActivePwrScheme, WriteProcessorPwrScheme:
/// no power schemes (there is no power-policy store): FALSE with Wine's errors,
/// ERROR_FILE_NOT_FOUND for the three that read or select a scheme and
/// ERROR_CALL_NOT_IMPLEMENTED for writing one. Windows has schemes: logged through faked.rs.
// Wine: dlls/powrprof/powrprof.c GetActivePwrScheme, ReadProcessorPwrScheme,
// SetActivePwrScheme (FIXME stubs: SetLastError(ERROR_FILE_NOT_FOUND), FALSE) and
// WriteProcessorPwrScheme (ERROR_CALL_NOT_IMPLEMENTED, FALSE)
fn no_scheme(error: u32) -> bool {
    crate::kernel32::set_last_error(error);
    false
}

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;

#[win32_derive::dllexport]
pub fn GetActivePwrScheme(_ctx: &mut Context, puiID: u32) -> bool {
    let _ = puiID;
    crate::faked::faked!(kind: "differs", "powrprof", "GetActivePwrScheme: no power schemes (FALSE, ERROR_FILE_NOT_FOUND, as Wine)");
    no_scheme(ERROR_FILE_NOT_FOUND)
}

#[win32_derive::dllexport]
pub fn ReadProcessorPwrScheme(
    _ctx: &mut Context,
    uiID: u32,
    pMachineProcessorPowerPolicy: u32,
) -> bool {
    let _ = (uiID, pMachineProcessorPowerPolicy);
    crate::faked::faked!(kind: "differs", "powrprof", "ReadProcessorPwrScheme: no power schemes (FALSE, ERROR_FILE_NOT_FOUND, as Wine)");
    no_scheme(ERROR_FILE_NOT_FOUND)
}

#[win32_derive::dllexport]
pub fn SetActivePwrScheme(
    _ctx: &mut Context,
    uiID: u32,
    lpGlobalPowerPolicy: u32,
    lpPowerPolicy: u32,
) -> bool {
    let _ = (uiID, lpGlobalPowerPolicy, lpPowerPolicy);
    crate::faked::faked!(kind: "differs", "powrprof", "SetActivePwrScheme: no power schemes (FALSE, ERROR_FILE_NOT_FOUND, as Wine)");
    no_scheme(ERROR_FILE_NOT_FOUND)
}

#[win32_derive::dllexport]
pub fn WriteProcessorPwrScheme(
    _ctx: &mut Context,
    ID: u32,
    pMachineProcessorPowerPolicy: u32,
) -> bool {
    let _ = (ID, pMachineProcessorPowerPolicy);
    crate::faked::faked!(kind: "differs", "powrprof", "WriteProcessorPwrScheme: no power schemes (FALSE, ERROR_CALL_NOT_IMPLEMENTED, as Wine)");
    no_scheme(ERROR_CALL_NOT_IMPLEMENTED)
}

#[cfg(test)]
mod scheme_tests {
    use super::*;

    // Wine: dlls/powrprof/powrprof.c (the scheme calls' FALSE and last errors).
    #[test]
    fn no_power_schemes() {
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        let err = |ctx: &mut Context| crate::kernel32::GetLastError(ctx);
        assert!(!GetActivePwrScheme(ctx, 0x2000));
        assert_eq!(err(ctx), 2);
        assert!(!ReadProcessorPwrScheme(ctx, 0, 0x2000));
        assert_eq!(err(ctx), 2);
        assert!(!SetActivePwrScheme(ctx, 0, 0, 0));
        assert_eq!(err(ctx), 2);
        assert!(!WriteProcessorPwrScheme(ctx, 0, 0x2000));
        assert_eq!(err(ctx), 120);
        let snap = crate::faked::snapshot();
        assert_eq!(
            snap.iter()
                .filter(|(k, a, _, _)| *k == "differs" && *a == "powrprof")
                .count(),
            4,
            "{snap:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(ctx: &mut Context, level: u32, input: u32, out: u32, size: u32) -> u32 {
        CallNtPowerInformation(ctx, level, input, 0, out, size)
    }

    // provenance: wine-data dlls/ntdll/unix/system.c NtPowerInformation (lines 4645-4760) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Each level's answer and size checks, as Wine's NtPowerInformation.
    #[test]
    fn levels() {
        let mut ctx = crate::test_util::context();
        // ProcessorInformation: one CPU at 1000 MHz.
        assert_eq!(
            call(&mut ctx, PROCESSOR_INFORMATION, 0, 0x2000, 24),
            STATUS_SUCCESS
        );
        assert_eq!(
            ctx.memory.read::<[u32; 6]>(0x2000),
            [0, 1000, 1000, 1000, 0, 0]
        );
        assert_eq!(
            call(&mut ctx, PROCESSOR_INFORMATION, 0, 0x2000, 23),
            STATUS_BUFFER_TOO_SMALL
        );
        assert_eq!(
            call(&mut ctx, PROCESSOR_INFORMATION, 0, 0, 24),
            STATUS_INVALID_PARAMETER
        );
        assert_eq!(
            call(&mut ctx, PROCESSOR_INFORMATION, 0, 0x2000, 0),
            STATUS_INVALID_PARAMETER
        );

        // SystemPowerCapabilities.
        assert_eq!(
            call(&mut ctx, SYSTEM_POWER_CAPABILITIES, 0, 0x3000, 76),
            STATUS_SUCCESS
        );
        assert_eq!(
            ctx.memory.read::<[u8; 10]>(0x3000),
            [1, 0, 0, 1, 0, 0, 1, 1, 1, 1]
        );
        assert_eq!(ctx.memory.read::<[u8; 2]>(0x300f), [100, 100]);
        assert_eq!(ctx.memory.read::<u8>(0x3015), 1, "DiskSpinDown");
        assert_eq!(ctx.memory.read::<u8>(0x301e), 0, "SystemBatteriesPresent");
        assert_eq!(ctx.memory.read::<u32>(0x3040), 2, "RtcWake");
        assert_eq!(
            call(&mut ctx, SYSTEM_POWER_CAPABILITIES, 0, 0x3000, 75),
            STATUS_BUFFER_TOO_SMALL
        );

        // SystemBatteryState: on AC, no battery.
        crate::guest::write_bytes(&mut ctx.memory, 0x4000, &[0xcc; 32]);
        assert_eq!(
            call(&mut ctx, SYSTEM_BATTERY_STATE, 0, 0x4000, 32),
            STATUS_SUCCESS
        );
        assert_eq!(ctx.memory.read::<[u8; 4]>(0x4000), [1, 0, 0, 0]);
        assert_eq!(ctx.memory.read::<[u32; 6]>(0x4008), [0; 6]);
        assert_eq!(
            call(&mut ctx, SYSTEM_BATTERY_STATE, 0, 0x4000, 31),
            STATUS_BUFFER_TOO_SMALL
        );

        // SystemExecutionState.
        assert_eq!(
            call(&mut ctx, SYSTEM_EXECUTION_STATE, 0, 0x5000, 4),
            STATUS_SUCCESS
        );
        assert_eq!(ctx.memory.read::<u32>(0x5000), ES_USER_PRESENT);
        assert_eq!(
            call(&mut ctx, SYSTEM_EXECUTION_STATE, 0x6000, 0x5000, 4),
            STATUS_INVALID_PARAMETER
        );

        // Anything else.
        assert_eq!(call(&mut ctx, 0, 0, 0x5000, 4), STATUS_NOT_IMPLEMENTED);
        assert_eq!(call(&mut ctx, 12, 0, 0x5000, 4), STATUS_NOT_IMPLEMENTED);
    }
}
