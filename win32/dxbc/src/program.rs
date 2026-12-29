//! The shader program itself: chunks SHDR (models 4.0 and 4.1) and SHEX (5.0 and 5.1).
//!
//! The first token has the stage and the version, the second the count of all tokens. Then follow opcodes,
//! each with its length in tokens. Bit positions are the masks and shifts of
//! d3d11TokenizedProgramFormat.hpp; which tokens follow a declaration was read off the recorded shaders and,
//! for what no shader has, by letting D3DDisassemble print tokens built by hand (tests/data/hand.txt).
//! Model 5.1's extra tokens are described on learn.microsoft.com (windows/win32/direct3dhlsl/
//! bytecode-changes-in-sm5-1); their order is that of the 5.1 container in Wine's
//! dlls/d3dcompiler_43/tests/reflection.c, which stands beside the reflection expected of it.

use crate::enums::*;
use crate::error::{Error, Result};
use crate::opcode::{Kind, Opcode, OperandType};
use crate::operands::{Operand, operand};
use crate::tokens::Tokens;

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub stage: Stage,
    pub major: u8,
    pub minor: u8,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Where in the file its first token is.
    pub offset: usize,
    pub kind: ItemKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ItemKind {
    /// Everything up to the next phase belongs to this part of a hull shader.
    Phase(Phase),
    Declaration(Declaration),
    Instruction(Instruction),
    /// Text or data the compiler left for tools: D3D10_SB_CUSTOMDATA_COMMENT, _DEBUGINFO and _OPAQUE, and
    /// the clip plane mappings of Direct3D 9 shaders. No source says what is inside, so it stays tokens.
    CustomData(CustomDataClass, Vec<u32>),
    Message(Message),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Declarations that hold for all phases.
    Declarations,
    ControlPoint,
    /// Runs as often as its DclHsForkPhaseInstanceCount says, else once.
    Fork,
    /// The same with DclHsJoinPhaseInstanceCount.
    Join,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomDataClass {
    Comment,
    DebugInfo,
    Opaque,
    ClipPlaneConstantMappings,
}

/// What HLSL's printf(), errorf() and abort() leave in a pixel shader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub kind: MessageKind,
    /// Whether `text` has printf conversions, one for each operand.
    pub formatted: bool,
    /// Each byte as the character of the same number.
    pub text: String,
    pub operands: Vec<Operand>,
}

numbered! {
    /// D3D11_SB_SHADER_MESSAGE_ID; the header has the first two, a recorded shader the others.
    MessageKind { Message = 0x0020_0102, Error = 0x0020_0103, Printf = 0x0020_0104, Errorf = 0x0020_0105 }
}

/// Which way a condition is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Test {
    Zero,
    NonZero,
}

/// D3D11_SB_SYNC_FLAGS.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncFlags {
    pub threads_in_group: bool,
    pub group_memory: bool,
    pub uav_group: bool,
    pub uav_global: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instruction {
    pub opcode: Opcode,
    /// Clamp the result to 0..1.
    pub saturate: bool,
    /// Some for the opcodes with a condition.
    pub test: Option<Test>,
    /// The components of the result HLSL's `precise` holds for, bit 0 for x.
    pub precise: u8,
    /// What resinfo and sampleinfo give; Float for every other opcode.
    pub info: InfoReturnType,
    /// All false for every opcode but sync.
    pub sync: SyncFlags,
    /// Texel offsets for u, v and w, -8 to 7.
    pub offsets: Option<[i8; 3]>,
    /// The resource's dimension and the stride of its elements in bytes (0 but for structured buffers). The
    /// compiler repeats both here in model 5, because the register may be chosen at run time.
    pub resource: Option<(ResourceDimension, u32)>,
    /// The resource's return type, for the same reason.
    pub returns: Option<[ReturnType; 4]>,
    /// For fcall: which of the interface's functions.
    pub function: Option<u32>,
    pub operands: Vec<Operand>,
}

impl Instruction {
    /// How the instruction reads or writes operand `index`: the table's entry (`Opcode::info`), narrowed by
    /// what this instruction has. None past the operands and for opcodes without a table entry.
    ///
    /// The pages of mov and movc say of the values moved: "The modifiers, other than swizzle, assume the data
    /// is floating point. The absence of modifiers just moves data without altering bits." So `_sat`, or a
    /// sign modifier on any value that is moved, makes all of them floats and leaves movc's condition what it
    /// is. The page of swapc has no modifiers, but explains it by movc, and so it is read here. resinfo and
    /// sampleinfo write what their return type says.
    pub fn operand_type(&self, index: usize) -> Option<OperandType> {
        let table = self.opcode.info().operands?;
        let ty = table.get(index)?.ty;
        let moves_floats = || {
            let mut operands = self.operands.iter().zip(table);
            self.saturate
                || operands
                    .any(|(o, info)| info.ty == OperandType::Bits && o.modifier != Modifier::None)
        };
        Some(match (self.opcode, ty) {
            (Opcode::Resinfo | Opcode::SampleInfo, OperandType::Float)
                if self.info == InfoReturnType::Uint =>
            {
                OperandType::Uint
            }
            (Opcode::Mov | Opcode::Movc | Opcode::Swapc, OperandType::Bits) if moves_floats() => {
                OperandType::Float
            }
            _ => ty,
        })
    }
}

