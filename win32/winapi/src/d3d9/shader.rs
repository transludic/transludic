//! Direct3D 9 shader bytecode (the token streams CreateVertexShader/CreatePixelShader take,
//! vs_1_1 to vs_3_0 and ps_1_1 to ps_3_0), parsed into instructions for the GLSL translator
//! (glsl.rs). The token format follows Microsoft's published D3D9 driver documentation as Wine's
//! wined3d (shader_sm1.c) and vkd3d-shader (d3dbc.c) read it.
//!
//! Shader model 1 instructions carry no length, so their operand counts come from a table (`SM1`);
//! from shader model 2 on, the length in the instruction token is used.

/// Register types (D3DSHADER_PARAM_REGISTER_TYPE).
pub mod reg {
    pub const TEMP: u8 = 0;
    pub const INPUT: u8 = 1;
    pub const CONST: u8 = 2;
    /// vs: the address register a0; ps: the texture registers t#.
    pub const ADDR: u8 = 3;
    pub const TEXTURE: u8 = 3;
    /// oPos (0), oFog (1), oPts (2).
    pub const RASTOUT: u8 = 4;
    /// oD0, oD1.
    pub const ATTROUT: u8 = 5;
    /// oT# (vs_3_0: o#).
    pub const TEXCRDOUT: u8 = 6;
    pub const CONSTINT: u8 = 7;
    pub const COLOROUT: u8 = 8;
    pub const DEPTHOUT: u8 = 9;
    pub const SAMPLER: u8 = 10;
    pub const CONST2: u8 = 11;
    pub const CONST3: u8 = 12;
    pub const CONST4: u8 = 13;
    pub const CONSTBOOL: u8 = 14;
    pub const LOOP: u8 = 15;
    pub const TEMPFLOAT16: u8 = 16;
    /// vPos (0), vFace (1).
    pub const MISCTYPE: u8 = 17;
    pub const LABEL: u8 = 18;
    pub const PREDICATE: u8 = 19;
}

/// Opcodes (D3DSHADER_INSTRUCTION_OPCODE_TYPE).
pub mod op {
    pub const NOP: u16 = 0;
    pub const MOV: u16 = 1;
    pub const ADD: u16 = 2;
    pub const SUB: u16 = 3;
    pub const MAD: u16 = 4;
    pub const MUL: u16 = 5;
    pub const RCP: u16 = 6;
    pub const RSQ: u16 = 7;
    pub const DP3: u16 = 8;
    pub const DP4: u16 = 9;
    pub const MIN: u16 = 10;
    pub const MAX: u16 = 11;
    pub const SLT: u16 = 12;
    pub const SGE: u16 = 13;
    pub const EXP: u16 = 14;
    pub const LOG: u16 = 15;
    pub const LIT: u16 = 16;
    pub const DST: u16 = 17;
    pub const LRP: u16 = 18;
    pub const FRC: u16 = 19;
    pub const M4X4: u16 = 20;
    pub const M4X3: u16 = 21;
    pub const M3X4: u16 = 22;
    pub const M3X3: u16 = 23;
    pub const M3X2: u16 = 24;
    pub const CALL: u16 = 25;
    pub const CALLNZ: u16 = 26;
    pub const LOOP: u16 = 27;
    pub const RET: u16 = 28;
    pub const ENDLOOP: u16 = 29;
    pub const LABEL: u16 = 30;
    pub const DCL: u16 = 31;
    pub const POW: u16 = 32;
    pub const CRS: u16 = 33;
    pub const SGN: u16 = 34;
    pub const ABS: u16 = 35;
    pub const NRM: u16 = 36;
    pub const SINCOS: u16 = 37;
    pub const REP: u16 = 38;
    pub const ENDREP: u16 = 39;
    pub const IF: u16 = 40;
    pub const IFC: u16 = 41;
    pub const ELSE: u16 = 42;
    pub const ENDIF: u16 = 43;
    pub const BREAK: u16 = 44;
    pub const BREAKC: u16 = 45;
    pub const MOVA: u16 = 46;
    pub const DEFB: u16 = 47;
    pub const DEFI: u16 = 48;
    pub const TEXCOORD: u16 = 64;
    pub const TEXKILL: u16 = 65;
    pub const TEX: u16 = 66;
    pub const TEXBEM: u16 = 67;
    pub const TEXBEML: u16 = 68;
    pub const TEXREG2AR: u16 = 69;
    pub const TEXREG2GB: u16 = 70;
    pub const TEXM3X2PAD: u16 = 71;
    pub const TEXM3X2TEX: u16 = 72;
    pub const TEXM3X3PAD: u16 = 73;
    pub const TEXM3X3TEX: u16 = 74;
    pub const TEXM3X3SPEC: u16 = 76;
    pub const TEXM3X3VSPEC: u16 = 77;
    pub const EXPP: u16 = 78;
    pub const LOGP: u16 = 79;
    pub const CND: u16 = 80;
    pub const DEF: u16 = 81;
    pub const TEXREG2RGB: u16 = 82;
    pub const TEXDP3TEX: u16 = 83;
    pub const TEXM3X2DEPTH: u16 = 84;
    pub const TEXDP3: u16 = 85;
    pub const TEXM3X3: u16 = 86;
    pub const TEXDEPTH: u16 = 87;
    pub const CMP: u16 = 88;
    pub const BEM: u16 = 89;
    pub const DP2ADD: u16 = 90;
    pub const DSX: u16 = 91;
    pub const DSY: u16 = 92;
    pub const TEXLDD: u16 = 93;
    pub const SETP: u16 = 94;
    pub const TEXLDL: u16 = 95;
    pub const BREAKP: u16 = 96;
    pub const PHASE: u16 = 0xfffd;
    pub const COMMENT: u16 = 0xfffe;
    pub const END: u16 = 0xffff;
}

