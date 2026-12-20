//! faultrep.dll: Windows Error Reporting's ReportFault, which crash handlers call before they
//! exit, and AddERExcludedApplication, which installers call to keep a program out of the
//! reports. There is no error-reporting service to send to; Wine's answer to ReportFault, a
//! FIXME that returns frrvOk, is the one given; an exclusion is recorded in the registry where
//! Windows keeps it, as Wine does.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

/// EFaultRepRetVal frrvOk.
const FRRV_OK: u32 = 0;

/// ReportFault: frrvOk without reporting anything, as Wine.
// Wine: dlls/faultrep/faultrep.c ReportFault (FIXME stub: return frrvOk; the arguments unread)
#[win32_derive::dllexport]
pub fn ReportFault(_ctx: &mut Context, pep: u32, dwOpt: u32) -> u32 {
    crate::faked::faked!(
        "faultrep",
        "ReportFault: frrvOk without reporting the fault (no error-reporting service; Wine FIXME: dlls/faultrep/faultrep.c ReportFault)"
    );
    log::warn!("ReportFault({pep:#x}, {dwOpt:#x}): not reported (no error-reporting service)");
    FRRV_OK
}

const ERROR_INVALID_PARAMETER: u32 = 87;
const HKEY_LOCAL_MACHINE: u32 = 0x8000_0002;
const REG_DWORD: u32 = 4;
const EXCLUSION_LIST: &str = "Software\\Microsoft\\PCHealth\\ErrorReporting\\ExclusionList";

/// The exclusion of an application's file name (after its last '\'): a REG_DWORD 1 named after
/// it under HKLM\...\ErrorReporting\ExclusionList. An empty name is ERROR_INVALID_PARAMETER.
// Wine: dlls/faultrep/faultrep.c AddERExcludedApplicationW
// provenance: wine-informed dlls/faultrep/faultrep.c AddERExcludedApplicationW
fn exclude(name: &str) -> bool {
    let name = name.rsplit('\\').next().unwrap_or(name);
    if name.is_empty() {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    crate::advapi32::create_and_set(
        HKEY_LOCAL_MACHINE,
        EXCLUSION_LIST,
        name,
        REG_DWORD,
        1u32.to_le_bytes().to_vec(),
    ) == 0
}

/// NULL: FALSE with ERROR_INVALID_PARAMETER (Wine: MultiByteToWideChar's, for NULL).
// Wine: dlls/faultrep/faultrep.c AddERExcludedApplicationA
// provenance: wine-informed dlls/faultrep/faultrep.c AddERExcludedApplicationA
#[win32_derive::dllexport]
pub fn AddERExcludedApplicationA(ctx: &mut Context, lpAppFileName: u32) -> bool {
    if lpAppFileName == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let name = ctx.memory.read_str(lpAppFileName);
    exclude(&name)
}

/// NULL: FALSE with ERROR_INVALID_PARAMETER (Wine's wcsrchr would fault on it).
// Wine: dlls/faultrep/faultrep.c AddERExcludedApplicationW
// provenance: wine-informed dlls/faultrep/faultrep.c AddERExcludedApplicationW
#[win32_derive::dllexport]
pub fn AddERExcludedApplicationW(ctx: &mut Context, lpAppFileName: u32) -> bool {
    if lpAppFileName == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let name = ctx.memory.read_wstr(lpAppFileName).to_string_lossy();
    exclude(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wine's tests/faultrep.c test_AddERExcludedApplicationA: NULL and "" fail, a name
    /// succeeds, again when already there; the value is a REG_DWORD 1 under the file name.
    // provenance: wine-data dlls/faultrep/tests/faultrep.c test_AddERExcludedApplicationA
    #[test]
    fn add_er_excluded_application() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::add_er_excluded_application"),
            || {
                let mut ctx = crate::test_util::context();
                crate::kernel32::init_state(0, 0..0);
                crate::kernel32::set_last_error(0xdead_beef);
                assert!(!AddERExcludedApplicationA(&mut ctx, 0));
                crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"\0");
                assert!(!AddERExcludedApplicationA(&mut ctx, 0x2000));
                assert_eq!(
                    crate::kernel32::GetLastError(&mut ctx),
                    ERROR_INVALID_PARAMETER
                );
                crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"c:\\dir\\\0");
                assert!(!AddERExcludedApplicationA(&mut ctx, 0x2000));
                crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"winetest_faultrep.exe\0");
                assert!(AddERExcludedApplicationA(&mut ctx, 0x2000));
                assert!(AddERExcludedApplicationA(&mut ctx, 0x2000));
                assert_eq!(
                    crate::advapi32::value_of(
                        HKEY_LOCAL_MACHINE,
                        EXCLUSION_LIST,
                        "winetest_faultrep.exe"
                    ),
                    Some((REG_DWORD, vec![1, 0, 0, 0]))
                );
                let w: Vec<u8> = "c:\\x\\wide.exe\0"
                    .encode_utf16()
                    .flat_map(|u| u.to_le_bytes())
                    .collect();
                crate::guest::write_bytes(&mut ctx.memory, 0x2100, &w);
                assert!(AddERExcludedApplicationW(&mut ctx, 0x2100));
                assert!(
                    crate::advapi32::value_of(HKEY_LOCAL_MACHINE, EXCLUSION_LIST, "wide.exe")
                        .is_some()
                );
            },
        );
    }

    /// frrvOk for any arguments (Wine's tests/faultrep.c only checks AddERExcludedApplication).
    #[test]
    fn report_fault_ok() {
        let mut ctx = crate::test_util::context();
        assert_eq!(ReportFault(&mut ctx, 0, 0), FRRV_OK);
        assert_eq!(ReportFault(&mut ctx, 0x2000, 1), FRRV_OK);
    }
}