/// The registers a resource, sampler or buffer declaration covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    /// The number instructions use. Up to model 5.0 it is the slot as well.
    pub id: u32,
    /// The first and the last slot; 0xffffffff for an array without end (model 5.1).
    pub first: u32,
    pub last: u32,
    /// The register space, 0 up to model 5.0.
    pub space: u32,
}

/// D3D10_SB_GLOBAL_FLAG_* and its D3D11 successors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlobalFlags {
    pub refactoring_allowed: bool,
    pub double_precision: bool,
    pub early_depth_stencil: bool,
    pub raw_and_structured_buffers: bool,
    pub skip_optimization: bool,
    pub minimum_precision: bool,
    pub double_extensions: bool,
    pub shader_extensions: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Declaration {
    /// A texture or a typed buffer.
    Resource {
        binding: Binding,
        dimension: ResourceDimension,
        samples: u32,
        returns: [ReturnType; 4],
    },
    ResourceRaw {
        binding: Binding,
    },
    /// `stride` in bytes, as everywhere below.
    ResourceStructured {
        binding: Binding,
        stride: u32,
    },
    /// `rows` of four components; `dynamic` when an instruction chooses the row at run time.
    ConstantBuffer {
        binding: Binding,
        rows: u32,
        dynamic: bool,
    },
    Sampler {
        binding: Binding,
        mode: SamplerMode,
    },
    /// `count` registers from `first` on are indexed at run time.
    IndexRange {
        first: Operand,
        count: u32,
    },
    Input {
        register: Operand,
    },
    /// System values the runtime makes (`_sgv`) and those a shader may write (`_siv`) differ only in name.
    InputSystem {
        register: Operand,
        name: SystemName,
        generated: bool,
    },
    InputPs {
        register: Operand,
        interpolation: Interpolation,
    },
    InputPsSystem {
        register: Operand,
        interpolation: Interpolation,
        name: SystemName,
        generated: bool,
    },
    Output {
        register: Operand,
    },
    OutputSystem {
        register: Operand,
        name: SystemName,
        generated: bool,
    },
    Temps {
        count: u32,
    },
    IndexableTemp {
        register: u32,
        count: u32,
        components: u32,
    },
    GlobalFlags(GlobalFlags),
    ImmediateConstantBuffer(Vec<[u32; 4]>),
    GsInputPrimitive(Primitive),
    GsOutputTopology(PrimitiveTopology),
    MaxOutputVertexCount(u32),
    GsInstanceCount(u32),
    Stream {
        register: u32,
    },
    FunctionBody {
        id: u32,
    },
    /// The bodies one class has for the functions of an interface.
    FunctionTable {
        id: u32,
        bodies: Vec<u32>,
    },
    /// `array` instances of an interface with `functions` functions; `tables` are the possible classes.
    Interface {
        id: u32,
        dynamic: bool,
        functions: u32,
        array: u32,
        tables: Vec<u32>,
    },
    InputControlPointCount(u32),
    OutputControlPointCount(u32),
    TessellatorDomain(TessellatorDomain),
    TessellatorPartitioning(TessellatorPartitioning),
    TessellatorOutputPrimitive(TessellatorOutputPrimitive),
    MaxTessFactor(f32),
    ForkInstanceCount(u32),
    JoinInstanceCount(u32),
    ThreadGroup([u32; 3]),
    UavTyped {
        binding: Binding,
        dimension: ResourceDimension,
        returns: [ReturnType; 4],
        globally_coherent: bool,
    },
    UavRaw {
        binding: Binding,
        globally_coherent: bool,
    },
    /// `counter`: the view has a hidden counter whose values stay with their elements.
    UavStructured {
        binding: Binding,
        stride: u32,
        globally_coherent: bool,
        counter: bool,
    },
    ThreadGroupRaw {
        register: u32,
        bytes: u32,
    },
    ThreadGroupStructured {
        register: u32,
        stride: u32,
        count: u32,
    },
}

impl Program {
    /// The items cut at the phases of a hull shader; one part without a phase for every other stage.
    pub fn parts(&self) -> Vec<(Option<Phase>, &[Item])> {
        let mut parts = Vec::new();
        for part in self
            .items
            .chunk_by(|_, next| !matches!(next.kind, ItemKind::Phase(_)))
        {
            parts.push(match part {
                [
                    Item {
                        kind: ItemKind::Phase(phase),
                        ..
                    },
                    rest @ ..,
                ] => (Some(*phase), rest),
                part => (None, part),
            });
        }
        parts
    }

