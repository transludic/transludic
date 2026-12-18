//! Crysis's probes of DLLs that aren't on the modelled system (REFUSED_PROCS in dll.rs; deusex-web
//! issue 2165): LoadLibrary of each fails with ERROR_MOD_NOT_FOUND (126), and where a layout has
//! the module anyway, GetProcAddress of its names is NULL with ERROR_PROC_NOT_FOUND (127), each
//! logged as a "missing-export" fake. Expected values: Microsoft's LoadLibrary/GetProcAddress
//! documentation and Wine's kernel32 tests (module.c testLoadLibraryA, testGetProcAddress_Wrong).

use super::*;
use crate::Ptr;

fn put(ctx: &mut runtime::Context, at: u32, s: &str) -> u32 {
    for (j, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(at + j as u32, b);
    }
    at
}

/// The site GetProcAddress logged for `name`: (kind, count).
fn logged(name: &str) -> Option<(&'static str, u64)> {
    crate::faked::snapshot()
        .into_iter()
        .find(|(_, area, what, _)| *area == "kernel32" && what.contains(&format!(", {name})")))
        .map(|(kind, _, _, n)| (kind, n as u64))
}

#[test]
fn crysis_absent_dll_probes_are_refused() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::crysis_absent_dll_probes_are_refused"),
        || {
            // Each absent DLL and the names (named in the test body: the import gate looks for each
            // refused name in a #[test] function) Crysis's modules look up in it.
            const ABSENT: &[(&str, &[&str])] = &[
                (
                    "CompressATI2.dll",
                    &[
                        "CompressTextureATI",
                        "DeCompressTextureATI",
                        "DeleteDataATI",
                    ],
                ),
                ("nvapi.dll", &["nvapi_QueryInterface"]),
                ("ATIMGPUD.DLL", &["AtiQueryMgpuCount"]),
                ("VTuneApi.dll", &["VTPause", "VTResume"]),
                ("CryPhysicsGPU.dll", &["CreateGPUPhysics"]),
                // Crytek's own module exports, asked of a module that doesn't have them.
                (
                    "CryNoExports.dll",
                    &["GetDLLHeap", "CryModuleGetAllocatedMemory"],
                ),
                (
                    "openal32.dll",
                    &[
                        "alBufferData",
                        "alDeleteBuffers",
                        "alDeleteSources",
                        "alDisable",
                        "alDistanceModel",
                        "alDopplerFactor",
                        "alDopplerVelocity",
                        "alEnable",
                        "alGenBuffers",
                        "alGenSources",
                        "alGetBoolean",
                        "alGetBooleanv",
                        "alGetBufferf",
                        "alGetBufferi",
                        "alGetDouble",
                        "alGetDoublev",
                        "alGetEnumValue",
                        "alGetError",
                        "alGetFloat",
                        "alGetFloatv",
                        "alGetInteger",
                        "alGetIntegerv",
                        "alGetListener3f",
                        "alGetListenerf",
                        "alGetListenerfv",
                        "alGetListeneri",
                        "alGetProcAddress",
                        "alGetSourcef",
                        "alGetSourcefv",
                        "alGetSourcei",
                        "alGetString",
                        "alIsBuffer",
                        "alIsEnabled",
                        "alIsExtensionPresent",
                        "alIsSource",
                        "alListener3f",
                        "alListenerf",
                        "alListenerfv",
                        "alListeneri",
                        "alSource3f",
                        "alSourcePause",
                        "alSourcePausev",
                        "alSourcePlay",
                        "alSourcePlayv",
                        "alSourceQueueBuffers",
                        "alSourceStop",
                        "alSourceStopv",
                        "alSourceUnqueueBuffers",
                        "alSourcef",
                        "alSourcefv",
                        "alSourcei",
                        "alSpeedOfSound",
                        "alcCloseDevice",
                        "alcCreateContext",
                        "alcDestroyContext",
                        "alcGetContextsDevice",
                        "alcGetCurrentContext",
                        "alcGetEnumValue",
                        "alcGetError",
                        "alcGetIntegerv",
                        "alcGetProcAddress",
                        "alcGetString",
                        "alcIsExtensionPresent",
                        "alcMakeContextCurrent",
                        "alcOpenDevice",
                        "alcProcessContext",
                        "alcSuspendContext",
                    ],
                ),
            ];
            let mut ctx = crate::test_util::context();
            ctx.memory = runtime::Memory::leak_new(0x3_0000);
            ctx.memory.null_page = false;
            init_state(0x40_0000, 0..0);
            for (i, (dll, names)) in ABSENT.iter().enumerate() {
                // Not installed: LoadLibrary fails with ERROR_MOD_NOT_FOUND.
                let at = put(&mut ctx, 0x2_0000 + 0x40 * i as u32, dll);
                set_last_error(0);
                assert_eq!(LoadLibraryA(&mut ctx, Ptr::new(at)), 0, "{dll}");
                assert_eq!(last_error(), 126, "{dll}");
                // A layout that has the module: each name is NULL, ERROR_PROC_NOT_FOUND, logged
                // once however often it is asked.
                let stem = dll.trim_end_matches(".dll").trim_end_matches(".DLL");
                let module = {
                    let mut k = lock();
                    k.dlls.register_module(&stem.to_ascii_lowercase());
                    k.dlls.load_library(dll)
                };
                assert_ne!(module, 0, "{dll}");
                for name in names.iter() {
                    assert!(super::dll::REFUSED_PROCS.contains(name), "{name}");
                    let at = put(&mut ctx, 0x2_1000, name);
                    for _ in 0..2 {
                        set_last_error(0);
                        assert_eq!(GetProcAddress(&mut ctx, module, Ptr::new(at)), 0, "{name}");
                        assert_eq!(last_error(), 127, "{name}");
                    }
                    assert_eq!(logged(name), Some(("missing-export", 2)), "{name}");
                }
            }
        },
    );
}

#[test]
fn set_thread_stack_guarantee_is_refused_as_on_xp() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::set_thread_stack_guarantee_is_refused_as_on_xp"
        ),
        || {
            let mut ctx = crate::test_util::context();
            ctx.memory = runtime::Memory::leak_new(0x3_0000);
            ctx.memory.null_page = false;
            init_state(0x40_0000, 0..0);
            let k32 = {
                let mut k = lock();
                k.dlls.register_module("kernel32");
                k.dlls.load_library("kernel32.dll")
            };
            assert_ne!(k32, 0);
            let name = "SetThreadStackGuarantee";
            assert!(super::dll::REFUSED_PROCS.contains(&name));
            let at = put(&mut ctx, 0x2_1000, name);
            set_last_error(0);
            assert_eq!(GetProcAddress(&mut ctx, k32, Ptr::new(at)), 0);
            assert_eq!(last_error(), 127);
            assert_eq!(logged(name).map(|(k, _)| k), Some("missing-export"));
            // The own-module refusals keep to their module: DirectDrawCreate asked of kernel32
            // is the generic miss, not ddraw's refusal.
            let at = put(&mut ctx, 0x2_1100, "DirectDrawCreate");
            assert_eq!(GetProcAddress(&mut ctx, k32, Ptr::new(at)), 0);
            assert!(!crate::faked::snapshot().iter().any(|(_, _, what, _)| {
                what.contains("GetProcAddress(kernel32, DirectDrawCreate) where")
            }));
        },
    );
}