/// D3DDECLUSAGE: what a dcl'd register holds.
pub mod usage {
    pub const POSITION: u8 = 0;
    pub const BLENDWEIGHT: u8 = 1;
    pub const BLENDINDICES: u8 = 2;
    pub const NORMAL: u8 = 3;
    pub const PSIZE: u8 = 4;
    pub const TEXCOORD: u8 = 5;
    pub const TANGENT: u8 = 6;
    pub const BINORMAL: u8 = 7;
    pub const TESSFACTOR: u8 = 8;
    pub const POSITIONT: u8 = 9;
    pub const COLOR: u8 = 10;
    pub const FOG: u8 = 11;
    pub const DEPTH: u8 = 12;
    pub const SAMPLE: u8 = 13;
}

/// Source modifiers (D3DSHADER_PARAM_SRCMOD_TYPE).
pub mod srcmod {
    pub const NONE: u8 = 0;
    pub const NEG: u8 = 1;
    pub const BIAS: u8 = 2;
    pub const BIASNEG: u8 = 3;
    pub const SIGN: u8 = 4;
    pub const SIGNNEG: u8 = 5;
    pub const COMP: u8 = 6;
    pub const X2: u8 = 7;
    pub const X2NEG: u8 = 8;
    pub const DZ: u8 = 9;
    pub const DW: u8 = 10;
    pub const ABS: u8 = 11;
    pub const ABSNEG: u8 = 12;
    pub const NOT: u8 = 13;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Vertex,
    Pixel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    pub stage: Stage,
    pub major: u8,
    pub minor: u8,
}

impl Version {
    /// As one number, 0x0101 for 1.1.
    pub fn num(&self) -> u16 {
        (self.major as u16) << 8 | self.minor as u16
    }
}

/// A register, relatively addressed when `rel` is set (`c[a0.x + n]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reg {
    pub ty: u8,
    pub num: u16,
    pub rel: Option<Rel>,
}

