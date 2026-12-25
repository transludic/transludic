// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-port dlls/wined3d/stateblock.c dlls/d3d9/stateblock.c (LGPL-2.1-or-later)
// A port of Wine's state blocks. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/wined3d/stateblock.c:
//   Copyright 2002 Raphael Junqueira
//   Copyright 2004 Jason Edmeades
//   Copyright 2005 Oliver Stieber
//   Copyright 2007 Stefan Dösinger for CodeWeavers
//   Copyright 2009 Henri Verbeet for CodeWeavers
//   Copyright 2019,2020,2022-2024 Elizabeth Figura for CodeWeavers
// Wine 12.0-rc1 dlls/d3d9/stateblock.c:
//   Copyright 2002-2003 Raphael Junqueira
//   Copyright 2002-2003 Jason Edmeades
//   Copyright 2005 Oliver Stieber
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! IDirect3DStateBlock9: the states a block holds, their values, Capture and Apply, and the
//! device's recording mode (BeginStateBlock/EndStateBlock). A port of Wine's
//! dlls/wined3d/stateblock.c (struct wined3d_saved_states, stateblock_savedstates_set_*,
//! wined3d_stateblock_capture/_apply, wined3d_state_record_lights) and dlls/d3d9/stateblock.c,
//! over this device's State (mod.rs) instead of a wined3d_stateblock_state.
//!
//! - A block has `Saved`: which states it holds (Wine: `changed`), and `Values`: their values.
//!   D3DSBT_ALL / PIXELSTATE / VERTEXSTATE fill `Saved` from Wine's lists and capture the device
//!   at once; a recorded block (BeginStateBlock) holds what was set while recording, with the
//!   values set.
//! - Capture copies the device's values of the states held into the block; Apply sets them on the
//!   device.
//! - A block holds a reference on every object it holds (textures, buffers, shaders, the vertex
//!   declaration), as wined3d's does, and one on the device (dlls/d3d9/stateblock.c
//!   stateblock_init). Callers take the (old, new) pairs `Refs` collects and `rebind` them with
//!   the state unlocked.
//! - Left out: stream source frequencies (Wine's blocks hold them: changed.streamFreq);
//!   SetStreamSourceFreq while recording is a faked flag. Clip planes are held (the WebGPU
//!   backend clips by them; GL doesn't, a faked site).

use super::*;

/// Fixed-size bitmap (Wine: the `uint32_t` maps of wined3d_saved_states).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bits<const N: usize>(pub [u64; N]);

impl<const N: usize> Default for Bits<N> {
    fn default() -> Self {
        Bits([0; N])
    }
}

impl<const N: usize> Bits<N> {
    pub fn set(&mut self, i: usize) {
        if let Some(w) = self.0.get_mut(i.wrapping_shr(6)) {
            *w |= bit(i & 63);
        }
    }
    pub fn has(&self, i: usize) -> bool {
        self.0
            .get(i.wrapping_shr(6))
            .is_some_and(|w| w & bit(i & 63) != 0)
    }
    /// Bits 0..n.
    fn fill(&mut self, n: usize) {
        for i in 0..n {
            self.set(i);
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(w, &bits)| {
            let mut b = bits;
            std::iter::from_fn(move || {
                if b == 0 {
                    return None;
                }
                let i = b.trailing_zeros() as usize;
                b &= b.wrapping_sub(1);
                Some(w.wrapping_mul(64).wrapping_add(i))
            })
        })
    }
}

/// Render states 0-255, transforms 0-511 (D3DTS_WORLDMATRIX(255)), as WINEHIGHEST_RENDER_STATE
/// and WINED3D_HIGHEST_TRANSFORM_STATE bound them.
pub(crate) const RENDER_STATES: usize = 256;
pub(crate) const TRANSFORMS: usize = 512;
/// WINED3D_MAX_FFP_TEXTURES, WINED3D_MAX_COMBINED_SAMPLERS (sampler_index's 0-19),
/// WINED3D_MAX_STREAMS, WINED3D_MAX_CLIP_DISTANCES.
pub(crate) const STAGES: usize = 8;
pub(crate) const SAMPLERS: usize = 20;
pub(crate) const STREAMS: usize = 16;
pub(crate) const CLIP_PLANES: usize = 64;

