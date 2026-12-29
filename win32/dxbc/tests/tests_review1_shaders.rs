//! Shaders of the review of ticket 3511, compiled, printed and reflected by Microsoft's D3DCompiler_43.dll
//! (tests/data/review1/recording.txt).

mod common;

use common::*;
use dxbc::Shader;

/// How our reading of the named recordings differs from Microsoft's.
fn wrong(names: &[&str]) -> Vec<String> {
    let mut wrong = Vec::new();
    for name in names {
        let file = data().join("review1").join(format!("{name}.dxbc.bin"));
        let bytes = std::fs::read(&file).unwrap();
        match Shader::decode(&bytes) {
            Ok(shader) => {
                let text = read_text(&file.with_extension("").with_extension("asm.txt"));
                let reflected = read_text(&file.with_extension("").with_extension("refl.txt"));
                let differences = differences(&shader, &text, &reflected);
                wrong.extend(differences.iter().map(|d| format!("{name}: {d}")));
            }
            Err(error) => wrong.push(format!("{name}: {error}")),
        }
    }
    wrong
}

/// A dcl_function_table or dcl_interface of 128 tokens and more has its length in the token behind the
/// opcode token, and bit 31 of the opcode token set; the seven bits in the opcode token hold whatever is
/// left of the length there (130 tokens in ps_classes_125, 134 in ps_methods_130, 256 in ps_classes_251).
/// "There are no bounds to how many function table (ft#) choices can be listed in an interface declaration",
/// says learn.microsoft.com/windows/win32/direct3dhlsl/dcl-interface--sm5---asm-.
#[test]
fn declarations_longer_than_127_tokens() {
    let wrong = wrong(&["ps_classes_125", "ps_classes_251", "ps_methods_130"]);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The types of HLSL's `matrix` and `vector` without arguments, and those with snorm, have no name: the
/// offset is 0, and D3DReflect gives an empty name.
#[test]
fn types_without_a_name() {
    let wrong = wrong(&["ps_unnamed_types"]);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The compiler takes structures 33 deep (and 100 deep). The probe writes types down to depth 16 only, so
/// ours are cut there too.
#[test]
fn structures_nested_33_deep() {
    let file = data().join("review1/vs_nested_33.dxbc.bin");
    let bytes = std::fs::read(&file).unwrap();
    let shader = match Shader::decode(&bytes) {
        Ok(shader) => shader,
        Err(error) => panic!("vs_nested_33: {error}"),
    };
    let depth = |line: &str| {
        let mut words = line.split([' ', '|']);
        let is_type = matches!(words.next(), Some("type"));
        words
            .next()
            .filter(|_| is_type)
            .map_or(0, |d| d.parse::<u32>().unwrap())
    };
    let ours = reflection(&shader);
    let ours: Vec<&str> = ours.lines().filter(|line| depth(line) <= 16).collect();
    let recorded = read_text(&file.with_extension("").with_extension("refl.txt"));
    let recorded: Vec<&str> = recorded
        .lines()
        .filter(|line| !NOT_COMPARED.contains(line))
        .collect();
    assert_eq!(ours, recorded);
}

/// Textures and samplers as members of classes, starting at different slots. This one agrees; no recording
/// in tests/data/shaders tells a variable's first sampler from its first texture.
#[test]
fn slots_of_texture_and_sampler_members() {
    let wrong = wrong(&["ps_member_slots"]);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
