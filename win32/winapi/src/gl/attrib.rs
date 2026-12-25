// SPDX-License-Identifier: Apache-2.0

//! Compatibility-front server and client attribute stacks (GL 1.5 spec 6.1.15, table 6.4;
//! Mesa: main/attrib.c `_mesa_PushAttrib`, `_mesa_PopAttrib`, `_mesa_PushClientAttrib`,
//! `_mesa_PopClientAttrib`).

use super::TexParams;
use super::state::{Array, GlState, StencilFace, TexEnv, TexGen, UNITS};
use std::collections::HashSet;

/// Minimum required depth is 16 (GL 1.5 spec table 6.29; Mesa `MAX_ATTRIB_STACK_DEPTH`).
pub const MAX_ATTRIB_STACK_DEPTH: usize = 16;
pub const MAX_CLIENT_ATTRIB_STACK_DEPTH: usize = 16;

// Server attribute group bits (GL 1.5 table 6.4).
pub const GL_CURRENT_BIT: u32 = 0x0000_0001;
pub const GL_POINT_BIT: u32 = 0x0000_0002;
pub const GL_LINE_BIT: u32 = 0x0000_0004;
pub const GL_POLYGON_BIT: u32 = 0x0000_0008;
pub const GL_PIXEL_MODE_BIT: u32 = 0x0000_0020;
pub const GL_LIGHTING_BIT: u32 = 0x0000_0040;
pub const GL_FOG_BIT: u32 = 0x0000_0080;
pub const GL_DEPTH_BUFFER_BIT: u32 = 0x0000_0100;
pub const GL_STENCIL_BUFFER_BIT: u32 = 0x0000_0400;
pub const GL_VIEWPORT_BIT: u32 = 0x0000_0800;
pub const GL_TRANSFORM_BIT: u32 = 0x0000_1000;
pub const GL_ENABLE_BIT: u32 = 0x0000_2000;
pub const GL_COLOR_BUFFER_BIT: u32 = 0x0000_4000;
pub const GL_LIST_BIT: u32 = 0x0002_0000;
pub const GL_TEXTURE_BIT: u32 = 0x0004_0000;
pub const GL_SCISSOR_BIT: u32 = 0x0008_0000;
pub const GL_MULTISAMPLE_BIT: u32 = 0x2000_0000;

// Client attribute group bits (GL 1.5 table 6.4).
pub const GL_CLIENT_PIXEL_STORE_BIT: u32 = 0x0000_0001;
pub const GL_CLIENT_VERTEX_ARRAY_BIT: u32 = 0x0000_0002;

const POINT_CAPS: &[u32] = &[0x0B10]; // POINT_SMOOTH
const LINE_CAPS: &[u32] = &[0x0B20, 0x0B24]; // LINE_SMOOTH, LINE_STIPPLE
const POLYGON_CAPS: &[u32] = &[0x0B41, 0x0B42, 0x2A01, 0x2A02]; // POLYGON_SMOOTH/STIPPLE/OFFSET_POINT/LINE
const LIGHTING_CAPS: &[u32] = &[
    0x0B50, 0x0B57, 0x4000, 0x4001, 0x4002, 0x4003, 0x4004, 0x4005, 0x4006, 0x4007,
]; // LIGHTING, COLOR_MATERIAL, LIGHT0..7
const TRANSFORM_CAPS: &[u32] = &[0x0BA1, 0x803A]; // NORMALIZE, RESCALE_NORMAL
const COLOR_BUFFER_CAPS: &[u32] = &[0x0BD0, 0x0BF1, 0x0BF2]; // DITHER, INDEX_LOGIC_OP, COLOR_LOGIC_OP
const MULTISAMPLE_CAPS: &[u32] = &[0x809D, 0x809E, 0x809F, 0x80A0]; // MULTISAMPLE, SAMPLE_*

fn save_caps(set: &HashSet<u32>, caps: &[u32]) -> Vec<(u32, bool)> {
    caps.iter().map(|&c| (c, set.contains(&c))).collect()
}

