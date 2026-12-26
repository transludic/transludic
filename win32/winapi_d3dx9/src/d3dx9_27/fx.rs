// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-port dlls/d3dx9_36/effect.c (LGPL-2.1-or-later)
// A port of Wine's effect parser and runtime. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/effect.c:
//   Copyright 2010 Christian Costa
//   Copyright 2011 Rico Schüller
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! The D3DX 9 effect model: the fx_2_0 binary parser, parameters with their reflection and name
//! lookup, techniques, passes and state assignments, and turning a pass's states into device
//! operations. Ported from Wine's dlls/d3dx9_36/effect.c (LGPL; read and ported, not linked).
//!
//! Nothing here touches guest memory or the device: objects that need them (shaders, strings)
//! are listed for the caller to create, and applying a pass yields [`Op`]s for the caller to
//! send to the device or the game's state manager. That keeps this testable natively and the
//! same in the browser.

use std::collections::HashMap;

use super::preshader::ParamEval;

// D3DXPARAMETER_CLASS.
pub const PC_SCALAR: u32 = 0;
pub const PC_VECTOR: u32 = 1;
pub const PC_MATRIX_ROWS: u32 = 2;
pub const PC_MATRIX_COLUMNS: u32 = 3;
pub const PC_OBJECT: u32 = 4;
pub const PC_STRUCT: u32 = 5;

// D3DXPARAMETER_TYPE.
pub const PT_VOID: u32 = 0;
pub const PT_BOOL: u32 = 1;
pub const PT_INT: u32 = 2;
pub const PT_FLOAT: u32 = 3;
pub const PT_STRING: u32 = 4;
pub const PT_TEXTURE: u32 = 5;
pub const PT_TEXTURE1D: u32 = 6;
pub const PT_TEXTURE2D: u32 = 7;
pub const PT_TEXTURE3D: u32 = 8;
pub const PT_TEXTURECUBE: u32 = 9;
pub const PT_SAMPLER: u32 = 10;
pub const PT_SAMPLER1D: u32 = 11;
pub const PT_SAMPLER2D: u32 = 12;
pub const PT_SAMPLER3D: u32 = 13;
pub const PT_SAMPLERCUBE: u32 = 14;
pub const PT_PIXELSHADER: u32 = 15;
pub const PT_VERTEXSHADER: u32 = 16;

/// D3DX_PARAMETER_ANNOTATION.
pub const PARAMETER_ANNOTATION: u32 = 4;
/// D3DVERTEXTEXTURESAMPLER0.
const VERTEX_TEXTURE_SAMPLER0: u32 = 257;

pub fn is_sampler(ty: u32) -> bool {
    (PT_SAMPLER..=PT_SAMPLERCUBE).contains(&ty)
}

pub fn is_texture(ty: u32) -> bool {
    (PT_TEXTURE..=PT_TEXTURECUBE).contains(&ty)
}

pub fn is_shader(ty: u32) -> bool {
    ty == PT_VERTEXSHADER || ty == PT_PIXELSHADER
}

/// Parse errors (D3DXERR_INVALIDDATA in D3DX).
#[derive(Debug)]
pub struct Error(pub String);

type Result<T> = std::result::Result<T, Error>;

fn err<T>(s: impl Into<String>) -> Result<T> {
    Err(Error(s.into()))
}

// State classes (Wine's enum STATE_CLASS).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateClass {
    LightEnable,
    Fvf,
    Light,
    Material,
    NPatchMode,
    PixelShader,
    RenderState,
    SetSampler,
    SamplerState,
    Texture,
    TextureStage,
    Transform,
    VertexShader,
    ShaderConst,
}

use StateClass as SC;

// Light fields (Wine's LIGHT_TYPE): offsets in dwords into D3DLIGHT9, and their sizes.
const LIGHT_FIELDS: [(usize, usize); 13] = [
    (0, 1),  // Type
    (1, 4),  // Diffuse
    (5, 4),  // Specular
    (9, 4),  // Ambient
    (13, 3), // Position
    (16, 3), // Direction
    (19, 1), // Range
    (20, 1), // Falloff
    (21, 1), // Attenuation0
    (22, 1), // Attenuation1
    (23, 1), // Attenuation2
    (24, 1), // Theta
    (25, 1), // Phi
];
// Material fields (Wine's MATERIAL_TYPE): offsets in dwords into D3DMATERIAL9.
const MATERIAL_FIELDS: [(usize, usize); 5] = [(0, 4), (4, 4), (8, 4), (12, 4), (16, 1)];

// Shader constant kinds (Wine's SHADER_CONSTANT_TYPE).
pub const SCT_VSFLOAT: u32 = 0;
pub const SCT_VSBOOL: u32 = 1;
pub const SCT_VSINT: u32 = 2;
pub const SCT_PSFLOAT: u32 = 3;
pub const SCT_PSBOOL: u32 = 4;
pub const SCT_PSINT: u32 = 5;

