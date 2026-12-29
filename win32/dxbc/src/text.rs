//! A program as text, line by line what D3DDisassemble of D3DCompiler_43.dll prints below its comments. It
//! is there for tests and for debugging: the comparison with Microsoft's own text is what proves the decoder.
//!
//! Every rule here was read off recorded output: the shaders in tests/data and the tokens built by hand in
//! tests/data/hand.txt. That includes the ones that look like slips, such as the trailing blanks, the
//! `_sat` for a sync flag and the floats printed as hexadecimal numbers.
//!
//! In one thing it is ours: the indentation stops growing at a depth of 64, which is as deep as flow control
//! may nest (the page of `if`: "Behavior of control flow instructions beyond 64 levels deep (per
//! subroutine) is undefined"). That DLL goes on, and the text of a damaged program of 1 MB could take
//! gigabytes.
//!
//! That DLL can't print opcodes from 210 on, model 5.1, minimum precision and 64-bit indices. Model 5.1
//! follows the example on learn.microsoft.com/windows/win32/direct3dhlsl/bytecode-changes-in-sm5-1, which
//! has textures and samplers; views and buffers are printed alike. The other lines are ours.

use std::fmt::Write;

use crate::enums::*;
use crate::opcode::{Opcode, OperandType};
use crate::operands::{Components, Operand};
use crate::program::*;

const MAX_INDENT: usize = 64;

pub fn disassemble(program: &Program) -> String {
    let stage = match program.stage {
        Stage::Pixel => "ps",
        Stage::Vertex => "vs",
        Stage::Geometry => "gs",
        Stage::Hull => "hs",
        Stage::Domain => "ds",
        Stage::Compute => "cs",
    };
    let mut out = format!("{stage}_{}_{}\n", program.major, program.minor);
    let model_5_1 = (program.major, program.minor) == (5, 1);
    let mut depth = 0usize;
    for item in &program.items {
        let mut line = String::new();
        // else, case and default stand one level further left than what is around them.
        let mut back = 0;
        let mut then = depth;
        match &item.kind {
            ItemKind::Phase(phase) => line.push_str(match phase {
                Phase::Declarations => "hs_decls ",
                Phase::ControlPoint => "hs_control_point_phase ",
                Phase::Fork => "hs_fork_phase ",
                Phase::Join => "hs_join_phase ",
            }),
            ItemKind::Declaration(declaration) => {
                declaration_text(&mut line, declaration, model_5_1);
            }
            ItemKind::CustomData(..) => line.push_str("undecipherable custom data"),
            ItemKind::Message(message) => message_text(&mut line, message, model_5_1),
            ItemKind::Instruction(instruction) => {
                match instruction.opcode {
                    Opcode::If | Opcode::Loop | Opcode::Switch => then = depth.saturating_add(1),
                    Opcode::Endif | Opcode::Endloop | Opcode::Endswitch => {
                        back = 1;
                        then = depth.saturating_sub(1);
                    }
                    Opcode::Else => back = 1,
                    _ => {}
                }
                instruction_text(&mut line, instruction, model_5_1);
            }
        }
        for _ in 0..depth.saturating_sub(back).min(MAX_INDENT) {
            out.push_str("  ");
        }
        out.push_str(&line);
        out.push('\n');
        depth = then;
    }
    out
}

/// Writing to a String can't fail.
macro_rules! put {
    ($out:expr, $($arg:tt)*) => { let _ = write!($out, $($arg)*); };
}