/// The clip planes' slots (D3DMAXUSERCLIPPLANES * 2: an index isn't clamped when the caps have
/// no planes; d3d9 clip_plane_slot). A slice by Deref.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipPlanes(pub [[u32; 4]; CLIP_PLANES]);

impl Default for ClipPlanes {
    fn default() -> Self {
        Self([[0; 4]; CLIP_PLANES])
    }
}

impl std::ops::Deref for ClipPlanes {
    type Target = [[u32; 4]];
    fn deref(&self) -> &[[u32; 4]] {
        &self.0
    }
}

impl std::ops::DerefMut for ClipPlanes {
    fn deref_mut(&mut self) -> &mut [[u32; 4]] {
        &mut self.0
    }
}

/// Wine: wined3d/stateblock.c pixel_states_render (D3DRS_ numbers are wined3d's).
const PIXEL_RS: [u32; 60] = [
    7, 8, 9, 14, 15, 16, 19, 20, 23, 24, 25, 26, 27, 36, 37, 38, 52, 53, 54, 55, 56, 57, 58, 59,
    60, 128, 129, 130, 131, 132, 133, 134, 135, 168, 171, 174, 175, 176, 185, 186, 187, 188, 190,
    191, 192, 193, 194, 195, 198, 199, 200, 201, 202, 203, 204, 205, 206, 207, 208, 209,
];
/// Wine: vertex_states_render.
const VERTEX_RS: [u32; 45] = [
    9, 22, 28, 29, 34, 35, 36, 37, 38, 48, 136, 137, 139, 140, 141, 142, 143, 145, 146, 147, 148,
    151, 152, 154, 155, 156, 157, 158, 159, 160, 161, 162, 163, 166, 167, 170, 172, 173, 178, 179,
    180, 181, 182, 183, 184,
];
/// Wine: pixel_states_texture, as D3DTSS_ numbers (d3d9/device.c tss_lookup): the color and
/// alpha ops and args, BUMPENVMAT00-11, TEXCOORDINDEX, BUMPENVLSCALE/LOFFSET,
/// TEXTURETRANSFORMFLAGS, COLORARG0, ALPHAARG0, RESULTARG (not CONSTANT).
const PIXEL_TSS: [u32; 17] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 22, 23, 24, 26, 27, 28];
/// Wine: vertex_states_texture: TEXCOORDINDEX, TEXTURETRANSFORMFLAGS.
const VERTEX_TSS: [u32; 2] = [11, 24];
/// Every texture stage state (Wine's 0x3ffff over its 18): PIXEL_TSS and CONSTANT (32).
const ALL_TSS: [u32; 18] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 22, 23, 24, 26, 27, 28, 32,
];
/// D3DSAMP_ bits: pixel_states_sampler (ADDRESSU to ELEMENTINDEX, 1-12), vertex_states_sampler
/// (DMAPOFFSET, 13), all (0x3ffe).
const PIXEL_SAMP: u16 = 0x1ffe;
const VERTEX_SAMP: u16 = 1 << 13;
const ALL_SAMP: u16 = 0x3ffe;

fn tss_mask(states: &[u32]) -> u64 {
    states.iter().fold(0, |m, &s| m | bit(s as usize))
}

/// Bit `i` of a mask (0 past 63).
fn bit(i: usize) -> u64 {
    1u64.checked_shl(i as u32).unwrap_or(0)
}

/// D3DSTATEBLOCKTYPE.
pub const D3DSBT_ALL: u32 = 1;
pub const D3DSBT_PIXELSTATE: u32 = 2;
pub const D3DSBT_VERTEXSTATE: u32 = 3;