/// The fx_2_0 state operations, in their file order: (class, the D3D state or sub-kind, name).
pub static STATE_TABLE: &[(StateClass, u32, &str)] = &{
    const fn rs(op: u32, name: &'static str) -> (StateClass, u32, &'static str) {
        (SC::RenderState, op, name)
    }
    const fn tss(op: u32, name: &'static str) -> (StateClass, u32, &'static str) {
        (SC::TextureStage, op, name)
    }
    const fn ss(op: u32, name: &'static str) -> (StateClass, u32, &'static str) {
        (SC::SamplerState, op, name)
    }
    [
        rs(7, "ZENABLE"),
        rs(8, "FILLMODE"),
        rs(9, "SHADEMODE"),
        rs(14, "ZWRITEENABLE"),
        rs(15, "ALPHATESTENABLE"),
        rs(16, "LASTPIXEL"),
        rs(19, "SRCBLEND"),
        rs(20, "DESTBLEND"),
        rs(22, "CULLMODE"),
        rs(23, "ZFUNC"),
        rs(24, "ALPHAREF"),
        rs(25, "ALPHAFUNC"),
        rs(26, "DITHERENABLE"),
        rs(27, "ALPHABLENDENABLE"),
        rs(28, "FOGENABLE"),
        rs(29, "SPECULARENABLE"),
        rs(34, "FOGCOLOR"),
        rs(35, "FOGTABLEMODE"),
        rs(36, "FOGSTART"),
        rs(37, "FOGEND"),
        rs(38, "FOGDENSITY"),
        rs(48, "RANGEFOGENABLE"),
        rs(52, "STENCILENABLE"),
        rs(53, "STENCILFAIL"),
        rs(54, "STENCILZFAIL"),
        rs(55, "STENCILPASS"),
        rs(56, "STENCILFUNC"),
        rs(57, "STENCILREF"),
        rs(58, "STENCILMASK"),
        rs(59, "STENCILWRITEMASK"),
        rs(60, "TEXTUREFACTOR"),
        rs(128, "WRAP0"),
        rs(129, "WRAP1"),
        rs(130, "WRAP2"),
        rs(131, "WRAP3"),
        rs(132, "WRAP4"),
        rs(133, "WRAP5"),
        rs(134, "WRAP6"),
        rs(135, "WRAP7"),
        rs(198, "WRAP8"),
        rs(199, "WRAP9"),
        rs(200, "WRAP10"),
        rs(201, "WRAP11"),
        rs(202, "WRAP12"),
        rs(203, "WRAP13"),
        rs(204, "WRAP14"),
        rs(205, "WRAP15"),
        rs(136, "CLIPPING"),
        rs(137, "LIGHTING"),
        rs(139, "AMBIENT"),
        rs(140, "FOGVERTEXMODE"),
        rs(141, "COLORVERTEX"),
        rs(142, "LOCALVIEWER"),
        rs(143, "NORMALIZENORMALS"),
        rs(145, "DIFFUSEMATERIALSOURCE"),
        rs(146, "SPECULARMATERIALSOURCE"),
        rs(147, "AMBIENTMATERIALSOURCE"),
        rs(148, "EMISSIVEMATERIALSOURCE"),
        rs(151, "VERTEXBLEND"),
        rs(152, "CLIPPLANEENABLE"),
        rs(154, "POINTSIZE"),
        rs(155, "POINTSIZE_MIN"),
        // fx_2_0 lists the maximum here, after the minimum (issue 620).
        rs(166, "POINTSIZE_MAX"),
        rs(156, "POINTSPRITEENABLE"),
        rs(157, "POINTSCALEENABLE"),
        rs(158, "POINTSCALE_A"),
        rs(159, "POINTSCALE_B"),
        rs(160, "POINTSCALE_C"),
        rs(161, "MULTISAMPLEANTIALIAS"),
        rs(162, "MULTISAMPLEMASK"),
        rs(163, "PATCHEDGESTYLE"),
        rs(165, "DEBUGMONITORTOKEN"),
        rs(167, "INDEXEDVERTEXBLENDENABLE"),
        rs(168, "COLORWRITEENABLE"),
        rs(170, "TWEENFACTOR"),
        rs(171, "BLENDOP"),
        rs(172, "POSITIONDEGREE"),
        rs(173, "NORMALDEGREE"),
        rs(174, "SCISSORTESTENABLE"),
        rs(175, "SLOPESCALEDEPTHBIAS"),
        rs(176, "ANTIALIASEDLINEENABLE"),
        rs(178, "MINTESSELLATIONLEVEL"),
        rs(179, "MAXTESSELLATIONLEVEL"),
        rs(180, "ADAPTIVETESS_X"),
        rs(181, "ADAPTIVETESS_Y"),
        rs(182, "ADAPTIVETESS_Z"),
        rs(183, "ADAPTIVETESS_W"),
        rs(184, "ENABLEADAPTIVETESSELLATION"),
        rs(185, "TWOSIDEDSTENCILMODE"),
        rs(186, "CCW_STENCILFAIL"),
        rs(187, "CCW_STENCILZFAIL"),
        rs(188, "CCW_STENCILPASS"),
        rs(189, "CCW_STENCILFUNC"),
        rs(190, "COLORWRITEENABLE1"),
        rs(191, "COLORWRITEENABLE2"),
        rs(192, "COLORWRITEENABLE3"),
        rs(193, "BLENDFACTOR"),
        rs(194, "SRGBWRITEENABLE"),
        rs(195, "DEPTHBIAS"),
        rs(206, "SEPARATEALPHABLENDENABLE"),
        rs(207, "SRCBLENDALPHA"),
        rs(208, "DESTBLENDALPHA"),
        rs(209, "BLENDOPALPHA"),
        tss(1, "COLOROP"),
        tss(26, "COLORARG0"),
        tss(2, "COLORARG1"),
        tss(3, "COLORARG2"),
        tss(4, "ALPHAOP"),
        tss(27, "ALPHAARG0"),
        tss(5, "ALPHAARG1"),
        tss(6, "ALPHAARG2"),
        tss(28, "RESULTARG"),
        tss(7, "BUMPENVMAT00"),
        tss(8, "BUMPENVMAT01"),
        tss(9, "BUMPENVMAT10"),
        tss(10, "BUMPENVMAT11"),
        tss(11, "TEXCOORDINDEX"),
        tss(22, "BUMPENVLSCALE"),
        tss(23, "BUMPENVLOFFSET"),
        tss(24, "TEXTURETRANSFORMFLAGS"),
        tss(32, "CONSTANT"),
        (SC::NPatchMode, 0, "NPatchMode"),
        (SC::Fvf, 0, "FVF"),
        (SC::Transform, 3, "PROJECTION"),
        (SC::Transform, 2, "VIEW"),
        (SC::Transform, 256, "WORLD"),
        (SC::Transform, 16, "TEXTURE0"),
        (SC::Material, 0, "MaterialDiffuse"),
        (SC::Material, 1, "MaterialAmbient"),
        (SC::Material, 2, "MaterialSpecular"),
        (SC::Material, 3, "MaterialEmissive"),
        (SC::Material, 4, "MaterialPower"),
        (SC::Light, 0, "LightType"),
        (SC::Light, 1, "LightDiffuse"),
        (SC::Light, 2, "LightSpecular"),
        (SC::Light, 3, "LightAmbient"),
        (SC::Light, 4, "LightPosition"),
        (SC::Light, 5, "LightDirection"),
        (SC::Light, 6, "LightRange"),
        (SC::Light, 7, "LightFallOff"),
        (SC::Light, 8, "LightAttenuation0"),
        (SC::Light, 9, "LightAttenuation1"),
        (SC::Light, 10, "LightAttenuation2"),
        (SC::Light, 11, "LightTheta"),
        (SC::Light, 12, "LightPhi"),
        (SC::LightEnable, 0, "LightEnable"),
        (SC::VertexShader, 0, "Vertexshader"),
        (SC::PixelShader, 0, "Pixelshader"),
        (SC::ShaderConst, SCT_VSFLOAT, "VertexShaderConstantF"),
        (SC::ShaderConst, SCT_VSBOOL, "VertexShaderConstantB"),
        (SC::ShaderConst, SCT_VSINT, "VertexShaderConstantI"),
        (SC::ShaderConst, SCT_VSFLOAT, "VertexShaderConstant"),
        (SC::ShaderConst, SCT_VSFLOAT, "VertexShaderConstant1"),
        (SC::ShaderConst, SCT_VSFLOAT, "VertexShaderConstant2"),
        (SC::ShaderConst, SCT_VSFLOAT, "VertexShaderConstant3"),
        (SC::ShaderConst, SCT_VSFLOAT, "VertexShaderConstant4"),
        (SC::ShaderConst, SCT_PSFLOAT, "PixelShaderConstantF"),
        (SC::ShaderConst, SCT_PSBOOL, "PixelShaderConstantB"),
        (SC::ShaderConst, SCT_PSINT, "PixelShaderConstantI"),
        (SC::ShaderConst, SCT_PSFLOAT, "PixelShaderConstant"),
        (SC::ShaderConst, SCT_PSFLOAT, "PixelShaderConstant1"),
        (SC::ShaderConst, SCT_PSFLOAT, "PixelShaderConstant2"),
        (SC::ShaderConst, SCT_PSFLOAT, "PixelShaderConstant3"),
        (SC::ShaderConst, SCT_PSFLOAT, "PixelShaderConstant4"),
        (SC::Texture, 0, "Texture"),
        ss(1, "AddressU"),
        ss(2, "AddressV"),
        ss(3, "AddressW"),
        ss(4, "BorderColor"),
        ss(5, "MagFilter"),
        ss(6, "MinFilter"),
        ss(7, "MipFilter"),
        ss(8, "MipMapLodBias"),
        ss(9, "MaxMipLevel"),
        ss(10, "MaxAnisotropy"),
        ss(11, "SRGBTexture"),
        ss(12, "ElementIndex"),
        ss(13, "DMAPOffset"),
        (SC::SetSampler, 0, "Sampler"),
    ]
};