fn instruction_text(out: &mut String, i: &Instruction, model_5_1: bool) {
    out.push_str(i.opcode.info().name);
    if i.resource.is_some() || i.returns.is_some() {
        out.push_str("_indexable");
    }
    if i.saturate {
        out.push_str("_sat");
    }
    if i.opcode == Opcode::Sync {
        let SyncFlags {
            threads_in_group,
            group_memory,
            uav_group,
            uav_global,
        } = i.sync;
        for (set, name) in [
            (uav_group, if uav_global { "_sat" } else { "_sat_ugroup" }),
            (uav_global, "_uglobal"),
            (group_memory, "_g"),
            (threads_in_group, "_t"),
        ] {
            out.push_str(if set { name } else { "" });
        }
        return;
    }
    match i.precise {
        0 => {}
        15 => out.push_str(" [precise]"),
        mask => {
            put!(out, " [precise({})]", mask_text(mask));
        }
    }
    if let Some([u, v, w]) = i.offsets {
        put!(out, "({u},{v},{w})");
    }
    if let Some((dimension, stride)) = i.resource {
        put!(out, "({}", dimension_text(dimension));
        if stride != 0 {
            put!(out, ", stride={stride}");
        }
        out.push(')');
    }
    if let Some(returns) = i.returns {
        out.push_str(&returns_text(returns));
    }
    out.push_str(match i.test {
        Some(_) if i.opcode == Opcode::Discard => "",
        Some(Test::Zero) => "_z",
        Some(Test::NonZero) => "_nz",
        None => "",
    });
    out.push_str(match i.info {
        InfoReturnType::Float => "",
        InfoReturnType::ReciprocalFloat => "_rcpfloat",
        InfoReturnType::Uint => "_uint",
    });
    out.push(' ');
    let types = i.opcode.info().operands.unwrap_or_default();
    for (n, operand) in i.operands.iter().enumerate() {
        if n != 0 {
            out.push_str(", ");
        }
        let numbers = numbers(i.opcode, types.get(n).map(|info| info.ty));
        operand_text(out, operand, numbers, model_5_1);
        if let Some(function) = i.function {
            put!(out, "[{function}]");
        }
    }
}

/// How an immediate is printed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Numbers {
    Float,
    Int,
    /// By the look of the bits, each component on its own.
    Guess,
}

fn numbers(opcode: Opcode, ty: Option<OperandType>) -> Numbers {
    match (opcode, ty) {
        (Opcode::Mov | Opcode::Movc | Opcode::Swapc, Some(OperandType::Bits)) => Numbers::Guess,
        (Opcode::StoreUavTyped | Opcode::StoreRaw | Opcode::StoreStructured, _) => Numbers::Guess,
        // Floats all the same; that DLL's table for these opcodes seems to be behind.
        (
            Opcode::Lod
            | Opcode::DerivRtxCoarse
            | Opcode::DerivRtxFine
            | Opcode::DerivRtyCoarse
            | Opcode::DerivRtyFine
            | Opcode::Gather4C
            | Opcode::Gather4Po
            | Opcode::Gather4PoC
            | Opcode::Rcp
            | Opcode::EvalSnapped
            | Opcode::EvalSampleIndex
            | Opcode::EvalCentroid,
            _,
        ) => Numbers::Int,
        (Opcode::Dmovc, Some(OperandType::Condition)) | (_, Some(OperandType::Float)) => {
            Numbers::Float
        }
        (_, None) => Numbers::Guess,
        _ => Numbers::Int,
    }
}

fn number_text(out: &mut String, bits: u32, numbers: Numbers) {
    let float = match numbers {
        Numbers::Float => true,
        Numbers::Int => false,
        Numbers::Guess => bits == 0x8000_0000 || !matches!((bits >> 23) & 0xff, 0 | 0xff),
    };
    let int = bits.cast_signed();
    if float {
        float_text(out, f64::from(f32::from_bits(bits)));
    } else if (-10000..=10000).contains(&int) {
        put!(out, "{int}");
    } else {
        put!(out, "{bits:#010x}");
    }
}

/// "%f" of Microsoft's C runtime.
fn float_text(out: &mut String, value: f64) {
    if value.is_nan() {
        out.push_str(if value.is_sign_negative() {
            "-1.#IND00"
        } else {
            "1.#QNAN0"
        });
    } else if value.is_infinite() {
        out.push_str(if value.is_sign_negative() {
            "-1.#INF00"
        } else {
            "1.#INF00"
        });
    } else {
        // That runtime rounds a tie away from zero, Rust to even. Only odd multiples of 1/128 end exactly
        // halfway between two numbers of six decimals.
        let tie = (value * 128.0).abs() % 2.0 == 1.0;
        let value = match (tie, value.is_sign_negative()) {
            (false, _) => value,
            (true, false) => value.next_up(),
            (true, true) => value.next_down(),
        };
        put!(out, "{value:.6}");
    }
}

