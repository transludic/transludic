//! What a program's blend states cost: blending is pipeline state, so a new blend mode makes no
//! shader, and one pipeline only for a state the GPU can tell from the earlier ones.
#![cfg(not(target_family = "wasm"))]

use super::exports::{self, TEST_SERIAL};

const GL_TRIANGLES: u32 = 0x0004;
const GL_BLEND: u32 = 0x0BE2;
const GL_FUNC_ADD: u32 = 0x8006;
const GL_FUNC_SUBTRACT: u32 = 0x800A;
/// Piglit's blend.c src_factors and dst_factors.
const SRC: [u32; 13] = [
    0, 1, 0x0306, 0x0307, 0x0302, 0x0303, 0x0304, 0x0305, 0x0308, 0x8001, 0x8002, 0x8003, 0x8004,
];
const DST: [u32; 12] = [
    0, 1, 0x0300, 0x0301, 0x0302, 0x0303, 0x0304, 0x0305, 0x8001, 0x8002, 0x8003, 0x8004,
];

fn triangle(ctx: &mut runtime::Context) {
    exports::glBegin(ctx, GL_TRIANGLES);
    exports::glVertex3f(ctx, -1.0, -1.0, 0.0);
    exports::glVertex3f(ctx, 1.0, -1.0, 0.0);
    exports::glVertex3f(ctx, 0.0, 1.0, 0.0);
    exports::glEnd(ctx);
}

/// (shader modules, pipelines) made so far.
fn made() -> (usize, usize) {
    let mut n = None;
    super::with(|f| n = Some((f.modules.len(), f.pipelines.len())));
    n.expect("a compat context")
}

#[test]
fn blend_states_make_no_shaders_and_no_pipeline_twice() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    if !crate::webgpu::native::available() {
        eprintln!("skipping blend_states_make_no_shaders_and_no_pipeline_twice: no native GPU");
        return;
    }
    let mut ctx = crate::test_util::context_with(0x10_0000);
    exports::fresh();
    exports::glEnable(&mut ctx, GL_BLEND);
    exports::glBlendFuncSeparateEXT(&mut ctx, 1, 0, 1, 0);
    triangle(&mut ctx);
    let (shaders, first) = made();

    // Every pair of glBlendFunc factors, two equations: 312 states.
    let walk = |ctx: &mut runtime::Context| {
        for eq in [GL_FUNC_ADD, GL_FUNC_SUBTRACT] {
            exports::glBlendEquationEXT(ctx, eq);
            for s in SRC {
                for d in DST {
                    exports::glBlendFuncSeparateEXT(ctx, s, d, s, d);
                    triangle(ctx);
                }
            }
        }
    };
    walk(&mut ctx);
    let (after, pipelines) = made();
    assert_eq!(after, shaders, "a blend state made a shader");
    // The GPU has one blend constant, so GL_CONSTANT_ALPHA's four factors are
    // GL_CONSTANT_COLOR's: 11 source by 10 destination factors. (1, 0) with ADD was there.
    assert_eq!(pipelines - first, 2 * 11 * 10 - 1);

    walk(&mut ctx);
    assert_eq!(made(), (after, pipelines), "a blend state seen before");
    assert_eq!(exports::glGetError(&mut ctx), 0);
}
