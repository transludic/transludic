//! The opcodes and what each reads and writes.
//!
//! Numbers and names are D3D10_SB_OPCODE_TYPE's (d3d11TokenizedProgramFormat.hpp); the spelling is the one
//! D3DDisassemble prints (tests/data; tests/data/hand.txt has those no HLSL reached). Operands and their
//! types are from the opcode's page under learn.microsoft.com/windows/win32/direct3dhlsl (shader model 4
//! and 5 assembly), for example "add-sm4---asm-". Where that isn't so:
//! - Arithmetic pages say "float" only through their tables of infinities and NaN; the integer and double
//!   forms have opcodes of their own.
//! - eval_*, msad, f16tof32 and f32tof16 have the types of their HLSL functions (EvaluateAttributeSnapped,
//!   EvaluateAttributeAtSample, EvaluateAttributeCentroid, msad4, f16tof32, f32tof16); the first four have no
//!   page of their own, and the pages of the last two name a format, not a type.
//! - dtoi, dtou, itod, utod and abort have no page either: the types follow from the name.
//! - Opcodes 219 to 234 (tiled resources) have neither page nor recording. They decode, but the table has no
//!   operands for them, so nothing checks their operand count.
//!
//! tests/operand_types.rs has the types a second time, written from the pages alone.

/// How an instruction takes the 32 bits of each component of an operand (64 for Double).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperandType {
    Float,
    Int,
    Uint,
    /// Pairs of components, low word first.
    Double,
    /// Bits, passed on or combined without a meaning as a number.
    Bits,
    /// All ones or all zeros in each component.
    Mask,
    /// A condition: true when any bit is set.
    Condition,
    /// The type the resource or view was declared to return.
    Texel,
    /// A texture or buffer, or thread group memory where the opcode reads that too.
    Resource,
    Sampler,
    /// An unordered access view or thread group memory the opcode writes to or changes.
    Memory,
    Label,
    Stream,
    Interface,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperandInfo {
    /// Whether the instruction writes the operand. A Memory operand that is only changed in place counts
    /// as written; its place among the operands is the same either way.
    pub written: bool,
    pub ty: OperandType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Instruction,
    Declaration,
    /// Starts a part of a hull shader.
    Phase,
    CustomData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub name: &'static str,
    pub kind: Kind,
    /// None where no source states them; empty for declarations, whose operands decode into fields.
    pub operands: Option<&'static [OperandInfo]>,
}

const fn w(ty: OperandType) -> OperandInfo {
    OperandInfo { written: true, ty }
}
const fn r(ty: OperandType) -> OperandInfo {
    OperandInfo { written: false, ty }
}

// Destinations and sources, by the letter of their type.
const DF: OperandInfo = w(OperandType::Float);
const DI: OperandInfo = w(OperandType::Int);
const DU: OperandInfo = w(OperandType::Uint);
const DD: OperandInfo = w(OperandType::Double);
const DB: OperandInfo = w(OperandType::Bits);
const DM: OperandInfo = w(OperandType::Mask);
const DT: OperandInfo = w(OperandType::Texel);
const DV: OperandInfo = w(OperandType::Memory);
const F: OperandInfo = r(OperandType::Float);
const I: OperandInfo = r(OperandType::Int);
const U: OperandInfo = r(OperandType::Uint);
const D: OperandInfo = r(OperandType::Double);
const B: OperandInfo = r(OperandType::Bits);
const C: OperandInfo = r(OperandType::Condition);
const T: OperandInfo = r(OperandType::Texel);
const R: OperandInfo = r(OperandType::Resource);
const S: OperandInfo = r(OperandType::Sampler);
const L: OperandInfo = r(OperandType::Label);
const W: OperandInfo = r(OperandType::Stream);
const P: OperandInfo = r(OperandType::Interface);