fn mask_text(mask: u8) -> String {
    ['x', 'y', 'z', 'w']
        .iter()
        .enumerate()
        .filter(|(n, _)| mask >> n & 1 != 0)
        .map(|(_, c)| c)
        .collect()
}

fn file_text(file: RegisterFile) -> &'static str {
    use RegisterFile::*;
    match file {
        Temp => "r",
        Input => "v",
        Output => "o",
        IndexableTemp => "x",
        Immediate32 => "l",
        Immediate64 => "d",
        Sampler => "s",
        Resource => "t",
        ConstantBuffer => "cb",
        ImmediateConstantBuffer => "icb",
        Label => "label",
        InputPrimitiveId => "vPrim",
        OutputDepth => "oDepth",
        Null => "null",
        Rasterizer => "rasterizer",
        OutputCoverageMask => "oMask",
        Stream => "m",
        FunctionBody => "fb",
        FunctionTable => "ft",
        Interface => "fp",
        FunctionInput => "iv",
        FunctionOutput => "ov",
        OutputControlPointId => "vOutputControlPointID",
        InputForkInstanceId => "vForkInstanceID",
        InputJoinInstanceId => "vJoinInstanceID",
        InputControlPoint => "vicp",
        OutputControlPoint => "vocp",
        InputPatchConstant => "vpc",
        InputDomainPoint => "vDomain",
        ThisPointer => "this",
        UnorderedAccessView => "u",
        ThreadGroupSharedMemory => "g",
        InputThreadId => "vThreadID",
        InputThreadGroupId => "vThreadGroupID",
        InputThreadIdInGroup => "vThreadIDInGroup",
        InputCoverageMask => "vCoverage",
        InputThreadIdInGroupFlattened => "vThreadIDInGroupFlattened",
        InputGsInstanceId => "vGSInstanceID",
        OutputDepthGreaterEqual => "oDepthGE",
        OutputDepthLessEqual => "oDepthLE",
        CycleCounter => "vCycleCounter",
    }
}

fn operand_text(out: &mut String, operand: &Operand, numbers: Numbers, model_5_1: bool) {
    let (before, after) = match operand.modifier {
        Modifier::None => ("", ""),
        Modifier::Neg => ("-", ""),
        Modifier::Abs => ("|", "|"),
        Modifier::AbsNeg => ("-|", "|"),
    };
    out.push_str(before);
    out.push_str(file_text(operand.file));
    match operand.file {
        RegisterFile::Immediate32 => {
            out.push('(');
            for (n, &bits) in operand.immediate.iter().enumerate() {
                if n != 0 {
                    out.push_str(if numbers == Numbers::Guess { "," } else { ", " });
                }
                number_text(out, bits, numbers);
            }
            out.push(')');
        }
        RegisterFile::Immediate64 => {
            out.push('(');
            for (n, words) in operand.immediate.as_chunks::<2>().0.iter().enumerate() {
                if n != 0 {
                    out.push_str(", ");
                }
                let [low, high] = words;
                float_text(
                    out,
                    f64::from_bits(u64::from(*high) << 32 | u64::from(*low)),
                );
            }
            out.push(')');
        }
        _ => {
            for n in 0..operand.indices.len() {
                index_text(out, operand, n, model_5_1);
            }
            match operand.components {
                Components::None | Components::One => {}
                Components::Mask(mask) => {
                    put!(out, ".{}", mask_text(mask));
                }
                Components::Swizzle(places) => {
                    out.push('.');
                    places
                        .iter()
                        .for_each(|&c| out.push_str(&mask_text(1 << c)));
                }
                Components::Select(c) => {
                    put!(out, ".{}", mask_text(1 << c));
                }
            }
        }
    }
    out.push_str(after);
}

fn index_text(out: &mut String, operand: &Operand, n: usize, model_5_1: bool) {
    use RegisterFile::*;
    let Some(index) = operand.indices.get(n) else {
        return;
    };
    if let Some(relative) = &index.relative {
        out.push('[');
        operand_text(out, relative, Numbers::Int, model_5_1);
        put!(out, " + {}]", index.offset);
        return;
    }
    let brackets = match operand.file {
        Input | Output | InputControlPoint | OutputControlPoint => operand.indices.len() > 1,
        ThisPointer if operand.indices.len() == 1 => true,
        // The number of the range, then the slot in it.
        Sampler | Resource | UnorderedAccessView if model_5_1 => n != 0,
        IndexableTemp | ConstantBuffer | Interface | FunctionInput | FunctionOutput
        | ThisPointer => n != 0,
        _ => false,
    };
    if brackets {
        put!(out, "[{}]", index.offset);
    } else {
        put!(out, "{}", index.offset);
    }
}

