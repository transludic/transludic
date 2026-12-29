//! What each opcode does with each of its operands, a second time and by hand: read off Microsoft's pages,
//! not off src/opcode.rs. When the two differ, the page decides.
//!
//! The pages are under learn.microsoft.com/windows/win32/direct3dhlsl/, and each group below names its own:
//! "add" is add--sm4---asm-, "bfi (sm5)" is bfi---sm5---asm-, "lod (sm4.1)" is lod--sm4-1---asm-. The
//! Direct3D 11.3 functional specification has the same instructions, but it isn't on that server, so nothing
//! here rests on it.

mod common;

use common::decode_unverified;
use dxbc::enums::{InfoReturnType, Modifier};
use dxbc::opcode::{Kind, Opcode, OperandType};
use dxbc::program::Instruction;

/// Opcode, then the operands it writes, a "=" and those it reads. The words are OperandType's names.
const TYPES: &str = "
# Floats. The pages have tables of infinities, denorms and NaN, or say float32: add, div, dp2, dp3, dp4, exp,
# frc, log, mad, max, min, mul, round_ne, round_ni, round_pi, round_z, rsq, sincos, sqrt, deriv_rtx and
# deriv_rty; rcp, deriv_rtx_coarse, deriv_rtx_fine, deriv_rty_coarse and deriv_rty_fine (sm5).
add  Float = Float Float
div  Float = Float Float
dp2  Float = Float Float
dp3  Float = Float Float
dp4  Float = Float Float
exp  Float = Float
frc  Float = Float
log  Float = Float
mad  Float = Float Float Float
max  Float = Float Float
min  Float = Float Float
mul  Float = Float Float
round_ne  Float = Float
round_ni  Float = Float
round_pi  Float = Float
round_z  Float = Float
rsq  Float = Float
sqrt  Float = Float
rcp  Float = Float
deriv_rtx  Float = Float
deriv_rty  Float = Float
deriv_rtx_coarse  Float = Float
deriv_rtx_fine  Float = Float
deriv_rty_coarse  Float = Float
deriv_rty_fine  Float = Float
# sincos: destSIN and destCOS, 'Theta values can be any IEEE 32-bit floating point values.'
sincos  Float Float = Float

# Comparisons. eq, ge, lt, ne: 'performs the float comparison'; ieq, ige, ilt, ine: 'the integer
# comparison'; uge, ult: 'the unsigned integer comparison'. All: 'If the comparison is true, then
# 0xFFFFFFFF is returned for that component. Otherwise 0x0000000'.
eq  Mask = Float Float
ge  Mask = Float Float
lt  Mask = Float Float
ne  Mask = Float Float
ieq  Mask = Int Int
ige  Mask = Int Int
ilt  Mask = Int Int
ine  Mask = Int Int
uge  Mask = Uint Uint
ult  Mask = Uint Uint

# Signed integers. iadd, imad, imax, imin, imul, ineg: 'Optional negate modifier on source operands takes
# 2's complement'; imul: destHI and destLO, 'both are signed'.
iadd  Int = Int Int
imad  Int = Int Int Int
imax  Int = Int Int
imin  Int = Int Int
imul  Int Int = Int Int
ineg  Int = Int

# Unsigned integers: udiv (destQUOT, destREM), umad, umax, umin, umul (destHI, destLO); uaddc, usubb (sm5),
# whose second result is 1 or 0 for the carry or the borrow.
udiv  Uint Uint = Uint Uint
umad  Uint = Uint Uint Uint
umax  Uint = Uint Uint
umin  Uint = Uint Uint
umul  Uint Uint = Uint Uint
uaddc  Uint Uint = Uint Uint
usubb  Uint Uint = Uint Uint

# Shifts: ishl, ishr, ushr, and the same three for sm5. All: 'by an unsigned integer bit count provided by
# the LSB 5 bits'. ishl shifts 'each 32-bit value', ishr is the 'arithmetic shift', 'replicating the value of
# bit 31'; ushr inserts 0. The list of parameters for ishr (sm5) has the two sources the other way round, but the
# text below it, 'each 32-bit value in src0', has them as here, and so has ishr (sm4).
ishl  Bits = Bits Uint
ishr  Int = Int Uint
ushr  Uint = Uint Uint

