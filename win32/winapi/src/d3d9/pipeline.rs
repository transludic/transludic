//! The fixed-function pipeline state a draw needs, as plain values derived from the device's
//! render states: depth, blending, culling, colour writes, stencil and depth bias (what a
//! WebGPU render pipeline would be keyed by), and the viewport and scissor box (dynamic state
//! there). Pure functions of `State`, in Direct3D's terms, so a backend can compare a draw's
//! key with the last one and apply only what changed (the GL backend does, backend.rs), or
//! look a pipeline up by it.

use super::State;
use super::backend::rs;

/// Depth test and writes. `func` is a D3DCMPFUNC, None when the test is off.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Depth {
    pub func: Option<u32>,
    pub write: bool,
}

/// Blending (D3DBLEND factors and D3DBLENDOP operations), for colour and alpha.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Blend {
    pub src: u32,
    pub dst: u32,
    pub src_alpha: u32,
    pub dst_alpha: u32,
    pub op: u32,
    pub op_alpha: u32,
    /// D3DRS_BLENDFACTOR (a D3DCOLOR).
    pub factor: u32,
}

/// One face's stencil test: D3DCMPFUNC and D3DSTENCILOPs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct StencilFace {
    pub func: u32,
    pub fail: u32,
    pub zfail: u32,
    pub pass: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Stencil {
    /// Direct3D's clockwise faces (its front faces), and the counterclockwise ones when
    /// two-sided stencil is on (None: the same test for both).
    pub cw: StencilFace,
    pub ccw: Option<StencilFace>,
    pub reference: u32,
    pub mask: u32,
    pub write_mask: u32,
}

/// The pipeline state of a draw.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PipelineKey {
    pub depth: Depth,
    /// None: blending off.
    pub blend: Option<Blend>,
    /// D3DCULL: 1 none, 2 clockwise, 3 counterclockwise.
    pub cull: u32,
    /// The colour write masks, four bits per render target: D3DRS_COLORWRITEENABLE (bits 0-3),
    /// then COLORWRITEENABLE1-3 (D3DPMISCCAPS_INDEPENDENTWRITEMASKS).
    pub color_mask: u16,
    /// None: the stencil test is off (or there is no depth-stencil surface).
    pub stencil: Option<Stencil>,
    /// The depth bias; None when it and its slope are 0.
    pub bias: Option<DepthBias>,
}

/// A depth bias: D3DRS_DEPTHBIAS and D3DRS_SLOPESCALEDEPTHBIAS.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DepthBias {
    /// The constant offset (float bits): in [0, 1] depth units (a d3d9 DEPTHBIAS), or, when
    /// `steps`, in the depth format's own steps (a d3d8 ZBIAS: glPolygonOffset's units), which
    /// each backend applies at its format's resolution.
    pub bias: u32,
    /// The slope factor (float bits).
    pub slope: u32,
    pub steps: bool,
}

impl DepthBias {
    /// The constant offset in steps of a depth format with `max` as its largest value
    /// (65535 for D16, 16777215 for 24 bits).
    pub fn steps_of(&self, max: f32) -> f32 {
        let b = f32::from_bits(self.bias);
        if self.steps { b } else { b * max }
    }
}

/// Where a draw lands: the viewport (x, y, width, height, and min/max z as float bits) and the
/// scissor rectangle when the scissor test is on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ViewKey {
    pub viewport: [u32; 6],
    pub scissor: Option<[i32; 4]>,
}