fn dimension_text(dimension: ResourceDimension) -> &'static str {
    match dimension {
        ResourceDimension::Unknown => "<unknown dimension>",
        ResourceDimension::Buffer => "buffer",
        ResourceDimension::Texture1D => "texture1d",
        ResourceDimension::Texture2D => "texture2d",
        ResourceDimension::Texture2DMS => "texture2dms",
        ResourceDimension::Texture3D => "texture3d",
        ResourceDimension::TextureCube => "texturecube",
        ResourceDimension::Texture1DArray => "texture1darray",
        ResourceDimension::Texture2DArray => "texture2darray",
        ResourceDimension::Texture2DMSArray => "texture2dmsarray",
        ResourceDimension::TextureCubeArray => "texturecubearray",
        ResourceDimension::RawBuffer => "raw_buffer",
        ResourceDimension::StructuredBuffer => "structured_buffer",
    }
}

fn returns_text(returns: [ReturnType; 4]) -> String {
    let names = returns.map(|ty| match ty {
        ReturnType::Unorm => "unorm",
        ReturnType::Snorm => "snorm",
        ReturnType::Sint => "sint",
        ReturnType::Uint => "uint",
        ReturnType::Float => "float",
        ReturnType::Mixed => "mixed",
        ReturnType::Double => "double",
        ReturnType::Continued => "<continued>",
        ReturnType::Unused => "<unused>",
    });
    format!("({})", names.join(","))
}

fn interpolation_text(interpolation: Interpolation) -> &'static str {
    match interpolation {
        Interpolation::Undefined => "undefined",
        Interpolation::Constant => "constant",
        Interpolation::Linear => "linear",
        Interpolation::LinearCentroid => "linear centroid",
        Interpolation::LinearNoPerspective => "linear noperspective",
        Interpolation::LinearNoPerspectiveCentroid => "linear noperspective centroid",
        Interpolation::LinearSample => "linear sample",
        Interpolation::LinearNoPerspectiveSample => "linear noperspective sample",
    }
}

fn system_text(name: SystemName) -> &'static str {
    match name {
        SystemName::Undefined => "undefined",
        SystemName::Position => "position",
        SystemName::ClipDistance => "clip_distance",
        SystemName::CullDistance => "cull_distance",
        SystemName::RenderTargetArrayIndex => "rendertarget_array_index",
        SystemName::ViewportArrayIndex => "viewport_array_index",
        SystemName::VertexId => "vertex_id",
        SystemName::PrimitiveId => "primitive_id",
        SystemName::InstanceId => "instance_id",
        SystemName::IsFrontFace => "is_front_face",
        SystemName::SampleIndex => "sampleIndex",
        SystemName::FinalQuadUEq0EdgeTessFactor => "finalQuadUeq0EdgeTessFactor",
        SystemName::FinalQuadVEq0EdgeTessFactor => "finalQuadVeq0EdgeTessFactor",
        SystemName::FinalQuadUEq1EdgeTessFactor => "finalQuadUeq1EdgeTessFactor",
        SystemName::FinalQuadVEq1EdgeTessFactor => "finalQuadVeq1EdgeTessFactor",
        SystemName::FinalQuadUInsideTessFactor => "finalQuadUInsideTessFactor",
        SystemName::FinalQuadVInsideTessFactor => "finalQuadVInsideTessFactor",
        SystemName::FinalTriUEq0EdgeTessFactor => "finalTriUeq0EdgeTessFactor",
        SystemName::FinalTriVEq0EdgeTessFactor => "finalTriVeq0EdgeTessFactor",
        SystemName::FinalTriWEq0EdgeTessFactor => "finalTriWeq0EdgeTessFactor",
        SystemName::FinalTriInsideTessFactor => "finalTriInsideTessFactor",
        SystemName::FinalLineDetailTessFactor => "finalLineDetailTessFactor",
        SystemName::FinalLineDensityTessFactor => "finalLineDensityTessFactor",
    }
}