# Bits: and, or, xor: 'each pair of 32-bit values'; not: 'one's complement of each 32-bit value'; bfrev (sm5):
# 'The 32-bit number to reverse'.
and  Bits = Bits Bits
or  Bits = Bits Bits
xor  Bits = Bits Bits
not  Bits = Bits
bfrev  Bits = Bits
# bfi (sm5): width, offset, 'The number the bits are taken from', 'The number with bits to be replaced'.
bfi  Bits = Uint Uint Bits Bits
# ubfe, ibfe (sm5): width, offset, the value; ibfe is to 'sign extend the MSB of the range'.
ubfe  Uint = Uint Uint Uint
ibfe  Int = Uint Uint Int
# countbits, firstbit (sm5): a count; an 'integer position' or ~0; shi: 's for signed'.
countbits  Uint = Uint
firstbit_hi  Uint = Uint
firstbit_lo  Uint = Uint
firstbit_shi  Uint = Int

# Moves. mov, movc: 'The absence of modifiers just moves data without altering bits.' movc's src0: 'has any
# bit set'. swapc (sm5), dst0 and dst1: '4 conditions. A nonzero integer value means true.'
mov  Bits = Bits
movc  Bits = Condition Bits Bits
swapc  Bits Bits = Condition Bits Bits

# Conversions: ftoi, ftou, itof, utof; dtof, ftod (sm5).
ftoi  Int = Float
ftou  Uint = Float
itof  Float = Int
utof  Float = Uint
dtof  Float = Double
ftod  Double = Float
# f16tof32, f32tof16 (sm5) say float16 in the 'LSB 16 bits'; their HLSL functions, pages f16tof32 and f32tof16:
# 'float f16tof32(in uint value)', 'uint f32tof16(in float value)'.
f16tof32  Float = Uint
f32tof16  Uint = Float

# Doubles: dadd, ddiv, dfma, dmax, dmin, dmov, dmovc, dmul, drcp (sm5). deq, dge, dlt, dne (sm5) return the
# '32-bit 0xFFFFFFFF' or 0. dmovc's src0 is a 32-bit condition.
dadd  Double = Double Double
ddiv  Double = Double Double
dfma  Double = Double Double Double
dmax  Double = Double Double
dmin  Double = Double Double
dmul  Double = Double Double
drcp  Double = Double
dmov  Double = Double
dmovc  Double = Condition Double Double
deq  Mask = Double Double
dge  Mask = Double Double
dlt  Mask = Double Double
dne  Mask = Double Double

# Flow: breakc, callc, if, retc: 'The 32-bit register supplied by src0 is tested at a bit level'; continuec
# and discard say it in other words. switch: 'The equality comparison is bitwise (integer)'; case: a '32-bit
# immediate'; call, callc, label: l#; fcall (sm5): fp#. The others have no operands.
breakc  = Condition
continuec  = Condition
discard  = Condition
if  = Condition
retc  = Condition
callc  = Condition Label
call  = Label
label  = Label
switch  = Bits
case  = Bits
fcall  = Interface
break  =
continue  =
default  =
else  =
endif  =
endloop  =
endswitch  =
loop  =
nop  =
ret  =
sync  =

# Geometry shaders: cut, emit, emitthencut; cut_stream, emit_stream, emitthencut_stream (sm5): the stream.
cut  =
emit  =
emit_then_cut  =
cut_stream  = Stream
emit_stream  = Stream
emit_then_cut_stream  = Stream

# Sampling: sample, sample_b, sample_d, sample_l, sample_c, sample_c_lz, lod (sm4.1): coordinates 'as floating
# point values', the resource, the sampler, then bias, derivatives, LOD ('a floating point value') or the
# 'float32 source operand' to compare with. sample_c gives the share of comparisons that pass, lod two levels.
sample  Texel = Float Resource Sampler
sample_b  Texel = Float Resource Sampler Float
sample_d  Texel = Float Resource Sampler Float Float
sample_l  Texel = Float Resource Sampler Float
sample_c  Float = Float Resource Sampler Float
sample_c_lz  Float = Float Resource Sampler Float
lod  Float = Float Resource Sampler
# gather4 (sm4.1, sm5), gather4_c, gather4_po, gather4_po_c (sm5): texels 'returned to the shader unaltered', or
# for _c 'each comparison result'; _po: '32-bit integer offsets', 'honored as a signed value'.
gather4  Texel = Float Resource Sampler
gather4_c  Float = Float Resource Sampler Float
gather4_po  Texel = Float Int Resource Sampler
gather4_po_c  Float = Float Int Resource Sampler Float