/// Which states a block holds (Wine: struct wined3d_saved_states).
#[derive(Clone, Default, Debug)]
pub struct Saved {
    pub render: Bits<4>,
    pub transforms: Bits<8>,
    /// By stage: D3DTSS_ bits.
    pub tss: [u64; STAGES],
    /// By sampler_index: D3DSAMP_ bits.
    pub samplers: [u16; SAMPLERS],
    pub vs_f: Bits<4>,
    pub ps_f: Bits<4>,
    pub vs_i: u16,
    pub vs_b: u16,
    pub ps_i: u16,
    pub ps_b: u16,
    pub streams: u16,
    pub textures: u32,
    pub clip: u64,
    pub indices: bool,
    pub material: bool,
    pub viewport: bool,
    pub scissor: bool,
    /// The vertex declaration, or the FVF (d3d9's SetFVF sets a declaration made from it).
    pub vdecl: bool,
    pub vs: bool,
    pub ps: bool,
    pub lights: bool,
}

/// The values of the states a block holds (Wine: struct wined3d_stateblock_state). A recorded
/// block starts zeroed, as wined3d's (stateblock_init without WINED3D_STATE_INIT_DEFAULT).
/// The arrays of render, stage and sampler states and of constants are empty until the block
/// holds one of them (`Values::sized`): Halo records over a thousand blocks of a few states
/// each, which would be ~11 KB apiece in full.
#[derive(Clone, Debug)]
pub struct Values {
    pub rs: Vec<u32>,
    pub tss: Vec<[u32; 33]>,
    pub samp: Vec<[u32; 14]>,
    /// Absent: identity (as the device's `transforms`).
    pub transforms: HashMap<u32, [f32; 16]>,
    pub vs_f: Vec<[f32; 4]>,
    pub ps_f: Vec<[f32; 4]>,
    pub vs_i: Vec<[i32; 4]>,
    pub ps_i: Vec<[i32; 4]>,
    pub vs_b: Vec<u32>,
    pub ps_b: Vec<u32>,
    pub material: [f32; 17],
    /// The block's lights (Wine: its light tree; every light in it is in `changed_lights`).
    pub lights: std::collections::BTreeMap<u32, ([u32; 26], bool)>,
    pub viewport: [u32; 6],
    pub scissor: [i32; 4],
    pub clip_planes: ClipPlanes,
    pub textures: [u32; SAMPLERS],
    /// (vertex buffer, offset, stride).
    pub streams: [(u32, u32, u32); STREAMS],
    pub indices: u32,
    /// d3d8's base vertex index (IDirect3DDevice8::SetIndices), saved with the index buffer.
    pub base_vertex_index: u32,
    /// (declaration, FVF, the declaration is the one in use): the device's
    /// (vertex_declaration, fvf, use_decl).
    pub vdecl: (u32, u32, bool),
    pub vs: u32,
    pub ps: u32,
}

impl Values {
    /// Every array at its size (a created block's).
    fn sized() -> Values {
        let mut v = Values::default();
        v.size_states();
        size(&mut v.vs_f, 256, 0.0);
        size(&mut v.ps_f, 224, 0.0);
        size(&mut v.vs_i, 16, 0);
        size(&mut v.ps_i, 16, 0);
        size1(&mut v.vs_b, 16, 0);
        size1(&mut v.ps_b, 16, 0);
        v
    }
    fn size_states(&mut self) {
        size1(&mut self.rs, RENDER_STATES, 0);
        size(&mut self.tss, STAGES, 0);
        size(&mut self.samp, SAMPLERS, 0);
    }
}

/// A lazily sized array at its size (zeroed).
fn size<T: Copy, const K: usize>(v: &mut Vec<[T; K]>, n: usize, zero: T) {
    if v.len() < n {
        v.resize(n, [zero; K]);
    }
}

/// `size` of a plain array.
fn size1<T: Copy>(v: &mut Vec<T>, n: usize, zero: T) {
    if v.len() < n {
        v.resize(n, zero);
    }
}