    pub fn instructions(&self) -> impl Iterator<Item = &Instruction> {
        self.items.iter().filter_map(|item| match &item.kind {
            ItemKind::Instruction(instruction) => Some(instruction),
            _ => None,
        })
    }

    pub fn declarations(&self) -> impl Iterator<Item = &Declaration> {
        self.items.iter().filter_map(|item| match &item.kind {
            ItemKind::Declaration(declaration) => Some(declaration),
            _ => None,
        })
    }
}

/// D3D10_SB_OPCODE_EXTENDED
const EXTENDED: u32 = 0x8000_0000;
const SATURATE: u32 = 0x2000;
const TEST_NONZERO: u32 = 0x4_0000;
const PRECISE: u32 = 0x78_0000;
const INFO: u32 = 0x1800;
const SYNC: u32 = 0x7800;
/// Opcode, length and the extended bit: what every opcode token has.
const COMMON: u32 = 0xff00_07ff;
/// Where the bits start that each opcode uses in its own way.
const FIELD: u32 = 11;

pub(crate) fn parse(data: &[u8], base: usize) -> Result<Program> {
    let (words, rest) = data.as_chunks::<4>();
    if !rest.is_empty() {
        let offset = base.saturating_add(data.len().saturating_sub(rest.len()));
        return Err(Error::Truncated {
            offset,
            what: "a program's last token",
        });
    }
    let words: Vec<u32> = words.iter().map(|w| u32::from_le_bytes(*w)).collect();
    let mut t = Tokens::new(&words, base);

    let offset = t.offset();
    let version = t.next("a program's version")?;
    let stage = Stage::from_number(version >> 16);
    let stage = stage.ok_or(Error::Value {
        offset,
        value: version >> 16,
        what: "shader stage",
    })?;
    if !matches!(version & 0xffff, 0x40 | 0x41 | 0x50 | 0x51) {
        return Err(Error::Value {
            offset,
            value: version & 0xffff,
            what: "shader model",
        });
    }
    let (major, minor) = (((version >> 4) & 15) as u8, (version & 15) as u8);
    let offset = t.offset();
    let length = t.next("a program's length")?;
    if length as usize != words.len() {
        return Err(Error::Length {
            offset,
            value: length,
            what: "program's length in tokens",
        });
    }

    let mut items = Vec::with_capacity(count(t));
    while t.left() != 0 {
        let offset = t.offset();
        items.push(Item {
            offset,
            kind: item(&mut t, (major, minor) == (5, 1))?,
        });
    }
    Ok(Program {
        stage,
        major,
        minor,
        items,
    })
}

/// How many tokens the item at the front of `t` has, and how many of them say so. The opcode token has
/// seven bits for the length. Custom data has it in the next token, and so has an interface or a function
/// table with bit 31 set: "There are no bounds to how many function table (ft#) choices can be listed" (the
/// page of dcl_interface). Microsoft's compiler uses that form from 128 tokens on and leaves the length's
/// low bits in the seven; its disassembler takes the form at any length and passes over the seven bits
/// (tests/data/review1, tests/data/hand.txt). No other declaration has a list: each is a fixed number of
/// tokens and operands, far below 128.
fn extent(t: &Tokens) -> Result<(usize, u32)> {
    let offset = t.offset();
    let what = "an opcode";
    let token = t.peek(0).ok_or(Error::Truncated { offset, what })?;
    let what = if token & 0x7ff == Opcode::CustomData as u32 {
        "custom data's length"
    } else if is_long(token) {
        "a long declaration's length"
    } else {
        return match token >> 24 & 0x7f {
            0 => Err(Error::Length {
                offset,
                value: 0,
                what: "length of an instruction",
            }),
            length => Ok((1, length)),
        };
    };
    let offset = offset.saturating_add(4);
    match t.peek(1).ok_or(Error::Truncated { offset, what })? {
        value @ (0 | 1) => Err(Error::Length {
            offset,
            value,
            what,
        }),
        length => Ok((2, length)),
    }
}

/// A declaration whose length is in the token behind the opcode token.
fn is_long(token: u32) -> bool {
    let number = token & 0x7ff;
    let has_list =
        number == Opcode::DclInterface as u32 || number == Opcode::DclFunctionTable as u32;
    has_list && token & EXTENDED != 0
}

/// How many items there are up to the end or to the first whose length can't be right, to reserve exactly
/// their number: an item takes twenty times the memory of its shortest form in the file, and a Vec that grows
/// holds up to three times what it needs.
fn count(mut t: Tokens) -> usize {
    let mut items = 0usize;
    while let Ok((_, length)) = extent(&t) {
        if t.take(length as usize, "an item").is_err() {
            break;
        }
        items = items.saturating_add(1);
    }
    items
}

