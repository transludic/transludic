// provenance: clean FIPS 197, NIST SP 800-38A, the GCM specification's test cases
//! Published vectors. The inputs are those of the documents; where a document's output is long,
//! the expected bytes were recomputed with an independent implementation.

use super::*;

fn unhex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).unwrap_or_default();
            u8::from_str_radix(pair, 16).unwrap_or_default()
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn key(text: &str) -> Aes {
    let Some(aes) = Aes::new(&unhex(text)) else {
        panic!("key {text}");
    };
    aes
}

fn block(text: &str) -> [u8; 16] {
    unhex(text).try_into().unwrap_or_default()
}

#[test]
fn sbox() {
    assert_eq!(SBOX.first(), Some(&0x63));
    assert_eq!(SBOX.get(0x53), Some(&0xed));
    for x in 0..=255u8 {
        assert_eq!(byte_of(&INV_SBOX, byte_of(&SBOX, x)), x);
    }
}

#[test]
fn only_three_key_sizes() {
    for len in 0..40 {
        let made = Aes::new(&vec![1; len]).is_some();
        assert_eq!(made, matches!(len, 16 | 24 | 32), "{len}");
    }
}

/// FIPS 197 appendix C.
#[test]
fn cipher_examples() {
    let plain = block("00112233445566778899aabbccddeeff");
    for (secret, cipher) in [
        (
            "000102030405060708090a0b0c0d0e0f",
            "69c4e0d86a7b0430d8cdb78070b4c55a",
        ),
        (
            "000102030405060708090a0b0c0d0e0f1011121314151617",
            "dda97ca4864cdfe06eaf70a0ec0d7191",
        ),
        (
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            "8ea2b7ca516745bfeafc49904b496089",
        ),
    ] {
        let aes = key(secret);
        assert_eq!(hex(&aes.encrypt(plain)), cipher, "{secret}");
        assert_eq!(aes.decrypt(block(cipher)), plain, "{secret}");
    }
}

/// SP 800-38A appendix F: each mode both ways, in one piece and split after the first block.
#[test]
fn mode_examples() {
    let plain = unhex(concat!(
        "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51",
        "30c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710",
    ));
    let iv = block("000102030405060708090a0b0c0d0e0f");
    let cases: [(&str, [&str; 4]); 3] = [
        (
            "2b7e151628aed2a6abf7158809cf4f3c",
            [
                concat!(
                    "3ad77bb40d7a3660a89ecaf32466ef97f5d3d58503b9699de785895a96fdbaaf",
                    "43b1cd7f598ece23881b00e3ed0306887b0c785e27e8ad3f8223207104725dd4",
                ),
                concat!(
                    "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2",
                    "73bed6b8e3c1743b7116e69e222295163ff1caa1681fac09120eca307586e1a7",
                ),
                concat!(
                    "3b79424c9c0dd436bace9e0ed4586a4f32b9ded50ae3ba69d472e88267fb5052",
                    "70cbad1e257691f7c47c5038297edda32ff26d0ed19174096161ecc14086dd62",
                ),
                concat!(
                    "3b3fd92eb72dad20333449f8e83cfb4ac8a64537a0b3a93fcde3cdad9f1ce58b",
                    "26751f67a3cbb140b1808cf187a4f4dfc04b05357c5d1c0eeac4c66f9ff7f2e6",
                ),
            ],
        ),
        (
            "8e73b0f7da0e6452c810f32b809079e562f8ead2522c6b7b",
            [
                concat!(
                    "bd334f1d6e45f25ff712a214571fa5cc974104846d0ad3ad7734ecb3ecee4eef",
                    "ef7afd2270e2e60adce0ba2face6444e9a4b41ba738d6c72fb16691603c18e0e",
                ),
                concat!(
                    "4f021db243bc633d7178183a9fa071e8b4d9ada9ad7dedf4e5e738763f69145a",
                    "571b242012fb7ae07fa9baac3df102e008b0e27988598881d920a9e64f5615cd",
                ),
                concat!(
                    "cda2521ef0a905ca44cd057cbf0d47a0678a7bcfb6aeaa3047b38936021f48bb",
                    "b63cefdac02b2e840904efce6f4326be228683739063dc30e937ffedd63e3c94",
                ),
                concat!(
                    "cdc80d6fddf18cab34c25909c99a417467ce7f7f81173621961a2b70171d3d7a",
                    "2e1e8a1dd59b88b1c8e60fed1efac4c9c05f9f9ca9834fa042ae8fba584b09ff",
                ),
            ],
        ),
        (
            "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
            [
                concat!(
                    "f3eed1bdb5d2a03c064b5a7e3db181f8591ccb10d410ed26dc5ba74a31362870",
                    "b6ed21b99ca6f4f9f153e7b1beafed1d23304b7a39f9f3ff067d8d8f9e24ecc7",
                ),
                concat!(
                    "f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d",
                    "39f23369a9d9bacfa530e26304231461b2eb05e2c39be9fcda6c19078c6a9d1b",
                ),
                concat!(
                    "dc1f1a8520a64db55fcc8ac554844e889700adc6e10c63cf2d8cd2d8ce668f3e",
                    "b9191719c47444fb43bff9b9883c2cd051120402009f974998c89d195722a75b",
                ),
                concat!(
                    "dc7e84bfda79164b7ecd8486985d386039ffed143b28b1c832113c6331e5407b",
                    "df10132415e54b92a13ed0a8267ae2f975a385741ab9cef82031623d55b1e471",
                ),
            ],
        ),
    ];
    for (secret, ciphers) in cases {
        let aes = key(secret);
        let modes = [Mode::Ecb, Mode::Cbc, Mode::Cfb8, Mode::Cfb128];
        for (mode, cipher) in modes.into_iter().zip(ciphers) {
            for (decrypt, from, to) in [
                (false, plain.clone(), unhex(cipher)),
                (true, unhex(cipher), plain.clone()),
            ] {
                for split in [0, 16, 48, 64] {
                    let mut data = from.clone();
                    let mut chain = iv;
                    let Some((head, tail)) = data.split_at_mut_checked(split) else {
                        panic!("split {split}");
                    };
                    aes.run(mode, decrypt, &mut chain, head);
                    aes.run(mode, decrypt, &mut chain, tail);
                    assert_eq!(hex(&data), hex(&to), "{secret} {mode:?} {decrypt} {split}");
                }
            }
        }
    }
}

