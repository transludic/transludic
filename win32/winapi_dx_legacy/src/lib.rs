//! Legacy DirectX input/networking and ShellLink COM DLLs (`dinput`, `dinput7`, `dinput8`,
//! `dplayx`, `shelllink`), split out of `win32/winapi` (deusex-web traces/crate-split-map.md
//! step X2) so edits here rebuild a small leaf crate instead of the core.
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

#[allow(unused_imports)]
use ::winapi::*;

/// Core `com` re-exported with the thread-safe vtable helpers bridged through `com_classes`.
pub(crate) mod com {
    #[allow(unused_imports)]
    pub use ::winapi::com::{
        REGDB_E_CLASSNOTREG, can_make, com_methods, new_object, note, report, try_new_object,
    };
    #[allow(unused_imports)]
    pub use ::winapi::com_classes::{
        built, ensure_vtable_ptr_optional, load_vtable, new_object_ptr, program_method,
        try_new_object_ptr,
    };
}

pub mod dinput;
pub mod dinput7;
pub mod dinput8;
pub mod dplayx;
pub mod shelllink;

/// Install hooks and COM class factories owned by this crate into `winapi` core (idempotent).
pub fn register_hooks() {
    dinput::register_hooks();
    ::winapi::com_classes::register_create_instance(dplayx::com_create_instance);
    ::winapi::com_classes::register_create_instance(shelllink::com_create_instance);
}

#[cfg(test)]
mod tests {
    use ::winapi::test_util::{context, in_own_process, in_own_process_with_env};

    /// DirectInput's CreateDevice: a NULL or bad GUID pointer is E_POINTER (Wine: dinput.c).
    #[test]
    fn dinput_create_device_bad_guid() {
        const PAST: u32 = 0x10_0000;
        const TAIL: u32 = 0x10_0000 - 2;
        let mut ctx = context();
        for guid in [0, PAST, TAIL] {
            assert_eq!(
                crate::dinput::IDirectInput::CreateDevice(&mut ctx, 0, guid, 0x2000, 0),
                0x80004003
            );
            assert_eq!(
                crate::dinput8::IDirectInput8::CreateDevice(&mut ctx, 0, guid, 0x2000, 0),
                0x80004003
            );
        }
    }

    /// H93: `dinput::STATE` (34) participates in `lock_audit` between `ddraw::STATE` (30) and
    /// `user32::STATE` (35), and panics on rank inversion (`user32 -> dinput`).
    #[test]
    fn h93_ranked_locks_enforce_dag_for_dinput() {
        in_own_process_with_env(
            concat!(module_path!(), "::h93_ranked_locks_enforce_dag_for_dinput"),
            &[
                ("THESEUS_THREADS", "parallel"),
                ("THESEUS_STRICT_LOCKS", "1"),
            ],
            || {
                // Strictly ascending order succeeds.
                {
                    let _dd = ::winapi::ddraw::lock();
                    let _di = crate::dinput::lock();
                    let _u32 = ::winapi::user32::lock();
                }
                // Rank inversion: user32 (35) -> dinput (34) must panic.
                let err = std::panic::catch_unwind(|| {
                    let _u32 = ::winapi::user32::lock();
                    let _di = crate::dinput::lock();
                })
                .expect_err("expected lock_audit panic for user32 -> dinput");
                let msg = err
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .unwrap_or("");
                assert!(msg.contains("rank inversion"), "unexpected panic: {msg}");
            },
        );
    }

    /// DirectInput 8's EnumObjects calls through past its wrapper and logs itself once.
    #[test]
    fn dinput8_enum_objects_logs_itself() {
        in_own_process(
            concat!(module_path!(), "::dinput8_enum_objects_logs_itself"),
            || {
                let mut ctx = context();
                ::winapi::kernel32::init_state(0, 0..0);
                let r = crate::dinput8::IDirectInputDevice8::EnumObjects(&mut ctx, 0, 0, 0, 0);
                assert_eq!(r, 0);
                let hits: u64 = ::winapi::faked::snapshot()
                    .iter()
                    .filter(|(_, _, what, _)| what.starts_with("IDirectInputDevice::EnumObjects:"))
                    .map(|(.., n)| *n)
                    .sum();
                assert_eq!(hits, 1);
            },
        );
    }
}