/// The register and component a relative address comes from (a0.x, aL).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rel {
    pub ty: u8,
    pub num: u16,
    pub comp: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dst {
    pub reg: Reg,
    /// Write mask, bit 0 = x.
    pub mask: u8,
    pub sat: bool,
    pub partial: bool,
    pub centroid: bool,
    /// Result shift: 1 = x2, 2 = x4, 3 = x8, -1 = d2, -2 = d4, -3 = d8.
    pub shift: i8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Src {
    pub reg: Reg,
    /// Component selected for each of x, y, z, w.
    pub swizzle: [u8; 4],
    pub modifier: u8,
}

impl Src {
    pub fn is_identity(&self) -> bool {
        self.swizzle == [0, 1, 2, 3]
    }
}

/// A dcl: what an input/output register holds, or a sampler's texture type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Decl {
    pub usage: u8,
    pub index: u8,
    /// Samplers: D3DSAMPLER_TEXTURE_TYPE >> 27 (2 = 2D, 3 = cube, 4 = volume).
    pub texture_type: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ins {
    pub op: u16,
    /// Bits 16-23 of the instruction token: comparisons (ifc, breakc, setp), texld's
    /// project/bias flags.
    pub control: u8,
    pub coissue: bool,
    pub predicate: Option<Src>,
    pub dst: Option<Dst>,
    pub src: Vec<Src>,
    pub decl: Option<Decl>,
    /// def/defi/defb's values, as their bits.
    pub values: [u32; 4],
}

#[derive(Debug, Clone)]
pub struct Shader {
    pub version: Version,
    pub ins: Vec<Ins>,
}

// provenance: wine-data/fact dlls/wined3d/shader_sm1.c vs_opcode_table/ps_opcode_table (224-380, compared) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Operand counts of shader model 1 instructions: (destination, sources), for the version.
fn sm1_operands(op: u16, v: Version) -> Option<(usize, usize)> {
    use op::*;
    let ps = v.stage == Stage::Pixel;
    Some(match op {
        NOP | PHASE | RET | ENDLOOP | ELSE | ENDIF | BREAK | ENDREP => (0, 0),
        MOV | RCP | RSQ | EXP | LOG | LIT | FRC | EXPP | LOGP | MOVA | ABS | NRM => (1, 1),
        ADD | SUB | MUL | DP3 | DP4 | MIN | MAX | SLT | SGE | DST | M4X4 | M4X3 | M3X4 | M3X3
        | M3X2 | POW | CRS | BEM => (1, 2),
        MAD | LRP | CND | CMP | DP2ADD | SGN => (1, 3),
        TEXCOORD if ps && v.num() >= 0x0104 => (1, 1),
        TEXCOORD | TEXKILL | TEXDEPTH => (1, 0),
        TEX if ps && v.num() >= 0x0104 => (1, 1),
        TEX if ps && v.num() >= 0x0200 => (1, 2),
        TEX => (1, 0),
        TEXBEM | TEXBEML | TEXREG2AR | TEXREG2GB | TEXREG2RGB | TEXM3X2PAD | TEXM3X2TEX
        | TEXM3X3PAD | TEXM3X3TEX | TEXM3X3VSPEC | TEXDP3TEX | TEXM3X2DEPTH | TEXDP3 | TEXM3X3 => {
            (1, 1)
        }
        TEXM3X3SPEC => (1, 2),
        _ => return None,
    })
}

/// The sources a shader model 2+ instruction reads (the translators index them): Wine's
/// dlls/wined3d/shader_sm1.c vs_opcode_table/ps_opcode_table, param_count - dst_count.
/// None: an opcode with no fixed count here (the translators don't index its sources).
// Wine: dlls/wined3d/shader_sm1.c vs_opcode_table, ps_opcode_table
// provenance: wine-data/fact dlls/wined3d/shader_sm1.c vs_opcode_table ps_opcode_table
fn sm2_sources(op: u16, v: Version) -> Option<usize> {
    use op::*;
    Some(match op {
        TEX | TEXLDL | SETP | CALLNZ | LOOP | IFC | BREAKC => 2,
        TEXLDD => 4,
        SINCOS if v.major < 3 => 3,
        SGN if v.major >= 3 => 1,
        SINCOS | CALL | LABEL | REP | IF | BREAKP | DSX | DSY => 1,
        TEXKILL | TEXDEPTH => 0,
        _ => sm1_operands(op, v)?.1,
    })
}

fn reg_type(t: u32) -> u8 {
    (((t >> 28) & 7) | ((t >> 8) & 0x18)) as u8
}

fn swizzle(t: u32) -> [u8; 4] {
    let s = (t >> 16) & 0xff;
    [
        (s & 3) as u8,
        ((s >> 2) & 3) as u8,
        ((s >> 4) & 3) as u8,
        ((s >> 6) & 3) as u8,
    ]
}

struct Reader<'a> {
    t: &'a [u32],
    at: usize,
}

