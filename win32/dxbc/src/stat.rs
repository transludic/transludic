//! STAT: the compiler's own counts of what is in the program.

use crate::error::{Error, Result};

/// The place of each number in the chunk. Which word is which was found by comparing the words of 413
/// containers with the fields of D3DReflect's D3D11_SHADER_DESC (named in brackets where the name differs)
/// and the answers of its methods; these are the ones whose values differed between shaders and always
/// agreed. Words 9, 22 and 34 to 36 were zero throughout, 26 and 27 match nothing D3DReflect says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Stat {
    /// Every token group of the program but declarations and custom data.
    InstructionCount = 0,
    TempRegisterCount = 1,
    DefCount = 2,
    /// Input and output declarations.
    DclCount = 3,
    FloatInstructionCount = 4,
    IntInstructionCount = 5,
    UintInstructionCount = 6,
    StaticFlowControlCount = 7,
    DynamicFlowControlCount = 8,
    TempArrayCount = 10,
    ArrayInstructionCount = 11,
    CutInstructionCount = 12,
    EmitInstructionCount = 13,
    TextureNormalInstructions = 14,
    TextureLoadInstructions = 15,
    TextureCompInstructions = 16,
    TextureBiasInstructions = 17,
    TextureGradientInstructions = 18,
    /// GetMovInstructionCount.
    MovInstructionCount = 19,
    MovcInstructionCount = 20,
    ConversionInstructionCount = 21,
    /// The token format's number of the primitive (InputPrimitive).
    GsInputPrimitive = 23,
    GsOutputTopology = 24,
    GsMaxOutputVertexCount = 25,
    /// IsSampleFrequencyShader.
    SampleFrequency = 28,
    GsInstanceCount = 29,
    ControlPoints = 30,
    HsOutputPrimitive = 31,
    HsPartitioning = 32,
    TessellatorDomain = 33,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stats {
    /// All words of the chunk: 28 from the compilers of 2008, 29 for models 4.0 and 4.1 and 37 for 5.0 from
    /// D3DCompiler_43.
    pub words: Vec<u32>,
}

impl Stats {
    /// None when the chunk is too short to have the number.
    pub fn get(&self, stat: Stat) -> Option<u32> {
        self.words.get(stat as usize).copied()
    }
}

pub(crate) fn parse(data: &[u8], base: usize) -> Result<Stats> {
    Ok(Stats {
        words: words(data, base, "a chunk of whole words")?,
    })
}

pub(crate) fn words(data: &[u8], base: usize, what: &'static str) -> Result<Vec<u32>> {
    let (words, rest) = data.as_chunks::<4>();
    if !rest.is_empty() {
        let offset = base.saturating_add(data.len().saturating_sub(rest.len()));
        return Err(Error::Truncated { offset, what });
    }
    Ok(words.iter().map(|word| u32::from_le_bytes(*word)).collect())
}