/// The register, and for model 5.1 the slots it stands for.
fn binding_text(file: &str, binding: &Binding, model_5_1: bool) -> String {
    let Binding {
        id, first, last, ..
    } = binding;
    match (model_5_1, last) {
        (false, _) => format!("{file}{id}"),
        (true, &u32::MAX) => format!("{file}{id}[{first}:*]"),
        (true, last) => format!("{file}{id}[{first}:{last}]"),
    }
}

fn list_text(prefix: &str, numbers: &[u32]) -> String {
    let numbers: Vec<String> = numbers.iter().map(|n| format!("{prefix}{n}")).collect();
    format!("{{{}}}", numbers.join(", "))
}

fn flags_text(flags: GlobalFlags) -> String {
    let names = [
        (flags.refactoring_allowed, "refactoringAllowed"),
        (flags.double_precision, "enableDoublePrecisionFloatOps"),
        (
            flags.raw_and_structured_buffers,
            "enableRawAndStructuredBuffers",
        ),
        (flags.early_depth_stencil, "forceEarlyDepthStencil"),
    ];
    let names: Vec<&str> = names
        .iter()
        .filter(|(set, _)| *set)
        .map(|(_, name)| *name)
        .collect();
    if names.is_empty() {
        "none".into()
    } else {
        format!(" {}", names.join(" | "))
    }
}

