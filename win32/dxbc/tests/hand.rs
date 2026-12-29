//! Tokens built by hand. tests/data/hand.txt has Microsoft's text beside them; `decoding_only` below has
//! what D3DCompiler_43.dll can't print either, with the values the public header gives.

mod common;

use common::*;
use dxbc::enums::*;
use dxbc::opcode::{Kind, Opcode};
use dxbc::operands::Components;
use dxbc::program::*;
use dxbc::text::disassemble;
use dxbc::{Container, Error, Result, Shader};

fn chunk(tag: &[u8; 4], words: &[u32]) -> Vec<u8> {
    let mut out = tag.to_vec();
    out.extend((words.len() as u32 * 4).to_le_bytes());
    out.extend(words.iter().flat_map(|w| w.to_le_bytes()));
    out
}

/// A container of these chunks, its checksum left zero.
fn container(chunks: &[Vec<u8>]) -> Vec<u8> {
    let table = 32 + 4 * chunks.len();
    let size = table + chunks.iter().map(Vec::len).sum::<usize>();
    let mut out = b"DXBC".to_vec();
    out.extend([0; 16]);
    for word in [1, size as u32, chunks.len() as u32] {
        out.extend(word.to_le_bytes());
    }
    let mut at = table;
    for chunk in chunks {
        out.extend((at as u32).to_le_bytes());
        at += chunk.len();
    }
    out.extend(chunks.concat());
    out
}

fn program(stage: Stage, model: u32, tokens: &[u32]) -> Result<Program> {
    let mut words = vec![(stage as u32) << 16 | model, tokens.len() as u32 + 2];
    words.extend(tokens);
    let data = container(&[chunk(b"SHEX", &words)]);
    decode_unverified(&data).map(|shader| shader.program.unwrap())
}

/// Where the first token after version and length is: container header, one offset, chunk header.
const FIRST: usize = 32 + 4 + 8 + 8;

/// Lines of hand.txt the decoder refuses on purpose, by cause: a value or a bit the header gives no meaning.
/// The DLL prints a placeholder, or passes over it.
const REFUSED: [(&str, usize); 9] = [
    ("opcode token", 11),
    ("operand modifier", 12),
    ("operand's minimum precision", 9),
    ("resinfo return type", 1),
    ("resource dimension", 2),
    ("resource return type", 2),
    ("sampleinfo return type", 2),
    ("sampler mode", 1),
    ("shader message", 1),
];

fn refused(error: &Error, text: &str) -> Option<&'static str> {
    let (what, on_purpose) = match *error {
        Error::Value { what, value, .. } => (
            what,
            match what {
                "resource dimension" => text.contains("<unknown dimension>"),
                "resource return type" => text.contains("<unknown resource return type>"),
                "sampler mode" => text == "dcl_sampler s3",
                "resinfo return type" => value == 3,
                "sampleinfo return type" => value == 2 || value == 3,
                "operand's minimum precision" => value == 3,
                "operand modifier" => value == 4,
                "shader message" => text.starts_with("<unknown> "),
                _ => false,
            },
        ),
        // The bit that says zero or nonzero, on an opcode that tests nothing.
        Error::ReservedBits { what, token, .. } => (what, token & 0x4_0000 != 0),
        _ => return None,
    };
    on_purpose.then_some(what)
}

