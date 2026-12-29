//! DirectSound (`dsound`, `dsound8`, `dsound_propset`) and DirectSound DMO (`dsdmo`) leaf crate,
//! split out of `win32/winapi` (deusex-web traces/crate-split-map.md step X3) so edits here
//! rebuild a small leaf crate instead of the core.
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

mod resample;

pub mod dsdmo;
pub mod dsound;
pub mod dsound8;
pub mod dsound_propset;

/// Install DirectSound / DMO hooks and COM class factories into `winapi` core (idempotent).
pub fn register_hooks() {
    ::winapi::hooks::install_dsound(
        dsound::pump,
        dsound::wait_pump,
        dsound::next_mix_in,
        dsound::bot_report,
    );
    ::winapi::com_classes::register_create_instance(dsdmo::com_create_instance);
    ::winapi::com_classes::register_create_instance(dsound::com_create_instance);
    ::winapi::com_classes::register_class_object(dsound::com_get_class_object);
}

#[cfg(test)]
mod tests {
    use ::winapi::test_util::{context, in_own_process};

    /// DirectSound's CreateSoundBuffer and SetFormat: a NULL or bad descriptor or format is
    /// DSERR_INVALIDPARAM (Wine: dsound.c DirectSoundDevice_CreateSoundBuffer).
    #[test]
    fn dsound_bad_descriptors() {
        const PAST: u32 = 0x10_0000;
        const TAIL: u32 = 0x10_0000 - 2;
        in_own_process(concat!(module_path!(), "::dsound_bad_descriptors"), || {
            let mut ctx = context();
            ::winapi::kernel32::init_state(0, 0..0);
            use crate::dsound::IDirectSound;
            const DSERR_INVALIDPARAM: u32 = 0x80070057;
            for desc in [0, PAST, TAIL] {
                assert_eq!(
                    IDirectSound::CreateSoundBuffer(&mut ctx, 0, desc, 0x2100, 0),
                    DSERR_INVALIDPARAM
                );
            }
            // A descriptor whose format pointer runs off the memory.
            let mut d = [0u32; 5];
            (d[0], d[2], d[4]) = (20, 0x1000, PAST);
            ctx.memory.write(0x2000, d);
            assert_eq!(
                IDirectSound::CreateSoundBuffer(&mut ctx, 0, 0x2000, 0x2100, 0),
                DSERR_INVALIDPARAM
            );
            assert_eq!(
                crate::dsound::IDirectSoundBuffer::SetFormat(&mut ctx, 0, 0),
                DSERR_INVALIDPARAM
            );
            assert_eq!(
                crate::dsound::IDirectSoundBuffer::SetFormat(&mut ctx, 0, PAST),
                DSERR_INVALIDPARAM
            );
        });
    }
}
