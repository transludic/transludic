//! The builtins at reserved guest addresses (0xfafa_00xx): code winapi hands the program an
//! address of (a return address, an exception handler, a vtable slot, a window procedure)
//! without the program importing it. Every block table a program runs with has them: both
//! program::run's (a layout of modules) and lib.rs load_bits' (a single exe), so the guest can
//! call them directly on either path.

use runtime::{CodeMap, ContFn};

const ROWS: [(u32, ContFn); 13] = [
    (
        crate::kernel32::SEH_AFTER_HANDLER,
        crate::kernel32::seh_after_handler,
    ),
    (
        crate::kernel32::SEH_NESTED_HANDLER,
        crate::kernel32::seh_nested_handler,
    ),
    // msvcrt's C++ exception handling: a catch block's return, its nested-exception frame's
    // handler, and type_info's vector deleting destructor (msvcrt/cxx_eh.rs, rtti.rs).
    (
        crate::msvcrt::CXX_AFTER_CATCH,
        crate::msvcrt::cxx_after_catch,
    ),
    (
        crate::msvcrt::CXX_CATCH_NESTED_HANDLER,
        crate::msvcrt::cxx_catch_nested_handler,
    ),
    (
        crate::msvcrt::TYPE_INFO_VECTOR_DTOR,
        crate::msvcrt::type_info_vector_dtor,
    ),
    // The dialog class's window procedure for a program that doesn't import DefDlgProc
    // (user32/dialog.rs).
    (
        crate::user32::DEF_DLG_PROC_A,
        crate::user32::DefDlgProcA_stdcall,
    ),
    (
        crate::user32::DEF_DLG_PROC_W,
        crate::user32::DefDlgProcW_stdcall,
    ),
    (
        crate::kernel32::VEH_AFTER_HANDLER,
        crate::kernel32::veh_after_handler,
    ),
    // The builtin control classes' window procedures (user32/controls.rs).
    (
        crate::user32::LISTBOX_PROC,
        crate::user32::listbox_proc_stdcall,
    ),
    (crate::user32::EDIT_PROC, crate::user32::edit_proc_stdcall),
    (crate::user32::COMBO_PROC, crate::user32::combo_proc_stdcall),
    (
        crate::user32::STATIC_PROC,
        crate::user32::static_proc_stdcall,
    ),
    (
        crate::user32::BUTTON_PROC,
        crate::user32::button_proc_stdcall,
    ),
];

/// The reserved entries.
pub const BLOCKS: CodeMap<ContFn> = CodeMap(&[
    runtime::code_table!(ContFn, ROWS),
    runtime::RETURN_FROM_X86_ROW,
]);

/// Whether `addr` is one of the reserved addresses.
pub fn is_reserved(addr: u32) -> bool {
    BLOCKS.find(addr).is_some()
}

/// A test's `blocks` with the reserved entries added; an address already in `blocks` keeps its
/// entry.
#[cfg(test)]
pub fn with_reserved(mut blocks: Vec<(u32, ContFn)>) -> CodeMap<ContFn> {
    blocks.extend(BLOCKS.iter());
    CodeMap::made(&blocks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime::{Cont, Context};

    fn exe_block(_ctx: &mut Context) -> Cont {
        Cont(exe_block, 0)
    }

    /// A program's tables with the reserved ones, as program::run and load_bits make them:
    /// each reserved address is found, and the program's own blocks still are.
    #[test]
    fn reserved_entries_are_found() {
        let rows: &[(u32, ContFn)] = &[(0x40_1000, exe_block), (0xfafb_0000, exe_block)];
        let t = CodeMap::join([CodeMap::made(rows), BLOCKS]);
        for (a, f) in ROWS.into_iter().chain([(
            runtime::RETURN_FROM_X86_ADDR32,
            Context::return_from_x86 as _,
        )]) {
            let found = t.find(a);
            assert!(
                found.is_some_and(|g| std::ptr::fn_addr_eq(g, f)),
                "{a:#x} missing"
            );
            assert!(is_reserved(a));
        }
        for &(a, _) in rows {
            assert!(
                t.find(a)
                    .is_some_and(|f| std::ptr::fn_addr_eq(f, exe_block as ContFn))
            );
            assert!(!is_reserved(a));
        }
        assert_eq!(t.iter().count(), 2 + ROWS.len() + 1);
    }
}
