// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/kernel32/version.c VerifyVersionInfoW, version_update_condition, version_compare_values (LGPL-2.1-or-later)
//! VerifyVersionInfo's comparison, ported from Wine (dlls/kernel32/version.c VerifyVersionInfoW
//! with its helpers version_update_condition and version_compare_values, Copyright the Wine
//! project authors, LGPL-2.1-or-later). Contained here so it can be replaced as a unit;
//! VerifyVersionInfoA/W (system.rs) read the structure and only call it.

use super::osversion::OsVersion;

/// The fields of an OSVERSIONINFOEX that VerifyVersionInfo compares.
pub(super) struct Wanted {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    pub platform: u32,
    pub sp_major: u16,
    pub sp_minor: u16,
    pub suite: u16,
    pub product: u8,
}

const VER_MINORVERSION: u32 = 0x01;
const VER_MAJORVERSION: u32 = 0x02;
const VER_BUILDNUMBER: u32 = 0x04;
const VER_PLATFORMID: u32 = 0x08;
const VER_SERVICEPACKMINOR: u32 = 0x10;
const VER_SERVICEPACKMAJOR: u32 = 0x20;
const VER_SUITENAME: u32 = 0x40;
const VER_PRODUCT_TYPE: u32 = 0x80;

const VER_EQUAL: u8 = 1;
const VER_GREATER: u8 = 2;
const VER_GREATER_EQUAL: u8 = 3;
const VER_LESS: u8 = 4;
const VER_LESS_EQUAL: u8 = 5;
const VER_AND: u8 = 6;
const VER_OR: u8 = 7;

const ERROR_BAD_ARGUMENTS: u32 = 160;
const ERROR_OLD_WIN_VERSION: u32 = 1150;

fn update_condition(last: &mut u8, condition: u8) -> u8 {
    match *last {
        0 => *last = condition,
        VER_EQUAL => {
            if (VER_EQUAL..=VER_LESS_EQUAL).contains(&condition) {
                *last = condition;
                return condition;
            }
        }
        VER_GREATER | VER_GREATER_EQUAL => {
            if (VER_EQUAL..=VER_GREATER_EQUAL).contains(&condition) {
                return condition;
            }
        }
        VER_LESS | VER_LESS_EQUAL => {
            if condition == VER_EQUAL || (VER_LESS..=VER_LESS_EQUAL).contains(&condition) {
                return condition;
            }
        }
        _ => {}
    }
    if condition == 0 {
        *last |= 0x10;
    }
    *last & 0xf
}

fn compare(left: u32, right: u32, condition: u8) -> bool {
    match condition {
        VER_EQUAL => left == right,
        VER_GREATER => left > right,
        VER_GREATER_EQUAL => left >= right,
        VER_LESS => left < right,
        VER_LESS_EQUAL => left <= right,
        _ => false,
    }
}

/// Whether the running version `ver` satisfies `info` under `type_mask` and `cond` (the
/// condition mask, three bits per field); Err(the last error) when not.
pub(super) fn verify(ver: &OsVersion, info: &Wanted, type_mask: u32, cond: u64) -> Result<(), u32> {
    if type_mask == 0 || cond == 0 {
        return Err(ERROR_BAD_ARGUMENTS);
    }
    let field = |shift: u32| (cond.wrapping_shr(shift.wrapping_mul(3)) & 7) as u8;
    let mismatch = Err(ERROR_OLD_WIN_VERSION);
    if type_mask & VER_PRODUCT_TYPE != 0
        && !compare(ver.product as u32, info.product as u32, field(7))
    {
        return mismatch;
    }
    if type_mask & VER_SUITENAME != 0 {
        match field(6) {
            VER_AND => {
                if info.suite & ver.suite != info.suite {
                    return mismatch;
                }
            }
            VER_OR => {
                if info.suite & ver.suite == 0 && info.suite != 0 {
                    return mismatch;
                }
            }
            _ => return Err(ERROR_BAD_ARGUMENTS),
        }
    }
    if type_mask & VER_PLATFORMID != 0 && !compare(ver.platform, info.platform, field(3)) {
        return mismatch;
    }
    if type_mask & VER_BUILDNUMBER != 0 && !compare(ver.build, info.build, field(2)) {
        return mismatch;
    }
    if type_mask
        & (VER_MAJORVERSION | VER_MINORVERSION | VER_SERVICEPACKMAJOR | VER_SERVICEPACKMINOR)
        != 0
    {
        let mut last = 0u8;
        let mut succeeded = true;
        let mut next = true;
        // (the mask bit, the condition's shift, the running value, the wanted one), most
        // significant first; each later field is checked only while the earlier ones are equal.
        let steps = [
            (VER_MAJORVERSION, 1, ver.major, info.major),
            (VER_MINORVERSION, 0, ver.minor, info.minor),
            (
                VER_SERVICEPACKMAJOR,
                5,
                ver.sp_major as u32,
                info.sp_major as u32,
            ),
            (
                VER_SERVICEPACKMINOR,
                4,
                ver.sp_minor as u32,
                info.sp_minor as u32,
            ),
        ];
        for (bit, shift, have, want) in steps {
            if type_mask & bit == 0 || !next {
                continue;
            }
            let condition = update_condition(&mut last, field(shift));
            succeeded = compare(have, want, condition);
            next = have == want && (VER_EQUAL..=VER_LESS_EQUAL).contains(&condition);
        }
        if !succeeded {
            return mismatch;
        }
    }
    Ok(())
}