#[test]
fn text_as_microsoft() {
    let text = read_text(&data().join("hand.txt"));
    let mut wrong = Vec::new();
    let mut lines = 0;
    let mut refusals = std::collections::BTreeMap::new();
    let (mut stage, mut model, mut whole) = (Stage::Pixel, 0, false);
    let (mut tokens, mut expected) = (Vec::new(), String::new());
    for line in text
        .lines()
        .filter(|line| !line.starts_with('#'))
        .chain(["[end]"])
    {
        let ends = line.starts_with('[');
        if (ends || !whole) && !tokens.is_empty() {
            let ours = program(stage, model, &tokens).map(|program| disassemble(&program));
            match ours {
                Ok(ours) if ours.split_once('\n').unwrap().1 == expected => {}
                ours => match ours.as_ref().err().map(|e| refused(e, expected.trim_end())) {
                    Some(Some(cause)) => *refusals.entry(cause).or_insert(0) += 1,
                    _ => wrong.push(format!(
                        "{tokens:x?}: ours {ours:?}, Microsoft's {expected:?}"
                    )),
                },
            }
            tokens.clear();
            expected.clear();
        }
        if ends {
            let words: Vec<&str> = line.trim_matches(['[', ']']).split(' ').collect();
            let [name, major, minor, rest @ ..] = words.as_slice() else {
                continue;
            };
            stage = Stage::from_number(
                ["ps", "vs", "gs", "hs", "ds", "cs"]
                    .iter()
                    .position(|s| s == name)
                    .unwrap() as u32,
            )
            .unwrap();
            model = major.parse::<u32>().unwrap() << 4 | minor.parse::<u32>().unwrap();
            whole = !rest.is_empty();
            continue;
        }
        let (hex, line) = line.split_once('|').unwrap();
        tokens.extend(
            hex.split(' ')
                .map(|word| u32::from_str_radix(word, 16).unwrap()),
        );
        expected += &line.replace("\\n\u{20}", "\n ");
        expected.push('\n');
        lines += 1;
    }
    assert!(lines > 3000, "only {lines} lines");
    let first: Vec<_> = wrong.iter().take(60).cloned().collect();
    assert!(
        wrong.is_empty(),
        "{} of {lines} lines\n{}",
        wrong.len(),
        first.join("\n")
    );
    assert_eq!(refusals.into_iter().collect::<Vec<_>>(), REFUSED);
}

/// The one instruction in `tokens`.
fn instruction(tokens: &[u32]) -> Instruction {
    let program = program(Stage::Compute, 0x51, tokens).unwrap();
    assert_eq!(program.items.len(), 1);
    program.instructions().next().unwrap().clone()
}

fn declaration(model: u32, tokens: &[u32]) -> Declaration {
    let program = program(Stage::Compute, model, tokens).unwrap();
    assert_eq!(program.items.len(), 1);
    program.declarations().next().unwrap().clone()
}

// Decoding only from here on: nothing we may run prints or makes these.

/// The opcodes of Direct3D 11.1 with doubles and msad: operands in registers, counted by the table.
#[test]
fn decoding_only_opcodes_of_11_1() {
    for (number, operands) in [
        (210, 3),
        (211, 4),
        (212, 2),
        (213, 4),
        (214, 2),
        (215, 2),
        (216, 2),
        (217, 2),
    ] {
        let mut tokens = vec![number | (1 + 2 * operands) << 24, 0x0010_00f2, 0];
        for register in 1..operands {
            tokens.extend([0x0010_0e46, register]);
        }
        let instruction = instruction(&tokens);
        assert_eq!(instruction.opcode as u32, number);
        assert_eq!(instruction.operands.len(), operands as usize);
        let extra = [
            &[number | (3 + 2 * operands) << 24],
            &tokens[1..],
            &[0x0010_0e46, 9],
        ]
        .concat();
        let error = program(Stage::Compute, 0x50, &extra).unwrap_err();
        assert!(
            matches!(error, Error::OperandCount { offset: FIRST, .. }),
            "{error}"
        );
    }
}

/// The opcodes of tiled resources: any operands, because no source says which they have.
#[test]
fn decoding_only_opcodes_with_feedback() {
    for number in 219..=234 {
        let instruction = instruction(&[number | 5 << 24, 0x0010_00f2, 0, 0x0010_0e46, 1]);
        assert_eq!(
            (instruction.opcode as u32, instruction.operands.len()),
            (number, 2)
        );
        assert_eq!(instruction.operand_type(0), None);
    }
}

#[test]
fn every_opcode_of_the_header() {
    let numbers: Vec<u32> = (0..0x800)
        .filter(|&n| Opcode::from_number(n).is_some())
        .collect();
    // D3D10_SB_OPCODE_TYPE names 0 to 234 but for 107, 112, 209 and 218, which it calls reserved.
    let expected: Vec<u32> = (0..=234)
        .filter(|n| ![107, 112, 209, 218].contains(n))
        .collect();
    assert_eq!(numbers, expected);
    for number in [107, 112, 209, 218, 235, 0x7ff] {
        let error = program(Stage::Vertex, 0x40, &[0x0100_003e, number | 1 << 24]).unwrap_err();
        assert_eq!(
            error,
            Error::Opcode {
                offset: FIRST + 4,
                opcode: number
            }
        );
    }
    for opcode in Opcode::ALL {
        let info = opcode.info();
        assert_eq!(
            info.kind == Kind::Declaration,
            info.name.starts_with("dcl_"),
            "{}",
            info.name
        );
    }
}