fn restore_caps(set: &mut HashSet<u32>, saved: &[(u32, bool)]) {
    for &(c, on) in saved {
        if on {
            set.insert(c);
        } else {
            set.remove(&c);
        }
    }
}

struct SavedUnitTex {
    enabled: [bool; 3],
    bound: [u32; 3],
    /// Bound texture objects' parameters per target slot (2D, CUBE_MAP, 3D; Mesa `copy_texture_attribs`).
    params: [TexParams; 3],
    env: TexEnv,
    texgen: [TexGen; 4],
}

struct SavedEnable {
    blend: bool,
    depth_test: bool,
    cull: bool,
    alpha_test: bool,
    fog: bool,
    scissor_test: bool,
    stencil_test: bool,
    stencil_two_side: bool,
    offset_fill: bool,
    vertex_program: bool,
    fragment_program: bool,
    depth_bounds_test: bool,
    clip_mask: u8,
    unit_enabled: Vec<([bool; 3], [bool; 4])>,
    other_caps: HashSet<u32>,
}

/// One pushed entry on the server attribute stack (`glPushAttrib`).
pub struct SavedAttrib {
    mask: u32,
    // CURRENT_BIT
    color: [f32; 4],
    normal: [f32; 3],
    texcoords: Vec<[f32; 4]>,
    attribs: [[f32; 4]; 16],
    raster_pos: [f32; 4],
    raster_valid: bool,
    raster_color: [f32; 4],
    raster_texcoord: [f32; 4],
    raster_distance: f32,
    // POINT_BIT / LINE_BIT / POLYGON_BIT / LIGHTING_BIT / MULTISAMPLE_BIT
    point_caps: Vec<(u32, bool)>,
    line_caps: Vec<(u32, bool)>,
    cull: bool,
    cull_face: u32,
    front_face: u32,
    polygon_mode: u32,
    offset_fill: bool,
    offset: [f32; 2],
    polygon_caps: Vec<(u32, bool)>,
    // PIXEL_MODE_BIT
    pixel_zoom: [f32; 2],
    // LIGHTING_BIT
    shade_model: u32,
    lighting_caps: Vec<(u32, bool)>,
    // FOG_BIT
    fog: bool,
    fog_mode: u32,
    fog_density: f32,
    fog_start: f32,
    fog_end: f32,
    fog_color: [f32; 4],
    // DEPTH_BUFFER_BIT
    depth_test: bool,
    depth_func: u32,
    depth_mask: bool,
    clear_depth: f32,
    depth_bounds_test: bool,
    // STENCIL_BUFFER_BIT
    stencil_test: bool,
    stencil_two_side: bool,
    stencil: [StencilFace; 2],
    stencil_face: usize,
    clear_stencil: i32,
    // VIEWPORT_BIT
    viewport: [i32; 4],
    depth_range: [f32; 2],
    // TRANSFORM_BIT
    matrix_mode: u32,
    clip_planes: [[f64; 4]; 6],
    clip_mask: u8,
    transform_caps: Vec<(u32, bool)>,
    // ENABLE_BIT
    enable: Option<SavedEnable>,
    // COLOR_BUFFER_BIT
    alpha_test: bool,
    alpha_func: u32,
    alpha_ref: f32,
    blend: bool,
    blend_src: [u32; 2],
    blend_dst: [u32; 2],
    blend_eq: [u32; 2],
    blend_color: [f32; 4],
    color_mask: [bool; 4],
    clear_color: [f32; 4],
    color_buffer_caps: Vec<(u32, bool)>,
    // LIST_BIT
    list_base: u32,
    // TEXTURE_BIT
    active: usize,
    units_tex: Vec<SavedUnitTex>,
    // SCISSOR_BIT
    scissor_test: bool,
    scissor: [i32; 4],
    // MULTISAMPLE_BIT
    multisample_caps: Vec<(u32, bool)>,
}