macro_rules! opcodes {
    ($($variant:ident = $number:literal $name:literal $kind:ident $operands:expr;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u16)]
        pub enum Opcode { $($variant = $number),* }

        impl Opcode {
            /// Every opcode, in the order of the numbers.
            pub const ALL: &'static [Opcode] = &[$(Opcode::$variant),*];

            /// None for a number the header doesn't define or calls reserved.
            pub fn from_number(number: u32) -> Option<Self> {
                match number { $($number => Some(Opcode::$variant),)* _ => None }
            }

            pub fn info(self) -> &'static Info {
                match self { $(Opcode::$variant => {
                    const INFO: Info = Info { name: $name, kind: Kind::$kind, operands: $operands };
                    &INFO
                })* }
            }
        }
    };
}

opcodes! {
    Add = 0 "add" Instruction Some(&[DF, F, F]);
    And = 1 "and" Instruction Some(&[DB, B, B]);
    Break = 2 "break" Instruction Some(&[]);
    Breakc = 3 "breakc" Instruction Some(&[C]);
    Call = 4 "call" Instruction Some(&[L]);
    Callc = 5 "callc" Instruction Some(&[C, L]);
    Case = 6 "case" Instruction Some(&[B]);
    Continue = 7 "continue" Instruction Some(&[]);
    Continuec = 8 "continuec" Instruction Some(&[C]);
    Cut = 9 "cut" Instruction Some(&[]);
    Default = 10 "default" Instruction Some(&[]);
    DerivRtx = 11 "deriv_rtx" Instruction Some(&[DF, F]);
    DerivRty = 12 "deriv_rty" Instruction Some(&[DF, F]);
    Discard = 13 "discard" Instruction Some(&[C]);
    Div = 14 "div" Instruction Some(&[DF, F, F]);
    Dp2 = 15 "dp2" Instruction Some(&[DF, F, F]);
    Dp3 = 16 "dp3" Instruction Some(&[DF, F, F]);
    Dp4 = 17 "dp4" Instruction Some(&[DF, F, F]);
    Else = 18 "else" Instruction Some(&[]);
    Emit = 19 "emit" Instruction Some(&[]);
    EmitThenCut = 20 "emit_then_cut" Instruction Some(&[]);
    Endif = 21 "endif" Instruction Some(&[]);
    Endloop = 22 "endloop" Instruction Some(&[]);
    Endswitch = 23 "endswitch" Instruction Some(&[]);
    Eq = 24 "eq" Instruction Some(&[DM, F, F]);
    Exp = 25 "exp" Instruction Some(&[DF, F]);
    Frc = 26 "frc" Instruction Some(&[DF, F]);
    Ftoi = 27 "ftoi" Instruction Some(&[DI, F]);
    Ftou = 28 "ftou" Instruction Some(&[DU, F]);
    Ge = 29 "ge" Instruction Some(&[DM, F, F]);
    Iadd = 30 "iadd" Instruction Some(&[DI, I, I]);
    If = 31 "if" Instruction Some(&[C]);
    Ieq = 32 "ieq" Instruction Some(&[DM, I, I]);
    Ige = 33 "ige" Instruction Some(&[DM, I, I]);
    Ilt = 34 "ilt" Instruction Some(&[DM, I, I]);
    Imad = 35 "imad" Instruction Some(&[DI, I, I, I]);
    Imax = 36 "imax" Instruction Some(&[DI, I, I]);
    Imin = 37 "imin" Instruction Some(&[DI, I, I]);
    Imul = 38 "imul" Instruction Some(&[DI, DI, I, I]);
    Ine = 39 "ine" Instruction Some(&[DM, I, I]);
    Ineg = 40 "ineg" Instruction Some(&[DI, I]);
    Ishl = 41 "ishl" Instruction Some(&[DB, B, U]);
    Ishr = 42 "ishr" Instruction Some(&[DI, I, U]);
    Itof = 43 "itof" Instruction Some(&[DF, I]);
    Label = 44 "label" Instruction Some(&[L]);
    Ld = 45 "ld" Instruction Some(&[DT, U, R]);
    LdMs = 46 "ldms" Instruction Some(&[DT, U, R, U]);
    Log = 47 "log" Instruction Some(&[DF, F]);
    Loop = 48 "loop" Instruction Some(&[]);
    Lt = 49 "lt" Instruction Some(&[DM, F, F]);
    Mad = 50 "mad" Instruction Some(&[DF, F, F, F]);
    Min = 51 "min" Instruction Some(&[DF, F, F]);
    Max = 52 "max" Instruction Some(&[DF, F, F]);
    CustomData = 53 "customdata" CustomData Some(&[]);
    Mov = 54 "mov" Instruction Some(&[DB, B]);
    Movc = 55 "movc" Instruction Some(&[DB, C, B, B]);
    Mul = 56 "mul" Instruction Some(&[DF, F, F]);
    Ne = 57 "ne" Instruction Some(&[DM, F, F]);
    Nop = 58 "nop" Instruction Some(&[]);
    Not = 59 "not" Instruction Some(&[DB, B]);
    Or = 60 "or" Instruction Some(&[DB, B, B]);
    Resinfo = 61 "resinfo" Instruction Some(&[DF, U, R]);
    Ret = 62 "ret" Instruction Some(&[]);
    Retc = 63 "retc" Instruction Some(&[C]);
    RoundNe = 64 "round_ne" Instruction Some(&[DF, F]);
    RoundNi = 65 "round_ni" Instruction Some(&[DF, F]);
    RoundPi = 66 "round_pi" Instruction Some(&[DF, F]);
    RoundZ = 67 "round_z" Instruction Some(&[DF, F]);
    Rsq = 68 "rsq" Instruction Some(&[DF, F]);
    Sample = 69 "sample" Instruction Some(&[DT, F, R, S]);
    SampleC = 70 "sample_c" Instruction Some(&[DF, F, R, S, F]);
    SampleCLz = 71 "sample_c_lz" Instruction Some(&[DF, F, R, S, F]);
    SampleL = 72 "sample_l" Instruction Some(&[DT, F, R, S, F]);
    SampleD = 73 "sample_d" Instruction Some(&[DT, F, R, S, F, F]);
    SampleB = 74 "sample_b" Instruction Some(&[DT, F, R, S, F]);
    Sqrt = 75 "sqrt" Instruction Some(&[DF, F]);
    Switch = 76 "switch" Instruction Some(&[B]);
    Sincos = 77 "sincos" Instruction Some(&[DF, DF, F]);
    Udiv = 78 "udiv" Instruction Some(&[DU, DU, U, U]);
    Ult = 79 "ult" Instruction Some(&[DM, U, U]);
    Uge = 80 "uge" Instruction Some(&[DM, U, U]);
    Umul = 81 "umul" Instruction Some(&[DU, DU, U, U]);
    Umad = 82 "umad" Instruction Some(&[DU, U, U, U]);
    Umax = 83 "umax" Instruction Some(&[DU, U, U]);
    Umin = 84 "umin" Instruction Some(&[DU, U, U]);
    Ushr = 85 "ushr" Instruction Some(&[DU, U, U]);
    Utof = 86 "utof" Instruction Some(&[DF, U]);
    Xor = 87 "xor" Instruction Some(&[DB, B, B]);
    DclResource = 88 "dcl_resource" Declaration Some(&[]);
    DclConstantBuffer = 89 "dcl_constantbuffer" Declaration Some(&[]);
    DclSampler = 90 "dcl_sampler" Declaration Some(&[]);
    DclIndexRange = 91 "dcl_indexrange" Declaration Some(&[]);
    DclGsOutputPrimitiveTopology = 92 "dcl_outputtopology" Declaration Some(&[]);
    DclGsInputPrimitive = 93 "dcl_inputprimitive" Declaration Some(&[]);
    DclMaxOutputVertexCount = 94 "dcl_maxout" Declaration Some(&[]);
    DclInput = 95 "dcl_input" Declaration Some(&[]);
    DclInputSgv = 96 "dcl_input_sgv" Declaration Some(&[]);
    DclInputSiv = 97 "dcl_input_siv" Declaration Some(&[]);
    DclInputPs = 98 "dcl_input_ps" Declaration Some(&[]);
    DclInputPsSgv = 99 "dcl_input_ps_sgv" Declaration Some(&[]);
    DclInputPsSiv = 100 "dcl_input_ps_siv" Declaration Some(&[]);
    DclOutput = 101 "dcl_output" Declaration Some(&[]);
    DclOutputSgv = 102 "dcl_output_sgv" Declaration Some(&[]);
    DclOutputSiv = 103 "dcl_output_siv" Declaration Some(&[]);
    DclTemps = 104 "dcl_temps" Declaration Some(&[]);
    DclIndexableTemp = 105 "dcl_indexableTemp" Declaration Some(&[]);
    DclGlobalFlags = 106 "dcl_globalFlags" Declaration Some(&[]);
    Lod = 108 "lod" Instruction Some(&[DF, F, R, S]);
    Gather4 = 109 "gather4" Instruction Some(&[DT, F, R, S]);
    SamplePos = 110 "samplepos" Instruction Some(&[DF, R, U]);
    SampleInfo = 111 "sampleinfo" Instruction Some(&[DF, R]);
    HsDecls = 113 "hs_decls" Phase Some(&[]);
    HsControlPointPhase = 114 "hs_control_point_phase" Phase Some(&[]);
    HsForkPhase = 115 "hs_fork_phase" Phase Some(&[]);
    HsJoinPhase = 116 "hs_join_phase" Phase Some(&[]);
    EmitStream = 117 "emit_stream" Instruction Some(&[W]);
    CutStream = 118 "cut_stream" Instruction Some(&[W]);
    EmitThenCutStream = 119 "emit_then_cut_stream" Instruction Some(&[W]);
    InterfaceCall = 120 "fcall" Instruction Some(&[P]);
    Bufinfo = 121 "bufinfo" Instruction Some(&[DU, R]);
    DerivRtxCoarse = 122 "deriv_rtx_coarse" Instruction Some(&[DF, F]);
    DerivRtxFine = 123 "deriv_rtx_fine" Instruction Some(&[DF, F]);
    DerivRtyCoarse = 124 "deriv_rty_coarse" Instruction Some(&[DF, F]);
    DerivRtyFine = 125 "deriv_rty_fine" Instruction Some(&[DF, F]);
    Gather4C = 126 "gather4_c" Instruction Some(&[DF, F, R, S, F]);
    Gather4Po = 127 "gather4_po" Instruction Some(&[DT, F, I, R, S]);
    Gather4PoC = 128 "gather4_po_c" Instruction Some(&[DF, F, I, R, S, F]);
    Rcp = 129 "rcp" Instruction Some(&[DF, F]);
    F32tof16 = 130 "f32tof16" Instruction Some(&[DU, F]);
    F16tof32 = 131 "f16tof32" Instruction Some(&[DF, U]);
    Uaddc = 132 "uaddc" Instruction Some(&[DU, DU, U, U]);
    Usubb = 133 "usubb" Instruction Some(&[DU, DU, U, U]);
    Countbits = 134 "countbits" Instruction Some(&[DU, U]);
    FirstbitHi = 135 "firstbit_hi" Instruction Some(&[DU, U]);
    FirstbitLo = 136 "firstbit_lo" Instruction Some(&[DU, U]);
    FirstbitShi = 137 "firstbit_shi" Instruction Some(&[DU, I]);
    Ubfe = 138 "ubfe" Instruction Some(&[DU, U, U, U]);
    Ibfe = 139 "ibfe" Instruction Some(&[DI, U, U, I]);
    Bfi = 140 "bfi" Instruction Some(&[DB, U, U, B, B]);
    Bfrev = 141 "bfrev" Instruction Some(&[DB, B]);
    Swapc = 142 "swapc" Instruction Some(&[DB, DB, C, B, B]);
    DclStream = 143 "dcl_stream" Declaration Some(&[]);
    DclFunctionBody = 144 "dcl_function_body" Declaration Some(&[]);
    DclFunctionTable = 145 "dcl_function_table" Declaration Some(&[]);
    DclInterface = 146 "dcl_interface" Declaration Some(&[]);
    DclInputControlPointCount = 147 "dcl_input_control_point_count" Declaration Some(&[]);
    DclOutputControlPointCount = 148 "dcl_output_control_point_count" Declaration Some(&[]);
    DclTessDomain = 149 "dcl_tessellator_domain" Declaration Some(&[]);
    DclTessPartitioning = 150 "dcl_tessellator_partitioning" Declaration Some(&[]);
    DclTessOutputPrimitive = 151 "dcl_tessellator_output_primitive" Declaration Some(&[]);
    DclHsMaxTessFactor = 152 "dcl_hs_max_tessfactor" Declaration Some(&[]);
    DclHsForkPhaseInstanceCount = 153 "dcl_hs_fork_phase_instance_count" Declaration Some(&[]);
    DclHsJoinPhaseInstanceCount = 154 "dcl_hs_join_phase_instance_count" Declaration Some(&[]);
    DclThreadGroup = 155 "dcl_thread_group" Declaration Some(&[]);
    DclUavTyped = 156 "dcl_uav_typed" Declaration Some(&[]);
    DclUavRaw = 157 "dcl_uav_raw" Declaration Some(&[]);
    DclUavStructured = 158 "dcl_uav_structured" Declaration Some(&[]);
    DclTgsmRaw = 159 "dcl_tgsm_raw" Declaration Some(&[]);
    DclTgsmStructured = 160 "dcl_tgsm_structured" Declaration Some(&[]);
    DclResourceRaw = 161 "dcl_resource_raw" Declaration Some(&[]);
    DclResourceStructured = 162 "dcl_resource_structured" Declaration Some(&[]);
    LdUavTyped = 163 "ld_uav_typed" Instruction Some(&[DT, U, R]);
    StoreUavTyped = 164 "store_uav_typed" Instruction Some(&[DV, U, T]);
    LdRaw = 165 "ld_raw" Instruction Some(&[DB, U, R]);
    StoreRaw = 166 "store_raw" Instruction Some(&[DV, U, B]);
    LdStructured = 167 "ld_structured" Instruction Some(&[DB, U, U, R]);
    StoreStructured = 168 "store_structured" Instruction Some(&[DV, U, U, B]);
    AtomicAnd = 169 "atomic_and" Instruction Some(&[DV, U, B]);
    AtomicOr = 170 "atomic_or" Instruction Some(&[DV, U, B]);
    AtomicXor = 171 "atomic_xor" Instruction Some(&[DV, U, B]);
    AtomicCmpStore = 172 "atomic_cmp_store" Instruction Some(&[DV, U, B, B]);
    AtomicIadd = 173 "atomic_iadd" Instruction Some(&[DV, U, I]);
    AtomicImax = 174 "atomic_imax" Instruction Some(&[DV, U, I]);
    AtomicImin = 175 "atomic_imin" Instruction Some(&[DV, U, I]);
    AtomicUmax = 176 "atomic_umax" Instruction Some(&[DV, U, U]);
    AtomicUmin = 177 "atomic_umin" Instruction Some(&[DV, U, U]);
    ImmAtomicAlloc = 178 "imm_atomic_alloc" Instruction Some(&[DU, DV]);
    ImmAtomicConsume = 179 "imm_atomic_consume" Instruction Some(&[DU, DV]);
    ImmAtomicIadd = 180 "imm_atomic_iadd" Instruction Some(&[DI, DV, U, I]);
    ImmAtomicAnd = 181 "imm_atomic_and" Instruction Some(&[DB, DV, U, B]);
    ImmAtomicOr = 182 "imm_atomic_or" Instruction Some(&[DB, DV, U, B]);
    ImmAtomicXor = 183 "imm_atomic_xor" Instruction Some(&[DB, DV, U, B]);
    ImmAtomicExch = 184 "imm_atomic_exch" Instruction Some(&[DB, DV, U, B]);
    ImmAtomicCmpExch = 185 "imm_atomic_cmp_exch" Instruction Some(&[DB, DV, U, B, B]);
    ImmAtomicImax = 186 "imm_atomic_imax" Instruction Some(&[DI, DV, U, I]);
    ImmAtomicImin = 187 "imm_atomic_imin" Instruction Some(&[DI, DV, U, I]);
    ImmAtomicUmax = 188 "imm_atomic_umax" Instruction Some(&[DU, DV, U, U]);
    ImmAtomicUmin = 189 "imm_atomic_umin" Instruction Some(&[DU, DV, U, U]);
    Sync = 190 "sync" Instruction Some(&[]);
    Dadd = 191 "dadd" Instruction Some(&[DD, D, D]);
    Dmax = 192 "dmax" Instruction Some(&[DD, D, D]);
    Dmin = 193 "dmin" Instruction Some(&[DD, D, D]);
    Dmul = 194 "dmul" Instruction Some(&[DD, D, D]);
    Deq = 195 "deq" Instruction Some(&[DM, D, D]);
    Dge = 196 "dge" Instruction Some(&[DM, D, D]);
    Dlt = 197 "dlt" Instruction Some(&[DM, D, D]);
    Dne = 198 "dne" Instruction Some(&[DM, D, D]);
    Dmov = 199 "dmov" Instruction Some(&[DD, D]);
    Dmovc = 200 "dmovc" Instruction Some(&[DD, C, D, D]);
    Dtof = 201 "dtof" Instruction Some(&[DF, D]);
    Ftod = 202 "ftod" Instruction Some(&[DD, F]);
    EvalSnapped = 203 "eval_snapped" Instruction Some(&[DF, F, I]);
    EvalSampleIndex = 204 "eval_sample_index" Instruction Some(&[DF, F, U]);
    EvalCentroid = 205 "eval_centroid" Instruction Some(&[DF, F]);
    DclGsInstanceCount = 206 "dcl_gsinstances" Declaration Some(&[]);
    Abort = 207 "abort" Instruction Some(&[]);
    DebugBreak = 208 "debug_break" Instruction Some(&[]);
    Ddiv = 210 "ddiv" Instruction Some(&[DD, D, D]);
    Dfma = 211 "dfma" Instruction Some(&[DD, D, D, D]);
    Drcp = 212 "drcp" Instruction Some(&[DD, D]);
    Msad = 213 "msad" Instruction Some(&[DU, U, U, U]);
    Dtoi = 214 "dtoi" Instruction Some(&[DI, D]);
    Dtou = 215 "dtou" Instruction Some(&[DU, D]);
    Itod = 216 "itod" Instruction Some(&[DD, I]);
    Utod = 217 "utod" Instruction Some(&[DD, U]);
    // The header's names in lower case: nothing we could ask prints these.
    Gather4Feedback = 219 "gather4_feedback" Instruction None;
    Gather4CFeedback = 220 "gather4_c_feedback" Instruction None;
    Gather4PoFeedback = 221 "gather4_po_feedback" Instruction None;
    Gather4PoCFeedback = 222 "gather4_po_c_feedback" Instruction None;
    LdFeedback = 223 "ld_feedback" Instruction None;
    LdMsFeedback = 224 "ld_ms_feedback" Instruction None;
    LdUavTypedFeedback = 225 "ld_uav_typed_feedback" Instruction None;
    LdRawFeedback = 226 "ld_raw_feedback" Instruction None;
    LdStructuredFeedback = 227 "ld_structured_feedback" Instruction None;
    SampleLFeedback = 228 "sample_l_feedback" Instruction None;
    SampleCLzFeedback = 229 "sample_c_lz_feedback" Instruction None;
    SampleClampFeedback = 230 "sample_clamp_feedback" Instruction None;
    SampleBClampFeedback = 231 "sample_b_clamp_feedback" Instruction None;
    SampleDClampFeedback = 232 "sample_d_clamp_feedback" Instruction None;
    SampleCClampFeedback = 233 "sample_c_clamp_feedback" Instruction None;
    CheckAccessFullyMapped = 234 "check_access_fully_mapped" Instruction None;
}