impl Reader<'_> {
    fn next(&mut self) -> Result<u32, String> {
        let v = *self
            .t
            .get(self.at)
            .ok_or_else(|| format!("shader ends early at token {}", self.at))?;
        self.at += 1;
        Ok(v)
    }
}

fn parse_reg(r: &mut Reader, t: u32, v: Version) -> Result<Reg, String> {
    let ty = reg_type(t);
    let num = (t & 0x7ff) as u16;
    let rel = if t & (1 << 13) != 0 {
        if v.major >= 2 {
            let a = r.next()?;
            Some(Rel {
                ty: reg_type(a),
                num: (a & 0x7ff) as u16,
                comp: swizzle(a)[0],
            })
        } else {
            // Shader model 1: always a0.x.
            Some(Rel {
                ty: reg::ADDR,
                num: 0,
                comp: 0,
            })
        }
    } else {
        None
    };
    Ok(Reg { ty, num, rel })
}

fn parse_dst(r: &mut Reader, v: Version) -> Result<Dst, String> {
    let t = r.next()?;
    let reg = parse_reg(r, t, v)?;
    let m = (t >> 20) & 0xf;
    let shift = ((t >> 24) & 0xf) as i8;
    Ok(Dst {
        reg,
        mask: ((t >> 16) & 0xf) as u8,
        sat: m & 1 != 0,
        partial: m & 2 != 0,
        centroid: m & 4 != 0,
        shift: if shift >= 8 { shift - 16 } else { shift },
    })
}

fn parse_src(r: &mut Reader, v: Version) -> Result<Src, String> {
    let t = r.next()?;
    let reg = parse_reg(r, t, v)?;
    Ok(Src {
        reg,
        swizzle: swizzle(t),
        modifier: ((t >> 24) & 0xf) as u8,
    })
}

