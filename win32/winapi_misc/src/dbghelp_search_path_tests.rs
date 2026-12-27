//! Unit tests for dbghelp SymInitializeW and SymGetSearchPath/SymSetSearchPath (A/W).

use super::*;

fn write_wstr(ctx: &mut Context, addr: u32, s: &str) {
    let bytes: Vec<u8> = s
        .encode_utf16()
        .chain([0u16])
        .flat_map(u16::to_le_bytes)
        .collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &bytes));
}

#[test]
fn search_path_default_env_and_set_get() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::search_path_default_env_and_set_get"),
        || {
            let mut ctx = crate::test_util::context();
            let proc = 0x4242;
            let buf = 0x2000;
            let src = 0x2400;

            crate::kernel32::env_set("_NT_SYMBOL_PATH", None);
            crate::kernel32::env_set("_NT_ALT_SYMBOL_PATH", None);

            // Uninitialized process -> FALSE, ERROR_INVALID_HANDLE.
            crate::kernel32::set_last_error(0);
            assert!(!SymGetSearchPath(&mut ctx, proc, buf, 128));
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_HANDLE);
            crate::kernel32::set_last_error(0);
            assert!(!SymSetSearchPath(&mut ctx, proc, 0));
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_HANDLE);

            // SymInitializeW with NULL sets default ".".
            assert!(SymInitializeW(&mut ctx, proc, 0, false));
            assert!(SymGetSearchPath(&mut ctx, proc, buf, 128));
            assert_eq!(ctx.memory.read_str(buf), ".");

            // Set custom ANSI path.
            crate::guest::write_bytes(&mut ctx.memory, src, b"W:\\\0");
            assert!(SymSetSearchPath(&mut ctx, proc, src));
            assert!(SymGetSearchPath(&mut ctx, proc, buf, 128));
            assert_eq!(ctx.memory.read_str(buf), "W:\\");
            assert!(SymGetSearchPathW(&mut ctx, proc, buf, 64));
            assert_eq!(ctx.memory.read_wstr(buf).to_string_lossy(), "W:\\");

            // Reset to default via NULL.
            assert!(SymSetSearchPath(&mut ctx, proc, 0));
            assert!(SymGetSearchPath(&mut ctx, proc, buf, 128));
            assert_eq!(ctx.memory.read_str(buf), ".");

            // With _NT_SYMBOL_PATH.
            crate::kernel32::env_set("_NT_SYMBOL_PATH", Some("X:\\".to_string()));
            assert!(SymSetSearchPath(&mut ctx, proc, 0));
            assert!(SymGetSearchPath(&mut ctx, proc, buf, 128));
            assert_eq!(ctx.memory.read_str(buf), ".;X:\\");

            // With both _NT_SYMBOL_PATH and _NT_ALT_SYMBOL_PATH.
            crate::kernel32::env_set("_NT_ALT_SYMBOL_PATH", Some("Y:\\".to_string()));
            assert!(SymSetSearchPath(&mut ctx, proc, 0));
            assert!(SymGetSearchPath(&mut ctx, proc, buf, 128));
            assert_eq!(ctx.memory.read_str(buf), ".;X:\\;Y:\\");

            // With only _NT_ALT_SYMBOL_PATH.
            crate::kernel32::env_set("_NT_SYMBOL_PATH", None);
            assert!(SymSetSearchPath(&mut ctx, proc, 0));
            assert!(SymGetSearchPath(&mut ctx, proc, buf, 128));
            assert_eq!(ctx.memory.read_str(buf), ".;Y:\\");

            // SymSetSearchPathW and truncation checks.
            write_wstr(&mut ctx, src, "C:\\symbols;D:\\pdb");
            assert!(SymSetSearchPathW(&mut ctx, proc, src));
            assert!(SymGetSearchPath(&mut ctx, proc, buf, 6));
            assert_eq!(ctx.memory.read_str(buf), "C:\\sy");
            assert!(SymGetSearchPathW(&mut ctx, proc, buf, 6));
            assert_eq!(ctx.memory.read_wstr(buf).to_string_lossy(), "C:\\sy");

            // Zero length succeeds without writing.
            ctx.memory.write::<u8>(buf, 0xaa);
            assert!(SymGetSearchPath(&mut ctx, proc, buf, 0));
            assert_eq!(ctx.memory.read::<u8>(buf), 0xaa);

            assert!(SymCleanup(&mut ctx, proc));
        },
    );
}

#[test]
fn sym_initialize_w_uses_explicit_path() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::sym_initialize_w_uses_explicit_path"),
        || {
            let mut ctx = crate::test_util::context();
            let proc = 0x5151;
            let src = 0x2000;
            let buf = 0x2400;

            write_wstr(&mut ctx, src, "E:\\syms");
            assert!(SymInitializeW(&mut ctx, proc, src, false));
            assert!(SymGetSearchPathW(&mut ctx, proc, buf, 64));
            assert_eq!(ctx.memory.read_wstr(buf).to_string_lossy(), "E:\\syms");

            // Re-initializing an already initialized process keeps the existing search path.
            write_wstr(&mut ctx, src, "F:\\other");
            assert!(SymInitializeW(&mut ctx, proc, src, false));
            assert!(SymGetSearchPathW(&mut ctx, proc, buf, 64));
            assert_eq!(ctx.memory.read_wstr(buf).to_string_lossy(), "E:\\syms");

            assert!(SymCleanup(&mut ctx, proc));
        },
    );
}
