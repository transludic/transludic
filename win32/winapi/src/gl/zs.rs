//! Depth and stencil readback (GL_DEPTH_COMPONENT, GL_STENCIL_INDEX) and masked glClear on
//! the compatibility WebGPU front (A4-15).
//!
//! WebGPU cannot copy/read depth-stencil textures directly into RGBA readback buffers, so:
//! - Depth readback binds a depth-only view of the depth-stencil target as `texture_depth_2d`
//!   and encodes each pixel's 24-bit depth into RGB8 of a scratch `rgba8unorm` render target.
//! - Stencil readback attaches the depth-stencil target alongside the scratch `rgba8unorm`
//!   target and runs 8 fullscreen passes (one per bit, GL_EQUAL with mask = ref = 1 << b and
//!   additive ONE/ONE blending), recovering the exact 8-bit stencil in the red channel.
//! - Partial color/stencil masked `glClear` draws a fullscreen triangle with the requested
//!   color write mask, depth write, and stencil REPLACE + write mask.
//!
//! All WGSL shaders are strictly WebGPU-portable (native and wasm32).

use super::{Front, PipeKey, bits4, tex_json};
use crate::webgpu::neutral::*;
use crate::webgpu::rec::{H, Kind as K, Op, json_str};

pub const FULLSCREEN_VS: &str = "
@vertex
fn main(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((vid & 1u) << 2u), f32((vid & 2u) << 1u)) - 1.0;
    return vec4f(p, 0.0, 1.0);
}
";

pub const DEPTH_READ_FS: &str = "
@group(1) @binding(0) var T0: texture_2d<f32>;
@group(1) @binding(1) var S0: sampler;
@fragment
fn main(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let uv = p.xy / vec2f(textureDimensions(T0));
    let d = textureSampleLevel(T0, S0, uv, 0.0).r;
    let n = u32(round(clamp(d, 0.0, 1.0) * 16777215.0));
    return vec4f(f32(n >> 16u), f32((n >> 8u) & 255u), f32(n & 255u), 0.0) / 255.0;
}
";

pub const CLEAR_VS: &str = "
@group(0) @binding(0) var<storage, read> D: array<vec4f>;
@group(0) @binding(1) var<storage, read> HD: array<vec4u>;
struct Out {
    @builtin(position) pos: vec4f,
    @location(0) @interpolate(flat) did: u32,
};
@vertex
fn main(@builtin(instance_index) iid: u32, @builtin(vertex_index) vid: u32) -> Out {
    let p = vec2f(f32((vid & 1u) << 2u), f32((vid & 2u) << 1u)) - 1.0;
    let vb = HD[iid].x;
    var o: Out;
    o.pos = vec4f(p, D[vb].x, 1.0);
    o.did = iid;
    return o;
}
";

pub const CLEAR_FS: &str = "
@group(0) @binding(0) var<storage, read> D: array<vec4f>;
@group(0) @binding(1) var<storage, read> HD: array<vec4u>;
struct In {
    @location(0) @interpolate(flat) did: u32,
};
@fragment
fn main(vin: In) -> @location(0) vec4f {
    let pb = HD[vin.did].y;
    return D[pb];
}
";

pub fn stencil_bit_fs(bit: u32) -> String {
    let val = (1u32 << bit) as f32 / 255.0;
    format!(
        "@fragment\nfn main() -> @location(0) vec4f {{\n    return vec4f({val:.9}, 0.0, 0.0, 1.0);\n}}\n"
    )
}

/// Cached GPU resources for depth/stencil readback and masked clears.
pub(super) struct ZsResources {
    scratch: Option<(u32, u32, H, H)>,
    depth_view: Option<(H, H, H)>, // (depth_tex, depth_only_view, bind_group)
    fs_vs: H,
    depth_bgl: H,
    depth_layout: H,
    depth_fs: H,
    depth_pipe: H,
    depth_samp: H,
    stencil_layout: H,
    stencil_fs: [H; 8],
    stencil_pipes: [H; 8],
    clear_vs: H,
    clear_fs: H,
}

impl ZsResources {
    pub fn destroy(self, core: &mut Core) {
        let mut gone = vec![
            self.depth_pipe,
            self.depth_samp,
            self.depth_fs,
            self.depth_layout,
            self.depth_bgl,
            self.stencil_layout,
            self.clear_vs,
            self.clear_fs,
            self.fs_vs,
        ];
        gone.extend(self.stencil_pipes);
        gone.extend(self.stencil_fs);
        if let Some((_, _, t, v)) = self.scratch {
            gone.extend([v, t]);
        }
        if let Some((_, v, bg)) = self.depth_view {
            gone.extend([bg, v]);
        }
        for h in gone {
            if h != 0 {
                core.emit(Op::Destroy, &[h]);
            }
        }
    }

