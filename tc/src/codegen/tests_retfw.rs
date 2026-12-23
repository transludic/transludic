//! Rust mode's far return in a flat DOS program (issue 2889): the 66-prefixed forms pop two words,
//! as the interpreter does (runtime interp/tests_retfw.rs, whose expected values are these too:
//! Intel SDM vol. 2B RET, far return to the same privilege level).

use super::tests_sse::function_text_of;

/// `code` in a flat DOS program, function mode.
fn flat_dos(code: &[u8]) -> String {
    let module = crate::WindowsModule {
        bits: 32,
        flat_dos: true,
        ..Default::default()
    };
    function_text_of(module, code)
}

#[test]
fn flat_dos_retfw_pops_two_words() {
    const IP: &str = "mem.read::<u16>(regs.esp) as u32";
    const EIP: &str = "pop32(&mut regs, &mem)";
    // (code, eip, what esp moves by after that: pop32 has moved it 4 already)
    for (code, from, esp) in [
        (&[0x66, 0xcb][..], IP, 4),       // retfw: 4 in all
        (&[0x66, 0xca, 0x08, 0], IP, 12), // retfw 8
        (&[0xcb], EIP, 4),                // retf: 8 in all
        (&[0xca, 0x08, 0x00], EIP, 12),   // retf 8
    ] {
        let text = flat_dos(code);
        let want = format!("let ret = {from}; regs.esp = regs.esp.wrapping_add({esp});");
        assert!(text.contains(&want), "{code:02x?}: no `{want}`:\n{text}");
    }
}

/// The functions themselves are runtime interp/retfw_tc.txt, which runtime's
/// interp/tests_retfw_tc.rs runs (issue 2936): here, that the file is what tc writes now.
/// TC_BLESS=1 rewrites it.
#[test]
fn flat_dos_far_returns_are_the_executed_ones() {
    let mut text = String::new();
    for (name, code) in [
        ("retfw", &[0x66, 0xcb][..]),
        ("retfw_8", &[0x66, 0xca, 0x08, 0]),
        ("retfd", &[0xcb]),
        ("retfd_8", &[0xca, 0x08, 0x00]),
    ] {
        text += &format!("pub mod {name} {{\nuse super::*;\n{}}}\n", flat_dos(code));
    }
    let at = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../runtime/src/interp/retfw_tc.txt"
    );
    if std::env::var_os("TC_BLESS").is_some() {
        std::fs::write(at, &text).unwrap();
    }
    let have = include_str!("../../../runtime/src/interp/retfw_tc.txt");
    assert!(
        have == text,
        "runtime/src/interp/retfw_tc.txt isn't what tc writes (TC_BLESS=1 cargo test -p tc retf):\n{text}"
    );
}