/// One opcode token with what belongs to it, taken out of the program at its length.
struct Entry<'a> {
    token: u32,
    /// In tokens, wherever it was stored.
    length: u32,
    offset: usize,
    opcode: Opcode,
    body: Tokens<'a>,
}

impl Entry<'_> {
    fn field(&self, mask: u32) -> u32 {
        (self.token & mask) >> FIELD
    }

    /// Refuses bits the opcode gives no meaning.
    fn only(&self, mask: u32) -> Result<()> {
        if self.token & !(COMMON | mask) != 0 {
            return Err(Error::ReservedBits {
                offset: self.offset,
                token: self.token,
                what: "opcode token",
            });
        }
        Ok(())
    }

    fn bad(&self, value: u32, what: &'static str) -> Error {
        Error::Value {
            offset: self.offset,
            value,
            what,
        }
    }

    /// The tokens must be used up.
    fn end(&self) -> Result<()> {
        if self.body.left() != 0 {
            return Err(Error::Length {
                offset: self.offset,
                value: self.length,
                what: "length of its opcode",
            });
        }
        Ok(())
    }
}

fn item(t: &mut Tokens, model_5_1: bool) -> Result<ItemKind> {
    let offset = t.offset();
    let token = t.peek(0).ok_or(Error::Truncated {
        offset,
        what: "an opcode",
    })?;
    let number = token & 0x7ff;
    let opcode = Opcode::from_number(number).ok_or(Error::Opcode {
        offset,
        opcode: number,
    })?;
    let kind = opcode.info().kind;
    let (head, length) = extent(t)?;
    let end = if kind == Kind::CustomData {
        "the end of custom data"
    } else {
        "the end of an instruction"
    };
    let mut body = t.take(length as usize, end)?;
    body.take(head, "an opcode")?;
    if kind == Kind::CustomData {
        return custom_data(token >> 11, offset, body);
    }
    let mut entry = Entry {
        token,
        length,
        offset,
        opcode,
        body,
    };
    let item = match kind {
        Kind::Declaration => ItemKind::Declaration(declaration(&mut entry, model_5_1)?),
        Kind::Phase => {
            entry.only(0)?;
            ItemKind::Phase(match opcode {
                Opcode::HsDecls => Phase::Declarations,
                Opcode::HsControlPointPhase => Phase::ControlPoint,
                Opcode::HsForkPhase => Phase::Fork,
                _ => Phase::Join,
            })
        }
        _ => ItemKind::Instruction(instruction(&mut entry)?),
    };
    entry.end()?;
    if kind != Kind::Instruction && token & EXTENDED != 0 && !is_long(token) {
        return Err(Error::ReservedBits {
            offset,
            token,
            what: "opcode token of a declaration",
        });
    }
    Ok(item)
}

