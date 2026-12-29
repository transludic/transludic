//! Decoder for compiled Direct3D 10 and 11 shaders: shader models 4.0, 4.1, 5.0 and 5.1.
//!
//! `Shader::decode` takes a DXBC container and gives the program, the signatures, the constant buffers and
//! bindings, and the compiler's counts as plain data. Nothing here knows a backend.
//!
//! The input is untrusted. Whatever the bytes are, the answer is a decoded shader or an error that names a
//! file offset. What the format doesn't define is an error, not a guess; chunks this crate doesn't read are
//! handed out in `Shader::others`, among them IFCE, the class linkage, which stays raw.
//!
//! Nothing checks that the program makes sense: that registers are declared, that every if has its endif,
//! that an operand fits its opcode. A translator has to.
//!
//! # Memory
//!
//! Decoding holds at most 64 bytes for each byte of the input at any moment, and a kilobyte: the result
//! included, the allocator's own overhead not. Two reasons make it hold, one for each kind of chunk:
//! - RDEF and the signatures work with offsets, which can name the same bytes any number of times: names,
//!   default values, tables of variables, members and interfaces, types that share or overlap them. So all
//!   that is built from them is charged to a budget of 64 times the chunk's size before it is allocated
//!   (src/reader.rs), and input that asks for more is `Error::TooMuchData`. Chunks can't share bytes with each
//!   other, so the budgets add up to 64 times the file.
//! - Everything else is read from front to back, each byte once, and no count reserves anything before it is
//!   checked against the bytes that are left. The bound follows from the sizes: the program costs most, and
//!   there an instruction of two tokens with a single operand, 39 bytes for each byte of it.
//!
//! What Microsoft's compiler writes is far away. Of the 64 bytes that a budget has for each byte, the recorded
//! shaders are charged 5 at most; the charges are a little more than what is held, which is 4. A whole shader
//! holds up to 11 bytes for each byte, one with many short functions (tests/memory.rs).
//!
//! Nothing recurses but an operand's index inside an index, which ends after eight. The types are one table:
//! dropping, comparing or printing them takes no more stack than it does for any other Vec.
//!
//! # Shaders with printf, errorf and abort
//!
//! Microsoft's compiler stores another checksum in these (tests/data/shaders: ps_messages, ps_abort). No
//! source we may use says how it is made, and accepting them unchecked would mean accepting any damage to
//! them. So `Shader::decode` refuses them, with an error of their own, `Error::DebugChecksum`: the caller can
//! log the case by its name, and one who wants the shader all the same has `Container::parse_unverified` and
//! `Shader::from_container`.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::unwrap_used
    )
)]

pub mod checksum;
pub mod container;
pub mod enums;
pub mod error;
pub mod opcode;
pub mod operands;
pub mod program;
pub mod rdef;
mod reader;
pub mod signature;
pub mod stat;
pub mod text;
mod tokens;

pub use container::{Chunk, Container};
pub use error::{Error, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct Shader<'a> {
    /// SHDR or SHEX. A container may be without: effects keep signatures in one of their own.
    pub program: Option<program::Program>,
    /// ISGN or ISG1.
    pub inputs: Vec<signature::Element>,
    /// OSGN, OSG5 or OSG1.
    pub outputs: Vec<signature::Element>,
    /// PCSG or PSG1: what a hull shader writes and a domain shader reads once for a patch.
    pub patch_constants: Vec<signature::Element>,
    /// RDEF. Absent when it was stripped.
    pub resources: Option<rdef::Resources>,
    /// STAT, likewise.
    pub stats: Option<stat::Stats>,
    /// SFI0: what the shader needs beyond its model, as D3D11_SHADER_DESC's sibling
    /// ID3D11ShaderReflection::GetRequiresFlags numbers it (D3D_SHADER_REQUIRES_*); 0 without the chunk.
    pub requires: u64,
    /// Every other chunk, unread: SHPR, SDBG, Aon9, IFCE and what else there is.
    pub others: Vec<Chunk<'a>>,
}

impl<'a> Shader<'a> {
    /// Checks the checksum, then decodes. A shader with printf, errorf or abort is `Error::DebugChecksum`
    /// (see the crate's documentation).
    pub fn decode(data: &'a [u8]) -> Result<Self> {
        match Container::parse(data) {
            Ok(container) => Self::from_container(&container),
            Err(Error::Checksum { offset, .. }) if is_for_debugging(data) => {
                Err(Error::DebugChecksum { offset })
            }
            Err(error) => Err(error),
        }
    }

    pub fn from_container(container: &Container<'a>) -> Result<Self> {
        let mut shader = Shader {
            program: None,
            inputs: Vec::new(),
            outputs: Vec::new(),
            patch_constants: Vec::new(),
            resources: None,
            stats: None,
            requires: 0,
            others: Vec::new(),
        };
        // One bit for each part, so that a second chunk for the same one is found whatever its name.
        let mut seen = 0u8;
        for chunk in &container.chunks {
            let Chunk { tag, offset, data } = *chunk;
            let part = match &tag {
                b"SHDR" | b"SHEX" => {
                    shader.program = Some(program::parse(data, offset)?);
                    1
                }
                b"ISGN" | b"ISG1" => {
                    shader.inputs = signature::parse(tag, data, offset)?;
                    2
                }
                b"OSGN" | b"OSG5" | b"OSG1" => {
                    shader.outputs = signature::parse(tag, data, offset)?;
                    4
                }
                b"PCSG" | b"PSG1" => {
                    shader.patch_constants = signature::parse(tag, data, offset)?;
                    8
                }
                b"RDEF" => {
                    shader.resources = Some(rdef::parse(data, offset)?);
                    16
                }
                b"STAT" => {
                    shader.stats = Some(stat::parse(data, offset)?);
                    32
                }
                b"SFI0" => {
                    shader.requires = requires(data, offset)?;
                    64
                }
                _ => {
                    shader.others.push(*chunk);
                    0
                }
            };
            if seen & part != 0 {
                return Err(Error::DuplicateChunk { offset, tag });
            }
            seen |= part;
        }
        Ok(shader)
    }
}

/// Whether the container decodes to a program with a printf, an errorf or an abort.
fn is_for_debugging(data: &[u8]) -> bool {
    let container = Container::parse_unverified(data);
    let shader = container.and_then(|container| Shader::from_container(&container));
    let items = shader.ok().and_then(|shader| shader.program);
    items.iter().flat_map(|p| &p.items).any(|item| {
        use program::ItemKind;
        match &item.kind {
            ItemKind::Message(_) => true,
            ItemKind::Instruction(instruction) => instruction.opcode == opcode::Opcode::Abort,
            _ => false,
        }
    })
}

/// Eight bytes in every recorded shader that has the chunk.
fn requires(data: &[u8], offset: usize) -> Result<u64> {
    match stat::words(data, offset, "the feature flags")?.as_slice() {
        [low, high] => Ok(u64::from(*high) << 32 | u64::from(*low)),
        _ => {
            let value = u32::try_from(data.len()).unwrap_or(u32::MAX);
            Err(Error::Length {
                offset,
                value,
                what: "size of the feature flags",
            })
        }
    }
}