impl Default for Values {
    fn default() -> Values {
        Values {
            rs: Vec::new(),
            tss: Vec::new(),
            samp: Vec::new(),
            transforms: HashMap::default(),
            vs_f: Vec::new(),
            ps_f: Vec::new(),
            vs_i: Vec::new(),
            ps_i: Vec::new(),
            vs_b: Vec::new(),
            ps_b: Vec::new(),
            material: [0.0; 17],
            lights: Default::default(),
            viewport: [0; 6],
            scissor: [0; 4],
            clip_planes: ClipPlanes::default(),
            textures: [0; SAMPLERS],
            streams: [(0, 0, 0); STREAMS],
            indices: 0,
            base_vertex_index: 0,
            vdecl: (0, 0, false),
            vs: 0,
            ps: 0,
        }
    }
}

/// Reference changes to make with the state unlocked: `rebind(old, new)` for each.
pub(crate) type Refs = Vec<(u32, u32)>;

/// The light LightEnable makes of an index that has none (Wine: wined3d/device.c
/// WINED3D_default_light): directional, white diffuse, direction (0, 0, 1).
pub(crate) fn default_light() -> [u32; 26] {
    let one = 1.0f32.to_bits();
    let mut l = [0u32; 26];
    l[0] = 3;
    l[1] = one;
    l[2] = one;
    l[3] = one;
    l[18] = one;
    l
}

/// The device's binding of a vertex declaration: something set (Wine: wined3d_stateblock_apply
/// applies a block's declaration only when it isn't NULL). An FVF's binding is its declaration
/// too, FVF 0's (d3d8's SetVertexShader(0)) included.
fn vdecl_set(v: (u32, u32, bool)) -> bool {
    v.0 != 0
}

#[derive(Clone, Debug, Default)]
pub struct StateBlock {
    pub saved: Saved,
    pub v: Values,
    /// Capture updates stream offsets (Wine: changed.store_stream_offset): a recorded block's
    /// do; a created one's only at creation.
    pub store_stream_offset: bool,
    /// The device the block holds a reference on (0 for a recording, or after d3d8 drops it).
    pub device: u32,
    /// Unowned device handle this block belongs to (preserved for Capture/Apply even after d3d8
    /// clears `device`).
    pub target_device: u32,
}

impl StateBlock {
    /// BeginStateBlock's block (Wine: WINED3D_SBT_RECORDED).
    pub fn recording() -> StateBlock {
        StateBlock {
            store_stream_offset: true,
            ..Default::default()
        }
    }

    /// CreateStateBlock's (Wine: wined3d stateblock_init for D3DSBT_ALL/PIXELSTATE/
    /// VERTEXSTATE): the states of the type, captured from `dev` (or `st.device` if 0).
    /// None for another type.
    pub fn of_type(ty: u32, dev: u32, st: &State, refs: &mut Refs) -> Option<StateBlock> {
        let mut b = StateBlock::recording();
        b.v = Values::sized();
        let s = &mut b.saved;
        match ty {
            // stateblock_savedstates_set_all
            D3DSBT_ALL => {
                s.indices = true;
                s.material = true;
                s.viewport = true;
                s.vdecl = true;
                s.ps = true;
                s.vs = true;
                s.scissor = true;
                s.lights = true;
                s.streams = 0xffff;
                s.textures = 0xfffff;
                s.transforms.fill(TRANSFORMS);
                s.render.fill(RENDER_STATES);
                s.tss = [tss_mask(&ALL_TSS); STAGES];
                s.samplers = [ALL_SAMP; SAMPLERS];
                s.clip = u64::MAX;
                (s.vs_i, s.vs_b, s.ps_i, s.ps_b) = (0xffff, 0xffff, 0xffff, 0xffff);
                s.vs_f.fill(256);
                s.ps_f.fill(224);
            }
            // stateblock_savedstates_set_pixel
            D3DSBT_PIXELSTATE => {
                s.ps = true;
                for rs in PIXEL_RS {
                    s.render.set(rs as usize);
                }
                s.tss = [tss_mask(&PIXEL_TSS); STAGES];
                s.samplers = [PIXEL_SAMP; SAMPLERS];
                (s.ps_i, s.ps_b) = (0xffff, 0xffff);
                s.ps_f.fill(224);
            }
            // stateblock_savedstates_set_vertex
            D3DSBT_VERTEXSTATE => {
                s.vdecl = true;
                s.vs = true;
                s.lights = true;
                for rs in VERTEX_RS {
                    s.render.set(rs as usize);
                }
                s.tss = [tss_mask(&VERTEX_TSS); STAGES];
                s.samplers = [VERTEX_SAMP; SAMPLERS];
                (s.vs_i, s.vs_b) = (0xffff, 0xffff);
                s.vs_f.fill(256);
            }
            _ => return None,
        }
        // stateblock_init_lights: the device's lights, for the types that hold lights.
        if b.saved.lights {
            b.v.lights = st.lights.iter().map(|(&i, &l)| (i, l)).collect();
        }
        b.capture(dev, st, refs);
        // "According to the tests, stream offset is not updated in the captured state if the
        // state was captured on state block creation."
        b.store_stream_offset = false;
        Some(b)
    }