#[test]
fn decoding_only_minimum_precision() {
    for (number, precision) in [
        (0, MinPrecision::Default),
        (1, MinPrecision::Float16),
        (2, MinPrecision::Float2_8),
        (4, MinPrecision::Sint16),
        (5, MinPrecision::Uint16),
    ] {
        let mov = [
            54 | 6 << 24,
            0x0010_00f2,
            0,
            0x8010_0e46,
            1 | 1 << 6 | number << 14,
            2,
        ];
        let source = instruction(&mov).operands[1].clone();
        assert_eq!(
            (source.min_precision, source.modifier),
            (precision, Modifier::Neg)
        );
        assert_eq!(source.register(), Some(2));
    }
    let error = program(
        Stage::Pixel,
        0x50,
        &[54 | 6 << 24, 0x0010_00f2, 0, 0x8010_0e46, 1 | 3 << 14, 2],
    );
    assert!(
        matches!(error, Err(Error::Value { value: 3, .. })),
        "{error:?}"
    );
}

/// The order of the two words is Microsoft's comment in the header, unproven by any shader.
#[test]
fn decoding_only_wide_indices() {
    let wide = instruction(&[54 | 6 << 24, 0x0010_00f2, 0, 0x0050_0e46, 1, 2]);
    assert_eq!(wide.operands[1].indices[0].offset, 0x1_0000_0002);
    assert_eq!(wide.operands[1].register(), None);
    let relative = instruction(&[
        54 | 8 << 24,
        0x0010_00f2,
        0,
        0x0110_3e46,
        0,
        2,
        0x0010_001a,
        7,
    ]);
    let index = &relative.operands[1].indices[0];
    let register = index.relative.as_ref().unwrap();
    assert_eq!((index.offset, register.register()), (2, Some(7)));
    assert_eq!(register.components, Components::Select(1));
}

/// Model 5.1 gives a range of slots and a space where the older ones have a register.
#[test]
fn decoding_only_declarations_of_5_1() {
    let binding = Binding {
        id: 3,
        first: 4,
        last: 9,
        space: 7,
    };
    let returns = [ReturnType::Float; 4];
    let dimension = ResourceDimension::Texture2D;
    let globally_coherent = false;
    // The operand of each file with three indices, then what follows it.
    let resource = |opcode: u32, rest: &[u32]| [&[opcode, 0x0030_7e46, 3, 4, 9], rest].concat();
    let view = |opcode: u32, rest: &[u32]| [&[opcode, 0x0031_ee46, 3, 4, 9], rest].concat();
    let cases = [
        (
            [0x0700_0859, 0x0030_8e46, 3, 4, 9, 12, 7].to_vec(),
            Declaration::ConstantBuffer {
                binding,
                rows: 12,
                dynamic: true,
            },
        ),
        (
            [0x0600_005a, 0x0030_6e46, 3, 4, 9, 7].to_vec(),
            Declaration::Sampler {
                binding,
                mode: SamplerMode::Default,
            },
        ),
        (
            resource(0x0700_1858, &[0x5555, 7]),
            Declaration::Resource {
                binding,
                dimension,
                samples: 0,
                returns,
            },
        ),
        (
            resource(0x0600_00a1, &[7]),
            Declaration::ResourceRaw { binding },
        ),
        (
            resource(0x0700_00a2, &[16, 7]),
            Declaration::ResourceStructured {
                binding,
                stride: 16,
            },
        ),
        (
            view(0x0700_189c, &[0x5555, 7]),
            Declaration::UavTyped {
                binding,
                dimension,
                returns,
                globally_coherent,
            },
        ),
        (
            view(0x0600_009d, &[7]),
            Declaration::UavRaw {
                binding,
                globally_coherent,
            },
        ),
        (
            view(0x0780_009e, &[16, 7]),
            Declaration::UavStructured {
                binding,
                stride: 16,
                globally_coherent,
                counter: true,
            },
        ),
    ];
    for (tokens, expected) in cases {
        assert_eq!(declaration(0x51, &tokens), expected);
        let error = program(Stage::Compute, 0x50, &tokens).unwrap_err();
        assert!(
            matches!(error, Error::Value { offset, .. } if offset == FIRST + 4),
            "{error}"
        );
    }
}

