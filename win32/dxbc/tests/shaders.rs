//! The shaders in tests/hlsl, compiled, printed and reflected by Microsoft's D3DCompiler_43.dll
//! (tests/probe; tests/data/recording.txt says how): our text and our reading of the other chunks must say
//! the same.

mod common;

use common::*;
use dxbc::{Error, Shader};

/// The compiler stores another checksum in shaders with printf, errorf or abort, which run only on the
/// debug layer. How it makes that one is unknown, so `Shader::decode` refuses them by name.
const OTHER_CHECKSUM: [&str; 2] = ["ps_abort", "ps_messages"];

#[test]
fn text_and_reflection_as_microsoft() {
    let files = files(&data().join("shaders"), "dxbc");
    let hlsl = common::files(&data().join("../hlsl"), "hlsl");
    assert_eq!(files.len(), hlsl.len(), "every shader has its recording");
    let mut wrong = Vec::new();
    for file in &files {
        let name = file.file_stem().unwrap().to_str().unwrap();
        let bytes = std::fs::read(file).unwrap();
        let checked = Shader::decode(&bytes);
        let shader = if OTHER_CHECKSUM.contains(&name) {
            assert_eq!(checked, Err(Error::DebugChecksum { offset: 4 }), "{name}");
            decode_unverified(&bytes)
        } else {
            checked
        };
        match shader {
            Ok(shader) => {
                let text = read_text(&file.with_extension("asm"));
                let reflected = read_text(&file.with_extension("refl"));
                let differences = differences(&shader, &text, &reflected);
                wrong.extend(differences.iter().map(|d| format!("{name}: {d}")));
            }
            Err(error) => wrong.push(format!("{name}: {error}")),
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} shaders\n{}",
        wrong.len(),
        files.len(),
        wrong.join("\n")
    );
}

/// The error for a shader with messages is for nothing else: not for a damaged shader without any, and not
/// for one with messages that doesn't decode.
#[test]
fn checksums_that_are_wrong() {
    let read = |name: &str| std::fs::read(data().join("shaders").join(name)).unwrap();
    let mut damaged = read("vs_nested_100.dxbc");
    damaged[4] ^= 1;
    assert!(matches!(
        Shader::decode(&damaged),
        Err(Error::Checksum { offset: 4, .. })
    ));

    let mut messages = read("ps_messages.dxbc");
    let chunks = dxbc::Container::parse_unverified(&messages).unwrap().chunks;
    let program = chunks.iter().find(|c| c.tag == *b"SHEX").unwrap().offset;
    messages[program + 8] = 0xff;
    assert!(decode_unverified(&messages).is_err());
    assert!(matches!(
        Shader::decode(&messages),
        Err(Error::Checksum { offset: 4, .. })
    ));
}