fn instruction(e: &mut Entry) -> Result<Instruction> {
    let info = e.opcode.info();
    let tested = matches!(
        e.opcode,
        Opcode::If
            | Opcode::Breakc
            | Opcode::Continuec
            | Opcode::Callc
            | Opcode::Retc
            | Opcode::Discard
    );
    e.only(match e.opcode {
        Opcode::Sync => SYNC,
        Opcode::Resinfo | Opcode::SampleInfo => INFO | SATURATE | PRECISE,
        _ if tested => TEST_NONZERO | PRECISE,
        _ => SATURATE | PRECISE,
    })?;
    let mut out = Instruction {
        opcode: e.opcode,
        saturate: e.opcode != Opcode::Sync && e.token & SATURATE != 0,
        test: tested.then_some(if e.token & TEST_NONZERO != 0 {
            Test::NonZero
        } else {
            Test::Zero
        }),
        precise: ((e.token & PRECISE) >> 19) as u8,
        info: InfoReturnType::Float,
        sync: SyncFlags::default(),
        offsets: None,
        resource: None,
        returns: None,
        function: None,
        operands: Vec::with_capacity(info.operands.map_or(0, <[_]>::len)),
    };
    match e.opcode {
        Opcode::Sync => {
            out.sync = SyncFlags {
                threads_in_group: e.token & 0x800 != 0,
                group_memory: e.token & 0x1000 != 0,
                uav_group: e.token & 0x2000 != 0,
                uav_global: e.token & 0x4000 != 0,
            }
        }
        Opcode::Resinfo => {
            let value = e.field(INFO);
            out.info =
                InfoReturnType::from_number(value).ok_or(e.bad(value, "resinfo return type"))?;
        }
        Opcode::SampleInfo => {
            out.info = match e.field(INFO) {
                0 => InfoReturnType::Float,
                1 => InfoReturnType::Uint,
                value => return Err(e.bad(value, "sampleinfo return type")),
            }
        }
        _ => {}
    }

    let mut more = e.token & EXTENDED != 0;
    while more {
        let offset = e.body.offset();
        let token = e.body.next("an extended opcode token")?;
        more = token & EXTENDED != 0;
        let token = token & !EXTENDED;
        let check = |mask: u32| {
            if token & !(mask | 0x3f) != 0 {
                return Err(Error::ReservedBits {
                    offset,
                    token,
                    what: "extended opcode token",
                });
            }
            Ok(())
        };
        // D3D10_SB_EXTENDED_OPCODE_TYPE
        match token & 0x3f {
            0 => check(0)?,
            1 if out.offsets.is_none() => {
                check(0x1f_fe00)?;
                // Four bits each, signed.
                let offset = |shift: u32| (((token >> shift) as u8) << 4).cast_signed() >> 4;
                out.offsets = Some([offset(9), offset(13), offset(17)]);
            }
            2 if out.resource.is_none() => {
                check(0x7f_ffc0)?;
                let value = (token >> 6) & 0x1f;
                let what = "resource dimension";
                let dimension = ResourceDimension::from_number(value).ok_or(Error::Value {
                    offset,
                    value,
                    what,
                })?;
                out.resource = Some((dimension, (token >> 11) & 0xfff));
            }
            3 if out.returns.is_none() => {
                check(0x3f_ffc0)?;
                out.returns = Some(return_types(token >> 6, offset)?);
            }
            value => {
                return Err(Error::Value {
                    offset,
                    value,
                    what: "extended opcode token here",
                });
            }
        }
    }

    if e.opcode == Opcode::InterfaceCall {
        out.function = Some(e.body.next("the function of an interface call")?);
    }
    while e.body.left() != 0 {
        // Microsoft's compiler ends samplepos of a texture with a token 0 that belongs to no operand, and its
        // disassembler passes over it (tests/data/shaders/ps_info).
        let whole = info.operands.is_some_and(|o| o.len() == out.operands.len());
        if e.opcode == Opcode::SamplePos && whole && e.body.left() == 1 && e.body.peek(0) == Some(0)
        {
            e.body.next("the last token of samplepos")?;
            break;
        }
        out.operands.push(operand(&mut e.body)?);
    }
    let found = out.operands.len();
    match info.operands {
        Some(operands) if operands.len() != found => {
            let (offset, opcode, expected) = (e.offset, info.name, operands.len());
            Err(Error::OperandCount {
                offset,
                opcode,
                expected,
                found,
            })
        }
        _ => Ok(out),
    }
}

/// Four fields of four bits, x lowest.
fn return_types(token: u32, offset: usize) -> Result<[ReturnType; 4]> {
    let one = |shift: u32| {
        let value = (token >> shift) & 15;
        ReturnType::from_number(value).ok_or(Error::Value {
            offset,
            value,
            what: "resource return type",
        })
    };
    if token >> 16 != 0 {
        return Err(Error::ReservedBits {
            offset,
            token,
            what: "resource return type",
        });
    }
    Ok([one(0)?, one(4)?, one(8)?, one(12)?])
}

const GLOBALLY_COHERENT: u32 = 0x1_0000;
const HAS_COUNTER: u32 = 0x80_0000;