/// The test cases 1 to 6 of the GCM specification: no data, one block, four blocks, additional
/// data with a partial last block, and nonces of 8 and 60 bytes.
#[test]
fn gcm_examples() {
    let cases: [[&str; 6]; 6] = [
        // key, nonce, additional data, plain text, cipher text, tag
        [
            "00000000000000000000000000000000",
            "000000000000000000000000",
            "",
            "",
            "",
            "58e2fccefa7e3061367f1d57a4e7455a",
        ],
        [
            "00000000000000000000000000000000",
            "000000000000000000000000",
            "",
            "00000000000000000000000000000000",
            "0388dace60b6a392f328c2b971b2fe78",
            "ab6e47d42cec13bdf53a67b21257bddf",
        ],
        [
            "feffe9928665731c6d6a8f9467308308",
            "cafebabefacedbaddecaf888",
            "",
            concat!(
                "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72",
                "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255",
            ),
            concat!(
                "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e",
                "21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091473f5985",
            ),
            "4d5c2af327cd64a62cf35abd2ba6fab4",
        ],
        [
            "feffe9928665731c6d6a8f9467308308",
            "cafebabefacedbaddecaf888",
            "feedfacedeadbeeffeedfacedeadbeefabaddad2",
            concat!(
                "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72",
                "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
            ),
            concat!(
                "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e",
                "21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091",
            ),
            "5bc94fbc3221a5db94fae95ae7121a47",
        ],
        [
            "feffe9928665731c6d6a8f9467308308",
            "cafebabefacedbad",
            "feedfacedeadbeeffeedfacedeadbeefabaddad2",
            concat!(
                "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72",
                "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
            ),
            concat!(
                "61353b4c2806934a777ff51fa22a4755699b2a714fcdc6f83766e5f97b6c7423",
                "73806900e49f24b22b097544d4896b424989b5e1ebac0f07c23f4598",
            ),
            "3612d2e79e3b0785561be14aaca2fccb",
        ],
        [
            "feffe9928665731c6d6a8f9467308308",
            concat!(
                "9313225df88406e555909c5aff5269aa6a7a9538534f7da1e4c303d2a318a728",
                "c3c0c95156809539fcf0e2429a6b525416aedbf5a0de6a57a637b39b",
            ),
            "feedfacedeadbeeffeedfacedeadbeefabaddad2",
            concat!(
                "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72",
                "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
            ),
            concat!(
                "8ce24998625615b603a033aca13fb894be9112a5c3a211a8ba262a3cca7e2ca7",
                "01e4a9a4fba43c90ccdcb281d48c7c6fd62875d2aca417034c34aee5",
            ),
            "619cc5aefffe0bfa462af43c1699d050",
        ],
    ];
    for [secret, nonce, aad, plain, cipher, tag] in cases {
        let aes = key(secret);
        for (decrypt, from, to) in [(false, plain, cipher), (true, cipher, plain)] {
            for split in [0, 16, 48] {
                let mut data = unhex(from);
                let mut gcm = Gcm::new(&aes, &unhex(nonce), &unhex(aad));
                let split = split.min(data.len() & !15);
                let Some((head, tail)) = data.split_at_mut_checked(split) else {
                    panic!("split {split}");
                };
                gcm.apply(decrypt, head);
                gcm.apply(decrypt, tail);
                assert_eq!(hex(&data), to, "{secret} {nonce} {decrypt} {split}");
                assert_eq!(hex(&gcm.tag()), tag, "{secret} {nonce} {decrypt} {split}");
            }
        }
    }
}
