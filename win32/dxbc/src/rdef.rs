//! RDEF: constant buffers with their variables and types, and the resources a shader binds.
//!
//! The layout was read off recorded containers beside what D3DReflect says of them (tests/data), and for
//! models 4.0 and 5.1 off the containers in Wine's dlls/d3dcompiler_43/tests/reflection.c. All offsets
//! count from the chunk's data. Header:
//!
//! | word | |
//! |---|---|
//! | 0, 1 | count and offset of the constant buffers |
//! | 2, 3 | count and offset of the bindings |
//! | 4 | the target: version in the low half, stage in the high one |
//! | 5, 6 | compile flags; offset of the compiler's name |
//!
//! From model 5.0 on eight more words follow: "RD11" (0x25441313 for 5.1), the sizes of the header and of
//! the records for buffers, bindings, variables, types and members, and the count of interface slots.

use std::collections::BTreeMap;

use crate::enums::numbered;
use crate::error::{Error, Result};
use crate::reader::Reader;

numbered! {
    /// D3D_CBUFFER_TYPE (d3dcommon.h).
    BufferKind { ConstantBuffer = 0, TextureBuffer = 1, InterfacePointers = 2, ResourceBindInfo = 3 }

    /// D3D_SHADER_INPUT_TYPE (d3dcommon.h).
    BindingKind {
        ConstantBuffer = 0, TextureBuffer = 1, Texture = 2, Sampler = 3, UavTyped = 4, Structured = 5,
        UavStructured = 6, ByteAddress = 7, UavByteAddress = 8, UavAppend = 9, UavConsume = 10,
        UavStructuredWithCounter = 11,
    }

    /// D3D_SHADER_VARIABLE_CLASS (d3dcommon.h).
    TypeClass {
        Scalar = 0, Vector = 1, MatrixRows = 2, MatrixColumns = 3, Object = 4, Struct = 5,
        InterfaceClass = 6, InterfacePointer = 7,
    }

    /// D3D_SHADER_VARIABLE_TYPE (d3dcommon.h).
    BaseType {
        Void = 0, Bool = 1, Int = 2, Float = 3, String = 4, Texture = 5, Texture1D = 6, Texture2D = 7,
        Texture3D = 8, TextureCube = 9, Sampler = 10, Sampler1D = 11, Sampler2D = 12, Sampler3D = 13,
        SamplerCube = 14, PixelShader = 15, VertexShader = 16, PixelFragment = 17, VertexFragment = 18,
        Uint = 19, Uint8 = 20, GeometryShader = 21, Rasterizer = 22, DepthStencil = 23, Blend = 24,
        Buffer = 25, CBuffer = 26, TBuffer = 27, Texture1DArray = 28, Texture2DArray = 29,
        RenderTargetView = 30, DepthStencilView = 31, Texture2DMs = 32, Texture2DMsArray = 33,
        TextureCubeArray = 34, HullShader = 35, DomainShader = 36, InterfacePointer = 37,
        ComputeShader = 38, Double = 39, RwTexture1D = 40, RwTexture1DArray = 41, RwTexture2D = 42,
        RwTexture2DArray = 43, RwTexture3D = 44, RwBuffer = 45, ByteAddressBuffer = 46,
        RwByteAddressBuffer = 47, StructuredBuffer = 48, RwStructuredBuffer = 49,
        AppendStructuredBuffer = 50, ConsumeStructuredBuffer = 51, Min8Float = 52, Min10Float = 53,
        Min16Float = 54, Min12Int = 55, Min16Int = 56, Min16Uint = 57,
    }

    /// D3D_RESOURCE_RETURN_TYPE (d3dcommon.h); 0 for what has none.
    BindingReturnType {
        None = 0, Unorm = 1, Snorm = 2, Sint = 3, Uint = 4, Float = 5, Mixed = 6, Double = 7, Continued = 8,
    }

    /// D3D_SRV_DIMENSION (d3dcommon.h), numbered otherwise than the token format's dimensions.
    BindingDimension {
        Unknown = 0, Buffer = 1, Texture1D = 2, Texture1DArray = 3, Texture2D = 4, Texture2DArray = 5,
        Texture2DMs = 6, Texture2DMsArray = 7, Texture3D = 8, TextureCube = 9, TextureCubeArray = 10,
        BufferEx = 11,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resources {
    /// As stored, for example 0xffff0500 for ps_5_0.
    pub target: u32,
    /// D3DCOMPILE_*.
    pub flags: u32,
    pub creator: String,
    /// How many slots for class instances an ID3D11ClassLinkage has to fill.
    pub interface_slots: u32,
    pub buffers: Vec<Buffer>,
    pub bindings: Vec<Binding>,
    /// The types that variables and other types refer to by index. Each comes after the ones it uses.
    pub types: Vec<Type>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Buffer {
    pub name: String,
    pub kind: BufferKind,
    /// D3D_CBF_*.
    pub flags: u32,
    /// In bytes.
    pub size: u32,
    pub variables: Vec<Variable>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    /// In bytes from the buffer's start.
    pub offset: u32,
    pub size: u32,
    /// D3D_SVF_*: bit 1 says that the shader uses it.
    pub flags: u32,
    /// An index into Resources::types.
    pub ty: usize,
    /// `size` bytes, if the source gives a value.
    pub default: Option<Vec<u8>>,
    /// Slots of texture and sampler members, from model 5.0 on.
    pub slots: Option<VariableSlots>,
}

/// As in D3D11_SHADER_VARIABLE_DESC: a start of 0xffffffff when there are none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VariableSlots {
    pub first_texture: u32,
    pub textures: u32,
    pub first_sampler: u32,
    pub samplers: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Type {
    /// Only from model 5.0 on.
    pub name: Option<String>,
    pub class: TypeClass,
    pub base: BaseType,
    pub rows: u16,
    pub columns: u16,
    /// 0 when it is no array.
    pub elements: u16,
    pub members: Vec<Member>,
    /// For an interface pointer, the interface: an index into Resources::types, as the ones below.
    pub sub_type: Option<usize>,
    pub base_class: Option<usize>,
    pub interfaces: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub ty: usize,
    /// In bytes from the start of the type.
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub name: String,
    pub kind: BindingKind,
    pub return_type: BindingReturnType,
    pub dimension: BindingDimension,
    /// As stored; D3DReflect's NumSamples: 0xffffffff for textures and typed buffers without a count, the
    /// stride for structured buffers.
    pub samples: u32,
    pub slot: u32,
    /// 0 for an array without end.
    pub count: u32,
    /// D3D_SIF_*.
    pub flags: u32,
    /// 0 up to model 5.0.
    pub space: u32,
    /// The number instructions use in model 5.1; the slot before.
    pub id: u32,
}

/// Types nested deeper than this are an error. HLSL has no recursive types, and no recorded shader gets
/// past 4.
const MAX_NESTING: usize = 32;

const RD11: u32 = u32::from_le_bytes(*b"RD11");
const MODEL_5_1: u32 = 0x2544_1313;

struct Parser<'a> {
    r: Reader<'a>,
    longer: bool,
    types: Vec<Type>,
    /// Where each finished type was read.
    known: BTreeMap<u32, usize>,
}

pub(crate) fn parse(data: &[u8], base: usize) -> Result<Resources> {
    let mut r = Reader::new(data, base);
    let word = |index: usize| {
        r.u32(
            index.saturating_mul(4),
            "the header of the resource definitions",
        )
    };
    let (buffer_count, buffer_table) = (word(0)?, word(1)?);
    let (binding_count, binding_table) = (word(2)?, word(3)?);
    let (target, flags, creator) = (word(4)?, word(5)?, word(6)?);
    let longer = target & 0xffff >= 0x500;
    let mut interface_slots = 0;
    let mut binding_size = 32;
    if longer {
        let magic = word(7)?;
        binding_size = match magic {
            RD11 => 32,
            MODEL_5_1 => 40,
            value => {
                let what = "tag of the longer resource definitions";
                return Err(Error::Value {
                    offset: r.file_offset(28),
                    value,
                    what,
                });
            }
        };
        // The sizes are the only ones there are, so another one means another layout.
        for (index, expected) in [
            (8, 60),
            (9, 24),
            (10, binding_size),
            (11, 40),
            (12, 36),
            (13, 12),
        ] {
            let value = word(index)?;
            if value != expected {
                let offset = r.file_offset(index.saturating_mul(4));
                return Err(Error::Length {
                    offset,
                    value,
                    what: "size of a record",
                });
            }
        }
        interface_slots = word(14)?;
    }
    let creator = r.string(creator, "the compiler's name")?;
    let bindings = bindings(&mut r, binding_table, binding_count, binding_size)?;

    let mut p = Parser {
        r,
        longer,
        types: Vec::new(),
        known: BTreeMap::new(),
    };
    p.r.check_table(buffer_table, buffer_count, 24, "the constant buffers")?;
    let mut buffers = Vec::with_capacity(buffer_count as usize);
    for i in 0..buffer_count {
        buffers.push(p.buffer(Reader::record(buffer_table, i, 24, 0))?);
    }
    Ok(Resources {
        target,
        flags,
        creator,
        interface_slots,
        buffers,
        bindings,
        types: p.types,
    })
}

fn bindings(r: &mut Reader, table: u32, count: u32, size: u32) -> Result<Vec<Binding>> {
    r.check_table(table, count, size, "the bound resources")?;
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let at = |field: u32| Reader::record(table, i, size, field);
        let word = |field: u32| r.u32(at(field), "a bound resource");
        let bad = |field: u32, value, what| Error::Value {
            offset: r.file_offset(at(field)),
            value,
            what,
        };
        let (kind, returns, dimension) = (word(4)?, word(8)?, word(12)?);
        let (kind, return_type, dimension) = (
            BindingKind::from_number(kind).ok_or(bad(4, kind, "kind of bound resource"))?,
            BindingReturnType::from_number(returns).ok_or(bad(8, returns, "return type"))?,
            BindingDimension::from_number(dimension).ok_or(bad(
                12,
                dimension,
                "resource dimension",
            ))?,
        );
        let slot = word(20)?;
        let (space, id) = if size == 40 {
            (word(32)?, word(36)?)
        } else {
            (0, slot)
        };
        let (name, samples, count, flags) = (word(0)?, word(16)?, word(24)?, word(28)?);
        let name = r.string(name, "a bound resource's name")?;
        out.push(Binding {
            name,
            kind,
            return_type,
            dimension,
            samples,
            slot,
            count,
            flags,
            space,
            id,
        });
    }
    Ok(out)
}

impl Parser<'_> {
    fn buffer(&mut self, at: usize) -> Result<Buffer> {
        let word = |field: usize| self.r.u32(at.saturating_add(field), "a constant buffer");
        let (name, count, table) = (word(0)?, word(4)?, word(8)?);
        let (size, flags, kind) = (word(12)?, word(16)?, word(20)?);
        let offset = self.r.file_offset(at.saturating_add(20));
        let kind = BufferKind::from_number(kind).ok_or(Error::Value {
            offset,
            value: kind,
            what: "kind of constant buffer",
        })?;
        let name = self.r.string(name, "a constant buffer's name")?;
        let record = if self.longer { 40 } else { 24 };
        self.r
            .check_table(table, count, record, "a constant buffer's variables")?;
        self.r.spend(count as usize, at)?;
        let mut variables = Vec::with_capacity(count as usize);
        for i in 0..count {
            variables.push(self.variable(Reader::record(table, i, record, 0))?);
        }
        Ok(Buffer {
            name,
            kind,
            flags,
            size,
            variables,
        })
    }

    fn variable(&mut self, at: usize) -> Result<Variable> {
        let word = |field: usize| self.r.u32(at.saturating_add(field), "a variable");
        let (name, offset, size, flags) = (word(0)?, word(4)?, word(8)?, word(12)?);
        let (ty, default) = (word(16)?, word(20)?);
        let slots = if self.longer {
            Some(VariableSlots {
                first_texture: word(24)?,
                textures: word(28)?,
                first_sampler: word(32)?,
                samplers: word(36)?,
            })
        } else {
            None
        };
        let default = if default == 0 {
            None
        } else {
            self.r.spend(size as usize, at)?;
            Some(
                self.r
                    .bytes(
                        default as usize,
                        size as usize,
                        "a variable's default value",
                    )?
                    .to_vec(),
            )
        };
        let name = self.r.string(name, "a variable's name")?;
        Ok(Variable {
            name,
            offset,
            size,
            flags,
            ty: self.ty(ty, 0)?,
            default,
            slots,
        })
    }

    /// The type at `at`, read once however many refer to it.
    fn ty(&mut self, at: u32, depth: usize) -> Result<usize> {
        if let Some(&index) = self.known.get(&at) {
            return Ok(index);
        }
        let start = at as usize;
        if depth > MAX_NESTING {
            return Err(Error::Nesting {
                offset: self.r.file_offset(start),
                what: "types",
            });
        }
        let word = |field: usize| self.r.u32(start.saturating_add(field), "a type");
        let halves = |field: usize| word(field).map(|w| (w & 0xffff, (w >> 16) as u16));
        let ((class, base), (rows, columns), (elements, count)) =
            (halves(0)?, halves(4)?, halves(8)?);
        let table = word(12)?;
        let (sub_type, base_class, interface_count, interface_list, name) = if self.longer {
            (word(16)?, word(20)?, word(24)?, word(28)?, Some(word(32)?))
        } else {
            (0, 0, 0, 0, None)
        };
        let bad = |value, what| Error::Value {
            offset: self.r.file_offset(start),
            value,
            what,
        };
        let class = TypeClass::from_number(class).ok_or(bad(class, "class of type"))?;
        let base = u32::from(base);
        let base = BaseType::from_number(base).ok_or(bad(base, "base type"))?;

        let name = name
            .map(|name| self.r.string(name, "a type's name"))
            .transpose()?;
        let deeper = depth.saturating_add(1);
        let count = u32::from(count);
        self.r.check_table(table, count, 12, "a type's members")?;
        self.r.spend(count as usize, start)?;
        let mut members = Vec::with_capacity(count as usize);
        for i in 0..count {
            let word = |field: u32| {
                self.r
                    .u32(Reader::record(table, i, 12, field), "a type's member")
            };
            let (name, ty, offset) = (word(0)?, word(4)?, word(8)?);
            let name = self.r.string(name, "a member's name")?;
            members.push(Member {
                name,
                ty: self.ty(ty, deeper)?,
                offset,
            });
        }
        let sub_type = if sub_type != 0 {
            Some(self.ty(sub_type, deeper)?)
        } else {
            None
        };
        let base_class = if base_class != 0 {
            Some(self.ty(base_class, deeper)?)
        } else {
            None
        };
        self.r
            .check_table(interface_list, interface_count, 4, "a class's interfaces")?;
        self.r.spend(interface_count as usize, start)?;
        let mut interfaces = Vec::with_capacity(interface_count as usize);
        for i in 0..interface_count {
            let ty = self.r.u32(
                Reader::record(interface_list, i, 4, 0),
                "a class's interface",
            )?;
            interfaces.push(self.ty(ty, deeper)?);
        }
        let (rows, elements) = (rows as u16, elements as u16);
        let index = self.types.len();
        self.types.push(Type {
            name,
            class,
            base,
            rows,
            columns,
            elements,
            members,
            sub_type,
            base_class,
            interfaces,
        });
        self.known.insert(at, index);
        Ok(index)
    }
}
