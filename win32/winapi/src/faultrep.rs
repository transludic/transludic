//! faultrep.dll: Windows Error Reporting's ReportFault, which crash handlers call before they
//! exit. There is no error-reporting service to send to; Wine's answer, a FIXME that returns
//! frrvOk, is the one given.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// frrvOk for any arguments (Wine's tests/faultrep.c only checks AddERExcludedApplication).
    #[test]
    fn report_fault_ok() {
        let mut ctx = crate::test_util::context();
        assert_eq!(ReportFault(&mut ctx, 0, 0), FRRV_OK);
        assert_eq!(ReportFault(&mut ctx, 0x2000, 1), FRRV_OK);
    }
}
