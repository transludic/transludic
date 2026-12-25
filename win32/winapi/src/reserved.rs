//! The builtins at reserved guest addresses (0xfafa_00xx): code winapi hands the program an
//! address of (a return address, an exception handler, a vtable slot, a window procedure)
//! without the program importing it. Every block table a program runs with has them: both
//! program::run's (a layout of modules) and lib.rs load_bits' (a single exe), so the guest can
//! call them directly on either path.

use runtime::{ContFn, Context};

/// The reserved entries: (address, builtin).
fn entries() -> [(u32, ContFn); 14] {
    [
        (runtime::RETURN_FROM_X86_ADDR32, Context::return_from_x86),
        (
            crate::kernel32::SEH_AFTER_HANDLER,
            crate::kernel32::seh_after_handler,
        ),
        (
            crate::kernel32::SEH_NESTED_HANDLER,
            crate::kernel32::seh_nested_handler,
        ),
        (
            crate::kernel32::VEH_AFTER_HANDLER,
            crate::kernel32::veh_after_handler,
        ),
        // msvcrt's C++ exception handling: a catch block's return, its nested-exception
        // frame's handler, and type_info's vector deleting destructor (msvcrt/cxx_eh.rs,
        // rtti.rs).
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
    ]
}

/// Whether `addr` is one of the reserved addresses.
pub fn is_reserved(addr: u32) -> bool {
    entries().iter().any(|&(a, _)| a == addr)
}

/// `blocks` with the reserved entries added, sorted by address; an address already in
/// `blocks` keeps its first entry (the program's own code wins).
pub fn with_reserved(mut blocks: Vec<(u32, ContFn)>) -> Vec<(u32, ContFn)> {
    blocks.extend(entries());
    blocks.sort_by_key(|(a, _)| *a);
    blocks.dedup_by_key(|(a, _)| *a);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime::Cont;

    fn exe_block(_ctx: &mut Context) -> Cont {
        Cont(exe_block, 0)
    }

    /// Every reserved address is in the table, in address order, after the program's blocks
    /// (a single exe's table included: load_bits uses this too).
    #[test]
    fn reserved_entries_added_sorted() {
        let t = with_reserved(vec![
            (0x40_1000, exe_block as ContFn),
            (0x40_0000, exe_block),
        ]);
        for (a, f) in entries() {
            let found = t.iter().find(|e| e.0 == a).map(|e| e.1);
            assert!(
                found.is_some_and(|g| std::ptr::fn_addr_eq(g, f)),
                "{a:#x} missing"
            );
            assert!(is_reserved(a));
        }
        assert!(t.windows(2).all(|w| w[0].0 < w[1].0), "not sorted");
        assert!(t.iter().any(|e| e.0 == 0x40_1000));
        assert!(!is_reserved(0x40_1000));
    }

    /// A program block at a reserved address keeps it.
    #[test]
    fn program_block_wins() {
        let a = crate::kernel32::SEH_AFTER_HANDLER;
        let t = with_reserved(vec![(a, exe_block as ContFn)]);
        let f = t.iter().find(|e| e.0 == a).map(|e| e.1);
        assert!(f.is_some_and(|f| std::ptr::fn_addr_eq(f, exe_block as ContFn)));
    }
}
