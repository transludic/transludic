//! What the tests share: a decoded shader in the words of Microsoft's two answers, so that the recorded
//! files can be compared line by line.
#![allow(dead_code)]

use std::fmt::Write;
use std::path::{Path, PathBuf};

use dxbc::enums::Stage;
use dxbc::program::Declaration;
use dxbc::rdef::Resources;
use dxbc::signature::Element;
use dxbc::stat::Stat;
use dxbc::text::disassemble;
use dxbc::{Container, Shader};

pub fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

/// The files with this ending in `dir`, sorted.
pub fn files(dir: &Path, ending: &str) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let mut files: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
    files.retain(|file| file.extension().is_some_and(|e| e == ending));
    files.sort();
    files
}

/// Text of any encoding, each byte as one character.
pub fn read_text(file: &Path) -> String {
    let bytes = std::fs::read(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// D3DDisassemble's lines without what isn't the program: comment lines, and for a shader with debug
/// information the source lines, the blank ones before them and the comment behind an instruction.
pub fn program_lines(text: &str) -> Vec<&str> {
    // A compiler for the feature levels 9 prints a program of model 2 first, indented, from chunk Aon9.
    let version = |line: &&str| {
        let mut parts = line.split('_');
        parts.next().is_some_and(|stage| stage.len() == 2)
            && matches!(parts.next(), Some("4" | "5"))
    };
    text.lines()
        .skip_while(|line| !version(line))
        .filter(|line| !line.starts_with("//") && !line.starts_with("#line") && !line.is_empty())
        .map(|line| line.split("  // main<").next().unwrap())
        .collect()
}

/// D3D11_SHADER_DESC's fields that no word of STAT could be tied to: zero in every recording.
pub const NOT_COMPARED: [&str; 5] = [
    "desc MacroInstructionCount 0",
    "desc cBarrierInstructions 0",
    "desc cInterlockedInstructions 0",
    "desc cTextureStoreInstructions 0",
    "desc Bitwise 0",
];

/// The shader as tests/probe/d3dcompiler.c writes what D3DReflect says.
pub fn reflection(shader: &Shader) -> String {
    let mut out = String::new();
    let program = shader.program.as_ref().unwrap();
    let resources = shader.resources.as_ref().unwrap();
    let stats = shader.stats.as_ref().unwrap();
    writeln!(out, "creator {}", resources.creator).unwrap();
    let version =
        (program.stage as u32) << 16 | u32::from(program.major) << 4 | u32::from(program.minor);
    let mut desc = |name: &str, value: u32| writeln!(out, "desc {name} {value}").unwrap();
    desc("Version", version);
    desc("Flags", resources.flags);
    desc("ConstantBuffers", resources.buffers.len() as u32);
    desc("BoundResources", resources.bindings.len() as u32);
    desc("InputParameters", shader.inputs.len() as u32);
    desc("OutputParameters", shader.outputs.len() as u32);
    desc(
        "PatchConstantParameters",
        shader.patch_constants.len() as u32,
    );
    for (name, stat) in [
        ("InstructionCount", Stat::InstructionCount),
        ("TempRegisterCount", Stat::TempRegisterCount),
        ("TempArrayCount", Stat::TempArrayCount),
        ("DefCount", Stat::DefCount),
        ("DclCount", Stat::DclCount),
        ("TextureNormalInstructions", Stat::TextureNormalInstructions),
        ("TextureLoadInstructions", Stat::TextureLoadInstructions),
        ("TextureCompInstructions", Stat::TextureCompInstructions),
        ("TextureBiasInstructions", Stat::TextureBiasInstructions),
        (
            "TextureGradientInstructions",
            Stat::TextureGradientInstructions,
        ),
        ("FloatInstructionCount", Stat::FloatInstructionCount),
        ("IntInstructionCount", Stat::IntInstructionCount),
        ("UintInstructionCount", Stat::UintInstructionCount),
        ("StaticFlowControlCount", Stat::StaticFlowControlCount),
        ("DynamicFlowControlCount", Stat::DynamicFlowControlCount),
        ("ArrayInstructionCount", Stat::ArrayInstructionCount),
        ("CutInstructionCount", Stat::CutInstructionCount),
        ("EmitInstructionCount", Stat::EmitInstructionCount),
        ("GSOutputTopology", Stat::GsOutputTopology),
        ("GSMaxOutputVertexCount", Stat::GsMaxOutputVertexCount),
        ("InputPrimitive", Stat::GsInputPrimitive),
        ("cGSInstanceCount", Stat::GsInstanceCount),
        ("cControlPoints", Stat::ControlPoints),
        ("HSOutputPrimitive", Stat::HsOutputPrimitive),
        ("HSPartitioning", Stat::HsPartitioning),
        ("TessellatorDomain", Stat::TessellatorDomain),
        ("Mov", Stat::MovInstructionCount),
        ("Movc", Stat::MovcInstructionCount),
        ("Conversion", Stat::ConversionInstructionCount),
        ("GSInputPrimitive", Stat::GsInputPrimitive),
        ("SampleFrequency", Stat::SampleFrequency),
    ] {
        // D3DReflect says 0 for what a shorter chunk doesn't have.
        desc(name, stats.get(stat).unwrap_or(0));
    }
    desc("InterfaceSlots", resources.interface_slots);
    let group = program
        .declarations()
        .find_map(|declaration| match declaration {
            Declaration::ThreadGroup(size) => Some(*size),
            _ => None,
        });
    let [x, y, z] = group.unwrap_or_default();
    writeln!(out, "desc ThreadGroup {x},{y},{z}").unwrap();

    parameters(&mut out, "in", &shader.inputs, false);
    parameters(
        &mut out,
        "out",
        &shader.outputs,
        program.stage == Stage::Pixel,
    );
    parameters(&mut out, "patch", &shader.patch_constants, false);
    for b in &resources.bindings {
        let (kind, returns, dimension) = (b.kind as u32, b.return_type as u32, b.dimension as u32);
        let (name, slot, count, flags, samples) = (&b.name, b.slot, b.count, b.flags, b.samples);
        writeln!(
            out,
            "bind {name}|{kind}|{slot}|{count}|{flags}|{returns}|{dimension}|{samples}"
        )
        .unwrap();
    }
    for b in &resources.buffers {
        let (kind, variables) = (b.kind as u32, b.variables.len());
        writeln!(
            out,
            "cb {}|{kind}|{variables}|{}|{}",
            b.name, b.size, b.flags
        )
        .unwrap();
        for v in &b.variables {
            write!(out, "var {}|{}|{}|{}|", v.name, v.offset, v.size, v.flags).unwrap();
            match v.slots {
                Some(s) => {
                    write!(out, "{}|{}|", s.first_texture, s.textures).unwrap();
                    write!(out, "{}|{}|", s.first_sampler, s.samplers).unwrap();
                }
                // What D3DReflect says for models 4.0 and 4.1.
                None => out.push_str("4294967295|0|4294967295|0|"),
            }
            for byte in v.default.iter().flatten() {
                write!(out, "{byte:02x}").unwrap();
            }
            out.push('\n');
            type_lines(&mut out, resources, v.ty, "", 0, 0);
        }
    }
    out
}

fn parameters(out: &mut String, what: &str, elements: &[Element], pixel_output: bool) {
    for e in elements {
        // D3D_NAME: the chunk has 0 for a pixel shader's outputs, and D3DReflect goes by the name.
        let system = match e.name.to_ascii_lowercase().as_str() {
            "sv_target" if pixel_output => 64,
            "sv_depth" if pixel_output => 65,
            "sv_coverage" if pixel_output => 66,
            "sv_depthgreaterequal" if pixel_output => 67,
            "sv_depthlessequal" if pixel_output => 68,
            _ => e.system_value,
        };
        let (ty, name, index) = (e.component_type as u32, &e.name, e.semantic_index);
        write!(out, "{what} {name}|{index}|{}|{system}|{ty}|", e.register).unwrap();
        writeln!(out, "{}|{}|{}", e.mask, e.read_write_mask, e.stream).unwrap();
    }
}

/// Down to depth 16, as the probe does.
fn type_lines(out: &mut String, all: &Resources, ty: usize, member: &str, offset: u32, depth: u32) {
    if depth > 16 {
        return;
    }
    let t = &all.types[ty];
    let name = |index: usize| all.types[index].name.as_deref().unwrap_or("");
    let (class, base) = (t.class as u32, t.base as u32);
    write!(
        out,
        "type {depth}|{member}|{class}|{base}|{}|{}|",
        t.rows, t.columns
    )
    .unwrap();
    writeln!(
        out,
        "{}|{}|{offset}|{}",
        t.elements,
        t.members.len(),
        name(ty)
    )
    .unwrap();
    if let Some(sub) = t.sub_type {
        writeln!(out, "sub {depth}|{}", name(sub)).unwrap();
    }
    if let Some(base) = t.base_class {
        writeln!(out, "base {depth}|{}", name(base)).unwrap();
    }
    for &interface in &t.interfaces {
        writeln!(out, "interface {depth}|{}", name(interface)).unwrap();
    }
    for m in &t.members {
        type_lines(out, all, m.ty, &m.name, m.offset, depth + 1);
    }
}

/// What differs between our reading of a container and Microsoft's, in words; empty when nothing does.
pub fn differences(shader: &Shader, text: &str, reflected: &str) -> Vec<String> {
    let mut out = Vec::new();
    let ours = disassemble(shader.program.as_ref().unwrap());
    let ours: Vec<&str> = ours.lines().collect();
    compare(&mut out, "text", &ours, &program_lines(text));
    let ours = reflection(shader);
    let ours: Vec<&str> = ours.lines().collect();
    let theirs: Vec<&str> = reflected
        .lines()
        .filter(|line| !NOT_COMPARED.contains(line))
        .collect();
    compare(&mut out, "reflection", &ours, &theirs);
    out
}

fn compare(out: &mut Vec<String>, what: &str, ours: &[&str], theirs: &[&str]) {
    if ours.len() != theirs.len() {
        out.push(format!(
            "{what}: {} lines, Microsoft has {}",
            ours.len(),
            theirs.len()
        ));
    }
    let pair = ours.iter().zip(theirs).find(|(a, b)| a != b);
    out.extend(pair.map(|(a, b)| format!("{what}: ours {a:?}, Microsoft's {b:?}")));
}

/// Decodes without looking at the checksum.
pub fn decode_unverified(data: &[u8]) -> dxbc::Result<Shader<'_>> {
    Shader::from_container(&Container::parse_unverified(data)?)
}
