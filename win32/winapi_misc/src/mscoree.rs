//! mscoree.dll: CorExitProcess, which the Visual C++ 2005 runtime (Crysis's msvcr80) looks up
//! when it exits, to let a loaded CLR shut down first. No CLR is ever loaded here.
// provenance-default: wine-informed

use runtime::Context;

/// CorExitProcess: with no runtime loaded, the process ends with `exitCode`.
// Wine: dlls/mscoree/mscoree_main.c CorExitProcess -> corruntimehost.c CLRMetaHost_ExitProcess
// (shuts down each loaded runtime, none here, then ExitProcess(exit_code))
#[win32_derive::dllexport]
pub fn CorExitProcess(ctx: &mut Context, exitCode: i32) {
    crate::kernel32::ExitProcess(ctx, exitCode as u32);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CorExitProcess ends the process with its code: run in a child test process, which must
    /// exit 7 without reaching the end of the test.
    #[test]
    fn cor_exit_process_exits_with_code() {
        const VAR: &str = "THESEUS_COREXIT_CHILD";
        if std::env::var(VAR).is_ok() {
            let mut ctx = crate::test_util::context();
            CorExitProcess(&mut ctx, 7);
            panic!("CorExitProcess returned");
        }
        let out = std::process::Command::new(std::env::current_exe().expect("test exe"))
            .args([
                concat!(module_path!(), "::cor_exit_process_exits_with_code")
                    .trim_start_matches("winapi::"),
                "--exact",
                "--test-threads=1",
            ])
            .env(VAR, "1")
            .env("THESEUS_HEADLESS", "1")
            .output()
            .expect("child test");
        assert_eq!(
            out.status.code(),
            Some(7),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
