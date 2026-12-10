//! LoadModule, the Win16-era way to start a program (WinExec's sibling).

use runtime::Context;

const ERROR_FILE_NOT_FOUND: u32 = 2;

// provenance: wine-informed dlls/kernel32/process.c LoadModule (LGPL-2.1-or-later)
/// LoadModule: starts the program `lpModuleName` (searched for, ".exe" added) with the command
/// line in the LOADPARMS32 at `lpParameterBlock`; 33 when it started, else an error code below 32.
/// There are no other programs here (CreateProcessA refuses every one with
/// ERROR_FILE_NOT_FOUND), so this answers as Wine does when the program can't be started:
/// CreateProcess's error, ERROR_FILE_NOT_FOUND (2). A NULL name is 2 as well.
// Wine: dlls/kernel32/process.c LoadModule (NULL: ERROR_FILE_NOT_FOUND; SearchPathA with
// ".exe", then without; CreateProcessA with the file name and the Pascal-string command line;
// 33 on success, else GetLastError(), 11 if that is 32 or more)
#[win32_derive::dllexport]
pub fn LoadModule(ctx: &mut Context, lpModuleName: u32, lpParameterBlock: u32) -> u32 {
    if lpModuleName == 0 {
        return ERROR_FILE_NOT_FOUND;
    }
    let name = ctx
        .memory
        .bytes
        .get(lpModuleName as usize..)
        .map(|b| {
            b.iter()
                .take_while(|&&c| c != 0)
                .take(260)
                .copied()
                .collect::<Vec<u8>>()
        })
        .unwrap_or_default();
    log::warn!(
        "LoadModule({:?}, {lpParameterBlock:#x}): not run",
        String::from_utf8_lossy(&name)
    );
    crate::faked::faked!(
        "kernel32",
        "LoadModule: no other programs are started (ERROR_FILE_NOT_FOUND, as Wine when CreateProcess fails)"
    );
    super::set_last_error(ERROR_FILE_NOT_FOUND);
    ERROR_FILE_NOT_FOUND
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wine's LoadModule of NULL and of a program it can't start: ERROR_FILE_NOT_FOUND (the
    /// probe's loadmodule_null and loadmodule_missing lines, tools/wineprobe/jksw_misc.c).
    #[test]
    fn load_module() {
        crate::test_util::in_own_process(concat!(module_path!(), "::load_module"), || {
            let mut ctx = crate::test_util::context();
            let probe = include_str!("../jksw_wine_probe.txt");
            let want = |name: &str| -> u32 {
                probe
                    .lines()
                    .find_map(|l| l.strip_prefix(name))
                    .and_then(|r| r.trim().strip_prefix("ret="))
                    .and_then(|r| r.split(' ').next())
                    .unwrap()
                    .parse()
                    .unwrap()
            };
            assert_eq!(LoadModule(&mut ctx, 0, 0), want("loadmodule_null"));
            assert!(crate::guest::write_cstr(
                &mut ctx.memory,
                0x2000,
                b"nosuchprogram"
            ));
            ctx.memory.write::<[u8; 2]>(0x2100, [0, 0]);
            ctx.memory.write::<[u32; 4]>(0x2200, [0, 0x2100, 0, 0]);
            super::super::set_last_error(0xdead_beef);
            let r = LoadModule(&mut ctx, 0x2000, 0x2200);
            let err = super::super::GetLastError(&mut ctx);
            assert_eq!(
                format!("ret={r} err={err}"),
                probe
                    .lines()
                    .find_map(|l| l.strip_prefix("loadmodule_missing "))
                    .unwrap()
            );
        });
    }
}
