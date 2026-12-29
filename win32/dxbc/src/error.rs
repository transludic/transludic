//! What can be wrong with a container. Every error names the byte offset in the file.

use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The data ends before `what`, which starts at `offset`.
    Truncated { offset: usize, what: &'static str },
    /// The file doesn't start with "DXBC".
    Magic { offset: usize, value: u32 },
    /// The stored checksum isn't the one of the bytes that follow it.
    Checksum {
        offset: usize,
        stored: [u8; 16],
        computed: [u8; 16],
    },
    /// The stored checksum is another one too, but the rest decodes, and the program has a printf, an
    /// errorf or an abort: for those Microsoft's compiler stores a checksum of a kind no source describes
    /// (see `Shader::decode`). Whether the file is as it was written can't be told.
    DebugChecksum { offset: usize },
    /// Two chunks share bytes, or a chunk starts inside the header.
    ChunkOverlap { offset: usize },
    /// A second chunk of a kind a shader has once.
    DuplicateChunk { offset: usize, tag: [u8; 4] },
    /// A count or length that can't be right for what surrounds it.
    Length {
        offset: usize,
        value: u32,
        what: &'static str,
    },
    /// A value outside the ones the format defines for `what`.
    Value {
        offset: usize,
        value: u32,
        what: &'static str,
    },
    /// Bits set in a token that the format gives no meaning.
    ReservedBits {
        offset: usize,
        token: u32,
        what: &'static str,
    },
    /// An opcode number the public header doesn't define.
    Opcode { offset: usize, opcode: u32 },
    /// An instruction with another number of operands than its opcode has.
    OperandCount {
        offset: usize,
        opcode: &'static str,
        expected: usize,
        found: usize,
    },
    /// Records, names or values that refer to the same bytes over and over: decoding them would take
    /// memory out of proportion to the file.
    TooMuchData { offset: usize },
    /// Operand indices nested deeper than any compiler writes.
    Nesting { offset: usize, what: &'static str },
    /// The type at `offset` is made of itself.
    CircularType { offset: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Truncated { offset, what } => {
                write!(f, "{offset:#x}: the data ends before {what}")
            }
            Error::Magic { offset, value } => {
                write!(f, "{offset:#x}: {value:#010x} isn't \"DXBC\"")
            }
            Error::Checksum {
                offset,
                stored,
                computed,
            } => {
                write!(
                    f,
                    "{offset:#x}: the checksum is {stored:02x?}, the data's is {computed:02x?}"
                )
            }
            Error::DebugChecksum { offset } => {
                write!(
                    f,
                    "{offset:#x}: the checksum can't be checked: a shader with printf, errorf or abort"
                )
            }
            Error::ChunkOverlap { offset } => {
                write!(f, "{offset:#x}: the chunk shares bytes with another part")
            }
            Error::DuplicateChunk { offset, tag } => {
                write!(f, "{offset:#x}: a second chunk {}", tag.escape_ascii())
            }
            Error::Length {
                offset,
                value,
                what,
            } => write!(f, "{offset:#x}: {value} can't be the {what}"),
            Error::Value {
                offset,
                value,
                what,
            } => write!(f, "{offset:#x}: {value:#x} is no known {what}"),
            Error::ReservedBits {
                offset,
                token,
                what,
            } => {
                write!(
                    f,
                    "{offset:#x}: {what} {token:#010x} has bits set that have no meaning"
                )
            }
            Error::Opcode { offset, opcode } => write!(f, "{offset:#x}: unknown opcode {opcode}"),
            Error::OperandCount {
                offset,
                opcode,
                expected,
                found,
            } => {
                write!(
                    f,
                    "{offset:#x}: {opcode} has {expected} operands, not {found}"
                )
            }
            Error::TooMuchData { offset } => {
                write!(f, "{offset:#x}: shared data repeated out of proportion")
            }
            Error::Nesting { offset, what } => write!(f, "{offset:#x}: {what} nested too deep"),
            Error::CircularType { offset } => write!(f, "{offset:#x}: a type made of itself"),
        }
    }
}

impl std::error::Error for Error {}