    /// Every object the block holds a reference on.
    pub fn held(&self) -> Vec<u32> {
        let v = &self.v;
        let mut out: Vec<u32> = v.textures.to_vec();
        out.extend(v.streams.iter().map(|s| s.0));
        out.extend([v.indices, v.vdecl.0, v.vs, v.ps]);
        out.retain(|&o| o != 0);
        out
    }

    /// Wine: wined3d_stateblock_capture: the device's values of the states held.
    pub fn capture(&mut self, dev: u32, st: &State, refs: &mut Refs) {
        let (s, v) = (&self.saved, &mut self.v);
        if s.vs && v.vs != st.vertex_shader {
            refs.push((v.vs, st.vertex_shader));
            v.vs = st.vertex_shader;
        }
        copy_where(&mut v.vs_f, &st.vs_const_f, |i| s.vs_f.has(i));
        copy_where(&mut v.ps_f, &st.ps_const_f, |i| s.ps_f.has(i));
        copy_where(&mut v.vs_i, &st.vs_const_i, |i| has(s.vs_i, i));
        copy_where(&mut v.vs_b, &st.vs_const_b, |i| has(s.vs_b, i));
        copy_where(&mut v.ps_i, &st.ps_const_i, |i| has(s.ps_i, i));
        copy_where(&mut v.ps_b, &st.ps_const_b, |i| has(s.ps_b, i));
        for t in s.transforms.iter() {
            let t = t as u32;
            match st.transforms.get(&t) {
                Some(&m) => v.transforms.insert(t, m),
                None => v.transforms.remove(&t),
            };
        }
        // Wine: wined3d_stateblock_capture: the index buffer and the base vertex index together.
        if s.indices && v.indices != st.indices {
            refs.push((v.indices, st.indices));
            v.indices = st.indices;
        }
        if s.indices {
            v.base_vertex_index = st.base_vertex_index;
        }
        let dev_vdecl = (st.vertex_declaration, st.fvf, st.use_decl);
        if s.vdecl && v.vdecl != dev_vdecl {
            refs.push((v.vdecl.0, dev_vdecl.0));
            v.vdecl = dev_vdecl;
        }
        if s.material {
            v.material = st.material;
        }
        let target = if dev != 0 { dev } else { st.device };
        if s.viewport {
            v.viewport = if target != 0 {
                st.device_viewport
                    .get(&target)
                    .copied()
                    .unwrap_or(st.viewport)
            } else {
                st.viewport
            };
        }
        if s.scissor {
            v.scissor = if target != 0 {
                st.device_scissor
                    .get(&target)
                    .copied()
                    .unwrap_or(st.scissor)
            } else {
                st.scissor
            };
        }
        for (i, cur) in v.streams.iter_mut().enumerate() {
            if !has(s.streams, i) {
                continue;
            }
            let dev = st.streams.get(&(i as u32)).copied().unwrap_or_default();
            if *cur != dev {
                cur.2 = dev.2;
                if self.store_stream_offset {
                    cur.1 = dev.1;
                }
                refs.push((cur.0, dev.0));
                cur.0 = dev.0;
            }
        }
        copy_where(&mut v.clip_planes, &st.clip_planes, |i| has(s.clip, i));
        copy_where(&mut v.rs, &st.render_states, |i| s.render.has(i));
        for ((dst, src), &mask) in v.tss.iter_mut().zip(st.stage_states.iter()).zip(&s.tss) {
            copy_where(dst, src, |t| has(mask, t));
        }
        for (i, cur) in v.textures.iter_mut().enumerate() {
            if has(s.textures, i) {
                let dev = st.textures.get(&(i as u32)).copied().unwrap_or(0);
                refs.push((*cur, dev));
                *cur = dev;
            }
        }
        for ((dst, src), &mask) in v
            .samp
            .iter_mut()
            .zip(st.sampler_states.iter())
            .zip(&s.samplers)
        {
            copy_where(dst, src, |t| has(mask, t));
        }
        if s.ps && v.ps != st.pixel_shader {
            refs.push((v.ps, st.pixel_shader));
            v.ps = st.pixel_shader;
        }
        // wined3d_state_record_lights: the block's lights take the device's; one the device
        // doesn't have (made by LightEnable while recording) becomes the default light, off.
        if s.lights {
            for (i, l) in v.lights.iter_mut() {
                *l = st
                    .lights
                    .get(i)
                    .copied()
                    .unwrap_or((default_light(), false));
            }
        }
    }