// provenance: wine-informed dlls/wined3d/stateblock.c wined3d_device_apply_stateblock
pub fn pipeline_key(st: &State) -> PipelineKey {
    let r = &st.render_states;
    let has_depth = st.depth_stencil != 0;
    let z_on = has_depth && r[rs::ZENABLE] != 0;
    let depth = Depth {
        func: z_on.then_some(r[rs::ZFUNC]),
        // GL writes no depth while its depth test is off (Wine: dlls/wined3d/state.c
        // state_zenable disables GL_DEPTH_TEST for D3DZB_FALSE); WebGPU would, with compare
        // "always", so ZENABLE gates the write too (issue 1054).
        write: z_on && r[rs::ZWRITEENABLE] != 0,
    };
    let blend = (r[rs::ALPHABLENDENABLE] != 0).then(|| {
        // D3DBLEND_BOTHSRCALPHA / BOTHINVSRCALPHA set both factors.
        let (src, dst) = match r[rs::SRCBLEND] {
            12 => (5, 6),
            13 => (6, 5),
            s => (s, r[rs::DESTBLEND]),
        };
        let (src_alpha, dst_alpha, op_alpha) = if r[rs::SEPARATEALPHABLENDENABLE] != 0 {
            (
                r[rs::SRCBLENDALPHA],
                r[rs::DESTBLENDALPHA],
                r[rs::BLENDOPALPHA],
            )
        } else {
            (src, dst, r[rs::BLENDOP])
        };
        Blend {
            src,
            dst,
            src_alpha,
            dst_alpha,
            op: r[rs::BLENDOP],
            op_alpha,
            factor: r[rs::BLENDFACTOR],
        }
    });
    let face = |func, fail, zfail, pass| StencilFace {
        func: r[func],
        fail: r[fail],
        zfail: r[zfail],
        pass: r[pass],
    };
    let stencil = (has_depth && r[rs::STENCILENABLE] != 0).then(|| Stencil {
        cw: face(
            rs::STENCILFUNC,
            rs::STENCILFAIL,
            rs::STENCILZFAIL,
            rs::STENCILPASS,
        ),
        ccw: (r[rs::TWOSIDEDSTENCILMODE] != 0).then(|| {
            face(
                rs::CCW_STENCILFUNC,
                rs::CCW_STENCILFAIL,
                rs::CCW_STENCILZFAIL,
                rs::CCW_STENCILPASS,
            )
        }),
        reference: r[rs::STENCILREF],
        mask: r[rs::STENCILMASK],
        write_mask: r[rs::STENCILWRITEMASK],
    });
    // A d3d8 device's DEPTHBIAS is D3DRS_ZBIAS, an integer (0-16): Wine makes the device with
    // WINED3D_LEGACY_DEPTH_BIAS and offsets by -ZBIAS depth units and -ZBIAS times the slope
    // (dlls/wined3d/ffp_gl.c state_depthbias; issue 1033: the integer was read as a float).
    // provenance: wine-informed dlls/wined3d/ffp_gl.c state_depthbias
    // The offset stays in depth steps, so a D16 target offsets by ZBIAS of its own steps, not
    // by ZBIAS 24-bit steps rounded away.
    let (bias, slope) = if st.d3d8 {
        let units = -(r.get(rs::DEPTHBIAS).copied().unwrap_or(0) as f32);
        (units.to_bits(), units.to_bits())
    } else {
        (r[rs::DEPTHBIAS], r[rs::SLOPESCALEDEPTHBIAS])
    };
    // Either may be -0.0: only a nonzero value biases.
    let nonzero = |b: u32| b & 0x7fff_ffff != 0;
    PipelineKey {
        depth,
        blend,
        cull: r[rs::CULLMODE],
        // Wine: dlls/wined3d/stateblock.c wined3d_device_apply_stateblock (desc.rt[i].writemask)
        color_mask: [
            rs::COLORWRITEENABLE,
            rs::COLORWRITEENABLE1,
            rs::COLORWRITEENABLE2,
            rs::COLORWRITEENABLE3,
        ]
        .iter()
        .enumerate()
        .fold(0u16, |m, (i, &k)| m | ((r[k] & 15) as u16) << (4 * i)),
        stencil,
        bias: (nonzero(bias) || nonzero(slope)).then_some(DepthBias {
            bias,
            slope,
            steps: st.d3d8,
        }),
    }
}

pub fn view_key(st: &State) -> ViewKey {
    ViewKey {
        viewport: st.viewport,
        scissor: (st.render_states[rs::SCISSORTESTENABLE] != 0).then_some(st.scissor),
    }
}
