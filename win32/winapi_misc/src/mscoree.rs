//! mscoree.dll: CorExitProcess, which the Visual C++ 2005 runtime (Crysis's msvcr80) looks up
//! when it exits, to let a loaded CLR shut down first. No CLR is ever loaded here.
// provenance-default: wine-informed

use runtime::Context;

const E_POINTER: u32 = 0x8000_4003;
const CLASS_E_CLASSNOTAVAILABLE: u32 = 0x8004_0111;

/// CorExitProcess: with no runtime loaded, the process ends with `exitCode`.
// Wine: dlls/mscoree/mscoree_main.c CorExitProcess -> corruntimehost.c CLRMetaHost_ExitProcess
// (shuts down each loaded runtime, none here, then ExitProcess(exit_code))
#[win32_derive::dllexport]
pub fn CorExitProcess(ctx: &mut Context, exitCode: i32) {
    crate::kernel32::ExitProcess(ctx, exitCode as u32);
}

/// DllGetClassObject: no CLR COM class objects are available here.
// provenance: wine-informed dlls/mscoree/mscoree_main.c DllGetClassObject
// Wine: dlls/mscoree/mscoree_main.c DllGetClassObject (CLASS_E_CLASSNOTAVAILABLE for unknown CLSID)
#[win32_derive::dllexport]
pub fn DllGetClassObject(ctx: &mut Context, rclsid: u32, riid: u32, ppv: u32) -> u32 {
    let _ = (rclsid, riid);
    if ppv == 0 {
        return E_POINTER;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, ppv, &0u32.to_le_bytes());
    crate::faked::faked!(
        "mscoree",
        "DllGetClassObject: CLASS_E_CLASSNOTAVAILABLE (no CLR runtime loaded)"
    );
    CLASS_E_CLASSNOTAVAILABLE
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

    #[test]
    fn dll_get_class_object_unavailable() {
        let mut ctx = crate::test_util::context();
        assert_eq!(DllGetClassObject(&mut ctx, 0x2000, 0x2100, 0), E_POINTER);
        ctx.memory.write::<u32>(0x2200, 0x1234_5678);
        assert_eq!(
            DllGetClassObject(&mut ctx, 0x2000, 0x2100, 0x2200),
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert_eq!(ctx.memory.read::<u32>(0x2200), 0);
    }
}
