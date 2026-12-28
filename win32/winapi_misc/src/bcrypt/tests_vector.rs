// provenance: clean tools probe bcrypt_vector.c and its recorded runs, Microsoft's bcrypt pages
//! What a key keeps between calls that pass no initialization vector, the key property "IV", and
//! a few arguments and properties.
//!
//! Wine: comctl32/testdata/bcrypt_vector.wine.txt and bcrypt_vector.w64.wine.txt are the recorded
//! runs (32-bit and 64-bit) of the probe bcrypt_vector.c, whose inputs `Vectors` has:
//! # bcrypt: build_module Loaded L"C:\\windows\\system32\\bcrypt.dll" at 7B650000: builtin

use super::*;

const WIDTHS: &[bool] = if cfg!(feature = "x64") {
    &[false, true]
} else {
    &[false]
};

/// The three blocks of cipher text the probe decrypts.
const TEXT: u32 = 0x1_1800;

struct Vectors {
    probe: Probe,
    aes: u64,
}

impl Vectors {
    fn new(wide: bool) -> Vectors {
        let mut probe = Probe::new(wide);
        let key: Vec<u8> = (0..32u8)
            .map(|i| i.wrapping_mul(13).wrapping_add(5))
            .collect();
        probe.put(KEY, &key);
        let plain: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(5) ^ 0x5a).collect();
        probe.put(PLAIN, &plain);
        let aes = probe.algorithm("AES", 0);
        Vectors { probe, aes }
    }

    fn new_key(&mut self) -> u64 {
        let (status, key) = self.probe.key(self.aes, KEY, 16);
        assert_eq!(status, 0, "BCryptGenerateSymmetricKey");
        key.unwrap_or_default()
    }

    /// The probe's vector, at IV.
    fn put_vector(&mut self) {
        let vector: Vec<u8> = (0..16u8)
            .map(|i| i.wrapping_mul(3).wrapping_add(0xa0))
            .collect();
        self.probe.put(IV, &vector);
    }

    /// One call, as the probe prints it: status, size and the output.
    fn run(
        &mut self,
        api: Api,
        key: u64,
        input: u32,
        len: u32,
        iv: (u32, u32),
        cap: u32,
    ) -> String {
        let out = if cap == 0 { 0 } else { CIPHER };
        let (status, size) = self.probe.crypt(api, key, input, len, 0, iv, out, cap, 0);
        let shown = if status == 0 && cap != 0 { size } else { 0 };
        format!("{status:x}, {size} {}", hex(&self.probe.get(CIPHER, shown)))
    }

    fn given(&mut self, api: Api, key: u64, input: u32, len: u32) -> String {
        self.put_vector();
        self.run(api, key, input, len, (IV, 16), 96)
    }

    fn none(&mut self, api: Api, key: u64, input: u32, len: u32) -> String {
        self.run(api, key, input, len, (0, 0), 96)
    }

    /// 48 bytes of cipher text at TEXT, from two calls that both pass the vector on.
    fn put_text(&mut self) {
        let key = self.new_key();
        self.given(Api::Encrypt, key, PLAIN, 32);
        let mut text = self.probe.get(CIPHER, 32);
        // The vector now holds the last block: the program hands it back itself.
        self.run(Api::Encrypt, key, PLAIN, 16, (IV, 16), 96);
        text.extend(self.probe.get(CIPHER, 16));
        self.probe.put(TEXT, &text);
    }
}

/// What the recording has after `label`.
fn recorded(wide: bool, label: &str) -> &'static str {
    let recording = if wide {
        include_str!("../comctl32/testdata/bcrypt_vector.w64.wine.txt")
    } else {
        include_str!("../comctl32/testdata/bcrypt_vector.wine.txt")
    };
    let row = recording.lines().find_map(|line| {
        line.strip_prefix(label)
            .and_then(|rest| rest.strip_prefix(": "))
    });
    let Some(row) = row else {
        panic!("no recorded row {label:?}");
    };
    row
}

/// Two calls on a new key, both without a vector: the first starts at zero, the second with the
/// first one's last block.
#[test]
fn a_second_call_without_a_vector_continues_the_first() {
    for &wide in WIDTHS {
        let mut v = Vectors::new(wide);
        let key = v.new_key();
        for label in ["new key, no vector", "again, no vector"] {
            let got = v.none(Api::Encrypt, key, PLAIN, 32);
            assert_eq!(got, recorded(wide, label), "{label}, wide {wide}");
        }
    }
}

/// Only the first call passes the vector; the ones after it continue the chain.
#[test]
fn encryption_without_a_vector_continues_after_a_call_with_one() {
    for &wide in WIDTHS {
        let mut v = Vectors::new(wide);
        let key = v.new_key();
        let got = v.given(Api::Encrypt, key, PLAIN, 32);
        assert_eq!(got, recorded(wide, "vector given"), "wide {wide}");
        for label in ["then none", "and none again"] {
            let got = v.none(Api::Encrypt, key, PLAIN, 16);
            assert_eq!(got, recorded(wide, label), "{label}, wide {wide}");
        }
    }
}