/// The example on learn.microsoft.com/windows/win32/direct3dhlsl/bytecode-changes-in-sm5-1: the text is the
/// page's, the tokens are ours after the page's description of them.
#[test]
fn text_of_5_1_as_documented() {
    let programs: [(&[u32], &str); 7] = [
        (
            &[0x0600_005a, 0x0030_6e46, 0, 5, 5, 0],
            "dcl_sampler s0[5:5], mode_default, space=0",
        ),
        (
            &[0x0700_1858, 0x0030_7e46, 0, 5, 5, 0x5555, 0],
            "dcl_resource_texture2d (float,float,float,float) t0[5:5], space=0",
        ),
        (
            &[0x0700_1858, 0x0030_7e46, 1, 10, u32::MAX, 0x5555, 0],
            "dcl_resource_texture2d (float,float,float,float) t1[10:*], space=0",
        ),
        (
            &[0x0700_1858, 0x0030_7e46, 2, 0, 7, 0x5555, 1],
            "dcl_resource_texture2d (float,float,float,float) t2[0:7], space=1",
        ),
        (
            &[
                0x0b00_0045,
                0x0010_00f2,
                0,
                0x0010_1046,
                0,
                0x0020_7e46,
                0,
                0,
                0x0020_6000,
                0,
                5,
            ],
            "sample r0.xyzw, v0.xyxx, t0[0].xyzw, s0[5]",
        ),
        (
            &[
                0x0d00_0045,
                0x0010_00f2,
                1,
                0x0010_0046,
                0,
                0x0620_7e46,
                2,
                0,
                0x0010_000a,
                1,
                0x0020_6000,
                0,
                5,
            ],
            "sample r1.xyzw, r0.xyxx, t2[r1.x + 0].xyzw, s0[5]",
        ),
        (
            &[
                0x0d00_0045,
                0x0010_00f2,
                1,
                0x0010_0046,
                0,
                0x0620_7e46,
                1,
                10,
                0x0010_000a,
                1,
                0x0020_6000,
                0,
                5,
            ],
            "sample r1.xyzw, r0.xyxx, t1[r1.x + 10].xyzw, s0[5]",
        ),
    ];
    for (tokens, line) in programs {
        let program = program(Stage::Pixel, 0x51, tokens).unwrap();
        assert_eq!(disassemble(&program), format!("ps_5_1\n{line}\n"));
    }
}

#[test]
fn decoding_only_flags_of_11_1() {
    let Declaration::GlobalFlags(flags) = declaration(0x50, &[0x0107_806a]) else {
        panic!()
    };
    let expected = GlobalFlags {
        skip_optimization: true,
        minimum_precision: true,
        double_extensions: true,
        shader_extensions: true,
        ..GlobalFlags::default()
    };
    assert_eq!(flags, expected);
}

/// ISG1, OSG1 and PSG1: a stream in front of the 24 bytes, a minimum precision behind.
#[test]
fn decoding_only_signatures_with_precision() {
    let element = [1, 40, 5, 6, 3, 2, 0x0103, 2];
    let words = [
        &[1, 8],
        element.as_slice(),
        &[u32::from_le_bytes(*b"AB\0\0")],
    ]
    .concat();
    for tag in [b"ISG1", b"OSG1", b"PSG1"] {
        let data = container(&[chunk(tag, &words)]);
        let shader = decode_unverified(&data).unwrap();
        let all = [shader.inputs, shader.outputs, shader.patch_constants].concat();
        let [element] = all.as_slice() else {
            panic!("{all:?}")
        };
        assert_eq!(
            (
                element.name.as_str(),
                element.semantic_index,
                element.system_value
            ),
            ("AB", 5, 6)
        );
        assert_eq!((element.stream, element.register), (1, 2));
        assert_eq!((element.mask, element.read_write_mask), (3, 1));
        assert_eq!(
            element.component_type,
            dxbc::signature::ComponentType::Float32
        );
        assert_eq!(
            element.min_precision,
            dxbc::signature::SignaturePrecision::Float2_8
        );
    }
}

