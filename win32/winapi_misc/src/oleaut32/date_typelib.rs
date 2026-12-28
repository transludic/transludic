// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! VarBstrFromDate and LoadTypeLib.

#![allow(non_snake_case)]

use runtime::Context;

use crate::guest::{user_bytes, write_ptr};

const S_OK: u32 = 0;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const E_INVALIDARG: u32 = 0x8007_0057;
const TYPE_E_CANTLOADLIBRARY: u32 = 0x8002_9c4a;

const VAR_TIMEVALUEONLY: u32 = 1;
const VAR_DATEVALUEONLY: u32 = 2;
const LOCALE_USE_NLS: u32 = 0x1000_0000;

/// A DATE as text in the locale's short date and time formats. A date of day 0 (1899-12-30)
/// shows only its time, a time of midnight only its date; the two flags take one of them away.
/// Day 0 and midnight are those of `dateIn` itself, before it is rounded to seconds.
/// LOCALE_USE_NLS shows both parts whatever else is asked. Other flags change nothing here.
///
/// Wine: the recorded rows "VarBstrFromDate ...".
#[win32_derive::dllexport]
pub fn VarBstrFromDate(
    ctx: &mut Context,
    dateIn: f64,
    lcid: u32,
    dwFlags: u32,
    pbstrOut: u32,
) -> u32 {
    if pbstrOut == 0 {
        return E_INVALIDARG;
    }
    let st = match super::date::udate_from_date(dateIn) {
        Ok(date) => date.st,
        Err(hr) => return hr,
    };
    let zero_day = dateIn.trunc() == 0.0;
    let midnight = dateIn.fract() == 0.0;
    let both = dwFlags & LOCALE_USE_NLS != 0;
    let date = both || (dwFlags & VAR_TIMEVALUEONLY == 0 && !zero_day);
    let time = both || (dwFlags & VAR_DATEVALUEONLY == 0 && (!midnight || zero_day));
    let words = [
        st.year,
        st.month,
        st.day_of_week,
        st.day,
        st.hour,
        st.minute,
        st.second,
        0,
    ];
    let Some(text) = crate::kernel32::locale_date_time(lcid, words, date, time) else {
        return E_INVALIDARG;
    };
    let bstr = super::alloc_bstr_units(ctx, &text);
    if bstr == 0 {
        return E_OUTOFMEMORY;
    }
    if !write_ptr(ctx, pbstrOut, u64::from(bstr)) {
        super::ordinal6(ctx, bstr);
        return E_INVALIDARG;
    }
    S_OK
}

/// VarBstrFromDate by ordinal.
///
/// Wine: the recorded rows "VarBstrFromDate ...".
#[win32_derive::dllexport]
pub fn ordinal114(ctx: &mut Context, dateIn: f64, lcid: u32, dwFlags: u32, pbstrOut: u32) -> u32 {
    VarBstrFromDate(ctx, dateIn, lcid, dwFlags, pbstrOut)
}

/// We read no type libraries: every file, whether it is one or not, fails as a file that can't
/// be loaded, with *pptlib NULL.
///
/// Wine: the recorded rows "LoadTypeLib ..."; faked!: Windows loads type libraries.
#[win32_derive::dllexport]
pub fn LoadTypeLib(ctx: &mut Context, szFile: u32, pptlib: u32) -> u32 {
    if szFile == 0 || user_bytes(&ctx.memory, szFile, 2).is_none() {
        return E_INVALIDARG;
    }
    if !write_ptr(ctx, pptlib, 0) {
        return E_INVALIDARG;
    }
    let units: Vec<u16> = (0..0x1_0000u32)
        .step_by(2)
        .map_while(|i| user_bytes(&ctx.memory, szFile.checked_add(i)?, 2))
        .map_while(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)
        .take_while(|&u| u != 0)
        .collect();
    let name = String::from_utf16_lossy(&units);
    crate::faked::faked!(
        kind: "refuses",
        "oleaut32",
        "LoadTypeLib: type libraries can't be read, TYPE_E_CANTLOADLIBRARY for every file"
    );
    log::warn!("LoadTypeLib({name}): type libraries can't be read");
    TYPE_E_CANTLOADLIBRARY
}

/// LoadTypeLib by ordinal.
///
/// Wine: the recorded rows "LoadTypeLib ..."; faked!: as LoadTypeLib.
#[win32_derive::dllexport]
pub fn ordinal161(ctx: &mut Context, szFile: u32, pptlib: u32) -> u32 {
    LoadTypeLib(ctx, szFile, pptlib)
}
