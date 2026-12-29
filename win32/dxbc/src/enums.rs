//! The numbered values of the token format, with the header's numbers (d3d11TokenizedProgramFormat.hpp).

/// Enums whose variants carry the header's number, with a checked way back from it.
macro_rules! numbered {
    ($($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = $number:literal),* $(,)? })*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($(#[$vdoc])* $variant = $number),* }
        impl $name {
            pub fn from_number(number: u32) -> Option<Self> {
                match number { $($number => Some($name::$variant),)* _ => None }
            }
        }
    )*};
}
pub(crate) use numbered;

numbered! {
    /// D3D10_SB_TOKENIZED_PROGRAM_TYPE.
    Stage { Pixel = 0, Vertex = 1, Geometry = 2, Hull = 3, Domain = 4, Compute = 5 }

    /// D3D10_SB_RESOURCE_DIMENSION.
    ResourceDimension {
        Unknown = 0, Buffer = 1, Texture1D = 2, Texture2D = 3, Texture2DMS = 4, Texture3D = 5,
        TextureCube = 6, Texture1DArray = 7, Texture2DArray = 8, Texture2DMSArray = 9,
        TextureCubeArray = 10, RawBuffer = 11, StructuredBuffer = 12,
    }

    /// D3D10_SB_RESOURCE_RETURN_TYPE: what a typed resource gives for one component.
    ReturnType {
        Unorm = 1, Snorm = 2, Sint = 3, Uint = 4, Float = 5, Mixed = 6, Double = 7, Continued = 8,
        Unused = 9,
    }

    /// D3D10_SB_SAMPLER_MODE.
    SamplerMode { Default = 0, Comparison = 1, Mono = 2 }

    /// D3D10_SB_INTERPOLATION_MODE.
    Interpolation {
        Undefined = 0, Constant = 1, Linear = 2, LinearCentroid = 3, LinearNoPerspective = 4,
        LinearNoPerspectiveCentroid = 5, LinearSample = 6, LinearNoPerspectiveSample = 7,
    }

    /// D3D10_SB_PRIMITIVE_TOPOLOGY: what a geometry shader writes.
    PrimitiveTopology {
        Undefined = 0, PointList = 1, LineList = 2, LineStrip = 3, TriangleList = 4, TriangleStrip = 5,
        LineListAdjacency = 10, LineStripAdjacency = 11, TriangleListAdjacency = 12,
        TriangleStripAdjacency = 13,
    }

    /// D3D10_SB_NAME: the system value a register holds.
    SystemName {
        Undefined = 0, Position = 1, ClipDistance = 2, CullDistance = 3, RenderTargetArrayIndex = 4,
        ViewportArrayIndex = 5, VertexId = 6, PrimitiveId = 7, InstanceId = 8, IsFrontFace = 9,
        SampleIndex = 10, FinalQuadUEq0EdgeTessFactor = 11, FinalQuadVEq0EdgeTessFactor = 12,
        FinalQuadUEq1EdgeTessFactor = 13, FinalQuadVEq1EdgeTessFactor = 14,
        FinalQuadUInsideTessFactor = 15, FinalQuadVInsideTessFactor = 16,
        FinalTriUEq0EdgeTessFactor = 17, FinalTriVEq0EdgeTessFactor = 18,
        FinalTriWEq0EdgeTessFactor = 19, FinalTriInsideTessFactor = 20,
        FinalLineDetailTessFactor = 21, FinalLineDensityTessFactor = 22,
    }

    /// D3D11_SB_TESSELLATOR_DOMAIN.
    TessellatorDomain { Undefined = 0, Isoline = 1, Tri = 2, Quad = 3 }

    /// D3D11_SB_TESSELLATOR_PARTITIONING.
    TessellatorPartitioning { Undefined = 0, Integer = 1, Pow2 = 2, FractionalOdd = 3, FractionalEven = 4 }

    /// D3D11_SB_TESSELLATOR_OUTPUT_PRIMITIVE.
    TessellatorOutputPrimitive { Undefined = 0, Point = 1, Line = 2, TriangleCw = 3, TriangleCcw = 4 }

    /// D3D10_SB_RESINFO_INSTRUCTION_RETURN_TYPE; sampleinfo has the first and the last in the same place
    /// (D3D10_SB_INSTRUCTION_RETURN_TYPE, whose uint is 1).
    InfoReturnType { Float = 0, ReciprocalFloat = 1, Uint = 2 }

    /// D3D11_SB_OPERAND_MIN_PRECISION.
    MinPrecision { Default = 0, Float16 = 1, Float2_8 = 2, Sint16 = 4, Uint16 = 5 }

    /// D3D10_SB_OPERAND_MODIFIER.
    Modifier { None = 0, Neg = 1, Abs = 2, AbsNeg = 3 }

    /// D3D10_SB_OPERAND_TYPE: the register file an operand names.
    RegisterFile {
        Temp = 0, Input = 1, Output = 2, IndexableTemp = 3, Immediate32 = 4, Immediate64 = 5, Sampler = 6,
        Resource = 7, ConstantBuffer = 8, ImmediateConstantBuffer = 9, Label = 10, InputPrimitiveId = 11,
        OutputDepth = 12, Null = 13, Rasterizer = 14, OutputCoverageMask = 15, Stream = 16,
        FunctionBody = 17, FunctionTable = 18, Interface = 19, FunctionInput = 20, FunctionOutput = 21,
        OutputControlPointId = 22, InputForkInstanceId = 23, InputJoinInstanceId = 24,
        InputControlPoint = 25, OutputControlPoint = 26, InputPatchConstant = 27, InputDomainPoint = 28,
        ThisPointer = 29, UnorderedAccessView = 30, ThreadGroupSharedMemory = 31, InputThreadId = 32,
        InputThreadGroupId = 33, InputThreadIdInGroup = 34, InputCoverageMask = 35,
        InputThreadIdInGroupFlattened = 36, InputGsInstanceId = 37, OutputDepthGreaterEqual = 38,
        OutputDepthLessEqual = 39, CycleCounter = 40,
    }
}

/// D3D10_SB_PRIMITIVE: what a geometry shader reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primitive {
    Undefined,
    Point,
    Line,
    Triangle,
    LineAdjacency,
    TriangleAdjacency,
    /// A patch of 1 to 32 control points.
    Patch(u32),
}

impl Primitive {
    pub fn from_number(number: u32) -> Option<Self> {
        Some(match number {
            0 => Primitive::Undefined,
            1 => Primitive::Point,
            2 => Primitive::Line,
            3 => Primitive::Triangle,
            6 => Primitive::LineAdjacency,
            7 => Primitive::TriangleAdjacency,
            8..=39 => Primitive::Patch(number.saturating_sub(7)),
            _ => return None,
        })
    }
}
