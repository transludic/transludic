// provenance-file: wine-informed dlls/kernelbase/console.c; programs/conhost/conhost.c
//! The console's code pages: GetConsoleCP / GetConsoleOutputCP read them, SetConsoleCP /
//! SetConsoleOutputCP change them. They live with the console (console.rs), GetOEMCP's at first,
//! as conhost starts them; without a console each call fails with ERROR_INVALID_HANDLE, as
//! kernelbase's ioctl on a NULL console handle does.
//!
//! Divergences (faked!, kind "differs"): the cells keep code page 437 whatever the output code
//! page is (WriteConsoleA, ReadConsoleOutputCharacterA convert with 437); a code page Windows has
//! that IsValidCodePage here refuses (no table: 1251, 932, 866...) is kept all the same.

use runtime::Context;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// The console's code page `get` reads; without a console, 0 with ERROR_INVALID_HANDLE.
fn read_cp(get: fn(&super::console::Console) -> u32) -> u32 {
    match super::console::with_main(|c| get(c)) {
        Some(cp) => cp,
        None => {
            // A GUI process gets this answer on Windows too (no console: 0), and the CRT probes
            // GetConsoleCP at start (20 games import it): so the mark is soft, never a strict-mode
            // stop, as GetConsoleMode's on a standard handle is (console.rs).
            // Wine: dlls/kernelbase/console.c GetConsoleCP/GetConsoleOutputCP (0 when console_ioctl
            // fails; on the NULL ConsoleHandle its default case is STATUS_INVALID_HANDLE)
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "GetConsoleCP/GetConsoleOutputCP before AllocConsole: 0, ERROR_INVALID_HANDLE (a console program's inherited console isn't modelled)"
            );
            super::set_last_error(ERROR_INVALID_HANDLE);
            0
        }
    }
}

/// The code pages Windows has, for which its IsValidCodePage is TRUE: Wine 12's tables
/// (nls/c_<cp>.nls), UTF-7 and UTF-8. (CP_ACP, CP_OEMCP, CP_MACCP and CP_THREAD_ACP, 0-3, are
/// not: IsValidCodePage is FALSE for them.)
// Wine: dlls/kernelbase/locale.c IsValidCodePage -> get_codepage_table (CP_UTF7, CP_UTF8, or the
// NLS table of the code page)
const WINDOWS_CODE_PAGES: &[u32] = &[
    37, 437, 500, 708, 720, 737, 775, 850, 852, 855, 857, 860, 861, 862, 863, 864, 865, 866, 869,
    874, 875, 932, 936, 949, 950, 1026, 1250, 1251, 1252, 1253, 1254, 1255, 1256, 1257, 1258, 1361,
    10000, 10001, 10002, 10003, 10004, 10005, 10006, 10007, 10008, 10010, 10017, 10021, 10029,
    10079, 10081, 10082, 20127, 20866, 20932, 20949, 21866, 28591, 28592, 28593, 28594, 28595,
    28596, 28597, 28598, 28599, 28603, 28605, 65000, 65001,
];

/// What SetConsoleCP / SetConsoleOutputCP make of a code page.
#[derive(Clone, Copy, PartialEq)]
enum Cp {
    /// One IsValidCodePage accepts here.
    Valid,
    /// One Windows has that IsValidCodePage here refuses (no table for it).
    NoTable,
    /// None at all: ERROR_INVALID_PARAMETER.
    Invalid,
}

/// Code page `cp` into the console's field `set`: FALSE with ERROR_INVALID_HANDLE without a
/// console, else with ERROR_INVALID_PARAMETER if Windows has no such code page.
fn write_cp(ctx: &mut Context, cp: u32, set: fn(&mut super::console::Console, u32)) -> bool {
    // Wine: programs/conhost/conhost.c IOCTL_CONDRV_SET_INPUT_INFO (!IsValidCodePage:
    // STATUS_INVALID_PARAMETER)
    let class = if super::IsValidCodePage(ctx, cp) {
        Cp::Valid
    } else if WINDOWS_CODE_PAGES.contains(&cp) {
        Cp::NoTable
    } else {
        Cp::Invalid
    };
    // The console looked up and the code page stored under one lock, so a FreeConsole on another
    // thread can't come in between (Wine: one ioctl on the console; without a console,
    // console_ioctl on the NULL handle fails before conhost sees the code page).
    let stored = super::console::with_main(|c| {
        if class == Cp::Invalid {
            return false;
        }
        set(c, cp);
        true
    });
    match stored {
        None => {
            super::set_last_error(ERROR_INVALID_HANDLE);
            return false;
        }
        Some(false) => {
            super::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        Some(true) => {}
    }
    if class == Cp::NoTable {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "SetConsoleCP/SetConsoleOutputCP of a code page Windows has but IsValidCodePage refuses here (no table: 1251, 932, 866...): kept for GetConsoleCP/GetConsoleOutputCP, nothing converts with it"
        );
    }
    if cp != 437 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "SetConsoleCP/SetConsoleOutputCP: the code page is kept for GetConsoleCP/GetConsoleOutputCP; the console's cells stay code page 437"
        );
    }
    true
}

// provenance: wine-informed dlls/kernelbase/console.c GetConsoleCP
/// GetConsoleCP: the console's input code page; 0 with ERROR_INVALID_HANDLE without one.
// Wine: dlls/kernelbase/console.c GetConsoleCP (IOCTL_CONDRV_GET_INPUT_INFO, 0 when it fails);
// programs/conhost/conhost.c (info->input_cp = console->input_cp)
#[win32_derive::dllexport]
pub fn GetConsoleCP(_ctx: &mut Context) -> u32 {
    read_cp(|c| c.input_cp)
}

// provenance: wine-informed dlls/kernelbase/console.c GetConsoleOutputCP
/// GetConsoleOutputCP: the console's output code page; 0 with ERROR_INVALID_HANDLE without one.
// Wine: dlls/kernelbase/console.c GetConsoleOutputCP (IOCTL_CONDRV_GET_INPUT_INFO, 0 when it
// fails); programs/conhost/conhost.c (info->output_cp = console->output_cp)
#[win32_derive::dllexport]
pub fn GetConsoleOutputCP(_ctx: &mut Context) -> u32 {
    read_cp(|c| c.output_cp)
}

// provenance: wine-informed dlls/kernelbase/console.c SetConsoleCP
/// SetConsoleCP: the console's input code page is `wCodePageID`.
// Wine: dlls/kernelbase/console.c SetConsoleCP (IOCTL_CONDRV_SET_INPUT_INFO,
// SET_CONSOLE_INPUT_INFO_INPUT_CODEPAGE); programs/conhost/conhost.c set_input_info
#[win32_derive::dllexport]
pub fn SetConsoleCP(ctx: &mut Context, wCodePageID: u32) -> bool {
    write_cp(ctx, wCodePageID, |c, cp| c.input_cp = cp)
}

// provenance: wine-informed dlls/kernelbase/console.c SetConsoleOutputCP
/// SetConsoleOutputCP: the console's output code page is `wCodePageID`.
// Wine: dlls/kernelbase/console.c SetConsoleOutputCP (IOCTL_CONDRV_SET_INPUT_INFO,
// SET_CONSOLE_INPUT_INFO_OUTPUT_CODEPAGE); programs/conhost/conhost.c set_input_info
#[win32_derive::dllexport]
pub fn SetConsoleOutputCP(ctx: &mut Context, wCodePageID: u32) -> bool {
    write_cp(ctx, wCodePageID, |c, cp| c.output_cp = cp)
}