fn declaration(e: &mut Entry, model_5_1: bool) -> Result<Declaration> {
    let topology = 0x1_f800;
    let dimension = 0xf800;
    let interpolation = 0x7800;
    // What each opcode keeps in its token.
    e.only(match e.opcode {
        Opcode::DclResource => dimension | 0x7f_0000,
        Opcode::DclConstantBuffer | Opcode::DclInterface => 0x800,
        Opcode::DclSampler => 0x7800,
        Opcode::DclGsInputPrimitive
        | Opcode::DclGsOutputPrimitiveTopology
        | Opcode::DclInputControlPointCount
        | Opcode::DclOutputControlPointCount => topology,
        Opcode::DclInputPs | Opcode::DclInputPsSiv | Opcode::DclInputPsSgv => interpolation,
        Opcode::DclGlobalFlags => 0x7_f800,
        Opcode::DclTessDomain => 0x1800,
        Opcode::DclTessPartitioning | Opcode::DclTessOutputPrimitive => 0x3800,
        Opcode::DclUavTyped => dimension | GLOBALLY_COHERENT,
        Opcode::DclUavRaw => GLOBALLY_COHERENT,
        Opcode::DclUavStructured => GLOBALLY_COHERENT | HAS_COUNTER,
        _ => 0,
    })?;
    let globally_coherent = e.token & GLOBALLY_COHERENT != 0;

    Ok(match e.opcode {
        Opcode::DclResource => {
            let binding = binding(e, RegisterFile::Resource, model_5_1)?;
            let (dimension, returns) = typed(e, dimension)?;
            let samples = (e.token >> 16) & 0x7f;
            Declaration::Resource {
                binding: space(e, binding, model_5_1)?,
                dimension,
                samples,
                returns,
            }
        }
        Opcode::DclResourceRaw => {
            let binding = binding(e, RegisterFile::Resource, model_5_1)?;
            Declaration::ResourceRaw {
                binding: space(e, binding, model_5_1)?,
            }
        }
        Opcode::DclResourceStructured => {
            let binding = binding(e, RegisterFile::Resource, model_5_1)?;
            let stride = e.body.next("a structure's stride")?;
            Declaration::ResourceStructured {
                binding: space(e, binding, model_5_1)?,
                stride,
            }
        }
        Opcode::DclUavTyped => {
            let binding = binding(e, RegisterFile::UnorderedAccessView, model_5_1)?;
            let (dimension, returns) = typed(e, dimension)?;
            let binding = space(e, binding, model_5_1)?;
            Declaration::UavTyped {
                binding,
                dimension,
                returns,
                globally_coherent,
            }
        }
        Opcode::DclUavRaw => {
            let binding = binding(e, RegisterFile::UnorderedAccessView, model_5_1)?;
            Declaration::UavRaw {
                binding: space(e, binding, model_5_1)?,
                globally_coherent,
            }
        }
        Opcode::DclUavStructured => {
            let binding = binding(e, RegisterFile::UnorderedAccessView, model_5_1)?;
            let stride = e.body.next("a structure's stride")?;
            let binding = space(e, binding, model_5_1)?;
            let counter = e.token & HAS_COUNTER != 0;
            Declaration::UavStructured {
                binding,
                stride,
                globally_coherent,
                counter,
            }
        }
        Opcode::DclConstantBuffer => {
            let dynamic = e.token & 0x800 != 0;
            let (binding, rows) = if model_5_1 {
                let binding = binding(e, RegisterFile::ConstantBuffer, true)?;
                let rows = e.body.next("a constant buffer's size")?;
                (space(e, binding, true)?, rows)
            } else {
                // The size stands where instructions have the row.
                let [id, rows] = registers(e, RegisterFile::ConstantBuffer)?;
                (
                    Binding {
                        id,
                        first: id,
                        last: id,
                        space: 0,
                    },
                    rows,
                )
            };
            Declaration::ConstantBuffer {
                binding,
                rows,
                dynamic,
            }
        }
        Opcode::DclSampler => {
            let value = e.field(0x7800);
            let mode = SamplerMode::from_number(value).ok_or(e.bad(value, "sampler mode"))?;
            let binding = binding(e, RegisterFile::Sampler, model_5_1)?;
            Declaration::Sampler {
                binding: space(e, binding, model_5_1)?,
                mode,
            }
        }
        Opcode::DclIndexRange => {
            let first = operand(&mut e.body)?;
            Declaration::IndexRange {
                first,
                count: e.body.next("an index range's length")?,
            }
        }
        Opcode::DclInput => Declaration::Input {
            register: operand(&mut e.body)?,
        },
        Opcode::DclInputSgv | Opcode::DclInputSiv => {
            let (register, name) = (operand(&mut e.body)?, system_name(e)?);
            Declaration::InputSystem {
                register,
                name,
                generated: e.opcode == Opcode::DclInputSgv,
            }
        }
        Opcode::DclInputPs => {
            let interpolation = self::interpolation(e, interpolation)?;
            Declaration::InputPs {
                register: operand(&mut e.body)?,
                interpolation,
            }
        }
        Opcode::DclInputPsSgv | Opcode::DclInputPsSiv => {
            let interpolation = self::interpolation(e, interpolation)?;
            let (register, name) = (operand(&mut e.body)?, system_name(e)?);
            let generated = e.opcode == Opcode::DclInputPsSgv;
            Declaration::InputPsSystem {
                register,
                interpolation,
                name,
                generated,
            }
        }
        Opcode::DclOutput => Declaration::Output {
            register: operand(&mut e.body)?,
        },
        Opcode::DclOutputSgv | Opcode::DclOutputSiv => {
            let (register, name) = (operand(&mut e.body)?, system_name(e)?);
            Declaration::OutputSystem {
                register,
                name,
                generated: e.opcode == Opcode::DclOutputSgv,
            }
        }
        Opcode::DclTemps => Declaration::Temps {
            count: e.body.next("a count of registers")?,
        },
        Opcode::DclIndexableTemp => Declaration::IndexableTemp {
            register: e.body.next("a register's number")?,
            count: e.body.next("a count of registers")?,
            components: e.body.next("a count of components")?,
        },
        Opcode::DclGlobalFlags => {
            let flag = |bit: u32| e.token & (1 << bit) != 0;
            Declaration::GlobalFlags(GlobalFlags {
                refactoring_allowed: flag(11),
                double_precision: flag(12),
                early_depth_stencil: flag(13),
                raw_and_structured_buffers: flag(14),
                skip_optimization: flag(15),
                minimum_precision: flag(16),
                double_extensions: flag(17),
                shader_extensions: flag(18),
            })
        }
        Opcode::DclGsInputPrimitive => {
            let value = e.field(topology);
            let primitive = Primitive::from_number(value).ok_or(e.bad(value, "input primitive"))?;
            Declaration::GsInputPrimitive(primitive)
        }
        Opcode::DclGsOutputPrimitiveTopology => {
            let value = e.field(topology);
            let topology =
                PrimitiveTopology::from_number(value).ok_or(e.bad(value, "output topology"))?;
            Declaration::GsOutputTopology(topology)
        }
        Opcode::DclMaxOutputVertexCount => {
            Declaration::MaxOutputVertexCount(e.body.next("a count of vertices")?)
        }
        Opcode::DclGsInstanceCount => {
            Declaration::GsInstanceCount(e.body.next("a count of instances")?)
        }
        Opcode::DclStream => {
            let [register] = registers(e, RegisterFile::Stream)?;
            Declaration::Stream { register }
        }
        Opcode::DclFunctionBody => Declaration::FunctionBody {
            id: e.body.next("a function's number")?,
        },
        Opcode::DclFunctionTable => {
            let id = e.body.next("a function table's number")?;
            let count = e.body.next("a count of functions")?;
            Declaration::FunctionTable {
                id,
                bodies: list(e, count)?,
            }
        }
        Opcode::DclInterface => {
            let id = e.body.next("an interface's number")?;
            let functions = e.body.next("a count of functions")?;
            let lengths = e.body.next("an interface's lengths")?;
            let (array, tables) = (lengths >> 16, list(e, lengths & 0xffff)?);
            Declaration::Interface {
                id,
                dynamic: e.token & 0x800 != 0,
                functions,
                array,
                tables,
            }
        }
        Opcode::DclInputControlPointCount => Declaration::InputControlPointCount(e.field(topology)),
        Opcode::DclOutputControlPointCount => {
            Declaration::OutputControlPointCount(e.field(topology))
        }
        Opcode::DclTessDomain => {
            let value = e.field(0x1800);
            let domain =
                TessellatorDomain::from_number(value).ok_or(e.bad(value, "tessellator domain"))?;
            Declaration::TessellatorDomain(domain)
        }
        Opcode::DclTessPartitioning => {
            let value = e.field(0x3800);
            let partitioning = TessellatorPartitioning::from_number(value);
            let partitioning = partitioning.ok_or(e.bad(value, "tessellator partitioning"))?;
            Declaration::TessellatorPartitioning(partitioning)
        }
        Opcode::DclTessOutputPrimitive => {
            let value = e.field(0x3800);
            let primitive = TessellatorOutputPrimitive::from_number(value);
            let primitive = primitive.ok_or(e.bad(value, "tessellator output primitive"))?;
            Declaration::TessellatorOutputPrimitive(primitive)
        }
        Opcode::DclHsMaxTessFactor => Declaration::MaxTessFactor(f32::from_bits(
            e.body.next("the largest tessellation factor")?,
        )),
        Opcode::DclHsForkPhaseInstanceCount => {
            Declaration::ForkInstanceCount(e.body.next("a count of instances")?)
        }
        Opcode::DclHsJoinPhaseInstanceCount => {
            Declaration::JoinInstanceCount(e.body.next("a count of instances")?)
        }
        Opcode::DclThreadGroup => {
            let mut size = [0; 3];
            for side in &mut size {
                *side = e.body.next("a thread group's size")?;
            }
            Declaration::ThreadGroup(size)
        }
        Opcode::DclTgsmRaw => {
            let [register] = registers(e, RegisterFile::ThreadGroupSharedMemory)?;
            Declaration::ThreadGroupRaw {
                register,
                bytes: e.body.next("a size in bytes")?,
            }
        }
        Opcode::DclTgsmStructured => {
            let [register] = registers(e, RegisterFile::ThreadGroupSharedMemory)?;
            let stride = e.body.next("a structure's stride")?;
            let count = e.body.next("a count of structures")?;
            Declaration::ThreadGroupStructured {
                register,
                stride,
                count,
            }
        }
        // Only opcodes the table calls declarations get here, and the arms above are all of them.
        _ => {
            return Err(Error::Opcode {
                offset: e.offset,
                opcode: e.token & 0x7ff,
            });
        }
    })
}

