//! Rust mode's far return in a flat DOS program (issue 2889): the 66-prefixed forms pop two words,
//! as the interpreter does (runtime interp/tests_retfw.rs, whose expected values are these too:
//! Intel SDM vol. 2B RET, far return to the same privilege level).

use super::tests_sse::function_text_of;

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
        let module = crate::WindowsModule {
            bits: 32,
            flat_dos: true,
            ..Default::default()
        };
        let text = function_text_of(module, code);
        let want = format!("let ret = {from}; regs.esp = regs.esp.wrapping_add({esp});");
        assert!(text.contains(&want), "{code:02x?}: no `{want}`:\n{text}");
    }
}
