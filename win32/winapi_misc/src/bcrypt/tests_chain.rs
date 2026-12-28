// provenance: clean tools probe rev_two.c and its recorded runs
//! Which calls move a key's chain on, and what changing the mode does to it.
//!
//! Wine: comctl32/testdata/bcrypt_chain.wine.txt and bcrypt_chain.w64.wine.txt are the recorded
//! runs (32-bit and 64-bit) of the probe, which `replay` repeats line by line:
//! # bcrypt: build_module Loaded L"C:\\windows\\system32\\bcrypt.dll" at 7B570000: builtin

use super::*;

struct Rows {
    v: Vectors,
    lines: Vec<String>,
}

impl Rows {
    fn mode(&mut self, handle: u64, mode: &str) {
        let status = self.v.probe.set_mode(handle, mode);
        self.lines.push(format!("mode {mode}: {status:x}"));
    }

    /// `row` with the probe's vector passed, then `  then none` without one, on a new key.
    fn pair(&mut self, row: &str, api: Api, input: u32, len: u32, cap: u32, flags: u32) {
        let key = self.v.new_key();
        self.v.put_vector();
        let out = if cap == 0 { 0 } else { CIPHER };
        let (status, size) = self
            .v
            .probe
            .crypt(api, key, input, len, 0, (IV, 16), out, cap, flags);
        let shown = if status == 0 && cap != 0 { size } else { 0 };
        let shown = hex(&self.v.probe.get(CIPHER, shown));
        self.lines
            .push(format!("{row}: {status:x}, {size} {shown}"));
        self.none("  then none", key);
    }

    fn none(&mut self, row: &str, key: u64) {
        let got = self.v.none(Api::Encrypt, key, PLAIN, 16);
        self.lines.push(format!("{row}: {got}"));
    }

    fn given(&mut self, row: &str, key: u64) {
        let got = self.v.given(Api::Encrypt, key, PLAIN, 16);
        self.lines.push(format!("{row}: {got}"));
    }

    fn set_iv(&mut self, key: u64) -> u32 {
        self.v.put_vector();
        self.v.probe.set_property(key, "IV", IV, 16)
    }
}

fn replay(wide: bool, mode: &str) -> Vec<String> {
    let mut r = Rows {
        v: Vectors::new(wide),
        lines: vec![format!("== {mode}")],
    };
    let aes = r.v.aes;
    r.mode(aes, mode);
    let key = r.v.new_key();
    r.none("zero chain", key);
    r.pair("size query with a vector", Api::Encrypt, PLAIN, 16, 0, 0);
    r.pair("too small with a vector", Api::Encrypt, PLAIN, 16, 15, 0);
    r.pair("no data with a vector", Api::Encrypt, PLAIN, 0, 96, 0);
    let key = r.v.new_key();
    r.given("the vector's result", key);
    r.pair("15 bytes with a vector", Api::Encrypt, PLAIN, 15, 96, 0);
    r.v.probe.put(TEXT, &[0x11; 32]);
    r.pair("bad padding with a vector", Api::Decrypt, TEXT, 32, 96, 1);

    let key = r.v.new_key();
    let status = r.set_iv(key);
    r.lines.push(format!("set IV: {status:x}"));
    r.mode(key, "ChainingModeCFB");
    r.none("  other mode, none", key);
    let key = r.v.new_key();
    r.set_iv(key);
    r.mode(key, "ChainingModeCBC");
    r.none("IV then CBC, none", key);
    let key = r.v.new_key();
    r.given("one call", key);
    r.mode(key, "ChainingModeECB");
    r.none("  ECB between", key);
    r.mode(key, "ChainingModeCBC");
    r.none("  CBC, none", key);
    r.lines
}

#[test]
fn which_calls_move_the_chain_on() {
    for &wide in WIDTHS {
        let recording = if wide {
            include_str!("../comctl32/testdata/bcrypt_chain.w64.wine.txt")
        } else {
            include_str!("../comctl32/testdata/bcrypt_chain.wine.txt")
        };
        for mode in ["ChainingModeCBC", "ChainingModeCFB"] {
            let head = format!("== {mode}");
            let got = replay(wide, mode);
            // The CFB section is followed by a GCM key's rows, which `take` leaves out.
            let mut expected: Vec<&str> = recording
                .lines()
                .skip_while(|line| *line != head)
                .take(got.len())
                .collect();
            if mode == "ChainingModeCFB" {
                // Ours takes them: its segment is 1 byte (CFB8 in tests_dll.rs). The two values
                // were computed with Python's cryptography package.
                let at = expected
                    .iter()
                    .position(|line| *line == "15 bytes with a vector: c0000206, 15 ");
                let Some(at) = at else {
                    panic!("no recorded row for 15 bytes");
                };
                expected.splice(
                    at..at + 2,
                    [
                        "15 bytes with a vector: 0, 15 143c7b917f7eb872a23aa19f37b1b2",
                        "  then none: 0, 16 de06421c279b4b5812258781dee265a6",
                    ],
                );
            }
            assert_eq!(got, expected, "{mode}, wide {wide}");
        }
    }
}
