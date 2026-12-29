//! Operands: a register file, which components, up to three indices, a modifier.
//!
//! Bit positions are the D3D10_SB_OPERAND_* and D3D11_SB_OPERAND_* masks and shifts of
//! d3d11TokenizedProgramFormat.hpp.

use crate::enums::{MinPrecision, Modifier, RegisterFile};
use crate::error::{Error, Result};
use crate::tokens::Tokens;

/// The components of the register an operand uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Components {
    /// The operand has no components: a sampler, a label, null.
    None,
    /// The register is a single value (oDepth, vPrim) or the operand a single immediate.
    One,
    /// The components written, or the ones a declaration covers: bit 0 for x.
    Mask(u8),
    /// For each of the four places which component (0 to 3) is read.
    Swizzle([u8; 4]),
    /// The one component that is read.
    Select(u8),
}

/// One index of a register: `offset`, plus the value of a register if there is one. The format has a 32-bit
/// and a 64-bit form of the offset; which one the file used isn't kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Index {
    /// Without `relative` the index itself, 0 to 0xffffffff in the 32-bit form. Beside a register it is
    /// signed: D3DDisassemble prints 0xffffffff there as "+ -1" (tests/tests_review1_indices.rs).
    pub offset: i64,
    /// The first component this operand selects is the index, as an integer.
    pub relative: Option<Box<Operand>>,
}

impl Index {
    /// The index when it is a constant.
    pub fn constant(&self) -> Option<u32> {
        if self.relative.is_some() {
            None
        } else {
            u32::try_from(self.offset).ok()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operand {
    pub file: RegisterFile,
    pub components: Components,
    pub modifier: Modifier,
    pub min_precision: MinPrecision,
    /// Outermost first: cb1[2] has the buffer's number 1, then the row 2.
    pub indices: Vec<Index>,
    /// The bits of Immediate32 (1 or 4 words) and Immediate64 (4 words: two doubles, low word first).
    pub immediate: Vec<u32>,
}

impl Operand {
    /// The register's number when it has one index and that is a constant.
    pub fn register(&self) -> Option<u32> {
        match self.indices.as_slice() {
            [index] => index.constant(),
            _ => None,
        }
    }
}

/// An index can be read from a register that is indexed itself. Microsoft's compiler nests one level
/// (tests/data); the limit only keeps a damaged file from using up the stack.
const MAX_NESTING: u32 = 8;

const EXTENDED: u32 = 0x8000_0000;

pub(crate) fn operand(t: &mut Tokens) -> Result<Operand> {
    nested(t, 0)
}

fn nested(t: &mut Tokens, depth: u32) -> Result<Operand> {
    let offset = t.offset();
    if depth > MAX_NESTING {
        return Err(Error::Nesting {
            offset,
            what: "operand indices",
        });
    }
    let token = t.next("an operand")?;
    let reserved = |what| Error::ReservedBits {
        offset,
        token,
        what,
    };

    let number = (token >> 12) & 0xff;
    let file = RegisterFile::from_number(number);
    let file = file.ok_or(Error::Value {
        offset,
        value: number,
        what: "operand type",
    })?;
    let components = components(token, offset)?;

    let (mut modifier, mut min_precision) = (Modifier::None, MinPrecision::Default);
    let mut more = token & EXTENDED != 0;
    let mut seen = false;
    while more {
        let offset = t.offset();
        let token = t.next("an extended operand token")?;
        more = token & EXTENDED != 0;
        match token & 0x3f {
            // D3D10_SB_EXTENDED_OPERAND_EMPTY
            0 if token & !EXTENDED == 0 => {}
            // D3D10_SB_EXTENDED_OPERAND_MODIFIER
            1 if !seen => {
                seen = true;
                if token & 0x7ffe_0000 != 0 {
                    return Err(Error::ReservedBits {
                        offset,
                        token,
                        what: "extended operand token",
                    });
                }
                let value = (token >> 6) & 0xff;
                modifier = Modifier::from_number(value).ok_or(Error::Value {
                    offset,
                    value,
                    what: "operand modifier",
                })?;
                let value = (token >> 14) & 7;
                min_precision = MinPrecision::from_number(value).ok_or(Error::Value {
                    offset,
                    value,
                    what: "operand's minimum precision",
                })?;
            }
            _ => {
                return Err(Error::Value {
                    offset,
                    value: token,
                    what: "extended operand token",
                });
            }
        }
    }

    let dimensions = (token >> 20) & 3;
    if (token >> 22) & 0x1ff & !(1u32 << dimensions.saturating_mul(3)).saturating_sub(1) != 0 {
        return Err(reserved("operand (an index it doesn't have)"));
    }
    let mut indices = Vec::with_capacity(dimensions as usize);
    for i in 0..dimensions {
        let form = (token >> 22u32.saturating_add(i.saturating_mul(3))) & 7;
        // D3D10_SB_OPERAND_INDEX_REPRESENTATION
        let (words, relative) = match form {
            0 => (1, false),
            1 => (2, false),
            2 => (0, true),
            3 => (1, true),
            4 => (2, true),
            _ => {
                return Err(Error::Value {
                    offset,
                    value: form,
                    what: "index representation",
                });
            }
        };
        // High word first, as Microsoft's original header says beside the two forms (the Rust copy has no
        // comments). No compiler we have writes a 64-bit index and D3DDisassemble misreads them, so the
        // order is unproven.
        let mut value = 0u64;
        for _ in 0..words {
            value = value << 32 | u64::from(t.next("an operand's index")?);
        }
        // One word beside a register has its sign in bit 31. Two are signed as a whole.
        let offset = if relative && words == 1 {
            i64::from((value as u32).cast_signed())
        } else {
            value.cast_signed()
        };
        let relative = if relative {
            Some(Box::new(nested(t, depth.saturating_add(1))?))
        } else {
            None
        };
        indices.push(Index { offset, relative });
    }

    let words = match (file, components) {
        (RegisterFile::Immediate32, Components::One) => 1,
        (
            RegisterFile::Immediate32 | RegisterFile::Immediate64,
            Components::None | Components::One,
        ) => {
            return Err(reserved("immediate"));
        }
        (RegisterFile::Immediate32 | RegisterFile::Immediate64, _) => 4,
        _ => 0,
    };
    if words != 0 && dimensions != 0 {
        return Err(reserved("immediate"));
    }
    let immediate = t.take(words, "an immediate value")?.rest().to_vec();
    Ok(Operand {
        file,
        components,
        modifier,
        min_precision,
        indices,
        immediate,
    })
}

fn components(token: u32, offset: usize) -> Result<Components> {
    let reserved = Error::ReservedBits {
        offset,
        token,
        what: "operand's component selection",
    };
    let select = |shift: u32| ((token >> shift) & 3) as u8;
    let (components, used) = match (token & 3, (token >> 2) & 3) {
        (0, _) => (Components::None, 0),
        (1, _) => (Components::One, 0),
        (2, 0) => (Components::Mask(((token >> 4) & 15) as u8), 0x0f0),
        (2, 1) => (
            Components::Swizzle([select(4), select(6), select(8), select(10)]),
            0xff4,
        ),
        (2, 2) => (Components::Select(select(4)), 0x038),
        (2, mode) => {
            return Err(Error::Value {
                offset,
                value: mode,
                what: "component selection mode",
            });
        }
        // D3D10_SB_OPERAND_N_COMPONENT has no encoding for how many
        (count, _) => {
            return Err(Error::Value {
                offset,
                value: count,
                what: "component count",
            });
        }
    };
    if token & 0xffc & !used != 0 {
        Err(reserved)
    } else {
        Ok(components)
    }
}
