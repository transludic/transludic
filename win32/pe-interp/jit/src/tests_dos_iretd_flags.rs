//! F25: compiled flat DOS `iretd` (`front_dos.rs::far_ret`) masks popped EFLAGS with the same
//! `POPFD_KEEP & !IF_BIT`, `POPFD_USER | IF_BIT`, and `FIXED_1` masks as DOS `popfd` and the
//! interpreter's `Flags::popped_32(..., true)`.

use crate::tests_ir::tc_blocks;
use crate::{front, ir, llvm};

#[test]
fn dos_iretd_masks_popped_flags_like_popfd() {
    let blocks = tc_blocks(&[(0x1000, &[0xcf])]); // iretd
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form_dos(0x1000, &refs, false).expect("form_dos");
    let (r, st) = front::tcfn::lower(&f);
    assert_eq!(st.fallbacks, 0);
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();

    let has_const = |want: u32| {
        r.blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, ir::Op::Const(c) if *c == want))
    };
    let keep = runtime::Flags::POPFD_KEEP & !runtime::Flags::IF_BIT;
    let user = runtime::Flags::POPFD_USER | runtime::Flags::IF_BIT;
    assert!(has_const(keep), "expected POPFD_KEEP & !IF_BIT ({keep:#x})");
    assert!(has_const(user), "expected POPFD_USER | IF_BIT ({user:#x})");
    assert!(
        has_const(runtime::Flags::FIXED_1),
        "expected FIXED_1 ({:#x})",
        runtime::Flags::FIXED_1
    );
}