/// What must be refused, with the place and the cause.
#[test]
fn refusals() {
    use Error::*;
    let cases: [(&[u32], Error); 16] = [
        (
            &[0x0000_003e],
            Length {
                offset: FIRST,
                value: 0,
                what: "length of an instruction",
            },
        ),
        (
            &[0x0200_003e],
            Truncated {
                offset: FIRST,
                what: "the end of an instruction",
            },
        ),
        (
            &[0x0200_003e, 0],
            Value {
                offset: FIRST + 4,
                value: 0,
                what: "",
            },
        ),
        (
            &[0x0200_0068],
            Truncated {
                offset: FIRST,
                what: "the end of an instruction",
            },
        ),
        (
            &[0x0300_0068, 1, 2],
            Length {
                offset: FIRST,
                value: 3,
                what: "length of its opcode",
            },
        ),
        (
            &[0x0100_0068],
            Truncated {
                offset: FIRST + 4,
                what: "a count of registers",
            },
        ),
        (
            &[0x0180_003e],
            ReservedBits {
                offset: FIRST,
                token: 0x0180_003e,
                what: "opcode token",
            },
        ),
        (
            &[0x0000_1835, 1],
            Length {
                offset: FIRST + 4,
                value: 1,
                what: "custom data's length",
            },
        ),
        (
            &[0x0000_1835, 3, 0],
            Length {
                offset: FIRST,
                value: 1,
                what: "end of an immediate constant buffer",
            },
        ),
        (
            &[0x0000_3035, 2],
            Value {
                offset: FIRST,
                value: 6,
                what: "class of custom data",
            },
        ),
        (
            &[0x0300_0036, 0x0010_00f2, 0],
            OperandCount {
                offset: FIRST,
                opcode: "mov",
                expected: 2,
                found: 1,
            },
        ),
        // operand type 41, three components, selection mode 3, a swizzle's bits in a mask
        (
            &[0x0200_0004, 0x0002_9000],
            Value {
                offset: FIRST + 4,
                value: 41,
                what: "operand type",
            },
        ),
        (
            &[0x0200_0004, 0x0000_a003],
            Value {
                offset: FIRST + 4,
                value: 3,
                what: "component count",
            },
        ),
        (
            &[0x0200_0004, 0x0000_a00e],
            Value {
                offset: FIRST + 4,
                value: 3,
                what: "component selection mode",
            },
        ),
        (
            &[0x0200_0004, 0x0000_af02],
            ReservedBits {
                offset: FIRST + 4,
                token: 0xaf02,
                what: "operand's component selection",
            },
        ),
        (
            &[0x0200_0004, 0x0040_a000],
            ReservedBits {
                offset: FIRST + 4,
                token: 0x0040_a000,
                what: "operand (an index it doesn't have)",
            },
        ),
    ];
    for (tokens, expected) in cases {
        let error = program(Stage::Vertex, 0x40, tokens).unwrap_err();
        if tokens == [0x0200_003e, 0] {
            // A register r without an index is an operand, but ret has none.
            assert_eq!(
                error,
                OperandCount {
                    offset: FIRST,
                    opcode: "ret",
                    expected: 0,
                    found: 1
                }
            );
        } else {
            assert_eq!(error, expected, "{tokens:x?}");
        }
    }
    // The long form of a length.
    let long = "a long declaration's length";
    let cases: [(&[u32], Error); 9] = [
        (
            &[0x8000_0091],
            Truncated {
                offset: FIRST + 4,
                what: long,
            },
        ),
        (
            &[0x8000_0091, 0, 2, 0],
            Length {
                offset: FIRST + 4,
                value: 0,
                what: long,
            },
        ),
        (
            &[0x8000_0092, 1, 2, 0],
            Length {
                offset: FIRST + 4,
                value: 1,
                what: long,
            },
        ),
        // One token more than there is, and as many as there can be.
        (
            &[0x8000_0091, 5, 2, 0],
            Truncated {
                offset: FIRST,
                what: "the end of an instruction",
            },
        ),
        (
            &[0x8000_0091, u32::MAX, 2, 0],
            Truncated {
                offset: FIRST,
                what: "the end of an instruction",
            },
        ),
        // The declaration's own counts say two entries, the length says one.
        (
            &[0x8000_0091, 5, 2, 2, 0],
            Truncated {
                offset: FIRST + 16,
                what: "a list's end",
            },
        ),
        // The length says three tokens more than the counts: Microsoft's text leaves them out.
        (
            &[0x8000_0091, 8, 2, 1, 0, 0, 0, 0],
            Length {
                offset: FIRST,
                value: 8,
                what: "length of its opcode",
            },
        ),
        // No other declaration has the form, nor does an instruction.
        (
            &[0x8200_0068, 4],
            ReservedBits {
                offset: FIRST,
                token: 0x8200_0068,
                what: "opcode token of a declaration",
            },
        ),
        (
            &[0x8100_003e, 2],
            Truncated {
                offset: FIRST + 4,
                what: "an extended opcode token",
            },
        ),
    ];
    for (tokens, expected) in cases {
        let error = program(Stage::Pixel, 0x50, tokens).unwrap_err();
        assert_eq!(error, expected, "{tokens:x?}");
    }

    // An index in an index in an index...
    let mut tokens = vec![0x0010_00f2, 0];
    tokens.extend([0x0090_000a; 12]);
    tokens.extend([0x0010_000a, 0]);
    let mov = [&[54 | (tokens.len() as u32 + 1) << 24], tokens.as_slice()].concat();
    let error = program(Stage::Vertex, 0x40, &mov).unwrap_err();
    assert!(
        matches!(
            error,
            Nesting {
                what: "operand indices",
                ..
            }
        ),
        "{error}"
    );
}