/// An operand of a declaration that names `N` constants in `file` and nothing else.
fn registers<const N: usize>(e: &mut Entry, file: RegisterFile) -> Result<[u32; N]> {
    let offset = e.body.offset();
    let token = e.body.peek(0).unwrap_or_default();
    let operand = operand(&mut e.body)?;
    let numbers: Option<Vec<u32>> = operand
        .indices
        .iter()
        .map(|index| index.constant())
        .collect();
    match numbers.and_then(|numbers| <[u32; N]>::try_from(numbers).ok()) {
        Some(numbers) if operand.file == file => Ok(numbers),
        _ => Err(Error::Value {
            offset,
            value: token,
            what: "register for this declaration",
        }),
    }
}

fn binding(e: &mut Entry, file: RegisterFile, model_5_1: bool) -> Result<Binding> {
    if model_5_1 {
        let [id, first, last] = registers(e, file)?;
        return Ok(Binding {
            id,
            first,
            last,
            space: 0,
        });
    }
    let [id] = registers(e, file)?;
    Ok(Binding {
        id,
        first: id,
        last: id,
        space: 0,
    })
}

/// Model 5.1 has the register space behind everything else.
fn space(e: &mut Entry, binding: Binding, model_5_1: bool) -> Result<Binding> {
    let space = if model_5_1 {
        e.body.next("a register space")?
    } else {
        0
    };
    Ok(Binding { space, ..binding })
}

