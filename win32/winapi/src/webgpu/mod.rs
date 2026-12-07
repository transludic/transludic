//! The WebGPU layer shared by the graphics front ends (d3d9/wgpu for Direct3D 9; an OpenGL one
//! can sit on it too): the command stream the page runs (rec.rs, web/webgpu.ts) and the neutral
//! state over it (neutral.rs: the frame's rings, the pass's state, draw merging, texture arrays'
//! storage, bind group layouts, stats). Nothing here knows a graphics API's state.

#[cfg(not(target_family = "wasm"))]
pub mod native;
pub mod neutral;
pub mod rec;