/// A parameter, annotation, structure member, array element or state value.
#[derive(Clone, Debug, Default)]
pub struct Param {
    pub name: String,
    pub semantic: Option<String>,
    pub class: u32,
    pub ty: u32,
    pub rows: u32,
    pub columns: u32,
    pub element_count: u32,
    pub member_count: u32,
    pub flags: u32,
    pub bytes: u32,
    pub object_id: u32,
    /// Elements (if element_count) or structure members.
    pub members: Vec<usize>,
    /// Byte offset of the value in [`Effect::values`].
    pub data: usize,
    /// The top-level parameter this belongs to (None for annotations and state values).
    pub top: Option<usize>,
    /// Annotations (top-level parameters only).
    pub annotations: Vec<usize>,
    /// The name in the effect's name table (`a.b[2]`, `a@anno`), if it is in it.
    pub full_name: Option<String>,
    pub eval: Option<Box<ParamEval>>,
    /// Sampler states (sampler types).
    pub sampler: Option<Vec<State>>,
    /// Top-level parameters: the version of their last change.
    pub update_version: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateType {
    Constant,
    Parameter,
    Fxlc,
    ArraySelector,
}

#[derive(Clone, Debug)]
pub struct State {
    pub operation: u32,
    pub index: u32,
    pub ty: StateType,
    /// The state's own value (a parameter in the arena).
    pub param: usize,
    pub referenced: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Object {
    pub data: Vec<u8>,
    pub param: Option<usize>,
    pub creation_failed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Pass {
    pub name: String,
    pub annotations: Vec<usize>,
    pub states: Vec<State>,
    pub update_version: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Technique {
    pub name: String,
    pub annotations: Vec<usize>,
    pub passes: Vec<Pass>,
    /// Device state saved by Begin, restored by End (without D3DXFX_DONOTSAVESTATE).
    pub saved: Option<Vec<Op>>,
}

/// What a pass does to the device (or the game's state manager, which has the same methods).
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    RenderState(u32, u32),
    Fvf(u32),
    Texture(u32, u32),
    TextureStage(u32, u32, u32),
    SamplerState(u32, u32, u32),
    VertexShader(u32),
    PixelShader(u32),
    Transform(u32, [u32; 16]),
    LightEnable(u32, u32),
    Light(u32, [u32; 26]),
    Material([u32; 17]),
    NPatchMode(f32),
    /// Shader constants: pixel shader?, kind (0 float, 1 int, 2 bool), start register, data.
    Const(bool, u8, u32, Vec<u32>),
}

/// Objects the caller has to create after parsing: (object id, its parameter).
pub type Pending = Vec<usize>;

/// A parsed effect.
#[derive(Clone, Debug, Default)]
pub struct Effect {
    pub params: Vec<Param>,
    /// The top-level parameters, in order.
    pub top: Vec<usize>,
    pub techniques: Vec<Technique>,
    pub objects: Vec<Object>,
    /// Parameter values (all dwords: numbers, and guest pointers or object handles for strings,
    /// textures and shaders).
    pub values: Vec<u8>,
    /// Full names of the parameters in the name table.
    pub names: HashMap<String, usize>,
    pub version_counter: u64,
    /// Object ids to create (shaders, strings), in creation order.
    pub pending: Pending,
    pub current_light: [[u32; 26]; 8],
    pub light_updated: u32,
    pub current_material: [u32; 17],
    pub material_updated: bool,
    /// The raw value image (values.rs `RawLayout`), worked out at the first SetRawValue.
    pub raw_layout: std::sync::OnceLock<std::sync::Arc<super::values::RawLayout>>,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn at(data: &'a [u8], pos: usize) -> Self {
        Reader { data, pos }
    }
    fn u32(&mut self) -> Result<u32> {
        let v = self
            .data
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| Error(format!("read past the end at {:#x}", self.pos)))?;
        self.pos += 4;
        Ok(u32::from_le_bytes(v.try_into().unwrap()))
    }
}

pub fn u32_at(data: &[u8], pos: usize) -> u32 {
    data.get(pos..pos + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .unwrap_or(0)
}

/// A name in the effect's data: a length (with its NUL) then the bytes.
fn parse_name(data: &[u8], offset: u32) -> Result<Option<String>> {
    let mut r = Reader::at(data, offset as usize);
    let size = r.u32()? as usize;
    if size == 0 {
        return Ok(None);
    }
    let bytes = data
        .get(r.pos..r.pos + size)
        .ok_or_else(|| Error("name past the end".into()))?;
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(size);
    Ok(Some(String::from_utf8_lossy(&bytes[..end]).into_owned()))
}

// Conversions between parameter types (Wine's get_bool/get_int/get_float/set_number).
fn get_bool(ty: u32, v: u32) -> u32 {
    match ty {
        PT_FLOAT | PT_INT | PT_BOOL => (v != 0) as u32,
        PT_VOID => v,
        _ => 0,
    }
}

fn get_int(ty: u32, v: u32) -> u32 {
    match ty {
        PT_FLOAT => (f32::from_bits(v) as i32) as u32,
        PT_INT | PT_VOID => v,
        PT_BOOL => get_bool(ty, v),
        _ => 0,
    }
}

fn get_float(ty: u32, v: u32) -> u32 {
    match ty {
        PT_FLOAT | PT_VOID => v,
        PT_INT => (v as i32 as f32).to_bits(),
        PT_BOOL => (get_bool(ty, v) as f32).to_bits(),
        _ => 0,
    }
}

/// `v` of type `from` as type `to`.
pub fn convert(to: u32, v: u32, from: u32) -> u32 {
    if to == from {
        return v;
    }
    match to {
        PT_FLOAT => get_float(from, v),
        PT_BOOL => get_bool(from, v),
        PT_INT => get_int(from, v),
        _ => 0,
    }
}

impl Effect {
    pub fn word(&self, off: usize) -> u32 {
        u32_at(&self.values, off)
    }

    pub fn set_word(&mut self, off: usize, v: u32) {
        self.values[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// The dwords of a parameter's value.
    pub fn words(&self, p: usize) -> Vec<u32> {
        let p = &self.params[p];
        (0..p.bytes as usize / 4)
            .map(|i| self.word(p.data + 4 * i))
            .collect()
    }

    fn new_param(&mut self, p: Param) -> usize {
        self.params.push(p);
        self.params.len() - 1
    }

    fn alloc_values(&mut self, bytes: u32) -> usize {
        let off = self.values.len();
        self.values
            .resize(off + bytes.next_multiple_of(4) as usize, 0);
        off
    }

    /// Parse a compiled effect (fx_2_0, starting with 0xfeff0901).
    pub fn parse(blob: &[u8]) -> Result<Effect> {
        let tag = u32_at(blob, 0);
        if tag != 0xfeff_0901 {
            return err(format!("not fx_2_0: tag {tag:#x}"));
        }
        let offset = u32_at(blob, 4);
        let data = blob.get(8..).unwrap_or(&[]);
        let mut e = Effect::default();
        e.parse_effect(data, offset as usize)?;
        Ok(e)
    }

    fn parse_effect(&mut self, data: &[u8], start: usize) -> Result<()> {
        let mut r = Reader::at(data, start);
        let params_count = r.u32()?;
        let technique_count = r.u32()?;
        let _shader_count = r.u32()?;
        let object_count = r.u32()?;
        if object_count > 1 << 20 || params_count > 1 << 20 {
            return err("implausible counts");
        }
        self.objects = vec![Object::default(); object_count as usize];
        for _ in 0..params_count {
            let p = self.parse_top_level_parameter(data, &mut r)?;
            self.top.push(p);
            self.set_top_level(p, p);
            self.add_to_names(p, None, '\0', 0);
        }
        for _ in 0..technique_count {
            let t = self.parse_technique(data, &mut r)?;
            self.techniques.push(t);
        }
        let string_count = r.u32()?;
        let resource_count = r.u32()?;
        for _ in 0..string_count {
            let id = r.u32()?;
            self.copy_data(data, id, &mut r)?;
            if !self.object(id)?.data.is_empty() {
                self.pending.push(id as usize);
            }
        }
        for _ in 0..resource_count {
            self.parse_resource(data, &mut r)?;
        }
        for i in 0..self.top.len() {
            let p = self.top[i];
            self.set_dirty(p);
        }
        Ok(())
    }

    fn object(&self, id: u32) -> Result<&Object> {
        self.objects
            .get(id as usize)
            .ok_or_else(|| Error(format!("object id {id} out of range")))
    }

    fn set_top_level(&mut self, p: usize, top: usize) {
        self.params[p].top = Some(top);
        for m in self.params[p].members.clone() {
            self.set_top_level(m, top);
        }
    }

    /// Wine's add_param_to_tree: give `p` its full name and record it.
    fn add_to_names(&mut self, p: usize, parent: Option<usize>, separator: char, element: u32) {
        let full = match parent.and_then(|pp| self.params[pp].full_name.clone()) {
            Some(pn) => {
                if separator == '[' {
                    format!("{pn}[{element}]")
                } else {
                    format!("{pn}{separator}{}", self.params[p].name)
                }
            }
            None => self.params[p].name.clone(),
        };
        self.params[p].full_name = Some(full.clone());
        self.names.entry(full).or_insert(p);
        if self.params[p].top == Some(p) {
            for a in self.params[p].annotations.clone() {
                self.add_to_names(a, Some(p), '@', 0);
            }
        }
        let members = self.params[p].members.clone();
        if self.params[p].element_count != 0 {
            for (i, m) in members.into_iter().enumerate() {
                self.add_to_names(m, Some(p), '[', i as u32);
            }
        } else {
            for m in members {
                self.add_to_names(m, Some(p), '.', 0);
            }
        }
    }

    /// Wine's d3dx_parse_effect_typedef. `parent`: the array whose element this is.
    fn parse_typedef(
        &mut self,
        data: &[u8],
        r: &mut Reader,
        parent: Option<usize>,
        flags: u32,
    ) -> Result<usize> {
        let mut p = Param {
            flags,
            ..Default::default()
        };
        match parent {
            None => {
                p.ty = r.u32()?;
                p.class = r.u32()?;
                p.name = parse_name(data, r.u32()?)?.unwrap_or_default();
                p.semantic = parse_name(data, r.u32()?)?;
                p.element_count = r.u32()?;
                match p.class {
                    PC_VECTOR => {
                        p.columns = r.u32()?;
                        p.rows = r.u32()?;
                        p.bytes = 4 * p.rows * p.columns;
                    }
                    PC_SCALAR | PC_MATRIX_ROWS | PC_MATRIX_COLUMNS => {
                        p.rows = r.u32()?;
                        p.columns = r.u32()?;
                        p.bytes = 4 * p.rows * p.columns;
                    }
                    PC_STRUCT => p.member_count = r.u32()?,
                    PC_OBJECT => {
                        if is_sampler(p.ty) {
                            p.bytes = 0;
                        } else if p.ty == PT_STRING || is_texture(p.ty) || is_shader(p.ty) {
                            p.bytes = 4;
                        } else {
                            log::warn!("d3dx: unhandled object type {}", p.ty);
                        }
                    }
                    c => log::warn!("d3dx: unhandled parameter class {c}"),
                }
            }
            Some(parent) => {
                let a = &self.params[parent];
                p.ty = a.ty;
                p.class = a.class;
                p.name = a.name.clone();
                p.semantic = a.semantic.clone();
                p.member_count = a.member_count;
                p.bytes = a.bytes;
                p.rows = a.rows;
                p.columns = a.columns;
            }
        }
        if p.element_count > 65536 || p.member_count > 65536 {
            return err("implausible element or member count");
        }
        let element_count = p.element_count;
        let member_count = p.member_count;
        let me = self.new_param(p);
        if element_count != 0 {
            let save = r.pos;
            let mut bytes = 0;
            let mut members = Vec::new();
            for _ in 0..element_count {
                r.pos = save;
                let m = self.parse_typedef(data, r, Some(me), flags)?;
                bytes += self.params[m].bytes;
                members.push(m);
            }
            self.params[me].members = members;
            self.params[me].bytes = bytes;
        } else if member_count != 0 {
            let mut members = Vec::new();
            for _ in 0..member_count {
                let m = self.parse_typedef(data, r, None, flags)?;
                self.params[me].bytes += self.params[m].bytes;
                members.push(m);
            }
            self.params[me].members = members;
        }
        Ok(me)
    }

    /// Wine's d3dx_parse_value: lay out `p`'s value at `value` (and its members' after it),
    /// reading object ids and sampler states from `r`.
    fn parse_value(
        &mut self,
        p: usize,
        value: Option<usize>,
        data: &[u8],
        r: &mut Reader,
    ) -> Result<()> {
        let (element_count, class, ty) = {
            let p = &self.params[p];
            (p.element_count, p.class, p.ty)
        };
        if element_count != 0 {
            self.params[p].data = value.unwrap_or(0);
            let mut off = 0;
            for m in self.params[p].members.clone() {
                self.parse_value(m, value.map(|v| v + off), data, r)?;
                off += self.params[m].bytes as usize;
            }
            return Ok(());
        }
        match class {
            PC_SCALAR | PC_VECTOR | PC_MATRIX_ROWS | PC_MATRIX_COLUMNS => {
                self.params[p].data = value.unwrap_or(0);
            }
            PC_STRUCT => {
                self.params[p].data = value.unwrap_or(0);
                let mut off = 0;
                for m in self.params[p].members.clone() {
                    self.parse_value(m, value.map(|v| v + off), data, r)?;
                    off += self.params[m].bytes as usize;
                }
            }
            PC_OBJECT => {
                if ty == PT_STRING || is_texture(ty) || is_shader(ty) {
                    let id = r.u32()?;
                    self.params[p].object_id = id;
                    self.objects
                        .get_mut(id as usize)
                        .ok_or_else(|| Error(format!("object id {id} out of range")))?
                        .param = Some(p);
                    self.params[p].data = value.unwrap_or(0);
                } else if is_sampler(ty) {
                    let count = r.u32()?;
                    if count > 4096 {
                        return err("implausible sampler state count");
                    }
                    let mut states = Vec::new();
                    for _ in 0..count {
                        states.push(self.parse_state(data, r)?);
                    }
                    self.params[p].sampler = Some(states);
                } else {
                    log::warn!("d3dx: unhandled object type {ty} in a value");
                }
            }
            _ => log::warn!("d3dx: unhandled class {class} in a value"),
        }
        Ok(())
    }

    /// Wine's d3dx_parse_init_value: the value of `p` from `data` at `offset`.
    fn parse_init_value(&mut self, p: usize, data: &[u8], offset: u32) -> Result<()> {
        let size = self.params[p].bytes;
        let value = if size != 0 {
            let v = self.alloc_values(size);
            if matches!(
                self.params[p].class,
                PC_SCALAR | PC_VECTOR | PC_MATRIX_ROWS | PC_MATRIX_COLUMNS | PC_STRUCT
            ) {
                let src = data
                    .get(offset as usize..offset as usize + size as usize)
                    .ok_or_else(|| Error("value past the end".into()))?;
                self.values[v..v + size as usize].copy_from_slice(src);
            }
            Some(v)
        } else {
            None
        };
        let mut r = Reader::at(data, offset as usize);
        self.parse_value(p, value, data, &mut r)
    }

    fn parse_annotation(&mut self, data: &[u8], r: &mut Reader) -> Result<usize> {
        let typedef = r.u32()?;
        let mut tr = Reader::at(data, typedef as usize);
        let a = self.parse_typedef(data, &mut tr, None, PARAMETER_ANNOTATION)?;
        let value = r.u32()?;
        self.parse_init_value(a, data, value)?;
        Ok(a)
    }

    fn parse_state(&mut self, data: &[u8], r: &mut Reader) -> Result<State> {
        let operation = r.u32()?;
        if operation as usize >= STATE_TABLE.len() {
            return err(format!("unknown state operation {operation}"));
        }
        let index = r.u32()?;
        let typedef = r.u32()?;
        let mut tr = Reader::at(data, typedef as usize);
        let p = self.parse_typedef(data, &mut tr, None, 0)?;
        let value = r.u32()?;
        self.parse_init_value(p, data, value)?;
        let class = STATE_TABLE[operation as usize].0;
        if matches!(class, SC::VertexShader | SC::PixelShader | SC::Texture)
            && self.params[p].bytes < 4
        {
            let v = self.params[p].data;
            if self.params[p].ty != PT_INT || (self.params[p].bytes >= 4 && self.word(v) != 0) {
                return err("unexpected parameter for an object state");
            }
            let v = self.alloc_values(4);
            self.params[p].data = v;
            self.params[p].bytes = 4;
        }
        Ok(State {
            operation,
            index,
            ty: StateType::Constant,
            param: p,
            referenced: None,
        })
    }

    fn parse_top_level_parameter(&mut self, data: &[u8], r: &mut Reader) -> Result<usize> {
        let typedef = r.u32()?;
        let value = r.u32()?;
        let flags = r.u32()?;
        let annotation_count = r.u32()?;
        let mut tr = Reader::at(data, typedef as usize);
        let p = self.parse_typedef(data, &mut tr, None, flags)?;
        self.params[p].flags = flags;
        self.parse_init_value(p, data, value)?;
        let mut annotations = Vec::new();
        for _ in 0..annotation_count {
            annotations.push(self.parse_annotation(data, r)?);
        }
        self.params[p].annotations = annotations;
        Ok(p)
    }

    fn parse_pass(&mut self, data: &[u8], r: &mut Reader) -> Result<Pass> {
        let name = parse_name(data, r.u32()?)?.unwrap_or_default();
        let annotation_count = r.u32()?;
        let state_count = r.u32()?;
        let mut pass = Pass {
            name,
            ..Default::default()
        };
        for _ in 0..annotation_count {
            pass.annotations.push(self.parse_annotation(data, r)?);
        }
        for _ in 0..state_count {
            pass.states.push(self.parse_state(data, r)?);
        }
        Ok(pass)
    }

    fn parse_technique(&mut self, data: &[u8], r: &mut Reader) -> Result<Technique> {
        let name = parse_name(data, r.u32()?)?.unwrap_or_default();
        let annotation_count = r.u32()?;
        let pass_count = r.u32()?;
        let mut t = Technique {
            name,
            ..Default::default()
        };
        for _ in 0..annotation_count {
            t.annotations.push(self.parse_annotation(data, r)?);
        }
        for _ in 0..pass_count {
            t.passes.push(self.parse_pass(data, r)?);
        }
        Ok(t)
    }

    /// Wine's d3dx9_copy_data: an object's data (size, bytes, padded to dwords).
    fn copy_data(&mut self, data: &[u8], id: u32, r: &mut Reader) -> Result<()> {
        let size = r.u32()? as usize;
        let bytes = data
            .get(r.pos..r.pos + size)
            .ok_or_else(|| Error("object data past the end".into()))?
            .to_vec();
        r.pos += size.next_multiple_of(4);
        let o = self
            .objects
            .get_mut(id as usize)
            .ok_or_else(|| Error(format!("object id {id} out of range")))?;
        if !o.data.is_empty() && id != 0 {
            log::debug!("d3dx: overwriting object {id}");
        }
        o.data = bytes;
        Ok(())
    }

    /// The state a resource entry is for: a sampler state of a parameter, or a pass state.
    fn resource_state(
        &mut self,
        technique: u32,
        index: u32,
        element: u32,
        state: u32,
    ) -> Result<&mut State> {
        if technique == u32::MAX {
            let mut p = *self
                .top
                .get(index as usize)
                .ok_or_else(|| Error(format!("parameter index {index} out of range")))?;
            if element != u32::MAX {
                let e = &self.params[p];
                if e.element_count != 0 {
                    p = *e
                        .members
                        .get(element as usize)
                        .ok_or_else(|| Error("element index out of range".into()))?;
                }
            }
            self.params[p]
                .sampler
                .as_mut()
                .and_then(|s| s.get_mut(state as usize))
                .ok_or_else(|| Error("sampler state index out of range".into()))
        } else {
            self.techniques
                .get_mut(technique as usize)
                .and_then(|t| t.passes.get_mut(index as usize))
                .and_then(|p| p.states.get_mut(state as usize))
                .ok_or_else(|| Error("pass state index out of range".into()))
        }
    }

    /// Wine's d3dx_parse_resource: the data behind a state (a shader, an expression, the
    /// parameter it refers to, an array selection).
    fn parse_resource(&mut self, data: &[u8], r: &mut Reader) -> Result<()> {
        let technique = r.u32()?;
        let index = r.u32()?;
        let element = r.u32()?;
        let state_index = r.u32()?;
        let usage = r.u32()?;
        let st = self
            .resource_state(technique, index, element, state_index)?
            .clone();
        let p = st.param;
        let id = self.params[p].object_id;
        let ty = self.params[p].ty;
        let mut new = st.clone();
        match usage {
            0 => match ty {
                PT_VERTEXSHADER | PT_PIXELSHADER => {
                    new.ty = StateType::Constant;
                    self.copy_data(data, id, r)?;
                    if !self.object(id)?.data.is_empty() {
                        self.pending.push(id as usize);
                        let code = self.object(id)?.data.clone();
                        self.params[p].eval = self.create_param_eval(&code, ty)?;
                    }
                }
                PT_BOOL | PT_INT | PT_FLOAT | PT_STRING => {
                    new.ty = StateType::Fxlc;
                    self.copy_data(data, id, r)?;
                    let code = self.object(id)?.data.clone();
                    self.params[p].eval = self.create_param_eval(&code, ty)?;
                }
                _ => log::warn!("d3dx: resource for unhandled type {ty}"),
            },
            1 => {
                new.ty = StateType::Parameter;
                self.copy_data(data, id, r)?;
                let name = cstr(&self.object(id)?.data);
                let Some(refp) = self.get_parameter_by_name(None, &name) else {
                    return err(format!("referenced parameter {name} not found"));
                };
                new.referenced = Some(refp);
                let rty = self.params[refp].ty;
                if is_shader(rty) && self.params[refp].eval.is_none() {
                    let code = self.object(self.params[refp].object_id)?.data.clone();
                    self.params[refp].eval = self.create_param_eval(&code, rty)?;
                }
            }
            2 => {
                new.ty = StateType::ArraySelector;
                self.copy_data(data, id, r)?;
                let obj = self.object(id)?.data.clone();
                let string_size = u32_at(&obj, 0) as usize;
                let name = cstr(obj.get(4..).unwrap_or(&[]));
                let Some(refp) = self.get_parameter_by_name(None, &name) else {
                    return err(format!("array selector parameter {name} not found"));
                };
                new.referenced = Some(refp);
                let code = obj.get(string_size + 4..).unwrap_or(&[]).to_vec();
                self.params[p].eval = self.create_param_eval(&code, PT_INT)?;
                let rty = self.params[refp].ty;
                if is_shader(rty) {
                    for m in self.params[refp].members.clone() {
                        if self.params[m].ty != rty {
                            return err("array selector member of another type");
                        }
                        if self.params[m].eval.is_none() {
                            let code = self.object(self.params[m].object_id)?.data.clone();
                            self.params[m].eval = self.create_param_eval(&code, rty)?;
                        }
                    }
                }
            }
            u => log::warn!("d3dx: unknown resource usage {u}"),
        }
        *self.resource_state(technique, index, element, state_index)? = new;
        Ok(())
    }

    // Versions: a top-level parameter is dirty for a pass if it changed after the pass last
    // applied it.

    pub fn next_version(&mut self) -> u64 {
        self.version_counter += 1;
        self.version_counter
    }

    pub fn set_dirty(&mut self, p: usize) {
        if let Some(top) = self.params[p].top {
            let v = self.next_version();
            self.params[top].update_version = v;
        }
    }

    pub fn is_dirty(&self, p: usize, version: u64) -> bool {
        match self.params[p].top {
            Some(top) => version < self.params[top].update_version,
            None => false,
        }
    }

    // Name lookup (Wine's get_parameter_by_name and friends).

    pub fn get_parameter_by_name(&self, parent: Option<usize>, name: &str) -> Option<usize> {
        if name.is_empty() {
            return None;
        }
        // The name table has every full name as the effect spells it; a name it lacks may still
        // reach an element by an index spelled with leading zeros or wrapped ("a[01]",
        // "a[4294967297]"; issue 989).
        let exact = match parent {
            None => self.names.get(name).copied(),
            Some(parent) => self.params[parent]
                .full_name
                .as_ref()
                .and_then(|full| self.names.get(&format!("{full}.{name}")).copied()),
        };
        // Below an array only the table answers (its elements carry the array's own name, which
        // isn't a parameter of it).
        if exact.is_some()
            || parent.is_some_and(|q| self.params.get(q).is_some_and(|x| x.element_count != 0))
        {
            return exact;
        }
        // Pass and technique annotations are not in the name table.
        let length = name.find(['[', '.']).unwrap_or(name.len());
        let (head, part) = name.split_at(length);
        let candidates = match parent {
            None => &self.top,
            Some(parent) => &self.params[parent].members,
        };
        for &m in candidates {
            let mp = &self.params[m];
            if mp.name == name {
                return Some(m);
            }
            if mp.name == head {
                return match part.as_bytes().first() {
                    Some(b'.') => self.get_parameter_by_name(Some(m), &part[1..]),
                    Some(b'[') => self.get_parameter_element_by_name(m, &part[1..]),
                    _ => None,
                };
            }
        }
        None
    }

    fn get_parameter_element_by_name(&self, p: usize, name: &str) -> Option<usize> {
        // Microsoft's d3dx9_27 (tools/wineprobe/d3dx9_effect_raw_names.ms-d3dx9_27.txt): the index
        // is decimal digits, wrapping in 32 bits ("v3[4294967297]" is element 1), then ']';
        // blanks, signs, letters or a missing ']' make no parameter. (Wine reads the index as C's
        // atoi, so it accepts "v3[ 1]".)
        let digits = name.bytes().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 || name.as_bytes().get(digits) != Some(&b']') {
            return None;
        }
        let element = name.bytes().take(digits).fold(0u32, |v, c| {
            v.wrapping_mul(10)
                .wrapping_add(u32::from(c.wrapping_sub(b'0')))
        });
        let close = digits;
        let owner = self.params.get(p)?;
        if element >= owner.element_count {
            return None;
        }
        let m = *owner.members.get(element as usize)?;
        let rest = &name[close + 1..];
        match rest.as_bytes().first() {
            Some(b'.') => self.get_parameter_by_name(Some(m), &rest[1..]),
            None => Some(m),
            _ => None,
        }
    }

    pub fn get_annotation_by_name(&self, annotations: &[usize], name: &str) -> Option<usize> {
        if name.is_empty() {
            return None;
        }
        let length = name.find(['[', '.', '@']).unwrap_or(name.len());
        let (head, part) = name.split_at(length);
        for &a in annotations {
            let ap = &self.params[a];
            if ap.name == name {
                return Some(a);
            }
            if ap.name == head {
                return match part.as_bytes().first() {
                    Some(b'.') => self.get_parameter_by_name(Some(a), &part[1..]),
                    Some(b'[') => self.get_parameter_element_by_name(a, &part[1..]),
                    _ => None,
                };
            }
        }
        None
    }

    pub fn technique_by_name(&self, name: &str) -> Option<usize> {
        self.techniques.iter().position(|t| t.name == name)
    }

    // Applying states.

    /// Wine's d3dx9_get_param_value_ptr: the parameter holding a state's value now (evaluating
    /// an expression if its inputs changed), and whether it changed since the pass's last
    /// application. Err(true) is an out-of-range array index (states left alone).
    fn state_value(
        &mut self,
        pass_version: u64,
        st: &mut State,
        update_all: bool,
    ) -> std::result::Result<(usize, bool), bool> {
        match st.ty {
            StateType::Parameter => {
                let p = st.referenced.ok_or(false)?;
                Ok((p, self.is_dirty(p, pass_version)))
            }
            StateType::Constant => Ok((st.param, false)),
            StateType::ArraySelector => {
                let p = st.param;
                if self.params[p].eval.is_none() {
                    return Err(false);
                }
                let mut idx = if self.eval_input_dirty(p, pass_version) {
                    self.evaluate_index(p)
                } else {
                    st.index
                };
                if idx == u32::MAX {
                    idx = 0;
                }
                let refp = st.referenced.ok_or(false)?;
                if idx >= self.params[refp].element_count {
                    log::warn!("d3dx: array index {idx} out of range");
                    return Err(true);
                }
                let sel = self.params[refp].members[idx as usize];
                let dirty = st.index != idx || self.is_dirty(sel, pass_version);
                st.index = idx;
                Ok((sel, dirty))
            }
            StateType::Fxlc => {
                let p = st.param;
                if self.params[p].eval.is_none() {
                    return Err(false);
                }
                if update_all || self.eval_input_dirty(p, pass_version) {
                    self.evaluate_parameter(p);
                    Ok((p, true))
                } else {
                    Ok((p, false))
                }
            }
        }
    }

    /// Wine's d3dx9_apply_state, appending to `ops`.
    fn apply_state(
        &mut self,
        pass_version: u64,
        st: &mut State,
        parent_index: Option<u32>,
        update_all: bool,
        ops: &mut Vec<Op>,
    ) {
        let (p, dirty) = match self.state_value(pass_version, st, update_all) {
            Ok(v) => v,
            Err(_) => return,
        };
        let (class, op, _) = STATE_TABLE[st.operation as usize];
        if !(update_all
            || dirty
            || matches!(class, SC::VertexShader | SC::PixelShader | SC::SetSampler))
        {
            return;
        }
        let mut v0 = self.word(self.params[p].data);
        // A float vector for a color state (FogColor = <float4 param>): D3DCOLOR.
        let color_state = (class == SC::RenderState && matches!(op, 34 | 60 | 193))
            || (class == SC::SamplerState && op == 4);
        if color_state && self.params[p].ty == PT_FLOAT && self.params[p].class == PC_VECTOR {
            let w = self.words(p);
            let c = |i: usize| {
                let v = w
                    .get(i)
                    .map_or(if i == 3 { 1.0 } else { 0.0 }, |&x| f32::from_bits(x));
                (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32
            };
            v0 = c(3) << 24 | c(0) << 16 | c(1) << 8 | c(2);
        }
        match class {
            SC::RenderState => ops.push(Op::RenderState(op, v0)),
            SC::Fvf => ops.push(Op::Fvf(v0)),
            SC::Texture => ops.push(Op::Texture(parent_index.unwrap_or(st.index), v0)),
            SC::TextureStage => ops.push(Op::TextureStage(st.index, op, v0)),
            SC::SetSampler => {
                let mut states = self.params[p].sampler.clone().unwrap_or_default();
                for s in states.iter_mut() {
                    self.apply_state(pass_version, s, Some(st.index), update_all, ops);
                }
                self.params[p].sampler = Some(states);
            }
            SC::SamplerState => {
                ops.push(Op::SamplerState(parent_index.unwrap_or(st.index), op, v0))
            }
            SC::VertexShader | SC::PixelShader => {
                let vs = class == SC::VertexShader;
                if update_all || dirty {
                    ops.push(if vs {
                        Op::VertexShader(v0)
                    } else {
                        Op::PixelShader(v0)
                    });
                }
                if v0 != 0 {
                    self.set_shader_constants(pass_version, p, vs, update_all || dirty, ops);
                }
            }
            SC::Transform => {
                let w = self.words(p);
                let mut m = [0u32; 16];
                for (i, x) in w.iter().take(16).enumerate() {
                    m[i] = *x;
                }
                ops.push(Op::Transform(op + st.index, m));
            }
            SC::LightEnable => ops.push(Op::LightEnable(st.index, v0)),
            SC::Light => {
                let (off, n) = LIGHT_FIELDS[op as usize];
                let w = self.words(p);
                if let Some(l) = self.current_light.get_mut(st.index as usize) {
                    for i in 0..n.min(w.len()) {
                        l[off + i] = w[i];
                    }
                    self.light_updated |= 1 << st.index;
                }
            }
            SC::Material => {
                let (off, n) = MATERIAL_FIELDS[op as usize];
                let w = self.words(p);
                for i in 0..n.min(w.len()) {
                    self.current_material[off + i] = w[i];
                }
                self.material_updated = true;
            }
            SC::NPatchMode => ops.push(Op::NPatchMode(f32::from_bits(v0))),
            SC::ShaderConst => self.shader_const_state(op, st.index, p, ops),
        }
    }

    /// Wine's d3dx_set_shader_const_state.
    fn shader_const_state(&self, op: u32, index: u32, p: usize, ops: &mut Vec<Op>) {
        let (ty, elem) = match op {
            SCT_VSFLOAT | SCT_PSFLOAT => (PT_FLOAT, 16),
            SCT_VSBOOL | SCT_PSBOOL => (PT_BOOL, 4),
            _ => (PT_INT, 16),
        };
        let param = &self.params[p];
        if param.ty != ty {
            log::warn!("d3dx: shader constant state of type {}", param.ty);
            return;
        }
        let mut count = param.bytes / elem;
        if param.bytes % elem != 0 {
            count += 1;
        }
        let mut words = self.words(p);
        words.resize((count * elem / 4) as usize, 0);
        let ps = op >= SCT_PSFLOAT;
        let kind = match op {
            SCT_VSFLOAT | SCT_PSFLOAT => 0,
            SCT_VSINT | SCT_PSINT => 1,
            _ => 2,
        };
        ops.push(Op::Const(ps, kind, index, words));
    }

    /// Wine's d3dx_set_shader_constants: the shader's constants from parameters, then the
    /// states of the samplers it uses.
    fn set_shader_constants(
        &mut self,
        pass_version: u64,
        p: usize,
        vs: bool,
        update_all: bool,
        ops: &mut Vec<Op>,
    ) {
        if self.params[p].eval.is_none() {
            return;
        }
        let ty = if vs { PT_VERTEXSHADER } else { PT_PIXELSHADER };
        self.eval_set_shader_constants(p, ty, update_all, ops);
        let inputs = self.params[p]
            .eval
            .as_ref()
            .map(|e| e.shader_inputs.inputs.clone())
            .unwrap_or_default();
        for (desc, param) in inputs {
            let Some(sp) = param else { continue };
            if !(self.params[sp].class == PC_OBJECT && is_sampler(self.params[sp].ty)) {
                continue;
            }
            for i in 0..desc.register_count {
                let target = if self.params[sp].element_count != 0 {
                    match self.params[sp].members.get(i as usize) {
                        Some(&m) => m,
                        None => continue,
                    }
                } else {
                    sp
                };
                let mut states = self.params[target].sampler.clone().unwrap_or_default();
                let unit = desc.register_index + i + if vs { VERTEX_TEXTURE_SAMPLER0 } else { 0 };
                for s in states.iter_mut() {
                    self.apply_state(pass_version, s, Some(unit), update_all, ops);
                }
                self.params[target].sampler = Some(states);
            }
        }
    }

    /// Wine's d3dx9_apply_pass_states: the device operations for pass `pi` of technique `ti`.
    pub fn apply_pass(&mut self, ti: usize, pi: usize, update_all: bool) -> Vec<Op> {
        let new_version = self.next_version();
        let mut ops = Vec::new();
        let pass_version = self.techniques[ti].passes[pi].update_version;
        let mut states = std::mem::take(&mut self.techniques[ti].passes[pi].states);
        for st in states.iter_mut() {
            self.apply_state(pass_version, st, None, update_all, &mut ops);
        }
        self.techniques[ti].passes[pi].states = states;
        if self.light_updated != 0 {
            for i in 0..8 {
                if self.light_updated & (1 << i) != 0 {
                    ops.push(Op::Light(i, self.current_light[i as usize]));
                }
            }
            self.light_updated = 0;
        }
        if self.material_updated {
            ops.push(Op::Material(self.current_material));
        }
        self.material_updated = false;
        self.techniques[ti].passes[pi].update_version = new_version;
        ops
    }

    // Dependencies (IsParameterUsed).

    fn walk_eval_dep(&self, p: usize, f: &mut dyn FnMut(usize) -> bool) -> bool {
        let Some(e) = &self.params[p].eval else {
            return false;
        };
        let deps: Vec<usize> = e
            .shader_inputs
            .inputs
            .iter()
            .chain(e.pres.inputs.inputs.iter())
            .filter_map(|(_, p)| *p)
            .collect();
        deps.into_iter().any(|d| self.walk_param_dep(d, f))
    }

    fn walk_state_dep(&self, st: &State, f: &mut dyn FnMut(usize) -> bool) -> bool {
        if st.ty == StateType::Constant && is_sampler(self.params[st.param].ty) {
            if self.walk_param_dep(st.param, f) {
                return true;
            }
        } else if matches!(st.ty, StateType::ArraySelector | StateType::Parameter) {
            if let Some(r) = st.referenced {
                if self.walk_param_dep(r, f) {
                    return true;
                }
            }
        }
        self.walk_eval_dep(st.param, f)
    }

    fn walk_param_dep(&self, p: usize, f: &mut dyn FnMut(usize) -> bool) -> bool {
        let p = self.params[p].top.unwrap_or(p);
        if f(p) || self.walk_eval_dep(p, f) {
            return true;
        }
        let param = &self.params[p];
        if param.class == PC_OBJECT && is_sampler(param.ty) {
            let samplers: Vec<usize> = if param.element_count != 0 {
                param.members.clone()
            } else {
                vec![p]
            };
            for s in samplers {
                if let Some(states) = &self.params[s].sampler {
                    if states.iter().any(|st| self.walk_state_dep(st, f)) {
                        return true;
                    }
                }
            }
            return false;
        }
        param.members.iter().any(|&m| self.walk_eval_dep(m, f))
    }

    /// Wine's is_same_parameter.
    fn same_parameter(&self, a: usize, b: usize) -> bool {
        let (pa, pb) = (&self.params[a], &self.params[b]);
        let matches = pa.name == pb.name
            && pa.class == pb.class
            && pa.ty == pb.ty
            && pa.rows == pb.rows
            && pa.columns == pb.columns
            && pa.element_count == pb.element_count
            && pa.member_count == pb.member_count;
        if !matches || pa.members.is_empty() {
            return matches;
        }
        pa.members
            .iter()
            .zip(pb.members.iter())
            .all(|(&x, &y)| self.same_parameter(x, y))
    }

    pub fn is_parameter_used(&self, p: usize, ti: usize) -> bool {
        let Some(t) = self.techniques.get(ti) else {
            return false;
        };
        t.passes.iter().any(|pass| {
            pass.states
                .iter()
                .any(|st| self.walk_state_dep(st, &mut |q| self.same_parameter(p, q)))
        })
    }

    /// The object data of a pass's vertex or pixel shader (GetPassDesc), if any.
    pub fn pass_shader(&mut self, ti: usize, pi: usize, vs: bool) -> Option<usize> {
        let mut states = self.techniques[ti].passes[pi].states.clone();
        let version = self.techniques[ti].passes[pi].update_version;
        let want = if vs {
            SC::VertexShader
        } else {
            SC::PixelShader
        };
        let mut out = None;
        for st in states.iter_mut() {
            if STATE_TABLE[st.operation as usize].0 == want {
                if let Ok((p, _)) = self.state_value(version, st, false) {
                    out = Some(self.params[p].object_id as usize);
                }
            }
        }
        out.filter(|&o| o != 0)
    }

    /// The object ids of the shaders a technique uses (ValidateTechnique).
    pub fn technique_shader_objects(&mut self, ti: usize) -> Vec<usize> {
        let mut out = Vec::new();
        for pi in 0..self.techniques[ti].passes.len() {
            out.extend(self.pass_shader(ti, pi, true));
            out.extend(self.pass_shader(ti, pi, false));
        }
        out
    }
}

pub fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}
