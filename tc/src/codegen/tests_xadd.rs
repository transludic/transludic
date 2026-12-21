//! xadd's code (issue 2738: the memory destination is written before the source register, which
//! may be in its address). What tc writes for each form is runtime interp/xadd_tc.txt, which
//! runtime's interp/tests_xadd.rs runs against the host CPU: here, that the file is what tc
//! writes now. TC_BLESS=1 rewrites it.

use super::tests_tcdos::instrs32;

/// The generated code for one instruction of a Windows module.
fn translate(bytes: &[u8], atomics: bool) -> String {
    super::ATOMICS_TEST.set(Some(atomics));
    let (state, i) = instrs32(bytes);
    let mut cg = super::CodeGen::new(&state, false, false, false);
    let r = cg.gen_instr_caught(&i[0]).map(|_| cg.buf.clone());
    super::ATOMICS_TEST.set(None);
    r.unwrap_or_else(|e| panic!("{bytes:02x?}: {e}"))
}

/// tests_xadd.rs's FORMS: the instruction, and whether its destination is memory.
const FORMS: [(&[u8], bool); 9] = [
    (&[0x0f, 0xc1, 0x09], true),
    (&[0x0f, 0xc1, 0x0c, 0x88], true),
    (&[0x0f, 0xc0, 0x09], true),
    (&[0x0f, 0xc0, 0x29], true),
    (&[0x66, 0x0f, 0xc1, 0x09], true),
    (&[0x0f, 0xc1, 0x0b], true),
    (&[0x0f, 0xc1, 0xc0], false),
    (&[0x0f, 0xc1, 0xd1], false),
    (&[0x0f, 0xc0, 0xe0], false),
];

#[test]
fn xadd_code_is_the_executed_one() {
    let mut text = String::new();
    let mut list = String::new();
    for (n, (bytes, mem)) in FORMS.iter().enumerate() {
        let locked = [&[0xf0], *bytes].concat();
        let mut kinds = vec![("plain", *bytes, false)];
        if *mem {
            kinds.push(("lock", &locked, false));
            kinds.push(("atomic", &locked, true));
        }
        for (kind, bytes, atomics) in kinds {
            let body = translate(bytes, atomics);
            text += &format!("pub fn {kind}_{n}(ctx: &mut Context) {{\n{body}}}\n");
            list += &format!("    ({n}, \"{kind}\", {kind}_{n}),\n");
        }
    }
    text += &format!("pub const ALL: &[(usize, &str, fn(&mut Context))] = &[\n{list}];\n");
    let at = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../runtime/src/interp/xadd_tc.txt"
    );
    if std::env::var_os("TC_BLESS").is_some() {
        std::fs::write(at, &text).unwrap();
    }
    let have = include_str!("../../../runtime/src/interp/xadd_tc.txt");
    assert!(
        have == text,
        "runtime/src/interp/xadd_tc.txt isn't what tc writes (TC_BLESS=1 cargo test -p tc xadd):\n{text}"
    );
}
