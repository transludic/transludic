//! Issue 2186: a module translated without TC_ATOMICS notes itself at init
//! (runtime::interrupt::note_plain_locks), so winapi never runs its plain lock-prefixed
//! read-modify-writes with guest threads in parallel; one translated with it doesn't.

/// gen_init's text for a layout DLL, translated with or without TC_ATOMICS (and loop barriers
/// with it).
fn init_text(atomics: bool) -> String {
    init_text_with(atomics, atomics)
}

fn init_text_with(atomics: bool, barriers: bool) -> String {
    super::ATOMICS_TEST.set(Some(atomics));
    super::LOOP_BARRIER_TEST.set(Some(barriers));
    let (text, _) = super::tests::gen_init_dll(false);
    super::ATOMICS_TEST.set(None);
    super::LOOP_BARRIER_TEST.set(None);
    text
}

const NOTE: &str = "runtime::interrupt::note_plain_locks(env!(\"CARGO_PKG_NAME\"));";

#[test]
fn init_notes_plain_locks_without_tc_atomics() {
    let text = init_text(false);
    assert_eq!(text.matches(NOTE).count(), 1, "{text}");
}

const ATOMIC_NOTE: &str = "runtime::interrupt::note_atomic_locks(env!(\"CARGO_PKG_NAME\"));";

#[test]
fn init_has_no_note_with_tc_atomics() {
    let text = init_text(true);
    assert!(!text.contains("note_plain_locks"), "{text}");
}

/// Issue 2011: the positive note, so a module translated before either note existed (no note at
/// all) is never taken for an atomic one when winapi picks parallel threads by default.
#[test]
fn init_notes_atomic_locks_with_tc_atomics() {
    let text = init_text(true);
    assert_eq!(text.matches(ATOMIC_NOTE).count(), 1, "{text}");
    assert!(!init_text(false).contains("note_atomic_locks"));
}

/// Issue 2011 review: atomic locks without loop barriers note neither, so winapi doesn't make
/// parallel threads the default for a module whose spin loops may never reread memory.
#[test]
fn init_notes_nothing_with_atomics_but_no_loop_barriers() {
    let text = init_text_with(true, false);
    assert!(!text.contains("note_atomic_locks"), "{text}");
    assert!(!text.contains("note_plain_locks"), "{text}");
}