fn declaration_text(out: &mut String, declaration: &Declaration, model_5_1: bool) {
    let glc = |coherent: bool| if coherent { "_glc" } else { "" };
    let generated = |generated: bool| if generated { "sgv" } else { "siv" };
    let register = |operand: &Operand| {
        let mut text = String::new();
        operand_text(&mut text, operand, Numbers::Int, model_5_1);
        text
    };
    let slots = |file: &str, binding: &Binding| binding_text(file, binding, model_5_1);
    match declaration {
        Declaration::Resource {
            binding,
            dimension,
            samples,
            returns,
        } => {
            put!(out, "dcl_resource_{}", dimension_text(*dimension));
            if matches!(
                dimension,
                ResourceDimension::Texture2DMS | ResourceDimension::Texture2DMSArray
            ) {
                put!(out, "({samples})");
            }
            put!(out, " {} {}", returns_text(*returns), slots("t", binding));
        }
        Declaration::ResourceRaw { binding } => {
            put!(out, "dcl_resource_raw {}", slots("t", binding));
        }
        Declaration::ResourceStructured { binding, stride } => {
            put!(
                out,
                "dcl_resource_structured {}, {stride} ",
                slots("t", binding)
            );
        }
        Declaration::ConstantBuffer {
            binding,
            rows,
            dynamic,
        } => {
            let access = if *dynamic {
                "dynamicIndexed"
            } else {
                "immediateIndexed"
            };
            put!(
                out,
                "dcl_constantbuffer {}[{rows}], {access}",
                slots("cb", binding)
            );
        }
        Declaration::Sampler { binding, mode } => {
            let mode = match mode {
                SamplerMode::Default => "mode_default",
                SamplerMode::Comparison => "mode_comparison",
                SamplerMode::Mono => "mode_mono",
            };
            put!(out, "dcl_sampler {}, {mode}", slots("s", binding));
        }
        Declaration::IndexRange { first, count } => {
            put!(out, "dcl_indexrange {} {count}", register(first));
        }
        Declaration::Input { register: r } => {
            put!(out, "dcl_input {}", register(r));
        }
        Declaration::InputSystem {
            register: r,
            name,
            generated: g,
        } => {
            put!(
                out,
                "dcl_input_{} {}, {}",
                generated(*g),
                register(r),
                system_text(*name)
            );
        }
        Declaration::InputPs {
            register: r,
            interpolation,
        } => {
            put!(
                out,
                "dcl_input_ps {} {}",
                interpolation_text(*interpolation),
                register(r)
            );
        }
        Declaration::InputPsSystem {
            register: r,
            name,
            generated: true,
            ..
        } => {
            put!(
                out,
                "dcl_input_ps_sgv {}, {}",
                register(r),
                system_text(*name)
            );
        }
        Declaration::InputPsSystem {
            register: r,
            interpolation,
            name,
            generated: false,
        } => {
            let interpolation = interpolation_text(*interpolation);
            put!(
                out,
                "dcl_input_ps_siv {interpolation} {}, {}",
                register(r),
                system_text(*name)
            );
        }
        Declaration::Output { register: r } => {
            put!(out, "dcl_output {}", register(r));
        }
        Declaration::OutputSystem {
            register: r,
            name,
            generated: g,
        } => {
            put!(
                out,
                "dcl_output_{} {}, {}",
                generated(*g),
                register(r),
                system_text(*name)
            );
        }
        Declaration::Temps { count } => {
            put!(out, "dcl_temps {count}");
        }
        Declaration::IndexableTemp {
            register,
            count,
            components,
        } => {
            put!(out, "dcl_indexableTemp x{register}[{count}], {components}");
        }
        Declaration::GlobalFlags(flags) => {
            put!(out, "dcl_globalFlags{}", flags_text(*flags));
        }
        Declaration::ImmediateConstantBuffer(rows) => {
            out.push_str("dcl_immediateConstantBuffer { ");
            for (n, row) in rows.iter().enumerate() {
                if n != 0 {
                    out.push_str(",\n                              ");
                }
                out.push_str("{ ");
                for (n, &bits) in row.iter().enumerate() {
                    out.push_str(if n != 0 { ", " } else { "" });
                    // Unlike an operand, a row never shows the sign bit alone as -0.0.
                    if bits == 0x8000_0000 {
                        out.push_str("0x80000000");
                    } else {
                        number_text(out, bits, Numbers::Guess);
                    }
                }
                out.push('}');
            }
            out.push_str(" }");
        }
        Declaration::GsInputPrimitive(primitive) => {
            out.push_str("dcl_inputprimitive ");
            match primitive {
                Primitive::Undefined => out.push_str("undefined "),
                Primitive::Point => out.push_str("point "),
                Primitive::Line => out.push_str("line "),
                Primitive::Triangle => out.push_str("triangle "),
                Primitive::LineAdjacency => out.push_str("lineadj "),
                Primitive::TriangleAdjacency => out.push_str("triangleadj "),
                Primitive::Patch(points) => {
                    put!(out, "patch{points} ");
                }
            }
        }
        Declaration::GsOutputTopology(topology) => {
            let name = match topology {
                PrimitiveTopology::Undefined => "undefined",
                PrimitiveTopology::PointList => "pointlist",
                PrimitiveTopology::LineStrip => "linestrip",
                PrimitiveTopology::TriangleStrip => "trianglestrip",
                // A geometry shader can't write the others.
                _ => "???",
            };
            put!(out, "dcl_outputtopology {name} ");
        }
        Declaration::MaxOutputVertexCount(count) => {
            put!(out, "dcl_maxout {count}");
        }
        Declaration::GsInstanceCount(count) => {
            put!(out, "dcl_gsinstances {count}");
        }
        Declaration::Stream { register } => {
            put!(out, "dcl_stream m{register}");
        }
        Declaration::FunctionBody { id } => {
            put!(out, "dcl_function_body fb{id}");
        }
        Declaration::FunctionTable { id, bodies } => {
            put!(
                out,
                "dcl_function_table ft{id} = {}",
                list_text("fb", bodies)
            );
        }
        Declaration::Interface {
            id,
            dynamic,
            functions,
            array,
            tables,
        } => {
            let dynamic = if *dynamic { "_dynamicindexed" } else { "" };
            put!(
                out,
                "dcl_interface{dynamic} fp{id}[{array}][{functions}] = {}",
                list_text("ft", tables)
            );
        }
        Declaration::InputControlPointCount(count) => {
            put!(out, "dcl_input_control_point_count {count}");
        }
        Declaration::OutputControlPointCount(count) => {
            put!(out, "dcl_output_control_point_count {count}");
        }
        Declaration::TessellatorDomain(domain) => {
            let name = match domain {
                TessellatorDomain::Undefined => "???",
                TessellatorDomain::Isoline => "domain_isoline",
                TessellatorDomain::Tri => "domain_tri",
                TessellatorDomain::Quad => "domain_quad",
            };
            put!(out, "dcl_tessellator_domain {name}");
        }
        Declaration::TessellatorPartitioning(partitioning) => {
            let name = match partitioning {
                TessellatorPartitioning::Undefined => "???",
                TessellatorPartitioning::Integer => "partitioning_integer",
                TessellatorPartitioning::Pow2 => "partitioning_pow2",
                TessellatorPartitioning::FractionalOdd => "partitioning_fractional_odd",
                TessellatorPartitioning::FractionalEven => "partitioning_fractional_even",
            };
            put!(out, "dcl_tessellator_partitioning {name}");
        }
        Declaration::TessellatorOutputPrimitive(primitive) => {
            let name = match primitive {
                TessellatorOutputPrimitive::Undefined => "",
                TessellatorOutputPrimitive::Point => " output_point",
                TessellatorOutputPrimitive::Line => " output_line",
                TessellatorOutputPrimitive::TriangleCw => " output_triangle_cw",
                TessellatorOutputPrimitive::TriangleCcw => " output_triangle_ccw",
            };
            put!(out, "dcl_tessellator_output_primitive{name}");
        }
        Declaration::MaxTessFactor(factor) => {
            out.push_str("dcl_hs_max_tessfactor l(");
            float_text(out, f64::from(*factor));
            out.push(')');
        }
        Declaration::ForkInstanceCount(count) => {
            put!(out, "dcl_hs_fork_phase_instance_count {count}");
        }
        Declaration::JoinInstanceCount(count) => {
            put!(out, "dcl_hs_join_phase_instance_count {count}");
        }
        Declaration::ThreadGroup([x, y, z]) => {
            put!(out, "dcl_thread_group {x}, {y}, {z}");
        }
        Declaration::UavTyped {
            binding,
            dimension,
            returns,
            globally_coherent,
        } => {
            let (dimension, coherent) = (dimension_text(*dimension), glc(*globally_coherent));
            let binding = slots("u", binding);
            put!(
                out,
                "dcl_uav_typed_{dimension}{coherent} {} {binding}",
                returns_text(*returns)
            );
        }
        Declaration::UavRaw {
            binding,
            globally_coherent,
        } => {
            put!(
                out,
                "dcl_uav_raw{} {}",
                glc(*globally_coherent),
                slots("u", binding)
            );
        }
        Declaration::UavStructured {
            binding,
            stride,
            globally_coherent,
            counter,
        } => {
            let (coherent, counter) = (glc(*globally_coherent), if *counter { "_opc" } else { "" });
            put!(
                out,
                "dcl_uav_structured{coherent}{counter} {}, {stride}",
                slots("u", binding)
            );
        }
        Declaration::ThreadGroupRaw { register, bytes } => {
            put!(out, "dcl_tgsm_raw g{register}, {bytes}");
        }
        Declaration::ThreadGroupStructured {
            register,
            stride,
            count,
        } => {
            put!(out, "dcl_tgsm_structured g{register}, {stride}, {count}");
        }
    }
    if model_5_1 && let Some(Binding { space, .. }) = binding(declaration) {
        put!(out, ", space={space}");
    }
}

fn binding(declaration: &Declaration) -> Option<&Binding> {
    match declaration {
        Declaration::Resource { binding, .. }
        | Declaration::ResourceRaw { binding }
        | Declaration::ResourceStructured { binding, .. }
        | Declaration::ConstantBuffer { binding, .. }
        | Declaration::Sampler { binding, .. }
        | Declaration::UavTyped { binding, .. }
        | Declaration::UavRaw { binding, .. }
        | Declaration::UavStructured { binding, .. } => Some(binding),
        _ => None,
    }
}

fn message_text(out: &mut String, message: &Message, model_5_1: bool) {
    let name = match message.kind {
        MessageKind::Printf => "printf",
        MessageKind::Errorf => "errorf",
        MessageKind::Message | MessageKind::Error => "<unknown>",
    };
    put!(out, "{name} \"");
    for c in message.text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            ' '..='~' => out.push(c),
            _ => out.push('.'),
        }
    }
    out.push('"');
    for operand in &message.operands {
        out.push_str(", ");
        operand_text(out, operand, Numbers::Guess, model_5_1);
    }
}