/// One pushed entry on the client attribute stack (`glPushClientAttrib`).
pub struct SavedClientAttrib {
    mask: u32,
    // CLIENT_PIXEL_STORE_BIT
    unpack: [i32; 4],
    unpack_swap_bytes: bool,
    pack_alignment: i32,
    // CLIENT_VERTEX_ARRAY_BIT
    client_active: usize,
    vertex: Array,
    normal_array: Array,
    color_array: Array,
    texcoord: [Array; UNITS],
    generic: [Array; 16],
    array_buffer: u32,
    element_buffer: u32,
}

impl SavedAttrib {
    pub(crate) fn capture(
        st: &GlState,
        mask: u32,
        list_base: u32,
        get_tex: impl Fn(usize, u32) -> TexParams,
    ) -> Box<Self> {
        let enable = if mask & GL_ENABLE_BIT != 0 {
            Some(SavedEnable {
                blend: st.blend,
                depth_test: st.depth_test,
                cull: st.cull,
                alpha_test: st.alpha_test,
                fog: st.fog,
                scissor_test: st.scissor_test,
                stencil_test: st.stencil_test,
                stencil_two_side: st.stencil_two_side,
                offset_fill: st.offset_fill,
                vertex_program: st.vertex_program,
                fragment_program: st.fragment_program,
                depth_bounds_test: st.depth_bounds_test,
                clip_mask: st.clip_mask,
                unit_enabled: st
                    .units
                    .iter()
                    .map(|u| (u.enabled, u.texgen.map(|t| t.enabled)))
                    .collect(),
                other_caps: st.other_caps.clone(),
            })
        } else {
            None
        };
        let texcoords = if mask & GL_CURRENT_BIT != 0 {
            st.units.iter().map(|u| u.texcoord).collect()
        } else {
            Vec::new()
        };
        let units_tex = if mask & GL_TEXTURE_BIT != 0 {
            st.units
                .iter()
                .map(|u| SavedUnitTex {
                    enabled: u.enabled,
                    bound: u.bound,
                    params: std::array::from_fn(|s| {
                        get_tex(s, u.bound.get(s).copied().unwrap_or(0))
                    }),
                    env: u.env,
                    texgen: u.texgen,
                })
                .collect()
        } else {
            Vec::new()
        };
        Box::new(SavedAttrib {
            mask,
            color: st.color,
            normal: st.normal,
            texcoords,
            attribs: st.attribs,
            raster_pos: st.raster_pos,
            raster_valid: st.raster_valid,
            raster_color: st.raster_color,
            raster_texcoord: st.raster_texcoord,
            raster_distance: st.raster_distance,
            point_caps: if mask & GL_POINT_BIT != 0 {
                save_caps(&st.other_caps, POINT_CAPS)
            } else {
                Vec::new()
            },
            line_caps: if mask & GL_LINE_BIT != 0 {
                save_caps(&st.other_caps, LINE_CAPS)
            } else {
                Vec::new()
            },
            cull: st.cull,
            cull_face: st.cull_face,
            front_face: st.front_face,
            polygon_mode: st.polygon_mode,
            offset_fill: st.offset_fill,
            offset: st.offset,
            polygon_caps: if mask & GL_POLYGON_BIT != 0 {
                save_caps(&st.other_caps, POLYGON_CAPS)
            } else {
                Vec::new()
            },
            pixel_zoom: st.pixel_zoom,
            shade_model: st.shade_model,
            lighting_caps: if mask & GL_LIGHTING_BIT != 0 {
                save_caps(&st.other_caps, LIGHTING_CAPS)
            } else {
                Vec::new()
            },
            fog: st.fog,
            fog_mode: st.fog_mode,
            fog_density: st.fog_density,
            fog_start: st.fog_start,
            fog_end: st.fog_end,
            fog_color: st.fog_color,
            depth_test: st.depth_test,
            depth_func: st.depth_func,
            depth_mask: st.depth_mask,
            clear_depth: st.clear_depth,
            depth_bounds_test: st.depth_bounds_test,
            stencil_test: st.stencil_test,
            stencil_two_side: st.stencil_two_side,
            stencil: st.stencil,
            stencil_face: st.stencil_face,
            clear_stencil: st.clear_stencil,
            viewport: st.viewport,
            depth_range: st.depth_range,
            matrix_mode: st.matrix_mode,
            clip_planes: st.clip_planes,
            clip_mask: st.clip_mask,
            transform_caps: if mask & GL_TRANSFORM_BIT != 0 {
                save_caps(&st.other_caps, TRANSFORM_CAPS)
            } else {
                Vec::new()
            },
            enable,
            alpha_test: st.alpha_test,
            alpha_func: st.alpha_func,
            alpha_ref: st.alpha_ref,
            blend: st.blend,
            blend_src: st.blend_src,
            blend_dst: st.blend_dst,
            blend_eq: st.blend_eq,
            blend_color: st.blend_color,
            color_mask: st.color_mask,
            clear_color: st.clear_color,
            color_buffer_caps: if mask & GL_COLOR_BUFFER_BIT != 0 {
                save_caps(&st.other_caps, COLOR_BUFFER_CAPS)
            } else {
                Vec::new()
            },
            list_base,
            active: st.active,
            units_tex,
            scissor_test: st.scissor_test,
            scissor: st.scissor,
            multisample_caps: if mask & GL_MULTISAMPLE_BIT != 0 {
                save_caps(&st.other_caps, MULTISAMPLE_CAPS)
            } else {
                Vec::new()
            },
        })
    }