/// Parse a shader's tokens (from the version token to the end token).
pub fn parse(tokens: &[u32]) -> Result<Shader, String> {
    let vt = *tokens.first().ok_or("empty shader")?;
    let stage = match vt >> 16 {
        0xfffe => Stage::Vertex,
        0xffff => Stage::Pixel,
        _ => return Err(format!("bad version token {vt:#x}")),
    };
    let version = Version {
        stage,
        major: (vt >> 8) as u8,
        minor: vt as u8,
    };
    if version.major == 0 || version.major > 3 {
        return Err(format!("unsupported shader version {vt:#x}"));
    }
    let mut r = Reader { t: tokens, at: 1 };
    let mut ins = Vec::new();
    loop {
        let t = r.next()?;
        let opcode = (t & 0xffff) as u16;
        if opcode == op::END {
            break;
        }
        if opcode == op::COMMENT {
            r.at += ((t >> 16) & 0x7fff) as usize;
            continue;
        }
        let start = r.at;
        let len = ((t >> 24) & 0xf) as usize;
        let mut i = Ins {
            op: opcode,
            control: (t >> 16) as u8,
            coissue: t & (1 << 30) != 0,
            predicate: None,
            dst: None,
            src: Vec::new(),
            decl: None,
            values: [0; 4],
        };
        match opcode {
            op::DCL => {
                let d = r.next()?;
                i.decl = Some(Decl {
                    usage: (d & 0x1f) as u8,
                    index: ((d >> 16) & 0xf) as u8,
                    texture_type: ((d >> 27) & 0xf) as u8,
                });
                i.dst = Some(parse_dst(&mut r, version)?);
            }
            op::DEF | op::DEFI => {
                i.dst = Some(parse_dst(&mut r, version)?);
                for k in 0..4 {
                    i.values[k] = r.next()?;
                }
            }
            op::DEFB => {
                i.dst = Some(parse_dst(&mut r, version)?);
                i.values[0] = r.next()?;
            }
            _ => {
                let (nd, ns) = if version.major >= 2 {
                    // Operand count from the length (tokens after the instruction token);
                    // relative addressing tokens are counted in it, so parse until it is used.
                    let (nd, _) = sm1_operands(opcode, version).unwrap_or(match opcode {
                        op::CALL
                        | op::CALLNZ
                        | op::LOOP
                        | op::LABEL
                        | op::REP
                        | op::IF
                        | op::IFC
                        | op::BREAKC
                        | op::BREAKP => (0, 0),
                        _ => (1, 0),
                    });
                    (nd, usize::MAX)
                } else {
                    sm1_operands(opcode, version)
                        .ok_or_else(|| format!("unknown opcode {opcode} in {vt:#x}"))?
                };
                if nd > 0 {
                    i.dst = Some(parse_dst(&mut r, version)?);
                }
                if t & (1 << 28) != 0 {
                    i.predicate = Some(parse_src(&mut r, version)?);
                }
                if ns == usize::MAX {
                    while r.at < start + len {
                        i.src.push(parse_src(&mut r, version)?);
                    }
                } else {
                    for _ in 0..ns {
                        i.src.push(parse_src(&mut r, version)?);
                    }
                }
            }
        }
        // A shader model 2+ length that leaves out sources the opcode reads (issue 1064): the
        // shader is refused here, when a backend translates it, rather than translated with
        // missing operands (its draws are skipped). Windows' runtime refuses it earlier, at
        // Create*Shader, which accepts it here: logged as faked.
        if version.major >= 2 && sm2_sources(opcode, version).is_some_and(|n| i.src.len() < n) {
            crate::faked::faked!(
                "d3d9",
                "a shader model 2+ instruction missing sources: refused at translation (draws skipped), not by Create*Shader as Windows does"
            );
            return Err(format!(
                "opcode {opcode}: {} sources, it reads {}",
                i.src.len(),
                sm2_sources(opcode, version).unwrap_or(0)
            ));
        }
        if version.major >= 2 && r.at != start + len {
            return Err(format!(
                "opcode {opcode}: {} tokens read, length {len}",
                r.at - start
            ));
        }
        ins.push(i);
    }
    Ok(Shader { version, ins })
}