/// Function tables around the border of the seven bits: 127 tokens in the short form, and 127 to 129 in the
/// long one with the seven bits as the compiler leaves them.
#[test]
fn lengths_around_127() {
    let table = |head: &[u32], bodies: u32| {
        let mut tokens = [head, &[2, bodies]].concat();
        tokens.extend(0..bodies);
        let Declaration::FunctionTable { id, bodies } = declaration(0x50, &tokens) else {
            panic!("{tokens:x?}")
        };
        assert_eq!(id, 2);
        bodies
    };
    assert_eq!(table(&[0x7f00_0091], 124), Vec::from_iter(0..124));
    for length in [127, 128, 129] {
        let head = [0x8000_0091 | (length & 0x7f) << 24, length];
        assert_eq!(table(&head, length - 4), Vec::from_iter(0..length - 4));
    }
}

/// The offset beside a register is signed, in one word as in two; alone it is a number of 32 or 64 bits.
#[test]
fn signed_offsets() {
    let index = |form: u32, words: &[u32]| {
        let tokens = [&[0x0010_0e46 | form << 22], words].concat();
        let mov = [
            &[54 | (tokens.len() as u32 + 3) << 24, 0x0010_00f2, 0],
            &tokens[..],
        ]
        .concat();
        instruction(&mov).operands[1].indices[0].clone()
    };
    let register = [0x0010_000a, 1];
    for (words, expected) in [
        (vec![0xffff_ffff], -1),
        (vec![0x8000_0000], i64::from(i32::MIN)),
        (vec![0x7fff_ffff], i64::from(i32::MAX)),
        (vec![0xffff_ffff, 0xffff_fffe], -2),
        (vec![0, 0xffff_ffff], 0xffff_ffff),
    ] {
        let form = if words.len() == 1 { 3 } else { 4 };
        let index = index(form, &[&words[..], &register].concat());
        assert_eq!((index.offset, index.constant()), (expected, None));
        assert!(index.relative.is_some());
    }
    let alone = index(0, &[0xffff_ffff]);
    assert_eq!(
        (alone.offset, alone.constant()),
        (0xffff_ffff, Some(u32::MAX))
    );
}

