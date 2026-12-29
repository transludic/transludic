//! Input, output and patch constant signatures: ISGN, OSGN, PCSG, and the longer OSG5, ISG1, OSG1, PSG1.
//!
//! Layout: an element count, the offset of the first element, then the elements; names are offsets from the
//! chunk's data. The 24-byte element is read off Wine's dlls/d3dcompiler_43/tests/reflection.c
//! (test_reflection_desc_vs_blob beside the parameters the test expects of it). The longer forms put the
//! stream in front: tests/data has OSG5 beside the Stream D3DReflect gives. The "1" forms add the minimum
//! precision behind. D3DCompiler_43 writes none of those, so that rests on the fields of d3dcommon.h and
//! d3d11shader.h and is tested on tokens built by hand only.

use crate::error::{Error, Result};
use crate::reader::Reader;

/// D3D_REGISTER_COMPONENT_TYPE (d3dcommon.h).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentType {
    Unknown = 0,
    Uint32 = 1,
    Sint32 = 2,
    Float32 = 3,
}

/// D3D_MIN_PRECISION (d3dcommon.h).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignaturePrecision {
    Default = 0,
    Float16 = 1,
    Float2_8 = 2,
    Sint16 = 4,
    Uint16 = 5,
    Any16 = 0xf0,
    Any10 = 0xf1,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub semantic_index: u32,
    /// The value as stored, one of D3D_NAME (d3dcommon.h); 0 for a user semantic and for pixel shader
    /// outputs, whose meaning is only in their name.
    pub system_value: u32,
    pub component_type: ComponentType,
    /// 0xffffffff when the element has no register (SV_Depth, SV_Coverage).
    pub register: u32,
    /// The components the element takes, bit 0 for x.
    pub mask: u8,
    /// For an input the components the shader reads, for an output those it never writes
    /// (D3D11_SIGNATURE_PARAMETER_DESC's ReadWriteMask).
    pub read_write_mask: u8,
    pub stream: u32,
    pub min_precision: SignaturePrecision,
}

pub(crate) fn parse(tag: [u8; 4], data: &[u8], base: usize) -> Result<Vec<Element>> {
    let mut r = Reader::new(data, base);
    let (stream, precision) = match &tag {
        b"OSG5" => (true, false),
        b"ISG1" | b"OSG1" | b"PSG1" => (true, true),
        _ => (false, false),
    };
    let first = if stream { 4 } else { 0 };
    let stride = if precision {
        32
    } else {
        24u32.saturating_add(first)
    };
    let count = r.u32(0, "a signature's element count")?;
    let table = r.u32(4, "a signature's first element")?;
    r.check_table(table, count, stride, "a signature's elements")?;
    let mut out = r.vec(count as usize, table as usize)?;
    for i in 0..count {
        let at = |field: u32| Reader::record(table, i, stride, first.saturating_add(field));
        let component = r.u32(at(12), "a component type")?;
        let masks = r.u32(at(20), "a component mask")?;
        let [mask, read_write_mask, ..] = masks.to_le_bytes();
        if masks >> 16 != 0 || mask > 15 || read_write_mask > 15 {
            return Err(Error::ReservedBits {
                offset: r.file_offset(at(20)),
                token: masks,
                what: "component mask",
            });
        }
        let name = r.u32(at(0), "a semantic name")?;
        out.push(Element {
            name: r.string(name, "a semantic name's end")?,
            semantic_index: r.u32(at(4), "a semantic index")?,
            system_value: r.u32(at(8), "a system value")?,
            component_type: match component {
                0 => ComponentType::Unknown,
                1 => ComponentType::Uint32,
                2 => ComponentType::Sint32,
                3 => ComponentType::Float32,
                value => {
                    return Err(Error::Value {
                        offset: r.file_offset(at(12)),
                        value,
                        what: "component type",
                    });
                }
            },
            register: r.u32(at(16), "a register number")?,
            mask,
            read_write_mask,
            stream: if stream {
                r.u32(Reader::record(table, i, stride, 0), "a stream number")?
            } else {
                0
            },
            min_precision: match if precision {
                r.u32(at(24), "a minimum precision")?
            } else {
                0
            } {
                0 => SignaturePrecision::Default,
                1 => SignaturePrecision::Float16,
                2 => SignaturePrecision::Float2_8,
                4 => SignaturePrecision::Sint16,
                5 => SignaturePrecision::Uint16,
                0xf0 => SignaturePrecision::Any16,
                0xf1 => SignaturePrecision::Any10,
                value => {
                    return Err(Error::Value {
                        offset: r.file_offset(at(24)),
                        value,
                        what: "minimum precision",
                    });
                }
            },
        });
    }
    Ok(out)
}