/// The tokens of a shader in guest-endian bytes.
pub fn tokens(blob: &[u8]) -> Vec<u32> {
    blob.chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

#[cfg(any(test, feature = "test-util"))]
pub mod asm {
    //! A tiny assembler for test shaders: tokens built from parts.
    use super::*;

    pub fn vs(major: u32, minor: u32) -> u32 {
        0xfffe_0000 | major << 8 | minor
    }
    pub fn ps(major: u32, minor: u32) -> u32 {
        0xffff_0000 | major << 8 | minor
    }
    pub fn ins(op: u16) -> u32 {
        op as u32
    }
    pub fn ins_len(op: u16, len: u32) -> u32 {
        op as u32 | len << 24
    }
    fn ty(t: u8) -> u32 {
        ((t as u32 & 7) << 28) | ((t as u32 & 0x18) << 8)
    }
    pub fn dst(t: u8, n: u32, mask: u32) -> u32 {
        0x8000_0000 | ty(t) | n | mask << 16
    }
    pub fn dst_mod(t: u8, n: u32, mask: u32, modifier: u32, shift: u32) -> u32 {
        dst(t, n, mask) | modifier << 20 | shift << 24
    }
    /// A source with swizzle "xyzw"-style string and modifier.
    pub fn src(t: u8, n: u32, sw: &str, modifier: u8) -> u32 {
        let mut s = 0;
        let comps: Vec<u32> = sw
            .chars()
            .map(|c| match c {
                'x' | 'r' => 0,
                'y' | 'g' => 1,
                'z' | 'b' => 2,
                _ => 3,
            })
            .collect();
        for k in 0..4 {
            s |= comps[k.min(comps.len() - 1)] << (2 * k);
        }
        0x8000_0000 | ty(t) | n | s << 16 | (modifier as u32) << 24
    }
    pub fn dcl(usage: u32, index: u32) -> u32 {
        0x8000_0000 | usage | index << 16
    }
    pub const END: u32 = 0x0000_ffff;
}

#[cfg(test)]
mod tests {
    use super::asm::*;
    use super::*;

    #[test]
    fn parse_vs_1_1() {
        let t = [
            vs(1, 1),
            ins(op::DCL),
            dcl(0, 0),
            dst(reg::INPUT, 0, 0xf),
            ins(op::M4X4),
            dst(reg::RASTOUT, 0, 0xf),
            src(reg::INPUT, 0, "xyzw", 0),
            src(reg::CONST, 0, "xyzw", 0),
            0xfffe | 2 << 16, // a comment of two tokens
            0x1234,
            0x5678,
            ins(op::MOV),
            dst(reg::ATTROUT, 0, 0xf),
            src(reg::CONST, 4, "x", srcmod::NEG) | 1 << 13, // c[a0.x + 4]
            END,
        ];
        let s = parse(&t).unwrap();
        assert_eq!(s.version.stage, Stage::Vertex);
        assert_eq!(s.ins.len(), 3);
        assert_eq!(s.ins[0].decl.unwrap().usage, 0);
        assert_eq!(s.ins[1].op, op::M4X4);
        assert_eq!(s.ins[1].src.len(), 2);
        let m = &s.ins[2].src[0];
        assert_eq!(m.swizzle, [0; 4]);
        assert_eq!(m.modifier, srcmod::NEG);
        assert_eq!(m.reg.rel.unwrap().ty, reg::ADDR);
    }

    #[test]
    fn parse_ps_2_0_lengths() {
        let t = [
            ps(2, 0),
            ins_len(op::DCL, 2),
            0x8000_0000 | 2 << 27,
            dst(reg::SAMPLER, 0, 0xf),
            ins_len(op::TEX, 3),
            dst(reg::TEMP, 0, 0xf),
            src(reg::TEXTURE, 0, "xyzw", 0),
            src(reg::SAMPLER, 0, "xyzw", 0),
            ins_len(op::DEF, 5),
            dst(reg::CONST, 3, 0xf),
            1.0f32.to_bits(),
            0,
            0,
            0x3f00_0000,
            END,
        ];
        let s = parse(&t).unwrap();
        assert_eq!(s.ins.len(), 3);
        assert_eq!(s.ins[0].decl.unwrap().texture_type, 2);
        assert_eq!(s.ins[1].src.len(), 2);
        assert_eq!(s.ins[2].values[0], 1.0f32.to_bits());
    }

    #[test]
    fn dst_shift_and_sat() {
        let t = [
            ps(1, 1),
            ins(op::MUL),
            dst_mod(reg::TEMP, 0, 0x7, 1, 0xf), // r0.rgb_sat_d2
            src(reg::TEXTURE, 0, "xyzw", 0),
            src(reg::INPUT, 0, "xyzw", srcmod::SIGN),
            ins(op::MOV) | 1 << 30, // +mov r0.a
            dst(reg::TEMP, 0, 0x8),
            src(reg::TEXTURE, 0, "w", 0),
            END,
        ];
        let s = parse(&t).unwrap();
        let d = s.ins[0].dst.unwrap();
        assert!(d.sat);
        assert_eq!(d.shift, -1);
        assert_eq!(d.mask, 7);
        assert!(s.ins[1].coissue);
    }
}