# Loading: ld, ld2dms (sm4.1): coordinates 'in the form of unsigned integers', sampleIndex an integer;
# ld_uav_typed (sm5): 'the unsigned integer address'; ld_raw, ld_structured (sm5): 'UINT srcByteOffset', 'UINT
# srcAddress, srcByteOffset', '32bit components' without a format.
ld  Texel = Uint Resource
ldms  Texel = Uint Resource Uint
ld_uav_typed  Texel = Uint Resource
ld_raw  Bits = Uint Resource
ld_structured  Bits = Uint Uint Resource
# Storing: store_uav_typed (sm5): '32-bit unsigned integer components taken from the address', 'The format of the
# UAV determines format conversion'; store_raw, store_structured (sm5): 'There is no format conversion'.
store_uav_typed  Memory = Uint Texel
store_raw  Memory = Uint Bits
store_structured  Memory = Uint Uint Bits

# Queries: resinfo: srcMipLevel 'is read as an unsigned integer scalar', results 'all floating point, unless
# the _uint modifier is used'; sampleinfo (sm4.1): the same; samplepos (sm4.1): 'the floating point vector', the
# index of a sample; bufinfo (sm5): 'the integer number of elements'.
resinfo  Float = Uint Resource
sampleinfo  Float = Resource
samplepos  Float = Resource Uint
bufinfo  Uint = Resource

# Atomics: atomic_and, atomic_or, atomic_xor, atomic_cmp_store, atomic_iadd, atomic_imax, atomic_imin,
# atomic_umax, atomic_umin (sm5): dest, dstAddress, src0. '32-bit bitwise', '32-bit value compare', '32-bit
# integer add', '32-bit signed maximum', '32-bit unsigned maximum'.
atomic_and  Memory = Uint Bits
atomic_or  Memory = Uint Bits
atomic_xor  Memory = Uint Bits
atomic_cmp_store  Memory = Uint Bits Bits
atomic_iadd  Memory = Uint Int
atomic_imax  Memory = Uint Int
atomic_imin  Memory = Uint Int
atomic_umax  Memory = Uint Uint
atomic_umin  Memory = Uint Uint
# The same with imm_ in front (sm5), and imm_atomic_exch: dst0 has 'the value in memory before'.
imm_atomic_and  Bits Memory = Uint Bits
imm_atomic_or  Bits Memory = Uint Bits
imm_atomic_xor  Bits Memory = Uint Bits
imm_atomic_exch  Bits Memory = Uint Bits
imm_atomic_cmp_exch  Bits Memory = Uint Bits Bits
imm_atomic_iadd  Int Memory = Uint Int
imm_atomic_imax  Int Memory = Uint Int
imm_atomic_imin  Int Memory = Uint Int
imm_atomic_umax  Uint Memory = Uint Uint
imm_atomic_umin  Uint Memory = Uint Uint
# imm_atomic_alloc, imm_atomic_consume (sm5): 'a hidden unsigned 32-bit integer counter value'.
imm_atomic_alloc  Uint Memory =
imm_atomic_consume  Uint Memory =

# Without a page; from the page of the HLSL function. EvaluateAttributeSnapped: 'in int2 offset';
# EvaluateAttributeAtSample: 'in uint sampleindex'; EvaluateAttributeCentroid; each value is interpolated.
eval_snapped  Float = Float Int
eval_sample_index  Float = Float Uint
eval_centroid  Float = Float
# msad4: 'uint4 result = msad4(uint reference, uint2 source, uint4 accum)'.
msad  Uint = Uint Uint Uint
# Without any page: after the name, as ftoi, ftou, itof and utof.
dtoi  Int = Double
dtou  Uint = Double
itod  Double = Int
utod  Double = Uint
# HLSL's abort(): 'Parameters: None'. debug_break is only in the header.
abort  =
debug_break  =
";

/// The rows of TYPES: the opcode's name, then for each operand whether it is written and its type.
fn rows() -> Vec<(&'static str, Vec<(bool, OperandType)>)> {
    use OperandType::*;
    let names = [
        Float, Int, Uint, Double, Bits, Mask, Condition, Texel, Resource, Sampler, Memory, Label,
        Stream, Interface,
    ];
    let ty = |name: &str| {
        let ty = names.iter().find(|ty| format!("{ty:?}") == name);
        *ty.unwrap_or_else(|| panic!("no type {name}"))
    };
    let lines = TYPES.lines();
    let lines = lines.filter(|line| !line.is_empty() && !line.starts_with('#'));
    let row = |line: &'static str| {
        let (name, operands) = line.split_once(' ').unwrap();
        let (written, read) = operands.split_once('=').unwrap();
        let written = written.split_whitespace().map(|name| (true, ty(name)));
        let read = read.split_whitespace().map(|name| (false, ty(name)));
        (name, written.chain(read).collect())
    };
    lines.map(row).collect()
}