/// Without a limit the text of a damaged file could be out of all proportion to it: at 300 levels Microsoft's
/// has 598 blanks. "Behavior of control flow instructions beyond 64 levels deep (per subroutine) is
/// undefined" (the page of if), so what is deeper is printed like the 64th.
#[test]
fn text_of_deep_nesting() {
    let depth = 300;
    let mut tokens = [0x0304_001f, 0x4001, 0].repeat(depth);
    tokens.push(0x0100_003a);
    tokens.extend(vec![0x0100_0015; depth]);
    let text = disassemble(&program(Stage::Pixel, 0x50, &tokens).unwrap());
    let blanks: Vec<usize> = text
        .lines()
        .skip(1)
        .map(|line| line.len() - line.trim_start().len())
        .collect();
    let indent = |level: usize| 2 * level.min(64);
    let expected: Vec<usize> = (0..=depth).chain((0..depth).rev()).map(indent).collect();
    assert_eq!(blanks, expected);
}

#[test]
fn containers() {
    let ret = chunk(b"SHDR", &[0x0001_0040, 3, 0x0100_003e]);
    let own = |tag: &[u8; 4]| chunk(tag, &[1, 2]);
    // Unknown chunks come back as they are.
    let all = container(&[
        own(b"SHPR"),
        ret.clone(),
        own(b"SDBG"),
        own(b"Aon9"),
        own(b"????"),
        own(b"SFI0"),
    ]);
    let shader = decode_unverified(&all).unwrap();
    let tags: Vec<_> = shader.others.iter().map(|chunk| chunk.tag).collect();
    assert_eq!(tags, [*b"SHPR", *b"SDBG", *b"Aon9", *b"????"]);
    assert!(
        shader
            .others
            .iter()
            .all(|c| c.data == [1, 0, 0, 0, 2, 0, 0, 0])
    );
    assert_eq!(shader.requires, 0x2_0000_0001);

    let twice = container(&[ret.clone(), ret.clone()]);
    assert!(matches!(
        decode_unverified(&twice),
        Err(Error::DuplicateChunk {
            tag: [b'S', b'H', b'D', b'R'],
            ..
        })
    ));
    let mut shared = container(&[ret.clone(), ret.clone()]);
    shared.copy_within(32..36, 36);
    assert_eq!(
        decode_unverified(&shared),
        Err(Error::ChunkOverlap { offset: 40 })
    );
    let mut inside = container(std::slice::from_ref(&ret));
    inside[32] = 28;
    assert!(decode_unverified(&inside).is_err());

    assert_eq!(
        Shader::decode(b"DXBD0123"),
        Err(Error::Magic {
            offset: 0,
            value: 0x4442_5844
        })
    );
    let zero = container(&[ret]);
    assert!(
        matches!(Shader::decode(&zero), Err(Error::Checksum { offset: 4, stored, .. }) if stored == [0; 16])
    );
}

/// Stripped shaders have the signatures and the program and nothing else: each recorded one without its other
/// chunks must give the same, and the rest as absent.
#[test]
fn signatures_and_program_alone() {
    let mut with_signatures = 0;
    for file in files(&data().join("shaders"), "dxbc") {
        let bytes = std::fs::read(&file).unwrap();
        let whole = decode_unverified(&bytes).unwrap();
        let chunks: Vec<_> = Container::parse_unverified(&bytes)
            .unwrap()
            .chunks
            .iter()
            .filter(|c| [b"ISGN", b"OSGN", b"OSG5", b"PCSG", b"SHDR", b"SHEX"].contains(&&c.tag))
            .map(|c| [&c.tag[..], &(c.data.len() as u32).to_le_bytes(), c.data].concat())
            .collect();
        let stripped = container(&chunks);
        let shader = decode_unverified(&stripped).unwrap();
        assert!(shader.resources.is_none() && shader.stats.is_none());
        assert!(shader.others.is_empty() && shader.requires == 0);
        assert_eq!(shader.inputs, whole.inputs);
        assert_eq!(shader.outputs, whole.outputs);
        assert_eq!(shader.patch_constants, whole.patch_constants);
        let text = |shader: &Shader| disassemble(shader.program.as_ref().unwrap());
        assert_eq!(text(&shader), text(&whole));
        with_signatures += usize::from(!shader.inputs.is_empty() && !shader.outputs.is_empty());
    }
    assert!(with_signatures > 0);
}
