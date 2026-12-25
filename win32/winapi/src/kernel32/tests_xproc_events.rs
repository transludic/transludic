use super::*;
use crate::test_util::{context, in_own_process};

fn put_cstr(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

#[test]
fn create_process_validation_and_zeroes_process_info() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_process_validation_and_zeroes_process_info"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let pi = 0x3000;
            for i in 0..4u32 {
                ctx.memory.write::<u32>(pi + i * 4, 0xdead_beef);
            }

            // NULL app + NULL cmdline -> ERROR_INVALID_PARAMETER, PROCESS_INFORMATION zeroed.
            assert!(!CreateProcessA(&mut ctx, 0, 0, 0, 0, false, 0, 0, 0, 0, pi));
            assert_eq!(last_error(), 87);
            for i in 0..4u32 {
                assert_eq!(ctx.memory.read::<u32>(pi + i * 4), 0);
            }

            // Empty app -> ERROR_PATH_NOT_FOUND (3).
            let empty = put_cstr(&mut ctx, 0x2000, "");
            assert!(!CreateProcessA(
                &mut ctx, empty, 0, 0, 0, false, 0, 0, 0, 0, pi
            ));
            assert_eq!(last_error(), 3);

            // Empty / whitespace / leading-space / blank-quoted cmdline -> ERROR_INVALID_PARAMETER (87).
            for bad in ["", " ", " notepad.exe", "\tnotepad.exe", "\"\"", "\" \""] {
                let p = put_cstr(&mut ctx, 0x2000, bad);
                assert!(
                    !CreateProcessA(&mut ctx, 0, p, 0, 0, false, 0, 0, 0, 0, pi),
                    "cmdline {bad:?} should fail"
                );
                assert_eq!(last_error(), 87, "cmdline {bad:?}");
            }
            // Quoted tab is a filename lookup (ERROR_FILE_NOT_FOUND), not ERROR_INVALID_PARAMETER (process.c:1125).
            let qtab = put_cstr(&mut ctx, 0x2000, "\"\t\"");
            assert!(!CreateProcessA(
                &mut ctx, 0, qtab, 0, 0, false, 0, 0, 0, 0, pi
            ));
            assert_eq!(last_error(), 2);
        },
    );
}

#[cfg(unix)]
#[test]
fn cross_process_named_event_signals_parent_wait() {
    if std::env::var_os("WINAPI_TEST_XPROC_EVENT_CHILD").is_some() {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        xproc::serve_parent(&mut ctx);
        let name = put_cstr(&mut ctx, 0x2000, "xproc_test_evt");
        let h = OpenEventA(&mut ctx, 0x001f_0003, false, name);
        assert_ne!(h, 0, "child OpenEventA should find parent's event");
        assert!(SetEvent(&mut ctx, crate::HANDLE::from_raw(h)));
        std::process::exit(0);
    }

    in_own_process(
        concat!(
            module_path!(),
            "::cross_process_named_event_signals_parent_wait"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = std::env::temp_dir().join(format!("winapi-xprocevt-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("child.exe"), b"MZ").unwrap();
            std::env::set_current_dir(&dir).unwrap();

            child::set_spawner(|_exe| {
                let exe = std::env::current_exe().ok()?;
                let mut cmd = std::process::Command::new(exe);
                cmd.arg("--exact")
                    .arg("kernel32::tests_xproc_events::cross_process_named_event_signals_parent_wait")
                    .arg("--nocapture")
                    .env("WINAPI_TEST_XPROC_EVENT_CHILD", "1");
                Some(cmd)
            });

            let ev_name = put_cstr(&mut ctx, 0x2000, "xproc_test_evt");
            let ev = CreateEventA(
                &mut ctx,
                crate::Ptr::new(0),
                true,
                false,
                crate::Ptr::new(ev_name),
            );
            assert!(!ev.is_null());

            let cmdline = put_cstr(&mut ctx, 0x2100, "child.exe");
            let pi = 0x3000;
            assert!(CreateProcessA(
                &mut ctx, 0, cmdline, 0, 0, false, 0, 0, 0, 0, pi
            ));
            let hproc = crate::HANDLE::from_raw(ctx.memory.read::<u32>(pi));
            let hthr = crate::HANDLE::from_raw(ctx.memory.read::<u32>(pi + 4));

            // Parent waits on its named event; child opens and signals it across xproc!
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 5000), 0);
            assert_eq!(WaitForSingleObject(&mut ctx, hproc, 5000), 0);

            assert!(CloseHandle(&mut ctx, hthr));
            assert!(CloseHandle(&mut ctx, hproc));
            assert!(CloseHandle(&mut ctx, ev));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
