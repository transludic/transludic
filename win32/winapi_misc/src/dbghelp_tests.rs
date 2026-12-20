//! dbghelp with no module loaded; expected values from Wine's dbghelp (dlls/dbghelp/tests/dbghelp.c:
//! SymInitialize and SymCleanup succeed, also for a dummy handle; process_find_by_handle's
//! ERROR_INVALID_HANDLE; module_find_by_addr's ERROR_MOD_NOT_FOUND).

use super::*;

fn last(ctx: &mut Context) -> u32 {
    crate::kernel32::GetLastError(ctx)
}

#[test]
fn initialize_cleanup_and_options() {
    let mut ctx = crate::test_util::context();
    let dummy = 0x1234_5670;
    assert!(SymInitialize(&mut ctx, dummy, 0, false));
    // Native returns TRUE for a process already initialized (dbghelp.c SymInitializeW).
    assert!(SymInitialize(&mut ctx, dummy, 0, false));
    assert!(SymCleanup(&mut ctx, dummy));
    assert!(!SymCleanup(&mut ctx, dummy));
    assert_eq!(SymSetOptions(&mut ctx, 0x16), 0x16);
    assert_eq!(SymGetOptions(&mut ctx), 0x16);
}

#[test]
fn lookups_find_no_module() {
    let mut ctx = crate::test_util::context();
    let h = 0x1234_5674;
    // Not initialized: ERROR_INVALID_HANDLE.
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!SymEnumerateModules64(&mut ctx, h, 0x40_1000, 0));
    assert_eq!(last(&mut ctx), 6);
    assert_eq!(SymGetModuleBase64(&mut ctx, h, 0x40_1000), 0);
    assert_eq!(last(&mut ctx), 6);

    assert!(SymInitialize(&mut ctx, h, 0, true));
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(SymEnumerateModules64(&mut ctx, h, 0x40_1000, 0));
    assert_eq!(SymGetModuleBase64(&mut ctx, h, 0x40_1000), 0);
    assert_eq!(last(&mut ctx), 126);
    crate::kernel32::set_last_error(0);
    assert!(!SymGetModuleInfo64(&mut ctx, h, 0x40_1000, 0x3000));
    assert_eq!(last(&mut ctx), 126);
    crate::kernel32::set_last_error(0);
    assert!(!SymFromAddr(&mut ctx, h, 0x40_1000, 0x3000, 0x3100));
    assert_eq!(last(&mut ctx), 126);
    crate::kernel32::set_last_error(0);
    assert_eq!(SymFunctionTableAccess64(&mut ctx, h, 0x40_1000), 0);
    assert_eq!(last(&mut ctx), 126);

    // IMAGEHLP_LINE64 too small: FALSE before the lookup, last error untouched.
    ctx.memory.write::<u32>(0x3200, 20);
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!SymGetLineFromAddr64(
        &mut ctx, h, 0x40_1000, 0x3000, 0x3200
    ));
    assert_eq!(last(&mut ctx), 0xdead_beef);
    ctx.memory.write::<u32>(0x3200, 24);
    assert!(!SymGetLineFromAddr64(
        &mut ctx, h, 0x40_1000, 0x3000, 0x3200
    ));
    assert_eq!(last(&mut ctx), 126);
    assert!(SymCleanup(&mut ctx, h));
}

/// The refusals: StackWalk64 FALSE with the last error untouched (Microsoft: it generally
/// doesn't set one), SearchTreeForFile FALSE, MiniDumpWriteDump FALSE with an HRESULT.
#[test]
fn refusals() {
    let mut ctx = crate::test_util::context();
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!StackWalk64(
        &mut ctx, 0x14c, !0, !1, 0x3000, 0x3400, 0, 0, 0, 0
    ));
    assert_eq!(last(&mut ctx), 0xdead_beef);
    assert!(!SearchTreeForFile(&mut ctx, 0x2000, 0x2100, 0x2200));
    assert!(!MiniDumpWriteDump(&mut ctx, !0, 1, 0x40, 0, 0, 0, 0));
    assert_eq!(last(&mut ctx), 0x8007_0032);
}

/// Wine's dbghelp starts with SYMOPT_UNDNAME (dlls/dbghelp/dbghelp.c: dbghelp_options =
/// SYMOPT_UNDNAME): SymGetOptions before any SymSetOptions is 2. Own process: OPTIONS is global.
#[test]
fn options_start_at_undname() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::options_start_at_undname"),
        || {
            let mut ctx = crate::test_util::context();
            assert_eq!(SymGetOptions(&mut ctx), 2);
        },
    );
}

/// SymGetModuleInfo64 checks SizeOfStruct before it looks up the process: one larger than
/// IMAGEHLP_MODULE64 (1680 bytes on x86) is FALSE with ERROR_MOD_NOT_FOUND ("native returns this
/// error"), even for a process never initialized (Wine: dlls/dbghelp/module.c SymGetModuleInfo64).
#[test]
fn module_info_size_checked_first() {
    let mut ctx = crate::test_util::context();
    let h = 0x1234_5678;
    ctx.memory.write::<u32>(0x2000, 1680 + 8);
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!SymGetModuleInfo64(&mut ctx, h, 0x40_1000, 0x2000));
    assert_eq!(last(&mut ctx), 126);
    // The size itself is accepted: an uninitialized process is then ERROR_INVALID_HANDLE.
    ctx.memory.write::<u32>(0x2000, 1680);
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!SymGetModuleInfo64(&mut ctx, h, 0x40_1000, 0x2000));
    assert_eq!(last(&mut ctx), 6);
}