#[test]
fn decryption_without_a_vector_continues_after_a_call_with_one() {
    for &wide in WIDTHS {
        let mut v = Vectors::new(wide);
        v.put_text();
        let key = v.new_key();
        let got = v.given(Api::Decrypt, key, TEXT, 32);
        assert_eq!(got, recorded(wide, "decrypt, vector given"), "wide {wide}");
        let got = v.none(Api::Decrypt, key, TEXT + 32, 16);
        assert_eq!(got, recorded(wide, "decrypt, then none"), "wide {wide}");
    }
}

/// Asking for the size and a refused call don't move the chain on.
#[test]
fn a_size_query_and_a_short_output_leave_the_chain_where_it_was() {
    for &wide in WIDTHS {
        for (name, cap) in [("size query", 0), ("short output", 31)] {
            let mut v = Vectors::new(wide);
            let key = v.new_key();
            v.given(Api::Encrypt, key, PLAIN, 32);
            let got = v.run(Api::Encrypt, key, PLAIN, 32, (0, 0), cap);
            assert_eq!(got, recorded(wide, name), "wide {wide}");
            let label = format!("after a {name}");
            let got = v.none(Api::Encrypt, key, PLAIN, 16);
            assert_eq!(got, recorded(wide, &label), "{label}, wide {wide}");
        }
    }
}

/// BCRYPT_INITIALIZATION_VECTOR ("Contains the initialization vector (IV) for a key"): calls
/// without a vector start there, and setting it again starts over.
#[test]
fn the_iv_property_of_a_key_starts_its_chain() {
    for &wide in WIDTHS {
        let mut v = Vectors::new(wide);
        v.put_text();
        let key = v.new_key();
        let set = |v: &mut Vectors| {
            v.put_vector();
            format!("{:x}", v.probe.set_property(key, "IV", IV, 16))
        };
        assert_eq!(set(&mut v), recorded(wide, "set IV"), "wide {wide}");
        // The key has its own copy.
        v.probe.put(IV, &[0; 16]);
        for (label, len) in [("IV set", 32), ("IV set, next call", 16)] {
            let got = v.none(Api::Encrypt, key, PLAIN, len);
            assert_eq!(got, recorded(wide, label), "{label}, wide {wide}");
        }
        assert_eq!(set(&mut v), recorded(wide, "set IV again"), "wide {wide}");
        let got = v.none(Api::Decrypt, key, TEXT, 32);
        assert_eq!(got, recorded(wide, "IV set, decrypt"), "wide {wide}");
    }
}

#[test]
fn the_iv_property_has_to_be_one_block_long() {
    for &wide in WIDTHS {
        let mut v = Vectors::new(wide);
        let key = v.new_key();
        v.put_vector();
        for len in [15, 17] {
            let got = format!("{:x}", v.probe.set_property(key, "IV", IV, len));
            let label = format!("set IV, {len} bytes");
            assert_eq!(got, recorded(wide, &label), "{label}, wide {wide}");
        }
    }
}

/// BCRYPT_MESSAGE_BLOCK_LENGTH reads as its default, 1, in the modes that don't use it.
#[test]
fn the_message_block_length_can_be_read_in_every_mode() {
    for &wide in WIDTHS {
        for mode in ["ChainingModeCBC", "ChainingModeECB", "ChainingModeGCM"] {
            let mut v = Vectors::new(wide);
            let aes = v.aes;
            assert_eq!(v.probe.set_mode(aes, mode), 0, "{mode}");
            v.probe.put(PROPERTY, &7777u32.to_le_bytes());
            let status = v
                .probe
                .get_property(aes, "MessageBlockLength", PROPERTY, 4, 7777);
            let (size, value) = (v.probe.size(), v.probe.dword_at(PROPERTY));
            let label = format!("MessageBlockLength, {mode}");
            assert_eq!(
                format!("{status:x}, size {size}, {value}"),
                recorded(wide, &label),
                "{label}, wide {wide}"
            );
        }
    }
}

/// A plain hash takes no secret, whatever length goes with the pointer.
#[test]
fn a_plain_hash_refuses_a_secret_of_0_bytes() {
    for &wide in WIDTHS {
        let mut probe = Probe::new(wide);
        let sha1 = probe.algorithm("SHA1", 0);
        let (status, _) = probe.create(sha1, KEY, 0, 0);
        assert_eq!(
            format!("{status:x}"),
            recorded(wide, "secret of 0 bytes, no HMAC"),
            "wide {wide}"
        );
    }
}

/// BCRYPT_BLOCK_SIZE_LIST, from the documentation: "A list of the block lengths supported by an
/// encryption algorithm. This data type is an array of DWORDs." AES has one, 16 bytes (FIPS 197).
/// learn.microsoft.com/en-us/windows/win32/seccng/cng-property-identifiers
/// (bcrypt15's recorded runs answer STATUS_NOT_IMPLEMENTED; the documentation comes first.)
#[test]
fn aes_lists_its_one_block_size() {
    for &wide in WIDTHS {
        let mut v = Vectors::new(wide);
        let aes = v.aes;
        v.probe.put(PROPERTY, &[0xcc; 8]);
        let status = v
            .probe
            .get_property(aes, "BlockSizeList", PROPERTY, 8, 7777);
        assert_eq!((status, v.probe.size()), (0, 4), "wide {wide}");
        assert_eq!(v.probe.dword_at(PROPERTY), 16, "wide {wide}");
    }
}