    pub fn drop_targets(&mut self, core: &mut Core) {
        if let Some((_, _, t, v)) = self.scratch.take() {
            core.emit(Op::Destroy, &[v]);
            core.emit(Op::Destroy, &[t]);
        }
        if let Some((_, v, bg)) = self.depth_view.take() {
            core.emit(Op::Destroy, &[bg]);
            core.emit(Op::Destroy, &[v]);
        }
    }
}

impl Front {
    fn ensure_zs(&mut self) {
        if self.zs.is_some() {
            return;
        }
        let rec = &mut self.core.rec;
        let fs_vs = rec.create(
            K::Shader,
            &format!(
                r#"{{"label":"gl zs vs","code":{}}}"#,
                json_str(FULLSCREEN_VS)
            ),
        );
        let depth_bgl = rec.create(
            K::BindGroupLayout,
            &format!(
                r#"{{"label":"gl depth read bgl","entries":[[0,"texture",{STAGE_FRAGMENT},"2d","unfilterable-float"],[1,"sampler",{STAGE_FRAGMENT},"non-filtering"]]}}"#
            ),
        );
        let depth_samp = rec.create(
            K::Sampler,
            r#"{"mag":"nearest","min":"nearest","mip":"nearest","u":"clamp-to-edge","v":"clamp-to-edge","w":"clamp-to-edge","lodMin":0,"lodMax":0,"aniso":1}"#,
        );
        let bgl0 = self.core.bgl0;
        let depth_layout = rec.create(
            K::PipelineLayout,
            &format!(r#"{{"groups":[{bgl0},{depth_bgl}]}}"#),
        );
        let depth_fs = rec.create(
            K::Shader,
            &format!(
                r#"{{"label":"gl depth read fs","code":{}}}"#,
                json_str(DEPTH_READ_FS)
            ),
        );
        let depth_pipe = rec.create(
            K::Pipeline,
            &format!(
                r#"{{"layout":{depth_layout},"vs":{fs_vs},"fs":{depth_fs},"buffers":[],"topology":"triangle-list","cull":"none","depth":null,"targets":[{{"format":"rgba8unorm","blend":null,"mask":15}}]}}"#
            ),
        );
        let stencil_layout = rec.create(K::PipelineLayout, &format!(r#"{{"groups":[{bgl0}]}}"#));
        let mut stencil_fs = [0u32; 8];
        let mut stencil_pipes = [0u32; 8];
        for b in 0..8u32 {
            let src = stencil_bit_fs(b);
            let fs = rec.create(
                K::Shader,
                &format!(
                    r#"{{"label":"gl stencil bit {b}","code":{}}}"#,
                    json_str(&src)
                ),
            );
            let mask = 1u32 << b;
            let pipe = rec.create(
                K::Pipeline,
                &format!(
                    r#"{{"layout":{stencil_layout},"vs":{fs_vs},"fs":{fs},"buffers":[],"topology":"triangle-list","cull":"none","depth":{{"format":"depth24plus-stencil8","write":false,"compare":"always","bias":0,"slope":0,"front":["equal","keep","keep","keep"],"back":["equal","keep","keep","keep"],"rmask":{mask},"wmask":0}},"targets":[{{"format":"rgba8unorm","blend":["add","one","one","add","one","one"],"mask":15}}]}}"#
                ),
            );
            if let Some(slot) = stencil_fs.get_mut(b as usize) {
                *slot = fs;
            }
            if let Some(slot) = stencil_pipes.get_mut(b as usize) {
                *slot = pipe;
            }
        }
        let clear_vs = rec.create(
            K::Shader,
            &format!(r#"{{"label":"gl clear vs","code":{}}}"#, json_str(CLEAR_VS)),
        );
        let clear_fs = rec.create(
            K::Shader,
            &format!(r#"{{"label":"gl clear fs","code":{}}}"#, json_str(CLEAR_FS)),
        );
        self.zs = Some(ZsResources {
            scratch: None,
            depth_view: None,
            fs_vs,
            depth_bgl,
            depth_layout,
            depth_fs,
            depth_pipe,
            depth_samp,
            stencil_layout,
            stencil_fs,
            stencil_pipes,
            clear_vs,
            clear_fs,
        });
    }

    fn ensure_zs_scratch(&mut self) -> (H, H) {
        self.ensure_zs();
        let (w, h) = (self.w, self.h);
        let need = match self.zs.as_ref().and_then(|z| z.scratch) {
            Some((sw, sh, t, v)) if sw == w && sh == h => return (t, v),
            old => old,
        };
        if let Some((_, _, t, v)) = need {
            self.core.emit(Op::Destroy, &[v]);
            self.core.emit(Op::Destroy, &[t]);
        }
        let usage = TEX_USAGE_RENDER | TEX_USAGE_COPY_SRC;
        let t = self.core.rec.create(
            K::Texture,
            &tex_json(w, h, 1, 1, "rgba8unorm", usage, "gl zs readback"),
        );
        let v = self.core.rec.create(
            K::View,
            &format!(r#"{{"tex":{t},"dim":"2d","mip":0,"mips":1,"layer":0,"layers":1}}"#),
        );
        if let Some(z) = self.zs.as_mut() {
            z.scratch = Some((w, h, t, v));
        }
        (t, v)
    }

    /// Read back `(0, 0, read_w, read_h)` of the depth buffer as 24-bit depth encoded in RGB8
    /// (red high byte, green middle, blue low; rows from GL bottom).
    pub fn read_depth_rect(&mut self, read_w: u32, read_h: u32) -> Vec<u8> {
        let (rw, rh) = (read_w.min(self.w).max(1), read_h.min(self.h).max(1));
        let (scratch_tex, scratch_view) = self.ensure_zs_scratch();
        let depth_tex = self.depth.0;
        let Some((depth_bgl, depth_pipe, depth_samp, existing_dv)) = self
            .zs
            .as_ref()
            .map(|z| (z.depth_bgl, z.depth_pipe, z.depth_samp, z.depth_view))
        else {
            return Vec::new();
        };
        let depth_bg = match existing_dv {
            Some((dt, _, bg)) if dt == depth_tex => bg,
            old => {
                if let Some((_, v, bg)) = old {
                    self.core.emit(Op::Destroy, &[bg]);
                    self.core.emit(Op::Destroy, &[v]);
                }
                let dv = self.core.rec.create(
                    K::View,
                    &format!(
                        r#"{{"tex":{depth_tex},"dim":"2d","mip":0,"mips":1,"layer":0,"layers":1,"aspect":"depth-only"}}"#
                    ),
                );
                let bg = self.core.rec.create(
                    K::BindGroup,
                    &format!(r#"{{"layout":{depth_bgl},"entries":[[0,{dv}],[1,{depth_samp}]]}}"#),
                );
                if let Some(z) = self.zs.as_mut() {
                    z.depth_view = Some((depth_tex, dv, bg));
                }
                bg
            }
        };

        self.core.submit();
        self.core
            .emit(Op::Targets, &[self.w, self.h, scratch_view, 0, 0, 0, 0]);
        let vp = [
            0.0f32.to_bits(),
            0.0f32.to_bits(),
            (self.w as f32).to_bits(),
            (self.h as f32).to_bits(),
            0.0f32.to_bits(),
            1.0f32.to_bits(),
        ];
        self.core.emit(Op::Viewport, &vp);
        self.core.emit(Op::Scissor, &[0, 0, rw, rh]);
        self.core.emit(Op::SetPipeline, &[depth_pipe]);
        self.core.emit(Op::SetBindGroup, &[1, depth_bg]);
        self.core.draw_now(false, 3, 0, 0, 0);
        self.core.cur.targets = None;
        self.core.cur.pipeline = 0;
        self.core.cur.bg1 = 0;
        self.core.cur.viewport = None;
        self.core.cur.scissor = None;

        let mut px = vec![0u8; (rw as usize).saturating_mul(rh as usize).saturating_mul(4)];
        self.core.submit();
        let ptr = self.core.rec.read_ptr(px.as_mut_ptr());
        self.core
            .emit(Op::ReadTexture, &[scratch_tex, 0, 0, rw, rh, 4, ptr]);
        self.core.flush_run();
        self.core.rec.sync();
        px
    }

    /// Read back `(0, 0, read_w, read_h)` of the stencil buffer as RGBA8 (exact 8-bit stencil
    /// in the red channel; rows from GL bottom).
    pub fn read_stencil_rect(&mut self, read_w: u32, read_h: u32) -> Vec<u8> {
        let (rw, rh) = (read_w.min(self.w).max(1), read_h.min(self.h).max(1));
        let (scratch_tex, scratch_view) = self.ensure_zs_scratch();
        let Some(pipes) = self.zs.as_ref().map(|z| z.stencil_pipes) else {
            return Vec::new();
        };

        self.core.submit();
        self.core.emit(
            Op::Targets,
            &[self.w, self.h, scratch_view, 0, 0, 0, self.depth.1],
        );
        self.core
            .emit(Op::Clear, &[1, 0, 0, 0, 0, 1.0f32.to_bits(), 0, 0, 0, 0, 0]);
        let vp = [
            0.0f32.to_bits(),
            0.0f32.to_bits(),
            (self.w as f32).to_bits(),
            (self.h as f32).to_bits(),
            0.0f32.to_bits(),
            1.0f32.to_bits(),
        ];
        self.core.emit(Op::Viewport, &vp);
        self.core.emit(Op::Scissor, &[0, 0, rw, rh]);
        for (b, &pipe) in pipes.iter().enumerate() {
            self.core.emit(Op::SetPipeline, &[pipe]);
            self.core.emit(Op::StencilRef, &[1u32 << b]);
            self.core.draw_now(false, 3, 0, 0, 0);
        }
        self.core.cur.targets = None;
        self.core.cur.pipeline = 0;
        self.core.cur.stencil_ref = None;
        self.core.cur.viewport = None;
        self.core.cur.scissor = None;

        let mut px = vec![0u8; (rw as usize).saturating_mul(rh as usize).saturating_mul(4)];
        self.core.submit();
        let ptr = self.core.rec.read_ptr(px.as_mut_ptr());
        self.core
            .emit(Op::ReadTexture, &[scratch_tex, 0, 0, rw, rh, 4, ptr]);
        self.core.flush_run();
        self.core.rec.sync();
        px
    }

    /// Masked `glClear` implemented as a fullscreen triangle so partial `glColorMask` or
    /// `glStencilMask` masks are honored exactly (GL 1.1 spec 4.2.3).
    pub(super) fn masked_clear(
        &mut self,
        clear_color: bool,
        clear_depth: bool,
        clear_stencil: bool,
        color_mask: u8,
        stencil_mask: u32,
        scissor: [u32; 4],
    ) {
        self.ensure_zs();
        let Some((layout, vs, fs)) = self
            .zs
            .as_ref()
            .map(|z| (z.stencil_layout, z.clear_vs, z.clear_fs))
        else {
            return;
        };
        let stencil = clear_stencil.then_some([
            0x0207,       // GL_ALWAYS
            0x1E01,       // GL_REPLACE
            0x1E01,       // GL_REPLACE
            0x1E01,       // GL_REPLACE
            0x0207,       // GL_ALWAYS
            0x1E01,       // GL_REPLACE
            0x1E01,       // GL_REPLACE
            0x1E01,       // GL_REPLACE
            0xff,         // rmask
            stencil_mask, // wmask
        ]);
        let pk = PipeKey {
            layout,
            vs,
            fs,
            buffers: Vec::new(),
            topology: 3, // triangle-list
            strip: 0,
            cull: 0,
            depth: Some((clear_depth, 0x0207)),
            stencil,
            bias: (0, 0),
            blend: None,
            mask: if clear_color { color_mask } else { 0 },
        };
        let pipe = self.pipeline(&pk);

        self.room(64);
        self.bind_targets();
        let vp = [
            0.0f32.to_bits(),
            0.0f32.to_bits(),
            (self.w as f32).to_bits(),
            (self.h as f32).to_bits(),
            0.0f32.to_bits(),
            1.0f32.to_bits(),
        ];
        if self.core.cur.viewport != Some(vp) {
            self.core.emit(Op::Viewport, &vp);
            self.core.cur.viewport = Some(vp);
        }
        if self.core.cur.scissor != Some(scissor) {
            self.core.emit(Op::Scissor, &scissor);
            self.core.cur.scissor = Some(scissor);
        }
        if self.core.cur.pipeline != pipe {
            self.core.emit(Op::SetPipeline, &[pipe]);
            self.core.cur.pipeline = pipe;
        }
        if clear_stencil {
            let r = (self.st.clear_stencil & 0xff) as u32;
            if self.core.cur.stencil_ref != Some(r) {
                self.core.emit(Op::StencilRef, &[r]);
                self.core.cur.stencil_ref = Some(r);
            }
        }
        let vb = vec![bits4([self.st.clear_depth.clamp(0.0, 1.0), 0.0, 0.0, 0.0])];
        let pb = vec![bits4(self.st.clear_color)];
        let vbase = self.core.block(vb, true);
        let pbase = self.core.block(pb, false);
        let did = self.core.hd.len() as u32;
        self.core.hd.push([vbase, pbase, 0, 0]);
        self.draws = self.draws.saturating_add(1);
        self.core.draw_now(false, 3, 0, 0, did);
    }
}
