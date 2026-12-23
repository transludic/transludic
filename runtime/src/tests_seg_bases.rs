//! runtime::dos's selector bases with and without the `seg-bases` feature: the table that
//! IR-compiled code reads (theseus-jit's Op::SegBase, `tcir_seg_bases`) says what `seg_base_of`
//! says, which is 0 for every selector without the feature (deusex-web task 2707).

use std::sync::atomic::Ordering;

use crate::dos::{SEG_BASES, seg_base_of, set_seg_base};

#[test]
fn the_table_is_what_seg_base_of_answers() {
    // No other test's selector: the table is the process's.
    const SEL: u16 = 0xfff8;
    let entry = &SEG_BASES[(SEL >> 3) as usize];
    assert_eq!((seg_base_of(SEL), entry.load(Ordering::Relaxed)), (0, 0));
    set_seg_base(SEL, 0x0012_3400);
    let want = if cfg!(feature = "seg-bases") {
        0x0012_3400
    } else {
        0
    };
    assert_eq!(seg_base_of(SEL), want);
    assert_eq!(entry.load(Ordering::Relaxed), want);
    // The requested privilege level and table bits don't select another entry.
    assert_eq!(seg_base_of(SEL | 7), want);
    set_seg_base(SEL, 0);
    assert_eq!((seg_base_of(SEL), entry.load(Ordering::Relaxed)), (0, 0));
}