#[test]
fn every_operand_of_every_opcode() {
    let mut rows = rows();
    let mut wrong = Vec::new();
    for opcode in Opcode::ALL {
        let info = opcode.info();
        let place = rows.iter().position(|(name, _)| *name == info.name);
        // The feedback opcodes have neither page nor recording.
        let unknown = (219..=234).contains(&(*opcode as u32));
        if info.kind != Kind::Instruction || unknown {
            assert!(place.is_none(), "{}", info.name);
            assert_eq!(info.operands.is_none(), unknown, "{}", info.name);
            continue;
        }
        let place = place.unwrap_or_else(|| panic!("no row for {}", info.name));
        let (name, expected) = rows.remove(place);
        let ours = info.operands.unwrap().iter();
        let ours: Vec<_> = ours.map(|operand| (operand.written, operand.ty)).collect();
        if ours != expected {
            wrong.push(format!("{name}: ours {ours:?}, the page's {expected:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(rows.is_empty(), "rows for no opcode or twice: {rows:?}");
}

/// The one instruction of a ps_5_0 program.
fn instruction(tokens: &[u32]) -> Instruction {
    let chunk = [[0x50, tokens.len() as u32 + 2].as_slice(), tokens].concat();
    let bytes = chunk.len() as u32 * 4;
    let mut words = vec![u32::from_le_bytes(*b"DXBC"), 0, 0, 0, 0, 1];
    words.extend([44 + bytes, 1, 36, u32::from_le_bytes(*b"SHEX"), bytes]);
    words.extend(chunk);
    let data: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let program = decode_unverified(&data).unwrap().program.unwrap();
    assert_eq!(program.items.len(), 1);
    program.instructions().next().unwrap().clone()
}

/// An instruction on registers: `writes` destinations, then a source for each modifier.
fn on_registers(opcode: Opcode, saturate: bool, writes: u32, sources: &[Modifier]) -> Instruction {
    let mut tokens = vec![0];
    for register in 0..writes {
        tokens.extend([0x0010_00f2, register]);
    }
    for (register, &modifier) in (writes..).zip(sources) {
        // D3D10_SB_EXTENDED_OPERAND_MODIFIER; none of it for a plain register.
        match modifier {
            Modifier::None => tokens.extend([0x0010_0e46, register]),
            _ => tokens.extend([0x8010_0e46, (modifier as u32) << 6 | 1, register]),
        }
    }
    tokens[0] = opcode as u32 | (saturate as u32) << 13 | (tokens.len() as u32) << 24;
    let instruction = instruction(&tokens);
    assert_eq!(instruction.saturate, saturate);
    let read = instruction.operands.iter().skip(writes as usize);
    assert!(
        read.map(|operand| operand.modifier)
            .eq(sources.iter().copied())
    );
    instruction
}

fn types(instruction: &Instruction) -> Vec<OperandType> {
    let count = instruction.operands.len();
    assert_eq!(instruction.operand_type(count), None);
    (0..count)
        .map(|n| instruction.operand_type(n).unwrap())
        .collect()
}

const SIGNS: [Modifier; 3] = [Modifier::Neg, Modifier::Abs, Modifier::AbsNeg];

/// mov: 'The modifiers, other than swizzle, assume the data is floating point. The absence of modifiers just
/// moves data without altering bits.' movc: the same of 'the modifiers on src1 and src2'; its src0 has none.
/// swapc's page has no modifiers; it explains the instruction by two movc.
#[test]
fn a_modifier_makes_a_move_one_of_floats() {
    use Modifier::{Neg, None};
    use OperandType::*;
    let (plain, sat) = (false, true);
    let mov = |sat, sources: &[Modifier]| types(&on_registers(Opcode::Mov, sat, 1, sources));
    assert_eq!(mov(plain, &[None]), [Bits, Bits]);
    assert_eq!(mov(sat, &[None]), [Float, Float]);
    let movc = |sat, sources: &[Modifier]| types(&on_registers(Opcode::Movc, sat, 1, sources));
    assert_eq!(movc(plain, &[None; 3]), [Bits, Condition, Bits, Bits]);
    assert_eq!(movc(sat, &[None; 3]), [Float, Condition, Float, Float]);
    // Nothing gives a sign on the condition a meaning, so it says nothing about what is moved.
    let sign = [Neg, None, None];
    assert_eq!(movc(plain, &sign), [Bits, Condition, Bits, Bits]);
    let swapc = |sat, sources: &[Modifier]| types(&on_registers(Opcode::Swapc, sat, 2, sources));
    let (bits, floats) = (
        [Bits, Bits, Condition, Bits, Bits],
        [Float, Float, Condition, Float, Float],
    );
    assert_eq!(swapc(plain, &[None; 3]), bits);
    assert_eq!(swapc(sat, &[None; 3]), floats);
    for sign in SIGNS {
        assert_eq!(mov(plain, &[sign]), [Float, Float]);
        for sources in [[None, sign, None], [None, None, sign]] {
            assert_eq!(movc(plain, &sources), [Float, Condition, Float, Float]);
            assert_eq!(swapc(plain, &sources), floats);
        }
    }
}

/// Elsewhere a modifier changes the value and not what the bits are. The integer pages (iadd, imad, imax,
/// imin, imul, itof): the 'negate modifier on source operands takes 2's complement'. dmov, dmovc: the modifiers
/// 'assume the data is double'. ftoi, ftou: applied 'before conversion'.
#[test]
fn a_modifier_changes_no_other_type() {
    use OperandType::*;
    let plain = Modifier::None;
    for sign in SIGNS {
        let rows: [(Opcode, u32, &[Modifier], &[OperandType]); 9] = [
            (Opcode::Add, 1, &[sign, plain], &[Float, Float, Float]),
            (Opcode::Iadd, 1, &[sign, sign], &[Int, Int, Int]),
            (Opcode::Imul, 2, &[sign, plain], &[Int, Int, Int, Int]),
            (Opcode::Itof, 1, &[sign], &[Float, Int]),
            (Opcode::Ftoi, 1, &[sign], &[Int, Float]),
            (Opcode::Ftou, 1, &[sign], &[Uint, Float]),
            (Opcode::Lt, 1, &[sign, sign], &[Mask, Float, Float]),
            (Opcode::Dmov, 1, &[sign], &[Double, Double]),
            (
                Opcode::Dmovc,
                1,
                &[plain, sign, sign],
                &[Double, Condition, Double, Double],
            ),
        ];
        for (opcode, writes, sources, expected) in rows {
            let ours = types(&on_registers(opcode, false, writes, sources));
            assert_eq!(ours, expected, "{opcode:?} {sign:?}");
        }
    }
    let saturated = types(&on_registers(Opcode::Dmov, true, 1, &[plain]));
    assert_eq!(saturated, [Double, Double]);
}

/// resinfo: 'Returned values are all floating point, unless the _uint modifier is used, in which case the
/// returned values are all integers. If the _rcpFloat modifier is used, all returned values are floating
/// point'. sampleinfo: 'floating point, unless the _uint modifier is used'.
#[test]
fn what_resinfo_and_sampleinfo_return() {
    use InfoReturnType::*;
    let resinfo = |form: u32| {
        instruction(&[
            0x0700_003d | form,
            0x0010_00f2,
            0,
            0x4001,
            0,
            0x0010_7e46,
            3,
        ])
    };
    let sampleinfo = |form: u32| instruction(&[0x0500_006f | form, 0x0010_00f2, 0, 0x0010_7e46, 3]);
    let (uint, resource) = (OperandType::Uint, OperandType::Resource);
    for (form, info, returned) in [
        (0, Float, OperandType::Float),
        (0x800, ReciprocalFloat, OperandType::Float),
        (0x1000, Uint, OperandType::Uint),
    ] {
        let instruction = resinfo(form);
        assert_eq!(instruction.info, info);
        assert_eq!(types(&instruction), [returned, uint, resource]);
    }
    for (form, info, returned) in [
        (0, Float, OperandType::Float),
        (0x800, Uint, OperandType::Uint),
    ] {
        let instruction = sampleinfo(form);
        assert_eq!(instruction.info, info);
        assert_eq!(types(&instruction), [returned, resource]);
    }
}