    /// Wine: wined3d_stateblock_apply: set the states held on the device. `refs` gets the
    /// device's binding changes; the render states it changed are returned, for
    /// `flag_render_state` once the state is unlocked.
    pub fn apply(&self, dev: u32, st: &mut State, refs: &mut Refs) -> Vec<(u32, u32)> {
        let (s, v) = (&self.saved, &self.v);
        if s.vs {
            refs.push((std::mem::replace(&mut st.vertex_shader, v.vs), v.vs));
        }
        if s.ps {
            refs.push((std::mem::replace(&mut st.pixel_shader, v.ps), v.ps));
        }
        copy_where(&mut st.vs_const_f, &v.vs_f, |i| s.vs_f.has(i));
        copy_where(&mut st.ps_const_f, &v.ps_f, |i| s.ps_f.has(i));
        copy_where(&mut st.vs_const_i, &v.vs_i, |i| has(s.vs_i, i));
        copy_where(&mut st.vs_const_b, &v.vs_b, |i| has(s.vs_b, i));
        copy_where(&mut st.ps_const_i, &v.ps_i, |i| has(s.ps_i, i));
        copy_where(&mut st.ps_const_b, &v.ps_b, |i| has(s.ps_b, i));
        for t in s.transforms.iter() {
            let t = t as u32;
            match v.transforms.get(&t) {
                Some(&m) => st.transforms.insert(t, m),
                None => st.transforms.remove(&t),
            };
        }
        if s.lights {
            for (&i, &l) in &v.lights {
                st.lights.insert(i, l);
            }
        }
        let mut changed = Vec::new();
        for (i, (d, &x)) in st.render_states.iter_mut().zip(&v.rs).enumerate() {
            if s.render.has(i) && *d != x {
                *d = x;
                changed.push((i as u32, x));
            }
        }
        for ((dst, src), &mask) in st.stage_states.iter_mut().zip(&v.tss).zip(&s.tss) {
            copy_where(dst, src, |t| has(mask, t));
        }
        for ((dst, src), &mask) in st.sampler_states.iter_mut().zip(&v.samp).zip(&s.samplers) {
            copy_where(dst, src, |t| has(mask, t));
        }
        if s.indices {
            refs.push((std::mem::replace(&mut st.indices, v.indices), v.indices));
            // Wine: wined3d_stateblock_apply (wined3d_stateblock_set_base_vertex_index).
            st.base_vertex_index = v.base_vertex_index;
        }
        // "if (stateblock->changed.vertexDecl && state->vertex_declaration)"
        if s.vdecl && vdecl_set(v.vdecl) {
            let old = std::mem::replace(&mut st.vertex_declaration, v.vdecl.0);
            (st.fvf, st.use_decl) = (v.vdecl.1, v.vdecl.2);
            refs.push((old, v.vdecl.0));
        }
        if s.material {
            st.material = v.material;
        }
        let target = if dev != 0 { dev } else { st.device };
        if s.viewport {
            if target != 0 {
                st.device_viewport.insert(target, v.viewport);
            }
            if target == 0 || target == st.device {
                st.viewport = v.viewport;
            }
        }
        if s.scissor {
            if target != 0 {
                st.device_scissor.insert(target, v.scissor);
            }
            if target == 0 || target == st.device {
                st.scissor = v.scissor;
            }
        }
        for (i, &new) in v.streams.iter().enumerate() {
            if has(s.streams, i) {
                let old = st.streams.insert(i as u32, new).map_or(0, |o| o.0);
                refs.push((old, new.0));
            }
        }
        for (i, &new) in v.textures.iter().enumerate() {
            if has(s.textures, i) {
                let old = st.textures.insert(i as u32, new).unwrap_or(0);
                refs.push((old, new));
            }
        }
        copy_where(&mut st.clip_planes, &v.clip_planes, |i| has(s.clip, i));
        changed
    }