    /// Restore the saved groups into `st`. Returns `Some(list_base)` when `GL_LIST_BIT` was set.
    pub(crate) fn restore(
        self,
        st: &mut GlState,
        mut set_tex: impl FnMut(usize, u32, TexParams),
    ) -> Option<u32> {
        let m = self.mask;
        if let Some(en) = self.enable {
            st.blend = en.blend;
            st.depth_test = en.depth_test;
            st.cull = en.cull;
            st.alpha_test = en.alpha_test;
            st.fog = en.fog;
            st.scissor_test = en.scissor_test;
            st.stencil_test = en.stencil_test;
            st.stencil_two_side = en.stencil_two_side;
            st.offset_fill = en.offset_fill;
            st.vertex_program = en.vertex_program;
            st.fragment_program = en.fragment_program;
            st.depth_bounds_test = en.depth_bounds_test;
            st.clip_mask = en.clip_mask;
            for (u, (enabled, tg)) in st.units.iter_mut().zip(en.unit_enabled) {
                u.enabled = enabled;
                for (g, on) in u.texgen.iter_mut().zip(tg) {
                    g.enabled = on;
                }
            }
            st.other_caps = en.other_caps;
        }
        if m & GL_CURRENT_BIT != 0 {
            st.color = self.color;
            st.normal = self.normal;
            for (u, tc) in st.units.iter_mut().zip(self.texcoords) {
                u.texcoord = tc;
            }
            st.attribs = self.attribs;
            st.raster_pos = self.raster_pos;
            st.raster_valid = self.raster_valid;
            st.raster_color = self.raster_color;
            st.raster_texcoord = self.raster_texcoord;
            st.raster_distance = self.raster_distance;
        }
        if m & GL_POINT_BIT != 0 {
            restore_caps(&mut st.other_caps, &self.point_caps);
        }
        if m & GL_LINE_BIT != 0 {
            restore_caps(&mut st.other_caps, &self.line_caps);
        }
        if m & GL_POLYGON_BIT != 0 {
            st.cull = self.cull;
            st.cull_face = self.cull_face;
            st.front_face = self.front_face;
            st.polygon_mode = self.polygon_mode;
            st.offset_fill = self.offset_fill;
            st.offset = self.offset;
            restore_caps(&mut st.other_caps, &self.polygon_caps);
        }
        if m & GL_PIXEL_MODE_BIT != 0 {
            st.pixel_zoom = self.pixel_zoom;
        }
        if m & GL_LIGHTING_BIT != 0 {
            st.shade_model = self.shade_model;
            restore_caps(&mut st.other_caps, &self.lighting_caps);
        }
        if m & GL_FOG_BIT != 0 {
            st.fog = self.fog;
            st.fog_mode = self.fog_mode;
            st.fog_density = self.fog_density;
            st.fog_start = self.fog_start;
            st.fog_end = self.fog_end;
            st.fog_color = self.fog_color;
        }
        if m & GL_DEPTH_BUFFER_BIT != 0 {
            st.depth_test = self.depth_test;
            st.depth_func = self.depth_func;
            st.depth_mask = self.depth_mask;
            st.clear_depth = self.clear_depth;
            st.depth_bounds_test = self.depth_bounds_test;
        }
        if m & GL_STENCIL_BUFFER_BIT != 0 {
            st.stencil_test = self.stencil_test;
            st.stencil_two_side = self.stencil_two_side;
            st.stencil = self.stencil;
            st.stencil_face = self.stencil_face;
            st.clear_stencil = self.clear_stencil;
        }
        if m & GL_VIEWPORT_BIT != 0 {
            st.viewport = self.viewport;
            st.depth_range = self.depth_range;
        }
        if m & GL_TRANSFORM_BIT != 0 {
            st.matrix_mode = self.matrix_mode;
            st.clip_planes = self.clip_planes;
            st.clip_mask = self.clip_mask;
            restore_caps(&mut st.other_caps, &self.transform_caps);
        }
        if m & GL_COLOR_BUFFER_BIT != 0 {
            st.alpha_test = self.alpha_test;
            st.alpha_func = self.alpha_func;
            st.alpha_ref = self.alpha_ref;
            st.blend = self.blend;
            st.blend_src = self.blend_src;
            st.blend_dst = self.blend_dst;
            st.blend_eq = self.blend_eq;
            st.blend_color = self.blend_color;
            st.color_mask = self.color_mask;
            st.clear_color = self.clear_color;
            restore_caps(&mut st.other_caps, &self.color_buffer_caps);
        }
        if m & GL_TEXTURE_BIT != 0 {
            st.active = self.active;
            for (u, saved) in st.units.iter_mut().zip(self.units_tex) {
                u.enabled = saved.enabled;
                u.bound = saved.bound;
                u.env = saved.env;
                u.texgen = saved.texgen;
                for (slot, (&name, &params)) in
                    saved.bound.iter().zip(saved.params.iter()).enumerate()
                {
                    set_tex(slot, name, params);
                }
            }
        }
        if m & GL_SCISSOR_BIT != 0 {
            st.scissor_test = self.scissor_test;
            st.scissor = self.scissor;
        }
        if m & GL_MULTISAMPLE_BIT != 0 {
            restore_caps(&mut st.other_caps, &self.multisample_caps);
        }
        if m & GL_LIST_BIT != 0 {
            Some(self.list_base)
        } else {
            None
        }
    }
}

