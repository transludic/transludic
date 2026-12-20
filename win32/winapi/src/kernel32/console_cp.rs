// provenance-file: wine-informed dlls/kernelbase/console.c; programs/conhost/conhost.c
//! The console's code pages: GetConsoleCP / GetConsoleOutputCP read them, SetConsoleCP /
//! SetConsoleOutputCP change them. They live with the console (console.rs), GetOEMCP's at first,
//! as conhost starts them; without a console each call fails with ERROR_INVALID_HANDLE, as
//! kernelbase's ioctl on a NULL console handle does.
//!
//! Divergence (faked!): the cells keep code page 437 whatever the output code page is
//! (WriteConsoleA, ReadConsoleOutputCharacterA convert with 437).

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

/// Code page `cp` into the console's field `set`: FALSE with ERROR_INVALID_PARAMETER if it isn't
/// a valid code page, with ERROR_INVALID_HANDLE without a console.
fn write_cp(ctx: &mut Context, cp: u32, set: fn(&mut super::console::Console, u32)) -> bool {
    if !super::console::exists() {
        super::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    // Wine: programs/conhost/conhost.c set_input_info (!IsValidCodePage: STATUS_INVALID_PARAMETER)
    if !super::IsValidCodePage(ctx, cp) {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if cp != 437 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "SetConsoleCP/SetConsoleOutputCP: the code page is kept for GetConsoleCP/GetConsoleOutputCP; the console's cells stay code page 437"
        );
    }
    super::console::with_main(|c| set(c, cp)).is_some()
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