    // Recording (Wine: the wined3d_stateblock_set_* calls on device->update_state): each sets
    // the value in the block and marks it held. The object setters return the block's previous
    // object, to `rebind`.

    pub fn record_render_state(&mut self, state: u32, value: u32) {
        self.v.size_states();
        if let Some(d) = self.v.rs.get_mut(state as usize) {
            *d = value;
            self.saved.render.set(state as usize);
        }
    }
    pub fn record_stage_state(&mut self, stage: u32, ty: u32, value: u32) {
        self.v.size_states();
        let (Some(vals), Some(mask)) = (
            self.v.tss.get_mut(stage as usize),
            self.saved.tss.get_mut(stage as usize),
        ) else {
            return;
        };
        if let Some(d) = vals.get_mut(ty as usize) {
            *d = value;
            *mask |= bit(ty as usize);
        }
    }
    /// `sampler` is the sampler_index.
    pub fn record_sampler_state(&mut self, sampler: usize, ty: u32, value: u32) {
        self.v.size_states();
        let (Some(vals), Some(mask)) = (
            self.v.samp.get_mut(sampler),
            self.saved.samplers.get_mut(sampler),
        ) else {
            return;
        };
        if let Some(d) = vals.get_mut(ty as usize) {
            *d = value;
            *mask |= bit(ty as usize) as u16;
        }
    }
    pub fn record_texture(&mut self, sampler: usize, texture: u32) -> u32 {
        let Some(d) = self.v.textures.get_mut(sampler) else {
            return texture;
        };
        self.saved.textures |= bit(sampler) as u32;
        std::mem::replace(d, texture)
    }
    pub fn record_transform(&mut self, state: u32, m: [f32; 16]) {
        if (state as usize) < TRANSFORMS {
            self.v.transforms.insert(state, m);
            self.saved.transforms.set(state as usize);
        }
    }
    pub fn record_viewport(&mut self, vp: [u32; 6]) {
        self.v.viewport = vp;
        self.saved.viewport = true;
    }
    pub fn record_scissor(&mut self, r: [i32; 4]) {
        self.v.scissor = r;
        self.saved.scissor = true;
    }
    pub fn record_material(&mut self, m: [f32; 17]) {
        self.v.material = m;
        self.saved.material = true;
    }
    /// Wine: wined3d_stateblock_set_light (a new light is off).
    pub fn record_light(&mut self, index: u32, l: [u32; 26]) {
        self.v.lights.entry(index).or_insert(([0; 26], false)).0 = l;
        self.saved.lights = true;
    }
    /// Wine: wined3d_stateblock_set_light_enable: a light the block doesn't have becomes the
    /// default light first.
    pub fn record_light_enable(&mut self, index: u32, on: bool) {
        self.v
            .lights
            .entry(index)
            .or_insert((default_light(), false))
            .1 = on;
        self.saved.lights = true;
    }
    pub fn record_clip_plane(&mut self, index: usize, plane: [u32; 4]) {
        if let Some(d) = self.v.clip_planes.get_mut(index) {
            *d = plane;
            self.saved.clip |= bit(index);
        }
    }
    /// d3d8's SetIndices base vertex index. Like Wine's wined3d_stateblock_set_base_vertex_index it
    /// marks nothing saved itself: the index buffer set with it does (`record_indices`).
    pub fn record_base_vertex_index(&mut self, base: u32) {
        self.v.base_vertex_index = base;
    }
    pub fn record_indices(&mut self, ib: u32) -> u32 {
        self.saved.indices = true;
        std::mem::replace(&mut self.v.indices, ib)
    }
    /// None: past WINED3D_MAX_STREAMS (D3DERR_INVALIDCALL).
    pub fn record_stream(&mut self, i: u32, s: (u32, u32, u32)) -> Option<u32> {
        let d = self.v.streams.get_mut(i as usize)?;
        self.saved.streams |= bit(i as usize) as u16;
        Some(std::mem::replace(d, s).0)
    }
    pub fn record_vdecl(&mut self, vdecl: (u32, u32, bool)) -> u32 {
        self.saved.vdecl = true;
        std::mem::replace(&mut self.v.vdecl, vdecl).0
    }
    pub fn record_vs(&mut self, vs: u32) -> u32 {
        self.saved.vs = true;
        std::mem::replace(&mut self.v.vs, vs)
    }
    pub fn record_ps(&mut self, ps: u32) -> u32 {
        self.saved.ps = true;
        std::mem::replace(&mut self.v.ps, ps)
    }
    /// Float shader constants from register `start` (the device's setter checked the range).
    pub fn record_const_f(&mut self, ps: bool, start: usize, data: &[[f32; 4]]) {
        let (dst, bits) = if ps {
            (&mut self.v.ps_f, &mut self.saved.ps_f)
        } else {
            (&mut self.v.vs_f, &mut self.saved.vs_f)
        };
        size(dst, if ps { 224 } else { 256 }, 0.0);
        for ((r, d), &x) in dst.iter_mut().enumerate().skip(start).zip(data) {
            *d = x;
            bits.set(r);
        }
    }
    pub fn record_const_i(&mut self, ps: bool, start: usize, data: &[[i32; 4]]) {
        let (dst, bits) = if ps {
            (&mut self.v.ps_i, &mut self.saved.ps_i)
        } else {
            (&mut self.v.vs_i, &mut self.saved.vs_i)
        };
        size(dst, 16, 0);
        for ((r, d), &x) in dst.iter_mut().enumerate().skip(start).zip(data) {
            *d = x;
            *bits |= bit(r) as u16;
        }
    }
    pub fn record_const_b(&mut self, ps: bool, start: usize, data: &[u32]) {
        let (dst, bits) = if ps {
            (&mut self.v.ps_b, &mut self.saved.ps_b)
        } else {
            (&mut self.v.vs_b, &mut self.saved.vs_b)
        };
        size1(dst, 16, 0);
        for ((r, d), &x) in dst.iter_mut().enumerate().skip(start).zip(data) {
            *d = x;
            *bits |= bit(r) as u16;
        }
    }
}

/// Whether bit `i` of a mask is set.
fn has(mask: impl Into<u64>, i: usize) -> bool {
    mask.into() & bit(i) != 0
}

/// `dst[i] = src[i]` for each `i` of both where `held(i)`.
fn copy_where<T: Copy>(dst: &mut [T], src: &[T], held: impl Fn(usize) -> bool) {
    for (i, (d, &x)) in dst.iter_mut().zip(src).enumerate() {
        if held(i) {
            *d = x;
        }
    }
}