impl SavedClientAttrib {
    pub fn capture(st: &GlState, mask: u32) -> Box<Self> {
        Box::new(SavedClientAttrib {
            mask,
            unpack: st.unpack,
            unpack_swap_bytes: st.unpack_swap_bytes,
            pack_alignment: st.pack_alignment,
            client_active: st.client_active,
            vertex: st.vertex,
            normal_array: st.normal_array,
            color_array: st.color_array,
            texcoord: st.texcoord,
            generic: st.generic,
            array_buffer: st.array_buffer,
            element_buffer: st.element_buffer,
        })
    }

    pub fn restore(self, st: &mut GlState) {
        if self.mask & GL_CLIENT_PIXEL_STORE_BIT != 0 {
            st.unpack = self.unpack;
            st.unpack_swap_bytes = self.unpack_swap_bytes;
            st.pack_alignment = self.pack_alignment;
        }
        if self.mask & GL_CLIENT_VERTEX_ARRAY_BIT != 0 {
            st.client_active = self.client_active;
            st.vertex = self.vertex;
            st.normal_array = self.normal_array;
            st.color_array = self.color_array;
            st.texcoord = self.texcoord;
            st.generic = self.generic;
            st.array_buffer = self.array_buffer;
            st.element_buffer = self.element_buffer;
        }
    }
}