fn typed(e: &mut Entry, mask: u32) -> Result<(ResourceDimension, [ReturnType; 4])> {
    let value = e.field(mask);
    let dimension =
        ResourceDimension::from_number(value).ok_or(e.bad(value, "resource dimension"))?;
    let offset = e.body.offset();
    Ok((
        dimension,
        return_types(e.body.next("a resource's return type")?, offset)?,
    ))
}

fn interpolation(e: &Entry, mask: u32) -> Result<Interpolation> {
    let value = e.field(mask);
    Interpolation::from_number(value).ok_or(e.bad(value, "interpolation mode"))
}

fn system_name(e: &mut Entry) -> Result<SystemName> {
    let offset = e.body.offset();
    let value = e.body.next("a system value's name")?;
    SystemName::from_number(value).ok_or(Error::Value {
        offset,
        value,
        what: "system value",
    })
}

fn list(e: &mut Entry, count: u32) -> Result<Vec<u32>> {
    Ok(e.body.take(count as usize, "a list's end")?.rest().to_vec())
}

fn custom_data(class: u32, offset: usize, mut body: Tokens) -> Result<ItemKind> {
    // D3D10_SB_CUSTOMDATA_CLASS
    let class = match class {
        0 => CustomDataClass::Comment,
        1 => CustomDataClass::DebugInfo,
        2 => CustomDataClass::Opaque,
        3 => {
            let (rows, rest) = body.rest().as_chunks::<4>();
            if !rest.is_empty() {
                let value = u32::try_from(rest.len()).unwrap_or(u32::MAX);
                return Err(Error::Length {
                    offset,
                    value,
                    what: "end of an immediate constant buffer",
                });
            }
            return Ok(ItemKind::Declaration(Declaration::ImmediateConstantBuffer(
                rows.to_vec(),
            )));
        }
        4 => return Ok(ItemKind::Message(message(body)?)),
        5 => CustomDataClass::ClipPlaneConstantMappings,
        value => {
            return Err(Error::Value {
                offset,
                value,
                what: "class of custom data",
            });
        }
    };
    Ok(ItemKind::CustomData(class, body.rest().to_vec()))
}

/// Layout from a recorded shader (tests/data/ps_messages): id, format, the text's length without its zero,
/// the count of operands, their length in tokens, the operands, the text padded with zeros.
fn message(mut t: Tokens) -> Result<Message> {
    let what = "a shader message";
    let offset = t.offset();
    let value = t.next(what)?;
    let kind = MessageKind::from_number(value).ok_or(Error::Value {
        offset,
        value,
        what: "shader message",
    })?;
    let offset = t.offset();
    // D3D11_SB_SHADER_MESSAGE_FORMAT
    let formatted = match t.next(what)? {
        0 => false,
        1 => true,
        value => {
            return Err(Error::Value {
                offset,
                value,
                what: "shader message format",
            });
        }
    };
    let text_offset = t.offset();
    let text_length = t.next(what)?;
    let count_offset = t.offset();
    let count = t.next(what)?;
    let length = t.next(what)?;
    let mut body = t.take(length as usize, "the operands of a shader message")?;
    let miscounted = Error::Length {
        offset: count_offset,
        value: count,
        what: "count of a message's operands",
    };
    // Each has a token at least.
    if count > length {
        return Err(miscounted);
    }
    let mut operands = Vec::with_capacity(count as usize);
    while body.left() != 0 && operands.len() < count as usize {
        operands.push(operand(&mut body)?);
    }
    if body.left() != 0 || operands.len() != count as usize {
        return Err(miscounted);
    }
    let text: Vec<u8> = t
        .rest()
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let (text, end) = text
        .split_at_checked(text_length as usize)
        .unwrap_or_default();
    if !(1..=4).contains(&end.len()) || end.iter().any(|&b| b != 0) {
        return Err(Error::Length {
            offset: text_offset,
            value: text_length,
            what: "length of a message's text",
        });
    }
    Ok(Message {
        kind,
        formatted,
        text: text.iter().map(|&b| char::from(b)).collect(),
        operands,
    })
}
