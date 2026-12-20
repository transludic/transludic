//! StackWalk64's machine check. Expected values from Wine: dlls/dbghelp/stack.c StackWalk64
//! (`cpu_find(MachineType)` fails: SetLastError(ERROR_INVALID_PARAMETER), FALSE) and
//! dlls/dbghelp/dbghelp.c dbghelp_cpus (i386, x86_64, arm, arm64: IMAGE_FILE_MACHINE_I386
//! 0x14c, AMD64 0x8664, ARMNT 0x1c4, ARM64 0xaa64, include/winnt.h).

use super::*;

const ERROR_INVALID_PARAMETER: u32 = 87;

fn walk(ctx: &mut Context, machine: u32) -> bool {
    StackWalk64(ctx, machine, !0, !1, 0x3000, 0x3400, 0, 0, 0, 0)
}

#[test]
fn unknown_machine_is_invalid_parameter() {
    let mut ctx = crate::test_util::context();
    // Not IA64 (0x200): Microsoft documents it as a StackWalk64 machine and Wine has no IA64
    // walker, so the two may disagree there and this test takes no side.
    for machine in [0u32, 0x1c0, 0xffff] {
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(!walk(&mut ctx, machine), "machine {machine:#x}");
        assert_eq!(
            crate::kernel32::GetLastError(&mut ctx),
            ERROR_INVALID_PARAMETER,
            "machine {machine:#x}"
        );
    }
}

#[test]
fn known_machines_leave_last_error() {
    let mut ctx = crate::test_util::context();
    for machine in [0x14cu32, 0x8664, 0x1c4, 0xaa64] {
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(!walk(&mut ctx, machine), "machine {machine:#x}");
        assert_eq!(
            crate::kernel32::GetLastError(&mut ctx),
            0xdead_beef,
            "machine {machine:#x}"
        );
    }
}
